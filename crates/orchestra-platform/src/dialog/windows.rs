//! The Windows folder window: `IFileOpenDialog` with `FOS_PICKFOLDERS`.
//!
//! This module calls Windows directly, so our own `unsafe` code is allowed here (owner,
//! 2026-12-03; the features for this window 2026-12-28). `windows-sys` has the functions and
//! numbers but not the methods of COM objects, so the two tables of methods are written here in
//! the order of `ShObjIdl_core.h`. Five functions of `user32` are declared here too: their
//! feature isn't approved, and nothing else of it is needed.
#![allow(unsafe_code)]

use std::ffi::{OsString, c_void};
use std::io;
use std::os::windows::ffi::OsStringExt as _;
use std::path::PathBuf;
use std::ptr::{from_ref, null, null_mut};

use windows_sys::Win32::Foundation::{ERROR_CANCELLED, HWND};
use windows_sys::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance,
    CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows_sys::Win32::UI::Shell::{
    FOS_DONTADDTORECENT, FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS,
    FileOpenDialog, SIGDN_FILESYSPATH,
};
use windows_sys::core::{GUID, HRESULT, PCWSTR, PWSTR, w};

/// `IID_IFileOpenDialog`.
const FILE_OPEN_DIALOG: GUID = GUID::from_u128(0xd57c7288_d4ad_4768_be02_9d969532d960);
/// Ours: Windows remembers the last folder and the size of the window under it.
const OUR_WINDOW: GUID = GUID::from_u128(0x5b0f5f6e_3c0b_4d0e_9a53_6f2b1f7f4a11);
/// `HRESULT_FROM_WIN32(ERROR_CANCELLED)`: the user closed the window.
#[expect(clippy::cast_possible_wrap, reason = "an HRESULT is these 32 bits")]
const CANCELLED: HRESULT = (0x8007_0000 | ERROR_CANCELLED) as HRESULT;

const WS_POPUP: u32 = 0x8000_0000;
const WS_EX_TOPMOST: u32 = 0x0000_0008;
const WS_EX_TOOLWINDOW: u32 = 0x0000_0080;
const SM_CXSCREEN: i32 = 0;
const SM_CYSCREEN: i32 = 1;
/// Half of the size that Windows gives the folder window at first.
const HALF: (i32, i32) = (480, 300);
/// `DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2`.
const PER_MONITOR_AWARE_V2: isize = -4;

#[link(name = "user32")]
unsafe extern "system" {
    fn CreateWindowExW(
        ex_style: u32,
        class: PCWSTR,
        name: PCWSTR,
        style: u32,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        parent: HWND,
        menu: *mut c_void,
        instance: *mut c_void,
        param: *const c_void,
    ) -> HWND;
    fn DestroyWindow(window: HWND) -> i32;
    fn GetSystemMetrics(index: i32) -> i32;
    fn SetForegroundWindow(window: HWND) -> i32;
    fn SetThreadDpiAwarenessContext(context: isize) -> isize;
}

type Method = unsafe extern "system" fn();

/// The methods of `IFileOpenDialog`, up to the last one that is used.
#[repr(C)]
struct DialogMethods {
    /// `QueryInterface`, `AddRef`.
    _unknown: [Method; 2],
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    show: unsafe extern "system" fn(*mut c_void, HWND) -> HRESULT,
    /// `SetFileTypes`, `SetFileTypeIndex`, `GetFileTypeIndex`, `Advise`, `Unadvise`.
    _types: [Method; 5],
    set_options: unsafe extern "system" fn(*mut c_void, u32) -> HRESULT,
    get_options: unsafe extern "system" fn(*mut c_void, *mut u32) -> HRESULT,
    /// `SetDefaultFolder`, `SetFolder`, `GetFolder`, `GetCurrentSelection`, `SetFileName`,
    /// `GetFileName`.
    _folders: [Method; 6],
    set_title: unsafe extern "system" fn(*mut c_void, PCWSTR) -> HRESULT,
    /// `SetOkButtonLabel`, `SetFileNameLabel`.
    _labels: [Method; 2],
    get_result: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT,
    /// `AddPlace`, `SetDefaultExtension`, `Close`.
    _places: [Method; 3],
    set_client_guid: unsafe extern "system" fn(*mut c_void, *const GUID) -> HRESULT,
}

/// The methods of `IShellItem`, up to the last one that is used.
#[repr(C)]
struct ItemMethods {
    /// `QueryInterface`, `AddRef`.
    _unknown: [Method; 2],
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    /// `BindToHandler`, `GetParent`.
    _parents: [Method; 2],
    get_display_name: unsafe extern "system" fn(*mut c_void, i32, *mut PWSTR) -> HRESULT,
}

fn check(result: HRESULT) -> io::Result<()> {
    if result < 0 {
        // The message of an HRESULT is found under the same number.
        return Err(io::Error::from_raw_os_error(result));
    }
    Ok(())
}

/// COM on this thread, until it is dropped.
struct Com;

impl Com {
    fn start() -> io::Result<Self> {
        let flags = (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32;
        // SAFETY: the reserved pointer must be null, and the flags are valid. The thread is
        // new, so nothing has chosen another kind of COM on it.
        check(unsafe { CoInitializeEx(null(), flags) })?;
        Ok(Self)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: `start` succeeded on this thread (`Com` is only used in `choose`, which
        // stays on one thread), and every COM object is released before: they are declared
        // after it.
        unsafe { CoUninitialize() };
    }
}

/// An empty window that nobody sees, always on top. The folder window belongs to it, so it is
/// on top as well: a program in the background may not put its windows in front otherwise. The
/// browser's window isn't used for that, because it would stay locked if we ended meanwhile.
struct Owner(HWND);

impl Owner {
    fn create() -> io::Result<Self> {
        // The first time, the window opens where its owner is: that puts it in the middle of
        // the main screen. After that Windows remembers where the user has moved it.
        let middle = |index: i32, half: i32| {
            // SAFETY: it takes any number, and gives 0 for one that it doesn't know.
            let size = unsafe { GetSystemMetrics(index) };
            (size / 2 - half).max(0)
        };
        let (x, y) = (middle(SM_CXSCREEN, HALF.0), middle(SM_CYSCREEN, HALF.1));
        // SAFETY: the class and the name are static UTF-16 strings that end with a zero, and
        // everything else may be null. `STATIC` is a class of the system.
        let window = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                w!("STATIC"),
                w!("Orchestra"),
                WS_POPUP,
                x,
                y,
                0,
                0,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            )
        };
        if window.is_null() {
            return Err(io::Error::last_os_error());
        }
        // Only a wish: Windows refuses it when the user is busy elsewhere, and then the window
        // is in front without the keyboard.
        // SAFETY: `window` was just created by this thread.
        unsafe { SetForegroundWindow(window) };
        Ok(Self(window))
    }
}

impl Drop for Owner {
    fn drop(&mut self) {
        // SAFETY: the window was created by this thread and is destroyed only here.
        unsafe { DestroyWindow(self.0) };
    }
}

/// `IFileOpenDialog`.
struct Dialog(*mut c_void);

impl Dialog {
    /// Takes `_com` to show that COM runs on this thread for as long as the dialog lives.
    fn create(_com: &Com) -> io::Result<Self> {
        let mut dialog = null_mut();
        // SAFETY: both ids are static, there is no outer object, and `dialog` takes one
        // pointer. On success it is an `IFileOpenDialog` that is ours to release.
        check(unsafe {
            CoCreateInstance(
                from_ref(&FileOpenDialog),
                null_mut(),
                CLSCTX_INPROC_SERVER,
                from_ref(&FILE_OPEN_DIALOG),
                &raw mut dialog,
            )
        })?;
        Ok(Self(dialog))
    }

    fn methods(&self) -> &DialogMethods {
        // SAFETY: `self.0` is a live `IFileOpenDialog` until `drop`, and a COM object begins
        // with the pointer to its table of methods.
        let table = unsafe { *self.0.cast::<*const DialogMethods>() };
        // SAFETY: the table is static, and `DialogMethods` describes its beginning.
        unsafe { &*table }
    }

    fn prepare(&self) -> io::Result<()> {
        let methods = self.methods();
        let mut options = 0;
        // SAFETY: the object is live and `options` takes one number.
        check(unsafe { (methods.get_options)(self.0, &raw mut options) })?;
        options |= FOS_PICKFOLDERS
            | FOS_FORCEFILESYSTEM
            | FOS_PATHMUSTEXIST
            | FOS_NOCHANGEDIR
            | FOS_DONTADDTORECENT;
        // SAFETY: the object is live and the options are valid flags.
        check(unsafe { (methods.set_options)(self.0, options) })?;
        // SAFETY: the object is live, and the title is a static UTF-16 string with a zero at
        // its end, which the dialog copies.
        check(unsafe { (methods.set_title)(self.0, w!("Open a project")) })?;
        // Without it the window only forgets where it was.
        // SAFETY: the object is live and the id is static.
        let _ = unsafe { (methods.set_client_guid)(self.0, from_ref(&OUR_WINDOW)) };
        Ok(())
    }

    /// Shows the window until the user is done; false when they closed it.
    fn show(&self, owner: &Owner) -> io::Result<bool> {
        // SAFETY: the object is live, and the owner is a window of this thread that lives
        // until the call is over.
        let result = unsafe { (self.methods().show)(self.0, owner.0) };
        if result == CANCELLED {
            return Ok(false);
        }
        check(result).map(|()| true)
    }

    fn result(&self) -> io::Result<PathBuf> {
        let mut item = null_mut();
        // SAFETY: the object is live and was shown with success; `item` takes one pointer, an
        // `IShellItem` that is ours to release.
        check(unsafe { (self.methods().get_result)(self.0, &raw mut item) })?;
        Item(item).path()
    }
}

impl Drop for Dialog {
    fn drop(&mut self) {
        // SAFETY: the object is live, and this is the only reference to it.
        unsafe { (self.methods().release)(self.0) };
    }
}

/// `IShellItem`: the chosen folder.
struct Item(*mut c_void);

impl Item {
    fn methods(&self) -> &ItemMethods {
        // SAFETY: as in `Dialog::methods`, for an `IShellItem`.
        let table = unsafe { *self.0.cast::<*const ItemMethods>() };
        // SAFETY: the table is static, and `ItemMethods` describes its beginning.
        unsafe { &*table }
    }

    fn path(&self) -> io::Result<PathBuf> {
        let mut name: PWSTR = null_mut();
        // SAFETY: the object is live and `name` takes one pointer, to a UTF-16 string with a
        // zero at its end that is ours to free.
        check(unsafe {
            (self.methods().get_display_name)(self.0, SIGDN_FILESYSPATH, &raw mut name)
        })?;
        let mut wide = Vec::new();
        let mut at = name.cast_const();
        loop {
            // SAFETY: the string ends with a zero, and `at` isn't moved past it.
            let unit = unsafe { at.read() };
            if unit == 0 {
                break;
            }
            wide.push(unit);
            // SAFETY: this unit wasn't the zero at the end, so there is another one.
            at = unsafe { at.add(1) };
        }
        // SAFETY: `GetDisplayName` allocated the string for us, and it isn't used after this.
        unsafe { CoTaskMemFree(name.cast()) };
        Ok(PathBuf::from(OsString::from_wide(&wide)))
    }
}

impl Drop for Item {
    fn drop(&mut self) {
        // SAFETY: the object is live, and this is the only reference to it.
        unsafe { (self.methods().release)(self.0) };
    }
}

/// On a thread of its own: the window needs COM in a mode that belongs to one thread, and its
/// messages must not mix with those of another window.
pub(super) fn pick_folder() -> io::Result<Option<PathBuf>> {
    std::thread::Builder::new()
        .name("folder window".to_owned())
        .spawn(choose)?
        .join()
        .unwrap_or_else(|_| Err(io::Error::other("the folder window failed")))
}

fn choose() -> io::Result<Option<PathBuf>> {
    // Sharp letters on every screen. It fails on a Windows that doesn't know it.
    // SAFETY: it takes one of the fixed values, and holds for this thread only.
    unsafe { SetThreadDpiAwarenessContext(PER_MONITOR_AWARE_V2) };
    // Dropped in the opposite order: COM ends last.
    let com = Com::start()?;
    let owner = Owner::create()?;
    let dialog = Dialog::create(&com)?;
    dialog.prepare()?;
    if dialog.show(&owner)? {
        dialog.result().map(Some)
    } else {
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use std::mem::offset_of;

    use super::*;

    /// The places of the methods in the tables of `ShObjIdl_core.h`, counted from 0.
    #[test]
    fn the_methods_are_at_their_places() {
        let size = size_of::<usize>();
        assert_eq!(offset_of!(DialogMethods, release), 2 * size);
        assert_eq!(offset_of!(DialogMethods, show), 3 * size);
        assert_eq!(offset_of!(DialogMethods, set_options), 9 * size);
        assert_eq!(offset_of!(DialogMethods, get_options), 10 * size);
        assert_eq!(offset_of!(DialogMethods, set_title), 17 * size);
        assert_eq!(offset_of!(DialogMethods, get_result), 20 * size);
        assert_eq!(offset_of!(DialogMethods, set_client_guid), 24 * size);
        assert_eq!(offset_of!(ItemMethods, release), 2 * size);
        assert_eq!(offset_of!(ItemMethods, get_display_name), 5 * size);
    }

    /// Everything but showing it, which needs a user.
    #[test]
    fn the_window_can_be_prepared() {
        std::thread::spawn(|| {
            let com = Com::start().unwrap();
            let dialog = Dialog::create(&com).unwrap();
            dialog.prepare().unwrap();
            let mut options = 0;
            // SAFETY: the object is live and `options` takes one number.
            check(unsafe { (dialog.methods().get_options)(dialog.0, &raw mut options) }).unwrap();
            assert_ne!(options & FOS_PICKFOLDERS, 0);
            assert_ne!(options & FOS_FORCEFILESYSTEM, 0);
        })
        .join()
        .unwrap();
    }
}
