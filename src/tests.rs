//! Tests of the app state (no window): queueing, messages and the screens' key coverage.
use super::*;
use queue::{Outcome, State, Update};

fn app() -> App {
    // Screenshot mode: demo content, and nothing is read from or written to the user files.
    let mut app = App::fresh(Settings::default(), Some(PathBuf::from("unused.png")), mpsc::channel().1);
    app.queue = Queue::default();
    app.urls.clear();
    app
}

#[test]
fn links_are_trimmed_and_blank_lines_dropped() {
    assert_eq!(parse_urls("  https://a \r\n\n\thttps://b\n   \n"), ["https://a", "https://b"]);
    assert!(parse_urls(" \n\t\n").is_empty());
}

#[test]
fn adding_downloads_queues_each_link_once_with_the_chosen_options() {
    let mut app = app();
    app.add_downloads();
    assert_eq!((app.notice.0.key, app.notice.1, app.queue.items.len()), ("need_url", Tone::Bad, 0));
    (app.s.format, app.s.height, app.s.subs) = (0, 1440, true);
    app.urls = "https://youtu.be/a\nhttps://youtu.be/b\nhttps://youtu.be/a".into();
    app.add_downloads();
    assert_eq!((app.queue.items.len(), app.notice.0.text(), app.urls.as_str()), (2, i18n::fill("added", &[("n", "2")]), ""));
    let Work::Download { options, .. } = &app.queue.items[0].work else { panic!("a download was queued") };
    assert_eq!((options.format, options.height, options.subs), (downloader::Format::Mp4, 1440, true));
    // Options are fixed when queued: later changes only affect new items.
    app.s.format = 1;
    app.urls = "https://youtu.be/a\nhttps://youtu.be/c".into();
    app.add_downloads();
    assert_eq!(app.queue.items.len(), 3, "a link already in the queue is not added again, whatever the options");
    let Work::Download { options, .. } = &app.queue.items[2].work else { panic!("a download was queued") };
    assert_eq!(options.format, downloader::Format::Mp3);
    app.urls = "https://youtu.be/c".into();
    app.add_downloads();
    assert_eq!((app.queue.items.len(), app.notice.0.key), (3, "already"));
}

#[test]
fn dropped_files_go_to_the_matching_converter() {
    let dir = std::env::temp_dir().join(format!("xdownload2_drop_{}", std::process::id()));
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    for name in ["a.mov", "b.png", "c.txt", "sub/d.png"] {
        std::fs::write(dir.join(name), "").unwrap();
    }
    let mut app = app();
    app.s.image_target = 2;
    app.add_dropped(vec![dir.join("a.mov"), dir.join("b.png"), dir.join("c.txt")]);
    let targets: Vec<&str> = app.queue.items.iter().map(|item| match &item.work {
        Work::Convert { target, .. } => target.extension(),
        Work::Download { .. } => "download",
    }).collect();
    assert_eq!((targets, app.tab, app.notice.0.key), (vec!["mp4", "webp"], Tab::Convert, "added"));
    // A folder is searched for both kinds; subfolders only when asked.
    let mut app = self::app();
    app.add_dropped(vec![dir.clone()]);
    while !app.scans.is_empty() { app.collect_scans(); std::thread::yield_now(); }
    assert_eq!(app.queue.items.len(), 2);
    app.s.subfolders = true;
    app.add_dropped(vec![dir.clone()]);
    while !app.scans.is_empty() { app.collect_scans(); std::thread::yield_now(); }
    assert_eq!(app.queue.items.len(), 3, "the items already waiting are not added twice");
    let mut app = self::app();
    app.add_dropped(vec![dir.join("c.txt")]);
    assert_eq!((app.queue.items.len(), app.notice.0.key), (0, "need_convert_files"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn command_line_inputs_fill_the_link_box_and_the_converter() {
    let mut app = app();
    app.take_inputs(vec!["https://youtu.be/a".into(), "https://youtu.be/b".into(), "no-such-file.mov".into()]);
    assert_eq!(app.urls, "https://youtu.be/a\nhttps://youtu.be/b");
    assert!(app.queue.items.is_empty(), "a path that does not exist adds nothing");
}

#[test]
fn worker_messages_reach_the_queue_and_mark_a_finished_download() {
    let mut app = app();
    app.urls = "https://youtu.be/a".into();
    app.add_downloads();
    let id = app.queue.items[0].id;
    app.queue.start_next(Limits::new(3, false));
    for update in [Update::Progress(0.5), Update::File { path: "C:/out/Song [abcdefghijk].mp4".into(), title: "Song".into() }, Update::Finished(Outcome::Done)] {
        app.tx.send(Msg { id, update }).unwrap();
    }
    app.drain();
    assert_eq!((app.queue.items[0].state, app.queue.items[0].progress, app.downloaded), (State::Done, 1.0, true));
    assert!(!app.queue.active());
}

#[test]
fn the_save_folder_opens_once_when_the_queue_runs_dry() {
    assert!(open_folder_now(true, false, true, true));
    assert!(!open_folder_now(true, true, true, true), "still working");
    assert!(!open_folder_now(false, false, true, true), "already reported last frame");
    assert!(!open_folder_now(true, false, false, true), "only conversions ran");
    assert!(!open_folder_now(true, false, true, false), "the setting is off");
}

#[test]
fn settings_choices_map_to_targets() {
    let mut app = app();
    (app.s.format, app.s.video_target, app.s.video_height, app.s.video_quality, app.s.image_target) = (9, 2, 720, 2, 1);
    assert_eq!(app.format(), downloader::Format::M4a, "an out-of-range value is clamped");
    assert_eq!(app.video_target(), converter::Target::Video { target: converter::VideoTarget::Gif, height: 720, quality: 2 });
    assert_eq!(app.image_target(), converter::Target::Image(converter::ImageTarget::Png));
}

#[test]
fn every_screen_draws_without_showing_a_raw_key() {
    // Keys are looked up by name, so draw every screen and check no raw key reached it.
    let ctx = egui::Context::default();
    theme::setup(&ctx);
    let mut app = App::fresh(Settings::default(), Some(PathBuf::from("unused.png")), mpsc::channel().1);
    let keys: Vec<&str> = i18n::TABLE.iter().map(|row| row.0).collect();
    let output = ctx.run(egui::RawInput { screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(900.0, 3000.0))), ..Default::default() }, |ctx| {
        app.title_bar(ctx);
        app.footer(ctx);
        egui::CentralPanel::default().show(ctx, |ui| app.draw_everything(ui));
    });
    let mut texts = 0;
    for shape in &output.shapes {
        if let egui::Shape::Text(text) = &shape.shape {
            let drawn = text.galley.job.text.as_str();
            texts += 1;
            assert!(!keys.contains(&drawn) && !drawn.contains('{'), "untranslated text: {drawn}");
        }
    }
    assert!(texts > 40, "the screens were really drawn ({texts} texts)");
}

#[test]
fn download_session_survives_restart_without_stealing_an_open_windows_queue() {
    let dir = std::env::temp_dir().join(format!("xdownload2_session_{}", std::process::id()));
    let mut app = app();
    let mut first = settings::Session::open(&dir, &mut app.queue).unwrap();
    app.s.rate_kib = 500;
    app.urls = "https://example.org/file.torrent".into();
    app.add_downloads();
    first.sync(&mut app.queue).unwrap();
    let mut restored = Queue::default();
    let second = settings::Session::open(&dir, &mut restored).unwrap();
    assert!(restored.items.is_empty());
    drop(first);
    let mut session = settings::Session::open(&dir, &mut restored).unwrap();
    assert_eq!(restored.items[0].work, app.queue.items[0].work);
    assert_eq!(restored.items[0].state, State::Paused);
    assert!(!restored.active());
    let id = restored.items[0].id;
    restored.resume_downloads();
    assert_ne!(id, restored.items[0].id);
    let (running, _, _) = restored.start_next(Limits::new(1, false)).pop().unwrap();
    restored.pause_downloads();
    restored.apply(Msg { id: running, update: Update::Finished(Outcome::Cancelled) });
    restored.clear_finished();
    assert_eq!(restored.items[0].state, State::Paused);
    restored.remove(running);
    session.sync(&mut restored).unwrap();
    drop((session, second));
    assert!(std::fs::read_dir(&dir).unwrap().next().is_none());
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn cancel_all_discards_folder_scan_results_and_includes_paused_work() {
    let mut app = app();
    let (done, wait) = mpsc::channel();
    app.scans.push(std::thread::spawn(move || {
        wait.recv().unwrap();
        vec![Work::Convert { source: "late.png".into(), target: converter::Target::Image(converter::ImageTarget::Webp) }]
    }));
    assert!(app.has_pending_work(), "scanning alone must enable cancel");
    app.cancel_all();
    done.send(()).unwrap();
    app.collect_scans();
    assert!(!app.has_pending_work());
    assert!(app.queue.items.is_empty());

    app.urls = "https://example.org/a".into();
    app.add_downloads();
    app.queue.pause_downloads();
    app.active = true;
    app.downloaded = true;
    app.schedule(&egui::Context::default(), false);
    assert!(app.active && app.downloaded, "pausing must not trigger the end-of-queue transition");
    app.cancel_all();
    assert_eq!(app.queue.count(State::Cancelled), 1);
    assert!(!app.has_pending_work());
}

#[test]
fn handed_off_link_ignores_existing_clipboard_until_new_text_is_copied() {
    let mut app = app();
    app.s.original = true;
    app.take_inputs(vec!["https://example.org/selected".into()]);
    for _ in 0..2 { app.offer_clipboard("https://example.org/unrelated".into()); }
    assert_eq!(app.urls, "https://example.org/selected");
    app.offer_clipboard("https://example.org/new-copy".into());
    assert_eq!(app.urls, "https://example.org/selected\nhttps://example.org/new-copy");
}

#[test]
fn one_window_recovers_all_closed_journals_without_stealing_live_work() {
    let dir = tempfile::tempdir().unwrap();
    let opts = app().options();
    let mut live = Queue::default();
    let mut owner = settings::Session::open(dir.path(), &mut live).unwrap();
    live.add(Work::Download { url: "https://example.org/live".into(), options: opts.clone() });
    owner.sync(&mut live).unwrap();
    for slot in [1, 2] {
        settings::write_json(&dir.path().join(format!("{slot}.json")), &[(format!("https://example.org/{slot}"), &opts)]).unwrap();
    }
    let mut q = Queue::default();
    let mut session = settings::Session::open(dir.path(), &mut q).unwrap();
    assert_eq!(q.count(State::Paused), 2);
    q.remove(q.items[0].id);
    q.resume_downloads();
    session.sync(&mut q).unwrap();
    assert!(!dir.path().join("1.json").exists());
    assert!(dir.path().join("2.json").exists());
    drop((owner, session));
    let mut restored = Queue::default();
    let _session = settings::Session::open(dir.path(), &mut restored).unwrap();
    assert_eq!(restored.count(State::Paused), 2);
    assert!(restored.items.iter().any(|i| i.title.ends_with("/live")));
    assert!(restored.items.iter().any(|i| i.title.ends_with("/2")));
}

#[test]
fn recovery_keeps_same_url_with_distinct_options_and_serializes_workers() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app();
    let url = "https://example.org/video";
    let saved = app.options();
    settings::write_json(&dir.path().join("0.json"), &[(url, &saved)]).unwrap();
    app.s.height = 720;
    app.urls = url.into();
    app.add_downloads();
    let mut session = settings::Session::open(dir.path(), &mut app.queue).unwrap();
    assert_eq!(app.queue.count(State::Waiting), 1);
    assert_eq!(app.queue.count(State::Paused), 1);
    session.sync(&mut app.queue).unwrap();
    drop(session);
    let mut q = Queue::default();
    let _session = settings::Session::open(dir.path(), &mut q).unwrap();
    assert_eq!(q.count(State::Paused), 2);
    let second = q.items[1].id;
    q.retry(second);
    q.resume_downloads();
    let limits = Limits::new(3, false);
    let first = q.start_next(limits);
    assert_eq!(first.len(), 1);
    assert!(q.start_next(limits).is_empty());
    q.apply(Msg { id: first[0].0, update: Update::Finished(Outcome::Done) });
    let second = q.start_next(limits);
    assert_eq!(second.len(), 1);
    assert_ne!(first[0].1, second[0].1);
}

#[test]
fn legacy_original_resumes_prepared_torrent_without_overwriting_a_collision() {
    let root = tempfile::tempdir().unwrap();
    let journals = root.path().join("queues");
    std::fs::create_dir(&journals).unwrap();
    let mut opts = app().options();
    opts.original = true;
    opts.out_dir = root.path().to_string_lossy().into_owned();
    // Old 2.1 journals contain no task identifier.
    settings::write_json(&journals.join("0.json"), &[("offline", &opts)]).unwrap();
    let mut q = Queue::default();
    let mut session = settings::Session::open(&journals, &mut q).unwrap();
    assert_eq!(q.count(State::Paused), 1);
    session.sync(&mut q).unwrap();
    let Work::Download { options, .. } = &q.items[0].work else { unreachable!() };
    let intent = transfer::publication_dir(options).unwrap();
    std::fs::create_dir_all(intent.join("ready")).unwrap();
    std::fs::write(intent.join("ready/movie.mkv"), b"verified").unwrap();
    std::fs::write(root.path().join("set"), b"existing").unwrap();
    std::fs::write(intent.join("intent.json"), r#"{"name":"set","destination":"set"}"#).unwrap();
    drop(session);
    let mut restored = Queue::default();
    let mut session = settings::Session::open(&journals, &mut restored).unwrap();
    assert_eq!(restored.count(State::Paused), 1);
    // Hold the receipt open so Windows denies replacing it before the final rename.
    use std::os::windows::fs::OpenOptionsExt;
    let guard = std::fs::OpenOptions::new().read(true).share_mode(1).open(intent.join("intent.json")).unwrap();
    restored.resume_downloads();
    let (id, work, job) = restored.start_next(Limits::new(1, false)).pop().unwrap();
    let paused = std::cell::RefCell::new(restored);
    queue::run(work, &job, false, &|update| { paused.borrow_mut().apply(Msg { id, update }); });
    let mut restored = paused.into_inner();
    assert_eq!(restored.count(State::Paused), 1);
    assert!(!crate::tabs::item_detail(&restored.items[0]).0.is_empty());
    drop(guard);
    // Removing the paused row and re-adding it after a restart still needs no network.
    let Work::Download { url, mut options } = restored.items[0].work.clone() else { unreachable!() };
    options.task = None;
    restored.remove(id);
    session.sync(&mut restored).unwrap();
    assert!(!intent.exists());
    drop(session);
    let mut session = settings::Session::open(&journals, &mut restored).unwrap();
    restored.add(Work::Download { url, options });
    session.sync(&mut restored).unwrap();
    let (id, work, job) = restored.start_next(Limits::new(1, false)).pop().unwrap();
    let restored = std::cell::RefCell::new(restored);
    queue::run(work, &job, false, &|update| { restored.borrow_mut().apply(Msg { id, update }); });
    let mut restored = restored.into_inner();
    assert_eq!(restored.count(State::Done), 1);
    assert_eq!(std::fs::read(root.path().join("set")).unwrap(), b"existing");
    assert_eq!(std::fs::read(root.path().join("set (2)/movie.mkv")).unwrap(), b"verified");
    session.sync(&mut restored).unwrap();
    assert!(!intent.exists());
}

#[test]
fn journal_failure_keeps_waiting_work_and_recovers_large_queue() {
    let root = tempfile::tempdir().unwrap();
    let journals = root.path().join("queues");
    std::fs::write(&journals, b"busy").unwrap();
    let mut app = app();
    app.urls = "https://example.org/new".into();
    app.add_downloads();
    assert!(app.sync_downloads(root.path()).is_err());
    app.schedule(&egui::Context::default(), false);
    assert_eq!(app.queue.count(State::Waiting), 1);
    std::fs::remove_file(&journals).unwrap();
    std::fs::create_dir(&journals).unwrap();
    let options = app.options();
    let mut pending: Vec<_> = (0..5000).map(|n| (format!("https://example.org/{n}"), &options)).collect();
    pending.push(("ftp://name:private@localhost/old".into(), &options));
    settings::write_json(&journals.join("0.json"), &pending).unwrap();
    app.sync_downloads(root.path()).unwrap();
    assert_eq!(app.queue.count(State::Paused), 5000);
    assert_eq!(app.queue.count(State::Waiting), 1);
    assert!(!std::fs::read_to_string(journals.join("0.json")).unwrap().contains("private"));
}

#[test]
fn credentials_and_disabled_playlist_selections_do_not_enter_new_jobs() {
    let mut app = app();
    app.urls = "https://user:secret@example.org/movie".into();
    app.add_downloads();
    assert!(app.queue.items.is_empty());
    assert_eq!(app.notice.0.key, "password_url");
    assert!(transfer::link(&app.urls).is_none());
    assert!(update::new_links(&app.urls, "", true).is_empty());
    app.urls = "https://example.org/movie".into();
    app.playlist_items = "1,3".into();
    app.s.playlist = false;
    app.add_downloads();
    let entry = queue::history_entry(&app.queue.items[0], std::path::Path::new("movie.mp4"), "movie".into()).unwrap();
    assert_eq!(entry.playlist, Some(false));
    assert!(entry.playlist_items.is_empty());
}

#[test]
fn damaged_journal_is_preserved_and_other_queues_remain_durable() {
    let dir = tempfile::tempdir().unwrap();
    let bad = dir.path().join("0.json");
    std::fs::write(&bad, "damaged").unwrap();
    let mut app = app();
    let mut session = settings::Session::open(dir.path(), &mut app.queue).unwrap();
    assert_eq!(session.recovery_warnings.len(), 1);
    assert!(session.recovery_warnings[0].contains(&*bad.to_string_lossy()));
    app.urls = "https://example.org/one".into();
    app.add_downloads();
    session.sync(&mut app.queue).unwrap();
    drop(session);

    app.queue = Queue::default();
    let mut recovered = settings::Session::open(dir.path(), &mut app.queue).unwrap();
    assert_eq!(app.queue.count(State::Paused), 1);
    app.urls = "https://example.org/two".into();
    app.add_downloads();
    recovered.sync(&mut app.queue).unwrap();
    drop(recovered);
    let mut restored = Queue::default();
    let _session = settings::Session::open(dir.path(), &mut restored).unwrap();
    assert_eq!(restored.count(State::Paused), 2);
    assert_eq!(std::fs::read_to_string(bad).unwrap(), "damaged");
}

#[test]
fn media_selections_and_checksum_are_validated_before_queueing() {
    let mut app = app();
    app.s.playlist = true;
    app.s.rate_kib = 512;
    app.urls = "https://example.org/watch".into();
    app.playlist_items = "4-1".into();
    app.add_downloads();
    assert!(app.queue.items.is_empty());
    app.playlist_items = "1,3-5".into();
    app.clip_start = 4;
    app.add_downloads();
    assert_eq!(app.notice.0.key, "invalid_clip");
    app.clip_end = 8;
    app.add_downloads();
    let Work::Download { options, url } = &app.queue.items[0].work else { unreachable!() };
    let args = downloader::build_args(url, options, "ffmpeg", None);
    for pair in [["--download-sections", "*4-8"], ["--playlist-items", "1,3-5"], ["--limit-rate", "512K"]] {
        assert!(args.windows(2).any(|a| a == pair));
    }
    assert!(args.iter().any(|a| a.contains("[4-8].%(ext)s")));
    app.s.original = true;
    app.sha256 = "bad".into();
    app.urls = "https://example.org/file.zip".into();
    app.add_downloads();
    assert_eq!(app.notice.0.key, "invalid_sha");
    assert_eq!(app.queue.items.len(), 1);
}

/// Manual end-to-end checks against the real network (downloads yt-dlp / ffmpeg on first run):
/// `cargo test --release live -- --ignored --nocapture --test-threads 1`
mod live {
    use super::*;
    use std::path::Path;
    use std::time::Instant;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("xdownload2_live_{}_{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Runs the queue to the end the way the app does, without a window.
    fn run_queue(queue: &mut Queue, limits: Limits, use_gpu: bool) -> Vec<PathBuf> {
        let (tx, rx) = mpsc::channel::<Msg>();
        let mut files = Vec::new();
        while queue.active() {
            for (id, work, job) in queue.start_next(limits) {
                let tx = tx.clone();
                std::thread::spawn(move || queue::run(work, &job, use_gpu, &|update| {
                    let _ = tx.send(Msg { id, update });
                }));
            }
            let Ok(msg) = rx.recv_timeout(std::time::Duration::from_secs(600)) else { panic!("no worker message for 10 minutes") };
            if let Update::File { path, .. } = &msg.update {
                files.push(path.clone());
            }
            queue.apply(msg);
        }
        for item in &queue.items {
            println!("  {:?} {} {:?}", item.state, item.title, item.note);
        }
        files
    }

    fn options(format: downloader::Format, dir: &Path) -> downloader::Options {
        downloader::Options { format, height: 480, subs: false, embed_info: false, playlist: false, original: false, task: None, sha256: String::new(), rate_kib: 0, clip: None, playlist_items: String::new(), out_dir: dir.to_string_lossy().into_owned(), photos: false }
    }

    #[test]
    #[ignore = "set XDOWNLOAD_TEST_PHOTO_POST to a public post of photos; uses the network and the cached yt-dlp"]
    fn live_photo_post_asks_and_then_saves_every_photo() {
        let Ok(url) = std::env::var("XDOWNLOAD_TEST_PHOTO_POST") else { return };
        let dir = tempfile::tempdir().unwrap();
        let mut queue = Queue::default();
        let id = queue.add(Work::Download { url, options: options(downloader::Format::Mp4, dir.path()) }).unwrap();
        let limits = Limits::new(1, false);
        assert!(run_queue(&mut queue, limits, false).is_empty(), "nothing is saved before the answer");
        assert_eq!((queue.items[0].state, &queue.items[0].note), (State::Failed, &queue::Note::Photos));
        queue.save_photos(queue.items[0].id);
        let files = run_queue(&mut queue, limits, false);
        assert!(queue.items[0].id != id && queue.items[0].state == State::Done && !files.is_empty());
        for file in &files {
            let size = std::fs::metadata(file).unwrap().len();
            println!("  {size} bytes {}", file.display());
            assert!(file.starts_with(dir.path()) && size > 10_000);
        }
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().flatten().filter(|e| e.path().is_file()).count(), files.len(), "no partial files stay behind");
        if let Ok(keep) = std::env::var("XDOWNLOAD_TEST_KEEP") {
            for file in &files { std::fs::copy(file, Path::new(&keep).join(file.file_name().unwrap())).unwrap(); }
        }
    }

    fn serve_file(name: &str, bytes: Vec<u8>) -> (String, std::sync::Arc<std::sync::atomic::AtomicBool>, std::sync::Arc<std::sync::Mutex<String>>) {
        serve_typed_file(name, bytes, "application/octet-stream")
    }

    fn serve_typed_file(name: &str, bytes: Vec<u8>, content_type: &'static str) -> (String, std::sync::Arc<std::sync::atomic::AtomicBool>, std::sync::Arc<std::sync::Mutex<String>>) {
        serve_resource(name, std::sync::Arc::new(std::sync::Mutex::new((bytes, None))), content_type)
    }

    fn serve_resource(name: &str, resource: std::sync::Arc<std::sync::Mutex<(Vec<u8>, Option<String>)>>, content_type: &'static str) -> (String, std::sync::Arc<std::sync::atomic::AtomicBool>, std::sync::Arc<std::sync::Mutex<String>>) {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;
        use std::sync::{Arc, atomic::{AtomicBool, Ordering}};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/{name}", listener.local_addr().unwrap());
        let saw_range = Arc::new(AtomicBool::new(false));
        let range = saw_range.clone();
        let filename = Arc::new(std::sync::Mutex::new(String::new()));
        let disposition = filename.clone();
        std::thread::spawn(move || {
            for mut client in listener.incoming().flatten() {
                let current = resource.lock().unwrap();
                let (bytes, etag) = &*current;
                let mut requested = None;
                let mut head = false;
                let mut if_match = None;
                for line in BufReader::new(&mut client).lines().map_while(Result::ok) {
                    if line.is_empty() { break; }
                    head |= line.starts_with("HEAD ");
                    if let Some((key, value)) = line.split_once(':') {
                        if key.eq_ignore_ascii_case("if-match") { if_match = Some(value.trim().to_owned()); }
                    }
                    if let Some(value) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
                        let (start, end) = value.split_once('-').unwrap();
                        requested = Some((start.parse::<usize>().unwrap(), end.parse().unwrap_or(bytes.len()-1)));
                    }
                }
                if if_match.is_some() && if_match != *etag {
                    let _ = write!(client, "HTTP/1.1 412 Precondition Failed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    continue;
                }
                let (start, end) = requested.unwrap_or((0, bytes.len()-1));
                if start >= bytes.len() || end < start {
                    let _ = write!(client, "HTTP/1.1 416 Range Not Satisfiable\r\nConnection: close\r\n\r\n");
                    continue;
                }
                let end = end.min(bytes.len()-1);
                let header = if requested.is_some() {
                    if start > 0 { range.store(true, Ordering::Relaxed); }
                    format!("206 Partial Content\r\nContent-Range: bytes {start}-{end}/{}", bytes.len())
                } else { "200 OK".into() };
                let name = disposition.lock().unwrap().clone();
                let disposition = if name.is_empty() { String::new() } else { format!("Content-Disposition: attachment; filename=\"{name}\"\r\n") };
                let tag = etag.as_ref().map_or_else(String::new, |v| format!("ETag: {v}\r\n"));
                let _ = write!(client, "HTTP/1.1 {header}\r\n{tag}{disposition}Content-Type: {content_type}\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n\r\n", end-start+1);
                if !head { let _ = client.write_all(&bytes[start..=end]); }
            }
        });
        (url, saw_range, filename)
    }

    #[test]
    #[ignore = "uses the cached aria2 binary with a version-changing local server"]
    fn live_unchecked_resume_never_mixes_remote_versions() {
        use std::sync::{Arc, Mutex, atomic::Ordering};
        for (tagged, changed) in [(false, true), (true, true), (true, false)] {
            let data = vec![b'A'; 4 * 1024 * 1024];
            let resource = Arc::new(Mutex::new((data, tagged.then(|| "\"a\"".to_owned()))));
            let (url, range, _) = serve_resource("original.bin", resource.clone(), "application/octet-stream");
            let dir = tempfile::tempdir().unwrap();
            let mut opts = options(downloader::Format::Mp4, dir.path());
            opts.original = true;
            opts.rate_kib = 512;
            interrupt_transfer(Work::Download { url: url.clone(), options: opts.clone() });
            if changed {
                let mut value = resource.lock().unwrap();
                value.0.fill(b'B');
                value.1 = tagged.then(|| "\"b\"".into());
            }
            range.store(false, Ordering::Relaxed);
            opts.rate_kib = 0;
            let mut q = Queue::default();
            q.add(Work::Download { url, options: opts });
            assert_eq!(run_queue(&mut q, Limits::new(1, false), false), [dir.path().join("original.bin")]);
            assert_eq!(range.load(Ordering::Relaxed), tagged && !changed);
            assert!(std::fs::read(dir.path().join("original.bin")).unwrap() == resource.lock().unwrap().0);
        }
    }

    #[test]
    #[ignore = "uses the cached aria2 binary with long Windows filenames"]
    fn live_long_original_name_and_trailing_unicode_space_survive_publication() {
        use std::os::windows::ffi::OsStrExt;
        let root = tempfile::tempdir().unwrap();
        let width = root.path().as_os_str().encode_wide().count();
        let folder = root.path().join("d".repeat(58usize.saturating_sub(width).max(1)));
        std::fs::create_dir_all(&folder).unwrap();
        for name in [format!("{}.bin", "x".repeat(180)), "trailing.bin\u{a0}".into()] {
            let url_name: String = url::form_urlencoded::byte_serialize(name.as_bytes()).collect();
            let (url, _, _) = serve_file(&url_name, b"verified".to_vec());
            let mut opts = options(downloader::Format::Mp4, &folder);
            opts.original = true;
            opts.task = Some(uuid::Uuid::new_v4());
            let mut q = Queue::default();
            q.add(Work::Download { url, options: opts });
            let expected = folder.join(&name);
            assert_eq!(run_queue(&mut q, Limits::new(1, false), false), [expected.clone()]);
            assert_eq!(std::fs::read(expected).unwrap(), b"verified");
        }
    }

    #[test]
    #[ignore = "uses the cached aria2 binary and a local HTTP server"]
    fn live_direct_files_keep_the_response_even_with_descriptor_mime() {
        let dir = tempfile::tempdir().unwrap();
        let mut opts = options(downloader::Format::Mp4, dir.path());
        opts.original = true;
        // Neither body is a valid descriptor. Following it would fail instead of saving it.
        for (name, mime) in [("a.bin", "application/x-bittorrent"), ("b.bin", "application/metalink4+xml")] {
            let bytes = b"original response";
            let (url, _, _) = serve_typed_file(name, bytes.to_vec(), mime);
            let mut q = Queue::default();
            q.add(Work::Download { url, options: opts.clone() });
            assert_eq!(run_queue(&mut q, Limits::new(1, false), false), [dir.path().join(name)]);
            assert_eq!(std::fs::read(dir.path().join(name)).unwrap(), bytes);
        }
    }

    #[test]
    #[ignore = "uses the verified aria2 binary and a child test process"]
    fn live_process_exit_after_publication() {
        const CHILD: &str = "XDOWNLOAD_TEST_CRASH_QUEUE";
        if let Some(journals) = std::env::var_os(CHILD) {
            let mut q = Queue::default();
            let _session = settings::Session::open(Path::new(&journals), &mut q).unwrap();
            q.resume_downloads();
            let (_, work, job) = q.start_next(Limits::new(1, false)).pop().unwrap();
            queue::run(work, &job, false, &|update| {
                if matches!(update, Update::File { .. }) { std::process::exit(73); }
            });
            panic!("child never published its download");
        }
        let root = tempfile::tempdir().unwrap();
        let journals = root.path().join("queues");
        let (url, _, _) = serve_file("sample.bin", b"download".to_vec());
        let mut opts = options(downloader::Format::Mp4, root.path());
        opts.original = true;
        let work = Work::Download { url, options: opts };
        let mut q = Queue::default();
        let mut session = settings::Session::open(&journals, &mut q).unwrap();
        q.add(work.clone());
        session.sync(&mut q).unwrap();
        drop(session);
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "tests::live::live_process_exit_after_publication", "--ignored"])
            .env(CHILD, &journals).status().unwrap();
        assert_eq!(status.code(), Some(73));
        let history_path = root.path().join("history.json");
        std::fs::write(&history_path, "unreadable history").unwrap();
        // A second crash after history is saved but before the queue sync must also be safe.
        for _ in 0..2 {
            let mut q = Queue::default();
            let _session = settings::Session::open(&journals, &mut q).unwrap();
            assert_eq!(q.count(State::Done), 1);
            assert!(_session.recovery_warnings.is_empty());
            assert!(q.start_next(Limits::new(1, false)).is_empty());
            assert_eq!(std::fs::read(q.items[0].file.as_ref().unwrap()).unwrap(), b"download");
            let history: Vec<Entry> = serde_json::from_slice(&std::fs::read(root.path().join("history.json")).unwrap()).unwrap();
            assert_eq!(history.len(), 1);
            assert!(!root.path().join("sample (2).bin").exists());
        }
        let backup = std::fs::read_dir(root.path()).unwrap().flatten().map(|entry| entry.path())
            .find(|p| p.extension().is_some_and(|e| e == "bak")).unwrap();
        assert_eq!(std::fs::read(backup).unwrap(), b"unreadable history");
        let mut restored = Queue::default();
        let mut session = settings::Session::open(&journals, &mut restored).unwrap();
        restored.add(work);
        session.sync(&mut restored).unwrap();
        assert_eq!(run_queue(&mut restored, Limits::new(1, false), false), [root.path().join("sample (2).bin")]);
        session.sync(&mut restored).unwrap();
        assert!(!journals.join("0.json").exists());
    }

    #[test]
    #[ignore = "uses the cached FFmpeg binary"]
    fn live_conversion_publishes_only_finished_files() {
        use converter::{Encoder, ImageTarget, Target, VideoTarget};
        let dir = tempfile::tempdir().unwrap();
        let job = Job::default();
        let ffmpeg = binaries::ensure_ffmpeg(&job, &mut |_| {}).unwrap();
        let source = dir.path().join("recording.mkv");
        assert!(proc::command(&ffmpeg).args(["-loglevel","error","-f","lavfi","-i","testsrc=size=320x241:rate=5",
            "-f","lavfi","-i","anullsrc","-t","1","-c:v","ffv1","-c:a","pcm_s16le"]).arg(&source).status().unwrap().success());
        for target in [VideoTarget::Mp4, VideoTarget::Mp3, VideoTarget::Gif] {
            let target = Target::Video { target, height: 1080, quality: 1 };
            let path = source.with_extension(target.extension());
            let output = converter::convert(&source, target, &ffmpeg, Encoder::Cpu, &job, &mut |_| {
                assert!(!path.exists(), "the final name appeared during encoding");
            }).unwrap();
            assert_eq!(output.code, 0);
            assert_eq!(output.dest, path);
            if path.extension().unwrap() == "mp4" { assert!(streams(&path).contains("x240")); }
        }
        let photo = dir.path().join("photo.bmp");
        image::RgbaImage::new(32, 32).save_with_format(&photo, image::ImageFormat::Png).unwrap();
        for target in [ImageTarget::Jpg, ImageTarget::Png, ImageTarget::Webp] {
            let output = converter::convert(&photo, Target::Image(target), &ffmpeg, Encoder::Cpu, &job, &mut |_| {}).unwrap();
            assert_eq!(output.code, 0);
            assert!(output.dest.metadata().unwrap().len() > 0);
        }
    }

    #[test]
    #[ignore = "uses cached yt-dlp and FFmpeg with local format metadata"]
    fn live_quality_changes_and_height_cap() {
        let dir = tempfile::tempdir().unwrap();
        let job = Job::default();
        let ffmpeg = binaries::ensure_ffmpeg(&job, &mut |_| {}).unwrap();
        let ytdlp = binaries::ensure_ytdlp(&job, &mut |_| {}).unwrap();
        let mut formats = Vec::new();
        for height in [480, 720] {
            let source = dir.path().join(format!("input{height}.mp4"));
            assert!(proc::command(&ffmpeg).args(["-loglevel","error","-f","lavfi","-i",
                &format!("color=black:s={height}x{height}:r=1"),"-f","lavfi","-i","anullsrc","-t","1",
                "-c:v","libx264","-c:a","aac"]).arg(&source).status().unwrap().success());
            let (url, _, _) = serve_file("file.mp4", std::fs::read(source).unwrap());
            formats.push(serde_json::json!({"url":url,"format_id":height.to_string(),"height":height,
                "width":height,"ext":"mp4","vcodec":"avc1","acodec":"aac"}));
        }
        let info = dir.path().join("sample.info.json");
        settings::write_json(&info, &serde_json::json!({"id":"sample","title":"Sample","extractor":"generic",
            "extractor_key":"Generic","webpage_url":"http://localhost/sample","formats":formats})).unwrap();
        let mut opts = options(downloader::Format::Mp4, dir.path());
        for height in [480, 720, 240] {
            opts.height = height;
            let mut args = downloader::build_args("unused", &opts, &ffmpeg, None);
            args.truncate(args.len()-2);
            let output = proc::command(&ytdlp).args(args).args(["--ignore-config","--no-simulate","--load-info-json"])
                .arg(&info).output().unwrap();
            assert_eq!(output.status.success(), height != 240, "{}", String::from_utf8_lossy(&output.stderr));
            let suffix = format!(" [{height}p].mp4");
            let path = std::fs::read_dir(dir.path()).unwrap().flatten().map(|e| e.path())
                .find(|p| p.file_name().unwrap().to_string_lossy().ends_with(&suffix));
            if height != 240 {
                assert_eq!(std::fs::read(path.unwrap()).unwrap(), std::fs::read(dir.path().join(format!("input{height}.mp4"))).unwrap());
            } else { assert!(path.is_none()); }
        }
    }

    #[test]
    #[ignore = "uses the cached yt-dlp and FFmpeg binaries"]
    fn live_media_clip_from_local_origin() {
        let dir = temp("clip");
        let source = dir.join("source.mp4");
        let ffmpeg = binaries::ensure_ffmpeg(&Job::default(), &mut |_| {}).unwrap();
        assert!(proc::command(&ffmpeg).args(["-loglevel", "error", "-f", "lavfi", "-i", "testsrc2=size=96x64:rate=10",
            "-t", "8", "-c:v", "libx264", "-g", "10", "-bf", "0", "-movflags", "+faststart"]).arg(&source).status().unwrap().success());
        let (url, _, _) = serve_file("source.mp4", std::fs::read(source).unwrap());
        let mut opts = options(downloader::Format::Mp4, &dir);
        opts.height = 0; // The generic HTTP source advertises no height.
        opts.clip = Some((2, 5));
        let mut queue = Queue::default();
        queue.add(Work::Download { url, options: opts });
        let files = run_queue(&mut queue, Limits::new(1, false), false);
        assert_eq!(files.len(), 1);
        let info = streams(&files[0]);
        assert!(info.contains("Duration: 00:00:03."), "{info}");
    }

    #[test]
    #[ignore = "downloads the verified aria2 binary on first use"]
    fn live_original_pause_resume_and_checksum() {
        use std::sync::atomic::Ordering;
        use sha2::{Digest, Sha256};

        let data: Vec<_> = (0..8 * 1024 * 1024).map(|n| (n % 251) as u8).collect();
        let (url, saw_range, _) = serve_file("asset.bin", data.clone());
        let dir = temp("original");
        std::fs::write(dir.join("asset.bin"), "existing").unwrap();
        let mut opts = options(downloader::Format::Mp4, &dir);
        opts.original = true;
        opts.sha256 = format!("{:x}", Sha256::digest(&data));
        opts.rate_kib = 1024;
        binaries::ensure_aria2(&Job::default(), &mut |_| {}).unwrap();
        let work = Work::Download { url, options: opts };
        interrupt_transfer(work.clone());
        let mut q = Queue::default();
        q.add(work.clone());
        let paths = run_queue(&mut q, Limits::new(1, false), false);
        assert_eq!(q.items[0].state, State::Done);
        assert_eq!(paths, [dir.join("asset (2).bin")]);
        assert_eq!(std::fs::read(&paths[0]).unwrap(), data);
        assert_eq!(std::fs::read(dir.join("asset.bin")).unwrap(), b"existing");
        assert!(saw_range.load(Ordering::Relaxed), "resumed from a saved byte range");
        let Work::Download { url, mut options } = work else { unreachable!() };
        options.sha256 = "0".repeat(64);
        options.rate_kib = 0;
        q.add(Work::Download { url, options });
        assert!(run_queue(&mut q, Limits::new(1, false), false).is_empty());
        assert_eq!(q.items[1].state, State::Failed);
        assert!(!dir.join("asset (3).bin").exists());
    }

    fn interrupt_transfer(work: Work) {
        let job = Job::default();
        let interrupted = std::cell::Cell::new(false);
        queue::run(work, &job, false, &|update| match update {
            Update::Progress(p) if (0.35..1.0).contains(&p) => job.cancel(),
            Update::Finished(Outcome::Cancelled) => interrupted.set(true),
            _ => {}
        });
        assert!(interrupted.get(), "expected a partial transfer");
    }

    #[test]
    #[ignore = "uses the verified aria2 binary"]
    fn live_changed_filename_publishes_only_verified_file_and_late_pause_stays_done() {
        use sha2::{Digest, Sha256};
        let data = vec![0x5a; 8 * 1024 * 1024];
        let (url, _, filename) = serve_file("download", data.clone());
        let dir = tempfile::tempdir().unwrap();
        let mut opts = options(downloader::Format::Mp4, dir.path());
        opts.original = true;
        opts.sha256 = format!("{:x}", Sha256::digest(&data));
        opts.rate_kib = 1024;
        binaries::ensure_aria2(&Job::default(), &mut |_| {}).unwrap();
        *filename.lock().unwrap() = "A.bin".into();
        interrupt_transfer(Work::Download { url: url.clone(), options: opts.clone() });
        let stage = std::fs::read_dir(dir.path().join(".xdownload2")).unwrap().next().unwrap().unwrap().path().join("files");
        assert!(stage.join("A.bin.aria2").is_file());
        *filename.lock().unwrap() = "B.bin".into();
        opts.rate_kib = 0;
        let mut queue = Queue::default();
        queue.add(Work::Download { url, options: opts });
        let (id, work, job) = queue.start_next(Limits::new(1, false)).pop().unwrap();
        let queue = std::cell::RefCell::new(queue);
        let expected = dir.path().join("B.bin");
        queue::run(work, &job, false, &|update| {
            let mut queue = queue.borrow_mut();
            if let Update::File { path, .. } = &update {
                assert_eq!(path, &expected);
                queue.pause(id);
                job.cancel(); // deterministic pause between publication and Finished
            }
            queue.apply(Msg { id, update });
        });
        let mut queue = queue.into_inner();
        assert_eq!(queue.items[0].state, State::Done);
        queue.resume_downloads();
        assert!(queue.start_next(Limits::new(1, false)).is_empty());
        assert_eq!(std::fs::read(expected).unwrap(), data);
        assert!(stage.join("A.bin").is_file() && stage.join("A.bin.aria2").is_file());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    const LINKS: [&str; 3] = ["https://www.youtube.com/watch?v=jNQXAC9IVRw", "https://www.youtube.com/watch?v=aqz-KE-bpKQ", "https://www.youtube.com/watch?v=YE7VzlLtp-4"];

    /// The stream list ffmpeg prints (on stderr) when given only an input.
    fn streams(file: &Path) -> String {
        let ffmpeg = binaries::ensure_ffmpeg(&Job::default(), &mut |_| {}).unwrap();
        let output = proc::command(&ffmpeg).args(["-hide_banner", "-i"]).arg(file).output().unwrap();
        String::from_utf8_lossy(&output.stderr).into_owned()
    }

    #[test]
    #[ignore]
    fn live_parallel_downloads_beat_sequential_ones() {
        let mut seconds = Vec::new();
        for parallel in [1, 3] {
            let dir = temp(&format!("parallel{parallel}"));
            let mut queue = Queue::default();
            for link in LINKS {
                queue.add(Work::Download { url: link.into(), options: options(downloader::Format::Mp4, &dir) });
            }
            let started = Instant::now();
            let files = run_queue(&mut queue, Limits::new(parallel, false), false);
            seconds.push(started.elapsed().as_secs_f32());
            assert_eq!((queue.count(State::Done), files.len()), (3, 3), "parallel {parallel}");
            assert!(files.iter().all(|file| file.is_file()));
            let _ = std::fs::remove_dir_all(dir);
        }
        println!("3 downloads: one at a time {:.1}s, three at once {:.1}s", seconds[0], seconds[1]);
        assert!(seconds[1] < seconds[0], "three at once must be faster");
    }

    #[test]
    #[ignore]
    fn live_formats_and_embedded_extras() {
        let dir = temp("formats");
        let mut queue = Queue::default();
        let mut rich = options(downloader::Format::Mp4, &dir);
        (rich.subs, rich.embed_info) = (true, true);
        queue.add(Work::Download { url: LINKS[0].into(), options: rich });
        // Different links: one link is only ever downloaded once at a time.
        queue.add(Work::Download { url: LINKS[2].into(), options: options(downloader::Format::M4a, &dir) });
        queue.add(Work::Download { url: LINKS[1].into(), options: options(downloader::Format::Mp3, &dir) });
        assert!(queue.add(Work::Download { url: LINKS[0].into(), options: options(downloader::Format::Mp3, &dir) }).is_none());
        queue.add(Work::Download { url: "https://www.youtube.com/watch?v=xxxxxxxxxxx".into(), options: options(downloader::Format::Mp3, &dir) });
        let files = run_queue(&mut queue, Limits::new(3, false), false);
        assert_eq!((queue.count(State::Done), queue.count(State::Failed)), (3, 1), "a bad link fails alone");
        let mut extensions: Vec<String> = files.iter().map(|file| file.extension().unwrap().to_string_lossy().into_owned()).collect();
        extensions.sort();
        assert_eq!(extensions, ["m4a", "mp3", "mp4"]);
        let mp4 = files.iter().find(|file| file.extension().unwrap() == "mp4").unwrap();
        let listing = streams(mp4);
        println!("{listing}");
        assert!(listing.contains("Subtitle:") && listing.contains("attached pic"), "subtitles and thumbnail are inside the file");
        let leftovers: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|name| name.ends_with(".vtt") || name.ends_with(".webp") || name.ends_with(".part")).collect();
        assert!(leftovers.is_empty(), "no side files are left: {leftovers:?}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    #[ignore]
    fn live_conversions_on_gpu_and_cpu() {
        use converter::{ImageTarget, Target, VideoTarget};
        let dir = temp("convert");
        // A 1080p source with detail, so the encoders have real work.
        let mut queue = Queue::default();
        let mut source = options(downloader::Format::Mp4, &dir);
        source.height = 1080;
        queue.add(Work::Download { url: LINKS[1].into(), options: source });
        let video = run_queue(&mut queue, Limits::new(1, false), false)[0].clone();
        let ffmpeg = binaries::ensure_ffmpeg(&Job::default(), &mut |_| {}).unwrap();
        let encoder = converter::detect_encoder(&ffmpeg);
        println!("hardware encoder: {encoder:?}");
        let mp4 = Target::Video { target: VideoTarget::Mp4, height: 720, quality: 1 };
        let mut seconds = Vec::new();
        for use_gpu in [false, true] {
            let mut queue = Queue::default();
            queue.add(Work::Convert { source: video.clone(), target: mp4 });
            let started = Instant::now();
            let files = run_queue(&mut queue, Limits::new(1, use_gpu), use_gpu);
            seconds.push(started.elapsed().as_secs_f32());
            assert_eq!(queue.count(State::Done), 1);
            let listing = streams(&files[0]);
            assert!(listing.contains("Video: h264") && listing.contains("Audio: aac") && listing.contains("x720"), "{listing}");
            println!("  {} = {} bytes", files[0].file_name().unwrap().to_string_lossy(), files[0].metadata().unwrap().len());
        }
        println!("720p H.264 conversion: CPU {:.1}s, {encoder:?} {:.1}s", seconds[0], seconds[1]);
        if encoder != converter::Encoder::Cpu {
            assert!(seconds[1] < seconds[0], "the hardware encoder must be faster");
        }
        // The other targets, and many images at once.
        let mut queue = Queue::default();
        for target in [VideoTarget::Mp3, VideoTarget::Gif] {
            queue.add(Work::Convert { source: video.clone(), target: Target::Video { target, height: 0, quality: 1 } });
        }
        let pictures = dir.join("pictures");
        std::fs::create_dir_all(&pictures).unwrap();
        for n in 0..24u8 {
            image::RgbaImage::from_fn(1600, 1200, |x, y| image::Rgba([(x % 256) as u8, (y % 256) as u8, n * 10, 255])).save(pictures.join(format!("p{n:02}.png"))).unwrap();
        }
        for target in [ImageTarget::Jpg, ImageTarget::Webp] {
            for source in converter::collect_media_files(&[pictures.clone()], Target::Image(target), false) {
                queue.add(Work::Convert { source, target: Target::Image(target) });
            }
        }
        let mut image_seconds = Vec::new();
        for image_limit in [1, Limits::new(1, false).image] {
            let mut batch = Queue::default();
            for n in 0..24 {
                batch.add(Work::Convert { source: pictures.join(format!("p{n:02}.png")), target: Target::Image(ImageTarget::Jpg) });
            }
            let started = Instant::now();
            run_queue(&mut batch, Limits { download: 1, video: 1, image: image_limit }, false);
            image_seconds.push(started.elapsed().as_secs_f32());
            assert_eq!(batch.count(State::Done), 24);
        }
        println!("24 images to JPG: one at a time {:.1}s, {} at once {:.1}s", image_seconds[0], Limits::new(1, false).image, image_seconds[1]);
        assert!(image_seconds[1] < image_seconds[0], "images at once must be faster");
        let started = Instant::now();
        let files = run_queue(&mut queue, Limits::new(1, false), false);
        println!("mp3 + gif + 48 image conversions in {:.1}s", started.elapsed().as_secs_f32());
        assert_eq!((queue.count(State::Done), queue.items.len()), (50, 50));
        assert!(files.iter().all(|file| file.metadata().is_ok_and(|meta| meta.len() > 0)));
        let _ = std::fs::remove_dir_all(dir);
    }
}

