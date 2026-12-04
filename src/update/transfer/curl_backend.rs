//! The curl transport used by the updater on macOS and Linux.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use super::{Error, MAX_ATTEMPTS, Progress, retryable_status};
use super::super::{Run, check, curl, kill, track};

const DOWNLOAD_TIMEOUT_SECS: &str = "3600";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Response {
    status: u16,
    total: u64,
}

fn response(headers: &str) -> Response {
    let mut result = Response::default();
    let (mut length, mut range_total) = (None, None);
    // Curl dumps every response, including proxy CONNECT and redirects.
    // Reset at each status line so their lengths never become the file size.
    for line in headers.lines() {
        if line.starts_with("HTTP/") {
            result.status = if line.to_ascii_lowercase().ends_with("connection established") {
                0
            } else {
                line.split_ascii_whitespace().nth(1).and_then(|v| v.parse().ok()).unwrap_or(0)
            };
            length = None;
            range_total = None;
        } else if let Some((key, value)) = line.split_once(':') {
            if key.eq_ignore_ascii_case("content-length") {
                length = value.trim().parse().ok();
            } else if key.eq_ignore_ascii_case("content-range") {
                range_total = value.rsplit_once('/').and_then(|(_, total)| total.trim().parse().ok());
            }
        }
    }
    result.total = match result.status {
        200 => length.unwrap_or(0),
        206 | 416 => range_total.unwrap_or(0),
        _ => 0,
    };
    result
}

struct Headers(PathBuf);

impl Headers {
    fn read(&self) -> Response {
        std::fs::read_to_string(&self.0).ok().map_or_else(Response::default, |s| response(&s))
    }
}

impl Drop for Headers {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn len(path: &Path) -> u64 {
    std::fs::metadata(path).map_or(0, |m| m.len())
}

pub(in crate::update) fn get(
    url: &str, file: &Path, cancelled: impl Fn() -> bool, progress: impl Fn(Progress),
) -> Result<(), Error> {
    let headers = Headers(file.with_extension("headers"));
    let mut total = 0;
    for attempt in 0..MAX_ATTEMPTS {
        if cancelled() {
            return Err(Error::Cancelled);
        }
        let offset = len(file);
        if attempt > 0 {
            progress(Progress { done: offset, total, retrying: true, ..Progress::default() });
        }
        std::fs::write(&headers.0, b"").map_err(|_| Error::Write)?;
        let mut cmd = curl(DOWNLOAD_TIMEOUT_SECS);
        cmd.args(["--fail", "--location", "--connect-timeout", "8", "--speed-limit", "1024", "--speed-time", "15"])
            .arg("--dump-header").arg(&headers.0)
            .arg("--output").arg(file);
        if offset > 0 {
            cmd.args(["--continue-at", "-"]);
        }
        let child = cmd.arg(url).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map_err(|_| Error::Network)?;
        let pid = track(child);
        let (code, got_total) = follow(pid, file, &headers, offset, attempt > 0, &cancelled, &progress)?;
        let current = headers.read();
        total = current.total.max(got_total);
        if code == 0 {
            return Ok(());
        }
        if code == 23 {
            return Err(Error::Write);
        }
        if code == 33 || current.status == 416 {
            // The server declined this offset. If it has exactly the bytes
            // we need, try SHA-256 first. Otherwise retry a fresh GET.
            if current.status == 416 && total > 0 && offset == total {
                return Ok(());
            }
            if offset > 0 && attempt + 1 < MAX_ATTEMPTS {
                if let Err(err) = std::fs::remove_file(file)
                    && err.kind() != std::io::ErrorKind::NotFound {
                        return Err(Error::Write);
                    }
                total = 0;
                continue;
            }
        }
        if !retryable(code, current.status) {
            break;
        }
    }
    Err(Error::Network)
}

fn retryable(code: i32, status: u16) -> bool {
    matches!(code, 5 | 6 | 7 | 16 | 18 | 28 | 52 | 55 | 56 | 92)
        || retryable_status(status)
}

fn follow(
    pid: u32, file: &Path, headers: &Headers, offset: u64, retry: bool,
    cancelled: &impl Fn() -> bool, progress: &impl Fn(Progress),
) -> Result<(i32, u64), Error> {
    let started = Instant::now();
    let mut total = 0;
    loop {
        if cancelled() {
            kill(pid);
            return Err(Error::Cancelled);
        }
        match check(pid) {
            Run::Finished(status) => return Ok((status.code().unwrap_or(-1), total)),
            Run::Stopped => return Err(Error::Cancelled),
            Run::Going => {}
        }
        if total == 0 {
            total = headers.read().total;
        }
        let done = len(file);
        let bytes = done.saturating_sub(offset);
        let elapsed = started.elapsed().as_secs_f64().max(0.2);
        let bytes_per_second = (bytes as f64 / elapsed) as u64;
        progress(Progress { done, total, bytes_per_second, retrying: retry && bytes == 0 });
        std::thread::sleep(Duration::from_millis(200));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn uses_only_the_final_response_to_size_a_download() {
        let headers = concat!(
            "HTTP/1.1 200 Connection established\r\nContent-Length: 0\r\n\r\n",
            "HTTP/2 302\r\nContent-Length: 950\r\n\r\n",
            "HTTP/2 206\r\nContent-Length: 4000\r\ncontent-range: bytes 6000-9999/10000\r\n\r\n",
        );
        assert_eq!(response(headers), Response { status: 206, total: 10_000 });
        assert_eq!(response("HTTP/2 302\r\ncontent-length: 20\r\n\r\n").total, 0);
        assert_eq!(response("HTTP/2 200\r\ncontent-length: 12345\r\n\r\n").total, 12_345);
        assert_eq!(response("HTTP/2 416\r\ncontent-range: bytes */12345\r\n\r\n").total, 12_345);
        assert_eq!(response("HTTP/1.1 200 Connection established\r\nContent-Length: 1\r\n\r\n").total, 0);
    }
}
