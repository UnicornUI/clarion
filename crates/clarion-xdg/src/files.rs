// SPDX-License-Identifier: GPL-3.0-or-later
//! Bounded and atomic filesystem helpers for configuration and cache files.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;

/// Read a regular file without following a final symlink, with a byte ceiling.
pub fn read_bounded(path: &Path, max: u64) -> io::Result<Vec<u8>> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC | libc::O_NOFOLLOW)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > max {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "not a regular file or larger than the limit",
        ));
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take(max.saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "file grew past the limit while reading",
        ));
    }
    Ok(bytes)
}

pub fn read_text_bounded(path: &Path, max: u64) -> io::Result<String> {
    String::from_utf8(read_bounded(path, max)?)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "not UTF-8"))
}

/// Replace `path` with `bytes` atomically, creating the parent directory.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "path has no parent"))?;
    fs::create_dir_all(parent)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.as_file()
        .set_permissions(fs::Permissions::from_mode(0o600))?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    temp.persist(path).map_err(|error| error.error)?;
    File::open(parent)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn bounded_reader_rejects_symlinks_and_oversized_files() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("target.txt");
        fs::write(&target, b"hello").unwrap();
        let link = root.path().join("link.txt");
        symlink(&target, &link).unwrap();
        assert!(read_bounded(&link, 64).is_err());
        fs::write(root.path().join("large.txt"), [0u8; 65]).unwrap();
        assert!(read_bounded(&root.path().join("large.txt"), 64).is_err());
        assert_eq!(read_bounded(&target, 64).unwrap(), b"hello".to_vec());
    }

    #[test]
    fn atomic_write_creates_private_files_and_replaces_content() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("nested/file.json");
        write_atomic(&path, b"first").unwrap();
        write_atomic(&path, b"second").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"second");
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
}
