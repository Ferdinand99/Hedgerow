//! Everything the Hedgerow launcher shows that can be tested without a window: the texts in
//! English and Norwegian, the design tokens and the view models (what a card, a page, a banner
//! or the news carousel says and which buttons are live).
//!
//! The views of the launcher only read these models, so all the rules are tested here, on any
//! system.

pub mod banner;
pub mod cards;
pub mod errors;
pub mod format;
pub mod i18n;
pub mod library;
pub mod news;
pub mod picture;
pub mod search;
pub mod self_update;
pub mod theme;
pub mod update_queue;

pub use banner::{
    banner_model, sidebar_status, startup_banner, BannerKind, BannerModel, SidebarStatus,
};
pub use cards::{
    card_model, card_model_for, detail_model, detail_model_for, pick, Activity, ButtonModel,
    CardModel, Chip, DetailModel, MenuAction, MenuItem, PrimaryAction, ProgressModel, WhatsNew,
};
pub use errors::message_for;
pub use i18n::{match_locale, t, tf, Locale, EN_JSON, NB_JSON};
pub use library::{
    active_update_row, filter_apps, library, update_row, updates, updates_status, DownloadBarModel,
    UpdateRow, UpdateSummary, UpdatesModel, UpdatesStatus,
};
pub use news::{news_slides, welcome_slide, NewsAction, NewsSlide};
pub use picture::{is_picture, picture_aspect};
pub use self_update::{
    notes_lines, notes_title, notes_view, self_update_model, settings_status, NoteLine, SelfAction,
    SelfButton, SelfOffer, SelfProgress, SelfTone, SelfUpdateModel, SelfUpdateTracker,
};
pub use theme::{contrast, focus_ring, Metrics, Palette, Paper, Rgba, DARK, LIGHT, METRICS, PAPER};
pub use update_queue::queue_view;
