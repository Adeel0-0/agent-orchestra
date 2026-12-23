package app

import (
	"encoding/json"
	"errors"
	"fmt"
	"io/fs"
	"log"
	"os"
	"path/filepath"
	"slices"
	"sort"
	"strings"

	"github.com/Adeel0-0/agent-orchestra/internal/bus"
	"github.com/Adeel0-0/agent-orchestra/internal/config"
	"github.com/Adeel0-0/agent-orchestra/internal/gitsync"
	"github.com/Adeel0-0/agent-orchestra/internal/players"
)

// Git settings that worktrees share.
//
// A worktree has its own files and branch but its project's settings: what an agent
// changes with `git remote set-url` or `git config` in a session is changed for the user
// and every other session too, and stays changed after the session is gone. So Orchestra
//   - remembers where a project pushes and opens pull requests before the first of its
//     sessions can change that, and goes somewhere else only after the user agreed to it;
//   - says after each turn which of the shared settings changed.

const (
	// pushAddressFile, in the data folder, holds the route to each project's remote, by
	// project id.
	pushAddressFile = "push-addresses.json"
	maxSettingNames = 100 // changed settings recorded with one notice
)

// projectRoute reads where the project's configured remote is, how git gets there and
// where a pull request opens.
func projectRoute(project, remote string) (gitsync.Route, error) {
	git := settingsGit(project)
	route, err := gitsync.ReadRoute(git, remote)
	if err != nil {
		return gitsync.Route{}, err
	}
	if route.PullRequests, err = pullRequestTarget(git, remote); err != nil {
		return gitsync.Route{}, err
	}
	return route, nil
}

// settingsGit runs git in the project to read settings. Output that was cut off is an
// error: the setting that matters may be in the part that is missing.
func settingsGit(project string) func(args ...string) (string, error) {
	return func(args ...string) (string, error) {
		out, err := gitRun(project, gitTimeout, args...)
		if err == nil && len(out) > gitOutputLimit {
			return "", errors.New("the project's Git settings are too long to read")
		}
		return out, err
	}
}

// pullRequestTarget is where `gh pr create` opens a pull request for a branch pushed to
// remote. When it cannot ask, gh takes the remote marked gh-resolved, else upstream,
// github or origin, in that order, else the first one (context/context.go in cli/cli).
// It passes over servers it has no login for, which Orchestra does not know, so this names
// every remote that comes before the pushed one.
func pullRequestTarget(git func(args ...string) (string, error), remote string) (string, error) {
	list, err := git("remote", "-v")
	if err != nil {
		return "", err
	}
	settings, err := git("config", "--list", "-z")
	if err != nil {
		return "", err
	}
	type target struct{ name, address string }
	var remotes []target
	for _, line := range strings.Split(list, "\n") {
		name, rest, _ := strings.Cut(line, "\t")
		if i := strings.LastIndex(rest, " (fetch)"); i >= 0 {
			remotes = append(remotes, target{name, gitsync.CleanAddress(rest[:i])})
		}
	}
	rank := func(name string) int {
		return slices.Index([]string{"origin", "github", "upstream"}, strings.ToLower(name))
	}
	sort.SliceStable(remotes, func(i, j int) bool { return rank(remotes[i].name) > rank(remotes[j].name) })

	resolved := map[string]string{}
	for _, entry := range strings.Split(settings, "\x00") {
		name, value, _ := strings.Cut(entry, "\n")
		if key, ok := strings.CutSuffix(name, ".gh-resolved"); ok {
			resolved[strings.TrimPrefix(key, "remote.")] = value
		}
	}
	for _, r := range remotes {
		if repository := resolved[r.name]; repository == "base" {
			return r.address, nil
		} else if repository != "" {
			return repository + " through " + r.address, nil
		}
	}
	var preferred []string
	for _, r := range remotes {
		if r.name == remote {
			if len(preferred) == 0 {
				return r.address, nil
			}
			break
		}
		preferred = append(preferred, r.address)
	}
	return strings.Join(preferred, "\n"), nil
}

// rememberRoute records where the project pushes, before the first of its sessions can
// change that. Nothing already recorded is replaced: only the user does that, by agreeing
// to another address (checkRoute). Nor is anything recorded when an earlier session may
// have changed the address unseen; then the user is asked at the next push.
func (m *Manager) rememberRoute(pid string) {
	m.routesMu.Lock()
	defer m.routesMu.Unlock()
	routes, err := m.knownRoutes()
	if err != nil {
		log.Printf("orchestra app: reading where projects push: %v", err)
		return
	}
	if _, known := routes[pid]; known {
		return
	}
	started, err := m.store.ProjectStarted(pid)
	if err != nil {
		log.Printf("orchestra app: remembering where project %s pushes: %v", pid, err)
		return
	}
	if started {
		return
	}
	project, err := m.store.Project(pid)
	if err != nil {
		log.Printf("orchestra app: remembering where project %s pushes: %v", pid, err)
		return
	}
	cfg, _ := config.Load(project.Path)
	// Without a remote the route is empty, so its first address is asked about.
	routes[pid], _ = projectRoute(project.Path, remoteName(cfg))
	m.saveRoutes(routes)
}

// checkRoute allows a push if nothing about the way there changed since the route was
// recorded, or if the user agreed to exactly this change (ConfirmError.Confirm), which is
// then recorded. Otherwise it returns the question to ask.
func (m *Manager) checkRoute(pid string, route gitsync.Route, agreed any) error {
	m.routesMu.Lock()
	defer m.routesMu.Unlock()
	routes, err := m.knownRoutes()
	if err != nil {
		log.Printf("orchestra app: reading where projects push: %v", err)
		routes = map[string]gitsync.Route{} // ask again
	}
	before := routes[pid]
	changes := route.Changes(before)
	if changes == "" {
		return nil
	}
	key := route.Key(before)
	if agreed == key {
		routes[pid] = route
		m.saveRoutes(routes)
		return nil
	}
	msg := "This project now " + changes + ". A session can change this, because all worktrees share " +
		"the project's Git settings. Go ahead only if you expected it."
	if before.Push == "" {
		msg = "Orchestra has not pushed this project to " + gitsync.Places(route.Push) + " before."
		if details := route.Details(); details != "" {
			msg += " The project also " + details + "."
		}
		msg += " Go ahead only if you expected this."
	}
	return &ConfirmError{Msg: msg, Confirm: key}
}

// knownRoutes reads the recorded routes. An error means the record is damaged or cannot
// be read, which is not the same as knowing nothing: see rememberRoute.
func (m *Manager) knownRoutes() (map[string]gitsync.Route, error) {
	data, err := os.ReadFile(filepath.Join(m.store.Root(), pushAddressFile))
	if errors.Is(err, fs.ErrNotExist) {
		return map[string]gitsync.Route{}, nil
	}
	if err != nil {
		return nil, err
	}
	routes := map[string]gitsync.Route{}
	if err := json.Unmarshal(data, &routes); err != nil {
		return nil, fmt.Errorf("%s: %w", pushAddressFile, err)
	}
	if routes == nil {
		return nil, errors.New(pushAddressFile + " holds no routes")
	}
	return routes, nil
}

// saveRoutes writes the record. If that fails the user is asked again next time, which is
// safe, so it only logs.
func (m *Manager) saveRoutes(routes map[string]gitsync.Route) {
	path := filepath.Join(m.store.Root(), pushAddressFile)
	data, err := json.MarshalIndent(routes, "", "  ")
	if err == nil {
		err = os.WriteFile(path+".tmp", data, 0o600)
	}
	if err == nil {
		err = bus.RetrySharing(func() error { return os.Rename(path+".tmp", path) })
	}
	if err != nil {
		log.Printf("orchestra app: remembering where projects push: %v", err)
	}
}

// watchGitSettings reads the settings an isolated session shares with its project. The
// returned function, called when the turn is over, publishes a notice if some changed.
func (m *Manager) watchGitSettings(sid string) func() {
	nothing := func() {}
	session, err := m.store.Session(sid)
	if err != nil || session.Worktree == nil || *session.Worktree == "" {
		return nothing
	}
	project, err := m.store.Project(session.ProjectID)
	if err != nil {
		return nothing
	}
	before, err := sharedSettings(project.Path)
	if err != nil {
		log.Printf("orchestra app: reading the Git settings of %s: %v", project.Path, err)
		return nothing
	}
	return func() {
		after, err := sharedSettings(project.Path)
		if err != nil {
			m.publishQuiet(sid, map[string]any{"type": players.Notice, "git_settings": []string{},
				"message": "The project's Git settings can no longer be read after this turn: " + err.Error()})
			return
		}
		names := changedSettings(before, after)
		if len(names) == 0 {
			return
		}
		m.publishQuiet(sid, map[string]any{"type": players.Notice, "git_settings": names[:min(len(names), maxSettingNames)],
			"message": "Git settings that the whole project uses changed during this turn: " +
				gitsync.List(names) + ". They stay changed after the session ends."})
	}
}

// sharedSettings reads the project's own settings (.git/config and the files it includes),
// every value of each name.
func sharedSettings(project string) (map[string]string, error) {
	out, err := settingsGit(project)("config", "--local", "--includes", "--list", "-z")
	if err != nil {
		return nil, err
	}
	settings := map[string]string{}
	for _, entry := range strings.Split(strings.TrimSuffix(out, "\x00"), "\x00") {
		name, value, _ := strings.Cut(entry, "\n")
		settings[name] += value + "\x00"
	}
	return settings, nil
}

// changedSettings names what differs. Only names are reported, never values: they can
// hold credentials, and so can the URLs inside some names.
func changedSettings(before, after map[string]string) []string {
	var names []string
	add := func(name string) {
		if before[name] != after[name] && !routineSetting(name, before, after) {
			names = append(names, gitsync.CleanName(name))
		}
	}
	for name := range after {
		add(name)
	}
	for name := range before {
		if _, kept := after[name]; !kept {
			add(name)
		}
	}
	sort.Strings(names)
	return names
}

// routineSetting reports what git and editors note down when someone starts or stops
// working on a branch: which branch it follows, on a remote the project already had, and
// notes that git itself does not use.
func routineSetting(name string, before, after map[string]string) bool {
	last := strings.LastIndex(name, ".")
	if !strings.HasPrefix(name, "branch.") || last < len("branch.") {
		return false // not a setting of one branch
	}
	switch name[last+1:] {
	case "mergeoptions", "rebase":
		return false // they change what merging or pulling does
	case "merge", "remote", "pushremote":
		value := strings.TrimSuffix(after[name], "\x00")
		if value == "" {
			return true // the branch is gone
		}
		_, known := before["remote."+value+".url"]
		return before[name] == "" && (known || value == "." || name[last+1:] == "merge")
	}
	return true
}
