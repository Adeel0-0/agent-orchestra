//! Go's `http.ServeContent` for UI files (`net/http/fs.go`). Over HTTP the parity
//! scenarios in `tests/parity/app_test.go` compare the same cases with Go.

use super::*;

fn r(start: u64, length: u64) -> ByteRange {
    ByteRange { start, length }
}

#[test]
fn parse_range_follows_go() {
    assert_eq!(parse_range("", 10), Ok(vec![]));
    assert_eq!(parse_range("bytes=0-4", 10), Ok(vec![r(0, 5)]));
    assert_eq!(parse_range("bytes=5-", 10), Ok(vec![r(5, 5)]));
    assert_eq!(parse_range("bytes=-3", 10), Ok(vec![r(7, 3)]));
    assert_eq!(parse_range("bytes=-30", 10), Ok(vec![r(0, 10)]));
    assert_eq!(parse_range("bytes=2-99", 10), Ok(vec![r(2, 8)]));
    assert_eq!(
        parse_range("bytes= 0-1 , ,2-3", 10),
        Ok(vec![r(0, 2), r(2, 2)])
    );
    assert_eq!(parse_range("bytes=10-", 10), Err(RangeError::NoOverlap));
    assert_eq!(parse_range("bytes=10-,0-1", 10), Ok(vec![r(0, 2)]));
    assert_eq!(parse_range("bytes=5-4", 10), Err(RangeError::Invalid));
    assert_eq!(parse_range("bytes=-", 10), Err(RangeError::Invalid));
    assert_eq!(parse_range("bytes=--1", 10), Err(RangeError::Invalid));
    assert_eq!(parse_range("bytes=a-1", 10), Err(RangeError::Invalid));
    assert_eq!(parse_range("items=0-1", 10), Err(RangeError::Invalid));
    assert_eq!(parse_range("bytes=0", 10), Err(RangeError::Invalid));
    let many = format!("bytes={}", vec!["0-0"; 201].join(","));
    assert_eq!(parse_range(&many, 10), Ok(vec![]));
}

fn serve(method: &str, pairs: &[(&str, &str)]) -> Response {
    serve_at(method, pairs, None)
}

fn serve_at(method: &str, pairs: &[(&str, &str)], modtime: Option<ModTime>) -> Response {
    let mut headers = Headers::default();
    for (name, value) in pairs {
        headers.add(name, *value);
    }
    let mut resp = Response::default();
    resp.set_header("Content-Type", "text/plain; charset=utf-8");
    serve_content(
        &mut resp,
        method,
        &headers,
        &Bytes::from_static(b"0123456789"),
        modtime,
    );
    resp
}

#[test]
fn whole_file_head_and_single_range() {
    let resp = serve("GET", &[]);
    assert_eq!((resp.status, resp.text().as_str()), (200, "0123456789"));
    assert_eq!(resp.header("Accept-Ranges"), Some("bytes"));
    assert_eq!(resp.header("Content-Length"), Some("10"));
    let resp = serve("HEAD", &[("Range", "bytes=1-2")]);
    assert_eq!((resp.status, resp.text().as_str()), (206, ""));
    assert_eq!(resp.header("Content-Length"), Some("2"));
    assert_eq!(resp.header("Content-Range"), Some("bytes 1-2/10"));
}

/// Go 1.27.2 answers several ranges with the whole file (measured).
#[test]
fn multiple_ranges_get_the_whole_file() {
    for range in ["bytes=0-1,8-", "bytes=0-4, 6-7", "bytes=0-0,1-1,2-2"] {
        let resp = serve("GET", &[("Range", range)]);
        assert_eq!(
            (resp.status, resp.text().as_str()),
            (200, "0123456789"),
            "{range}"
        );
        assert_eq!(
            resp.header("Content-Type"),
            Some("text/plain; charset=utf-8")
        );
    }
    // A list with one usable range is still a range.
    assert_eq!(serve("GET", &[("Range", "bytes=20-,0-1")]).status, 206);
}

#[test]
fn bad_ranges_are_416() {
    let resp = serve("GET", &[("Range", "bytes=20-")]);
    assert_eq!(
        (resp.status, resp.text().as_str()),
        (416, "invalid range: failed to overlap\n")
    );
    assert_eq!(resp.header("Content-Range"), Some("bytes */10"));
    let resp = serve("GET", &[("Range", "bytes=x")]);
    assert_eq!(
        (resp.status, resp.text().as_str()),
        (416, "invalid range\n")
    );
    assert_eq!(resp.header("Content-Range"), None);
}

#[test]
fn preconditions_without_etag_or_modtime() {
    assert_eq!(serve("GET", &[("If-Match", "*")]).status, 200);
    assert_eq!(serve("GET", &[("If-Match", "\"x\"")]).status, 412);
    let resp = serve("GET", &[("If-None-Match", "*")]);
    assert_eq!((resp.status, resp.header("Content-Type")), (304, None));
    assert_eq!(serve("POST", &[("If-None-Match", "*")]).status, 412);
    assert_eq!(serve("GET", &[("If-None-Match", "\"x\"")]).status, 200);
    // Any If-Range makes the Range ignored.
    assert_eq!(
        serve("GET", &[("Range", "bytes=0-1"), ("If-Range", "\"x\"")]).status,
        200
    );
    assert_eq!(
        serve(
            "GET",
            &[("If-Modified-Since", "Mon, 01 Jan 2024 00:00:00 GMT")]
        )
        .status,
        200
    );
}

/// A file's time: `Last-Modified`, and the date conditions read with Go's
/// `http.ParseTime` (Go's `checkIfModifiedSince`, `checkIfUnmodifiedSince`,
/// `checkIfRange`). The file was changed at 15:04:05.5, which Go truncates.
#[test]
fn a_file_time_sets_last_modified_and_date_conditions() {
    let at = Some(ModTime {
        secs: 1_136_214_245,
        epoch: false,
    });
    let same = "Mon, 02 Jan 2006 15:04:05 GMT";
    let before = "Mon, 02 Jan 2006 15:04:04 GMT";
    let resp = serve_at("GET", &[], at);
    assert_eq!(resp.header("Last-Modified"), Some(same));
    let resp = serve_at("GET", &[("If-Modified-Since", same)], at);
    assert_eq!((resp.status, resp.header("Content-Type")), (304, None));
    assert_eq!(resp.header("Last-Modified"), Some(same));
    assert_eq!(
        serve_at("GET", &[("If-Modified-Since", before)], at).status,
        200
    );
    assert_eq!(
        serve_at("GET", &[("If-Modified-Since", "junk")], at).status,
        200
    );
    // Only GET and HEAD look at If-Modified-Since.
    assert_eq!(
        serve_at("POST", &[("If-Modified-Since", same)], at).status,
        200
    );
    // An If-None-Match list wins over If-Modified-Since.
    let both = [("If-None-Match", "\"x\""), ("If-Modified-Since", same)];
    assert_eq!(serve_at("GET", &both, at).status, 200);
    assert_eq!(
        serve_at("GET", &[("If-Unmodified-Since", before)], at).status,
        412
    );
    assert_eq!(
        serve_at("GET", &[("If-Unmodified-Since", same)], at).status,
        200
    );
    // If-Match wins over If-Unmodified-Since.
    let both = [("If-Match", "*"), ("If-Unmodified-Since", before)];
    assert_eq!(serve_at("GET", &both, at).status, 200);
    let ranged = |if_range: &str| {
        serve_at("GET", &[("Range", "bytes=0-1"), ("If-Range", if_range)], at).status
    };
    assert_eq!(ranged(same), 206);
    assert_eq!(ranged("Monday, 02-Jan-06 15:04:05 GMT"), 206);
    assert_eq!(ranged(before), 200);
    assert_eq!(ranged("\"tag\""), 200);
    // The epoch is no time at all for Last-Modified and the If-*-Since headers, but
    // If-Range still compares it.
    let epoch = Some(ModTime {
        secs: 0,
        epoch: true,
    });
    let resp = serve_at("GET", &[("If-Modified-Since", same)], epoch);
    assert_eq!((resp.status, resp.header("Last-Modified")), (200, None));
    let resp = serve_at(
        "GET",
        &[
            ("Range", "bytes=0-1"),
            ("If-Range", "Thu, 01 Jan 1970 00:00:00 GMT"),
        ],
        epoch,
    );
    assert_eq!(resp.status, 206);
}

#[test]
fn file_times_are_whole_seconds() {
    use std::time::{Duration, UNIX_EPOCH};
    let half = Duration::from_millis(500);
    assert_eq!(
        ModTime::of(UNIX_EPOCH),
        ModTime {
            secs: 0,
            epoch: true
        }
    );
    assert_eq!(
        ModTime::of(UNIX_EPOCH + half),
        ModTime {
            secs: 0,
            epoch: false
        }
    );
    assert_eq!(
        ModTime::of(UNIX_EPOCH - half),
        ModTime {
            secs: -1,
            epoch: false
        }
    );
    assert_eq!(
        ModTime::of(UNIX_EPOCH - 2 * half),
        ModTime {
            secs: -1,
            epoch: false
        }
    );
}
