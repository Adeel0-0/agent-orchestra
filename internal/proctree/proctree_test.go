package proctree

import (
	"errors"
	"testing"
	"time"
)

func TestConfirmRetriesUntilTheTreeIsGone(t *testing.T) {
	calls := 0
	err := confirm(5*time.Second, func() (bool, error) {
		calls++
		return calls == 3, errors.New("temporary")
	})
	if err != nil || calls != 3 {
		t.Fatalf("err = %v after %d calls", err, calls)
	}
}

func TestConfirmGivesUpAndKeepsTheCause(t *testing.T) {
	cause := errors.New("access denied")
	err := confirm(30*time.Millisecond, func() (bool, error) { return false, cause })
	if !errors.Is(err, ErrUnconfirmed) || !errors.Is(err, cause) {
		t.Fatalf("err = %v", err)
	}
	if err := confirm(0, func() (bool, error) { return false, nil }); !errors.Is(err, ErrUnconfirmed) {
		t.Fatalf("err without a cause = %v", err)
	}
}

func TestReapIsBoundedAndIgnoresTheExitError(t *testing.T) {
	if err := Reap(func() error { return errors.New("exit status 1") }, 5*time.Second); err != nil {
		t.Fatalf("a failed exit is still an exit: %v", err)
	}
	block := make(chan struct{})
	defer close(block)
	if err := Reap(func() error { <-block; return nil }, 30*time.Millisecond); !errors.Is(err, ErrUnconfirmed) {
		t.Fatalf("err = %v", err)
	}
}
