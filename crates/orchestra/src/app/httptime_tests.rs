//! Go's answers, measured with Go 1.27.2 (`http.ParseTime(s).Unix()` and
//! `time.Unix(s, 0).UTC().Format(http.TimeFormat)`).

use super::*;

#[test]
fn dates_are_parsed_like_go() {
    let cases: &[(&str, Option<i64>)] = &[
        ("Mon, 02 Jan 2006 15:04:05 GMT", Some(1_136_214_245)),
        // Asked for by the Rust review (2026-12-10), measured the same way.
        ("Mon Jan  2 15:04:05.5 2006", Some(1_136_214_245)),
        ("Mon Jan  2 15:04:05,25 2006", Some(1_136_214_245)),
        ("Monday, 02-Jan-06 15:04:05.5 GMT", Some(1_136_214_245)),
        ("Monday, 02-Jan-06 15:04:05 UTCX", None),
        ("Monday, 02-Jan-06 15:04:05 GMT+24", None),
        ("Monday, 02-Jan-06 15:04:05 GMT+23", Some(1_136_214_245)),
        ("Monday, 02-Jan-06 15:04:05 GMT+", None),
        ("Mon, 32 Jan 2006 15:04:05 GMT", None),
        ("Mon Jan 32 15:04:05 2006", None),
        ("Mon, 02 Jan 2006 15:04:05  GMT", Some(1_136_214_245)),
        ("Monday, 02-Jan-06 15:04:05   GMT", Some(1_136_214_245)),
        ("Mon,\t02 Jan 2006 15:04:05 GMT", None),
        ("Mon, 02\tJan 2006 15:04:05 GMT", None),
        ("Mon Jan  2 15:04:05 10000", None),
        ("Mon, 02 Jan 10000 15:04:05 GMT", None),
        ("Mon, 02 Jan -001 15:04:05 GMT", None),
        ("Mon, 02 Jan -2006 15:04:05 GMT", None),
        ("Mon Jan  2 15:04:05 -2006", None),
        ("Monday, 02-Jan--6 15:04:05 GMT", Some(757_523_045)),
        ("mon, 02 jan 2006 15:04:05 GMT", Some(1_136_214_245)),
        ("Xyz, 02 Jan 2006 15:04:05 GMT", None),
        ("Mon,   02   Jan 2006 15:04:05 GMT", Some(1_136_214_245)),
        ("Mon,02 Jan 2006 15:04:05 GMT", None),
        ("Mon, 2 Jan 2006 15:04:05 GMT", None),
        ("Mon, 02 Jan 2006 5:04:05 GMT", Some(1_136_178_245)),
        ("Mon, 02 Jan 2006 24:04:05 GMT", None),
        ("Mon, 02 Jan 2006 15:60:05 GMT", None),
        ("Mon, 02 Jan 2006 15:04:60 GMT", None),
        ("Mon, 02 Jan 2006 15:04:05.999 GMT", Some(1_136_214_245)),
        ("Mon, 02 Jan 2006 15:04:05,5 GMT", Some(1_136_214_245)),
        ("Mon, 02 Jan 2006 15:04:05. GMT", None),
        ("Mon, 02 Jan 2006 15:04:05 gmt", None),
        ("Mon, 02 Jan 2006 15:04:05 GMT ", None),
        ("Mon, 02 Jan 2006 15:04:05 UTC", None),
        ("Mon, 29 Feb 2000 00:00:00 GMT", Some(951_782_400)),
        ("Mon, 29 Feb 1900 00:00:00 GMT", None),
        ("Mon, 31 Apr 2020 00:00:00 GMT", None),
        ("Mon, 00 Jan 2020 00:00:00 GMT", None),
        ("Mon, 01 Jan 0000 00:00:00 GMT", Some(-62_167_219_200)),
        ("Mon, 01 Jan 1+23 00:00:00 GMT", None),
        ("Mon, 01 Jan 99999 00:00:00 GMT", None),
        ("Monday, 02-Jan-06 15:04:05 GMT", Some(1_136_214_245)),
        ("Monday, 02-Jan-06 15:04:05 UTC", Some(1_136_214_245)),
        ("Monday, 02-Jan-06 15:04:05 EST", Some(1_136_214_245)),
        ("Monday, 02-Jan-06 15:04:05 GMT+5", Some(1_136_214_245)),
        ("Monday, 02-Jan-06 15:04:05 GMT-13", Some(1_136_214_245)),
        ("Monday, 02-Jan-06 15:04:05 +05", Some(1_136_214_245)),
        ("Monday, 02-Jan-06 15:04:05 ChST", Some(1_136_214_245)),
        ("Monday, 02-Jan-06 15:04:05 ABCDT", Some(1_136_214_245)),
        ("Monday, 02-Jan-06 15:04:05 ABCD", None),
        ("Monday, 02-Jan-06 15:04:05 WITA", Some(1_136_214_245)),
        ("Monday, 02-Jan-06 15:04:05 AB", None),
        ("Monday, 02-Jan-69 15:04:05 GMT", Some(-31_395_355)),
        ("Monday, 02-Jan-68 15:04:05 GMT", Some(3_092_742_245)),
        ("Monday, 02-Jan-+5 15:04:05 GMT", Some(1_104_678_245)),
        ("Monday, 02-Jan--1 15:04:05 GMT", Some(915_289_445)),
        ("Mon Jan  2 15:04:05 2006", Some(1_136_214_245)),
        ("Mon Jan 2 15:04:05 2006", Some(1_136_214_245)),
        ("Mon Jan 02 15:04:05 2006", Some(1_136_214_245)),
        ("Mon Jan _2 15:04:05 2006", None),
        ("Sun Dec 31 23:59:59 1969", Some(-1)),
        ("", None),
        ("x", None),
    ];
    for (text, want) in cases {
        assert_eq!(parse_time(text), *want, "{text:?}");
    }
}

#[test]
fn dates_are_written_like_go() {
    let cases = [
        (0, "Thu, 01 Jan 1970 00:00:00 GMT"),
        (1_136_214_245, "Mon, 02 Jan 2006 15:04:05 GMT"),
        (-1, "Wed, 31 Dec 1969 23:59:59 GMT"),
        (951_782_400, "Tue, 29 Feb 2000 00:00:00 GMT"),
        (253_402_300_799, "Fri, 31 Dec 9999 23:59:59 GMT"),
        (1_781_049_600, "Wed, 10 Jun 2026 00:00:00 GMT"),
    ];
    for (secs, want) in cases {
        assert_eq!(format_time(secs), want);
    }
}
