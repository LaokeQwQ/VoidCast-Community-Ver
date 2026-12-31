//go:build unix

package ndi

import "github.com/ebitengine/purego"

func openRuntime(path string) (uintptr, error) {
	return purego.Dlopen(path, purego.RTLD_NOW|purego.RTLD_LOCAL)
}

func symbol(h uintptr, name string) (uintptr, error) { return purego.Dlsym(h, name) }
func unload(h uintptr)                               { _ = purego.Dlclose(h) }

func programFiles() string { return "" }
