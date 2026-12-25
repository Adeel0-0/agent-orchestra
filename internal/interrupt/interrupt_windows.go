//go:build windows

package interrupt

import "os"

// ending is empty: a closed console ends the program, and the Job Object its agents.
var ending []os.Signal

// KeepWriting does nothing: a write to a closed pipe only fails here.
func KeepWriting() {}

// ExitCode is never needed: only Ctrl+C is caught.
func ExitCode(os.Signal) int { return 1 }
