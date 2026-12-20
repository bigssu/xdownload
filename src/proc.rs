//! Runs yt-dlp / ffmpeg without a console window, streams their output by line and lets the
//! UI cancel them from another thread.
use std::io::{BufRead, BufReader, Read};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::{ChildExt, CommandExt};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Mutex};

/// Keeps a console window from flashing up for every child process.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// Exit code reported for a cancelled run.
pub const CANCELLED: i32 = -1;

/// A command that never shows a console window and never waits on stdin.
pub fn command(program: &str) -> Command {
    let mut command = Command::new(program);
    command.stdin(Stdio::null()).creation_flags(CREATE_NO_WINDOW);
    command
}

/// One unit of background work (a batch of downloads or conversions) that can be cancelled.
#[derive(Default)]
pub struct Job {
    cancel: AtomicBool,
    tree: Mutex<Option<OwnedHandle>>,
}

impl Job {
    pub const fn new() -> Self {
        Self { cancel: AtomicBool::new(false), tree: Mutex::new(None) }
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }

    /// Stops the job and kills the running process together with its children (yt-dlp starts
    /// its own ffmpeg, which would otherwise keep running and hold the output file).
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
        if let Some(tree) = self.tree.lock().unwrap().as_ref() {
            // SAFETY: the job handle stays open under the mutex.
            unsafe { windows_sys::Win32::System::JobObjects::TerminateJobObject(tree.as_raw_handle(), 1) };
        }
    }
}

fn process_tree() -> std::io::Result<OwnedHandle> {
    use windows_sys::Win32::System::JobObjects::*;
    // SAFETY: no name or security attributes. OwnedHandle closes our only job handle.
    let raw = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    if raw.is_null() { return Err(std::io::Error::last_os_error()); }
    let tree = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    if unsafe { SetInformationJobObject(raw, JobObjectExtendedLimitInformation,
        (&raw const limits).cast(), std::mem::size_of_val(&limits) as u32) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(tree)
}

/// Runs `program` and calls `on_line` for every non-empty output line (stdout and stderr).
/// Returns the exit code, or `CANCELLED` when the job was cancelled.
pub fn run(program: &str, args: &[String], job: &Job, mut on_line: impl FnMut(&str)) -> std::io::Result<i32> {
    if job.cancelled() {
        return Ok(CANCELLED);
    }
    use windows_sys::Win32::System::{JobObjects::AssignProcessToJobObject, Threading::{CREATE_SUSPENDED, ResumeThread}};
    let tree = process_tree()?;
    let mut child = command(program).creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED)
        .args(args).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    // A suspended worker cannot open its files or start descendants before assignment.
    if unsafe { AssignProcessToJobObject(tree.as_raw_handle(), child.as_raw_handle()) } == 0 {
        let error = std::io::Error::last_os_error();
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }
    {
        let mut active = job.tree.lock().unwrap();
        if job.cancelled() { return Ok(CANCELLED); }
        if unsafe { ResumeThread(child.main_thread_handle().as_raw_handle()) } == u32::MAX {
            return Err(std::io::Error::last_os_error());
        }
        *active = Some(tree);
    }
    let (tx, rx) = mpsc::channel::<String>();
    // Both pipes are drained on their own threads: a full, unread pipe would block the child.
    let readers = [
        child.stdout.take().map(|pipe| spawn_reader(pipe, tx.clone())),
        child.stderr.take().map(|pipe| spawn_reader(pipe, tx.clone())),
    ];
    drop(tx);
    for line in rx {
        on_line(&line);
    }
    for reader in readers.into_iter().flatten() {
        let _ = reader.join();
    }
    let status = child.wait();
    job.tree.lock().unwrap().take();
    let status = status?;
    Ok(if job.cancelled() { CANCELLED } else { status.code().unwrap_or(1) })
}

fn spawn_reader(pipe: impl Read + Send + 'static, tx: mpsc::Sender<String>) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut reader = BufReader::new(pipe);
        let mut buffer = Vec::new();
        // Progress updates may end in a bare carriage return, so split on both.
        while matches!(reader.read_until(b'\n', &mut buffer), Ok(n) if n > 0) {
            for part in String::from_utf8_lossy(&buffer).split(['\r', '\n']) {
                if !part.trim().is_empty() && tx.send(part.to_owned()).is_err() {
                    return;
                }
            }
            buffer.clear();
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn output_lines_from_both_pipes_and_the_exit_code_are_reported() {
        let mut lines = Vec::new();
        let code = run("cmd", &args(&["/c", "echo one& echo two 1>&2& exit 3"]), &Job::default(), |line| lines.push(line.to_owned())).unwrap();
        lines.sort();
        assert_eq!(lines, ["one", "two "], "preserve the space before cmd's redirection");
        assert_eq!(code, 3);
        assert!(run("xdownload2-no-such-program", &[], &Job::default(), |_| {}).is_err());
    }

    #[test]
    fn abrupt_owner_exit_stops_an_active_worker() {
        use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
        use windows_sys::Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE};
        const MARKER: &str = "XDOWNLOAD_TEST_WORKER_PID_FILE";
        if let Some(marker) = std::env::var_os(MARKER) {
            run("powershell.exe", &args(&["-NoProfile", "-Command", "$PID; Start-Sleep -Seconds 25"]), &Job::default(), |line| {
                if line.parse::<u32>().is_ok() { std::fs::write(&marker, line).unwrap(); }
            }).unwrap();
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("pid");
        let mut owner = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "proc::tests::abrupt_owner_exit_stops_an_active_worker"])
            .env(MARKER, &marker).stdout(Stdio::null()).spawn().unwrap();
        let started = std::time::Instant::now();
        let pid = loop {
            if let Some(pid) = std::fs::read_to_string(&marker).ok().and_then(|s| s.parse::<u32>().ok()) { break pid; }
            if started.elapsed().as_secs() > 12 {
                let _ = owner.kill();
                let _ = owner.wait();
                panic!("worker did not start");
            }
            std::thread::sleep(std::time::Duration::from_millis(30));
        };
        let worker = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
        owner.kill().unwrap();
        owner.wait().unwrap();
        assert!(!worker.is_null());
        let status = unsafe { WaitForSingleObject(worker, 5000) };
        unsafe { CloseHandle(worker) };
        assert_eq!(status, WAIT_OBJECT_0);
    }

    #[test]
    fn cancel_kills_the_process_tree_and_reports_cancelled() {
        let job = Arc::new(Job::default());
        let canceller = job.clone();
        let started = std::time::Instant::now();
        // The inner cmd is a grandchild, like the ffmpeg that yt-dlp starts.
        let code = run("cmd", &args(&["/c", "echo ready& cmd /c ping -n 30 127.0.0.1"]), &job, |line| {
            if line == "ready" {
                let canceller = canceller.clone();
                std::thread::spawn(move || canceller.cancel());
            }
        }).unwrap();
        assert_eq!(code, CANCELLED);
        assert!(started.elapsed() < std::time::Duration::from_secs(15), "the tree must not run to completion");
        assert_eq!(run("cmd", &args(&["/c", "echo never"]), &job, |_| panic!("a cancelled job starts nothing")).unwrap(), CANCELLED);
    }
}
