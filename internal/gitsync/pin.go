package gitsync

import (
	"os"
	"strconv"
	"strings"

	"github.com/Adeel0-0/agent-orchestra/internal/model"
)

// Pin names a remote for one git command.
//
// Git reads the settings again for every command, so an address that was just checked could
// be another one by the time git pushes. Route.Pin therefore describes the checked remote
// under a new name, in the environment of that command only.
type Pin struct {
	Remote string
	Env    map[string]string // "" for a remote as the project's settings have it
}

// newPin describes the remote that was read: fetch and push are the addresses git printed,
// one per line, with all rewriting rules (url.<base>.insteadOf) applied; config is what
// `git config --list -z --show-scope` printed.
//
// The addresses are given as one-time words that stand for them. Git rewrites an address
// once, so no other rule, not even one for the whole address, can change it again.
func newPin(remote, fetch, push, config string) *Pin {
	pin := &Pin{Remote: "orchestra-" + model.RandomHex(8), Env: map[string]string{}}
	// After what this program's own environment already gives git.
	count, _ := strconv.Atoi(os.Getenv("GIT_CONFIG_COUNT"))
	count = max(count, 0)
	words := 0
	set := func(name, value string) {
		n := strconv.Itoa(count)
		pin.Env["GIT_CONFIG_KEY_"+n], pin.Env["GIT_CONFIG_VALUE_"+n] = name, value
		count++
	}
	prefix := "remote." + pin.Remote + "."
	addresses := func(key, printed string) {
		for _, address := range lines(printed) {
			word := pin.Remote + "-" + strconv.Itoa(words) + ":"
			words++
			set(prefix+key, word)
			set("url."+address+".insteadOf", word)
		}
	}
	addresses("url", fetch)
	addresses("pushurl", push)
	fields := strings.Split(config, "\x00")
	for i := 0; i+1 < len(fields); i += 2 {
		name, value, hasValue := strings.Cut(fields[i+1], "\n")
		key, ours := strings.CutPrefix(name, "remote."+remote+".")
		if !ours || key == "url" || key == "pushurl" {
			continue
		}
		if !hasValue {
			value = "true" // a name alone, which means that
		}
		set(prefix+key, value)
	}
	set(prefix+"followRemoteHEAD", "never") // or a fetch may note the new name's HEAD
	pin.Env["GIT_CONFIG_COUNT"] = strconv.Itoa(count)
	return pin
}

// Pin is the remote exactly as this route describes it, for the push or fetch the route was
// checked for. It is empty if the route was not read from a repository.
func (r Route) Pin() Pin {
	if r.pin == nil {
		return Pin{}
	}
	return *r.pin
}

// lines splits what git printed, one address per line.
func lines(out string) []string {
	return strings.Split(strings.TrimRight(strings.ReplaceAll(out, "\r\n", "\n"), "\n"), "\n")
}
