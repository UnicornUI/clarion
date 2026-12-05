// SPDX-License-Identifier: GPL-3.0-or-later
//! Versioned, fingerprinted cache envelopes for derived desktop indexes.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::dirs::clarion_cache_dir;
use crate::files::{read_bounded, write_atomic};
use crate::Environment;

pub const CACHE_MAGIC: &str = "clarion.cache";
pub const MAX_CACHE_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CacheDir {
    root: PathBuf,
}

impl CacheDir {
    pub fn from_env(environment: &Environment) -> Option<Self> {
        clarion_cache_dir(environment)
            .ok()
            .map(|root| Self { root })
    }

    pub fn at(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn path(&self) -> &Path {
        &self.root
    }

    /// A single-component file below the cache root.
    pub fn file(&self, name: &str) -> Option<PathBuf> {
        normal_component(name).then(|| self.root.join(name))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CachePolicy {
    Disabled,
    Enabled(CacheDir),
}

impl CachePolicy {
    pub fn from_env(environment: &Environment) -> Self {
        let value = environment
            .get("CLARION_CACHE")
            .map(|value| value.trim().to_ascii_lowercase());
        match value.as_deref() {
            Some("off" | "0" | "false" | "no") => Self::Disabled,
            Some("on" | "1" | "true" | "yes" | "verbose") => CacheDir::from_env(environment)
                .map(Self::Enabled)
                .unwrap_or(Self::Disabled),
            _ if cfg!(debug_assertions) => Self::Disabled,
            _ => CacheDir::from_env(environment)
                .map(Self::Enabled)
                .unwrap_or(Self::Disabled),
        }
    }

    pub fn cache(&self) -> Option<&CacheDir> {
        match self {
            Self::Disabled => None,
            Self::Enabled(cache) => Some(cache),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SourceKind {
    File,
    Directory,
}

/// Metadata captured before a source is parsed. A cache payload describes the
/// exact source state it was built from, never a later re-stat.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceStamp {
    pub path: PathBuf,
    pub kind: SourceKind,
    pub size: u64,
    pub mtime_secs: i64,
    pub mtime_nanos: u32,
    pub ctime_secs: i64,
    pub ctime_nanos: u32,
    pub dev: u64,
    pub inode: u64,
    pub content_hash: Option<String>,
}

impl SourceStamp {
    pub fn file(path: &Path) -> io::Result<Self> {
        let metadata = fs::metadata(path)?;
        if !metadata.is_file() {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "not a file"));
        }
        Ok(Self::from_metadata(path, SourceKind::File, &metadata, None))
    }

    pub fn directory(path: &Path) -> io::Result<Self> {
        let metadata = fs::metadata(path)?;
        if !metadata.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "not a directory",
            ));
        }
        Ok(Self::from_metadata(
            path,
            SourceKind::Directory,
            &metadata,
            None,
        ))
    }

    pub fn file_hashed(path: &Path, max: u64) -> io::Result<Self> {
        let bytes = read_bounded(path, max)?;
        let hash = format!("{:x}", Sha256::digest(&bytes));
        let metadata = fs::metadata(path)?;
        if !metadata.is_file() {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "not a file"));
        }
        Ok(Self::from_metadata(
            path,
            SourceKind::File,
            &metadata,
            Some(hash),
        ))
    }

    fn from_metadata(
        path: &Path,
        kind: SourceKind,
        metadata: &fs::Metadata,
        content_hash: Option<String>,
    ) -> Self {
        Self {
            path: path.to_path_buf(),
            kind,
            size: metadata.len(),
            mtime_secs: metadata.mtime(),
            mtime_nanos: metadata.mtime_nsec().clamp(0, 999_999_999) as u32,
            ctime_secs: metadata.ctime(),
            ctime_nanos: metadata.ctime_nsec().clamp(0, 999_999_999) as u32,
            dev: metadata.dev(),
            inode: metadata.ino(),
            content_hash,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CacheMeta {
    pub magic: String,
    pub schema: u32,
    pub algorithm: u32,
    pub producer: String,
    pub producer_version: String,
    pub target: String,
    pub created_at: u64,
    pub inputs: BTreeMap<String, Value>,
}

impl CacheMeta {
    pub fn new(schema: u32, algorithm: u32, producer: &str, producer_version: &str) -> Self {
        Self {
            magic: CACHE_MAGIC.to_owned(),
            schema,
            algorithm,
            producer: producer.to_owned(),
            producer_version: producer_version.to_owned(),
            target: target(),
            created_at: unix_millis(),
            inputs: BTreeMap::new(),
        }
    }

    pub fn matches(
        &self,
        schema: u32,
        algorithm: u32,
        producer: &str,
        inputs: &BTreeMap<String, Value>,
    ) -> bool {
        self.magic == CACHE_MAGIC
            && self.schema == schema
            && self.algorithm == algorithm
            && self.producer == producer
            && self.target == target()
            && &self.inputs == inputs
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CacheEnvelope<T> {
    pub meta: CacheMeta,
    pub payload: T,
}

impl<T> CacheEnvelope<T> {
    pub fn new(meta: CacheMeta, payload: T) -> Self {
        Self { meta, payload }
    }
}

pub fn read<T: DeserializeOwned>(path: &Path, max: u64) -> Option<CacheEnvelope<T>> {
    let bytes = read_bounded(path, max).ok()?;
    let envelope = serde_json::from_slice::<CacheEnvelope<T>>(&bytes).ok()?;
    (envelope.meta.magic == CACHE_MAGIC).then_some(envelope)
}

pub fn write<T: Serialize>(path: &Path, envelope: &CacheEnvelope<T>, max: u64) -> io::Result<()> {
    let bytes = serde_json::to_vec(envelope).map_err(io::Error::other)?;
    if bytes.len() as u64 > max {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "cache payload larger than the limit",
        ));
    }
    write_atomic(path, &bytes)
}

pub fn target() -> String {
    format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH)
}

pub fn unix_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0)
}

fn normal_component(value: &str) -> bool {
    let mut components = Path::new(value).components();
    matches!(components.next(), Some(Component::Normal(_))) && components.next().is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Payload {
        apps: Vec<String>,
    }

    fn envelope() -> CacheEnvelope<Payload> {
        let mut meta = CacheMeta::new(1, 2, "test", "0.1.0");
        meta.inputs
            .insert("roots".into(), serde_json::json!(["/usr/share"]));
        CacheEnvelope::new(
            meta,
            Payload {
                apps: vec!["a.desktop".into()],
            },
        )
    }

    #[test]
    fn round_trips_an_envelope_and_checks_the_magic() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("cache.json");
        write(&path, &envelope(), MAX_CACHE_BYTES).unwrap();
        let loaded = read::<Payload>(&path, MAX_CACHE_BYTES).unwrap();
        assert_eq!(loaded.payload, envelope().payload);
        assert!(loaded.meta.matches(1, 2, "test", &envelope().meta.inputs));

        let mut value: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        value["meta"]["magic"] = "other".into();
        fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        assert!(read::<Payload>(&path, MAX_CACHE_BYTES).is_none());
    }

    #[test]
    fn rejects_oversized_and_truncated_payloads() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("cache.json");
        write(&path, &envelope(), MAX_CACHE_BYTES).unwrap();
        assert!(read::<Payload>(&path, 4).is_none());
        fs::write(&path, b"{").unwrap();
        assert!(read::<Payload>(&path, MAX_CACHE_BYTES).is_none());
    }

    #[test]
    fn source_stamps_change_with_content_and_expose_a_hash() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("entry.desktop");
        fs::write(&path, b"[Desktop Entry]\nName=A\n").unwrap();
        let first = SourceStamp::file(&path).unwrap();
        let hashed = SourceStamp::file_hashed(&path, 1024).unwrap();
        assert!(hashed.content_hash.is_some());
        fs::write(&path, b"[Desktop Entry]\nName=B\n").unwrap();
        let second = SourceStamp::file(&path).unwrap();
        assert_ne!(first, second);
        let changed_hash = SourceStamp::file_hashed(&path, 1024).unwrap();
        assert_ne!(hashed.content_hash, changed_hash.content_hash);
    }

    #[test]
    fn cache_files_cannot_escape_the_root() {
        let cache = CacheDir::at(PathBuf::from("/tmp/cache"));
        assert!(cache.file("catalog.json").is_some());
        assert!(cache.file("../catalog.json").is_none());
        assert!(cache.file("dir/catalog.json").is_none());
    }

    #[test]
    fn debug_builds_keep_the_cache_off_unless_asked() {
        let env = Environment::new();
        assert_eq!(CachePolicy::from_env(&env), CachePolicy::Disabled);
        let env = [("CLARION_CACHE".into(), "off".into())].into();
        assert_eq!(CachePolicy::from_env(&env), CachePolicy::Disabled);
    }
}
