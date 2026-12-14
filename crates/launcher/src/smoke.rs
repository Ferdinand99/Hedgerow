//! Smoke mode, for CI. Built only with the `smoke` feature; a shipped build has none of this.
//!
//! With HEDGEROW_SMOKE_SCREENSHOT=<file> the program opens its window as usual, waits until it
//! has drawn, writes what the window shows to <file> as a PNG and exits (status 0 when the
//! checks below pass, 1 when they fail, with the reason on stderr and in `<file>.error.txt`).
//! HEDGEROW_SMOKE_THEME=light|dark picks the theme, so one runner can photograph both.
//!
//! The checks are what "the window renders" means: the image has a size, the background is the
//! colour of the theme, there is something drawn on it (text and the icon), and the built-in
//! font is known to the text system.

use std::path::PathBuf;
use std::time::Duration;

use gpui::{AsyncApp, WindowHandle};
use hedgerow_ui_model::{Palette, Rgba, DARK, LIGHT};

use crate::assets::FONT_FAMILY;
use crate::theme::Mode;
use crate::ui::root::RootView;

/// How long the window gets to draw its first frames before the picture is taken.
const SETTLE: Duration = Duration::from_millis(3000);
/// The most a pixel's channel may differ from the theme's colour (colour management of the
/// graphics stack rounds a little).
const TOLERANCE: u8 = 4;
/// The fewest pixels that must differ clearly from the background: the title, the icon and
/// the texts are several thousand.
const MIN_CONTENT_PIXELS: usize = 400;

/// The file to write, when smoke mode is on.
pub fn requested() -> Option<PathBuf> {
    std::env::var_os("HEDGEROW_SMOKE_SCREENSHOT")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// Waits for the window to draw, checks it, writes the picture and exits the process.
pub async fn run(cx: &mut AsyncApp, handle: WindowHandle<RootView>, file: PathBuf) {
    cx.background_executor().timer(SETTLE).await;
    let code = match capture(cx, handle, &file) {
        Ok(report) => {
            println!("smoke: {report}");
            0
        }
        Err(reason) => {
            eprintln!("smoke: {reason}");
            let _ = std::fs::write(file.with_extension("error.txt"), &reason);
            1
        }
    };
    // `quit` would end a macOS run with status 0 whatever happened here.
    std::process::exit(code);
}

fn close_to(pixel: &image::Rgba<u8>, want: Rgba, tolerance: u8) -> bool {
    let channels = [want.r(), want.g(), want.b()];
    pixel.0[..3]
        .iter()
        .zip(channels)
        .all(|(have, want)| have.abs_diff(want) <= tolerance)
}

fn capture(
    cx: &mut AsyncApp,
    handle: WindowHandle<RootView>,
    file: &std::path::Path,
) -> Result<String, String> {
    let (image, mode) = handle
        .update(cx, |view, window, _| {
            (window.render_to_image(), view.theme().mode)
        })
        .map_err(|e| format!("cannot reach the window: {e:#}"))?;
    let image = image.map_err(|e| format!("cannot draw the window into an image: {e:#}"))?;
    let palette: Palette = match mode {
        Mode::Light => LIGHT,
        Mode::Dark => DARK,
    };

    let (width, height) = image.dimensions();
    if width < 400 || height < 300 {
        return Err(format!("the picture is only {width}x{height}"));
    }

    // Bottom right corner: nothing is drawn there, so it shows the background. (Not in the demo,
    // where a sheet may dim the whole window.)
    let corner = image.get_pixel(width - 4, height - 4);
    let demo = std::env::var_os("HEDGEROW_DEMO").is_some();
    if !demo && !close_to(corner, palette.bg, TOLERANCE) {
        return Err(format!(
            "the background is {:?}, the {mode:?} theme wants {:06x}",
            &corner.0[..3],
            palette.bg.0 >> 8
        ));
    }

    let content = image
        .pixels()
        .filter(|pixel| !close_to(pixel, palette.bg, 40))
        .count();
    if content < MIN_CONTENT_PIXELS {
        return Err(format!(
            "only {content} pixels differ from the background: no text or icon was drawn"
        ));
    }

    let font = cx.update(|cx| {
        cx.text_system()
            .all_font_names()
            .iter()
            .any(|name| name == FONT_FAMILY)
    });
    if !font {
        return Err(format!(
            "the font {FONT_FAMILY} is not known to the text system"
        ));
    }

    image
        .save_with_format(file, image::ImageFormat::Png)
        .map_err(|e| format!("cannot write {}: {e}", file.display()))?;
    Ok(format!(
        "{width}x{height} {mode:?} picture saved to {}; background ok, {content} content pixels, font {FONT_FAMILY} loaded",
        file.display()
    ))
}
