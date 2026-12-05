// SPDX-License-Identifier: GPL-3.0-or-later
//! File MIME, Finder-style tags and freedesktop thumbnail lookup.

use std::fs;
use std::path::Path;
use std::time::UNIX_EPOCH;

pub const FILE_THUMBNAIL_BUCKETS: [&str; 4] = ["x-large", "large", "normal", "xx-large"];
pub const GALLERY_THUMBNAIL_BUCKETS: [&str; 3] = ["large", "x-large", "normal"];

pub fn raw_mime(path: &Path) -> Option<String> {
    mime_guess::from_path(path)
        .first_raw()
        .map(str::to_owned)
}

pub fn path_mime(path: &Path) -> Option<String> {
    if path.as_os_str().as_encoded_bytes().contains(&0) {
        return None;
    }
    if fs::metadata(path)
        .ok()
        .is_some_and(|metadata| metadata.is_dir())
    {
        return Some("inode/directory".into());
    }
    Some(
        raw_mime(path)
            .unwrap_or_else(|| "application/octet-stream".into())
            .to_ascii_lowercase(),
    )
}

pub fn app_supports_mime(declared: &[String], mime: &str) -> bool {
    let mime = mime.to_ascii_lowercase();
    let (kind, _) = mime.split_once('/').unwrap_or((mime.as_str(), ""));
    declared.iter().any(|supported| {
        let supported = supported.to_ascii_lowercase();
        supported == mime
            || supported == "*/*"
            || (supported.ends_with("/*")
                && supported
                    .strip_suffix("/*")
                    .is_some_and(|prefix| prefix == kind))
    })
}

pub fn tags(path: &Path) -> Vec<String> {
    let Some(raw) = read_xattr(path, "user.xdg.tags") else {
        return Vec::new();
    };
    parse_tags(&String::from_utf8_lossy(&raw))
}

pub fn parse_tags(raw: &str) -> Vec<String> {
    let mut tags: Vec<String> = Vec::new();
    for tag in raw.split(',').map(str::trim).filter(|tag| !tag.is_empty()) {
        if tags.iter().any(|seen| seen == tag) {
            continue;
        }
        tags.push(tag.to_owned());
        if tags.len() >= 8 {
            break;
        }
    }
    tags
}

fn read_xattr(path: &Path, name: &str) -> Option<Vec<u8>> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let name = std::ffi::CString::new(name).ok()?;
    let size = unsafe { libc::getxattr(path.as_ptr(), name.as_ptr(), std::ptr::null_mut(), 0) };
    if size <= 0 {
        return None;
    }
    let mut buffer = vec![0u8; size as usize];
    let read = unsafe {
        libc::getxattr(
            path.as_ptr(),
            name.as_ptr(),
            buffer.as_mut_ptr().cast(),
            buffer.len(),
        )
    };
    if read < 0 {
        return None;
    }
    buffer.truncate(read as usize);
    Some(buffer)
}

/// The desktop's cached preview for `path`, checking the requested buckets in
/// order. `cache_home` is `$XDG_CACHE_HOME`, not the thumbnails subdirectory.
pub fn lookup_thumbnail(cache_home: &Path, path: &Path, buckets: &[&str]) -> Option<Vec<u8>> {
    let hash = md5_hex(file_uri(path)?.as_bytes());
    let modified = fs::metadata(path)
        .ok()
        .and_then(|metadata| metadata.modified().ok())
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|age| age.as_secs());
    for bucket in buckets {
        let file = cache_home
            .join("thumbnails")
            .join(bucket)
            .join(format!("{hash}.png"));
        let Ok(bytes) = fs::read(&file) else {
            continue;
        };
        if let Some(stored) = png_text(&bytes, "Thumb::MTime") {
            if stored.trim().parse::<u64>().ok() != modified {
                continue;
            }
        }
        return Some(bytes);
    }
    None
}

fn file_uri(path: &Path) -> Option<String> {
    use std::os::unix::ffi::OsStrExt;
    let mut uri = String::from("file://");
    for byte in path.as_os_str().as_bytes() {
        let character = *byte as char;
        if byte.is_ascii_alphanumeric() || matches!(character, '-' | '.' | '_' | '~' | '/') {
            uri.push(character);
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
    Some(uri)
}

fn png_text(bytes: &[u8], keyword: &str) -> Option<String> {
    const SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    if bytes.len() < 8 || &bytes[..8] != SIGNATURE {
        return None;
    }
    let mut offset = 8;
    while offset + 8 <= bytes.len() {
        let length = u32::from_be_bytes(bytes[offset..offset + 4].try_into().ok()?) as usize;
        let kind = &bytes[offset + 4..offset + 8];
        let start = offset + 8;
        let end = start.checked_add(length)?;
        if end > bytes.len() {
            return None;
        }
        if kind == b"tEXt" {
            let data = &bytes[start..end];
            if let Some(split) = data.iter().position(|byte| *byte == 0) {
                if &data[..split] == keyword.as_bytes() {
                    return Some(String::from_utf8_lossy(&data[split + 1..]).into_owned());
                }
            }
        }
        if kind == b"IDAT" || kind == b"IEND" {
            return None;
        }
        offset = end + 4;
    }
    None
}

fn md5_hex(bytes: &[u8]) -> String {
    let digest = md5(bytes);
    let mut out = String::with_capacity(32);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

fn md5(input: &[u8]) -> [u8; 16] {
    const SHIFTS: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    let mut constants = [0u32; 64];
    for (index, constant) in constants.iter_mut().enumerate() {
        *constant = ((index as f64 + 1.).sin().abs() * 4_294_967_296.) as u32;
    }
    let mut state = [0x6745_2301u32, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476];
    let mut message = input.to_vec();
    let bit_length = (input.len() as u64).wrapping_mul(8);
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&bit_length.to_le_bytes());
    for chunk in message.as_chunks::<64>().0 {
        let mut words = [0u32; 16];
        for (index, word) in words.iter_mut().enumerate() {
            *word = u32::from_le_bytes(chunk[index * 4..index * 4 + 4].try_into().unwrap());
        }
        let [mut a, mut b, mut c, mut d] = state;
        for step in 0..64 {
            let (function, word) = match step / 16 {
                0 => ((b & c) | (!b & d), step),
                1 => ((d & b) | (!d & c), (5 * step + 1) % 16),
                2 => (b ^ c ^ d, (3 * step + 5) % 16),
                _ => (c ^ (b | !d), (7 * step) % 16),
            };
            let rotated = a
                .wrapping_add(function)
                .wrapping_add(constants[step])
                .wrapping_add(words[word])
                .rotate_left(SHIFTS[step]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(rotated);
        }
        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
    }
    let mut digest = [0u8; 16];
    for (index, word) in state.iter().enumerate() {
        digest[index * 4..index * 4 + 4].copy_from_slice(&word.to_le_bytes());
    }
    digest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directories_and_extensions_map_to_mime_types() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join("folder");
        fs::create_dir(&directory).unwrap();
        let image = root.path().join("photo.PNG");
        fs::write(&image, b"png").unwrap();
        assert_eq!(path_mime(&directory).as_deref(), Some("inode/directory"));
        assert_eq!(path_mime(&image).as_deref(), Some("image/png"));
    }

    #[test]
    fn app_mime_matching_handles_exact_wildcards_and_all_types() {
        assert!(app_supports_mime(&["image/png".into()], "image/png"));
        assert!(app_supports_mime(&["image/*".into()], "image/png"));
        assert!(app_supports_mime(&["*/*".into()], "application/pdf"));
        assert!(!app_supports_mime(&["text/*".into()], "image/png"));
    }

    #[test]
    fn tags_are_trimmed_deduplicated_and_limited() {
        assert_eq!(
            parse_tags(" red, blue ,red,, green, a, b, c, d, e, f, g"),
            vec!["red", "blue", "green", "a", "b", "c", "d", "e"]
        );
    }

    #[test]
    fn file_uris_and_md5_match_the_thumbnail_cache_algorithm() {
        assert_eq!(
            file_uri(Path::new("/tmp/cover with space.png")).as_deref(),
            Some("file:///tmp/cover%20with%20space.png")
        );
        assert_eq!(md5_hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5_hex(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
    }

    #[test]
    fn cached_thumbnails_are_found_by_the_source_uri() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("photo.png");
        fs::write(&source, b"source").unwrap();
        let key = md5_hex(file_uri(&source).unwrap().as_bytes());
        let bucket = root.path().join("cache/thumbnails/x-large");
        fs::create_dir_all(&bucket).unwrap();
        let mut encoded = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(4, 4, image::Rgba([1, 2, 3, 255]))
            .write_to(&mut encoded, image::ImageFormat::Png)
            .unwrap();
        let cached = encoded.into_inner();
        fs::write(bucket.join(format!("{key}.png")), &cached).unwrap();
        assert_eq!(
            lookup_thumbnail(
                &root.path().join("cache"),
                &source,
                &FILE_THUMBNAIL_BUCKETS
            ),
            Some(cached)
        );
    }

    #[test]
    fn thumbnail_buckets_are_checked_in_the_requested_order() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("photo.png");
        fs::write(&source, b"source").unwrap();
        let key = md5_hex(file_uri(&source).unwrap().as_bytes());
        let cache = root.path().join("cache");
        for (bucket, colour) in [("large", [1, 1, 1, 255]), ("x-large", [2, 2, 2, 255])] {
            let directory = cache.join("thumbnails").join(bucket);
            fs::create_dir_all(&directory).unwrap();
            let mut encoded = std::io::Cursor::new(Vec::new());
            image::RgbaImage::from_pixel(4, 4, image::Rgba(colour))
                .write_to(&mut encoded, image::ImageFormat::Png)
                .unwrap();
            fs::write(directory.join(format!("{key}.png")), encoded.into_inner()).unwrap();
        }
        assert_ne!(
            lookup_thumbnail(&cache, &source, &GALLERY_THUMBNAIL_BUCKETS),
            lookup_thumbnail(&cache, &source, &FILE_THUMBNAIL_BUCKETS)
        );
    }

    #[test]
    fn png_text_reads_thumbnail_metadata_before_pixel_data() {
        let mut png: Vec<u8> = b"\x89PNG\r\n\x1a\n".to_vec();
        let text = b"Thumb::MTime\0 1700000000";
        png.extend_from_slice(&(text.len() as u32).to_be_bytes());
        png.extend_from_slice(b"tEXt");
        png.extend_from_slice(text);
        png.extend_from_slice(&[0, 0, 0, 0]);
        png.extend_from_slice(&0u32.to_be_bytes());
        png.extend_from_slice(b"IDAT");
        png.extend_from_slice(&[0, 0, 0, 0]);
        assert_eq!(
            png_text(&png, "Thumb::MTime").as_deref(),
            Some(" 1700000000")
        );
        assert_eq!(png_text(&png, "Thumb::URI"), None);
        assert_eq!(png_text(b"not a png", "Thumb::MTime"), None);
    }
}
