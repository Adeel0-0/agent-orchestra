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
