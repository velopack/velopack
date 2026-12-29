use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use ureq::config::ConfigBuilder;
use ureq::tls::{Certificate, RootCerts, TlsConfig};
use ureq::typestate::AgentScope;

use crate::chunks::fetcher::transient_with_retry_after;
use crate::chunks::MAX_CONSECUTIVE_REFRESHES;
use crate::sources::{RangeError, RangeReader};
use crate::{misc, Error};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const RESPONSE_HEADERS_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a connection may deliver nothing before the request fails. There is no default limit on a whole request.
const STALL_TIMEOUT: Duration = Duration::from_secs(30);
/// The waits before the second and the third attempt of a small request (a release feed).
const SMALL_REQUEST_RETRY_DELAYS: [Duration; 2] = [Duration::from_secs(1), Duration::from_secs(3)];

/// A single HTTP header (name and value pair) to be sent with a web request.
#[allow(non_snake_case)]
#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct HttpHeader {
    /// The name of the HTTP header (eg. "Authorization").
    pub Name: String,
    /// The value of the HTTP header.
    pub Value: String,
}

/// Options to customize HTTP requests (custom headers, timeout, etc).
#[allow(non_snake_case)]
#[derive(Serialize, Deserialize, Debug, Clone, Default)]
#[serde(default)]
pub struct HttpOptions {
    /// Additional headers to send with each request.
    pub Headers: Vec<HttpHeader>,
    /// Timeout applied to the entire request (connection + transfer), in milliseconds.
    /// The default of 0 means a request may take any time as long as it keeps receiving data.
    pub TimeoutMilliseconds: u64,
}

/// Downloads a file from a URL and writes it to a file while reporting progress from 0-100.
pub fn download_url_to_file<A, S: AsRef<Path>>(url: &str, file_path: S, options: Option<&HttpOptions>, mut progress: A) -> Result<(), Error>
where
    A: FnMut(i16),
{
    let file_path = file_path.as_ref();
    let (head, body) = send_get(&get_download_agent(options), url, options)?.into_parts();

    let total_size = head
        .headers
        .get("Content-Length")
        .and_then(|s| s.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok());
    let mut file = misc::retry_io(|| File::create(file_path))?;

    const CHUNK_SIZE: usize = 2 * 1024 * 1024; // 2MB
    let mut downloaded: u64 = 0;
    let mut buffer = vec![0; CHUNK_SIZE];
    let mut reader = body.into_reader();

    let mut last_progress = 0;

    loop {
        let size = reader.read(&mut buffer)?; // Explicitly propagate errors
        if size == 0 {
            break; // End of stream
        }
        file.write_all(&buffer[..size])?;
        downloaded += size as u64;

        if let Some(total) = total_size {
            // floor to nearest 5% to reduce message spam
            let new_progress = (downloaded as f64 / total as f64 * 20.0).floor() as i16 * 5;
            if new_progress > last_progress {
                last_progress = new_progress;
                progress(last_progress);
            }
        }
    }

    Ok(())
}

/// Downloads a small file from a URL and returns it as a string. A failure that may be temporary is retried twice.
pub fn download_url_as_string(url: &str, options: Option<&HttpOptions>) -> Result<String, Error> {
    download_string_with_retries(&get_download_agent(options), url, options, std::thread::sleep)
}

fn download_string_with_retries(
    agent: &ureq::Agent,
    url: &str,
    options: Option<&HttpOptions>,
    mut sleep: impl FnMut(Duration),
) -> Result<String, Error> {
    let download = || send_get(agent, url, options)?.body_mut().read_to_string();
    for delay in SMALL_REQUEST_RETRY_DELAYS {
        match download() {
            Err(e) if is_temporary(&e) => {
                warn!("Request to '{}' failed, trying again in {:?}: {}", url, delay, e);
                sleep(delay);
            }
            result => return Ok(result?),
        }
    }
    Ok(download()?)
}

fn send_get(agent: &ureq::Agent, url: &str, options: Option<&HttpOptions>) -> Result<ureq::http::Response<ureq::Body>, ureq::Error> {
    let mut req = agent.get(url);
    if let Some(options) = options {
        for header in &options.Headers {
            req = req.header(&header.Name, &header.Value);
        }
    }
    req.call()
}

fn is_temporary(error: &ureq::Error) -> bool {
    match error {
        // the limit the caller set for the whole request is final
        ureq::Error::Timeout(timeout) => *timeout != ureq::Timeout::Global,
        ureq::Error::StatusCode(status) => matches!(status, 408 | 429 | 500..=599),
        ureq::Error::Io(_) | ureq::Error::HostNotFound | ureq::Error::ConnectionFailed => true,
        _ => false,
    }
}

/// Mozilla's root certificates plus the OS trust store. The bundled Mozilla roots let out-of-date systems
/// (eg. Windows 7) verify servers whose roots they don't have, and the OS store lets update downloads work
/// behind TLS-inspecting proxies whose CA has been installed on the machine.
fn root_certs() -> Arc<Vec<Certificate<'static>>> {
    static ROOTS: OnceLock<Arc<Vec<Certificate<'static>>>> = OnceLock::new();
    ROOTS
        .get_or_init(|| {
            let mut certs: Vec<Certificate<'static>> = webpki_root_certs::TLS_SERVER_ROOT_CERTS
                .iter()
                .map(|c| Certificate::from_der(c.as_ref()))
                .collect();
            let native = rustls_native_certs::load_native_certs();
            for err in &native.errors {
                warn!("Error loading certificates from the OS trust store: {}", err);
            }
            debug!("Loaded {} bundled and {} OS root certificates", certs.len(), native.certs.len());
            certs.extend(native.certs.iter().map(|c| Certificate::from_der(c.as_ref()).to_owned()));
            Arc::new(certs)
        })
        .clone()
}

/// The configuration shared by every agent: the TLS roots (see [`root_certs`]) and the timeouts.
fn agent_config() -> ConfigBuilder<AgentScope> {
    ureq::Agent::config_builder()
        .tls_config(TlsConfig::builder().root_certs(RootCerts::Specific(root_certs())).build())
        .timeout_connect(Some(CONNECT_TIMEOUT))
        .timeout_recv_response(Some(RESPONSE_HEADERS_TIMEOUT))
        .timeout_per_read(Some(STALL_TIMEOUT))
}

fn get_download_agent(options: Option<&HttpOptions>) -> ureq::Agent {
    let mut config = agent_config();
    let timeout_ms = options.map(|o| o.TimeoutMilliseconds).unwrap_or(0);
    if timeout_ms > 0 {
        config = config.timeout_global(Some(Duration::from_millis(timeout_ms)));
    }
    config.build().into()
}

/// Builds the pooled agent for ranged requests. Statuses and redirects are returned as responses so the reader can
/// classify them itself.
pub fn create_range_agent() -> ureq::Agent {
    agent_config()
        .http_status_as_error(false)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .max_idle_connections_per_host(8)
        .accept_encoding("identity")
        .build()
        .into()
}

const MAX_REDIRECT_HOPS: u32 = 10;

struct CachedUrl {
    url: String,
    /// Bumped whenever the cached URL is replaced, so concurrent workers can tell a refresh they
    /// observed the failure of from one that already happened.
    generation: u64,
    /// False until the first resolution from the original URL completed.
    resolved: bool,
}

/// Byte-range access to one HTTP asset (§8.2): a pooled agent, manual redirects with the final URL cached,
/// single-flight re-resolution when a cached (signed) URL stops working, and strict 206 validation.
pub struct HttpRangeReader {
    agent: ureq::Agent,
    original_url: String,
    headers: Vec<HttpHeader>,
    cached: Mutex<CachedUrl>,
    refresh_lock: Mutex<()>,
    len: Mutex<Option<u64>>,
    consecutive_refreshes: AtomicU32,
}

/// Whether two URLs have the same origin (scheme, host and effective port). `Authorization` is only ever sent
/// to the origin of the original URL: never to another host or port, and never downgraded from https to http.
fn same_origin(a: &str, b: &str) -> bool {
    match (url::Url::parse(a), url::Url::parse(b)) {
        (Ok(a), Ok(b)) => {
            let (a, b) = (a.origin(), b.origin());
            a.is_tuple() && a == b
        }
        _ => false,
    }
}

fn map_ureq_error(e: ureq::Error) -> RangeError {
    match e {
        ureq::Error::BadUri(_) | ureq::Error::Http(_) | ureq::Error::InvalidProxyUrl => RangeError::Unavailable(e.to_string()),
        other => RangeError::Transient(other.to_string()),
    }
}

/// Parses `bytes start-end/total` (the total must be a number: `*` is not acceptable for a package).
fn parse_content_range(value: &str) -> Option<(u64, u64, u64)> {
    let rest = value.trim().strip_prefix("bytes")?.trim_start();
    let (range, total) = rest.split_once('/')?;
    let (start, end) = range.split_once('-')?;
    Some((start.trim().parse().ok()?, end.trim().parse().ok()?, total.trim().parse().ok()?))
}

fn header_str<'a>(headers: &'a ureq::http::HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

impl HttpRangeReader {
    /// Creates a reader for `url`; no request is made until the first read. `headers` are sent with
    /// every request (`Authorization` is dropped when a redirect leaves the original origin).
    pub fn open(agent: ureq::Agent, url: &str, headers: &[HttpHeader]) -> Result<HttpRangeReader, RangeError> {
        url::Url::parse(url).map_err(|e| RangeError::Unavailable(format!("invalid url '{}': {}", url, e)))?;
        Ok(HttpRangeReader {
            agent,
            original_url: url.to_string(),
            headers: headers.to_vec(),
            cached: Mutex::new(CachedUrl {
                url: url.to_string(),
                generation: 0,
                resolved: false,
            }),
            refresh_lock: Mutex::new(()),
            len: Mutex::new(None),
            consecutive_refreshes: AtomicU32::new(0),
        })
    }

    fn snapshot(&self) -> (String, u64, bool) {
        let c = self.cached.lock().unwrap();
        (c.url.clone(), c.generation, c.resolved)
    }

    /// Caches the final URL of a resolution. The generation is bumped when the URL changed or when
    /// `force` (a resolution from the original URL, whose waiters must retry rather than resolve again).
    fn cache(&self, final_url: &str, force: bool) {
        let mut c = self.cached.lock().unwrap();
        if force || c.url != final_url {
            c.url = final_url.to_string();
            c.generation += 1;
        }
        c.resolved = true;
    }

    /// One GET with a Range header, following up to 10 redirects by hand. Returns the final URL and the
    /// first non-redirect response (its body unread).
    fn request(&self, start_url: &str, offset: u64, len: usize) -> Result<(String, ureq::http::Response<ureq::Body>), RangeError> {
        let mut url = start_url.to_string();
        let mut hops = 0u32;
        loop {
            let same_origin = same_origin(&url, &self.original_url);
            let mut req = self
                .agent
                .get(&url)
                .header("Range", format!("bytes={}-{}", offset, offset + len as u64 - 1))
                .header("Accept-Encoding", "identity");
            for h in &self.headers {
                if !same_origin && h.Name.eq_ignore_ascii_case("authorization") {
                    continue;
                }
                req = req.header(&h.Name, &h.Value);
            }
            let response = req.call().map_err(map_ureq_error)?;
            let status = response.status().as_u16();
            if !matches!(status, 301 | 302 | 303 | 307 | 308) {
                return Ok((url, response));
            }
            hops += 1;
            if hops > MAX_REDIRECT_HOPS {
                return Err(RangeError::Unavailable(format!(
                    "more than {} redirects from '{}'",
                    MAX_REDIRECT_HOPS, start_url
                )));
            }
            let location = match header_str(response.headers(), "Location") {
                Some(l) => l.to_string(),
                None => return Err(RangeError::Unavailable(format!("redirect {} without a Location header", status))),
            };
            let base = url::Url::parse(&url).map_err(|e| RangeError::Unavailable(e.to_string()))?;
            url = base
                .join(&location)
                .map_err(|e| RangeError::Unavailable(format!("invalid redirect target '{}': {}", location, e)))?
                .to_string();
            debug!("Following redirect {} to '{}'", status, url);
        }
    }

    /// Validates a non-redirect response and reads its body into `buf`.
    fn consume(&self, response: ureq::http::Response<ureq::Body>, offset: u64, buf: &mut [u8]) -> Result<(), RangeError> {
        let status = response.status().as_u16();
        let expected = buf.len() as u64;
        let retry_after = header_str(response.headers(), "Retry-After").and_then(|v| v.trim().parse::<u64>().ok());
        match status {
            206 => {}
            200 => return Err(RangeError::Unavailable("the server ignored the Range header (200)".into())),
            416 => return Err(RangeError::Unavailable("the server rejected the range (416)".into())),
            408 | 425 | 429 | 500 | 502 | 503 | 504 => {
                let msg = format!("status {}", status);
                return Err(match retry_after {
                    Some(secs) => transient_with_retry_after(secs, &msg),
                    None => RangeError::Transient(msg),
                });
            }
            400..=499 => return Err(RangeError::Unavailable(format!("status {}", status))),
            _ => return Err(RangeError::Transient(format!("status {}", status))),
        }

        let headers = response.headers();
        if let Some(enc) = header_str(headers, "Content-Encoding") {
            if !enc.trim().eq_ignore_ascii_case("identity") {
                return Err(RangeError::Unavailable(format!("unexpected Content-Encoding '{}'", enc)));
            }
        }
        let (start, end, total) = match header_str(headers, "Content-Range").and_then(parse_content_range) {
            Some(r) => r,
            None => return Err(RangeError::Unavailable("missing or malformed Content-Range".into())),
        };
        if start != offset || end != offset + expected - 1 {
            return Err(RangeError::Unavailable(format!(
                "Content-Range {}-{} does not match the requested {}-{}",
                start,
                end,
                offset,
                offset + expected - 1
            )));
        }
        // ureq strips Content-Length together with Content-Encoding when it transparently decodes a compressed
        // body, so a length-delimited response without Content-Length means the range was compressed. A chunked
        // body has no Content-Length either; its length is enforced while reading (and every byte is hash-verified).
        match header_str(headers, "Content-Length").and_then(|v| v.trim().parse::<u64>().ok()) {
            Some(cl) if cl == expected => {}
            Some(cl) => {
                return Err(RangeError::Unavailable(format!(
                    "Content-Length {} does not match the range length {}",
                    cl, expected
                )))
            }
            None if headers.contains_key("Transfer-Encoding") => {}
            None => return Err(RangeError::Unavailable("missing Content-Length (or a content-encoded body)".into())),
        }
        {
            let mut len = self.len.lock().unwrap();
            match *len {
                Some(known) if known != total => return Err(RangeError::Unavailable(format!("the origin size changed from {} to {}", known, total))),
                _ => *len = Some(total),
            }
        }

        let mut reader = response.into_body().into_reader();
        reader.read_exact(buf).map_err(|e| RangeError::Transient(format!("short body: {}", e)))?;
        let mut probe = [0u8; 1];
        if let Ok(n) = reader.read(&mut probe) {
            if n > 0 {
                return Err(RangeError::Unavailable("the body is longer than the requested range".into()));
            }
        }
        self.consecutive_refreshes.store(0, Ordering::Relaxed);
        Ok(())
    }

    /// Resolves from the original URL (following redirects) and reads through the resulting response. The
    /// caller holds the refresh lock, so this is the single resolution every other worker waits for. A
    /// 401/403/404 from a freshly resolved redirect target counts as one failed refresh: the 3rd in a row
    /// without a successful read is fatal, otherwise the caller retries (and refreshes again).
    fn resolve_and_read(&self, offset: u64, buf: &mut [u8]) -> Result<(), RangeError> {
        let (final_url, response) = self.request(&self.original_url, offset, buf.len())?;
        self.cache(&final_url, true);
        let status = response.status().as_u16();
        if matches!(status, 401 | 403 | 404) && final_url != self.original_url {
            drop(response);
            let refreshes = self.consecutive_refreshes.fetch_add(1, Ordering::Relaxed) + 1;
            if refreshes >= MAX_CONSECUTIVE_REFRESHES {
                return Err(RangeError::Unavailable(format!(
                    "{} consecutive download URL refreshes without progress (status {})",
                    refreshes, status
                )));
            }
            return Err(RangeError::Transient(format!("status {} from the freshly resolved download URL", status)));
        }
        self.consume(response, offset, buf)
    }
}

/// How often one read may find that another worker replaced the cached URL under it before giving up
/// with a transient error (the retry policy then takes over).
const MAX_STALE_URL_RETRIES: u32 = 4;

impl RangeReader for HttpRangeReader {
    fn len(&self) -> Option<u64> {
        *self.len.lock().unwrap()
    }

    fn read_exact_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), RangeError> {
        if buf.is_empty() {
            return Ok(());
        }
        for _ in 0..=MAX_STALE_URL_RETRIES {
            let (url, generation, resolved) = self.snapshot();
            if !resolved {
                // The first resolution is single-flight too: one API/redirect resolution per update.
                let _guard = self.refresh_lock.lock().unwrap();
                if !self.snapshot().2 {
                    return self.resolve_and_read(offset, buf);
                }
                continue;
            }
            let (final_url, response) = self.request(&url, offset, buf.len())?;
            if final_url != url {
                // Only a request that actually redirected may update the cache: a request made with a URL that
                // another worker has meanwhile refreshed must not write the stale one back.
                self.cache(&final_url, false);
            }
            let status = response.status().as_u16();
            if matches!(status, 401 | 403 | 404) && url != self.original_url {
                drop(response);
                // Single-flight re-resolution: the resolving request doubles as the retry. A worker that finds
                // the URL already refreshed by another one retries with the new URL at once, at no budget cost.
                let _guard = self.refresh_lock.lock().unwrap();
                if self.snapshot().1 != generation {
                    continue;
                }
                info!("Re-resolving the download URL after status {} from the cached redirect target", status);
                return self.resolve_and_read(offset, buf);
            }
            return self.consume(response, offset, buf);
        }
        Err(RangeError::Transient(
            "the download URL kept changing while it was being read".to_string(),
        ))
    }
}

#[cfg(test)]
mod range_tests {
    use super::*;
    use crate::chunks::fetcher::retry_after_of;

    #[test]
    fn content_range_parses_strictly() {
        assert_eq!(parse_content_range("bytes 0-99/1000"), Some((0, 99, 1000)));
        assert_eq!(parse_content_range(" bytes 5-9/10 "), Some((5, 9, 10)));
        assert_eq!(parse_content_range("bytes 0-99/*"), None);
        assert_eq!(parse_content_range("bytes */1000"), None);
        assert_eq!(parse_content_range("0-99/1000"), None);
    }

    #[test]
    fn retry_after_round_trips_through_the_message() {
        let e = transient_with_retry_after(7, "status 503");
        match e {
            RangeError::Transient(m) => assert_eq!(retry_after_of(&m), Some(Duration::from_secs(7))),
            _ => panic!(),
        }
        assert_eq!(retry_after_of("status 503"), None);
    }

    #[test]
    fn authorization_only_stays_with_the_same_origin() {
        assert!(same_origin("https://git.example.com/a/b", "https://GIT.example.com:443/c"));
        assert!(same_origin("http://127.0.0.1:8080/a", "http://127.0.0.1:8080/b"));
        assert!(
            !same_origin("https://git.example.com/a", "http://git.example.com/a"),
            "https -> http downgrade"
        );
        assert!(!same_origin("http://127.0.0.1:8080/a", "http://127.0.0.1:8081/a"), "another port");
        assert!(!same_origin("https://git.example.com/a", "https://cdn.example.com/a"), "another host");
        assert!(!same_origin("file:///c:/a", "file:///c:/a"));
    }
}

#[cfg(test)]
mod request_tests {
    use super::*;
    use std::net::TcpListener;

    /// Answers one connection per entry of `responses`; an empty response stalls. Returns the URL and the number of requests so far.
    fn serve(responses: &'static [&'static str]) -> (String, Arc<AtomicU32>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/releases.json", listener.local_addr().unwrap());
        let requests = Arc::new(AtomicU32::new(0));
        let count = requests.clone();
        std::thread::spawn(move || {
            let mut stalled = Vec::new();
            for response in responses {
                let (mut stream, _) = listener.accept().unwrap();
                count.fetch_add(1, Ordering::Relaxed);
                let _ = stream.read(&mut [0; 4096]);
                let _ = stream.write_all(response.as_bytes());
                if response.is_empty() {
                    stalled.push(stream);
                }
            }
        });
        (url, requests)
    }

    fn download(url: &str) -> (Result<String, Error>, Vec<u64>) {
        let agent = agent_config().timeout_per_read(Some(Duration::from_millis(200))).build().into();
        let mut sleeps = Vec::new();
        let result = download_string_with_retries(&agent, url, None, |delay| sleeps.push(delay.as_secs()));
        (result, sleeps)
    }

    const OK: &str = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok";
    const NOT_FOUND: &str = "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    const TOO_MANY_REQUESTS: &str = "HTTP/1.1 429 Too Many Requests\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    const UNAVAILABLE: &str = "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    const TRUNCATED: &str = "HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\nok";

    #[test]
    fn small_requests_survive_two_temporary_failures() {
        for responses in [&[UNAVAILABLE, TOO_MANY_REQUESTS, OK], &[TRUNCATED, "", OK]] {
            let (url, requests) = serve(responses);
            let (result, sleeps) = download(&url);
            assert_eq!(result.unwrap(), "ok");
            assert_eq!(sleeps, [1, 3]);
            assert_eq!(requests.load(Ordering::Relaxed), 3);
        }
    }

    #[test]
    fn small_requests_give_up_after_three_attempts() {
        let (url, requests) = serve(&[UNAVAILABLE, UNAVAILABLE, UNAVAILABLE, OK]);
        let (result, sleeps) = download(&url);
        assert!(result.is_err());
        assert_eq!(sleeps, [1, 3]);
        assert_eq!(requests.load(Ordering::Relaxed), 3);
    }

    #[test]
    fn small_requests_do_not_retry_a_permanent_failure() {
        let (url, requests) = serve(&[NOT_FOUND, OK]);
        let (result, sleeps) = download(&url);
        assert!(result.is_err());
        assert!(sleeps.is_empty());
        assert_eq!(requests.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn every_agent_limits_stalls_but_not_the_whole_request() {
        for agent in [get_download_agent(None), create_range_agent()] {
            let timeouts = agent.config().timeouts();
            assert_eq!(timeouts.connect, Some(CONNECT_TIMEOUT));
            assert_eq!(timeouts.recv_response, Some(RESPONSE_HEADERS_TIMEOUT));
            assert_eq!(agent.config().timeout_per_read(), Some(STALL_TIMEOUT));
            assert_eq!((timeouts.global, timeouts.per_call, timeouts.recv_body), (None, None, None));
        }
    }
}

#[test]
fn test_root_certs_include_bundled_and_os_roots() {
    assert!(root_certs().len() > webpki_root_certs::TLS_SERVER_ROOT_CERTS.len());
}

#[test]
fn test_download_uses_tls_and_encoding_correctly() {
    assert_eq!(
        download_url_as_string("https://dotnetcli.blob.core.windows.net/dotnet/WindowsDesktop/5.0/latest.version", None).unwrap(),
        "5.0.17"
    );
}

#[test]
fn test_download_file_reports_progress() {
    // https://www.ip-toolbox.com/speedtest-files/
    //"https://proof.ovh.net/files/10Mb.dat"
    let test_file = "https://velopacktesting.blob.core.windows.net/ci-test-files/10Mb.dat";
    let mut prog_count = 0;
    let mut last_prog = 0;

    let tmpfile = tempfile::NamedTempFile::new().unwrap();
    let tmppath = tmpfile.path();

    download_url_to_file(test_file, Path::new(tmppath), None, |p| {
        assert!(p >= last_prog);
        prog_count += 1;
        last_prog = p;
    })
    .unwrap();

    assert!(prog_count >= 4);
    assert!(prog_count <= 20);
    assert_eq!(last_prog, 100);

    let meta = tmppath.metadata().unwrap();
    let len = meta.len();

    assert_eq!(len, 10 * 1024 * 1024);
}

#[test]
fn test_interrupted_download() {
    use std::io::Write;
    use std::net::TcpListener;
    use std::thread;

    // Start a simple HTTP server that cuts the connection mid-download
    let listener = TcpListener::bind("127.0.0.1:0").expect("Failed to bind test server");
    let addr = listener.local_addr().unwrap();

    thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            // Write a partial HTTP response
            let response = "HTTP/1.1 200 OK\r\nContent-Length: 100000\r\n\r\n";
            stream.write_all(response.as_bytes()).expect("Failed to write response");

            // Send part of the data, then close the connection early
            let partial_data = vec![0u8; 1024]; // 1 KB
            stream.write_all(&partial_data).expect("Failed to write partial data");

            // Connection closes here, simulating an interrupted download
            thread::sleep(std::time::Duration::from_millis(100));
        }
    });

    let tmpfile = tempfile::NamedTempFile::new().unwrap();
    let result = download_url_to_file(&format!("http://{}", addr), tmpfile.path(), None, |_| {});

    assert!(result.is_err(), "Download should fail due to connection interruption");
}

#[test]
fn test_successful_download() {
    use std::io::Write;
    use std::net::TcpListener;
    use std::thread;

    // Start a simple HTTP server
    let listener = TcpListener::bind("127.0.0.1:0").expect("Failed to bind test server");
    let addr = listener.local_addr().unwrap();

    thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            // Write a full HTTP response with full content
            let response = "HTTP/1.1 200 OK\r\nContent-Length: 10240\r\n\r\n";
            stream.write_all(response.as_bytes()).expect("Failed to write response");

            // Send full 10KB of data
            let full_data = vec![0u8; 10240];
            stream.write_all(&full_data).expect("Failed to write full data");

            // give client time to receive and disconnect
            thread::sleep(std::time::Duration::from_millis(100));
        }
    });

    let tmpfile = tempfile::NamedTempFile::new().unwrap();
    let _ = download_url_to_file(&format!("http://{}", addr), tmpfile.path(), None, |_| {}).unwrap();

    // Verify that the downloaded file has the expected size
    let metadata = tmpfile.path().metadata().unwrap();
    assert_eq!(metadata.len(), 10240, "Downloaded file size should match the expected content size");
}
