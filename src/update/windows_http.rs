//! Windows updater transport. Uses the same reqwest system-proxy and TLS
//! stack as Observatory; the package stays on disk so interrupted GETs resume.

use std::future::Future;
use std::io::Write;
use std::path::Path;
use std::sync::Once;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use reqwest::header::{ACCEPT, ACCEPT_ENCODING, CONTENT_RANGE, LOCATION, RANGE};
use reqwest::{Client, Response, StatusCode, redirect::Policy};

use super::CURRENT_VERSION;
use super::transfer::{Error, MAX_ATTEMPTS, Progress, retryable_status};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
const READ_TIMEOUT: Duration = Duration::from_secs(15);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(3600);
static SHUTTING_DOWN: AtomicBool = AtomicBool::new(false);

pub(super) fn stop_all() {
    SHUTTING_DOWN.store(true, Ordering::Relaxed);
}

fn client(timeout: Duration, redirects: Policy) -> Result<Client, Error> {
    // Matches the rustls provider enabled by Observatory's updater plugin.
    static INIT_TLS: Once = Once::new();
    INIT_TLS.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
    Client::builder()
        .user_agent(format!("TinyPlayer/{CURRENT_VERSION}"))
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(READ_TIMEOUT)
        .timeout(timeout)
        .redirect(redirects)
        .build()
        .map_err(|_| Error::Network)
}

fn runtime() -> Result<tokio::runtime::Runtime, Error> {
    tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_| Error::Network)
}

fn stopped(cancelled: &impl Fn() -> bool) -> bool {
    SHUTTING_DOWN.load(Ordering::Relaxed) || cancelled()
}

async fn while_running<T>(future: impl Future<Output = T>, cancelled: &impl Fn() -> bool) -> Result<T, Error> {
    tokio::select! {
        biased;
        _ = async {
            while !stopped(cancelled) {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        } => Err(Error::Cancelled),
        output = future => Ok(output),
    }
}

pub(super) fn redirect(url: &str) -> Option<String> {
    runtime().ok()?.block_on(async {
        let client = client(READ_TIMEOUT, Policy::none()).ok()?;
        let response = while_running(client.head(url).send(), &|| false).await.ok()?.ok()?;
        if !response.status().is_redirection() {
            return None;
        }
        Some(response.headers().get(LOCATION)?.to_str().ok()?.to_owned())
    })
}

pub(super) fn text(url: &str, cancelled: impl Fn() -> bool) -> Option<String> {
    runtime().ok()?.block_on(async {
        let request = async {
            let client = client(READ_TIMEOUT, Policy::default()).ok()?;
            let data = client.get(url).send().await.ok()?.error_for_status().ok()?.bytes().await.ok()?;
            Some(String::from_utf8_lossy(&data).into_owned())
        };
        while_running(request, &cancelled).await.ok().flatten()
    })
}

pub(super) fn get(
    url: &str, file: &Path, cancelled: impl Fn() -> bool, progress: impl Fn(Progress),
) -> Result<(), Error> {
    let runtime = runtime()?;
    runtime.block_on(async {
        let download = async {
            let client = client(DOWNLOAD_TIMEOUT, Policy::default())?;
            download(&client, url, file, &cancelled, &progress).await
        };
        while_running(download, &cancelled).await?
    })
}

async fn download(
    client: &Client, url: &str, file: &Path, cancelled: &impl Fn() -> bool, progress: &impl Fn(Progress),
) -> Result<(), Error> {
    let mut total = 0;
    for attempt in 0..MAX_ATTEMPTS {
        let offset = std::fs::metadata(file).map_or(0, |m| m.len());
        progress(Progress { done: offset, total, retrying: attempt > 0, ..Progress::default() });
        let mut request = client.get(url).header(ACCEPT, "application/octet-stream").header(ACCEPT_ENCODING, "identity");
        if offset > 0 {
            request = request.header(RANGE, format!("bytes={offset}-"));
        }
        let Ok(mut response) = request.send().await else { continue };
        let status = response.status();
        let range = response.headers().get(CONTENT_RANGE).and_then(|v| v.to_str().ok());
        if status == StatusCode::RANGE_NOT_SATISFIABLE && offset > 0 {
            // A previous attempt may have written all the bytes but missed
            // EOF. SHA-256 still checks them before anything is installed.
            if unsatisfied_total(range) == Some(offset) {
                return Ok(());
            }
            discard_partial(file)?;
            total = 0;
            continue;
        }
        if retryable_status(status.as_u16()) {
            continue;
        }
        let span = match status {
            StatusCode::OK => Span { offset: 0, end: response.content_length(), total: response.content_length().unwrap_or(0) },
            StatusCode::PARTIAL_CONTENT => {
                let Some(span) = content_span(range, offset) else {
                    discard_partial(file)?;
                    total = 0;
                    continue;
                };
                span
            }
            _ => return Err(Error::Network),
        };
        total = span.total;
        let received = write_body(&mut response, file, span, cancelled, progress).await?;
        if received.is_some_and(|bytes| total == 0 || bytes == total) {
            return Ok(());
        }
    }
    Err(Error::Network)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Span {
    offset: u64,
    // Exclusive end, to also catch a server that sends too many bytes.
    end: Option<u64>,
    total: u64,
}

fn content_span(header: Option<&str>, offset: u64) -> Option<Span> {
    let (first, last_and_total) = header?.strip_prefix("bytes ")?.split_once('-')?;
    let (last, total) = last_and_total.split_once('/')?;
    let start = first.parse::<u64>().ok()?;
    let end = last.parse::<u64>().ok()?.checked_add(1)?;
    let total = total.parse::<u64>().ok()?;
    (start == offset && start < end && end <= total).then_some(Span { offset, end: Some(end), total })
}

fn unsatisfied_total(header: Option<&str>) -> Option<u64> {
    header?.strip_prefix("bytes */")?.parse().ok()
}

fn discard_partial(file: &Path) -> Result<(), Error> {
    match std::fs::remove_file(file) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(Error::Write),
    }
}

async fn write_body(
    response: &mut Response, file: &Path, span: Span,
    cancelled: &impl Fn() -> bool, progress: &impl Fn(Progress),
) -> Result<Option<u64>, Error> {
    let append = span.offset > 0;
    // A server that ignores Range sends 200: use that response as a fresh
    // download instead of appending it or issuing another request.
    let mut output = std::fs::OpenOptions::new().create(true).write(true)
        .append(append).truncate(!append).open(file).map_err(|_| Error::Write)?;
    let mut done = span.offset;
    let started = Instant::now();
    let mut last_progress = started;
    let elapsed_bytes = |done: u64| done.saturating_sub(span.offset);
    let report = |done| {
        let elapsed = started.elapsed().as_secs_f64().max(0.2);
        let bytes_per_second = (elapsed_bytes(done) as f64 / elapsed) as u64;
        progress(Progress { done, total: span.total, bytes_per_second, retrying: false });
    };
    report(done);
    loop {
        if stopped(cancelled) {
            return Err(Error::Cancelled);
        }
        let chunk = match response.chunk().await {
            Ok(Some(chunk)) => chunk,
            Ok(None) => {
                report(done);
                return Ok(span.end.is_none_or(|end| done == end).then_some(done));
            }
            // Keep the data already written for the next Range request.
            Err(_) => return Ok(None),
        };
        let next = done + chunk.len() as u64;
        if span.end.is_some_and(|end| next > end) {
            return Ok(None);
        }
        output.write_all(&chunk).map_err(|_| Error::Write)?;
        done = next;
        if last_progress.elapsed() >= Duration::from_millis(200) {
            report(done);
            last_progress = Instant::now();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_content_range_at_exact_resume_offset() {
        assert_eq!(content_span(Some("bytes 6-11/12"), 6), Some(Span { offset: 6, end: Some(12), total: 12 }));
        assert_eq!(content_span(Some("bytes 0-11/12"), 6), None);
        assert_eq!(content_span(Some("bytes 6-12/12"), 6), None);
        assert_eq!(content_span(Some("bytes 6-5/12"), 6), None);
        assert_eq!(unsatisfied_total(Some("bytes */12")), Some(12));
    }
}
