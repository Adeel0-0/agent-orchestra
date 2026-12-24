package gitsync

import (
	"errors"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
	"syscall"
	"time"
)

// PushGuard makes git refuse to push anywhere but to the addresses that were checked.
//
// Git reads the settings again for every command, so an address that was just checked could
// be another one by the time git pushes. Git runs the pre-push hook with the address it is
// about to push to, so a hook of ours can compare it. The remote keeps its name, which the
// project's own hooks and Git LFS depend on; they run as usual after the check.
//
// It guards against accidents: a program that looks for the hook in .git could change it.
type PushGuard struct {
	Env map[string]string // for the environment of the push
	dir string
	// receivePack is the program that was checked for the other end.
	receivePack string
}

// Config is the settings for the push, before its command name.
func (g *PushGuard) Config() []string { return []string{"-c", "core.hooksPath=" + g.dir} }

// Push is the push command up to its own options. The address says nothing about the
// program that git runs there, so the checked one is named here, where it wins over
// remote.<name>.receivepack.
func (g *PushGuard) Push() []string { return []string{"push", "--receive-pack=" + g.receivePack} }

// guardScript is the pre-push hook. git gives it the remote's name and the address.
const guardScript = `#!/bin/sh
case "$ORCHESTRA_PUSH_TO" in
*"
$2
"*) ;;
*)
  echo "the push address changed after it was checked; nothing was pushed" >&2
  exit 1
  ;;
esac
` + passScript

// passScript runs the project's hook of the same name, if there is one, as git would: the
// guard must not follow the git commands of that hook, which may push elsewhere itself.
const passScript = `hook="$ORCHESTRA_HOOKS/${0##*/}"
if [ -n "$ORCHESTRA_HOOKS" ] && [ -x "$hook" ]; then
  if [ -n "$ORCHESTRA_GIT_PARAMETERS" ]; then
    export GIT_CONFIG_PARAMETERS="$ORCHESTRA_GIT_PARAMETERS"
  else
    unset GIT_CONFIG_PARAMETERS
  fi
  unset ORCHESTRA_PUSH_TO ORCHESTRA_HOOKS ORCHESTRA_GIT_PARAMETERS
  exec "$hook" "$@"
fi
exit 0
`

// NewPushGuard makes a guard for a push along route. Its files go into a new folder in
// gitDir, where hooks can run; Close removes them. hooks is the folder of the project's own
// hooks, "" to run none.
func NewPushGuard(gitDir, hooks string, route Route) (*PushGuard, error) {
	if len(route.pushTo) == 0 {
		return nil, errors.New("no push address was checked")
	}
	if gitDir == "" {
		return nil, errors.New("could not find the repository's .git folder")
	}
	dir, err := os.MkdirTemp(gitDir, "orchestra-push-")
	if err != nil {
		return nil, err
	}
	g := &PushGuard{dir: dir, receivePack: route.receivePack, Env: map[string]string{
		"ORCHESTRA_PUSH_TO": "\n" + strings.Join(route.pushTo, "\n") + "\n",
		"ORCHESTRA_HOOKS":   hooks,
		// Where git passes on -c settings, such as our core.hooksPath.
		"ORCHESTRA_GIT_PARAMETERS": os.Getenv("GIT_CONFIG_PARAMETERS"),
	}}
	if g.receivePack == "" {
		g.receivePack = "git-receive-pack"
	}
	err = os.WriteFile(filepath.Join(dir, "pre-push"), []byte(guardScript), 0o700)
	// The only other hook a push runs, when it notes what the remote has now.
	if _, statErr := os.Stat(filepath.Join(hooks, "reference-transaction")); err == nil && hooks != "" && statErr == nil {
		err = os.WriteFile(filepath.Join(dir, "reference-transaction"), []byte("#!/bin/sh\n"+passScript), 0o700)
	}
	if err == nil {
		err = g.probe()
	}
	if err != nil {
		g.Close()
		return nil, err
	}
	return g, nil
}

// probe makes sure that the hook runs and refuses: git silently leaves out a hook it may not
// run, for example on a disk mounted without permission to. (Git for Windows runs every hook
// with its own shell.)
func (g *PushGuard) probe() error {
	if runtime.GOOS == "windows" {
		return nil
	}
	var err error
	for try := 0; try < 20; try++ {
		cmd := exec.Command(filepath.Join(g.dir, "pre-push"), "probe", "not an address")
		cmd.Env = append(os.Environ(), "ORCHESTRA_PUSH_TO="+g.Env["ORCHESTRA_PUSH_TO"], "ORCHESTRA_HOOKS=")
		err = cmd.Run()
		// Another program that is just being started can hold the new file open.
		if !errors.Is(err, syscall.ETXTBSY) {
			break
		}
		time.Sleep(10 * time.Millisecond)
	}
	var exit *exec.ExitError
	if errors.As(err, &exit) && exit.ExitCode() == 1 {
		return nil
	}
	if err == nil {
		err = errors.New("it accepted another address")
	}
	return errors.New("the check of the push address cannot run: " + err.Error())
}

// Close removes the guard's files.
func (g *PushGuard) Close() { os.RemoveAll(g.dir) }
