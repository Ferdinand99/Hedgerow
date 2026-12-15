use std::path::Path;

use gpui::{App, WindowHandle};

use crate::ui::root::RootView;

pub fn setup(_: &Path, _: bool, _: &mut App) {}
pub fn supported() -> bool {
    false
}
pub fn set_enabled(_: bool, _: &mut App) {}
pub fn poll(_: WindowHandle<RootView>, _: &mut App) {}

pub fn invalidate(_: &crate::model::LauncherModel, _: &App) {}
