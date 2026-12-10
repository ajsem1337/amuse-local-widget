//! Cover art: remote URLs pass through for the browser; local files become
//! immutable in-memory snapshots served by token, never by path.

use std::collections::{HashMap, VecDeque};
use std::fs::OpenOptions;
use std::io::Read;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::sync::{Arc, Mutex};

use crate::{sha256, url};

pub const MAX_COVER_BYTES: u64 = 4 * 1024 * 1024;
const KEPT: usize = 8;

/// A file version: a changed file is read again even under the same path.
#[derive(Clone, PartialEq, Eq)]
struct Version {
    dev: u64,
    ino: u64,
    size: u64,
    mtime: (i64, i64),
    ctime: (i64, i64),
}

/// A kept cover: token, bytes and content type.
type Kept = (String, Arc<Vec<u8>>, &'static str);

#[derive(Default)]
pub struct Covers {
    /// Most recently registered last.
    kept: Mutex<VecDeque<Kept>>,
    read: Mutex<HashMap<String, (Version, String)>>,
}

pub fn image_type(data: &[u8]) -> Option<&'static str> {
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if data.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if data.len() >= 12 && &data[..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        Some("image/webp")
    } else {
        None
    }
}

impl Covers {
    /// The URL the widget should load for a player's `mpris:artUrl`, or empty.
    pub fn url(&self, art_url: &str) -> String {
        let Ok(parsed) = url::split(art_url) else {
            return String::new();
        };
        if matches!(parsed.scheme.as_str(), "http" | "https")
            && parsed.hostname().is_some()
            && parsed.username().is_none_or(str::is_empty)
        {
            return art_url.to_owned();
        }
        if parsed.scheme != "file" || !matches!(parsed.netloc, "" | "localhost") {
            return String::new();
        }
        let path = url::unquote(parsed.path);
        if !Path::new(&path).is_absolute() || path.contains('\0') {
            return String::new();
        }
        self.local(&path)
            .map(|token| format!("/cover?id={token}"))
            .unwrap_or_default()
    }

    fn local(&self, path: &str) -> Option<String> {
        // NONBLOCK prevents a player-supplied FIFO from hanging the request.
        let mut file = OpenOptions::new()
            .read(true)
            .custom_flags(libc_nonblock())
            .open(path)
            .ok()?;
        let info = file.metadata().ok()?;
        if !info.is_file() || info.len() > MAX_COVER_BYTES {
            return None;
        }
        let version = Version {
            dev: info.dev(),
            ino: info.ino(),
            size: info.len(),
            mtime: (info.mtime(), info.mtime_nsec()),
            ctime: (info.ctime(), info.ctime_nsec()),
        };
        if let Some((known, token)) = self.read.lock().unwrap().get(path).cloned()
            && known == version
            && self.touch(&token)
        {
            return Some(token);
        }
        let mut data = Vec::new();
        (&mut file).take(MAX_COVER_BYTES + 1).read_to_end(&mut data).ok()?;
        let content_type = image_type(&data)?;
        if data.len() as u64 > MAX_COVER_BYTES {
            return None;
        }
        let token = sha256::hex(&data);
        self.keep(token.clone(), data, content_type);
        let mut read = self.read.lock().unwrap();
        if read.len() > 64 {
            read.clear();
        }
        read.insert(path.to_owned(), (version, token.clone()));
        Some(token)
    }

    fn keep(&self, token: String, data: Vec<u8>, content_type: &'static str) {
        let mut kept = self.kept.lock().unwrap();
        kept.retain(|(known, _, _)| *known != token);
        kept.push_back((token, Arc::new(data), content_type));
        while kept.len() > KEPT {
            kept.pop_front();
        }
    }

    /// Mark a kept cover as most recent; false if it was already evicted.
    fn touch(&self, token: &str) -> bool {
        let mut kept = self.kept.lock().unwrap();
        let Some(index) = kept.iter().position(|(known, _, _)| known == token) else {
            return false;
        };
        let entry = kept.remove(index).expect("index is in range");
        kept.push_back(entry);
        true
    }

    pub fn get(&self, token: &str) -> Option<(Arc<Vec<u8>>, &'static str)> {
        let kept = self.kept.lock().unwrap();
        kept.iter()
            .find(|(known, _, _)| known == token)
            .map(|(_, data, kind)| (Arc::clone(data), *kind))
    }
}

const fn libc_nonblock() -> i32 {
    // O_NONBLOCK on Linux (all architectures this widget supports).
    0o4000
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("amuse-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn file_url(path: &Path) -> String {
        let mut url = String::from("file://");
        for byte in path.to_str().unwrap().bytes() {
            if byte.is_ascii_alphanumeric() || b"/-_.".contains(&byte) {
                url.push(byte as char);
            } else {
                url += &format!("%{byte:02X}");
            }
        }
        url
    }

    #[test]
    fn only_registered_images_are_snapshots() {
        let dir = temp("registered");
        let path = dir.join("okładka #1&2.png");
        let data = b"\x89PNG\r\n\x1a\ncover bytes".to_vec();
        fs::write(&path, &data).unwrap();
        let covers = Covers::default();
        let url = covers.url(&file_url(&path));
        let token = url.strip_prefix("/cover?id=").unwrap();
        assert_eq!(token, sha256::hex(&data));
        fs::remove_file(&path).unwrap(); // Covers are snapshots, not paths.
        let (served, kind) = covers.get(token).unwrap();
        assert_eq!((served.as_slice(), kind), (data.as_slice(), "image/png"));
        assert!(covers.get("unknown").is_none());
    }

    #[test]
    fn non_images_oversize_and_special_files_are_rejected() {
        let dir = temp("rejected");
        let path = dir.join("fake.png");
        let covers = Covers::default();
        let mut oversize = b"\x89PNG\r\n\x1a\n".to_vec();
        oversize.resize(MAX_COVER_BYTES as usize + 8, b'x');
        for data in [b"secret".to_vec(), b"<svg onload='alert(1)'></svg>".to_vec(), oversize] {
            fs::write(&path, data).unwrap();
            assert_eq!(covers.url(&file_url(&path)), "");
        }
        let fifo = dir.join("pipe");
        let status = std::process::Command::new("mkfifo").arg(&fifo).status().unwrap();
        assert!(status.success());
        assert_eq!(covers.url(&file_url(&fifo)), "", "a FIFO must not block or be read");
        assert_eq!(covers.url(&file_url(&dir)), "", "directories are not covers");
        for url in [
            "javascript:alert(1)",
            "file://remote/etc/passwd",
            "file:///bad%00path",
            "file:relative.png",
            "",
        ] {
            assert_eq!(covers.url(url), "", "{url}");
        }
        assert_eq!(covers.url("file:///etc/passwd"), "");
    }

    #[test]
    fn remote_urls_pass_through_without_credentials() {
        let covers = Covers::default();
        assert_eq!(covers.url("https://example.com/art.jpg"), "https://example.com/art.jpg");
        assert_eq!(
            covers.url("http://i.ytimg.com/vi/x/hq.jpg?a=1"),
            "http://i.ytimg.com/vi/x/hq.jpg?a=1"
        );
        assert_eq!(covers.url("https://user@example.com/art.jpg"), "");
        assert_eq!(covers.url("https:///art.jpg"), "");
        assert_eq!(covers.url("ftp://example.com/art.jpg"), "");
    }

    #[test]
    fn rewritten_files_are_read_again_and_only_eight_are_kept() {
        let dir = temp("rewritten");
        let path = dir.join("cover.jpg");
        let covers = Covers::default();
        fs::write(&path, b"\xff\xd8\xff first").unwrap();
        let first = covers.url(&file_url(&path));
        assert_eq!(covers.url(&file_url(&path)), first, "unchanged file, same URL");
        fs::write(&path, b"\xff\xd8\xff second, longer").unwrap();
        let second = covers.url(&file_url(&path));
        assert_ne!(first, second);
        for index in 0..KEPT {
            let other = dir.join(format!("{index}.gif"));
            fs::write(&other, format!("GIF89a {index}")).unwrap();
            covers.url(&file_url(&other));
        }
        assert!(
            covers.get(second.strip_prefix("/cover?id=").unwrap()).is_none(),
            "oldest evicted"
        );
        // An evicted but unchanged file is read again under the same token.
        assert_eq!(covers.url(&file_url(&path)), second);
        assert!(covers.get(second.strip_prefix("/cover?id=").unwrap()).is_some());
    }

    #[test]
    fn webp_and_gif_are_detected() {
        assert_eq!(image_type(b"RIFF\0\0\0\0WEBPVP8 "), Some("image/webp"));
        assert_eq!(image_type(b"RIFF\0\0\0\0WAVE"), None);
        assert_eq!(image_type(b"GIF87a"), Some("image/gif"));
        assert_eq!(image_type(b"\xff\xd8"), None);
    }
}
