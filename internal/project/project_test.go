package project

import (
	"encoding/binary"
	"errors"
	"os"
	"path/filepath"
	"testing"
)

func TestProjectDirectoryWALAndCrashRecovery(t *testing.T) {
	projDir := filepath.Join(t.TempDir(), "FestivalShow.voidproj")

	p, err := OpenOrCreate(projDir, "FestivalShow")
	if err != nil {
		t.Fatalf("OpenOrCreate failed: %v", err)
	}

	for _, sub := range []string{"project.json", "decks/default.json", "graph/main.json", "outputs/routing.json", "wal.log"} {
		if _, err := os.Stat(filepath.Join(projDir, sub)); err != nil {
			t.Fatalf("missing project file %q: %v", sub, err)
		}
	}

	e1, err := p.AppendWAL("clip.trigger", []byte(`{"deck":0,"slot":3}`))
	if err != nil {
		t.Fatalf("AppendWAL 1: %v", err)
	}
	e2, err := p.AppendWAL("layer.opacity", []byte(`{"layer":1,"val":0.85}`))
	if err != nil {
		t.Fatalf("AppendWAL 2: %v", err)
	}
	if e1.Seq != 1 || e2.Seq != 2 {
		t.Fatalf("unexpected WAL sequences: %d, %d", e1.Seq, e2.Seq)
	}
	if err := p.Close(); err != nil {
		t.Fatalf("Close: %v", err)
	}

	// Simulate sudden power loss mid-write by appending partial garbage to wal.log.
	walPath := filepath.Join(projDir, "wal.log")
	beforeInfo, err := os.Stat(walPath)
	if err != nil {
		t.Fatal(err)
	}
	f, err := os.OpenFile(walPath, os.O_WRONLY|os.O_APPEND, 0o644)
	if err != nil {
		t.Fatal(err)
	}
	if _, err := f.Write([]byte{0x4C, 0x57, 0x43, 0x56, 0x03, 0x00, 0x00, 0x00, 0xFF, 0x01}); err != nil {
		t.Fatal(err)
	}
	_ = f.Close()

	// Reopen project: must recover entries 1 and 2 and truncate the corrupt tail.
	recovered, err := OpenOrCreate(projDir, "FestivalShow")
	if err != nil {
		t.Fatalf("recovery OpenOrCreate failed: %v", err)
	}
	defer recovered.Close()

	entries := recovered.ReplayedEntries()
	if len(entries) != 2 || entries[0].Op != "clip.trigger" || entries[1].Op != "layer.opacity" {
		t.Fatalf("unexpected replayed entries: %+v", entries)
	}

	afterInfo, err := os.Stat(walPath)
	if err != nil {
		t.Fatal(err)
	}
	if afterInfo.Size() != beforeInfo.Size() {
		t.Fatalf("corrupt WAL tail not truncated: size=%d, want=%d", afterInfo.Size(), beforeInfo.Size())
	}

	// Appending after recovery continues monotonically at Seq 3.
	e3, err := recovered.AppendWAL("bpm.set", []byte(`{"bpm":128}`))
	if err != nil {
		t.Fatalf("AppendWAL after recovery: %v", err)
	}
	if e3.Seq != 3 {
		t.Fatalf("post-recovery Seq = %d, want 3", e3.Seq)
	}

	// Atomic module write.
	if err := recovered.SaveModuleAtomic("outputs/routing.json", map[string]any{"outputs": []string{"HDMI-1"}}); err != nil {
		t.Fatalf("SaveModuleAtomic: %v", err)
	}
	// Overwrite existing file again (verifies Windows MOVEFILE_REPLACE_EXISTING behavior).
	if err := recovered.SaveModuleAtomic("outputs/routing.json", map[string]any{"outputs": []string{"HDMI-2"}}); err != nil {
		t.Fatalf("SaveModuleAtomic overwrite: %v", err)
	}
}

func TestProjectPathTraversalAndWALOOMGuard(t *testing.T) {
	projDir := filepath.Join(t.TempDir(), "SafeShow.voidproj")
	p, err := OpenOrCreate(projDir, "SafeShow")
	if err != nil {
		t.Fatalf("OpenOrCreate failed: %v", err)
	}
	defer p.Close()

	for _, badPath := range []string{
		"",
		".",
		"..",
		"../escape.json",
		"decks/../../escape.json",
		"/abs.json",
		`\abs.json`,
		"C:drive-relative.json",
		"bad\x00.json",
		"wal.log",
		"project.json",
	} {
		if err := p.SaveModuleAtomic(badPath, map[string]any{"x": 1}); !errors.Is(err, ErrInvalidProject) {
			t.Fatalf("SaveModuleAtomic(%q) = %v, want ErrInvalidProject", badPath, err)
		}
	}

	// Oversized WAL entry (>16MiB) must be rejected without advancing nextSeq.
	huge := make([]byte, maxWALPayloadBytes+1)
	if _, err := p.AppendWAL("huge.op", huge); err == nil {
		t.Fatal("expected oversized AppendWAL to fail")
	}
	next, err := p.AppendWAL("ok.op", []byte(`{}`))
	if err != nil {
		t.Fatalf("AppendWAL after rejected oversized write: %v", err)
	}
	if next.Seq != 1 {
		t.Fatalf("Seq after failed append = %d, want 1", next.Seq)
	}

	// Checkpoint updates LastWALSeq and compacts wal.log.
	meta := p.Metadata()
	meta.TargetFPS = 120
	if err := p.Checkpoint(meta); err != nil {
		t.Fatalf("Checkpoint failed: %v", err)
	}
	if err := p.Close(); err != nil {
		t.Fatalf("Close failed: %v", err)
	}

	// Simulate corrupt huge length prefix (0xFFFFFFFF) in wal.log -> must NOT OOM and must truncate cleanly.
	walPath := filepath.Join(projDir, "wal.log")
	var badHdr [walHeaderSize]byte
	binary.LittleEndian.PutUint32(badHdr[0:4], walMagic)
	binary.LittleEndian.PutUint64(badHdr[4:12], 2)
	binary.LittleEndian.PutUint32(badHdr[12:16], 0xFFFFFFFF)
	binary.LittleEndian.PutUint32(badHdr[16:20], 0x12345678)
	if err := os.WriteFile(walPath, badHdr[:], 0o644); err != nil {
		t.Fatal(err)
	}

	reopened, err := OpenOrCreate(projDir, "SafeShow")
	if err != nil {
		t.Fatalf("reopen after corrupt huge WAL prefix failed: %v", err)
	}
	defer reopened.Close()
	if got := reopened.Metadata().TargetFPS; got != 120 {
		t.Fatalf("TargetFPS = %d, want 120", got)
	}
	if st, err := os.Stat(walPath); err != nil || st.Size() != 0 {
		t.Fatalf("corrupt huge WAL entry not truncated: size=%d err=%v", st.Size(), err)
	}
}
