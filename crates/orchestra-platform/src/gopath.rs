//! Go's rules for path text (Go: `path/filepath` `Clean`, `Join`, `IsAbs`, `Dir` and more, from
//! `internal/filepathlite` in Go 1.27.2). Paths found or built by the port must read
//! exactly as Go writes them, so these are copied byte for byte, quirks included.
//!
//! Both sets of rules are here, so the Windows and the Linux/macOS rules can be tested on
//! any system. [`Style::NATIVE`] is the one for the system the program runs on.

/// Which system's path rules to follow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    /// `\` and `/` both separate, and paths can start with a volume such as `C:`.
    Windows,
    /// Only `/` separates.
    Unix,
}

/// A backslash, written as a number so it can't be misread as an escape.
const BACKSLASH: u8 = 0x5c;

impl Style {
    /// The rules of the system this program runs on.
    #[cfg(windows)]
    pub const NATIVE: Self = Self::Windows;
    /// The rules of the system this program runs on.
    #[cfg(not(windows))]
    pub const NATIVE: Self = Self::Unix;

    /// Go's `Separator`.
    fn separator(self) -> u8 {
        match self {
            Self::Windows => BACKSLASH,
            Self::Unix => b'/',
        }
    }

    /// Go's `IsPathSeparator`.
    fn is_sep(self, c: u8) -> bool {
        match self {
            Self::Windows => c == BACKSLASH || c == b'/',
            Self::Unix => c == b'/',
        }
    }
}

/// Go's `filepath.Clean`: the shortest path with the same meaning, by text alone.
pub fn clean(style: Style, path: &str) -> String {
    text(clean_bytes(style, path.as_bytes()))
}

/// Go's `filepath.Join` of two elements.
pub fn join(style: Style, dir: &str, file: &str) -> String {
    match style {
        Style::Unix => {
            let elems = [dir, file];
            match elems.iter().position(|e| !e.is_empty()) {
                Some(first) => clean(style, &elems[first..].join("/")),
                None => String::new(),
            }
        }
        Style::Windows => join_windows(dir, file),
    }
}

/// Go's `filepath.IsAbs`.
pub fn is_abs(style: Style, path: &str) -> bool {
    let path = path.as_bytes();
    match style {
        Style::Unix => path.first() == Some(&b'/'),
        Style::Windows => {
            let vol_len = volume_name_len(style, path);
            if vol_len == 0 {
                return false;
            }
            // A volume name that starts with two separators makes the path absolute.
            if style.is_sep(path[0]) && style.is_sep(path[1]) {
                return true;
            }
            path.get(vol_len).is_some_and(|&c| style.is_sep(c))
        }
    }
}

/// Go's `filepath.Ext`: the text from the last `.` in the last part, or "".
pub fn ext(style: Style, path: &str) -> &str {
    for (i, c) in path.bytes().enumerate().rev() {
        if style.is_sep(c) {
            break;
        }
        if c == b'.' {
            return &path[i..];
        }
    }
    ""
}

/// Go's `filepath.Base`: the last part, without trailing separators or a volume.
pub fn base(style: Style, path: &str) -> String {
    if path.is_empty() {
        return ".".to_owned();
    }
    let mut path = path.as_bytes();
    while let Some((&last, rest)) = path.split_last() {
        if !style.is_sep(last) {
            break;
        }
        path = rest;
    }
    path = &path[volume_name_len(style, path)..];
    if let Some(i) = path.iter().rposition(|&c| style.is_sep(c)) {
        path = &path[i + 1..];
    }
    if path.is_empty() {
        return char::from(style.separator()).to_string();
    }
    text(path.to_vec())
}

/// Go's `filepath.VolumeName`: the leading `C:`, `\\host\share` or device prefix, or "",
/// with `/` written as the separator (`FromSlash`).
pub fn volume_name(style: Style, path: &str) -> String {
    let vol = &path[..volume_name_len(style, path.as_bytes())];
    match style {
        Style::Windows => vol.replace('/', "\\"),
        Style::Unix => vol.to_owned(),
    }
}

/// Go's `filepath.Dir`: everything but the last part, cleaned. Never empty.
pub fn dir(style: Style, path: &str) -> String {
    let vol = volume_name(style, path);
    let bytes = path.as_bytes();
    let mut end = bytes.len();
    while end > vol.len() && !style.is_sep(bytes[end - 1]) {
        end -= 1;
    }
    let dir = clean(style, &path[vol.len()..end]);
    if dir == "." && vol.len() > 2 {
        // A UNC volume such as `\\host\share`.
        return vol.to_owned();
    }
    format!("{vol}{dir}")
}

/// Go's `filepath.SplitList`: the parts of a `PATH`-style list. On Windows, `;` inside
/// double quotes doesn't split, and the quotes are then removed.
pub fn split_list(style: Style, list: &str) -> Vec<String> {
    if list.is_empty() {
        return Vec::new();
    }
    match style {
        Style::Unix => list.split(':').map(str::to_owned).collect(),
        Style::Windows => {
            let mut parts = Vec::new();
            let (mut start, mut quoted) = (0, false);
            for (i, c) in list.bytes().enumerate() {
                if c == b'"' {
                    quoted = !quoted;
                } else if c == b';' && !quoted {
                    parts.push(&list[start..i]);
                    start = i + 1;
                }
            }
            parts.push(&list[start..]);
            parts
                .into_iter()
                .map(|part| part.replace('"', ""))
                .collect()
        }
    }
}

/// The bytes back as text. They only ever lose or gain ASCII bytes next to separators, so
/// they stay valid UTF-8; anything else would be a bug here, shown with a replacement
/// character rather than a panic.
fn text(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes)
        .unwrap_or_else(|err| String::from_utf8_lossy(err.as_bytes()).into_owned())
}

fn join_windows(dir: &str, file: &str) -> String {
    let style = Style::Windows;
    let mut joined: Vec<u8> = Vec::new();
    let mut last = 0u8;
    for elem in [dir.as_bytes(), file.as_bytes()] {
        let mut elem = elem;
        if joined.is_empty() {
            // The first non-empty element is added unchanged.
        } else if style.is_sep(last) {
            // Don't let the next element's leading separators make a UNC path.
            while let Some((&first, rest)) = elem.split_first() {
                if !style.is_sep(first) {
                    break;
                }
                elem = rest;
            }
            // `\` then `??` would make a Root Local Device path: write `\.\??` instead.
            if joined.len() == 1
                && elem.starts_with(b"??")
                && (elem.len() == 2 || style.is_sep(elem[2]))
            {
                joined.extend_from_slice(&[b'.', BACKSLASH]);
            }
        } else if last == b':' {
            // `C:` then `f` stays `C:f`, relative to the drive's current folder.
        } else {
            joined.push(BACKSLASH);
            last = BACKSLASH;
        }
        if let Some(&end) = elem.last() {
            joined.extend_from_slice(elem);
            last = end;
        }
    }
    if joined.is_empty() {
        return String::new();
    }
    text(clean_bytes(style, &joined))
}

/// Go's `volumeNameLen`: the length of a leading `C:`, `\\host\share` or device prefix.
fn volume_name_len(style: Style, path: &[u8]) -> usize {
    if style == Style::Unix {
        return 0;
    }
    if path.len() >= 2 && path[1] == b':' {
        // A drive letter. Like Go, any byte counts as the letter.
        return 2;
    }
    if path.first().is_none_or(|&c| !style.is_sep(c)) {
        return 0;
    }
    let device = [
        [BACKSLASH, BACKSLASH, b'.'],
        [BACKSLASH, BACKSLASH, b'?'],
        [BACKSLASH, b'?', b'?'],
    ];
    if device
        .iter()
        .any(|prefix| has_prefix_fold(style, path, prefix))
    {
        if path.len() == 3 {
            return 3;
        }
        if has_prefix_fold(style, &path[4..], b"UNC") {
            // `\\.\UNC\host\share`: the host and share are part of the volume.
            return valid_volume_name_len(style, path, unc_len(style, path, 8));
        }
        // The next part after the device prefix is part of the volume name.
        return match cut_path(style, &path[4..]) {
            Some((_, rest)) => valid_volume_name_len(style, path, path.len() - rest.len() - 1),
            None => valid_volume_name_len(style, path, path.len()),
        };
    }
    if path.len() >= 2 && style.is_sep(path[1]) {
        // `\\host\share`, a UNC path.
        return valid_volume_name_len(style, path, unc_len(style, path, 2));
    }
    0
}

/// `n` if `path[..n]` is a valid volume name, or 0 if it has a `..` part.
fn valid_volume_name_len(style: Style, path: &[u8], n: usize) -> usize {
    let mut rest = &path[..n];
    while !rest.is_empty() {
        let (part, after) = cut_path(style, rest).unwrap_or((rest, &[]));
        if part == b".." {
            return 0;
        }
        rest = after;
    }
    n
}

/// Whether `s` starts with `prefix`, ignoring ASCII case and treating both separators
/// alike. If `s` is longer, the byte after the prefix must be a separator.
fn has_prefix_fold(style: Style, s: &[u8], prefix: &[u8]) -> bool {
    if s.len() < prefix.len() {
        return false;
    }
    let same = prefix.iter().zip(s).all(|(&p, &c)| {
        if style.is_sep(p) {
            style.is_sep(c)
        } else {
            p.eq_ignore_ascii_case(&c)
        }
    });
    same && s.get(prefix.len()).is_none_or(|&c| style.is_sep(c))
}

/// The length of a UNC volume: up to the second separator after `prefix_len`.
fn unc_len(style: Style, path: &[u8], prefix_len: usize) -> usize {
    let mut count = 0;
    for (i, &c) in path.iter().enumerate().skip(prefix_len) {
        if style.is_sep(c) {
            count += 1;
            if count == 2 {
                return i;
            }
        }
    }
    path.len()
}

/// `path` split around its first separator, or `None` if it has none.
fn cut_path(style: Style, path: &[u8]) -> Option<(&[u8], &[u8])> {
    let i = path.iter().position(|&c| style.is_sep(c))?;
    Some((&path[..i], &path[i + 1..]))
}

/// Go's `lazybuf`: the output, which only becomes a copy once it differs from the input.
/// Whether it was copied matters, because `post_clean` only acts on copies.
struct LazyBuf<'a> {
    path: &'a [u8],
    buf: Option<Vec<u8>>,
    w: usize,
    vol_and_path: &'a [u8],
    vol_len: usize,
}

impl LazyBuf<'_> {
    fn index(&self, i: usize) -> u8 {
        match &self.buf {
            Some(buf) => buf[i],
            None => self.path[i],
        }
    }

    fn append(&mut self, c: u8) {
        let buf = match &mut self.buf {
            Some(buf) => buf,
            None => {
                if self.path.get(self.w) == Some(&c) {
                    self.w += 1;
                    return;
                }
                // Like Go: as long as the input, with what was written so far.
                let mut copy = vec![0; self.path.len()];
                copy[..self.w].copy_from_slice(&self.path[..self.w]);
                self.buf.insert(copy)
            }
        };
        if self.w < buf.len() {
            buf[self.w] = c;
        } else {
            buf.push(c);
        }
        self.w += 1;
    }

    fn prepend(&mut self, prefix: &[u8]) {
        let buf = self.buf.get_or_insert_with(Vec::new);
        buf.splice(0..0, prefix.iter().copied());
        self.w += prefix.len();
    }

    fn into_bytes(self) -> Vec<u8> {
        let mut out = self.vol_and_path[..self.vol_len].to_vec();
        match &self.buf {
            Some(buf) => out.extend_from_slice(&buf[..self.w]),
            None => out = self.vol_and_path[..self.vol_len + self.w].to_vec(),
        }
        out
    }
}

fn clean_bytes(style: Style, original: &[u8]) -> Vec<u8> {
    let vol_len = volume_name_len(style, original);
    let path = &original[vol_len..];
    if path.is_empty() {
        if vol_len > 1 && style.is_sep(original[0]) && style.is_sep(original[1]) {
            // A UNC volume on its own.
            return from_slash(style, original.to_vec());
        }
        let mut out = original.to_vec();
        out.push(b'.');
        return out;
    }
    let rooted = style.is_sep(path[0]);
    let n = path.len();
    let mut out = LazyBuf {
        path,
        buf: None,
        w: 0,
        vol_and_path: original,
        vol_len,
    };
    // `r` is the next byte to read. `dotdot` is where `..` must stop: after the leading
    // separator, or after a leading run of `..` parts.
    let (mut r, mut dotdot) = (0, 0);
    if rooted {
        out.append(style.separator());
        (r, dotdot) = (1, 1);
    }
    while r < n {
        if style.is_sep(path[r]) {
            // An empty part.
            r += 1;
        } else if path[r] == b'.' && (r + 1 == n || style.is_sep(path[r + 1])) {
            // A `.` part.
            r += 1;
        } else if path[r] == b'.'
            && path[r + 1] == b'.'
            && (r + 2 == n || style.is_sep(path[r + 2]))
        {
            // A `..` part: remove back to the last separator.
            r += 2;
            if out.w > dotdot {
                out.w -= 1;
                while out.w > dotdot && !style.is_sep(out.index(out.w)) {
                    out.w -= 1;
                }
            } else if !rooted {
                // Can't go back, but the path is relative, so keep the `..`.
                if out.w > 0 {
                    out.append(style.separator());
                }
                out.append(b'.');
                out.append(b'.');
                dotdot = out.w;
            }
        } else {
            // A real part, after a separator if one is needed.
            if (rooted && out.w != 1) || (!rooted && out.w != 0) {
                out.append(style.separator());
            }
            while r < n && !style.is_sep(path[r]) {
                out.append(path[r]);
                r += 1;
            }
        }
    }
    if out.w == 0 {
        out.append(b'.');
    }
    if style == Style::Windows {
        post_clean(style, &mut out);
    }
    from_slash(style, out.into_bytes())
}

/// Go's Windows `postClean`: never turn a relative path into an absolute or rooted one.
fn post_clean(style: Style, out: &mut LazyBuf<'_>) {
    if out.vol_len != 0 {
        return;
    }
    let Some(buf) = &out.buf else {
        return;
    };
    // `a\..\c:` would become `c:`: write `.\c:`. Like Go, this reads the whole buffer.
    for &c in buf {
        if style.is_sep(c) {
            break;
        }
        if c == b':' {
            out.prepend(&[b'.', BACKSLASH]);
            return;
        }
    }
    // `\a\..\??\c:\x` would become `\??\c:\x` (the same as `c:\x`): write `\.\??\c:\x`.
    if buf.len() >= 3 && style.is_sep(buf[0]) && buf[1] == b'?' && buf[2] == b'?' {
        out.prepend(&[BACKSLASH, b'.']);
    }
}

/// Go's `FromSlash`: on Windows, `/` becomes `\`.
fn from_slash(style: Style, mut path: Vec<u8>) -> Vec<u8> {
    if style == Style::Windows {
        for c in &mut path {
            if *c == b'/' {
                *c = BACKSLASH;
            }
        }
    }
    path
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `#` stands for a backslash in the tables below.
    fn w(s: &str) -> String {
        s.replace('#', &char::from(BACKSLASH).to_string())
    }

    /// Generated by Go 1.27.2: input, Windows `Clean`, Unix `Clean`, Windows `IsAbs`,
    /// Unix `IsAbs`.
    const CLEAN: &[(&str, &str, &str, bool, bool)] = &[
        ("", ".", ".", false, false),
        (".", ".", ".", false, false),
        ("..", "..", "..", false, false),
        ("a", "a", "a", false, false),
        ("a/", "a", "a", false, false),
        ("a//b", "a#b", "a/b", false, false),
        ("a/./b", "a#b", "a/b", false, false),
        ("a/../b", "b", "b", false, false),
        ("../a", "..#a", "../a", false, false),
        ("../../a/b/..", "..#..#a", "../../a", false, false),
        ("/", "#", "/", false, true),
        ("//", "##", "/", true, true),
        ("///a", "###a", "/a", true, true),
        ("/a/../..", "#", "/", false, true),
        ("a/b/../../..", "..", "..", false, false),
        ("C:", "C:.", "C:", false, false),
        ("C:#", "C:#", "C:#", true, false),
        ("C:#.", "C:#", "C:#.", true, false),
        ("C:#a#..#..#b", "C:#b", "C:#a#..#..#b", true, false),
        ("C:a#..#b", "C:b", "C:a#..#b", false, false),
        ("c:/x/y/", "c:#x#y", "c:/x/y", true, false),
        ("C:#a##b#.#c", "C:#a#b#c", "C:#a##b#.#c", true, false),
        ("##host#share", "##host#share", "##host#share", true, false),
        (
            "##host#share#",
            "##host#share#",
            "##host#share#",
            true,
            false,
        ),
        (
            "##host#share#a#..#..",
            "##host#share#",
            "##host#share#a#..#..",
            true,
            false,
        ),
        ("##host", "##host", "##host", true, false),
        ("##.#pipe#x", "##.#pipe#x", "##.#pipe#x", true, false),
        ("##?#C:#a#..#b", "##?#C:#b", "##?#C:#a#..#b", true, false),
        ("#??#c:#x", "#??#c:#x", "#??#c:#x", true, false),
        (
            "##.#UNC#host#share#a#..#b",
            "##.#UNC#host#share#b",
            "##.#UNC#host#share#a#..#b",
            true,
            false,
        ),
        ("#a#..#??#c:#x", "#.#??#c:#x", "#a#..#??#c:#x", false, false),
        ("a#..#c:", ".#c:", "a#..#c:", false, false),
        ("a/../c:/x", ".#c:#x", "c:/x", false, false),
        ("#", "#", "#", false, false),
        ("#a#b", "#a#b", "#a#b", false, false),
        ("x:y", "x:y", "x:y", false, false),
        (".#a", "a", ".#a", false, false),
        (".#..#a", "..#a", ".#..#a", false, false),
        (
            "C:#Program Files#nodejs#",
            "C:#Program Files#nodejs",
            "C:#Program Files#nodejs#",
            true,
            false,
        ),
        (
            "C:#a#b#..#c.cmd",
            "C:#a#c.cmd",
            "C:#a#b#..#c.cmd",
            true,
            false,
        ),
        (
            "/usr/local/../bin/x",
            "#usr#bin#x",
            "/usr/bin/x",
            false,
            true,
        ),
        ("./x", "x", "x", false, false),
        ("x/.", "x", "x", false, false),
        ("é/..#日", "日", "é/..#日", false, false),
        ("//host/share/x/../..", "##host#share#", "/host", true, true),
        ("##.", "##.", "##.", true, false),
        ("##?#UNC#h#s", "##?#UNC#h#s", "##?#UNC#h#s", true, false),
    ];

    /// Generated by Go 1.27.2: dir, file, Windows `Join`, Unix `Join`.
    const JOIN: &[(&str, &str, &str, &str)] = &[
        (".", "agent", "agent", "agent"),
        ("", "agent", "agent", "agent"),
        ("C:#bin", "agent", "C:#bin#agent", "C:#bin/agent"),
        ("C:#bin#", "agent", "C:#bin#agent", "C:#bin#/agent"),
        ("C:", "agent", "C:agent", "C:/agent"),
        (
            "C:#a#..#bin",
            "agent.cmd",
            "C:#bin#agent.cmd",
            "C:#a#..#bin/agent.cmd",
        ),
        ("##host#share", "x", "##host#share#x", "##host#share/x"),
        ("#", "??", "#.#??", "#/??"),
        ("bin", "agent", "bin#agent", "bin/agent"),
        ("/usr/bin", "agent", "#usr#bin#agent", "/usr/bin/agent"),
        ("/usr/bin/", "/agent", "#usr#bin#agent", "/usr/bin/agent"),
        ("a", "#b", "a#b", "a/#b"),
        (
            "C:#bin",
            "sub#agent",
            "C:#bin#sub#agent",
            "C:#bin/sub#agent",
        ),
        ("", "", "", ""),
        ("x", "", "x", "x"),
        ("##host", "share", "##host#share", "##host/share"),
        ("C:#bin", "#agent", "C:#bin#agent", "C:#bin/#agent"),
    ];

    #[test]
    fn clean_and_is_abs_match_go() {
        for &(input, windows, unix, windows_abs, unix_abs) in CLEAN {
            let input = w(input);
            assert_eq!(
                clean(Style::Windows, &input),
                w(windows),
                "windows clean {input:?}"
            );
            assert_eq!(clean(Style::Unix, &input), w(unix), "unix clean {input:?}");
            assert_eq!(
                is_abs(Style::Windows, &input),
                windows_abs,
                "windows abs {input:?}"
            );
            assert_eq!(is_abs(Style::Unix, &input), unix_abs, "unix abs {input:?}");
        }
    }

    /// Generated by Go 1.27.2: path, Windows `Ext`, Windows `Base`, Unix `Ext`, Unix
    /// `Base`.
    const EXT_BASE: &[(&str, &str, &str, &str, &str)] = &[
        ("", "", ".", "", "."),
        (".", ".", ".", ".", "."),
        ("a.cmd", ".cmd", "a.cmd", ".cmd", "a.cmd"),
        (
            "C:#x#agent.CMD",
            ".CMD",
            "agent.CMD",
            ".CMD",
            "C:#x#agent.CMD",
        ),
        ("C:#x.y#agent", "", "agent", ".y#agent", "C:#x.y#agent"),
        ("a/b.bat", ".bat", "b.bat", ".bat", "b.bat"),
        ("C:", "", "#", "", "C:"),
        ("C:#", "", "#", "", "C:#"),
        ("##host#share", "", "#", "", "##host#share"),
        ("x#", "", "x", "", "x#"),
        ("/usr/bin/claude", "", "claude", "", "claude"),
        ("agent.", ".", "agent.", ".", "agent."),
        (".hidden", ".hidden", ".hidden", ".hidden", ".hidden"),
        ("a.b.cmd", ".cmd", "a.b.cmd", ".cmd", "a.b.cmd"),
        ("C:#x#", "", "x", "", "C:#x#"),
        ("#", "", "#", "", "#"),
    ];

    #[test]
    fn ext_and_base_match_go() {
        for &(path, windows_ext, windows_base, unix_ext, unix_base) in EXT_BASE {
            let path = w(path);
            assert_eq!(
                ext(Style::Windows, &path),
                w(windows_ext),
                "windows ext {path:?}"
            );
            assert_eq!(
                base(Style::Windows, &path),
                w(windows_base),
                "windows base {path:?}"
            );
            assert_eq!(ext(Style::Unix, &path), w(unix_ext), "unix ext {path:?}");
            assert_eq!(base(Style::Unix, &path), w(unix_base), "unix base {path:?}");
        }
    }

    /// Go's `filepath.SplitList` (Go 1.27.2 source: `path/filepath/path_windows.go`).
    #[test]
    fn split_list_matches_go() {
        assert!(split_list(Style::Windows, "").is_empty());
        assert!(split_list(Style::Unix, "").is_empty());
        assert_eq!(
            split_list(Style::Windows, &w(r#"C:#a;"C:#b;c";;d"#)),
            [w("C:#a"), w("C:#b;c"), String::new(), "d".to_owned()]
        );
        assert_eq!(split_list(Style::Unix, "/a::b"), ["/a", "", "b"]);
    }

    /// Generated by Go 1.27.2: path, Windows `filepath.Dir`, Unix `filepath.Dir` (measured
    /// as `path.Dir`, which follows the same rules).
    const DIR: &[(&str, &str, &str)] = &[
        ("", ".", "."),
        ("a", ".", "."),
        ("a#b", "a", "."),
        ("a/b/", "a#b", "a/b"),
        ("C:#", "C:#", "."),
        ("C:", "C:.", "."),
        ("C:a", "C:.", "."),
        ("C:#a", "C:#", "."),
        ("##srv#share", "##srv#share", "."),
        ("##srv#share#x", "##srv#share#", "."),
        ("/x", "#", "/"),
        ("#", "#", "."),
        ("a#..#..#b#c", "..#b", "."),
        ("##?#C:#x#y", "##?#C:#x", "."),
        (".#a", ".", "."),
        ("/", "#", "/"),
        ("a/b/c.json", "a#b", "a/b"),
        ("//x//y/", "##x##y", "/x/y"),
        ("../a", "..", ".."),
    ];

    #[test]
    fn dir_matches_go() {
        for &(path, windows, unix) in DIR {
            let path = w(path);
            assert_eq!(dir(Style::Windows, &path), w(windows), "windows {path:?}");
            assert_eq!(dir(Style::Unix, &path), w(unix), "unix {path:?}");
        }
    }

    #[test]
    fn join_matches_go() {
        for &(dir, file, windows, unix) in JOIN {
            let (dir, file) = (w(dir), w(file));
            assert_eq!(
                join(Style::Windows, &dir, &file),
                w(windows),
                "windows {dir:?} {file:?}"
            );
            assert_eq!(
                join(Style::Unix, &dir, &file),
                w(unix),
                "unix {dir:?} {file:?}"
            );
        }
    }
}
