//! Which files may be drawn as a picture.
//!
//! Every picture that comes over the network (icons, screenshots, drawings) is a PNG, at most
//! [`MAX_IMAGE_SIDE`] pixels each way and 5 MiB; the backend keeps nothing else and the window
//! checks again before it hands the bytes to the decoder. SVG is not taken from the network: a
//! renderer that reads a file for `<image href="C:/...">`, repeats parts without end or
//! decodes a raster with no limits has no business with a file from a server. (The icons that are
//! built into the program are SVG and do not come this way.)

use hedgerow_backend::{is_acceptable_png, png_size, MAX_IMAGE_BYTES};

/// Whether the bytes are a picture that may be drawn: a PNG of the allowed size.
pub fn is_picture(bytes: &[u8]) -> bool {
    bytes.len() <= MAX_IMAGE_BYTES && is_acceptable_png(bytes)
}

/// Width divided by height of a picture, from its header. `None` when it can not be told.
pub fn picture_aspect(bytes: &[u8]) -> Option<f32> {
    let (width, height) = png_size(bytes)?;
    (width > 0 && height > 0).then(|| width as f32 / height as f32)
}
