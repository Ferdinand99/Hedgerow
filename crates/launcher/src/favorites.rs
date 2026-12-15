//! Local favorites contain only catalog app IDs.

use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use gpui::{App, Global};
use hedgerow_backend::{read_limited, write_atomic, AppId};

use crate::local_storage::{self, Problem, Store as LocalStore};
use crate::model::LauncherModel;

const LIMIT: usize = 50;

struct Favorites {
    path: PathBuf,
    ids: Vec<AppId>,
}

impl Global for Favorites {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub id: AppId,
    pub title: String,
    pub can_open: bool,
    pub missing: bool,
}

impl Favorites {
    fn load(path: PathBuf) -> io::Result<Self> {
        let ids: Vec<AppId> = match read_limited(&path, 16 * 1024) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(error) if error.kind() == ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(error),
        };
        if ids.len() > LIMIT
            || ids
                .iter()
                .enumerate()
                .any(|(index, id)| ids[..index].contains(id))
        {
            return Err(io::Error::new(ErrorKind::InvalidData, "too many favorites"));
        }
        Ok(Self { path, ids })
    }

    fn toggle(&mut self, id: &AppId) -> io::Result<()> {
        let mut ids = self.ids.clone();
        if let Some(position) = ids.iter().position(|existing| existing == id) {
            ids.remove(position);
        } else {
            if ids.len() >= LIMIT {
                return Err(io::Error::other("too many favorites"));
            }
            ids.push(id.clone());
        }
        self.save(ids)
    }

    fn remove(&mut self, id: &AppId) -> io::Result<()> {
        let mut ids = self.ids.clone();
        if let Some(position) = ids.iter().position(|existing| existing == id) {
            ids.remove(position);
            self.save(ids)?;
        }
        Ok(())
    }

    fn move_by(&mut self, id: &AppId, offset: isize) -> io::Result<()> {
        let Some(position) = self.ids.iter().position(|existing| existing == id) else {
            return Ok(());
        };
        let Some(next) = position
            .checked_add_signed(offset)
            .filter(|next| *next < self.ids.len())
        else {
            return Ok(());
        };
        let mut ids = self.ids.clone();
        ids.swap(position, next);
        self.save(ids)
    }

    fn save(&mut self, ids: Vec<AppId>) -> io::Result<()> {
        write_atomic(&self.path, &serde_json::to_vec_pretty(&ids)?)?;
        self.ids = ids;
        Ok(())
    }
}

pub fn setup(directory: &Path, cx: &mut App) {
    match Favorites::load(directory.join(LocalStore::Favorites.file_name())) {
        Ok(store) => {
            local_storage::report(LocalStore::Favorites, None, cx);
            cx.set_global(store);
        }
        Err(error) => {
            local_storage::report(LocalStore::Favorites, Some(Problem::Read), cx);
            eprintln!("hedgerow: favorites could not be read: {error}");
        }
    }
}

pub fn contains(id: &AppId, cx: &App) -> Option<bool> {
    ids(cx).map(|ids| ids.contains(id))
}

fn ids(cx: &App) -> Option<&Vec<AppId>> {
    cx.try_global::<Favorites>().map(|favorites| &favorites.ids)
}

pub fn can_open(model: &LauncherModel, id: &AppId) -> bool {
    model.card(id).is_some_and(|card| card.view.actions.open)
        && !model.open_or_uninstall_blocked(id)
}

pub fn missing(model: &LauncherModel, id: &AppId) -> bool {
    model
        .state
        .as_ref()
        .is_some_and(|state| state.catalog.is_some())
        && model.card(id).is_none()
}

pub fn links(model: &LauncherModel, cx: &App) -> Vec<Link> {
    ids(cx)
        .into_iter()
        .flatten()
        .map(|id| Link {
            id: id.clone(),
            title: model.app_name(id),
            can_open: can_open(model, id),
            missing: missing(model, id),
        })
        .collect()
}

pub fn toggle(id: &AppId, cx: &mut App) -> io::Result<()> {
    change(cx, |favorites| favorites.toggle(id))
}

pub fn move_by(id: &AppId, offset: isize, cx: &mut App) -> io::Result<()> {
    change(cx, |favorites| favorites.move_by(id, offset))
}

pub fn remove(id: &AppId, cx: &mut App) -> io::Result<()> {
    change(cx, |favorites| favorites.remove(id))
}

fn change(cx: &mut App, edit: impl FnOnce(&mut Favorites) -> io::Result<()>) -> io::Result<()> {
    if cx.try_global::<Favorites>().is_none() {
        return Err(io::Error::other("favorites unavailable"));
    }
    let result = edit(cx.global_mut::<Favorites>());
    local_storage::report(
        LocalStore::Favorites,
        result.as_ref().err().map(|_| Problem::Write),
        cx,
    );
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_arrays_are_read_and_reordered_as_written() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("favorite-apps.json");
        write_atomic(&path, br#"["newt","partridge"]"#).unwrap();
        let id = AppId::new("partridge").unwrap();
        let mut favorites = Favorites::load(path.clone()).unwrap();
        favorites.move_by(&id, -1).unwrap();
        assert_eq!(Favorites::load(path).unwrap().ids.first(), Some(&id));
    }

    #[test]
    fn favorite_ids_survive_reopening_and_failed_writes_preserve_them() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("favorite-apps.json");
        let id = AppId::new("newt").unwrap();
        let mut favorites = Favorites::load(path.clone()).unwrap();
        favorites.toggle(&id).unwrap();
        let mut reopened = Favorites::load(path.clone()).unwrap();
        assert!(reopened.ids.contains(&id));
        reopened.path = dir.path().join("unavailable").join("file");
        assert!(reopened.toggle(&id).is_err());
        assert!(reopened.ids.contains(&id));
        favorites.toggle(&id).unwrap();
        assert!(!Favorites::load(path).unwrap().ids.contains(&id));
    }
}
