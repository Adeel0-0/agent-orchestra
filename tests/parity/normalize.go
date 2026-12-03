package parity

import (
	"encoding/json"
	"fmt"
	"math"
	"path/filepath"
	"regexp"
	"strconv"
	"strings"
	"time"
)

// clockSlack allows for a coarse clock at the edges of a step.
const clockSlack = 0.1

var (
	eventID = regexp.MustCompile(`evt_[0-9a-f]{12}\b`)
	// Number formats are part of the file format: 1.7e9 or "1700000000" must not match.
	leaseTimes = regexp.MustCompile(`"claimed_at": (\d+(?:\.\d+)?),(\s+)"expires_at": (\d+(?:\.\d+)?)`)
	eventTime  = regexp.MustCompile(`"timestamp": (\d+(?:\.\d+)?)`)
	processID  = regexp.MustCompile(`"pid": (\d+)`)
)

// normalizer replaces the values that must differ between two runs, but only when they
// are right: a time must be inside a step of this run, a lease must have an exact
// length, and a process id must belong to a program this run started. Anything else,
// such as a seeded old lock, stays as it is and is compared exactly.
type normalizer struct {
	root    string
	windows [][2]float64 // when each step started and ended, in Unix seconds
	pids    map[string]bool
	ids     map[string]string // event id -> numbered name, so a reused id shows
}

func newNormalizer(root string) *normalizer {
	return &normalizer{root: root, pids: map[string]bool{}, ids: map[string]string{}}
}

func unixNow() float64 { return float64(time.Now().UnixNano()) / 1e9 }

func (n *normalizer) begin() { n.windows = append(n.windows, [2]float64{unixNow(), 0}) }

func (n *normalizer) end(pid int) {
	n.windows[len(n.windows)-1][1] = unixNow()
	n.pids[strconv.Itoa(pid)] = true
}

func (n *normalizer) inThisRun(number string) bool {
	t, err := strconv.ParseFloat(number, 64)
	if err != nil {
		return false
	}
	for _, w := range n.windows {
		if t >= w[0]-clockSlack && t <= w[1]+clockSlack {
			return true
		}
	}
	return false
}

func (n *normalizer) result(out output, files map[string]string) Result {
	r := Result{Exit: out.exit, Files: map[string]string{}}
	// Events are numbered in the order of the log first, so ids in the output and in
	// other files must refer to the right event.
	log := ""
	for _, name := range fileNames(files, nil) {
		if filepath.Base(name) == "events.jsonl" {
			log = files[name]
			n.text(log)
		}
	}
	r.Stdout, r.Stderr = n.text(out.stdout), n.text(out.stderr)
	for _, name := range fileNames(files, nil) {
		r.Files[name] = n.text(files[name])
		if filepath.Base(name) == "latest_event.json" {
			// Compare the real bytes: after replacing times, a stale copy could look right.
			r.Files[name] += fmt.Sprintf("<is the last logged event: %v>", strings.HasSuffix("\n"+log, "\n"+files[name]))
		}
	}
	return r
}

func (n *normalizer) text(s string) string {
	for _, form := range rootForms(n.root) {
		s = strings.ReplaceAll(s, form, "<root>")
	}
	s = eventID.ReplaceAllStringFunc(s, func(id string) string {
		if n.ids[id] == "" {
			n.ids[id] = fmt.Sprintf("<event-%d>", len(n.ids)+1)
		}
		return n.ids[id]
	})
	s = replaceGroups(leaseTimes, s, func(g []string) string {
		claimed, errC := strconv.ParseFloat(g[1], 64)
		expires, errE := strconv.ParseFloat(g[3], 64)
		if errC != nil || errE != nil || !n.inThisRun(g[1]) {
			return g[0]
		}
		// Keep the length of the lease: it decides when another agent may take over.
		lease := strconv.FormatFloat(math.Round((expires-claimed)*1000)/1000, 'f', -1, 64)
		return `"claimed_at": <now>,` + g[2] + `"expires_at": <now+` + lease + `>`
	})
	s = replaceGroups(eventTime, s, func(g []string) string {
		if !n.inThisRun(g[1]) {
			return g[0]
		}
		return `"timestamp": <now>`
	})
	return replaceGroups(processID, s, func(g []string) string {
		if !n.pids[g[1]] {
			return g[0]
		}
		return `"pid": <pid>`
	})
}

func replaceGroups(re *regexp.Regexp, s string, replace func(groups []string) string) string {
	return re.ReplaceAllStringFunc(s, func(match string) string { return replace(re.FindStringSubmatch(match)) })
}

// rootForms are the ways a program may write the temporary folder: as it is, inside a
// JSON string, and with any links or short names resolved. A Windows \\?\ prefix is
// left in place on purpose, because the reference never writes one.
func rootForms(root string) []string {
	paths := []string{root}
	if resolved, err := filepath.EvalSymlinks(root); err == nil && resolved != root {
		paths = append(paths, resolved)
	}
	var forms []string
	for _, path := range paths {
		if quoted, err := json.Marshal(path); err == nil {
			forms = append(forms, strings.Trim(string(quoted), `"`))
		}
		forms = append(forms, path)
	}
	return forms
}
