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

var ErrRuntimeNotFound = errors.New("ndi: NDI runtime library not found in NDI_RUNTIME_DIR_V6/V5 or the runtime installation directory")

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

type runtimeLocation struct {
	path  string
	major int
}

// DiscoverRuntime preserves explicit V6/V5 placement. The Windows installer
// can finish before the user logs in again and Finder-launched macOS apps
// don't inherit a shell profile. Also check the installed runtime in those
// cases, without searching the current directory or PATH.
func DiscoverRuntime(lookupEnv func(string) (string, bool), goos string) (RuntimeInfo, error) {
	host := lookupEnv == nil
	if host {
		lookupEnv = os.LookupEnv
	}
	if goos == "" {
		goos = runtime.GOOS
	}
	var locations []runtimeLocation
	for _, env := range []struct {
		key   string
		major int
	}{{EnvRuntimeDirV6, 6}, {EnvRuntimeDirV5, 5}} {
		if dir, ok := lookupEnv(env.key); ok {
			locations = append(locations, runtimeLocation{dir, env.major})
		}
	}
	if host && goos == runtime.GOOS {
		exe, _ := os.Executable()
		locations = append(locations, defaultLocations(goos, exe, programFiles())...)
	}
	return findRuntime(goos, locations)
}

func defaultLocations(goos, exe, programs string) []runtimeLocation {
	var paths []runtimeLocation
	if filepath.IsAbs(exe) {
		dir := filepath.Dir(exe)
		switch goos {
		case "windows":
			paths = append(paths, runtimeLocation{filepath.Join(dir, "ndi"), 6})
		case "darwin":
			if filepath.Base(dir) == "MacOS" && filepath.Base(filepath.Dir(dir)) == "Contents" {
				paths = append(paths, runtimeLocation{filepath.Join(filepath.Dir(dir), "Frameworks", "NDI"), 6})
			}
		}
	}
	switch goos {
	case "windows":
		if filepath.IsAbs(programs) {
			for _, v := range []string{"6", "5"} {
				base := filepath.Join(programs, "NDI", "NDI "+v+" Runtime")
				major := int(v[0] - '0')
				paths = append(paths, runtimeLocation{filepath.Join(base, "v"+v), major}, runtimeLocation{base, major})
			}
		}
	case "darwin":
		paths = append(paths, runtimeLocation{"/usr/local/lib", 6})
	}
	return paths
}

func findRuntime(goos string, candidates []runtimeLocation) (RuntimeInfo, error) {
	names := ExpectedLibraryNames(goos)
	for _, c := range candidates {
		if strings.ContainsRune(c.path, 0) || !filepath.IsAbs(c.path) {
			continue
		}
		dir := filepath.Clean(c.path)
		for _, name := range names {
			full := filepath.Join(dir, name)
			if st, err := os.Stat(full); err == nil && st.Mode().IsRegular() {
				major := c.major
				if name == "libndi.5.dylib" || name == "libndi.so.5" {
					major = 5
				}
				return RuntimeInfo{VersionMajor: major, Dir: dir, LibraryPath: full}, nil
			}
		}
	}
	return RuntimeInfo{}, ErrRuntimeNotFound
}
