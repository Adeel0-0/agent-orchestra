package openrouter

import (
	"errors"
	"fmt"
	"io"
	"os"
	"os/signal"
	"time"
)

var (
	// ErrNotInteractive: stdin is not a terminal that can hide input (exit 2).
	ErrNotInteractive = errors.New("Run orchestra openrouter-key in an interactive terminal; the key is entered hidden.")
	// ErrCancelled: Ctrl+C or end of input at the prompt (exit 130).
	ErrCancelled = errors.New("Key setup cancelled.")
)

// keyPrompt is the hidden-input prompt text.
const keyPrompt = "OpenRouter API key (hidden): "

// lateSignal is how long a typed line waits for a signal that came before it but is noticed
// later. The terminal dropped what was typed before such a signal, so the line is only the
// rest of the key: Ctrl+C in the middle of a pasted text, or a signal just before Enter.
const lateSignal = 25 * time.Millisecond

// unlessSignalled is the typed line, or ErrCancelled if a signal belongs before it.
func unlessSignalled(line string, err error, signals chan os.Signal) (string, error) {
	select {
	case <-signals:
		return "", ErrCancelled
	case <-time.After(lateSignal):
	}
	signal.Stop(signals) // hands over what was already received, if this process was held up
	select {
	case <-signals:
		return "", ErrCancelled
	default:
		return line, err
	}
}

// readHidden reads one line from a terminal with echo off. Replaced in tests.
var readHidden = readHiddenLine

// SaveKeyInteractive implements `orchestra openrouter-key`: it prompts on out,
// reads the key from the stdin terminal without echo and saves it in the OS
// keyring, printing a confirmation. It returns ErrNotInteractive (exit 2),
// ErrCancelled (exit 130) or a *CredentialError (exit 2); the key is never
// printed or returned.
func SaveKeyInteractive(stdin *os.File, out io.Writer) error {
	value, err := readHidden(stdin, out)
	if err != nil {
		return err
	}
	err = SetKey(value)
	// The keyring may have taken its time (a locked one asks the user). A key pasted again
	// meanwhile must not reach the shell.
	if stdin != nil {
		dropTyped(stdin)
	}
	if err != nil {
		return err
	}
	fmt.Fprintln(out, "OpenRouter key saved in the OS keyring.")
	return nil
}
