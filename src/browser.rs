//! Chromium native messaging. The browser sends one user-selected URL per invocation.
use serde::Deserialize;
use std::io::{self, Read, Write};
use std::os::windows::io::AsRawHandle;
use std::process::{Command, Stdio};

pub const ORIGIN: &str = "chrome-extension://abpfjpenmlldgdbpkbdngnaecmmfojkm/";

#[derive(Deserialize)]
struct Request {
    url: String,
    original: bool,
}

fn read_request(mut input: impl Read) -> io::Result<Request> {
    let mut size = [0; 4];
    input.read_exact(&mut size)?;
    let size = u32::from_le_bytes(size) as usize;
    if size > 64 * 1024 { return Err(io::ErrorKind::InvalidData.into()); }
    let mut body = vec![0; size];
    input.read_exact(&mut body)?;
    let request: Request = serde_json::from_slice(&body)?;
    if crate::transfer::link(&request.url).is_none() { return Err(io::ErrorKind::InvalidInput.into()); }
    Ok(request)
}

pub fn receive() -> io::Result<()> {
    let result = read_request(io::stdin().lock()).and_then(|request| {
        // Windows can inherit a pipe even when the child's standard streams point to NUL.
        // The browser must see EOF when this host exits while the app window stays open.
        use windows_sys::Win32::Foundation::{SetHandleInformation, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE};
        for pipe in [io::stdin().as_raw_handle(), io::stdout().as_raw_handle(), io::stderr().as_raw_handle()] {
            if !pipe.is_null() && pipe != INVALID_HANDLE_VALUE {
                // SAFETY: these standard handles belong to the current process and remain open.
                if unsafe { SetHandleInformation(pipe, HANDLE_FLAG_INHERIT, 0) } == 0 {
                    return Err(io::Error::last_os_error());
                }
            }
        }
        Command::new(std::env::current_exe()?)
            .arg(if request.original { "--original-file" } else { "--media" }).arg(request.url)
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()
    });
    let body = serde_json::to_vec(&serde_json::json!({ "ok": result.is_ok() }))?;
    let mut output = io::stdout().lock();
    output.write_all(&(body.len() as u32).to_le_bytes())?;
    output.write_all(&body)?;
    output.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_complete_bounded_messages_with_transfer_links_are_accepted() {
        let framed = |url| {
            let data = serde_json::to_vec(&serde_json::json!({"url":url,"original":true})).unwrap();
            [(data.len() as u32).to_le_bytes().as_slice(), &data].concat()
        };
        assert!(read_request(&framed("https://example.org/a")[..]).unwrap().original);
        assert!(read_request(&framed("file:///C:/Windows/test")[..]).is_err());
        assert!(read_request(&framed("https://example.org/a")[..6]).is_err());
        assert!(read_request(&u32::MAX.to_le_bytes()[..]).is_err());
    }
}
