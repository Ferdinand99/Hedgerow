use hedgerow_ui_model::{sniff_picture, PictureKind};

#[test]
fn a_png_is_a_picture() {
    assert_eq!(
        sniff_picture(b"\x89PNG\r\n\x1a\nrest"),
        Some(PictureKind::Png)
    );
}

#[test]
fn a_plain_svg_is_a_picture() {
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><defs><linearGradient id="g"/></defs><rect fill="url(#g)" width="5" height="5"/><use href="#g"/></svg>"##;
    assert_eq!(sniff_picture(svg), Some(PictureKind::Svg));
    let with_xml = b"<?xml version=\"1.0\"?>\n<!-- c -->\n<svg><path d=\"M0 0\"/></svg>";
    assert_eq!(sniff_picture(with_xml), Some(PictureKind::Svg));
}

#[test]
fn an_svg_that_reads_a_file_is_not_drawn() {
    for svg in [
        r#"<svg><image href="C:/Users/x/secret.png"/></svg>"#,
        r#"<svg xmlns:xlink="x"><image xlink:href="file:///etc/passwd"/></svg>"#,
        r#"<svg><image href='../../x.png'/></svg>"#,
        r#"<svg><use href="other.svg#a"/></svg>"#,
        r#"<svg><rect style="fill:url(other.svg#a)"/></svg>"#,
        r#"<svg><rect fill="url('https://example.org/a')"/></svg>"#,
        r#"<svg><style>@import url(x.css);</style></svg>"#,
        r#"<svg><image href=unquoted.png/></svg>"#,
    ] {
        assert_eq!(sniff_picture(svg.as_bytes()), None, "{svg}");
    }
}

#[test]
fn an_svg_with_active_content_or_entities_is_not_drawn() {
    for svg in [
        "<svg><script>alert(1)</script></svg>",
        "<svg><foreignObject><p/></foreignObject></svg>",
        "<!DOCTYPE svg [ <!ENTITY a \"b\"> ]><svg/>",
        "<svg><filter><feImage href=\"#a\"/></filter></svg>",
    ] {
        assert_eq!(sniff_picture(svg.as_bytes()), None, "{svg}");
    }
}

#[test]
fn an_embedded_picture_is_part_of_the_file() {
    let svg = r#"<svg><image href="data:image/png;base64,AAAA"/></svg>"#;
    assert_eq!(sniff_picture(svg.as_bytes()), Some(PictureKind::Svg));
}

#[test]
fn other_files_are_not_pictures() {
    for bytes in [
        &b""[..],
        b"GIF89a",
        b"\xff\xd8\xff",
        b"<html><svg/></html>",
        b"\xff\xfe",
    ] {
        assert_eq!(sniff_picture(bytes), None);
    }
}

#[test]
fn the_aspect_comes_from_the_header() {
    use hedgerow_ui_model::picture_aspect;
    // A PNG header of 200 x 100 pixels.
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    png.extend(200u32.to_be_bytes());
    png.extend(100u32.to_be_bytes());
    assert_eq!(picture_aspect(&png), Some(2.0));
    assert_eq!(picture_aspect(b"\x89PNG\r\n\x1a\n\0\0"), None);
    assert_eq!(
        picture_aspect(br#"<svg xmlns="x" viewBox="0 0 300 100"><g/></svg>"#),
        Some(3.0)
    );
    assert_eq!(
        picture_aspect(br#"<svg width="400px" height='100'></svg>"#),
        Some(4.0)
    );
    assert_eq!(picture_aspect(b"<svg></svg>"), None);
}

#[test]
fn a_document_type_that_hides_its_subset_behind_a_quoted_greater_than_is_refused() {
    let svg =
        r#"<!DOCTYPE svg SYSTEM "a>" [<!ATTLIST image href CDATA "C:/x.png">]><svg><image/></svg>"#;
    assert_eq!(sniff_picture(svg.as_bytes()), None);
    assert_eq!(
        sniff_picture(b"<!DOCTYPE svg [<!ELEMENT a ANY>]><svg/>"),
        None
    );
    // A plain document type is fine.
    let plain = r#"<!DOCTYPE svg PUBLIC "-//W3C//DTD SVG 1.1//EN" "http://www.w3.org/Graphics/SVG/1.1/DTD/svg11.dtd"><svg/>"#;
    assert_eq!(sniff_picture(plain.as_bytes()), Some(PictureKind::Svg));
}

#[test]
fn a_drawing_that_repeats_parts_without_end_is_refused() {
    let many = format!("<svg>{}</svg>", "<use href=\"#a\"/>".repeat(60));
    assert_eq!(sniff_picture(many.as_bytes()), None);
    let some = format!("<svg>{}</svg>", "<use href=\"#a\"/>".repeat(10));
    assert_eq!(sniff_picture(some.as_bytes()), Some(PictureKind::Svg));
    let filters = format!("<svg>{}</svg>", "<filter id=\"f\"/>".repeat(6));
    assert_eq!(sniff_picture(filters.as_bytes()), None);
}

#[test]
fn an_html_page_with_a_drawing_in_it_is_not_a_picture() {
    assert_eq!(
        sniff_picture(b"<!DOCTYPE html><html><body><svg></svg></body></html>"),
        None
    );
}
