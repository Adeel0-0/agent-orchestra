package gitsync

import (
	"crypto/sha256"
	"encoding/hex"
	"errors"
	"fmt"
	"regexp"
	"slices"
	"sort"
	"strconv"
	"strings"
)

// Route is where git reaches a remote, and how.
//
// All worktrees of a project share its Git settings, so an agent can change a remote from
// any of them. Comparing the route with an earlier one tells whether a push still goes
// where the user meant it to.
type Route struct {
	Fetch string `json:"fetch"` // one address per line, see CleanAddress
	Push  string `json:"push"`  // "" if there is no such remote
	// PullRequests is where the GitHub CLI opens a pull request for a branch pushed here.
	// The caller fills it in; "" if it does not matter to them.
	PullRequests string `json:"pull_requests,omitempty"`
	// Settings are the other settings that can send a push elsewhere (see steers), by
	// name. Values can hold credentials, so only a hash of them is kept.
	Settings map[string]string `json:"settings,omitempty"`

	// How to use exactly this route; never stored or shown.
	pin    *Pin     // for a fetch, see FetchFrom
	pushTo []string // the push addresses as git has them, see PushGuard
	// receivePack is remote.<name>.receivepack, "" if it is not set.
	receivePack string
}

// ErrNoRemote is ReadRoute's error when git knows no such remote.
var ErrNoRemote = errors.New("no such remote")

// ReadRoute reads the route to a remote. git runs one git command in the project.
func ReadRoute(git func(args ...string) (string, error), remote string) (Route, error) {
	push, err := git("remote", "get-url", "--push", "--all", "--end-of-options", remote)
	if err != nil {
		return Route{}, fmt.Errorf("%w: %v", ErrNoRemote, err)
	}
	fetch, err := git("remote", "get-url", "--all", "--end-of-options", remote)
	if err != nil {
		return Route{}, err
	}
	list, err := git("config", "--list", "-z", "--show-scope")
	if err != nil {
		return Route{}, err
	}
	values, receivePack := map[string]string{}, ""
	fields := strings.Split(list, "\x00") // scope, setting, scope, setting, ...
	for i := 0; i+1 < len(fields); i += 2 {
		if value, ok := strings.CutPrefix(fields[i+1], "remote."+remote+".receivepack\n"); ok {
			receivePack = value // the last one counts
		}
		// The system's settings are not an agent's to change, and "command" is what
		// Orchestra passes with -c.
		if fields[i] == "system" || fields[i] == "command" {
			continue
		}
		if name, value, _ := strings.Cut(fields[i+1], "\n"); steers(name, value, remote) {
			// By the name that is shown, with all that is not shown in the value.
			values[CleanName(name)] += fields[i+1] + "\x00"
		}
	}
	r := Route{Fetch: cleanAddresses(fetch), Push: cleanAddresses(push), Settings: map[string]string{},
		pin: newPin(remote, fetch, list), pushTo: lines(push), receivePack: receivePack}
	for name, all := range values {
		r.Settings[name] = shortHash(all)
	}
	return r, nil
}

func shortHash(s string) string {
	sum := sha256.Sum256([]byte(s))
	return hex.EncodeToString(sum[:8])
}

// Route reads the route to a remote of this repository.
func (e *Engine) Route(remote string) (Route, error) {
	return ReadRoute(func(args ...string) (string, error) {
		res := e.run(args...)
		if !res.Success {
			return "", errors.New(HideCredentials(strings.TrimSpace(res.Stderr)))
		}
		return res.Stdout, nil
	}, remote)
}

// steers reports whether a setting, besides the addresses, can change which server or
// repository git ends up at, or what it runs to get there.
func steers(name, value, remote string) bool {
	if key, ok := strings.CutPrefix(name, "remote."+remote+"."); ok {
		switch key {
		case "url", "pushurl", "gh-resolved":
			return false // compared as addresses
		case "prune", "prunetags", "tagopt", "promisor", "partialclonefilter", "followremotehead", "glab-resolved":
			return false // no part of the way
		case "fetch":
			return value != "+refs/heads/*:refs/remotes/"+remote+"/*" // what `git remote add` writes
		}
		return true
	}
	switch name {
	case "core.sshcommand", "core.gitproxy", "core.askpass":
		return true
	case "push.recursesubmodules": // "only" leaves the branch out, and git reports success
		return true
	case "lfs.url", "lfs.pushurl": // where a pre-push hook sends large files
		return true
	}
	key := name[strings.LastIndex(name, ".")+1:]
	if strings.HasPrefix(name, "credential.") {
		return key == "helper" // git hands it the password that worked
	}
	if !strings.HasPrefix(name, "http.") {
		return false
	}
	switch key {
	case "proxy", "sslverify", "sslcainfo", "sslcapath", "curloptresolve", "followredirects":
		return true
	}
	return false
}

// Changes says how the route differs from an earlier one, "" if it does not.
func (r Route) Changes(before Route) string {
	var parts []string
	moved := func(what, now, was string) {
		if now != was {
			parts = append(parts, what+" "+Places(newFirst(now, was))+" instead of "+Places(was))
		}
	}
	moved("pushes to", r.Push, before.Push)
	// The other two are normally the same address, and then move with it.
	if r.Fetch != r.Push || before.Fetch != before.Push {
		moved("fetches from", r.Fetch, before.Fetch)
	}
	if r.PullRequests != r.Push || before.PullRequests != before.Push {
		moved("opens pull requests in", r.PullRequests, before.PullRequests)
	}
	names := r.changedSettings(before)
	if len(names) == 0 {
		return joinAnd(parts)
	}
	if len(parts) == 0 {
		parts = append(parts, "reaches "+Places(r.Push))
	}
	return joinAnd(parts) + " with changed Git settings (" + List(names) + ")"
}

// Details says what decides where a push ends up besides its address, "" if nothing does:
// for someone who has no earlier route to compare this one with.
func (r Route) Details() string {
	var parts []string
	if r.Fetch != r.Push {
		parts = append(parts, "fetches from "+Places(r.Fetch))
	}
	if r.PullRequests != "" && r.PullRequests != r.Push {
		parts = append(parts, "opens pull requests in "+Places(r.PullRequests))
	}
	if names := r.changedSettings(Route{}); len(names) > 0 {
		parts = append(parts, "uses Git settings that can change the way there ("+List(names)+")")
	}
	return joinAnd(parts)
}

func joinAnd(parts []string) string {
	if len(parts) < 2 {
		return strings.Join(parts, "")
	}
	last := len(parts) - 1
	return strings.Join(parts[:last], ", ") + " and " + parts[last]
}

// Key identifies the route and what changed since before, so that someone can agree to
// exactly that and to nothing that changes later. It is the push address if that is all.
func (r Route) Key(before Route) string {
	parts := []string{r.Push}
	if r.Fetch != r.Push {
		parts = append(parts, "fetch "+r.Fetch)
	}
	if r.PullRequests != "" && r.PullRequests != r.Push {
		parts = append(parts, "pull requests "+r.PullRequests)
	}
	for _, name := range r.changedSettings(before) {
		parts = append(parts, name+" "+r.Settings[name])
	}
	// Every part but the first contains a space. A hash after a hidden address does not, so
	// it cannot be taken for one.
	return strings.Join(parts, "\x00")
}

// changedSettings names the settings that differ. Without a remote they lead nowhere.
func (r Route) changedSettings(before Route) []string {
	if r.Push == "" {
		return nil
	}
	var names []string
	for name, value := range r.Settings {
		if before.Settings[name] != value {
			names = append(names, name)
		}
	}
	for name := range before.Settings {
		if _, kept := r.Settings[name]; !kept {
			names = append(names, name)
		}
	}
	sort.Strings(names)
	return names
}

var (
	anyUserinfo = regexp.MustCompile(`([a-zA-Z][a-zA-Z0-9+.-]*://)[^/\s]+@`)
	anyQuery    = regexp.MustCompile(`([a-zA-Z][a-zA-Z0-9+.-]*://[^\s?'"]*\?)[^\s'"]+`)

	// The usual forms of an address that names a server. Git, curl, ssh and gh each read
	// any other form in their own way, so nobody can say which server it leads to.
	server     = `([a-zA-Z0-9._*-]{1,100}|\[[0-9a-fA-F:.]{2,45}\])`
	urlForm    = regexp.MustCompile(`^([a-zA-Z][a-zA-Z0-9+.-]*)://(?:([^/?#\\\s]*)@)?` + server + `(:[0-9]{1,5})?(/.*)?$`)
	scpForm    = regexp.MustCompile(`^(?:[a-zA-Z0-9._+-]{1,64}@)?` + server + `:`)
	scheme     = regexp.MustCompile(`^([a-zA-Z][a-zA-Z0-9+.-]*)://`)
	drivePath  = regexp.MustCompile(`^[a-zA-Z]:[\\/]`)                 // C:\x is no server
	helper     = regexp.MustCompile(`^([a-zA-Z0-9][a-zA-Z0-9+.-]*)::`) // git runs git-remote-<helper>
	plainUser  = regexp.MustCompile(`^[a-zA-Z0-9._+-]{1,64}(:|$)`)
	webSchemes = []string{"http", "https", "ftp", "ftps"}
)

// HideCredentials removes what can be a credential from every URL in a message: the user
// name and password, and a query. It would rather remove too much; an address to compare
// needs CleanAddress.
func HideCredentials(message string) string {
	return anyQuery.ReplaceAllString(anyUserinfo.ReplaceAllString(message, "$1"), "$1...")
}

// CleanName removes credentials from the address that a setting's name can contain, as in
// http.<address>.proxy.
func CleanName(name string) string {
	first, last := strings.Index(name, "."), strings.LastIndex(name, ".")
	if first >= last || !strings.Contains(name, "://") {
		return name
	}
	address, _, _ := strings.Cut(CleanAddress(name[first+1:last]), "\x00")
	return name[:first+1] + address + name[last:]
}

func cleanAddresses(out string) string {
	all := lines(out)
	for i, line := range all {
		all[i] = CleanAddress(line)
	}
	return strings.Join(all, "\n")
}

// CleanAddress makes an address fit to store, compare and show, without credentials.
//
// The user name and password of a web address are left out: they don't change where it
// leads. The password of any other address and a query are left out too, and an address
// in an unusual form is not repeated at all, because it could pass for one that it only
// mentions. After those follow a zero byte, which no address contains, and a hash of the
// whole address, so that two places never look the same.
func CleanAddress(address string) string {
	hide := func(text string) string { return text + "\x00" + shortHash(address) }
	unusual := func(kind string) string {
		return hide("an unusual " + strings.ToLower(kind[:min(len(kind), 30)]) + " address")
	}
	if m := helper.FindStringSubmatch(address); m != nil {
		return unusual(m[1])
	}
	m := scheme.FindStringSubmatch(address)
	if m == nil {
		// [user@]server:path, or a path if a slash comes before any colon.
		colon, slash := strings.Index(address, ":"), strings.Index(address, "/")
		if colon < 0 || slash >= 0 && slash < colon || drivePath.MatchString(address) {
			return address
		}
		// An "@" after the server is a mistyped URL, perhaps with its password.
		if !scpForm.MatchString(address) || strings.Contains(address[colon:], "@") {
			return unusual("ssh")
		}
		return address
	}
	if strings.EqualFold(m[1], "file") {
		return address
	}
	parts := urlForm.FindStringSubmatch(address)
	if parts == nil {
		return unusual(m[1])
	}
	user, place := parts[2], parts[3]+parts[4]+parts[5]
	if slices.Contains(webSchemes, strings.ToLower(m[1])) {
		if i := strings.IndexAny(place, "?#"); i >= 0 {
			return hide(m[1] + "://" + place[:i+1] + "...")
		}
		return m[1] + "://" + place
	}
	if user == "" {
		return address
	}
	// Git decodes "%2F" to "/" first, and then the server ends there.
	if strings.ContainsAny(user, "@%") || !plainUser.MatchString(user) {
		return unusual(m[1])
	}
	if name, _, password := strings.Cut(user, ":"); password {
		return hide(m[1] + "://" + name + "@" + place)
	}
	return address
}

const (
	maxShown  = 320 // characters of one address or name
	maxListed = 20
)

// Places names the addresses in one field of a Route for a sentence.
func Places(addresses string) string {
	if addresses == "" {
		return "nowhere"
	}
	return List(strings.Split(addresses, "\n"))
}

// newFirst puts the addresses that are not in was first, where a long list still shows them.
func newFirst(now, was string) string {
	known := strings.Split(was, "\n")
	var added, kept []string
	for _, address := range strings.Split(now, "\n") {
		if slices.Contains(known, address) {
			kept = append(kept, address)
		} else {
			added = append(added, address)
		}
	}
	return strings.Join(append(added, kept...), "\n")
}

// List joins addresses or names for a sentence, each as shown makes it.
func List(items []string) string {
	more := ""
	if extra := len(items) - maxListed; extra > 0 {
		items, more = items[:maxListed], fmt.Sprintf(" and %d more", extra)
	}
	texts := make([]string, len(items))
	for i, item := range items {
		texts[i] = shown(item)
	}
	return strings.Join(texts, ", ") + more
}

// shown makes one address or name safe to read: characters that are invisible, reorder
// the text or look like others are spelled out, a very long text loses its middle but
// never its server (see urlForm), and it says if CleanAddress left something out.
func shown(s string) string {
	s, hash, hidden := strings.Cut(s, "\x00")
	var b strings.Builder
	for _, r := range s {
		if r < ' ' || r > '~' {
			fmt.Fprintf(&b, "\\u%04x", r)
		} else {
			b.WriteRune(r)
		}
	}
	text := b.String()
	if strings.TrimSpace(text) != text {
		text = strconv.Quote(text) // or nobody sees the space
	}
	if len(text) > maxShown {
		text = text[:maxShown*3/4] + " ... " + text[len(text)-maxShown/5:]
	}
	if hidden {
		text += " (part hidden, see git remote -v: " + hash + ")"
	}
	return text
}
