package ndi

import (
	"bytes"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/netip"
	"os"
	"path/filepath"
)

// WriteAdapterConfig is only used with a dedicated VoidCast profile. Preserve
// all other NDI keys, including groups and discovery servers.
func WriteAdapterConfig(dir string, ip netip.Addr) error {
	if !filepath.IsAbs(dir) || !ip.Is4() || ip.IsMulticast() {
		return errors.New("NDI requires an absolute profile directory and local IPv4")
	}
	if err := os.MkdirAll(dir, 0700); err != nil {
		return err
	}
	path := filepath.Join(dir, "ndi-config.v1.json")
	root := map[string]any{}
	var original []byte
	if info, err := os.Lstat(path); err == nil {
		if !info.Mode().IsRegular() || info.Size() > 1<<20 {
			return errors.New("invalid NDI profile file")
		}
		f, err := os.Open(path)
		if err != nil {
			return err
		}
		original, err = io.ReadAll(io.LimitReader(f, (1<<20)+1))
		f.Close()
		if err != nil || len(original) > 1<<20 || !json.Valid(original) {
			return errors.New("could not read NDI profile")
		}
		decoder := json.NewDecoder(bytes.NewReader(original))
		decoder.UseNumber()
		if err = decoder.Decode(&root); err != nil || root == nil {
			return errors.New("invalid NDI profile")
		}
	} else if !os.IsNotExist(err) {
		return err
	}
	node := root
	for _, key := range []string{"ndi", "adapters"} {
		if _, ok := node[key]; !ok {
			node[key] = map[string]any{}
		}
		var ok bool
		node, ok = node[key].(map[string]any)
		if !ok {
			return fmt.Errorf("invalid NDI profile field %s", key)
		}
	}
	if ip.IsUnspecified() {
		delete(node, "allowed")
	} else {
		node["allowed"] = []string{ip.String()}
	}
	data, err := json.MarshalIndent(root, "", "  ")
	if err != nil {
		return err
	}
	data = append(data, '\n')
	// The next update must be able to read what this one writes.
	if len(data) > 1<<20 {
		return errors.New("updated NDI profile would exceed 1 MiB")
	}
	if bytes.Equal(original, data) {
		return nil
	}
	if len(original) > 0 {
		if err := atomicFile(path+".previous", original); err != nil {
			return err
		}
	}
	return atomicFile(path, data)
}

func atomicFile(path string, data []byte) error {
	f, err := os.CreateTemp(filepath.Dir(path), ".ndi-*.tmp")
	if err != nil {
		return err
	}
	tmp := f.Name()
	defer os.Remove(tmp)
	_, err = f.Write(data)
	if err == nil {
		err = f.Sync()
	}
	closeErr := f.Close()
	if err != nil {
		return err
	}
	if closeErr != nil {
		return closeErr
	}
	return os.Rename(tmp, path)
}
