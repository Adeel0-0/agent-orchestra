// Package interrupt catches what ends a program that has started agents: Ctrl+C and, on Linux
// and macOS, a closed terminal (SIGHUP), `kill` (SIGTERM) and Ctrl+\ (SIGQUIT). Agents run in
// process groups of their own there, so these signals don't reach them and the program must
// stop them before it ends. On Windows their Job Object ends them with the program.
package interrupt

import (
	"context"
	"os"
	"os/signal"
)

// waiting is how many signals are kept until they are looked at. A SIGTERM must not be lost
// because of Ctrl+C pressed twice.
const waiting = 16

// Catch delivers those signals from now on, until stop is called. The channel is buffered, and
// the caller may put more in it.
func Catch() (signals chan os.Signal, stop func()) {
	signals = make(chan os.Signal, waiting)
	caught := []os.Signal{os.Interrupt}
	for _, sig := range ending {
		// nohup starts a program with SIGHUP ignored, and it must stay so.
		if !signal.Ignored(sig) {
			caught = append(caught, sig)
		}
	}
	signal.Notify(signals, caught...)
	return signals, func() { signal.Stop(signals) }
}

// Context is cancelled by the first of those signals. From then on a closed output no longer
// ends the program, so that it can stop its agents: Ctrl+C in `orchestra serve | tee log` ends
// tee too.
func Context() (context.Context, context.CancelFunc) {
	ctx, cancel := context.WithCancel(context.Background())
	signals, stop := Catch()
	go func() {
		select {
		case <-signals:
			KeepWriting()
			cancel()
		case <-ctx.Done():
		}
	}()
	return ctx, func() { stop(); cancel() }
}
