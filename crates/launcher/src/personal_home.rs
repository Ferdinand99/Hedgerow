//! Bounded local activity for the Home page.

use std::{
    collections::BTreeMap,
    io::{self, ErrorKind},
    path::{Path, PathBuf},
};

use gpui::{App, Global};
use hedgerow_backend::{read_limited, write_atomic, AppId, LauncherState};
use hedgerow_catalog::NewsItem;
use serde::{Deserialize, Serialize};

use crate::local_storage::{self, Problem, Store};

const RECENT_LIMIT: usize = 24;
const NEWS_LIMIT: usize = 50;

#[derive(Clone, Default, Serialize, Deserialize)]
struct Activity {
    recent: Vec<AppId>,
    read_news: BTreeMap<AppId, String>,
}

impl Activity {
    fn opened(&mut self, id: AppId) {
        self.recent.retain(|previous| previous != &id);
        self.recent.insert(0, id);
        self.recent.truncate(RECENT_LIMIT);
    }

    fn read(&mut self, id: AppId, news: &NewsItem) {
        if self.read_news.len() >= NEWS_LIMIT && !self.read_news.contains_key(&id) {
            self.read_news.pop_first();
        }
        self.read_news.insert(id, news.id.clone());
    }

    fn validate(&self) -> io::Result<()> {
        if self.recent.len() <= RECENT_LIMIT
            && self.read_news.len() <= NEWS_LIMIT
            && self.read_news.values().all(|id| id.len() <= 40)
        {
            Ok(())
        } else {
            Err(io::Error::new(
                ErrorKind::InvalidData,
                "invalid Home activity",
            ))
        }
    }
}

struct HomeStore {
    path: PathBuf,
    activity: Activity,
}

impl Global for HomeStore {}

impl HomeStore {
    fn load(path: PathBuf) -> io::Result<Self> {
        let activity: Activity = match read_limited(&path, 16 * 1024) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(error) if error.kind() == ErrorKind::NotFound => Activity::default(),
            Err(error) => return Err(error),
        };
        activity.validate()?;
        Ok(Self { path, activity })
    }
}

pub fn setup(directory: &Path, cx: &mut App) {
    match HomeStore::load(directory.join(Store::Home.file_name())) {
        Ok(store) => {
            cx.set_global(store);
            local_storage::report(Store::Home, None, cx);
        }
        Err(error) => {
            eprintln!("hedgerow: Home activity could not be read: {error}");
            local_storage::report(Store::Home, Some(Problem::Read), cx);
        }
    }
}

fn edit(cx: &mut App, update: impl FnOnce(&mut Activity)) {
    let Some(store) = cx.try_global::<HomeStore>() else {
        return;
    };
    let mut activity = store.activity.clone();
    update(&mut activity);
    let result = serde_json::to_vec(&activity)
        .map_err(io::Error::from)
        .and_then(|bytes| write_atomic(&store.path, &bytes));
    let problem = match result {
        Ok(()) => {
            cx.global_mut::<HomeStore>().activity = activity;
            None
        }
        Err(error) => {
            eprintln!("hedgerow: Home activity could not be saved: {error}");
            Some(Problem::Write)
        }
    };
    local_storage::report(Store::Home, problem, cx);
}

pub fn opened(id: AppId, cx: &mut App) {
    edit(cx, |activity| activity.opened(id));
}

pub fn read(id: AppId, news: &NewsItem, cx: &mut App) {
    if cx
        .try_global::<HomeStore>()
        .and_then(|store| store.activity.read_news.get(&id))
        == Some(&news.id)
    {
        return;
    }
    edit(cx, |activity| activity.read(id, news));
}

pub fn recent(cx: &App) -> &[AppId] {
    cx.try_global::<HomeStore>()
        .map_or(&[], |store| store.activity.recent.as_slice())
}

pub fn latest_for<'a>(state: &'a LauncherState, id: &AppId) -> Option<&'a NewsItem> {
    state
        .news
        .iter()
        .filter(|news| news.app_id.as_ref() == Some(id))
        .max_by_key(|news| news.published_at)
}

pub fn is_unread(id: &AppId, news: &NewsItem, cx: &App) -> bool {
    cx.try_global::<HomeStore>()
        .is_some_and(|store| store.activity.read_news.get(id) != Some(&news.id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reopens_deduplicated_recent_apps_in_most_recent_order() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("home.json");
        let a = AppId::new("newt").unwrap();
        let b = AppId::new("partridge").unwrap();
        let mut activity = Activity::default();
        for id in [&a, &b, &a] {
            activity.opened(id.clone());
        }
        write_atomic(&path, &serde_json::to_vec(&activity).unwrap()).unwrap();
        assert_eq!(HomeStore::load(path).unwrap().activity.recent, vec![a, b]);
    }
}
