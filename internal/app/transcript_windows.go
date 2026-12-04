//go:build windows

package app

import (
	"errors"
	"os"

	"golang.org/x/sys/windows"
)

// openAppendNoFollow opens path for appending, creating it if missing.
// FILE_FLAG_OPEN_REPARSE_POINT opens a symlink or junction planted at path
// itself instead of its target, and the handle is then refused, as is anything
// that is not a plain disk file or has more than one hard link. Every reparse
// point is refused, so a mirror in a cloud-placeholder folder is rebuilt at the
// next start instead of appended to. FILE_APPEND_DATA without FILE_WRITE_DATA makes
// every write land at the end of the file.
func openAppendNoFollow(path string) (*os.File, error) {
	name, err := windows.UTF16PtrFromString(path)
	if err != nil {
		return nil, err
	}
	h, err := windows.CreateFile(name, windows.FILE_APPEND_DATA|windows.SYNCHRONIZE,
		windows.FILE_SHARE_READ|windows.FILE_SHARE_WRITE, nil, windows.OPEN_ALWAYS,
		windows.FILE_ATTRIBUTE_NORMAL|windows.FILE_FLAG_OPEN_REPARSE_POINT, 0)
	if err != nil {
		return nil, &os.PathError{Op: "open", Path: path, Err: err}
	}
	var info windows.ByHandleFileInformation
	if err := windows.GetFileInformationByHandle(h, &info); err != nil {
		windows.CloseHandle(h)
		return nil, &os.PathError{Op: "open", Path: path, Err: err}
	}
	kind, _ := windows.GetFileType(h)
	notPlain := windows.FILE_ATTRIBUTE_REPARSE_POINT | windows.FILE_ATTRIBUTE_DIRECTORY
	if kind != windows.FILE_TYPE_DISK || info.FileAttributes&uint32(notPlain) != 0 || info.NumberOfLinks > 1 {
		windows.CloseHandle(h)
		return nil, errors.New("transcript mirror is not a regular file")
	}
	return os.NewFile(uintptr(h), path), nil
}
