use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use ureq::config::ConfigBuilder;
use ureq::tls::{Certificate, RootCerts, TlsConfig};
use ureq::typestate::AgentScope;

use crate::{misc, Error, VelopackAsset};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const RESPONSE_HEADERS_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a connection may deliver nothing before the request fails. There is no default limit on a whole request.
const STALL_TIMEOUT: Duration = Duration::from_secs(30);
/// The waits before the second and the third attempt of a small request (a release feed).
const SMALL_REQUEST_RETRY_DELAYS: [Duration; 2] = [Duration::from_secs(1), Duration::from_secs(3)];
/// The longest time that a server can make ranged requests wait with `Retry-After`.
const MAX_RETRY_AFTER: Duration = Duration::from_secs(60);
const MAX_REDIRECTS: u32 = 10;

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

/// The configuration shared by every agent: the TLS roots (see [`root_certs`]), the timeouts and the limit that the
/// caller set for a whole request.
fn agent_config(options: Option<&HttpOptions>) -> ConfigBuilder<AgentScope> {
    let timeout_ms = options.map(|o| o.TimeoutMilliseconds).unwrap_or(0);
    ureq::Agent::config_builder()
        .tls_config(TlsConfig::builder().root_certs(RootCerts::Specific(root_certs())).build())
        .timeout_connect(Some(CONNECT_TIMEOUT))
        .timeout_recv_response(Some(RESPONSE_HEADERS_TIMEOUT))
        .timeout_per_read(Some(STALL_TIMEOUT))
        .timeout_global((timeout_ms > 0).then(|| Duration::from_millis(timeout_ms)))
}

fn get_download_agent(options: Option<&HttpOptions>) -> ureq::Agent {
    agent_config(options).build().into()
}

/// The agent for ranged requests, which keeps one connection per worker. Statuses and redirects come back as
/// responses, so that the reader can tell them apart itself.
fn get_range_agent(options: &HttpOptions) -> ureq::Agent {
    agent_config(Some(options))
        .http_status_as_error(false)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .max_idle_connections_per_host(8)
        .accept_encoding("identity")
        .build()
        .into()
}

/// The ranged requests of one source. It keeps what it found out about the asset that was asked for last, so a source
/// looks for the URL of an asset once, however many ranges of it are downloaded.
#[derive(Clone, Default)]
pub(crate) struct RangeClient {
    reader: Arc<Mutex<Option<Arc<HttpRangeReader>>>>,
}

impl RangeClient {
    /// Downloads `length` bytes from `offset` of `asset` with one request. `locate` gives the URL of the asset and the
    /// options for its requests; it is called only when the asset is not the one of the call before.
    pub(crate) fn download(
        &self,
        asset: &VelopackAsset,
        offset: u64,
        length: usize,
        locate: impl FnOnce() -> Result<(String, HttpOptions), Error>,
    ) -> Result<Vec<u8>, Error> {
        if length == 0 {
            return Ok(Vec::new());
        }
        let reader = {
            // held while the asset is located, so that requests which start together locate it once
            let mut last = self.reader.lock().unwrap();
            match last.clone().filter(|reader| reader.file_name == asset.FileName) {
                Some(reader) => reader,
                None => {
                    let (url, options) = locate()?;
                    info!("Downloading ranges of '{}' from '{}'.", asset.FileName, url);
                    let reader = Arc::new(HttpRangeReader {
                        file_name: asset.FileName.clone(),
                        agent: get_range_agent(&options),
                        final_url: Mutex::new(url.clone()),
                        url,
                        headers: options.Headers,
                        not_before: Mutex::new(Instant::now()),
                    });
                    *last = Some(reader.clone());
                    reader
                }
            }
        };
        reader.read(offset, length)
    }
}

/// Ranged requests for one asset.
struct HttpRangeReader {
    file_name: String,
    agent: ureq::Agent,
    url: String,
    headers: Vec<HttpHeader>,
    /// Where the last request ended after its redirects. It is asked directly next time, until it stops answering:
    /// such a URL is often signed and expires.
    final_url: Mutex<String>,
    /// The server asked for no further request before this time.
    not_before: Mutex<Instant>,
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

impl HttpRangeReader {
    fn read(&self, offset: u64, length: usize) -> Result<Vec<u8>, Error> {
        let not_before = *self.not_before.lock().unwrap();
        std::thread::sleep(not_before.saturating_duration_since(Instant::now()));

        let last_url = self.final_url.lock().unwrap().clone();
        let mut response = self.request(&last_url, offset, length)?;
        if last_url != self.url && matches!(response.status().as_u16(), 401 | 403 | 404) {
            info!("The download URL of '{}' no longer works, asking for it again.", self.file_name);
            response = self.request(&self.url, offset, length)?;
        }
        self.read_body(response, offset, length)
    }

    /// One GET for the range, with redirects followed by hand. Returns the first response that is not a redirect.
    fn request(&self, start_url: &str, offset: u64, length: usize) -> Result<ureq::http::Response<ureq::Body>, Error> {
        let mut url = start_url.to_owned();
        for _ in 0..=MAX_REDIRECTS {
            let is_origin = same_origin(&url, &self.url);
            let mut request = self
                .agent
                .get(&url)
                .header("Range", format!("bytes={}-{}", offset, offset + length as u64 - 1));
            for header in &self.headers {
                if is_origin || !header.Name.eq_ignore_ascii_case("Authorization") {
                    request = request.header(&header.Name, &header.Value);
                }
            }
            let response = request.call()?;
            let location = response.headers().get("Location").and_then(|value| value.to_str().ok());
            match location.filter(|_| response.status().is_redirection()) {
                Some(location) => url = url::Url::parse(&url)?.join(location)?.to_string(),
                None => {
                    *self.final_url.lock().unwrap() = url;
                    return Ok(response);
                }
            }
        }
        Err(Error::Other(format!("Too many redirects from '{}'.", start_url)))
    }

    /// Reads the range from a response, if it holds exactly that.
    fn read_body(&self, response: ureq::http::Response<ureq::Body>, offset: u64, length: usize) -> Result<Vec<u8>, Error> {
        let header = |name: &str| response.headers().get(name).and_then(|value| value.to_str().ok()).map(str::trim);
        let not_supported = |reason: String| Error::NotSupported(format!("'{}' cannot be downloaded in ranges ({}).", self.file_name, reason));

        let status = response.status().as_u16();
        match status {
            206 => {}
            408 | 429 | 500..=599 => {
                if let Some(seconds) = header("Retry-After").and_then(|value| value.parse().ok()) {
                    *self.not_before.lock().unwrap() = Instant::now() + Duration::from_secs(seconds).min(MAX_RETRY_AFTER);
                }
                return Err(Error::Other(format!("The server answered with status {}.", status)));
            }
            _ => return Err(not_supported(format!("status {}", status))),
        }
        let content_range = format!("bytes {}-{}/", offset, offset + length as u64 - 1);
        if !header("Content-Range").is_some_and(|range| range.starts_with(&content_range)) {
            return Err(not_supported("the answer is another range".to_owned()));
        }
        let has_right_length = match header("Content-Length") {
            Some(content_length) => content_length.parse() == Ok(length),
            // a compressed body arrives decoded, without its encoding and its length
            None => header("Transfer-Encoding").is_some(),
        };
        if !has_right_length || header("Content-Encoding").is_some_and(|encoding| !encoding.eq_ignore_ascii_case("identity")) {
            return Err(not_supported("the answer is compressed or has another length".to_owned()));
        }

        let mut bytes = vec![0; length];
        response.into_body().into_reader().read_exact(&mut bytes)?;
        Ok(bytes)
    }
}

#[cfg(test)]
mod range_tests {
    use super::*;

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
    use std::sync::atomic::{AtomicU32, Ordering};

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
        let agent = agent_config(None).timeout_per_read(Some(Duration::from_millis(200))).build().into();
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
    fn ranges_wait_as_long_as_the_server_asks_but_not_longer_than_a_minute() {
        const SLOW_DOWN: &str = "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 20\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        const WAIT: &str = "HTTP/1.1 503 Service Unavailable\r\nRetry-After: 3600\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        for (response, seconds) in [(SLOW_DOWN, 20), (WAIT, 60), (UNAVAILABLE, 0)] {
            let (url, _) = serve(Box::leak(Box::new([response])));
            let client = RangeClient::default();
            let asset = VelopackAsset::default();
            let before = Instant::now();
            let result = client.download(&asset, 0, 10, || Ok((url, HttpOptions::default())));
            assert!(matches!(result, Err(Error::Other(_))), "{result:?}");

            let reader = client.reader.lock().unwrap().clone().unwrap();
            let wait = reader.not_before.lock().unwrap().saturating_duration_since(before);
            let longest = Duration::from_secs(seconds);
            assert!(wait <= longest + before.elapsed() && wait + Duration::from_secs(1) > longest, "{wait:?}");
        }
    }

    #[test]
    fn every_agent_limits_stalls_but_not_the_whole_request() {
        for agent in [get_download_agent(None), get_range_agent(&HttpOptions::default())] {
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
