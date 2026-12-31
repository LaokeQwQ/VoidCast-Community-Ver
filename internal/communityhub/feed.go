package communityhub

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"slices"
	"sync"
)

const (
	maxEntries   = 48
	maxFeedBytes = 128 << 10
)

var errDuplicate = errors.New("this Look is already in the feed")

// The Hub is a rolling feed, not a user's permanent library. Each entry is
// re-encoded in a fixed field order for comparison, storage and transmission.
// New slices replace old ones, so a slow GET never holds up a publish.
type feed struct {
	path    string
	mu      sync.Mutex
	entries []json.RawMessage
	stored  []byte // Last bytes read or committed; nil means the file did not exist.
}

func openFeed(dir string) (*feed, error) {
	if err := os.MkdirAll(dir, 0o700); err != nil {
		return nil, err
	}
	f := &feed{path: filepath.Join(dir, "looks.json"), entries: []json.RawMessage{}}
	data, err := readSnapshot(f.path)
	if err != nil {
		return nil, err
	}
	if data == nil {
		return f, nil
	}
	f.stored = data
	var raw []json.RawMessage
	if json.Unmarshal(data, &raw) != nil || raw == nil || len(raw) > maxEntries {
		return nil, fmt.Errorf("invalid %s: expected an array of up to %d Looks, <=128 KiB", f.path, maxEntries)
	}
	for i, entry := range raw {
		canonical, err := canonicalLook(entry)
		if err != nil {
			return nil, fmt.Errorf("invalid %s item %d: %w", f.path, i+1, err)
		}
		if containsLook(f.entries, canonical) {
			return nil, fmt.Errorf("%s item %d: %w", f.path, i+1, errDuplicate)
		}
		f.entries = append(f.entries, canonical)
	}
	return f, nil
}

// A single Hub owns this directory. Check the actual snapshot again at
// commit time to avoid clobbering a manual restoration or external change.
func readSnapshot(path string) ([]byte, error) {
	st, err := os.Lstat(path)
	if errors.Is(err, os.ErrNotExist) {
		return nil, nil
	}
	if err != nil {
		return nil, err
	}
	if !st.Mode().IsRegular() || st.Size() == 0 || st.Size() > maxFeedBytes {
		return nil, errors.New("expected a nonempty Hub data file up to 128 KiB")
	}
	file, err := os.Open(path)
	if err != nil {
		return nil, err
	}
	defer file.Close()
	data, err := io.ReadAll(io.LimitReader(file, maxFeedBytes+1))
	if err != nil {
		return nil, err
	}
	if len(data) == 0 || len(data) > maxFeedBytes {
		return nil, errors.New("invalid Hub snapshot length")
	}
	return data, nil
}

func canonicalLook(data []byte) (json.RawMessage, error) {
	item, err := decodeLook(data)
	if err != nil {
		return nil, err
	}
	return json.Marshal(item)
}

func containsLook(entries []json.RawMessage, item json.RawMessage) bool {
	return slices.ContainsFunc(entries, func(e json.RawMessage) bool { return bytes.Equal(e, item) })
}

func (f *feed) snapshot() []json.RawMessage {
	f.mu.Lock()
	defer f.mu.Unlock()
	return f.entries
}

func (f *feed) publish(ctx context.Context, item json.RawMessage) error {
	f.mu.Lock()
	defer f.mu.Unlock()
	if err := ctx.Err(); err != nil {
		return err
	}
	if containsLook(f.entries, item) {
		return errDuplicate
	}
	next := append([]json.RawMessage{item}, f.entries[:min(len(f.entries), maxEntries-1)]...)
	data, err := json.Marshal(next)
	if err != nil {
		return err
	}
	if err := replaceSnapshot(ctx, f.path, f.stored, data); err != nil {
		return err
	}
	f.entries = next
	f.stored = data
	return nil
}

// Keep the old in-memory feed and disk file intact if a write fails.
func replaceSnapshot(ctx context.Context, path string, previous, data []byte) error {
	tmp, err := os.CreateTemp(filepath.Dir(path), ".looks-*.tmp")
	if err != nil {
		return err
	}
	defer os.Remove(tmp.Name())
	if _, err = tmp.Write(data); err == nil {
		err = tmp.Sync()
	}
	if err = errors.Join(err, tmp.Close()); err != nil {
		return err
	}
	current, err := readSnapshot(path)
	if err != nil {
		return err
	}
	if !bytes.Equal(current, previous) {
		return errors.New("Hub snapshot changed on disk; inspect and reopen it before publishing")
	}
	if err := ctx.Err(); err != nil {
		return err
	}
	return os.Rename(tmp.Name(), path)
}
