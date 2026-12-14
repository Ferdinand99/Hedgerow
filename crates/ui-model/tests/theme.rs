use std::path::PathBuf;

use hedgerow_ui_model::{contrast, Palette, Rgba, DARK, LIGHT, METRICS};

fn tokens_css() -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/design/_tokens.css");
    std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()))
        .replace("\r\n", "\n")
}

/// The raw value of a custom property: the text between `--name:` and the `;`.
fn raw(name: &str) -> String {
    let css = tokens_css();
    let marker = format!("--{name}:");
    let start = css
        .lines()
        .find_map(|line| line.trim_start().strip_prefix(&marker).map(str::to_owned))
        .unwrap_or_else(|| panic!("--{name} is not in _tokens.css"));
    start.trim().trim_end_matches(';').trim().to_string()
}

/// `#rrggbb` or `rgba(r, g, b, a)` as `0xRRGGBBAA`.
fn parse_color(text: &str) -> Rgba {
    let text = text.trim();
    if let Some(hex) = text.strip_prefix('#') {
        assert_eq!(hex.len(), 6, "{text}");
        return Rgba((u32::from_str_radix(hex, 16).unwrap() << 8) | 0xff);
    }
    let inner = text
        .strip_prefix("rgba(")
        .and_then(|t| t.strip_suffix(')'))
        .unwrap_or_else(|| panic!("not a colour: {text}"));
    let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
    assert_eq!(parts.len(), 4, "{text}");
    let channel = |s: &str| s.parse::<u32>().unwrap();
    let alpha = (parts[3].parse::<f64>().unwrap() * 255.0).round() as u32;
    Rgba((channel(parts[0]) << 24) | (channel(parts[1]) << 16) | (channel(parts[2]) << 8) | alpha)
}

/// The two colours of `light-dark(a, b)`; the split is on the comma outside parentheses.
fn light_dark(name: &str) -> (Rgba, Rgba) {
    let value = raw(name);
    let inner = value
        .strip_prefix("light-dark(")
        .and_then(|v| v.strip_suffix(')'))
        .unwrap_or_else(|| panic!("--{name} is not a light-dark() value: {value}"));
    let mut depth = 0;
    let mut split = None;
    for (i, c) in inner.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => {
                split = Some(i);
                break;
            }
            _ => {}
        }
    }
    let split = split.unwrap_or_else(|| panic!("--{name}: no comma in {inner}"));
    (
        parse_color(&inner[..split]),
        parse_color(&inner[split + 1..]),
    )
}

fn css_light(name: &str) -> Rgba {
    light_dark(name).0
}

fn css_dark(name: &str) -> Rgba {
    light_dark(name).1
}

fn colors(p: &Palette) -> [(&'static str, Rgba); 18] {
    [
        ("bg", p.bg),
        ("surface", p.surface),
        ("surface-raised", p.surface_raised),
        ("text", p.text),
        ("text-2", p.text_secondary),
        ("line", p.line),
        ("brand", p.brand),
        ("on-brand", p.on_brand),
        ("link", p.link),
        ("link-hover", p.link_hover),
        ("brand-soft", p.brand_soft),
        ("sidebar", p.sidebar),
        ("card", p.card),
        ("text-muted", p.text_muted),
        ("ok", p.ok),
        ("warn", p.warn),
        ("bad", p.bad),
        ("info", p.info),
    ]
}

#[test]
fn palette_matches_tokens_css() {
    for (name, value) in colors(&LIGHT) {
        assert_eq!(value, css_light(name), "light --{name}");
    }
    for (name, value) in colors(&DARK) {
        assert_eq!(value, css_dark(name), "dark --{name}");
    }
    assert_eq!(LIGHT.brand, css_light("brand"));
    assert_eq!(DARK.brand, css_dark("brand"));
}

#[test]
fn metrics_match_tokens_css() {
    let px = |name: &str| raw(name).trim_end_matches("px").parse::<f32>().unwrap();
    let ms = |name: &str| raw(name).trim_end_matches("ms").parse::<u64>().unwrap();
    let rem = |name: &str| raw(name).trim_end_matches("rem").parse::<f32>().unwrap() * 16.0;
    assert_eq!(METRICS.radius_sm, px("r-sm"));
    assert_eq!(METRICS.radius_md, px("r-md"));
    assert_eq!(METRICS.radius_lg, px("r-lg"));
    for (i, space) in METRICS.space.iter().enumerate() {
        assert_eq!(*space, rem(&format!("sp-{}", i + 1)), "sp-{}", i + 1);
    }
    assert_eq!(METRICS.press_ms, ms("dur-press"));
    assert_eq!(METRICS.ui_ms, ms("dur-ui"));
    assert_eq!(METRICS.sheet_ms, ms("dur-sheet"));
}

#[test]
fn text_contrast_is_at_least_aa() {
    assert!(contrast(LIGHT.text, LIGHT.bg) >= 4.5);
    assert!(contrast(DARK.text, DARK.bg) >= 4.5);
    assert!(contrast(LIGHT.text, LIGHT.surface) >= 4.5);
    assert!(contrast(DARK.text, DARK.surface) >= 4.5);
}

#[test]
fn secondary_text_and_brand_button_are_readable() {
    assert!(contrast(LIGHT.text_secondary, LIGHT.bg) >= 4.5);
    assert!(contrast(DARK.text_secondary, DARK.bg) >= 4.5);
    assert!(contrast(LIGHT.on_brand, LIGHT.brand) >= 4.5);
    assert!(contrast(DARK.on_brand, DARK.brand) >= 4.5);
}

#[test]
fn contrast_of_black_on_white_is_21() {
    let ratio = contrast(Rgba(0x000000ff), Rgba(0xffffffff));
    assert!((ratio - 21.0).abs() < 0.001, "{ratio}");
}

#[test]
fn the_brand_is_hedge_green_in_both_themes() {
    assert_eq!(DARK.brand, Rgba(0x8cc084ff));
    assert_eq!(DARK.on_brand, Rgba(0x0b0b0dff));
    assert_eq!(LIGHT.brand, Rgba(0x3f7d45ff));
    assert_eq!(LIGHT.on_brand, Rgba(0xffffffff));
}

#[test]
fn links_and_muted_text_are_readable() {
    assert!(contrast(LIGHT.link, LIGHT.bg) >= 4.5);
    assert!(contrast(DARK.link, DARK.bg) >= 4.5);
    assert!(contrast(LIGHT.link, LIGHT.card) >= 4.5);
    assert!(contrast(DARK.link, DARK.card) >= 4.5);
    assert!(contrast(LIGHT.text_muted, LIGHT.sidebar) >= 4.5);
    assert!(contrast(DARK.text_muted, DARK.sidebar) >= 4.5);
}

#[test]
fn the_paper_of_the_news_is_readable_in_both_themes() {
    use hedgerow_ui_model::PAPER;
    assert!(contrast(PAPER.title, PAPER.background) >= 4.5);
    assert!(contrast(PAPER.body, PAPER.background) >= 4.5);
    assert!(contrast(PAPER.accent, PAPER.background) >= 4.5);
}

#[test]
fn the_focus_ring_can_be_seen_on_every_fill_it_sits_on() {
    use hedgerow_ui_model::focus_ring;
    for p in [&LIGHT, &DARK] {
        // On a brand-filled control (main buttons, the selected segment): against the fill.
        assert!(contrast(focus_ring(p, true), p.brand) >= 3.0);
        // Everywhere else: against the surfaces it can sit on.
        for ground in [p.bg, p.card, p.surface_raised, p.sidebar] {
            assert!(contrast(focus_ring(p, false), ground) >= 3.0);
        }
    }
}
