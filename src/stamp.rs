//! Read a small settings file again only after it changed: a cheap `stat` stamp (device,
//! inode, size and mtime in ns) is compared on every call, the file is read only when the
//! stamp moved. Atomic writes (temp file + rename) get a new inode, in-place writes a new
//! mtime/size, so either is seen at the next call.
use std::collections::HashMap;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

/// Device, inode, size and mtime (s, ns) of a file; `None` while it is missing.
pub type Stamp = Option<(u64, u64, u64, i64, i64)>;

pub fn stamp(path: &Path) -> Stamp {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.dev(), meta.ino(), meta.size(), meta.mtime(), meta.mtime_nsec()))
}

/// Text of files by path, each read again only when its stamp changed.
#[derive(Default)]
pub struct FileCache {
    entries: HashMap<PathBuf, (Stamp, Option<String>)>,
    /// How many times a file was actually read (for tests).
    pub reads: usize,
}

impl FileCache {
    /// The file's text (`None` while it is missing or unreadable).
    pub fn text(&mut self, path: &Path) -> Option<String> {
        let now = stamp(path);
        if let Some((seen, text)) = self.entries.get(path)
            && *seen == now
        {
            return text.clone();
        }
        let text = if now.is_some() {
            self.reads += 1;
            std::fs::read_to_string(path).ok()
        } else {
            None
        };
        self.entries.insert(path.to_path_buf(), (now, text.clone()));
        text
    }

    /// Whether the file changed since the last `text`/`changed` call for it (true the first time).
    pub fn changed(&mut self, path: &Path) -> bool {
        let now = stamp(path);
        match self.entries.get(path) {
            Some((seen, _)) if *seen == now => false,
            _ => {
                self.text(path);
                true
            }
        }
    }
}

static FILES: LazyLock<Mutex<FileCache>> = LazyLock::new(Mutex::default);

/// The file's text through the process-wide [`FileCache`].
pub fn cached_text(path: &Path) -> Option<String> {
    FILES.lock().unwrap_or_else(|e| e.into_inner()).text(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_only_after_the_file_changed() {
        let dir = std::env::temp_dir().join(format!("maprisma-stamp-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.conf");
        let mut cache = FileCache::default();
        assert_eq!(cache.text(&path), None);
        assert_eq!(cache.reads, 0, "a missing file is not read");
        std::fs::write(&path, "a=1\n").unwrap();
        assert_eq!(cache.text(&path).as_deref(), Some("a=1\n"));
        assert_eq!(cache.text(&path).as_deref(), Some("a=1\n"));
        assert_eq!(cache.text(&path).as_deref(), Some("a=1\n"));
        assert_eq!(cache.reads, 1, "unchanged file read once");
        assert!(!cache.changed(&path));
        // Atomic replace (new inode), same size.
        let tmp = dir.join("settings.tmp");
        std::fs::write(&tmp, "a=2\n").unwrap();
        std::fs::rename(&tmp, &path).unwrap();
        assert!(cache.changed(&path));
        assert_eq!(cache.text(&path).as_deref(), Some("a=2\n"));
        assert_eq!(cache.reads, 2);
        // In-place write, other size.
        std::fs::write(&path, "a=33\n").unwrap();
        assert_eq!(cache.text(&path).as_deref(), Some("a=33\n"));
        std::fs::remove_file(&path).unwrap();
        assert_eq!(cache.text(&path), None);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
