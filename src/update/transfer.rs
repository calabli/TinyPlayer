//! The release package transfer. Progress comes from the GET response and
//! retries reuse bytes already on disk whenever the server supports ranges.

#[cfg(not(windows))]
mod curl_backend;
#[cfg(not(windows))]
pub(super) use curl_backend::get;
#[cfg(windows)]
pub(super) use super::windows_http::get;

pub(super) const MAX_ATTEMPTS: usize = 3;

pub(super) fn retryable_status(status: u16) -> bool {
    matches!(status, 408 | 429 | 500..=599)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    pub done: u64,
    pub total: u64,
    pub bytes_per_second: u64,
    pub retrying: bool,
}

#[derive(Debug)]
pub(super) enum Error {
    Network,
    Write,
    Cancelled,
}

impl Progress {
    pub fn description(self) -> String {
        let mb = |bytes: u64| bytes as f64 / 1_048_576.0;
        let amount = if self.total > 0 {
            format!("{:.1} / {:.1} MB", mb(self.done), mb(self.total))
        } else {
            format!("{:.1} MB", mb(self.done))
        };
        let speed = self.bytes_per_second;
        if self.retrying {
            format!("{amount} · {}", crate::i18n::tr("Retrying download…"))
        } else if speed >= 1_048_576 {
            format!("{amount} · {:.1} MB/s", mb(speed))
        } else if speed >= 1024 {
            format!("{amount} · {:.0} KB/s", speed as f64 / 1024.0)
        } else {
            amount
        }
    }

    pub fn fraction(self) -> f32 {
        if self.total == 0 { 0.0 } else { (self.done as f32 / self.total as f32).clamp(0.0, 1.0) }
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::{TcpListener, TcpStream};
    use std::time::{Duration, Instant};

    fn request(listener: &TcpListener) -> (TcpStream, String) {
        let deadline = Instant::now() + Duration::from_secs(8);
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(err) if err.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(err) => panic!("expected a package GET: {err}"),
            }
        };
        stream.set_nonblocking(false).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut reader = BufReader::new(&mut stream);
        let mut headers = String::new();
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                break;
            }
            headers.push_str(&line);
        }
        (stream, headers)
    }

    #[test]
    #[ignore = "uses a loopback HTTP server and the platform's updater transport"]
    fn resumes_a_truncated_response_from_the_byte_on_disk() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut first, headers) = request(&listener);
            assert!(headers.starts_with("GET /package "));
            assert!(!headers.contains("Range:"));
            first.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 12\r\nConnection: close\r\n\r\nfirst-").unwrap();
            drop(first);
            let (mut second, headers) = request(&listener);
            assert!(headers.lines().any(|line| line.eq_ignore_ascii_case("Range: bytes=6-")));
            second.write_all(b"HTTP/1.1 206 Partial Content\r\nContent-Length: 6\r\nContent-Range: bytes 6-11/12\r\nConnection: close\r\n\r\nsecond").unwrap();
        });
        let dir = std::env::temp_dir().join(format!("tinyplayer-transfer-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        let part = dir.join("package.part");
        get(&format!("{base}/package"), &part, || false, |_| {}).unwrap();
        server.join().unwrap();
        assert_eq!(std::fs::read(&part).unwrap(), b"first-second");
        assert!(!part.with_extension("headers").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    #[ignore = "uses a loopback HTTP server and the platform's updater transport"]
    fn uses_a_full_response_when_ranges_are_ignored() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let full = b"HTTP/1.1 200 OK\r\nContent-Length: 8\r\nConnection: close\r\n\r\ncomplete";
            let (mut first, headers) = request(&listener);
            assert!(headers.lines().any(|line| line.eq_ignore_ascii_case("Range: bytes=3-")));
            first.write_all(full).unwrap();
            drop(first);
            #[cfg(not(windows))]
            {
                // curl refuses a 200 received with --continue-at. The
                // reqwest transport can write that full response directly.
                let (mut second, headers) = request(&listener);
                assert!(!headers.lines().any(|line| line.to_ascii_lowercase().starts_with("range:")));
                second.write_all(full).unwrap();
            }
        });
        let dir = std::env::temp_dir().join(format!("tinyplayer-transfer-fallback-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        let part = dir.join("package.part");
        std::fs::write(&part, b"com").unwrap();
        get(&format!("{base}/package"), &part, || false, |_| {}).unwrap();
        server.join().unwrap();
        assert_eq!(std::fs::read(&part).unwrap(), b"complete");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
