//go:build paritytest && windows

package main

import (
	"errors"
	"syscall"
	"unsafe"

	"golang.org/x/sys/windows"
)

const credTypeGeneric = 1

var procCredDeleteW = windows.NewLazySystemDLL("advapi32.dll").NewProc("CredDeleteW")

// deleteKey removes both targets openrouter.GetKeyAt reads on Windows. The app never
// deletes a key, so this is the tool's own code.
func deleteKey(service, account string) error {
	for _, target := range []string{service, account + "@" + service} {
		name, err := windows.UTF16PtrFromString(target)
		if err != nil {
			return err
		}
		r, _, callErr := procCredDeleteW.Call(uintptr(unsafe.Pointer(name)), credTypeGeneric, 0)
		if r == 0 && !errors.Is(callErr, syscall.Errno(windows.ERROR_NOT_FOUND)) {
			return callErr
		}
	}
	return nil
}
