//! User settings and download history, kept as JSON in %APPDATA%\Xdownload2.
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const HISTORY_MAX: usize = 100;
/// Largest video height offered, in menu order; 0 means no limit.
pub const HEIGHTS: [u32; 6] = [0, 2160, 1440, 1080, 720, 480];

/// %APPDATA%\Xdownload2 — settings, history, cached binaries and logs.
pub fn app_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|dir| PathBuf::from(dir).join("Xdownload2"))
}

pub fn storage_dir() -> std::io::Result<PathBuf> {
    app_dir().ok_or_else(|| std::io::Error::other("APPDATA is not set"))
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
#[serde(default)]
pub struct Settings {
    /// 0 Korean, 1 English.
    pub language: u8,
    pub download_dir: String,
    // Download
    /// 0 MP4, 1 MP3, 2 M4A.
    pub format: u8,
    /// Largest video height; 0 = best available.
    pub height: u32,
    /// Embed Korean / English subtitles (MP4 only).
    pub subs: bool,
    /// Embed the thumbnail and title / uploader tags.
    pub embed_info: bool,
    /// A playlist link downloads the whole list instead of the one video.
    pub playlist: bool,
    /// Downloads running at once, 1..=5.
    pub parallel: u8,
    pub rate_kib: u32,
    pub original: bool,
    // Conversion
    /// 0 MP4, 1 MP3, 2 GIF.
    pub video_target: u8,
    /// Largest output height for MP4; 0 keeps the source size.
    pub video_height: u32,
    /// 0 quality first, 1 balanced, 2 small file.
    pub video_quality: u8,
    /// 0 JPG, 1 PNG, 2 WebP.
    pub image_target: u8,
    /// A picked or dropped folder also contributes the files in its subfolders.
    pub subfolders: bool,
    /// Use the graphics card's H.264 encoder when one works.
    pub gpu: bool,
    // App
    /// Add a YouTube link found on the clipboard when the window gets focus.
    pub auto_paste: bool,
    /// Open the save folder when every queued download has finished.
    pub open_when_done: bool,
    /// Local date (YYYY-MM-DD) of the last yt-dlp self-update, so it runs once a day.
    pub last_update_day: String,
}

impl Default for Settings {
    fn default() -> Self {
        let home = std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default();
        Self {
            language: 0, download_dir: home.join("Downloads").to_string_lossy().into_owned(),
            format: 0, height: 0, subs: false, embed_info: false, playlist: false, parallel: 3, rate_kib: 0, original: false,
            video_target: 0, video_height: 1080, video_quality: 1, image_target: 0, subfolders: false, gpu: true,
            auto_paste: true, open_when_done: false, last_update_day: String::new(),
        }
    }
}

impl Settings {
    /// Reads the settings, after clearing temporary files a killed run left in the folder.
    pub fn load() -> Self {
        let Some(dir) = app_dir() else { return Self::default() };
        clear_stale(&dir, std::time::Duration::from_secs(600), |name| name.ends_with(".tmp"));
        read_json(&dir.join("settings.json"))
    }

    /// Merge just this window's edits into the latest settings, under the writer lock.
    pub fn store(&self, dir: &Path, previous: &Self) -> std::io::Result<()> {
        let _lock = writer_lock(dir, "settings.lock")?;
        let path = dir.join("settings.json");
        let saved = read_for_edit(&path, |bytes| {
            serde_json::from_slice::<Settings>(bytes)?;
            serde_json::from_slice::<serde_json::Map<String, serde_json::Value>>(bytes)
        })?;
        let Some(mut saved) = saved else { return write_json(&path, self) };
        let previous = serde_json::to_value(previous)?;
        for (key, value) in serde_json::to_value(self)?.as_object().expect("settings serialize as an object") {
            if previous.get(key) != Some(value) { saved.insert(key.clone(), value.clone()); }
        }
        write_json(&path, &saved)
    }

    pub fn parallel(&self) -> usize {
        self.parallel.clamp(1, 5) as usize
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Debug, Default)]
#[serde(default)]
pub struct Entry {
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task: Option<uuid::Uuid>,
    /// Video title; empty in entries written by 1.0.
    pub title: String,
    pub clip: Option<(u32, u32)>,
    pub sha256: String,
    pub playlist_items: String,
    pub playlist: Option<bool>,
    /// The downloaded file; empty in entries written by 1.0.
    pub file: String,
    pub format: String,
    pub quality: String,
    /// Folder the file was saved in.
    pub path: String,
    pub when: String,
}

pub fn load_history() -> Vec<Entry> {
    let Some(dir) = app_dir() else { return Vec::new() };
    let mut items: Vec<Entry> = read_json(&dir.join("history.json"));
    if redact_history(&mut items) {
        // Migrate under the same lock as other windows. A read-only file still displays safely.
        if let Ok(updated) = edit_history(&dir, |_| {}) { return updated; }
    }
    items
}

fn redact_history(items: &mut [Entry]) -> bool {
    let mut changed = false;
    for entry in items {
        if let Some(safe) = crate::transfer::redacted_url(&entry.url) {
            if safe != entry.url {
                entry.title = entry.title.replace(&entry.url, &safe);
                entry.url = safe;
                changed = true;
            }
        }
    }
    changed
}

fn writer_lock(dir: &Path, name: &str) -> std::io::Result<std::fs::File> {
    std::fs::create_dir_all(dir)?;
    let lock = std::fs::OpenOptions::new().create(true).truncate(false).read(true).write(true).open(dir.join(name))?;
    lock.lock()?;
    Ok(lock)
}

// Called under the corresponding writer lock. Preserve malformed bytes and propagate I/O errors.
fn read_for_edit<T>(path: &Path, parse: impl FnOnce(&[u8]) -> serde_json::Result<T>) -> std::io::Result<Option<T>> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    match parse(&bytes) {
        Ok(value) => Ok(Some(value)),
        Err(_) => {
            std::fs::rename(path, path.with_extension(format!("json.{}.bak", uuid::Uuid::new_v4())))?;
            Ok(None)
        }
    }
}

/// Apply the change to the latest history while holding the lock shared by all app windows.
pub fn edit_history(dir: &Path, change: impl FnOnce(&mut Vec<Entry>)) -> std::io::Result<Vec<Entry>> {
    let _lock = writer_lock(dir, "history.lock")?;
    let path = dir.join("history.json");
    let mut items = read_for_edit(&path, |bytes| serde_json::from_slice::<Vec<Entry>>(bytes))?.unwrap_or_default();
    redact_history(&mut items);
    change(&mut items);
    write_json(&path, &items)?;
    Ok(items)
}

/// Newest first, capped at `HISTORY_MAX`.
pub fn push_history(items: &mut Vec<Entry>, entry: Entry) {
    if entry.task.is_some() && items.iter().any(|old| old.task == entry.task) { return; }
    items.insert(0, entry);
    items.truncate(HISTORY_MAX);
}

/// Deletes the files in `dir` that `temporary` names and nobody has written to for `age`. A
/// run that is killed or closed mid-write cannot clean up, and the next run uses new names
/// (they carry the process id), so its files would otherwise stay for good. A file another
/// window is still writing changes every second and is left alone.
pub fn clear_stale(dir: &Path, age: std::time::Duration, temporary: impl Fn(&str) -> bool) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        if !temporary(&entry.file_name().to_string_lossy()) {
            continue;
        }
        let idle = entry.metadata().and_then(|meta| meta.modified()).ok().and_then(|time| time.elapsed().ok());
        if idle.is_some_and(|idle| idle > age) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// A missing or damaged file reads as the default value.
fn read_json<T: Default + serde::de::DeserializeOwned>(path: &Path) -> T {
    std::fs::read_to_string(path).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
}

/// Writes to a temporary file and renames it, so a failed write never damages the old file.
/// Saving is best effort: a failure is not worth interrupting the user for.
pub(crate) fn write_json<T: Serialize>(path: &Path, value: &T) -> std::io::Result<()> {
    if let Some(dir) = path.parent() { std::fs::create_dir_all(dir)?; }
    let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    std::fs::write(&tmp, serde_json::to_vec_pretty(value)?)?;
    std::fs::rename(tmp, path)
}

type Pending = Vec<(String, crate::downloader::Options)>;

/// One journal per window. Windows releases the exclusive handle even on an unexpected exit.
pub struct Session {
    journals: Vec<Journal>,
    pub recovery_warnings: Vec<String>,
}

struct Journal {
    slot: u64,
    _lock: std::fs::File,
    path: PathBuf,
    ids: Option<Vec<u64>>,
    publications: std::collections::HashMap<PathBuf, PathBuf>,
}

impl Session {
    pub fn open(dir: &Path, queue: &mut crate::queue::Queue) -> std::io::Result<Self> {
        use crate::queue::Work;
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::create_dir_all(dir)?;
        // Prefer a previous window's pending work over allocating a fresh slot.
        let mut existing = std::collections::BTreeSet::new();
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            if path.extension().is_some_and(|ext| ext == "json") {
                if let Some(slot) = path.file_stem().and_then(|n| n.to_str()).and_then(|n| n.parse::<u64>().ok()) {
                    existing.insert(slot);
                }
            }
        }
        let mut recovery_warnings = Vec::new();
        let mut journals = Vec::new();
        let unused = (0u64..).filter(|slot| !existing.contains(slot));
        for slot in existing.iter().copied().chain(unused) {
            if !existing.contains(&slot) && !journals.is_empty() { break; }
            let path = dir.join(format!("{slot}.json"));
            let lock = match std::fs::OpenOptions::new().create(true).write(true).truncate(false).share_mode(0)
                .custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_DELETE_ON_CLOSE)
                .open(path.with_extension("lock")) {
                Ok(lock) => lock,
                Err(e) if e.raw_os_error() == Some(32) => continue,
                Err(e) if existing.contains(&slot) => {
                    recovery_warnings.push(format!("{}: {e}", path.display()));
                    continue;
                }
                Err(e) => return Err(e),
            };
            let pending: Pending = match std::fs::read(&path).and_then(|bytes| Ok(serde_json::from_slice(&bytes)?)) {
                Ok(items) => items,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
                Err(e) if existing.contains(&slot) => {
                    recovery_warnings.push(format!("{}: {e}", path.display()));
                    continue;
                }
                Err(e) => return Err(e),
            };
            let mut publications = std::collections::HashMap::new();
            let mut works = Vec::with_capacity(pending.len());
            for (url, options) in pending {
                if crate::transfer::redacted_url(&url).is_some() {
                    recovery_warnings.push(crate::i18n::tr("password_url").to_owned());
                    continue;
                }
                works.push(Work::Download { url, options });
            }
            // A retry opening the journal may find new, as yet unsaved work in this window.
            if !queue.items.is_empty() {
                let restored: std::collections::HashSet<_> = works.iter().filter_map(|w| match w {
                    Work::Download { url, options } => {
                        let mut request = options.clone();
                        request.task = None;
                        Some((url.as_str(), request))
                    }
                    _ => None,
                }).collect();
                queue.items.retain(|i| !matches!(&i.work, Work::Download { url, options }
                    if matches!(i.state, crate::queue::State::Waiting | crate::queue::State::Paused)
                        && i.journal.is_none() && options.task.is_none() && restored.contains(&(url.as_str(), options.clone()))));
            }
            let start = queue.items.len();
            for work in works { queue.push(work, crate::queue::State::Paused); }
            for item in &mut queue.items[start..] {
                item.journal = Some(slot);
                let Work::Download { url, options } = &item.work else { unreachable!() };
                if let Some(path) = crate::transfer::publication_dir(options) {
                    publications.insert(path, crate::transfer::prepared_cache(url, options));
                }
                match crate::transfer::recover_publication(options, false) {
                    Ok(Some(file)) => {
                        let title = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
                        let entry = crate::queue::history_entry(item, &file, title.clone()).unwrap();
                        match edit_history(dir.parent().unwrap_or(dir), |items| push_history(items, entry)) {
                            Ok(_) => {
                                item.file = Some(file);
                                item.title = title;
                                item.progress = 1.0;
                                item.state = crate::queue::State::Done;
                            }
                            Err(e) => recovery_warnings.push(format!("{}: {e}", file.display())),
                        }
                    }
                    Ok(None) => {}
                    Err(e) => recovery_warnings.push(format!("{}: {e}", path.display())),
                }
            }
            journals.push(Journal { slot, _lock: lock, path, ids: None, publications });
        }
        Ok(Self { journals, recovery_warnings })
    }

    pub fn sync(&mut self, queue: &mut crate::queue::Queue) -> std::io::Result<()> {
        let primary = self.journals[0].slot;
        for journal in &mut self.journals { journal.sync(queue, primary)?; }
        Ok(())
    }
}

impl Journal {
    fn sync(&mut self, queue: &mut crate::queue::Queue, primary: u64) -> std::io::Result<()> {
        use crate::queue::Work;
        let slot = self.slot;
        let pending_download = |i: &&crate::queue::Item| i.journal.unwrap_or(primary) == slot && !i.finished() && matches!(i.work, Work::Download { .. });
        if self.ids.as_ref().is_some_and(|ids| ids.iter().copied().eq(queue.items.iter().filter(pending_download).map(|i| i.id))) {
            return Ok(());
        }
        for item in queue.items.iter_mut().filter(|i| !i.finished() && i.journal.unwrap_or(primary) == slot) {
            if let Work::Download { options, .. } = &mut item.work {
                if options.original { options.task.get_or_insert_with(uuid::Uuid::new_v4); }
            }
        }
        let downloads = || queue.items.iter().filter(pending_download);
        let current: std::collections::HashMap<_, _> = downloads().filter_map(|i| match &i.work {
            Work::Download { url, options } => crate::transfer::publication_dir(options)
                .map(|dir| (dir, crate::transfer::prepared_cache(url, options))),
            _ => None,
        }).collect();
        // Keep prepared outputs discoverable before forgetting their task IDs in the journal.
        for (dir, cache) in &self.publications {
            if !current.contains_key(dir) && dir.join("ready").try_exists()? {
                std::fs::create_dir_all(cache)?;
                std::fs::rename(dir, cache.join(dir.file_name().unwrap()))?;
            }
        }
        if downloads().next().is_none() {
            match std::fs::remove_file(&self.path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        } else {
            let pending: Vec<_> = downloads().filter_map(|i| match &i.work {
                Work::Download { url, options } => Some((url, options)),
                _ => None,
            }).collect();
            write_json(&self.path, &pending)?;
        }
        self.ids = Some(downloads().map(|i| i.id).collect());
        for dir in self.publications.keys() {
            if !current.contains_key(dir) {
                let _ = std::fs::remove_file(dir.join("intent.json"));
                let _ = std::fs::remove_dir(dir);
                if let Some(parent) = dir.parent() { let _ = std::fs::remove_dir(parent); }
            }
        }
        self.publications = current;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_and_partial_files_fall_back_to_defaults() {
        let dir = std::env::temp_dir().join(format!("xdownload2_settings_{}", std::process::id()));
        let file = dir.join("nested/settings.json");
        assert_eq!(read_json::<Settings>(&file), Settings::default());
        let saved = Settings { language: 1, download_dir: "D:/v".into(), format: 2, height: 720, parallel: 5, gpu: false, ..Default::default() };
        write_json(&file, &saved).unwrap();
        assert_eq!(read_json::<Settings>(&file), saved);
        assert!(std::fs::read_dir(file.parent().unwrap()).unwrap().count() == 1, "no temporary file is left");
        // Unknown fields (1.0 wrote "mp3" and "quality") and missing ones are tolerated.
        std::fs::write(&file, r#"{"mp3": true, "quality": 2, "language": 1}"#).unwrap();
        let partial: Settings = read_json(&file);
        assert_eq!(partial, Settings { language: 1, ..Default::default() });
        std::fs::write(&file, "not json").unwrap();
        assert_eq!(read_json::<Settings>(&file), Settings::default());
        // A 1.0 history entry has no title or file.
        std::fs::write(&file, r#"[{"url": "u", "format": "mp4", "quality": "best", "path": "C:/d", "when": "w"}]"#).unwrap();
        let history: Vec<Entry> = read_json(&file);
        assert_eq!((history.len(), history[0].url.as_str(), history[0].file.as_str()), (1, "u", ""));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn separate_windows_merge_changed_fields_and_can_retry_a_failed_save() {
        let dir = tempfile::tempdir().unwrap();
        let before = Settings::default();
        let folder = Settings { download_dir: "D:/media".into(), ..before.clone() };
        let language = Settings { language: 1, ..before.clone() };
        folder.store(dir.path(), &before).unwrap();
        let lock = dir.path().join("settings.lock");
        std::fs::remove_file(&lock).unwrap();
        std::fs::create_dir(&lock).unwrap();
        assert!(language.store(dir.path(), &before).is_err());
        std::fs::remove_dir(&lock).unwrap();
        language.store(dir.path(), &before).unwrap();
        let saved: Settings = read_json(&dir.path().join("settings.json"));
        assert_eq!((saved.download_dir, saved.language), (folder.download_dir, 1));
    }

    #[test]
    fn damaged_settings_are_backed_up_and_io_failures_remain_errors() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let saved = Settings { height: 720, ..Settings::default() };
        for invalid in ["truncated", r#"{"height":"wrong type"}"#] {
            std::fs::write(&path, invalid).unwrap();
            saved.store(dir.path(), &Settings::default()).unwrap();
            assert_eq!(read_json::<Settings>(&path), saved);
            assert!(std::fs::read_dir(dir.path()).unwrap().flatten().any(|entry| entry.path().extension().is_some_and(|ext| ext == "bak")
                && std::fs::read(entry.path()).unwrap() == invalid.as_bytes()));
        }
        std::fs::create_dir(dir.path().join("history.json")).unwrap();
        assert!(edit_history(dir.path(), |_| panic!("must not overwrite an unreadable history")).is_err());
    }

    #[test]
    fn old_history_credentials_are_masked_before_editing_or_saving() {
        let dir = tempfile::tempdir().unwrap();
        let url = "ftp://user:oldpassword@example.org/recording";
        let path = dir.path().join("history.json");
        write_json(&path, &[Entry { url: url.into(), title: url.into(), ..Default::default() }]).unwrap();
        edit_history(dir.path(), |rows| {
            assert!(!rows[0].url.contains("oldpassword"));
            assert!(!rows[0].title.contains("oldpassword"));
        }).unwrap();
        assert!(!std::fs::read_to_string(path).unwrap().contains("oldpassword"));
    }

    #[test]
    fn parallel_downloads_are_clamped() {
        assert_eq!(Settings::default().parallel(), 3);
        assert_eq!(Settings { parallel: 0, ..Default::default() }.parallel(), 1);
        assert_eq!(Settings { parallel: 99, ..Default::default() }.parallel(), 5);
    }

    #[test]
    fn simultaneous_history_edits_keep_both_entries() {
        let dir = std::env::temp_dir().join(format!("xdownload2_history_{}", std::process::id()));
        std::thread::scope(|threads| {
            for url in ["a", "b"] {
                let dir = &dir;
                threads.spawn(move || edit_history(dir, |items| push_history(items, Entry { url: url.into(), ..Default::default() })).unwrap());
            }
        });
        let mut items = read_json::<Vec<Entry>>(&dir.join("history.json"));
        items.sort_by(|a, b| a.url.cmp(&b.url));
        assert_eq!(items.iter().map(|entry| entry.url.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn history_is_newest_first_and_capped() {
        let mut items = Vec::new();
        for n in 0..HISTORY_MAX + 5 {
            push_history(&mut items, Entry { url: n.to_string(), ..Default::default() });
        }
        assert_eq!(items.len(), HISTORY_MAX);
        assert_eq!(items[0].url, (HISTORY_MAX + 4).to_string());
        assert_eq!(items[HISTORY_MAX - 1].url, "5");
    }
}
