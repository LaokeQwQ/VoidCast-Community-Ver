package project

import (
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
}
