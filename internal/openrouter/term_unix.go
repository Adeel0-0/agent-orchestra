//go:build linux || darwin || freebsd || openbsd || netbsd || dragonfly

package openrouter

import (
	"fmt"
	"io"
	"os"
	"os/signal"
	"strings"
	"syscall"

	"golang.org/x/sys/unix"
)

// endPrompt are the signals that cancel the prompt, so that the terminal is always put back.
//
// Ctrl+Z (SIGTSTP) must not stop the program: the shell would show what is typed again, and
// after `fg` the key too. Nor may it be ignored: the terminal then drops what was typed so
// far, and the rest would be saved as the key. SIGCONT means the program was stopped all the
// same, by the SIGSTOP that can't be caught.
var endPrompt = []os.Signal{os.Interrupt, syscall.SIGTERM, syscall.SIGHUP, syscall.SIGQUIT, syscall.SIGTSTP, syscall.SIGCONT,
	// Writing to a reader that is gone, as in `openrouter-key | tee log` after Ctrl+C.
	syscall.SIGPIPE}

// readHiddenLine turns terminal echo off (keeping line editing), reads one line
// and restores the terminal, also when a signal such as Ctrl+C ends it.
//
// What was typed before the prompt was visible, so it is dropped, as Python's getpass does.
// So is what follows the line, such as the rest of a pasted text: the shell would run it.
func readHiddenLine(stdin *os.File, out io.Writer) (string, error) {
	fd := int(stdin.Fd())
	old, err := unix.IoctlGetTermios(fd, ioctlGetTermios)
	if err != nil {
		return "", ErrNotInteractive
	}
	hidden := *old
	hidden.Lflag &^= unix.ECHO
	signals := make(chan os.Signal, 1)
	signal.Notify(signals, endPrompt...)
	defer signal.Stop(signals)
	if err := unix.IoctlSetTermios(fd, ioctlSetTermios, &hidden); err != nil {
		return "", ErrNotInteractive
	}
	defer fmt.Fprint(out, "\n") // after the terminal is back: writing can fail or wait
	defer unix.IoctlSetTermios(fd, ioctlSetTermios, old)
	fmt.Fprint(out, keyPrompt)

	type result struct {
		line string
		err  error
	}
	lines := make(chan result, 1)
	go func() {
		var b strings.Builder
		buf := make([]byte, 1)
		for {
			n, err := stdin.Read(buf)
			if n == 1 {
				if buf[0] == '\n' {
					lines <- result{line: b.String()}
					return
				}
				b.WriteByte(buf[0])
			}
			if err != nil {
				// A terminal that is gone (a closed window, a lost connection) ends the input
				// too. What was typed until then is not the whole key.
				_, gone := unix.IoctlGetTermios(fd, ioctlGetTermios)
				if b.Len() == 0 || gone != nil {
					lines <- result{err: ErrCancelled}
				} else {
					lines <- result{line: b.String()}
				}
				return
			}
		}
	}()
	select {
	case r := <-lines:
		return unlessSignalled(r.line, r.err, signals)
	case <-signals:
		return "", ErrCancelled
	}
}

// dropTyped drops what was typed on the stdin terminal and not read.
func dropTyped(stdin *os.File) {
	fd := int(stdin.Fd())
	if now, err := unix.IoctlGetTermios(fd, ioctlGetTermios); err == nil {
		unix.IoctlSetTermios(fd, ioctlSetTermios, now)
	}
}
