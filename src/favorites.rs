//! Pinned results for the empty search box: apps, web pages, Settings pages, folders,
//! repos, anything with a stable target. Ctrl+D pins or unpins; order and names are
//! yours. Stored in %APPDATA%\SlothSearch\favorites.json.

use serde::{Deserialize, Serialize};

use crate::model::{Item, Kind, Target, target_key};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Favorite {
    pub kind: Kind,
    pub title: String,
    pub subtitle: String,
    pub target: Target,
}

#[derive(Default, Serialize, Deserialize)]
pub struct Favorites {
    #[serde(skip)]
    pub storage: crate::util::JsonFile,
    pub items: Vec<Favorite>,
}

fn path() -> std::path::PathBuf {
    crate::util::data_dir().join("favorites.json")
}

/// A web address without the scheme or a trailing slash: "devduck.drhalto.com".
pub fn short_url(url: &str) -> String {
    let u = url.split_once("://").map_or(url, |(_, r)| r);
    u.trim_end_matches('/').to_string()
}

impl Favorites {
    pub fn load() -> Favorites {
        let (mut data, storage) = crate::util::JsonFile::load::<Self>(path());
        data.storage = storage;
        data
    }

    /// Publish the edited list only after the replacement reached disk.
    fn replace(&mut self, items: Vec<Favorite>) -> Result<(), String> {
        let edited = Self { items, ..Default::default() };
        self.storage.save(&edited)?;
        self.items = edited.items;
        Ok(())
    }

    pub fn position(&self, item: &Item) -> Option<usize> {
        let key = item.key()?;
        self.items.iter().position(|f| target_key(&f.target).as_deref() == Some(key.as_str()))
    }

    pub fn contains(&self, item: &Item) -> bool {
        self.position(item).is_some()
    }

    /// Pins or unpins; returns true when it's now pinned.
    pub fn toggle(&mut self, item: &Item) -> Result<bool, String> {
        let mut items = self.items.clone();
        if let Some(i) = self.position(item) {
            items.remove(i);
            self.replace(items)?;
            return Ok(false);
        }
        if item.key().is_none() {
            return Err("This result cannot be pinned".into());
        }
        let (title, subtitle) = match &item.target {
            Target::Url { url } if !url.starts_with("everything:") => (short_url(url), "Web page".to_string()),
            Target::Path { path, .. } => (item.title.clone(), crate::util::tilde(crate::util::parent(path))),
            _ => (item.title.clone(), item.subtitle.clone()),
        };
        items.push(Favorite { kind: item.kind, title, subtitle, target: item.target.clone() });
        self.replace(items)?;
        Ok(true)
    }

    pub fn move_by(&mut self, item: &Item, delta: isize) -> Result<(), String> {
        let Some(i) = self.position(item) else { return Ok(()) };
        let j = (i as isize + delta).clamp(0, self.items.len() as isize - 1) as usize;
        if i != j {
            let mut items = self.items.clone();
            items.swap(i, j);
            self.replace(items)?;
        }
        Ok(())
    }

    pub fn rename(&mut self, item: &Item, title: &str) -> Result<bool, String> {
        let title = title.trim();
        if let (Some(i), false) = (self.position(item), title.is_empty()) {
            let mut items = self.items.clone();
            items[i].title = title.to_string();
            self.replace(items)?;
            Ok(true)
        } else {
            Ok(false)
        }
    }
}
