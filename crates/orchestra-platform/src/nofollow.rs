//! Opening a transcript mirror for appending without writing through a link planted
//! at its path (Go: `openAppendNoFollow` in `internal/app/transcript_{unix,windows}.go`).

use std::fs::File;
use std::io;
use std::path::Path;

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

/// Go's text for a path that is there but is not a plain file.
const NOT_REGULAR: &str = "transcript mirror is not a regular file";

/// Opens `path` for appending, creating it (mode 0o600 on Linux and macOS) if missing.
/// Every write lands at the end of the file.
///
/// It refuses a symlink at `path` itself, anything that is not a regular file and a
/// file with more than one hard link. On Linux and macOS a FIFO does not block the
/// open (`O_NONBLOCK`). On Windows every reparse point is refused, so a mirror in a
/// cloud-placeholder folder is rebuilt at the next start instead of appended to.
///
/// # Errors
///
/// The system's error from opening, or an error saying the file is not regular.
pub fn open_append_no_follow(path: &Path) -> io::Result<File> {
    #[cfg(unix)]
    return unix::open_append_no_follow(path);
    #[cfg(windows)]
    return windows::open_append_no_follow(path);
}

/// Opens `path` for reading without following a link at `path` itself, and checks on
/// the open handle that it is a regular file, so nothing can be swapped in between a
/// check and the open. On Linux and macOS a symlink fails to open (`O_NOFOLLOW`) and a
/// FIFO does not block (`O_NONBLOCK`); on Windows the link or junction itself is
/// opened (`FILE_FLAG_OPEN_REPARSE_POINT`) and every reparse point is refused.
///
/// # Errors
///
/// The system's error from opening, or [`io::ErrorKind::InvalidInput`] when the item
/// is not a regular file.
pub fn open_read_no_follow(path: &Path) -> io::Result<File> {
    #[cfg(unix)]
    let file = unix::open_read_no_follow(path)?;
    #[cfg(windows)]
    let file = windows::open_read_no_follow(path)?;
    let meta = file.metadata()?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        /// `FILE_ATTRIBUTE_REPARSE_POINT`.
        const REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & REPARSE_POINT != 0 {
            return Err(not_a_file());
        }
    }
    if !meta.file_type().is_file() {
        return Err(not_a_file());
    }
    Ok(file)
}

fn not_regular() -> io::Error {
    io::Error::other(NOT_REGULAR)
}

/// The error of [`open_read_no_follow`] for an item that is not a regular file.
fn not_a_file() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "not a regular file")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::Write;
    use std::path::PathBuf;

    /// A temporary folder removed when the test ends.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir()
                .join(format!("orchestra-nofollow-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn creates_then_appends_at_the_end() {
        let dir = Folder::new("append");
        let path = dir.0.join("s.jsonl");
        open_append_no_follow(&path)
            .unwrap()
            .write_all(b"one\n")
            .unwrap();
        open_append_no_follow(&path)
            .unwrap()
            .write_all(b"two\n")
            .unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "one\ntwo\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn refuses_a_hard_linked_file() {
        let dir = Folder::new("hardlink");
        let victim = dir.0.join("victim.txt");
        fs::write(&victim, "keep").unwrap();
        let path = dir.0.join("s.jsonl");
        fs::hard_link(&victim, &path).unwrap();
        let err = open_append_no_follow(&path).unwrap_err();
        assert_eq!(err.to_string(), NOT_REGULAR);
        assert_eq!(fs::read_to_string(&victim).unwrap(), "keep");
    }

    #[test]
    fn refuses_a_folder() {
        let dir = Folder::new("folder");
        let path = dir.0.join("s.jsonl");
        fs::create_dir(&path).unwrap();
        assert!(open_append_no_follow(&path).is_err());
    }

    #[test]
    fn refuses_a_symlink_to_a_file() {
        let dir = Folder::new("symlink");
        let victim = dir.0.join("victim.txt");
        fs::write(&victim, "keep").unwrap();
        let path = dir.0.join("s.jsonl");
        #[cfg(unix)]
        let made = std::os::unix::fs::symlink(&victim, &path);
        #[cfg(windows)]
        let made = std::os::windows::fs::symlink_file(&victim, &path);
        if made.is_err() {
            eprintln!("skipped: creating symlinks requires permission on this machine");
            return;
        }
        assert!(open_append_no_follow(&path).is_err());
        assert_eq!(fs::read_to_string(&victim).unwrap(), "keep");
    }

    /// A junction is a reparse point any user can make on Windows.
    #[cfg(windows)]
    #[test]
    fn refuses_a_junction() {
        let dir = Folder::new("junction");
        let target = dir.0.join("target");
        fs::create_dir(&target).unwrap();
        let path = dir.0.join("s.jsonl");
        let made = std::process::Command::new("cmd")
            .args(["/d", "/c", "mklink", "/J"])
            .arg(&path)
            .arg(&target)
            .output()
            .is_ok_and(|out| out.status.success());
        assert!(made, "mklink /J failed");
        assert!(open_append_no_follow(&path).is_err());
    }

    /// `open_read_no_follow` reads a plain file and refuses a folder, a link to a file
    /// and (on Windows) a junction, checking the handle it opened.
    #[test]
    fn reading_refuses_what_is_not_a_plain_file() {
        use std::io::Read as _;
        let dir = Folder::new("read");
        let file = dir.0.join("a.gif");
        fs::write(&file, "GIF").unwrap();
        let mut text = String::new();
        open_read_no_follow(&file)
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
        assert_eq!(text, "GIF");
        let folder = dir.0.join("folder");
        fs::create_dir(&folder).unwrap();
        assert!(open_read_no_follow(&folder).is_err());
        let link = dir.0.join("link.gif");
        #[cfg(unix)]
        let made = std::os::unix::fs::symlink(&file, &link);
        #[cfg(windows)]
        let made = std::os::windows::fs::symlink_file(&file, &link);
        if made.is_ok() {
            assert!(open_read_no_follow(&link).is_err());
        } else {
            eprintln!("skipped the link case: creating symlinks needs a privilege here");
        }
        #[cfg(windows)]
        {
            let junction = dir.0.join("junction.gif");
            let made = std::process::Command::new("cmd")
                .args(["/d", "/c", "mklink", "/J"])
                .arg(&junction)
                .arg(&folder)
                .output()
                .is_ok_and(|out| out.status.success());
            assert!(made, "mklink /J failed");
            assert!(open_read_no_follow(&junction).is_err());
        }
        #[cfg(unix)]
        {
            let fifo = dir.0.join("fifo.gif");
            let made = std::process::Command::new("mkfifo")
                .arg(&fifo)
                .status()
                .is_ok_and(|status| status.success());
            assert!(made, "mkfifo failed");
            assert!(open_read_no_follow(&fifo).is_err());
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_fifo_neither_blocks_nor_is_used() {
        let dir = Folder::new("fifo");
        let path = dir.0.join("s.jsonl");
        let made = std::process::Command::new("mkfifo")
            .arg(&path)
            .status()
            .is_ok_and(|status| status.success());
        assert!(made, "mkfifo failed");
        // With no reader, a blocking open would wait forever; O_NONBLOCK makes it fail
        // (ENXIO) or, if it opens, the type check refuses it.
        assert!(open_append_no_follow(&path).is_err());
    }
}
