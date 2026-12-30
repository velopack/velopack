//! The range method of the sources that download over HTTP: one request for exactly the bytes, an answer that tells
//! a source without ranges from a failure, and the headers of the source on every request.

mod common;

use common::mock_server::Fault;
use common::*;
use std::time::{Duration, Instant};
use velopack::sources::{GiteaSource, HttpSource, UpdateSource};
use velopack::{Error, HttpHeader, HttpOptions, VelopackAsset};

const FILE: &str = "/TestApp-2.0.0-full.nupkg";

fn package() -> Vec<u8> {
    (0..200_000u32).map(|i| (i % 251) as u8).collect()
}

fn asset() -> VelopackAsset {
    VelopackAsset {
        FileName: FILE[1..].to_string(),
        ..Default::default()
    }
}

/// A server with the package and a source for it.
fn served() -> (MockHttpServer, HttpSource) {
    let server = MockHttpServer::empty();
    server.add_file(FILE, package());
    let source = HttpSource::new(server.url());
    (server, source)
}

fn options(headers: &[(&str, &str)], timeout_milliseconds: u64) -> HttpOptions {
    HttpOptions {
        Headers: headers
            .iter()
            .map(|(name, value)| HttpHeader {
                Name: name.to_string(),
                Value: value.to_string(),
            })
            .collect(),
        TimeoutMilliseconds: timeout_milliseconds,
    }
}

fn header<'a>(request: &'a mock_server::LoggedRequest, name: &str) -> Option<&'a str> {
    request
        .headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

#[test]
fn a_range_is_one_request_for_exactly_its_bytes() {
    let (server, source) = served();
    assert_eq!(source.download_release_entry_range(&asset(), 1000, 5000).unwrap(), package()[1000..6000]);
    assert_eq!(source.download_release_entry_range(&asset(), 199_999, 1).unwrap(), package()[199_999..]);

    let requests = server.requests();
    assert_eq!(
        requests.iter().map(|r| r.range).collect::<Vec<_>>(),
        [Some((1000, 5999)), Some((199_999, 199_999))]
    );
    assert_eq!(header(&requests[0], "Accept-Encoding"), Some("identity"));
}

#[test]
fn an_answer_that_is_not_the_range_means_no_ranges() {
    let faults = [
        Fault::IgnoreRange,
        Fault::Range416,
        Fault::WrongContentRange,
        Fault::Gzip,
        Fault::Status(400),
        Fault::Status(401),
        Fault::Status(403),
        Fault::Status(404),
    ];
    for fault in faults {
        let (server, source) = served();
        server.push_faults([fault.clone()]);
        let result = source.download_release_entry_range(&asset(), 1000, 5000);
        assert!(matches!(result, Err(Error::NotSupported(_))), "{fault:?}: {result:?}");
        assert_eq!(server.requests().len(), 1, "{fault:?}");
    }

    let (_server, source) = served();
    let outside = source.download_release_entry_range(&asset(), 199_999, 2);
    assert!(matches!(outside, Err(Error::NotSupported(_))), "{outside:?}");
}

#[test]
fn a_failure_of_the_server_or_the_connection_is_an_error_to_try_again() {
    let faults = [
        Fault::Status(408),
        Fault::Status(429),
        Fault::Status(500),
        Fault::Status(503),
        Fault::ResetAfter(10),
        Fault::ShortBody(5),
    ];
    for fault in faults {
        let (server, source) = served();
        server.push_faults([fault.clone()]);
        let result = source.download_release_entry_range(&asset(), 1000, 5000);
        assert!(
            matches!(result, Err(ref e) if !matches!(e, Error::NotSupported(_))),
            "{fault:?}: {result:?}"
        );
        // the source itself does not try again
        assert_eq!(server.requests().len(), 1, "{fault:?}");
        assert_eq!(source.download_release_entry_range(&asset(), 1000, 5000).unwrap(), package()[1000..6000]);
    }
}

#[test]
fn the_headers_of_the_source_are_on_every_range_request() {
    let server = MockHttpServer::empty();
    server.add_file(FILE, package());
    server.require_header("X-Api-Key", "secret");

    let source = HttpSource::new_with_options(server.url(), options(&[("X-Api-Key", "secret")], 0));
    for offset in [0, 1000, 2000] {
        assert_eq!(source.download_release_entry_range(&asset(), offset, 10).unwrap().len(), 10);
    }
    assert!(server.requests().iter().all(|r| header(r, "X-Api-Key") == Some("secret")));

    let without = HttpSource::new(server.url()).download_release_entry_range(&asset(), 0, 10);
    assert!(matches!(without, Err(Error::NotSupported(_))), "{without:?}");
}

#[test]
fn the_timeout_of_the_source_is_the_limit_of_one_range_request() {
    let server = MockHttpServer::empty();
    server.add_file(FILE, package());
    server.push_faults([Fault::Stall(Duration::from_secs(3))]);

    let source = HttpSource::new_with_options(server.url(), options(&[], 200));
    let started = Instant::now();
    let result = source.download_release_entry_range(&asset(), 0, 10);
    assert!(matches!(result, Err(ref e) if !matches!(e, Error::NotSupported(_))), "{result:?}");
    assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
}

#[test]
fn authorization_is_not_sent_to_another_origin() {
    let storage = MockHttpServer::empty();
    storage.add_file("/blob", package());
    let server = MockHttpServer::empty();
    server.add_redirect(FILE, &format!("{}/blob", storage.url()));

    let headers = [("Authorization", "Bearer secret"), ("X-Custom", "kept")];
    let source = HttpSource::new_with_options(server.url(), options(&headers, 0));
    assert_eq!(source.download_release_entry_range(&asset(), 0, 10).unwrap(), package()[..10]);
    assert_eq!(source.download_release_entry_range(&asset(), 10, 10).unwrap(), package()[10..20]);

    let asked = server.requests();
    assert_eq!(asked.len(), 1, "the second range goes where the first one was sent");
    assert_eq!(header(&asked[0], "Authorization"), Some("Bearer secret"));
    let redirected = storage.requests();
    assert_eq!(redirected.len(), 2);
    for request in &redirected {
        assert_eq!(header(request, "Authorization"), None);
        assert_eq!(header(request, "X-Custom"), Some("kept"));
    }
}

#[test]
fn a_download_url_that_expired_is_asked_for_again_within_the_call() {
    let server = MockHttpServer::empty();
    server.add_file("/signed", package());
    server.add_signed_redirect(FILE, "/signed", 2, false);
    let source = HttpSource::new(server.url());

    for offset in [0, 10, 20, 30, 40] {
        assert_eq!(
            source.download_release_entry_range(&asset(), offset, 10).unwrap(),
            package()[offset as usize..][..10]
        );
    }
    assert_eq!(server.resolves(), 3, "every URL served two ranges");
}

#[test]
fn a_download_url_that_never_works_means_no_ranges() {
    let server = MockHttpServer::empty();
    server.add_file("/signed", package());
    server.add_signed_redirect(FILE, "/signed", 0, true);
    let source = HttpSource::new(server.url());

    for resolves in [1, 2] {
        let result = source.download_release_entry_range(&asset(), 0, 10);
        assert!(matches!(result, Err(Error::NotSupported(_))), "{result:?}");
        // the second call found the URL of the first one not working and asked once more
        assert_eq!(server.resolves(), resolves);
    }
}

#[test]
fn a_git_source_asks_the_api_once_for_all_ranges_of_an_asset() {
    let server = MockHttpServer::empty();
    let download_path = "/testuser/testrepo/releases/download/v2.0.0/TestApp-2.0.0-full.nupkg";
    let releases = format!(
        r#"[{{ "name": "v2.0.0", "prerelease": false, "published_at": "2024-01-02T00:00:00Z",
              "assets": [{{ "browser_download_url": "{}{}", "name": "TestApp-2.0.0-full.nupkg" }}] }}]"#,
        server.url(),
        download_path
    );
    server.add_route(MockRoute {
        path_contains: "/api/v1/repos/testuser/testrepo/releases?".into(),
        response_code: 200,
        response_body: releases.into_bytes(),
        expected_headers: vec![],
    });
    server.add_file(download_path, package());
    server.require_header("Authorization", "token secret");
    let source = GiteaSource::new(&format!("{}/testuser/testrepo", server.url()), Some("secret".to_string()), false);

    std::thread::scope(|scope| {
        for worker in 0..4 {
            let source = &source;
            scope.spawn(move || {
                for range in 0..5 {
                    let offset = worker * 1000 + range * 100;
                    assert_eq!(
                        source.download_release_entry_range(&asset(), offset, 100).unwrap(),
                        package()[offset as usize..][..100]
                    );
                }
            });
        }
    });

    let requests = server.requests();
    assert_eq!(requests.iter().filter(|r| r.path.contains("/api/v1/")).count(), 1);
    assert_eq!(requests.iter().filter(|r| r.range.is_some()).count(), 20);

    let missing = VelopackAsset {
        FileName: "TestApp-3.0.0-full.nupkg".to_string(),
        ..asset()
    };
    let result = source.download_release_entry_range(&missing, 0, 10);
    assert!(matches!(result, Err(Error::NotSupported(_))), "{result:?}");
}
