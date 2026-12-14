//! Which files may be drawn as a picture.
//!
//! The backend keeps only files that look like a PNG or an SVG. The window decodes them itself
//! (the SVG with the renderer of gpui), and that renderer would read a file from the disk if an
//! SVG asked for one with `<image href="C:/...">`. So an SVG is only drawn when it is
//! self-contained: it refers to nothing outside itself. Anything else is not drawn at all.

/// What a file is, from its first bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PictureKind {
    Png,
    Svg,
}

/// The most `<use>` elements and `<filter>` elements that a drawing may have.
const MAX_USE_ELEMENTS: usize = 50;
const MAX_FILTERS: usize = 4;

const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";

/// The kind of a picture, or `None` when the file is not a PNG and not a self-contained SVG.
pub fn sniff_picture(bytes: &[u8]) -> Option<PictureKind> {
    if bytes.starts_with(PNG_MAGIC) {
        return Some(PictureKind::Png);
    }
    let text = std::str::from_utf8(bytes).ok()?;
    svg_is_self_contained(text).then_some(PictureKind::Svg)
}

/// Whether an SVG refers to nothing outside itself: no script, no style sheet to import, no
/// entity, no `href` or `url()` that is not a `#fragment` of the same file or an embedded
/// `data:` picture.
pub fn svg_is_self_contained(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let trimmed = lower.trim_start_matches('\u{feff}').trim_start();
    if !(trimmed.starts_with("<svg") || trimmed.starts_with("<?xml") || trimmed.starts_with("<!")) {
        return false;
    }
    for banned in [
        "<!entity",
        "<!attlist",
        "<!element",
        "<script",
        "<foreignobject",
        "<feimage",
        "@import",
        "<iframe",
        "<embed",
        "<object",
        "<audio",
        "<video",
    ] {
        if lower.contains(banned) {
            return false;
        }
    }
    // A document type may not have an internal subset (the part in [ ... ]): it declares
    // entities and default values of attributes. Whatever stands between `<!doctype` and the
    // first `<svg` is looked at as a whole (it may hold no other element either), so a `>` inside a quoted system id does not end the
    // look early.
    if let Some(start) = lower.find("<!doctype") {
        let after = &lower[start + "<!doctype".len()..];
        match after.find("<svg") {
            Some(end) if !after[..end].contains(['[', '<']) => {}
            _ => return false,
        }
    }
    // A drawing that repeats a part or filters many times can hang the window or use all the
    // memory, every time it is opened. Real drawings use a few.
    if lower.matches("<use").count() > MAX_USE_ELEMENTS
        || lower.matches("<filter").count() > MAX_FILTERS
    {
        return false;
    }
    references_stay_inside(&lower)
}

/// Every `href="..."` and `url(...)` of the text points inside the file.
fn references_stay_inside(lower: &str) -> bool {
    // href and xlink:href attributes.
    let mut rest = lower;
    while let Some(at) = rest.find("href") {
        let after = rest[at + 4..].trim_start();
        let Some(after) = after.strip_prefix('=') else {
            rest = &rest[at + 4..];
            continue;
        };
        let after = after.trim_start();
        let Some(quote) = after.chars().next().filter(|c| *c == '"' || *c == '\'') else {
            return false;
        };
        let value = &after[1..];
        let Some(end) = value.find(quote) else {
            return false;
        };
        if !inside(value[..end].trim()) {
            return false;
        }
        rest = &value[end..];
    }
    // url(...) in attributes and style sheets.
    let mut rest = lower;
    while let Some(at) = rest.find("url(") {
        let value = &rest[at + 4..];
        let Some(end) = value.find(')') else {
            return false;
        };
        let argument = value[..end]
            .trim()
            .trim_matches(|c| c == '"' || c == '\'')
            .trim();
        if !inside(argument) {
            return false;
        }
        rest = &value[end..];
    }
    true
}

fn inside(reference: &str) -> bool {
    reference.starts_with('#')
        || reference.starts_with("data:image/png")
        || reference.starts_with("data:image/jpeg")
        || reference.starts_with("data:image/webp")
}

/// Width divided by height of a picture, from its header (the PNG header, or the `viewBox` or
/// the `width` and `height` of the root element of an SVG). `None` when it can not be told.
pub fn picture_aspect(bytes: &[u8]) -> Option<f32> {
    let aspect = if bytes.starts_with(PNG_MAGIC) {
        if bytes.len() < 24 || &bytes[12..16] != b"IHDR" {
            return None;
        }
        let width = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
        let height = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
        width as f32 / height as f32
    } else {
        svg_aspect(std::str::from_utf8(bytes).ok()?)?
    };
    (aspect.is_finite() && aspect > 0.0).then_some(aspect)
}

fn svg_aspect(text: &str) -> Option<f32> {
    let start = text.find("<svg")?;
    let tag = &text[start..];
    let tag = &tag[..tag.find('>')?];
    if let Some(view_box) = attribute(tag, "viewBox") {
        let numbers: Vec<f32> = view_box
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|part| !part.is_empty())
            .filter_map(|part| part.parse().ok())
            .collect();
        if let [_, _, width, height] = numbers[..] {
            return Some(width / height);
        }
    }
    let number = |name: &str| -> Option<f32> {
        attribute(tag, name)?
            .trim_end_matches("px")
            .trim()
            .parse()
            .ok()
    };
    Some(number("width")? / number("height")?)
}

/// The value of `name="..."` (or with single quotes) in a start tag.
fn attribute<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let mut rest = tag;
    while let Some(at) = rest.find(name) {
        let before_ok = rest[..at]
            .chars()
            .next_back()
            .is_none_or(|c| c.is_whitespace());
        let after = rest[at + name.len()..].trim_start();
        if before_ok {
            if let Some(after) = after.strip_prefix('=') {
                let after = after.trim_start();
                let quote = after.chars().next().filter(|c| *c == '"' || *c == '\'')?;
                let value = &after[1..];
                return Some(&value[..value.find(quote)?]);
            }
        }
        rest = &rest[at + name.len()..];
    }
    None
}
