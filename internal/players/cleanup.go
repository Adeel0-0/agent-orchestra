package players

import (
	"context"
	"errors"
	"fmt"
	"sync"
	"time"

	"github.com/Adeel0-0/agent-orchestra/internal/proctree"
)

// SendStopTimeout is how long a cancelled Send may take to return. It is longer than
// the limits a player's own cleanup can add up to, so a player normally reports its
// own, more exact error first.
const SendStopTimeout = 45 * time.Second

// ErrSendStuck means Send did not return after it was cancelled, so its processes may
// still be running.
var ErrSendStuck = fmt.Errorf("%w: the agent did not stop after it was cancelled", proctree.ErrUnconfirmed)

// AwaitSend waits for the result of a Send running on another goroutine. Once ctx is
// cancelled, Send has limit to return; after that the result is ErrSendStuck, and the
// caller must treat the turn's cleanup as failed.
func AwaitSend(ctx context.Context, done <-chan error, limit time.Duration) error {
	select {
	case err := <-done:
		return err
	case <-ctx.Done():
	}
	timer := time.NewTimer(limit)
	defer timer.Stop()
	select {
	case err := <-done:
		return err
	case <-timer.C:
		return ErrSendStuck
	}
}

// cleanupState keeps a player's first cleanup failure.
type cleanupState struct {
	mu  sync.Mutex
	err error
}

// recordStart keeps the error of a failed start only if something may still be
// running. After any other start error (such as a missing CLI), nothing is.
func (c *cleanupState) recordStart(err error) {
	if errors.Is(err, proctree.ErrUnconfirmed) {
		c.recordStop(err)
	}
}

// recordStop keeps the result of stopping a process. Every error counts as a failure.
func (c *cleanupState) recordStop(err error) {
	if err == nil {
		return
	}
	c.mu.Lock()
	defer c.mu.Unlock()
	if c.err == nil {
		c.err = err
	}
}

func (c *cleanupState) get() error {
	c.mu.Lock()
	defer c.mu.Unlock()
	return c.err
}
