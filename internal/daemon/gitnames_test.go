package daemon

import (
	"strings"
	"testing"

	"github.com/Adeel0-0/agent-orchestra/internal/model"
)

// A remote or branch name git would read as an option or a force/delete refspec stops
// the sync before anything is staged or committed.
func TestGitNameThatGitWouldMisreadCommitsNothing(t *testing.T) {
	cases := map[string]func(d *Daemon){
		"remote --upload-pack": func(d *Daemon) { d.Config.Git.Remote = "--upload-pack=mk" },
		"sync branch +force":   func(d *Daemon) { d.Config.Git.SyncBranches = []string{"+go-backend"} },
		"sync branch empty":    func(d *Daemon) { d.Config.Git.SyncBranches = []string{""} },
	}
	for name, configure := range cases {
		t.Run(name, func(t *testing.T) {
			f := newRemoteRepo(t)
			d := f.pushingDaemon()
			configure(d)
			f.agentFinishes(d, "complete")
			tick(t, d)

			if fails := syncFailures(d); len(fails) != 1 || fails[0] != "config" {
				t.Fatalf("sync failures %v", fails)
			}
			errText := eventsOf(d, model.GitSyncFailed)[0].Payload["error"].(string)
			if !strings.HasPrefix(errText, "refusing ") {
				t.Fatalf("error %q", errText)
			}
			if f.head() != f.baseSHA || f.originSHA("main") != f.baseSHA || d.State != model.Error {
				t.Fatalf("committed or pushed; state %s", d.State)
			}
			if len(eventsOf(d, model.GitCommitted)) != 0 {
				t.Fatal("GIT_COMMITTED emitted")
			}
		})
	}
}
