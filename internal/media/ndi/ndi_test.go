package ndi

import (
	"errors"
	"os"
	"path/filepath"
	"testing"
)

func TestDiscoverRuntimeV6PrecedenceAndMissing(t *testing.T) {
	v5Dir := filepath.Join(t.TempDir(), "v5")
	v6Dir := filepath.Join(t.TempDir(), "v6")
	_ = os.MkdirAll(v5Dir, 0o755)
	_ = os.MkdirAll(v6Dir, 0o755)

	v5Lib := filepath.Join(v5Dir, "Processing.NDI.Lib.x64.dll")
	v6Lib := filepath.Join(v6Dir, "Processing.NDI.Lib.x64.dll")
	if err := os.WriteFile(v5Lib, []byte("stub"), 0o644); err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(v6Lib, []byte("stub"), 0o644); err != nil {
		t.Fatal(err)
	}

	env := map[string]string{
		EnvRuntimeDirV5: v5Dir,
		EnvRuntimeDirV6: v6Dir,
	}
	info, err := DiscoverRuntime(func(k string) (string, bool) {
		v, ok := env[k]
		return v, ok
	}, "windows")
	if err != nil {
		t.Fatalf("DiscoverRuntime failed: %v", err)
	}
	if info.VersionMajor != 6 || info.LibraryPath != v6Lib {
		t.Fatalf("expected V6 %q, got %+v", v6Lib, info)
	}

	// Fallback to V5 when V6 is unset.
	delete(env, EnvRuntimeDirV6)
	info5, err := DiscoverRuntime(func(k string) (string, bool) {
		v, ok := env[k]
		return v, ok
	}, "windows")
	if err != nil || info5.VersionMajor != 5 {
		t.Fatalf("expected V5 fallback, got %+v err=%v", info5, err)
	}

	// Missing returns ErrRuntimeNotFound.
	if _, err := DiscoverRuntime(func(string) (string, bool) { return "", false }, "linux"); !errors.Is(err, ErrRuntimeNotFound) {
		t.Fatalf("expected ErrRuntimeNotFound, got %v", err)
	}
}

func TestDiscoverRuntimeSkipsRelativeInstall(t *testing.T) {
	dir := t.TempDir()
	t.Chdir(dir)
	if err := os.WriteFile(filepath.Join(dir, "Processing.NDI.Lib.x64.dll"), []byte("stub"), 0600); err != nil {
		t.Fatal(err)
	}
	info, err := DiscoverRuntime(func(k string) (string, bool) {
		if k == EnvRuntimeDirV6 {
			return ".", true
		}
		return dir, true
	}, "windows")
	if err != nil || info.VersionMajor != 5 || !filepath.IsAbs(info.LibraryPath) {
		t.Fatalf("expected usable fallback, got %+v: %v", info, err)
	}
}
