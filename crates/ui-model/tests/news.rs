mod support;

use hedgerow_ui_model::{news_slides, welcome_slide, Locale, NewsAction};
use support::*;

#[test]
fn slides_are_newest_first_and_in_the_language() {
    let apps = vec![not_installed("patient-partridge", "Patient Partridge")];
    let news = vec![
        news_item("old", "Vigilant Vole", None, "2026-12-01T00:00:00Z"),
        news_item(
            "new",
            "Patient Partridge",
            Some("patient-partridge"),
            "2026-12-12T00:00:00Z",
        ),
    ];
    let slides = news_slides(&news, &apps, Locale::Nb);
    assert_eq!(
        slides.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
        ["new", "old"]
    );
    assert_eq!(slides[0].eyebrow, "NYTT I HEDGEROW · Patient Partridge");
    assert_eq!(slides[0].title, "Patient Partridge nytt");
    assert_eq!(slides[0].text, "Norsk tekst");
    let en = news_slides(&news, &apps, Locale::En);
    assert_eq!(en[0].eyebrow, "NEW IN HEDGEROW · Patient Partridge");
    assert_eq!(en[0].text, "English text");
}

#[test]
fn an_item_of_an_app_in_the_catalog_opens_the_app() {
    let apps = vec![not_installed("patient-partridge", "Patient Partridge")];
    let news = vec![news_item(
        "a",
        "Patient Partridge",
        Some("patient-partridge"),
        "2026-12-12T00:00:00Z",
    )];
    let slide = &news_slides(&news, &apps, Locale::En)[0];
    let (label, action) = slide.cta.clone().unwrap();
    assert_eq!(label, "See what's new");
    assert!(matches!(action, NewsAction::OpenApp(id) if id.as_str() == "patient-partridge"));
}

#[test]
fn an_item_with_a_link_on_hedgerow_tools_opens_the_link() {
    let mut item = news_item("a", "Vigilant Vole", None, "2026-12-12T00:00:00Z");
    item.link = Some("https://hedgerow.tools/vigilant-vole/".parse().unwrap());
    let slide = &news_slides(&[item], &[], Locale::En)[0];
    let (label, action) = slide.cta.clone().unwrap();
    assert_eq!(label, "Read more");
    assert!(matches!(action, NewsAction::OpenLink(url) if url.path() == "/vigilant-vole/"));
}

#[test]
fn a_link_to_another_host_is_not_offered() {
    let mut item = news_item("a", "Vigilant Vole", None, "2026-12-12T00:00:00Z");
    item.link = Some("https://example.org/x".parse().unwrap());
    assert!(news_slides(&[item], &[], Locale::En)[0].cta.is_none());
}

#[test]
fn an_item_for_an_app_that_the_catalog_does_not_have_has_no_app_link() {
    let item = news_item(
        "a",
        "Vigilant Vole",
        Some("vigilant-vole"),
        "2026-12-12T00:00:00Z",
    );
    assert!(news_slides(&[item], &[], Locale::En)[0].cta.is_none());
}

#[test]
fn no_link_when_the_item_has_neither() {
    let item = news_item("a", "Vigilant Vole", None, "2026-12-12T00:00:00Z");
    assert!(news_slides(&[item], &[], Locale::En)[0].cta.is_none());
}

#[test]
fn the_drawing_is_the_light_one_and_falls_back_to_the_app() {
    let mut app = not_installed("patient-partridge", "Patient Partridge");
    app.entry.illustration = Some(
        serde_json::from_value(serde_json::json!({
            "light": "https://hedgerow.tools/a/light.png",
            "dark": "https://hedgerow.tools/a/dark.png"
        }))
        .unwrap(),
    );
    let mut own = news_item(
        "own",
        "Patient Partridge",
        Some("patient-partridge"),
        "2026-12-12T00:00:00Z",
    );
    own.illustration = Some(
        serde_json::from_value(serde_json::json!({
            "light": "https://hedgerow.tools/n/light.png",
            "dark": "https://hedgerow.tools/n/dark.png"
        }))
        .unwrap(),
    );
    let inherited = news_item(
        "inherited",
        "Patient Partridge",
        Some("patient-partridge"),
        "2026-12-11T00:00:00Z",
    );
    let none = news_item("none", "Vigilant Vole", None, "2026-12-10T00:00:00Z");
    let slides = news_slides(&[own, inherited, none], &[app], Locale::En);
    assert_eq!(
        slides[0].illustration.as_ref().unwrap().path(),
        "/n/light.png"
    );
    assert_eq!(
        slides[1].illustration.as_ref().unwrap().path(),
        "/a/light.png"
    );
    assert!(slides[2].illustration.is_none());
}

#[test]
fn at_most_twelve_slides() {
    let news: Vec<_> = (0..15)
        .map(|i| {
            news_item(
                &format!("n{i}"),
                "Vigilant Vole",
                None,
                &format!("2026-12-{:02}T00:00:00Z", i + 1),
            )
        })
        .collect();
    assert_eq!(news_slides(&news, &[], Locale::En).len(), 12);
}

#[test]
fn the_welcome_slide_has_the_drawing_of_the_hedge_and_no_link() {
    let slide = welcome_slide(Locale::Nb);
    assert_eq!(slide.title, "Velkommen til Hedgerow");
    assert!(slide.cta.is_none());
    assert_eq!(
        slide.illustration.unwrap().as_str(),
        "https://hedgerow.tools/assets/apps/hedgerow-illustration-light.png"
    );
}
