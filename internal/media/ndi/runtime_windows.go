package ndi

import "golang.org/x/sys/windows"

func openRuntime(path string) (uintptr, error) {
	h, err := windows.LoadLibraryEx(path, 0, windows.LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR|windows.LOAD_LIBRARY_SEARCH_SYSTEM32)
	return uintptr(h), err
}

func symbol(h uintptr, name string) (uintptr, error) {
	return windows.GetProcAddress(windows.Handle(h), name)
}

func unload(h uintptr) { _ = windows.FreeLibrary(windows.Handle(h)) }

func programFiles() string {
	dir, _ := windows.KnownFolderPath(windows.FOLDERID_ProgramFiles, 0)
	return dir
}
