// SPDX-License-Identifier: GPL-3.0-or-later
//! Versioned per-file cache for the application catalog.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

use clarion_xdg::cache::{self, CacheDir, CacheEnvelope, CacheMeta, SourceStamp, MAX_CACHE_BYTES};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use walkdir::WalkDir;

use crate::{data_roots, locale_candidates, AppCatalog, CachedEntry};

const SCHEMA: u32 = 6;
const ALGORITHM: u32 = 1;
const PRODUCER: &str = "clarion-app-catalog";
const FILE: &str = "app-catalog.json";

#[derive(Serialize, Deserialize)]
struct CachedCatalog {
    entries: Vec<CachedEntry>,
    skipped: Vec<SourceStamp>,
}

impl AppCatalog {
    /// Reuse unchanged desktop files from the validated cache, then refresh the
    /// cache. Cache I/O is best-effort and never fails the catalog.
    pub fn load_with_cache(
        environment: &clarion_xdg::Environment,
        cache: Option<&CacheDir>,
    ) -> anyhow::Result<Self> {
        let Some(cache) = cache else {
            return Self::load(environment);
        };
        let Some(path) = cache.file(FILE) else {
            return Self::load(environment);
        };
        let inputs = cache_inputs(environment);
        let sources = source_stamps(environment);
        let loaded: Option<(Vec<CachedEntry>, Vec<SourceStamp>)> =
            cache::read::<CachedCatalog>(&path, MAX_CACHE_BYTES)
                .filter(|envelope| envelope.meta.matches(SCHEMA, ALGORITHM, PRODUCER, &inputs))
                .map(|envelope| (envelope.payload.entries, envelope.payload.skipped));
        let cache_loaded = loaded.is_some();
        let (cached, cached_skipped): (HashMap<PathBuf, CachedEntry>, Vec<SourceStamp>) = loaded
            .map(|(entries, skipped)| {
                (
                    entries
                        .into_iter()
                        .map(|entry| (entry.stamp.path.clone(), entry))
                        .collect(),
                    skipped,
                )
            })
            .unwrap_or_default();
        if cache_loaded && cache_complete(&cached, &cached_skipped, &sources) {
            let apps = cached
                .values()
                .filter_map(|entry| entry.app.clone())
                .collect();
            return Ok(Self::from_apps(apps));
        }
        let mut entries = Vec::new();
        let mut skipped = Vec::new();
        let catalog =
            Self::load_with_reuse(environment, &cached, &sources, &mut entries, &mut skipped)?;
        for (path, stamp) in &sources {
            if !entries.iter().any(|entry| &entry.stamp.path == path)
                && !skipped.iter().any(|entry| &entry.path == path)
            {
                skipped.push(stamp.clone());
            }
        }
        let mut meta = CacheMeta::new(SCHEMA, ALGORITHM, PRODUCER, env!("CARGO_PKG_VERSION"));
        meta.inputs = inputs;
        let envelope = CacheEnvelope::new(meta, CachedCatalog { entries, skipped });
        let _ = cache::write(&path, &envelope, MAX_CACHE_BYTES);
        Ok(catalog)
    }
}

fn cache_complete(
    cached: &HashMap<PathBuf, CachedEntry>,
    skipped: &[SourceStamp],
    sources: &HashMap<PathBuf, SourceStamp>,
) -> bool {
    cached.len() + skipped.len() == sources.len()
        && sources.iter().all(|(path, stamp)| {
            cached.get(path).is_some_and(|entry| &entry.stamp == stamp)
                || skipped
                    .iter()
                    .any(|entry| &entry.path == path && entry == stamp)
        })
}

fn cache_inputs(environment: &clarion_xdg::Environment) -> BTreeMap<String, Value> {
    let mut inputs = BTreeMap::new();
    let roots: Vec<PathBuf> = data_roots(environment);
    inputs.insert(
        "roots".into(),
        json!(roots
            .iter()
            .map(|path| path.to_string_lossy().into_owned())
            .collect::<Vec<_>>()),
    );
    inputs.insert("locales".into(), json!(locale_candidates(environment)));
    let desktops: Vec<String> = environment
        .get("XDG_CURRENT_DESKTOP")
        .map(String::as_str)
        .unwrap_or("clarion")
        .split(':')
        .map(str::to_owned)
        .collect();
    inputs.insert("desktops".into(), json!(desktops));
    inputs
}

fn source_stamps(environment: &clarion_xdg::Environment) -> HashMap<PathBuf, SourceStamp> {
    let mut stamps = HashMap::new();
    for root in data_roots(environment) {
        let directory = root.join("applications");
        let mut files = WalkDir::new(&directory)
            .follow_links(false)
            .into_iter()
            .filter_map(Result::ok)
            .filter(|entry| !entry.file_type().is_dir())
            .map(|entry| entry.into_path())
            .filter(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "desktop")
            })
            .collect::<Vec<_>>();
        files.sort();
        for path in files {
            if let Ok(stamp) = SourceStamp::file(&path) {
                stamps.insert(path, stamp);
            }
        }
    }
    stamps
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn fixture(root: &std::path::Path, name: &str) -> clarion_xdg::Environment {
        let data = root.join("data");
        let applications = data.join("applications");
        fs::create_dir_all(&applications).unwrap();
        fs::write(
            applications.join("sample.desktop"),
            format!("[Desktop Entry]\nType=Application\nDBusActivatable=true\nName={name}\n"),
        )
        .unwrap();
        [
            ("HOME".into(), root.to_string_lossy().into_owned()),
            ("XDG_DATA_HOME".into(), data.to_string_lossy().into_owned()),
            (
                "XDG_DATA_DIRS".into(),
                root.join("system").to_string_lossy().into_owned(),
            ),
        ]
        .into()
    }

    #[test]
    fn a_snapshot_is_reused_and_refreshed_when_a_desktop_file_changes() {
        let root = tempfile::tempdir().unwrap();
        let env = fixture(root.path(), "Alpha");
        let cache = CacheDir::at(root.path().join("cache"));
        let first = AppCatalog::load_with_cache(&env, Some(&cache)).unwrap();
        assert_eq!(first.apps()[0].name, "Alpha");
        assert!(cache.file(FILE).unwrap().is_file());

        let second = AppCatalog::load_with_cache(&env, Some(&cache)).unwrap();
        assert_eq!(second.apps()[0].name, "Alpha");

        fs::write(
            root.path().join("data/applications/sample.desktop"),
            "[Desktop Entry]\nType=Application\nDBusActivatable=true\nName=Beta\n",
        )
        .unwrap();
        let third = AppCatalog::load_with_cache(&env, Some(&cache)).unwrap();
        assert_eq!(third.apps()[0].name, "Beta");
    }

    #[test]
    fn unchanged_desktop_files_are_reused_and_changed_ones_reread() {
        let root = tempfile::tempdir().unwrap();
        let env = fixture(root.path(), "Alpha");
        let applications = root.path().join("data/applications");
        fs::write(
            applications.join("other.desktop"),
            "[Desktop Entry]\nType=Application\nDBusActivatable=true\nName=Other\n",
        )
        .unwrap();
        let cache = CacheDir::at(root.path().join("cache"));
        let before = crate::desktop_reads();
        AppCatalog::load_with_cache(&env, Some(&cache)).unwrap();
        assert_eq!(crate::desktop_reads() - before, 2);

        let before = crate::desktop_reads();
        AppCatalog::load_with_cache(&env, Some(&cache)).unwrap();
        assert_eq!(crate::desktop_reads(), before);

        fs::write(
            applications.join("sample.desktop"),
            "[Desktop Entry]\nType=Application\nDBusActivatable=true\nName=Beta\n",
        )
        .unwrap();
        let before = crate::desktop_reads();
        let catalog = AppCatalog::load_with_cache(&env, Some(&cache)).unwrap();
        assert_eq!(crate::desktop_reads() - before, 1);
        assert!(catalog.apps().iter().any(|app| app.name == "Beta"));
        assert!(catalog.apps().iter().any(|app| app.name == "Other"));
    }

    #[test]
    fn deterministic_filters_are_cached_and_invalidated_by_a_rewrite() {
        let root = tempfile::tempdir().unwrap();
        let env = fixture(root.path(), "Alpha");
        let hidden = root.path().join("data/applications/hidden.desktop");
        fs::write(
            &hidden,
            "[Desktop Entry]\nType=Application\nHidden=true\nName=Hidden\n",
        )
        .unwrap();
        let cache = CacheDir::at(root.path().join("cache"));
        let before = crate::desktop_reads();
        let first = AppCatalog::load_with_cache(&env, Some(&cache)).unwrap();
        assert_eq!(crate::desktop_reads() - before, 2);
        assert_eq!(first.apps().len(), 1);

        let before = crate::desktop_reads();
        let second = AppCatalog::load_with_cache(&env, Some(&cache)).unwrap();
        assert_eq!(crate::desktop_reads(), before);
        assert_eq!(second.apps().len(), 1);

        fs::write(
            &hidden,
            "[Desktop Entry]\nType=Application\nDBusActivatable=true\nName=Visible\n",
        )
        .unwrap();
        let before = crate::desktop_reads();
        let third = AppCatalog::load_with_cache(&env, Some(&cache)).unwrap();
        assert_eq!(crate::desktop_reads() - before, 1);
        assert!(third.apps().iter().any(|app| app.name == "Visible"));
    }

    #[test]
    fn a_corrupt_snapshot_is_ignored() {
        let root = tempfile::tempdir().unwrap();
        let env = fixture(root.path(), "Alpha");
        let cache = CacheDir::at(root.path().join("cache"));
        let path = cache.file(FILE).unwrap();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, b"{").unwrap();
        let catalog = AppCatalog::load_with_cache(&env, Some(&cache)).unwrap();
        assert_eq!(catalog.apps()[0].name, "Alpha");
    }
}
