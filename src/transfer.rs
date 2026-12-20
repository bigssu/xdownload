//! Original-file downloads. Each URL has its own partial files, even when names collide.
use crate::{binaries, downloader::Options, i18n::tr, proc, queue::{Note, Update}};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::{fs, io, os::windows::{ffi::OsStrExt, fs::OpenOptionsExt}, path::{Path, PathBuf}};
use std::os::windows::io::{FromRawHandle, OwnedHandle};

// aria2 1.37 cannot write long Win32 paths. Give its private directory a short
// DOS name without allocating a drive letter. Windows drops it if the app exits.
fn short_directory(dir: &Path) -> io::Result<(PathBuf, OwnedHandle)> {
    use windows_sys::{Wdk::Foundation::OBJECT_ATTRIBUTES, Win32::Foundation::{HANDLE, UNICODE_STRING, RtlNtStatusToDosError}};
    #[link(name = "ntdll")]
    extern "system" {
        fn NtCreateSymbolicLinkObject(handle: *mut HANDLE, access: u32, attrs: *const OBJECT_ATTRIBUTES, target: *const UNICODE_STRING) -> i32;
    }
    fn counted(chars: &mut [u16]) -> io::Result<UNICODE_STRING> {
        let length = u16::try_from(chars.len() * 2).map_err(|_| io::Error::other("Path too long"))?;
        Ok(UNICODE_STRING { Length: length, MaximumLength: length, Buffer: chars.as_mut_ptr() })
    }
    let mut target: Vec<_> = dir.canonicalize()?.as_os_str().encode_wide().collect();
    if !target.starts_with(&[92, 92, 63, 92]) { return Err(io::Error::other("Expected a canonical Windows path")); }
    target[1] = 63; // \\?\ to \??\ (also preserves UNC\server\share).
    let target = counted(&mut target)?;
    let id = format!("xd{:x}", uuid::Uuid::new_v4().as_u64_pair().0);
    let mut name: Vec<_> = format!(r"\??\{id}").encode_utf16().collect();
    let name = counted(&mut name)?;
    let attrs = OBJECT_ATTRIBUTES {
        Length: std::mem::size_of::<OBJECT_ATTRIBUTES>() as u32, RootDirectory: std::ptr::null_mut(),
        ObjectName: &name, Attributes: 0, SecurityDescriptor: std::ptr::null(), SecurityQualityOfService: std::ptr::null(),
    };
    let mut handle = std::ptr::null_mut();
    // SAFETY: both counted buffers and the attributes remain live until the call returns.
    let status = unsafe { NtCreateSymbolicLinkObject(&mut handle, 1, &attrs, &target) };
    if status < 0 { return Err(io::Error::from_raw_os_error(unsafe { RtlNtStatusToDosError(status) } as i32)); }
    Ok((PathBuf::from(format!(r"\\.\{id}\")), unsafe { OwnedHandle::from_raw_handle(handle) }))
}

pub fn torrent_file(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("torrent")) && path.is_file()
}

/// Older history can contain a password in the authority of a download URL.
pub fn redacted_url(text: &str) -> Option<String> {
    let mut url = url::Url::parse(text).ok()?;
    url.password()?;
    url.set_password(Some("REDACTED")).ok()?;
    Some(url.to_string())
}

/// Only explicit transfer protocols reach aria2. Local torrent paths come from the picker or drop.
pub fn link(url: &str) -> Option<bool> {
    if url.contains(|c: char| c.is_control() || c.is_whitespace() || c == '\\') { return None; }
    let parsed = url::Url::parse(url).ok()?;
    if parsed.password().is_some() { return None; }
    match parsed.scheme() {
        "magnet" if parsed.query_pairs().any(|(k, v)| k == "xt" && v.to_ascii_lowercase().starts_with("urn:btih:")) => Some(true),
        "http" | "https" | "ftp" if parsed.has_host() && url.split_once("://").is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case(parsed.scheme())) => {
            Some(parsed.scheme() == "ftp" || parsed.path().to_ascii_lowercase().ends_with(".torrent"))
        }
        _ => None,
    }
}

// MoveFileW refuses to replace an existing file or directory, even if another task just created it.
fn publish(source: &Path, folder: &Path, name: &std::ffi::OsStr, mut before_move: impl FnMut(&Path) -> io::Result<()>) -> io::Result<PathBuf> {
    use windows_sys::Win32::Storage::FileSystem::MoveFileW;
    let wide = |path: &Path| path.as_os_str().encode_wide().chain(Some(0)).collect::<Vec<_>>();
    let from = wide(&source.canonicalize()?);
    let target_dir = folder.canonicalize()?;
    for n in 1u64.. {
        let mut dest = folder.join(name);
        if n > 1 {
            let mut renamed = Path::new(name).file_stem().unwrap_or(name).to_owned();
            renamed.push(format!(" ({n})"));
            if let Some(ext) = Path::new(name).extension() { renamed.push("."); renamed.push(ext); }
            dest = folder.join(renamed);
        }
        if dest.try_exists()? { continue; }
        before_move(&dest)?;
        // SAFETY: both paths are NUL-terminated UTF-16 buffers valid for this call.
        let to = wide(&target_dir.join(dest.file_name().unwrap_or(name)));
        if unsafe { MoveFileW(from.as_ptr(), to.as_ptr()) } != 0 { return Ok(dest); }
        let error = io::Error::last_os_error();
        if error.kind() == io::ErrorKind::AlreadyExists { continue; }
        if error.kind() == io::ErrorKind::PermissionDenied && dest.exists() { continue; }
        return Err(error);
    }
    unreachable!()
}

// The ready file (or torrent directory) belongs to one queued task. Only a successful
// rename can remove it after the destination has been recorded.
#[derive(serde::Serialize, serde::Deserialize)]
struct Publication {
    name: String,
    destination: Option<String>,
}

pub fn publication_dir(options: &Options) -> Option<PathBuf> {
    if !options.original { return None; }
    options.task.map(|task| Path::new(&options.out_dir).join(".xdownload2").join(format!("publish-{task}")))
}

fn transfer_hash(url: &str, options: &Options) -> String {
    format!("{:x}", Sha256::digest(format!("{url}\n{}", options.sha256.to_ascii_lowercase()).as_bytes()))
}

pub fn prepared_cache(url: &str, options: &Options) -> PathBuf {
    Path::new(&options.out_dir).join(".xdownload2").join(format!("prepared-{}", transfer_hash(url, options)))
}

// Rename the receipt and payload together. Two windows may try to claim the same file.
fn claim_prepared(url: &str, options: &Options) -> io::Result<()> {
    let Some(dir) = publication_dir(options) else { return Ok(()) };
    if dir.try_exists()? { return Ok(()); }
    let cache = prepared_cache(url, options);
    let entries = match fs::read_dir(&cache) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        result => result?,
    };
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        if !name.to_str().and_then(|s| s.strip_prefix("publish-")).is_some_and(|id| uuid::Uuid::parse_str(id).is_ok()) { continue; }
        match fs::rename(entry.path(), &dir) {
            Ok(()) => break,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        }
    }
    let _ = fs::remove_dir(cache);
    Ok(())
}

fn read_publication(dir: &Path) -> io::Result<Option<Publication>> {
    let bytes = match fs::read(dir.join("intent.json")) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        bytes => bytes?,
    };
    let plan: Publication = serde_json::from_slice(&bytes)?;
    for name in std::iter::once(&plan.name).chain(&plan.destination) {
        if Path::new(name).file_name() != Some(std::ffi::OsStr::new(name))
            || name.contains(':') || name.ends_with(['.', ' ']) || name.chars().any(char::is_control) {
            return Err(io::Error::new(io::ErrorKind::InvalidData, tr("missing_output")));
        }
    }
    Ok(Some(plan))
}

pub fn recover_publication(options: &Options, resume: bool) -> io::Result<Option<PathBuf>> {
    let Some(dir) = publication_dir(options) else { return Ok(None) };
    let Some(plan) = read_publication(&dir)? else { return Ok(None) };
    let folder = std::path::absolute(&options.out_dir)?;
    if dir.join("ready").try_exists()? {
        return if resume { publish_ready(&dir, &folder, &plan).map(Some) } else { Ok(None) };
    }
    let Some(name) = plan.destination else { return Ok(None); };
    let path = folder.join(name);
    fs::metadata(&path)?;
    Ok(Some(path))
}

fn publish_ready(dir: &Path, folder: &Path, plan: &Publication) -> io::Result<PathBuf> {
    publish(&dir.join("ready"), folder, plan.name.as_ref(), |dest| {
        let destination = dest.file_name().unwrap().to_str().ok_or_else(|| io::Error::other(tr("missing_output")))?;
        crate::settings::write_json(&dir.join("intent.json"), &Publication {
            name: plan.name.clone(), destination: Some(destination.to_owned()),
        })
    })
}

fn report_file(path: PathBuf, send: &dyn Fn(Update)) {
    send(Update::File { title: path.file_name().unwrap_or_default().to_string_lossy().into_owned(), path });
}

fn progress(line: &str, send: &dyn Fn(Update)) {
    if !line.starts_with("[#") { return; }
    if let Some(percent) = line.split_once('(').and_then(|(_, s)| s.split_once("%)")).and_then(|(p, _)| p.parse::<f32>().ok()) {
        send(Update::Progress(percent / 100.0));
    }
    let value = |prefix: &str| line.trim_end_matches(']').split_whitespace().find_map(|s| s.strip_prefix(prefix)).unwrap_or("").to_owned();
    send(Update::Note(Note::Speed { speed: value("DL:"), eta: value("ETA:") }));
}

pub fn download(url: &str, options: &Options, job: &proc::Job, send: &dyn Fn(Update)) -> Result<i32, String> {
    claim_prepared(url, options).map_err(|e| e.to_string())?;
    if let Some(path) = recover_publication(options, true).map_err(|e| e.to_string())? {
        report_file(path, send);
        return Ok(0);
    }
    if link(url).is_none() && !(Path::new(url).is_absolute() && torrent_file(Path::new(url))) {
        return Err(tr("invalid_link").into());
    }
    let aria = binaries::ensure_aria2(job, &mut |p| send(Update::Progress(p)))?;
    transfer(&aria, url, options, job, send).map_err(|e| e.to_string())
}

fn transfer(aria: &str, url: &str, options: &Options, job: &proc::Job, send: &dyn Fn(Update)) -> io::Result<i32> {
    let folder = std::path::absolute(&options.out_dir)?;
    let hash = transfer_hash(url, options);
    let stage = folder.join(".xdownload2").join(&hash);
    fs::create_dir_all(&stage)?;
    let lock = fs::OpenOptions::new().write(true).create(true).truncate(false).share_mode(0)
        .open(stage.join("lock"))?;
    let follow = torrent_follow_option(url, &options.sha256);
    let network_file = url::Url::parse(url).ok().filter(|u| matches!(u.scheme(), "http" | "https" | "ftp"));
    let unchecked = network_file.is_some() && options.sha256.is_empty() && follow == "--follow-torrent=false";
    let version = network_file.as_ref().filter(|u| unchecked && u.scheme() != "ftp")
        .and_then(|u| http_version(u.as_str()));
    if job.cancelled() { return Ok(proc::CANCELLED); }
    let payload = if unchecked { stage.join("http-files") } else { stage.join("files") };
    if unchecked {
        let marker = stage.join("representation");
        let fingerprint = version.as_ref().map(|(uri, tag)| format!("{:x}", Sha256::digest(format!("{uri}\n{tag}"))));
        let saved = match fs::read_to_string(&marker) {
            Ok(value) => Some(value),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        if fingerprint.is_none() || fingerprint != saved {
            // This directory contains only this URL's unpublished direct transfer, under its lock.
            if payload.try_exists()? { fs::remove_dir_all(&payload)?; }
            if let Some(value) = &fingerprint { fs::write(&marker, value)?; }
            else if saved.is_some() { fs::remove_file(&marker)?; }
        }
    }
    fs::create_dir_all(&payload)?;
    let alias = short_directory(&payload).ok();
    let aria_dir = alias.as_ref().map_or(payload.as_path(), |(path, _handle)| path.as_path());
    // aria2 may restart a partial file left in this private folder before its first checkpoint.
    let mut args: Vec<String> = ["--no-conf", "--enable-rpc=false",
        "--auto-save-interval=1", "--auto-file-renaming=false", "--allow-overwrite=true", "--always-resume=false", "--file-allocation=none",
        "--seed-time=0", "--follow-metalink=false", "--check-integrity=true",
        "--summary-interval=1", "--enable-color=false", "--console-log-level=warn", "--download-result=full",
        "--max-download-result=2147483647",
        "--dir"].map(String::from).to_vec();
    args.push(aria_dir.to_string_lossy().into_owned());
    if unchecked && version.is_none() {
        args.extend(["--split=1".into(), "--max-connection-per-server=1".into(), "--max-tries=1".into()]);
    } else {
        args.extend(["--split=4".into(), "--max-connection-per-server=4".into()]);
    }
    if let Some((_, etag)) = &version {
        args.push(format!("--header=If-Match: {etag}"));
        args.push(format!("--header=If-Range: {etag}"));
    }
    args.push(format!("--max-overall-download-limit={}K", options.rate_kib));
    args.push(follow.into());
    if !options.sha256.is_empty() {
        if options.sha256.len() != 64 || !options.sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(io::Error::other(tr("invalid_sha")));
        }
        args.push(format!("--checksum=sha-256={}", options.sha256));
    }
    args.extend(["--".into(), version.as_ref().map_or(url, |(uri, _)| uri.as_str()).to_owned()]);
    send(Update::Note(Note::None));
    send(Update::Progress(0.0));
    let mut reason = String::new();
    let mut result_rows = Vec::new();
    let mut in_results = false;
    let code = proc::run(aria, &args, job, |line| {
        progress(line, send);
        if line.contains("errorCode=") || line.contains("[ERROR]") { reason = line.to_owned(); }
        if line == "gid   |stat|avg speed  |  %|path/URI" {
            in_results = true;
            result_rows.clear();
        } else if in_results && line.contains('|') {
            result_rows.push(line.to_owned());
        } else if !line.starts_with("======+") {
            in_results = false;
        }
    })?;
    if code != 0 {
        return if reason.is_empty() { Ok(code) } else { Err(io::Error::other(reason)) };
    }
    let files = completed_files(&result_rows, aria_dir)?;
    let Some(path) = publish_completed(&files, &payload, &folder, &hash, job, publication_dir(options).as_deref())? else { return Ok(proc::CANCELLED) };
    report_file(path, send);
    let _ = fs::remove_dir(&payload);
    let _ = fs::remove_file(stage.join("representation"));
    drop(lock);
    // Other instances may already hold the lock; only empty directories can be removed here.
    let _ = fs::remove_file(stage.join("lock"));
    let _ = fs::remove_dir(&stage);
    let _ = fs::remove_dir(folder.join(".xdownload2"));
    Ok(0)
}

fn http_version(url: &str) -> Option<(String, String)> {
    use ureq::ResponseExt;
    let response = binaries::agent().head(url).header("Accept-Encoding", "identity")
        .config().timeout_global(Some(std::time::Duration::from_secs(5))).build().call().ok()?;
    let tag = response.headers().get("etag")?.to_str().ok()?;
    let opaque = tag.strip_prefix('"')?.strip_suffix('"')?;
    if !opaque.bytes().all(|b| b == 0x21 || (0x23..=0x7e).contains(&b)) { return None; }
    Some((response.get_uri().to_string(), tag.to_owned()))
}

fn torrent_follow_option(url: &str, checksum: &str) -> &'static str {
    if checksum.is_empty() && url::Url::parse(url).is_ok_and(|u| matches!(u.scheme(), "http" | "https" | "ftp")
        && u.path().to_ascii_lowercase().ends_with(".torrent")) {
        "--follow-torrent=mem"
    } else {
        "--follow-torrent=false"
    }
}

// aria2 lists each requested file in the final full results table. Torrent descriptors
// followed in memory can have their own row alongside the actual files.
fn completed_files(rows: &[String], payload: &Path) -> io::Result<BTreeSet<PathBuf>> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, tr("missing_output"));
    let root = payload.canonicalize()?;
    let mut files = BTreeSet::new();
    let mut group_started = false;
    for row in rows {
        let mut fields = row.splitn(5, '|');
        let gid = fields.next().unwrap_or_default().trim();
        let status = fields.next().ok_or_else(invalid)?.trim();
        if !gid.is_empty() {
            group_started = gid.bytes().all(|b| b.is_ascii_hexdigit()) && status == "OK";
        } else if !status.is_empty() {
            return Err(invalid());
        }
        let percent = fields.nth(1).ok_or_else(invalid)?.trim();
        if !group_started || !matches!(percent, "100" | "-") { return Err(invalid()); }
        let name = fields.next().ok_or_else(invalid)?;
        if name.starts_with("[MEMORY]") || name.starts_with("magnet:?") { continue; }
        let path = Path::new(name);
        let relative = path.strip_prefix(payload).map_err(|_| invalid())?;
        if relative.as_os_str().is_empty() || relative.components().any(|c| !matches!(c, std::path::Component::Normal(_)))
            || path.canonicalize()? != root.join(relative) || !path.is_file() {
            return Err(invalid());
        }
        files.insert(relative.to_owned());
    }
    if files.is_empty() { return Err(invalid()); }
    Ok(files)
}

fn publish_completed(files: &BTreeSet<PathBuf>, payload: &Path, folder: &Path, hash: &str, job: &proc::Job, journal: Option<&Path>) -> io::Result<Option<PathBuf>> {
    let first = files.first().ok_or_else(|| io::Error::other(tr("missing_output")))?;
    let top = Path::new(first.components().next().unwrap().as_os_str());
    let (base, name) = if files.iter().all(|p| p.starts_with(top)) {
        (top, top.as_os_str().to_owned())
    } else {
        (Path::new(""), format!("Download-{}", &hash[..10]).into())
    };
    let source = payload.join(base);
    let commit = |path: &Path| {
        if job.cancelled() { return Ok(None); }
        let Some(dir) = journal else { return publish(path, folder, &name, |_| Ok(())).map(Some) };
        fs::create_dir_all(dir)?;
        let plan = Publication { name: name.to_str().ok_or_else(|| io::Error::other(tr("missing_output")))?.to_owned(), destination: None };
        crate::settings::write_json(&dir.join("intent.json"), &plan)?;
        fs::rename(path, dir.join("ready"))?;
        publish_ready(dir, folder, &plan).map(Some)
    };
    if files.contains(base) { return commit(&source); }

    // A clean torrent directory can be published with one rename, even on filesystems
    // without hard links. Never move a directory containing an unreported entry.
    let allowed: BTreeSet<&Path> = files.iter().flat_map(|p| p.ancestors()).collect();
    let mut dirs = vec![base.to_owned()];
    let mut clean = true;
    'scan: while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(payload.join(&dir))? {
            let entry = entry?;
            let child = dir.join(entry.file_name());
            if !allowed.contains(child.as_path()) { clean = false; break 'scan; }
            if entry.file_type()?.is_dir() { dirs.push(child); }
        }
    }
    if clean { return commit(&source); }

    // Copy only when stale pieces share the output tree. A failed copy or rename leaves
    // the resumable originals in place; the destination appears atomically.
    let temp = tempfile::tempdir_in(payload.parent().unwrap())?;
    let group = temp.path().join("files");
    for file in files {
        if job.cancelled() { return Ok(None); }
        let dest = group.join(file.strip_prefix(base).expect("base shared by completed files"));
        fs::create_dir_all(dest.parent().unwrap())?;
        fs::copy(payload.join(file), dest)?;
    }
    let published = commit(&group)?;
    if published.is_some() {
        for file in files {
            let _ = fs::remove_file(payload.join(file));
            for parent in file.ancestors().skip(1).take_while(|p| !p.as_os_str().is_empty()) {
                if fs::remove_dir(payload.join(parent)).is_err() { break; }
            }
        }
    }
    Ok(published)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_reported_members_of_a_torrent_are_published_together() {
        let dir = tempfile::tempdir().unwrap();
        let payload = dir.path().join("stage/files");
        let group = payload.join("set");
        fs::create_dir_all(group.join("sub")).unwrap();
        fs::write(group.join("one"), "a").unwrap();
        fs::write(group.join("sub/two"), "b").unwrap();
        fs::write(group.join("sub/old.aria2"), "partial").unwrap();
        let rows = vec![
            "abc123|OK  |        n/a|100|[MEMORY]set.torrent".into(),
            format!("111abc|OK  |        n/a|100|{}", group.join("one").display()),
            format!("|    |           |  -|{}", group.join("sub/two").display()),
        ];
        let files = completed_files(&rows, &payload).unwrap();
        let cancelled = proc::Job::default();
        cancelled.cancel();
        assert!(publish_completed(&files, &payload, dir.path(), "0123456789", &cancelled, None).unwrap().is_none());
        assert!(group.join("one").exists());
        let out = publish_completed(&files, &payload, dir.path(), "0123456789", &proc::Job::default(), None).unwrap().unwrap();
        assert_eq!(out, dir.path().join("set"));
        assert_eq!(fs::read(out.join("one")).unwrap(), b"a");
        assert_eq!(fs::read(out.join("sub/two")).unwrap(), b"b");
        assert!(!out.join("sub/old.aria2").exists());
        assert_eq!(fs::read(group.join("sub/old.aria2")).unwrap(), b"partial");
    }

    #[test]
    fn incomplete_or_outside_results_cannot_publish_other_files() {
        let dir = tempfile::tempdir().unwrap();
        let payload = dir.path().join("files");
        fs::create_dir(&payload).unwrap();
        let other = dir.path().join("other");
        fs::write(&other, "x").unwrap();
        assert!(completed_files(&[], &payload).is_err());
        for line in [format!("aabbcc|OK| n/a|100|{}", other.display()),
                     format!("aabbcc|OK| n/a|100|{}", payload.join("../other").display()),
                     format!("aabbcc|INPR| n/a|40|{}", other.display())] {
            assert!(completed_files(&[line], &payload).is_err());
        }
    }

    #[test]
    fn protocols_and_progress() {
        for link in ["http://example.org/file", "ftp://example.org/download?name=file.torrent", "https://example.org/file.meta4"] {
            assert_eq!(torrent_follow_option(link, ""), "--follow-torrent=false");
        }
        assert_eq!(torrent_follow_option("https://example.org/a.TORRENT?q=1", ""), "--follow-torrent=mem");
        assert_eq!(torrent_follow_option("https://example.org/a.torrent", "checksum"), "--follow-torrent=false");
        for url in ["ftp://example.org/a", "magnet:?xt=urn:btih:abc", "https://x/a.TORRENT?q=1"] { assert_eq!(link(url), Some(true)); }
        for url in ["--out=x", "file:///etc/test", "magnet:?dn=missing", "https://x/a\nb"] { assert_eq!(link(url), None); }
        assert_eq!(link("https://example.org/a.m3u8"), Some(false));
        let events = std::cell::RefCell::new(Vec::new());
        progress("[#abc 1MiB/4MiB(25%) CN:2 DL:900KiB ETA:3s]", &|e| events.borrow_mut().push(e));
        assert_eq!(events.into_inner(), [Update::Progress(0.25), Update::Note(Note::Speed { speed: "900KiB".into(), eta: "3s".into() })]);
    }
}
