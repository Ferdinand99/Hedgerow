//! Preferences, launcher version and catalog status.

use gpui::{div, prelude::*, px, AnyElement, Context, FontWeight, IntoElement, Role, Window};
use hedgerow_backend::{CatalogInterval, CatalogSource, Command};
use hedgerow_ui_model::{format, settings_status, sidebar_status, t};

use crate::preferences::{
    self, Appearance, ChangeError, Language, LoginState, LoginStatus, Preferences,
};

use super::components::{button, ButtonKind};
use super::root::RootView;

impl RootView {
    fn change_preferences(
        &mut self,
        update: impl FnOnce(&mut Preferences),
        explicit_login: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match preferences::change(cx, update, explicit_login) {
            Ok((preferences, locale)) => {
                self.locale = locale;
                self.theme = preferences::theme(window.appearance(), cx);
                self.model.update(cx, |model, cx| {
                    model.locale = locale;
                    cx.notify();
                });
                #[cfg(target_os = "macos")]
                cx.set_menus(crate::actions::app_menus(
                    locale,
                    !self.model.read(cx).self_update.is_busy(),
                ));
                crate::background::set_locale(locale, cx);
                crate::notifications::set_enabled(preferences.notifications, cx);
                self.send(Command::SetCatalogInterval(preferences.interval), cx);
            }
            Err(error) => {
                eprintln!("hedgerow: {error}");
                let key = match error {
                    ChangeError::Write(_) => "preferences.error",
                    ChangeError::Registration(_) => "preferences.login_error",
                    ChangeError::Restricted(restriction) => restriction.label(),
                    ChangeError::Restore { .. } => "preferences.login_restore",
                };
                self.model.update(cx, |model, cx| {
                    model.push_toast(t(self.locale, key).into(), cx);
                });
                cx.notify();
            }
        }
    }

    fn change_quick_shortcut(&mut self, enabled: bool, cx: &mut Context<Self>) {
        let was_active = crate::quick_shortcut::active(cx);
        let result = if enabled {
            crate::quick_shortcut::set(true, cx)
        } else {
            Ok(())
        };
        let key = match result {
            Err(error) => {
                eprintln!("hedgerow: global shortcut could not be registered: {error}");
                Some("quick.conflict")
            }
            Ok(()) => {
                match preferences::change(cx, |prefs| prefs.quick_shortcut = enabled, false) {
                    Ok(_) => {
                        if !enabled {
                            let _ = crate::quick_shortcut::set(false, cx);
                        }
                        None
                    }
                    Err(error) => {
                        let _ = crate::quick_shortcut::set(was_active, cx);
                        eprintln!("hedgerow: global shortcut choice could not be saved: {error}");
                        Some("preferences.error")
                    }
                }
            }
        };
        if let Some(key) = key {
            self.model.update(cx, |model, cx| {
                model.push_toast(t(self.locale, key).into(), cx)
            });
        }
        cx.notify();
    }

    fn preference_row<T: Copy + PartialEq + 'static>(
        &self,
        label: &'static str,
        selected: T,
        choices: impl IntoIterator<Item = (T, &'static str)>,
        apply: impl Fn(&mut Preferences, T) + Copy + 'static,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        div()
            .py(px(10.0))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(t(self.locale, label))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(6.0))
                    .children(choices.into_iter().map(|(choice, key)| {
                        button(
                            key,
                            t(self.locale, key),
                            if choice == selected {
                                ButtonKind::Primary
                            } else {
                                ButtonKind::Plain
                            },
                            choice != selected,
                            32.0,
                            &self.theme,
                        )
                        .when(choice != selected, |button| {
                            button.on_click(cx.listener(move |root, _, window, cx| {
                                root.change_preferences(
                                    |preferences| apply(preferences, choice),
                                    false,
                                    window,
                                    cx,
                                );
                            }))
                        })
                    })),
            )
    }

    fn login_row(&self, saved: bool, cx: &mut Context<Self>) -> gpui::Div {
        let (state, restoration_failed) = preferences::login_status(cx).unwrap_or((
            LoginState {
                status: LoginStatus::Unavailable,
                restriction: None,
            },
            false,
        ));
        let status = state.status;
        let message = if restoration_failed {
            "preferences.login_restore"
        } else if let Some(restriction) = state.restriction {
            restriction.label()
        } else {
            match (saved, status) {
                (true, LoginStatus::Off) => "preferences.login_missing",
                (false, LoginStatus::On) => "preferences.login_unexpected",
                (_, LoginStatus::Moved) => "preferences.login_moved",
                (_, LoginStatus::Disabled) => "preferences.login_disabled",
                (_, LoginStatus::Conflict) => "preferences.login_conflict",
                (_, LoginStatus::Unavailable) => "preferences.login_unavailable",
                _ => {
                    if saved {
                        "preferences.login_on"
                    } else {
                        "preferences.login_off"
                    }
                }
            }
        };
        let choices = [
            (false, "preferences.login_off"),
            (true, "preferences.login_on"),
        ];
        div()
            .py(px(10.0))
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(t(self.locale, "preferences.login"))
            .child(
                div()
                    .id("settings-login-status")
                    .child(t(self.locale, message)),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(6.0))
                    .children(choices.map(|(on, key)| {
                        let matches_os = matches!(
                            (on, status),
                            (true, LoginStatus::On)
                                | (false, LoginStatus::Off | LoginStatus::Disabled)
                        );
                        let enabled = !(saved == on && matches_os)
                            && status != LoginStatus::Unavailable
                            && (!on
                                || state.restriction.is_none()
                                    && !matches!(
                                        status,
                                        LoginStatus::Conflict | LoginStatus::Disabled
                                    ));
                        button(
                            key,
                            t(self.locale, key),
                            ButtonKind::Plain,
                            enabled,
                            32.0,
                            &self.theme,
                        )
                        .when(enabled, |button| {
                            button.on_click(cx.listener(move |root, _, window, cx| {
                                root.change_preferences(|prefs| prefs.login = on, true, window, cx);
                            }))
                        })
                    })),
            )
    }

    pub(crate) fn render_settings(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let th = self.theme;
        let locale = self.locale;
        let (version, info, loading, update_status, update_busy) = {
            let model = self.model.read(cx);
            (
                model.state.as_ref().map(|s| s.launcher_version.to_string()),
                model.state.as_ref().and_then(|s| s.catalog.clone()),
                (model.state.is_none() || model.is_refreshing()) && model.startup_error.is_none(),
                settings_status(&model.self_update, locale, cfg!(target_os = "macos")),
                model.self_update.is_busy(),
            )
        };
        let version = version.unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string());
        let (_, status_text) = sidebar_status(info.as_ref(), loading, locale);

        let section = |title: &'static str, rows: Vec<gpui::Div>| {
            div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(
                    div()
                        .id(title)
                        .role(Role::Heading)
                        .aria_level(2)
                        .aria_label(title)
                        .text_size(px(18.0))
                        .font_weight(FontWeight::BOLD)
                        .child(title),
                )
                .child(
                    div()
                        .px(px(18.0))
                        .py(px(4.0))
                        .flex()
                        .flex_col()
                        .rounded(px(16.0))
                        .bg(th.card)
                        .border_1()
                        .border_color(th.line)
                        .children(rows),
                )
        };

        let storage_rows = crate::local_storage::problems(cx)
            .map(|(store, problem)| {
                let id = format!("storage-{}", store.label());
                div().child(
                    div()
                        .id(gpui::SharedString::from(id.clone()))
                        .debug_selector(move || id.clone())
                        .child(row_labelled(
                            t(locale, store.label()),
                            format!("{} · {}", store.file_name(), t(locale, problem.label())),
                            false,
                            &th,
                        )),
                )
            })
            .collect::<Vec<_>>();

        let mut catalog_rows = Vec::new();
        catalog_rows.push(row_labelled(
            t(locale, "settings.catalog_state"),
            status_text,
            info.is_none(),
            &th,
        ));
        if let Some(info) = &info {
            catalog_rows.push(row_labelled(
                t(locale, "settings.catalog_made"),
                format::date_label(info.generated_at),
                false,
                &th,
            ));
            catalog_rows.push(row_labelled(
                t(locale, "settings.catalog_expires"),
                format::date_label(info.expires_at),
                false,
                &th,
            ));
            catalog_rows.push(row_labelled(
                t(locale, "settings.catalog_source"),
                t(
                    locale,
                    match info.source {
                        CatalogSource::Network => "settings.source_network",
                        CatalogSource::Cache => "settings.source_cache",
                    },
                )
                .to_string(),
                true,
                &th,
            ));
        }

        div()
            .id("settings")
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(22.0))
            .px(px(32.0))
            .pt(px(24.0))
            .pb(px(18.0))
            .overflow_y_scroll()
            .child(
                div()
                    .id("settings-title")
                    .role(Role::Heading)
                    .aria_level(1)
                    .aria_label(t(locale, "settings.title"))
                    .text_size(px(28.0))
                    .font_weight(FontWeight::BOLD)
                    .child(t(locale, "settings.title")),
            )
            .child(section(
                t(locale, "settings.hedgerow"),
                vec![
                    row_labelled(t(locale, "settings.version"), version, false, &th),
                    row_labelled(
                        t(locale, "settings.language"),
                        t(locale, "settings.language_value").to_string(),
                        true,
                        &th,
                    ),
                ],
            ))
            .child(section(
                t(locale, "settings.updates"),
                vec![row_labelled(
                    t(locale, "settings.update_status"),
                    update_status,
                    true,
                    &th,
                )],
            ))
            .when(!storage_rows.is_empty(), |page| {
                page.child(section(t(locale, "storage.title"), storage_rows))
            })
            .when_some(preferences::current(cx), |page, preferences| {
                page.child(section(
                    t(locale, "preferences.title"),
                    vec![
                        self.preference_row(
                            "preferences.language",
                            preferences.language,
                            [
                                (Language::System, "preferences.language_system"),
                                (Language::English, "preferences.english"),
                                (Language::Norwegian, "preferences.norwegian"),
                            ],
                            |prefs, next| prefs.language = next,
                            cx,
                        ),
                        self.preference_row(
                            "preferences.appearance",
                            preferences.appearance,
                            [
                                (Appearance::System, "preferences.appearance_system"),
                                (Appearance::Light, "preferences.light"),
                                (Appearance::Dark, "preferences.dark"),
                            ],
                            |prefs, next| prefs.appearance = next,
                            cx,
                        ),
                        self.preference_row(
                            "preferences.interval",
                            preferences.interval,
                            [
                                (CatalogInterval::Off, "preferences.interval_off"),
                                (CatalogInterval::Hourly, "preferences.hourly"),
                                (CatalogInterval::SixHours, "preferences.six_hours"),
                                (CatalogInterval::Daily, "preferences.daily"),
                            ],
                            |prefs, next| prefs.interval = next,
                            cx,
                        ),
                        self.login_row(preferences.login, cx),
                        self.preference_row(
                            "preferences.minimized",
                            preferences.start_minimized,
                            [
                                (false, "preferences.minimized_off"),
                                (true, "preferences.minimized_on"),
                            ],
                            |prefs, next| prefs.start_minimized = next,
                            cx,
                        ),
                    ],
                ))
            })
            .when_some(
                preferences::current(cx).filter(|_| crate::quick_shortcut::supported()),
                |page, prefs| {
                    let active = crate::quick_shortcut::active(cx);
                    let rows = vec![
                        div().child(hedgerow_ui_model::tf(
                            locale,
                            "quick.shortcut_hint",
                            &[("shortcut", crate::quick_shortcut::label())],
                        )),
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(8.0))
                            .child(
                                button(
                                    "quick-off",
                                    t(locale, "quick.off"),
                                    ButtonKind::Plain,
                                    prefs.quick_shortcut || active,
                                    32.0,
                                    &th,
                                )
                                .when(
                                    prefs.quick_shortcut || active,
                                    |button| {
                                        button.on_click(cx.listener(|root, _, _, cx| {
                                            root.change_quick_shortcut(false, cx)
                                        }))
                                    },
                                ),
                            )
                            .child(
                                button(
                                    "quick-on",
                                    t(locale, "quick.on"),
                                    ButtonKind::Primary,
                                    !active,
                                    32.0,
                                    &th,
                                )
                                .when(!active, |button| {
                                    button.on_click(cx.listener(|root, _, _, cx| {
                                        root.change_quick_shortcut(true, cx)
                                    }))
                                }),
                            ),
                        div().when(prefs.quick_shortcut && !active, |row| {
                            row.child(t(locale, "quick.conflict"))
                        }),
                    ];
                    page.child(section(t(locale, "quick.title"), rows))
                },
            )
            .when_some(
                preferences::current(cx).filter(|_| crate::notifications::supported()),
                |page, preferences| {
                    page.child(section(
                        t(locale, "notifications.title"),
                        vec![self.preference_row(
                            "notifications.preference",
                            preferences.notifications,
                            [(false, "notifications.off"), (true, "notifications.on")],
                            |prefs, next| prefs.notifications = next,
                            cx,
                        )],
                    ))
                },
            )
            .when_some(crate::history::entries(cx), |page, history| {
                let model = self.model.read(cx);
                let mut rows = history
                    .iter()
                    .map(|entry| {
                        let name = model
                            .card(&entry.app)
                            .map_or(entry.app.as_str(), |card| card.entry.name.as_str());
                        let from = entry.from.as_deref().unwrap_or(t(locale, "detail.unknown"));
                        let time = entry.at.parse::<jiff::Timestamp>().map_or_else(
                            |_| entry.at.clone(),
                            |at| {
                                jiff::ZonedDateTime::new(at, jiff::tz::TimeZone::system())
                                    .strftime(match locale {
                                        hedgerow_ui_model::Locale::En => "%Y-%m-%d %H:%M",
                                        hedgerow_ui_model::Locale::Nb => "%d.%m.%Y %H.%M",
                                    })
                                    .to_string()
                            },
                        );
                        let reason = if entry.outcome == crate::history::Outcome::Failed {
                            let reason = entry
                                .reason
                                .unwrap_or(crate::history::FailureReason::Unknown);
                            format!(" · {}", t(locale, reason.label()))
                        } else {
                            String::new()
                        };
                        row_labelled(
                            t(locale, entry.outcome.label()),
                            format!("{name} · {from} → {} · {time}{reason}", entry.to),
                            false,
                            &th,
                        )
                    })
                    .collect::<Vec<_>>();
                if rows.is_empty() {
                    rows.push(
                        div()
                            .py(px(12.0))
                            .text_color(th.text_secondary)
                            .child(t(locale, "history.empty")),
                    );
                }
                page.child(section(t(locale, "history.title"), rows))
            })
            .child(section(t(locale, "settings.catalog"), catalog_rows))
            .when_some(
                crate::background::status(cx),
                |page, (preferred, available)| {
                    let status = match (preferred, available) {
                        (true, true) => "background.on",
                        (true, false) => "background.unavailable",
                        _ => "background.off",
                    };
                    page.child(section(
                        t(locale, "background.title"),
                        vec![div()
                            .py(px(12.0))
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap(px(12.0))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.0))
                                    .child(t(locale, "background.description"))
                                    .child(
                                        div()
                                            .text_color(th.text_secondary)
                                            .child(t(locale, status)),
                                    ),
                            )
                            .child(
                                button(
                                    "settings-background",
                                    t(
                                        locale,
                                        if preferred {
                                            "background.disable"
                                        } else {
                                            "background.enable"
                                        },
                                    ),
                                    ButtonKind::Plain,
                                    true,
                                    36.0,
                                    &th,
                                )
                                .on_click(cx.listener(
                                    move |root, _, _, cx| {
                                        if let Err(error) =
                                            crate::background::set_preferred(!preferred, cx)
                                        {
                                            eprintln!("hedgerow: {error}");
                                            root.model.update(cx, |model, cx| {
                                                model.push_toast(
                                                    t(locale, "background.change_failed").into(),
                                                    cx,
                                                );
                                            });
                                        }
                                        cx.notify();
                                    },
                                )),
                            )],
                    ))
                },
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(10.0))
                    .child(
                        button(
                            "settings-check-update",
                            t(locale, "selfupdate.check"),
                            ButtonKind::Plain,
                            !update_busy,
                            40.0,
                            &th,
                        )
                        .when(!update_busy, |b| {
                            b.on_click(cx.listener(|this, _, _, cx| this.on_check_for_updates(cx)))
                        }),
                    )
                    .child(
                        button(
                            "settings-refresh",
                            t(locale, "settings.refresh"),
                            ButtonKind::Plain,
                            true,
                            40.0,
                            &th,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.on_retry(cx))),
                    ),
            )
            .into_any_element()
    }
}

fn row_labelled(
    label: &'static str,
    value: String,
    last: bool,
    th: &crate::theme::Theme,
) -> gpui::Div {
    div()
        .flex()
        .justify_between()
        .gap(px(16.0))
        .py(px(12.0))
        .text_size(px(14.0))
        .when(!last, |d| d.border_b_1().border_color(th.line))
        .child(div().text_color(th.text_secondary).child(label))
        .child(div().child(value))
}
