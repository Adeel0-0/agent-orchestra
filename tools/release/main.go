// Command release builds Orchestra binaries for every supported platform, with the
// browser workspace embedded, plus a SHA256SUMS file.
//
//	go run ./tools/release -version v0.7.0            # all six targets into dist-release/
//	go run ./tools/release -version v0.7.0 -targets windows/amd64
//
// It only builds; publishing (for example `gh release create`) stays a separate,
// deliberate step. Build the UI first (cd web; npm run build) if it changed.
package main

import (
	"crypto/sha256"
	"encoding/hex"
	"flag"
	"fmt"
	"io"
	"os"
	"os/exec"
	"path/filepath"
	"regexp"
	"strings"
)

type target struct{ goos, goarch string }

var defaultTargets = []target{
	{"windows", "amd64"}, {"windows", "arm64"},
	{"linux", "amd64"}, {"linux", "arm64"},
	{"darwin", "amd64"}, {"darwin", "arm64"},
}

var versionPattern = regexp.MustCompile(`^v\d+\.\d+\.\d+(-[0-9A-Za-z.]+)?$`)

func validVersion(v string) bool { return versionPattern.MatchString(v) }

func artifactName(version string, t target) string {
	name := fmt.Sprintf("orchestra-%s-%s-%s", version, t.goos, t.goarch)
	if t.goos == "windows" {
		name += ".exe"
	}
	return name
}

func main() {
	version := flag.String("version", "", "release version tag, e.g. v0.7.0 (required)")
	out := flag.String("out", "dist-release", "output folder")
	only := flag.String("targets", "", "comma-separated os/arch list (default: all six)")
	flag.Parse()
	if err := release(*version, *out, *only); err != nil {
		fmt.Fprintln(os.Stderr, "release:", err)
		os.Exit(1)
	}
}

func release(version, out, only string) error {
	if !validVersion(version) {
		return fmt.Errorf("-version must look like v1.2.3 or v1.2.3-rc.1, got %q", version)
	}
	targets, err := chooseTargets(only)
	if err != nil {
		return err
	}
	root, err := moduleRoot()
	if err != nil {
		return err
	}
	if _, err := os.Stat(filepath.Join(root, "internal", "webui", "dist", "index.html")); err != nil {
		return fmt.Errorf("the browser workspace is not built (internal/webui/dist); run: cd web; npm run build")
	}
	if !filepath.IsAbs(out) {
		out = filepath.Join(root, out)
	}
	if err := os.MkdirAll(out, 0o755); err != nil {
		return err
	}
	var names []string
	for _, t := range targets {
		name := artifactName(version, t)
		fmt.Printf("building %s\n", name)
		cmd := exec.Command("go", "build", "-trimpath", "-ldflags", "-s -w -X main.version="+version,
			"-o", filepath.Join(out, name), "./cmd/orchestra")
		cmd.Dir = root
		cmd.Env = append(os.Environ(), "GOOS="+t.goos, "GOARCH="+t.goarch, "CGO_ENABLED=0")
		cmd.Stdout, cmd.Stderr = os.Stdout, os.Stderr
		if err := cmd.Run(); err != nil {
			return fmt.Errorf("building %s: %w", name, err)
		}
		names = append(names, name)
	}
	if err := writeChecksums(out, names); err != nil {
		return err
	}
	fmt.Printf("wrote %d binaries and SHA256SUMS to %s\n", len(names), out)
	return nil
}

func chooseTargets(only string) ([]target, error) {
	if only == "" {
		return defaultTargets, nil
	}
	var picked []target
	for _, item := range strings.Split(only, ",") {
		found := false
		for _, t := range defaultTargets {
			if t.goos+"/"+t.goarch == strings.TrimSpace(item) {
				picked, found = append(picked, t), true
			}
		}
		if !found {
			return nil, fmt.Errorf("unknown target %q", item)
		}
	}
	return picked, nil
}

func moduleRoot() (string, error) {
	out, err := exec.Command("go", "env", "GOMOD").Output()
	gomod := strings.TrimSpace(string(out))
	if err != nil || gomod == "" || gomod == os.DevNull {
		return "", fmt.Errorf("run this inside the agent-orchestra module")
	}
	return filepath.Dir(gomod), nil
}

// writeChecksums writes SHA256SUMS in the `sha256sum -c` format, LF line endings.
func writeChecksums(dir string, names []string) error {
	var b strings.Builder
	for _, name := range names {
		f, err := os.Open(filepath.Join(dir, name))
		if err != nil {
			return err
		}
		h := sha256.New()
		_, err = io.Copy(h, f)
		f.Close()
		if err != nil {
			return err
		}
		fmt.Fprintf(&b, "%s  %s\n", hex.EncodeToString(h.Sum(nil)), name)
	}
	return os.WriteFile(filepath.Join(dir, "SHA256SUMS"), []byte(b.String()), 0o644)
}
