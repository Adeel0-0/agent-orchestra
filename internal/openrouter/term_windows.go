//go:build windows

package openrouter

import (
	"fmt"
	"io"
	"os"
	"os/signal"
	"unicode/utf16"

	"golang.org/x/sys/windows"
)

var flushConsoleInput = windows.NewLazySystemDLL("kernel32.dll").NewProc("FlushConsoleInputBuffer")

// dropTyped drops what was typed on the stdin console and not read. If that fails, nothing
// else can be done.
func dropTyped(stdin *os.File) { flushConsoleInput.Call(stdin.Fd()) }

// readHiddenLine reads a console line one character at a time with echo, line
// editing and Ctrl+C processing off, like Python's getpass on Windows: Enter
// ends, Backspace deletes, Ctrl+C and Ctrl+Z cancel, and so does Ctrl+Break. A redirected stdin
// (pipe, file, or a mintty pty) is refused rather than read with echo.
//
// What was typed before the prompt was visible, so it is dropped. So is what follows the
// line, such as the rest of a pasted text: the shell would run it.
func readHiddenLine(stdin *os.File, out io.Writer) (string, error) {
	h := windows.Handle(stdin.Fd())
	var mode uint32
	if err := windows.GetConsoleMode(h, &mode); err != nil {
		return "", ErrNotInteractive
	}
	// Ctrl+Break is not a character: without this it would end the program at once and
	// leave the console without echo.
	breaks := make(chan os.Signal, 1)
	signal.Notify(breaks, os.Interrupt)
	defer signal.Stop(breaks)
	raw := mode &^ (windows.ENABLE_ECHO_INPUT | windows.ENABLE_LINE_INPUT | windows.ENABLE_PROCESSED_INPUT)
	if err := windows.SetConsoleMode(h, raw); err != nil {
		return "", ErrNotInteractive
	}
	defer fmt.Fprint(out, "\r\n") // after the console is back: writing can fail or wait
	defer windows.SetConsoleMode(h, mode)
	dropTyped(stdin)
	defer dropTyped(stdin)
	fmt.Fprint(out, keyPrompt)

	type result struct {
		line string
		err  error
	}
	lines := make(chan result, 1)
	go func() {
		line, err := readConsoleLine(h)
		lines <- result{line, err}
	}()
	select {
	case r := <-lines:
		return unlessSignalled(r.line, r.err, breaks)
	case <-breaks:
		return "", ErrCancelled
	}
}

func readConsoleLine(h windows.Handle) (string, error) {
	var units []uint16
	for {
		var buf [1]uint16
		var n uint32
		if err := windows.ReadConsole(h, &buf[0], 1, &n, nil); err != nil {
			return "", ErrCancelled
		}
		if n == 0 {
			continue
		}
		switch c := buf[0]; c {
		case '\r', '\n':
			return string(utf16.Decode(units)), nil
		case 3, 26: // Ctrl+C, and Ctrl+Z, which is no part of a key
			return "", ErrCancelled
		case '\b':
			if len(units) > 0 {
				units = units[:len(units)-1]
				if len(units) > 0 && units[len(units)-1] >= 0xD800 && units[len(units)-1] <= 0xDBFF {
					units = units[:len(units)-1]
				}
			}
		default:
			units = append(units, c)
		}
	}
}
