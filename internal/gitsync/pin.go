package gitsync

import (
	"os"
	"strconv"
	"strings"

	"github.com/Adeel0-0/agent-orchestra/internal/model"
)

// Pin names a remote for one fetch.
//
// Git reads the settings again for every command, so an address that was just checked could
// be another one by the time git fetches. Route.FetchFrom therefore describes the checked
// remote under a new name, in the environment of that command only. Not for a push: hooks
// and Git LFS depend on the remote's name (see PushGuard).
type Pin struct {
	Remote string
	Env    map[string]string // "" for a remote as the project's settings have it
}

// newPin describes the remote that was read: fetch are the addresses git printed, one per
// line, with all rewriting rules (url.<base>.insteadOf) applied; config is what
// `git config --list -z --show-scope` printed. It is nil for a remote that is not in the
// settings but in a file of an old kind (.git/remotes), which would lose the rest of it.
//
// The addresses are given as one-time words that stand for them. Git rewrites an address
// once, so no other rule, not even one for the whole address, can change it again.
func newPin(remote, fetch, config string) *Pin {
	pin := &Pin{Remote: "orchestra-" + model.RandomHex(8), Env: map[string]string{}}
	// After what this program's own environment already gives git.
	count, _ := strconv.Atoi(os.Getenv("GIT_CONFIG_COUNT"))
	count = max(count, 0)
	set := func(name, value string) {
		n := strconv.Itoa(count)
		pin.Env["GIT_CONFIG_KEY_"+n], pin.Env["GIT_CONFIG_VALUE_"+n] = name, value
		count++
	}
	prefix := "remote." + pin.Remote + "."
	for i, address := range lines(fetch) {
		word := pin.Remote + "-" + strconv.Itoa(i) + ":"
		set(prefix+"url", word)
		set("url."+address+".insteadOf", word)
	}
	inSettings := false
	fields := strings.Split(config, "\x00")
	for i := 0; i+1 < len(fields); i += 2 {
		name, value, hasValue := strings.Cut(fields[i+1], "\n")
		key, ours := strings.CutPrefix(name, "remote."+remote+".")
		inSettings = inSettings || ours && key == "url"
		if !ours || key == "url" || key == "pushurl" {
			continue
		}
		if !hasValue {
			value = "true" // a name alone, which means that
		}
		set(prefix+key, value)
	}
	if !inSettings {
		return nil
	}
	set(prefix+"followRemoteHEAD", "never") // or a fetch may note the new name's HEAD
	pin.Env["GIT_CONFIG_COUNT"] = strconv.Itoa(count)
	return pin
}

// FetchFrom is the remote as this route describes it, for the fetch the route was checked
// for; just its name if that is all there is.
func (r Route) FetchFrom(remote string) Pin {
	if r.pin == nil {
		return Pin{Remote: remote}
	}
	return *r.pin
}

// lines splits what git printed, one address per line.
func lines(out string) []string {
	return strings.Split(strings.TrimRight(strings.ReplaceAll(out, "\r\n", "\n"), "\n"), "\n")
}
