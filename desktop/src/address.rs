//! Which addresses the window may show, and which go to the user's browser.

use tauri::Url;

/// Whether `url` is a page of the app's own server. Everything else stays out of the
/// window: replies hold links that a model wrote.
pub fn is_own(url: &Url, origin: &str) -> bool {
    url.origin().ascii_serialization() == origin
}

/// Whether a link may be handed to the browser. Other schemes start other programs.
pub fn is_web(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https")
}

/// The page's address for the `count`th time. After a reload the page needs a new one-use
/// code, but an address that differs only after `#` doesn't load the page again.
pub fn fresh(bootstrap: &str, count: u64) -> String {
    bootstrap.replacen("/#", &format!("/?window={count}#"), 1)
}

/// Whether the page was loaded without a code: a reload.
pub fn needs_code(url: &Url) -> bool {
    !url.fragment()
        .is_some_and(|code| code.starts_with("bootstrap="))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ORIGIN: &str = "http://127.0.0.1:50123";

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap_or_else(|err| panic!("{text}: {err}"))
    }

    #[test]
    fn only_the_apps_own_pages_stay_in_the_window() {
        assert!(is_own(&url("http://127.0.0.1:50123/?window=1#x"), ORIGIN));
        for other in [
            "http://127.0.0.1:50124/",
            "https://127.0.0.1:50123/",
            "http://localhost:50123/",
            "http://127.0.0.1:50123@example.com/",
            "http://127.0.0.1.example.com:50123/",
            "https://example.com/",
            "file:///C:/Windows/",
            "data:text/html,hello",
            "about:blank",
        ] {
            assert!(!is_own(&url(other), ORIGIN), "{other}");
        }
    }

    #[test]
    fn only_web_links_reach_the_browser() {
        assert!(is_web(&url("https://example.com/a")));
        for other in [
            "file:///C:/Windows/System32/calc.exe",
            "ms-settings:about",
            "javascript:alert(1)",
            "blob:http://127.0.0.1:50123/1",
        ] {
            assert!(!is_web(&url(other)), "{other}");
        }
    }

    #[test]
    fn a_reload_gets_another_address_with_a_new_code() {
        let first = fresh("http://127.0.0.1:50123/#bootstrap=abc", 1);
        assert_eq!(first, "http://127.0.0.1:50123/?window=1#bootstrap=abc");
        assert!(!needs_code(&url(&first)));
        assert!(needs_code(&url("http://127.0.0.1:50123/?window=1")));
    }
}
