package main

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

func TestVersionsMustBeTags(t *testing.T) {
	for _, ok := range []string{"v0.7.0", "v1.2.3-rc.1"} {
		if !validVersion(ok) {
			t.Errorf("%s rejected", ok)
		}
	}
	for _, bad := range []string{"", "0.7.0", "v1.2", "v1.2.3 && rm -rf /", "v1.2.3\n"} {
		if validVersion(bad) {
			t.Errorf("%q accepted", bad)
		}
	}
}

func TestArtifactNames(t *testing.T) {
	if got := artifactName("v0.7.0", target{"windows", "amd64"}); got != "orchestra-v0.7.0-windows-amd64.exe" {
		t.Fatal(got)
	}
	if got := artifactName("v0.7.0", target{"darwin", "arm64"}); got != "orchestra-v0.7.0-darwin-arm64" {
		t.Fatal(got)
	}
	if len(defaultTargets) != 6 {
		t.Fatalf("targets %v", defaultTargets)
	}
}

func TestChecksumFileListsEveryArtifact(t *testing.T) {
	dir := t.TempDir()
	os.WriteFile(filepath.Join(dir, "orchestra-v1.0.0-linux-amd64"), []byte("abc"), 0o644)
	os.WriteFile(filepath.Join(dir, "orchestra-v1.0.0-windows-amd64.exe"), []byte(""), 0o644)
	if err := writeChecksums(dir, []string{"orchestra-v1.0.0-linux-amd64", "orchestra-v1.0.0-windows-amd64.exe"}); err != nil {
		t.Fatal(err)
	}
	sums, _ := os.ReadFile(filepath.Join(dir, "SHA256SUMS"))
	want := "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  orchestra-v1.0.0-linux-amd64\n" +
		"e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855  orchestra-v1.0.0-windows-amd64.exe\n"
	if string(sums) != want {
		t.Fatalf("SHA256SUMS:\n%s", sums)
	}
	if strings.Contains(string(sums), "\r") {
		t.Fatal("CRLF in checksum file")
	}
}
