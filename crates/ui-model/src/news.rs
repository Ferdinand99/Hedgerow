//! The slides of the news carousel.

use hedgerow_backend::{is_homepage_url, AppCard, HEDGEROW_ILLUSTRATION_URL};
use hedgerow_catalog::{AppId, NewsItem, MAX_NEWS_ITEMS};
use url::Url;

use crate::cards::pick;
use crate::i18n::{t, tf, Locale};

/// What a click on the link of a slide does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NewsAction {
    /// Open the page of an app in the launcher.
    OpenApp(AppId),
    /// Open an address on hedgerow.tools in the browser.
    OpenLink(Url),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewsSlide {
    pub id: String,
    /// `NEW IN HEDGEROW · Patient Partridge`.
    pub eyebrow: String,
    pub title: String,
    pub text: String,
    /// The text of the link and what it does; both or neither.
    pub cta: Option<(String, NewsAction)>,
    /// The drawing in its light variant (it is shown on paper in both themes).
    pub illustration: Option<Url>,
}

/// The slides for the news of the catalog, newest first, at most [`MAX_NEWS_ITEMS`]. The link
/// of a slide opens the page of the app when the catalog has the app, else the address of the
/// news item when it is a page on hedgerow.tools, else there is no link.
pub fn news_slides(news: &[NewsItem], apps: &[AppCard], locale: Locale) -> Vec<NewsSlide> {
    let mut items: Vec<&NewsItem> = news.iter().collect();
    items.sort_by_key(|item| std::cmp::Reverse(item.published_at));
    items.truncate(MAX_NEWS_ITEMS);
    items
        .into_iter()
        .map(|item| {
            let app = item
                .app_id
                .as_ref()
                .and_then(|id| apps.iter().find(|card| &card.entry.id == id));
            let cta = match (app, &item.link) {
                (Some(card), _) => Some((
                    t(locale, "news.cta_app").to_string(),
                    NewsAction::OpenApp(card.entry.id.clone()),
                )),
                (None, Some(link)) if is_homepage_url(link) => Some((
                    t(locale, "news.cta_link").to_string(),
                    NewsAction::OpenLink(link.clone()),
                )),
                _ => None,
            };
            let illustration = item
                .illustration
                .as_ref()
                .or_else(|| app.and_then(|card| card.entry.illustration.as_ref()))
                .map(|i| i.light.clone());
            NewsSlide {
                id: item.id.clone(),
                eyebrow: tf(locale, "news.eyebrow", &[("app", &item.app_name)]),
                title: pick(&item.title, locale).to_string(),
                text: pick(&item.text, locale).to_string(),
                cta,
                illustration,
            }
        })
        .collect()
}

/// What the banner shows when the catalog has no news: a welcome with the drawing of the hedge.
pub fn welcome_slide(locale: Locale) -> NewsSlide {
    NewsSlide {
        id: "welcome".into(),
        eyebrow: t(locale, "news.welcome.eyebrow").to_string(),
        title: t(locale, "news.welcome.title").to_string(),
        text: t(locale, "news.welcome.text").to_string(),
        cta: None,
        illustration: Url::parse(HEDGEROW_ILLUSTRATION_URL).ok(),
    }
}
