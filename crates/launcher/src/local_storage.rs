//! Recoverable problems with the launcher profile's individual files.

use std::collections::BTreeMap;

use gpui::{App, Global};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Store {
    Preferences,
    Favorites,
    Home,
    History,
    #[cfg(any(windows, target_os = "macos", test))]
    Notifications,
}

impl Store {
    pub const fn file_name(self) -> &'static str {
        match self {
            Self::Preferences => "launcher-preferences.json",
            Self::Favorites => "favorite-apps.json",
            Self::Home => "home-activity.json",
            Self::History => "update-history.json",
            #[cfg(any(windows, target_os = "macos", test))]
            Self::Notifications => "accepted-notifications.json",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Preferences => "preferences.title",
            Self::Favorites => "favorites.title",
            Self::Home => "home.title",
            Self::History => "history.title",
            #[cfg(any(windows, target_os = "macos", test))]
            Self::Notifications => "notifications.title",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    Read,
    Write,
}

impl Problem {
    pub fn label(self) -> &'static str {
        match self {
            Self::Read => "storage.read",
            Self::Write => "storage.write",
        }
    }
}

#[derive(Default)]
struct Problems(BTreeMap<Store, Problem>);

impl Global for Problems {}

pub fn report(store: Store, problem: Option<Problem>, cx: &mut App) -> bool {
    if cx.try_global::<Problems>().is_none() {
        cx.set_global(Problems::default());
    }
    let problems = &mut cx.global_mut::<Problems>().0;
    let changed = problems.get(&store).copied() != problem;
    if let Some(problem) = problem {
        problems.insert(store, problem);
    } else {
        problems.remove(&store);
    }
    changed
}

pub fn problems(cx: &App) -> impl Iterator<Item = (Store, Problem)> + '_ {
    cx.try_global::<Problems>()
        .into_iter()
        .flat_map(|problems| problems.0.iter().map(|(store, problem)| (*store, *problem)))
}
