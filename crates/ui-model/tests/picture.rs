use hedgerow_backend::MAX_IMAGE_SIDE;
use hedgerow_ui_model::{is_picture, picture_aspect};

fn png(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    bytes.extend(width.to_be_bytes());
    bytes.extend(height.to_be_bytes());
    bytes.extend(b"\x08\x06\0\0\0rest");
    bytes
}

#[test]
fn a_png_of_the_allowed_size_is_a_picture() {
    assert!(is_picture(&png(256, 256)));
    assert!(is_picture(&png(MAX_IMAGE_SIDE, MAX_IMAGE_SIDE)));
}

#[test]
fn a_png_that_promises_too_many_pixels_is_not() {
    assert!(!is_picture(&png(MAX_IMAGE_SIDE + 1, 10)));
    assert!(!is_picture(&png(10, MAX_IMAGE_SIDE + 1)));
    assert!(!is_picture(&png(0, 10)));
    assert!(!is_picture(&png(u32::MAX, u32::MAX)));
}

#[test]
fn a_file_over_5_mib_is_not() {
    let mut big = png(10, 10);
    big.resize(5 * 1024 * 1024 + 1, 0);
    assert!(!is_picture(&big));
}

#[test]
fn an_svg_is_never_a_picture_from_the_network() {
    for svg in [
        &br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><rect/></svg>"#[..],
        b"<?xml version=\"1.0\"?><svg/>",
        br#"<svg><image href="C:/Users/x/secret.png"/></svg>"#,
        b"<!DOCTYPE svg SYSTEM \"a>\" [<!ATTLIST image href CDATA \"C:/x.png\">]><svg><image/></svg>",
        b"<svg><script>alert(1)</script></svg>",
    ] {
        assert!(!is_picture(svg), "{}", String::from_utf8_lossy(svg));
    }
}

#[test]
fn other_files_are_not_pictures() {
    for bytes in [
        &b""[..],
        b"GIF89a",
        b"\xff\xd8\xff",
        b"<html><svg/></html>",
        b"\xff\xfe",
        b"\x89PNG\r\n\x1a\n",
    ] {
        assert!(!is_picture(bytes));
    }
}

#[test]
fn the_aspect_comes_from_the_header() {
    assert_eq!(picture_aspect(&png(200, 100)), Some(2.0));
    assert_eq!(picture_aspect(&png(100, 100)), Some(1.0));
    assert_eq!(picture_aspect(&png(0, 100)), None);
    assert_eq!(picture_aspect(b"\x89PNG\r\n\x1a\n\0\0"), None);
    assert_eq!(picture_aspect(br#"<svg viewBox="0 0 300 100"/>"#), None);
}
