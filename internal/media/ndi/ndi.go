package ndi

import (
	"errors"
	"os"
	"path/filepath"
	"runtime"
	"strings"
)

// Redline R12: ZERO NDI proprietary binaries in the VoidCast repository.
// NDI runtime is discovered dynamically at execution time via user-installed paths.

const (
	EnvRuntimeDirV6 = "NDI_RUNTIME_DIR_V6"
	EnvRuntimeDirV5 = "NDI_RUNTIME_DIR_V5"
)

var ErrRuntimeNotFound = errors.New("ndi: NDI runtime library not found in NDI_RUNTIME_DIR_V6/V5")

// RuntimeInfo describes a dynamically discovered NDI runtime library path.
type RuntimeInfo struct {
	VersionMajor int
	Dir          string
	LibraryPath  string
}

// ExpectedLibraryNames returns platform-specific NDI dynamic library filenames.
func ExpectedLibraryNames(goos string) []string {
	switch goos {
	case "windows":
		return []string{"Processing.NDI.Lib.x64.dll", "Processing.NDI.Lib.v6.x64.dll"}
	case "darwin":
		return []string{"libndi.dylib", "libndi.6.dylib", "libndi.5.dylib"}
	default:
		return []string{"libndi.so.6", "libndi.so.5", "libndi.so"}
	}
}

// DiscoverRuntime checks NDI_RUNTIME_DIR_V6 then NDI_RUNTIME_DIR_V5 using lookupEnv.
func DiscoverRuntime(lookupEnv func(string) (string, bool), goos string) (RuntimeInfo, error) {
	if lookupEnv == nil {
		lookupEnv = os.LookupEnv
	}
	if goos == "" {
		goos = runtime.GOOS
	}

	candidates := []struct {
		envVar string
		major  int
	}{
		{EnvRuntimeDirV6, 6},
		{EnvRuntimeDirV5, 5},
	}

	names := ExpectedLibraryNames(goos)
	for _, c := range candidates {
		dir, ok := lookupEnv(c.envVar)
		if !ok || strings.TrimSpace(dir) == "" || strings.ContainsRune(dir, 0) {
			continue
		}
		cleanDir := filepath.Clean(dir)
		for _, name := range names {
			full := filepath.Join(cleanDir, name)
			if st, err := os.Stat(full); err == nil && !st.IsDir() {
				return RuntimeInfo{
					VersionMajor: c.major,
					Dir:          cleanDir,
					LibraryPath:  full,
				}, nil
			}
		}
	}
	return RuntimeInfo{}, ErrRuntimeNotFound
}
