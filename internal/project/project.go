package project

import (
	"bufio"
	"bytes"
	"encoding/binary"
	"encoding/json"
	"errors"
	"fmt"
	"hash/crc32"
	"io"
	"math"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"sync"
)

const (
	ProjectFormatVersion = 1
	walMagic             = uint32(0x5643574C) // "VCWL"
	walHeaderSize        = 20                 // magic(4) + seq(8) + len(4) + crc32(4)
	maxWALPayloadBytes   = 16 * 1024 * 1024
)

var (
	ErrInvalidProject = errors.New("project: invalid .voidproj directory")
)

// Metadata represents project.json at the root of a .voidproj/ directory.
type Metadata struct {
	FormatVersion int    `json:"format_version"`
	Name          string `json:"name"`
	TargetFPS     uint32 `json:"target_fps"`
	ActiveDeck    string `json:"active_deck"`
	LastWALSeq    uint64 `json:"last_wal_seq"`
}

// WALEntry represents a single durable state mutation stored in wal.log.
type WALEntry struct {
	Seq     uint64 `json:"seq"`
	Op      string `json:"op"`
	Payload []byte `json:"payload"`
}

// Project manages a directory-based .voidproj/ project with atomic temp+fsync+rename
// snapshots and CRC-protected append+fsync WAL recovery.
type Project struct {
	mu       sync.Mutex
	rootDir  string
	meta     Metadata
	nextSeq  uint64
	walFile  *os.File
	replayed []WALEntry
}

// OpenOrCreate initializes or opens a .voidproj/ directory, replays any intact WAL records,
// and truncates any half-written corrupt trailing bytes caused by an unexpected crash.
func OpenOrCreate(rootDir, defaultName string) (*Project, error) {
	if rootDir == "" {
		return nil, ErrInvalidProject
	}
	// Pin all later saves and checkpoints to the directory opened here.
	rootDir, err := filepath.Abs(rootDir)
	if err != nil {
		return nil, fmt.Errorf("project: resolve root: %w", err)
	}
	p := &Project{rootDir: rootDir}
	metaPath := filepath.Join(rootDir, "project.json")
	data, err := os.ReadFile(metaPath)
	create := errors.Is(err, os.ErrNotExist)
	if !create {
		if err != nil {
			return nil, err
		}
		if err := json.Unmarshal(data, &p.meta); err != nil {
			return nil, fmt.Errorf("project: parse project.json: %w", err)
		}
		// A different format may not use our WAL framing. Do not repair it.
		if p.meta.FormatVersion != ProjectFormatVersion {
			return nil, fmt.Errorf("%w: unsupported format version %d", ErrInvalidProject, p.meta.FormatVersion)
		}
	}
	for _, sub := range []string{"", "decks", "graph", "outputs"} {
		if err := os.MkdirAll(filepath.Join(rootDir, sub), 0o755); err != nil {
			return nil, fmt.Errorf("project: mkdir %q: %w", sub, err)
		}
	}
	if create {
		if defaultName == "" {
			defaultName = filepath.Base(rootDir)
		}
		p.meta = Metadata{
			FormatVersion: ProjectFormatVersion,
			Name:          defaultName,
			TargetFPS:     60,
			ActiveDeck:    "default",
		}
		if err := p.ensureDefaultModule("decks/default.json", map[string]any{"name": "default", "slots": []any{}}); err != nil {
			return nil, err
		}
		if err := p.ensureDefaultModule("graph/main.json", map[string]any{"nodes": []any{}, "edges": []any{}}); err != nil {
			return nil, err
		}
		if err := p.ensureDefaultModule("outputs/routing.json", map[string]any{"outputs": []any{}}); err != nil {
			return nil, err
		}
		// Publish the project only once all default modules are durable. A
		// subsequent open can then finish an interrupted initial creation.
		if err := p.writeJSONAtomic(metaPath, p.meta); err != nil {
			return nil, err
		}
	}

	if err := p.recoverWAL(); err != nil {
		return nil, err
	}
	return p, nil
}

func (p *Project) ensureDefaultModule(relPath string, v any) error {
	full := filepath.Join(p.rootDir, relPath)
	if info, err := os.Stat(full); err == nil {
		if !info.Mode().IsRegular() {
			return fmt.Errorf("%w: %s is not a regular file", ErrInvalidProject, relPath)
		}
		return nil
	} else if !errors.Is(err, os.ErrNotExist) {
		return err
	}
	return p.writeJSONAtomic(full, v)
}

// Close flushes and closes the underlying wal.log handle.
func (p *Project) Close() error {
	if p == nil {
		return nil
	}
	p.mu.Lock()
	defer p.mu.Unlock()
	if p.walFile == nil {
		return nil
	}
	syncErr := p.walFile.Sync()
	closeErr := p.walFile.Close()
	p.walFile = nil
	return errors.Join(syncErr, closeErr)
}

// Metadata returns a copy of the current project metadata.
func (p *Project) Metadata() Metadata {
	if p == nil {
		return Metadata{}
	}
	p.mu.Lock()
	defer p.mu.Unlock()
	return p.meta
}

// ReplayedEntries returns WAL entries recovered during OpenOrCreate.
func (p *Project) ReplayedEntries() []WALEntry {
	if p == nil {
		return nil
	}
	p.mu.Lock()
	defer p.mu.Unlock()
	out := make([]WALEntry, len(p.replayed))
	for i, entry := range p.replayed {
		out[i] = entry
		out[i].Payload = bytes.Clone(entry.Payload)
	}
	return out
}

// AppendWAL writes a CRC32-framed WAL record and fsyncs it immediately.
func (p *Project) AppendWAL(op string, payload []byte) (WALEntry, error) {
	if p == nil {
		return WALEntry{}, ErrInvalidProject
	}
	p.mu.Lock()
	defer p.mu.Unlock()
	if p.walFile == nil {
		return WALEntry{}, ErrInvalidProject
	}

	if p.nextSeq == math.MaxUint64 {
		return WALEntry{}, errors.New("project: WAL sequence exhausted")
	}
	seq := p.nextSeq + 1
	entry := WALEntry{
		Seq:     seq,
		Op:      op,
		Payload: append([]byte(nil), payload...),
	}
	raw, err := json.Marshal(entry)
	if err != nil {
		return WALEntry{}, err
	}
	if len(raw) == 0 || len(raw) > maxWALPayloadBytes {
		return WALEntry{}, fmt.Errorf("project: wal payload size %d out of range", len(raw))
	}

	startOffset, err := p.walFile.Seek(0, io.SeekCurrent)
	if err != nil {
		return WALEntry{}, err
	}

	frame := make([]byte, walHeaderSize+len(raw))
	binary.LittleEndian.PutUint32(frame[0:4], walMagic)
	binary.LittleEndian.PutUint64(frame[4:12], entry.Seq)
	binary.LittleEndian.PutUint32(frame[12:16], uint32(len(raw)))
	binary.LittleEndian.PutUint32(frame[16:20], crc32.ChecksumIEEE(raw))
	copy(frame[walHeaderSize:], raw)

	if _, err := p.walFile.Write(frame); err != nil {
		_ = p.walFile.Truncate(startOffset)
		_, _ = p.walFile.Seek(startOffset, io.SeekStart)
		return WALEntry{}, err
	}
	if err := p.walFile.Sync(); err != nil {
		_ = p.walFile.Truncate(startOffset)
		_, _ = p.walFile.Seek(startOffset, io.SeekStart)
		return WALEntry{}, err
	}
	p.nextSeq = seq
	return entry, nil
}

// SaveModuleAtomic writes a JSON module file under .voidproj/ using temp-file + fsync + rename.
func (p *Project) SaveModuleAtomic(relPath string, v any) error {
	if p == nil {
		return ErrInvalidProject
	}
	p.mu.Lock()
	defer p.mu.Unlock()
	target, err := p.resolveModulePath(relPath)
	if err != nil {
		return err
	}
	if err := os.MkdirAll(filepath.Dir(target), 0o755); err != nil {
		return fmt.Errorf("project: mkdir parent: %w", err)
	}
	if err := p.verifyNoSymlinkEscape(filepath.Dir(target)); err != nil {
		return err
	}
	return p.writeJSONAtomic(target, v)
}

func (p *Project) resolveModulePath(relPath string) (string, error) {
	if relPath == "" || strings.ContainsRune(relPath, 0) {
		return "", ErrInvalidProject
	}
	if filepath.IsAbs(relPath) || filepath.VolumeName(relPath) != "" ||
		hasDrivePrefix(relPath) ||
		strings.HasPrefix(relPath, "/") || strings.HasPrefix(relPath, `\`) {
		return "", ErrInvalidProject
	}
	absTarget := filepath.Join(p.rootDir, relPath)
	rel, err := filepath.Rel(p.rootDir, absTarget)
	if err != nil || rel == "." || rel == ".." ||
		strings.HasPrefix(rel, ".."+string(filepath.Separator)) ||
		filepath.IsAbs(rel) {
		return "", ErrInvalidProject
	}
	if rel == "wal.log" || rel == "project.json" {
		return "", ErrInvalidProject
	}
	return absTarget, nil
}

func hasDrivePrefix(p string) bool {
	return len(p) >= 2 && ((p[0] >= 'a' && p[0] <= 'z') || (p[0] >= 'A' && p[0] <= 'Z')) && p[1] == ':'
}

func (p *Project) verifyNoSymlinkEscape(dir string) error {
	realRoot, err := filepath.EvalSymlinks(p.rootDir)
	if err != nil {
		return err
	}
	realDir, err := filepath.EvalSymlinks(dir)
	if err != nil {
		return err
	}
	rel, err := filepath.Rel(realRoot, realDir)
	if err != nil || rel == ".." || strings.HasPrefix(rel, ".."+string(filepath.Separator)) || filepath.IsAbs(rel) {
		return ErrInvalidProject
	}
	return nil
}

// Checkpoint updates project.json atomically and compacts wal.log cleanly.
func (p *Project) Checkpoint(meta Metadata) error {
	if p == nil {
		return ErrInvalidProject
	}
	p.mu.Lock()
	defer p.mu.Unlock()
	if p.walFile == nil {
		return ErrInvalidProject
	}
	meta.FormatVersion = ProjectFormatVersion
	meta.LastWALSeq = p.nextSeq
	if err := p.writeJSONAtomic(filepath.Join(p.rootDir, "project.json"), meta); err != nil {
		return err
	}
	p.meta = meta

	syncErr := p.walFile.Sync()
	closeErr := p.walFile.Close()
	p.walFile = nil
	if err := errors.Join(syncErr, closeErr); err != nil {
		return err
	}

	walPath := filepath.Join(p.rootDir, "wal.log")
	f, err := os.OpenFile(walPath, os.O_CREATE|os.O_RDWR|os.O_TRUNC, 0o644)
	if err != nil {
		return err
	}
	if err := f.Sync(); err != nil {
		_ = f.Close()
		return err
	}
	p.walFile = f
	return nil
}

func (p *Project) recoverWAL() error {
	walPath := filepath.Join(p.rootDir, "wal.log")
	f, err := os.OpenFile(walPath, os.O_CREATE|os.O_RDWR, 0o644)
	if err != nil {
		return fmt.Errorf("project: open wal.log: %w", err)
	}

	entries, maxSeq, validEnd, err := scanWAL(bufio.NewReader(f), p.meta.LastWALSeq)
	if err != nil {
		_ = f.Close()
		return fmt.Errorf("project: read wal.log: %w", err)
	}
	info, err := f.Stat()
	if err != nil {
		_ = f.Close()
		return err
	}
	if info.Size() != validEnd {
		if err := f.Truncate(validEnd); err != nil {
			_ = f.Close()
			return fmt.Errorf("project: truncate corrupt wal tail: %w", err)
		}
		if err := f.Sync(); err != nil {
			_ = f.Close()
			return err
		}
	}
	if _, err := f.Seek(validEnd, io.SeekStart); err != nil {
		_ = f.Close()
		return err
	}

	p.walFile = f
	p.replayed = entries
	p.nextSeq = maxSeq
	return nil
}

// scanWAL distinguishes an incomplete trailing frame from an I/O failure.
// Only the former permits discarding bytes from the file.
func scanWAL(r io.Reader, checkpoint uint64) ([]WALEntry, uint64, int64, error) {
	var validEnd int64
	var entries []WALEntry
	maxSeq := checkpoint

	for {
		var hdr [walHeaderSize]byte
		if _, err := io.ReadFull(r, hdr[:]); err != nil {
			if errors.Is(err, io.EOF) || errors.Is(err, io.ErrUnexpectedEOF) {
				break
			}
			return nil, 0, 0, err
		}
		magic := binary.LittleEndian.Uint32(hdr[0:4])
		seq := binary.LittleEndian.Uint64(hdr[4:12])
		length := binary.LittleEndian.Uint32(hdr[12:16])
		expectedCRC := binary.LittleEndian.Uint32(hdr[16:20])
		if magic != walMagic || length == 0 || length > maxWALPayloadBytes {
			break
		}

		payload := make([]byte, length)
		if _, err := io.ReadFull(r, payload); err != nil {
			if errors.Is(err, io.EOF) || errors.Is(err, io.ErrUnexpectedEOF) {
				break
			}
			return nil, 0, 0, err
		}
		if crc32.ChecksumIEEE(payload) != expectedCRC {
			break
		}

		var entry WALEntry
		if err := json.Unmarshal(payload, &entry); err != nil {
			break
		}
		if entry.Seq != seq {
			break
		}
		if seq > checkpoint {
			entries = append(entries, entry)
		}
		if seq > maxSeq {
			maxSeq = seq
		}
		validEnd += int64(walHeaderSize) + int64(length)
	}

	return entries, maxSeq, validEnd, nil
}

func (p *Project) writeJSONAtomic(target string, v any) error {
	data, err := json.MarshalIndent(v, "", "  ")
	if err != nil {
		return err
	}
	data = append(data, '\n')

	dir := filepath.Dir(target)
	tmp, err := os.CreateTemp(dir, ".voidcast-*.tmp")
	if err != nil {
		return err
	}
	tmpPath := tmp.Name()
	cleanup := true
	defer func() {
		if cleanup {
			_ = os.Remove(tmpPath)
		}
	}()

	if _, err := tmp.Write(data); err != nil {
		_ = tmp.Close()
		return err
	}
	if err := tmp.Sync(); err != nil {
		_ = tmp.Close()
		return err
	}
	if err := tmp.Close(); err != nil {
		return err
	}
	if err := os.Rename(tmpPath, target); err != nil {
		return err
	}
	cleanup = false
	if runtime.GOOS != "windows" {
		if df, err := os.Open(dir); err == nil {
			syncErr := df.Sync()
			_ = df.Close()
			if syncErr != nil {
				return syncErr
			}
		}
	}
	return nil
}
