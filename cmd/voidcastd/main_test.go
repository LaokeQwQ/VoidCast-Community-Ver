package main

import (
	"bytes"
	"strings"
	"testing"
)

func TestDaemonCLIModesAndRedlines(t *testing.T) {
	var out, errBuf bytes.Buffer
	if code := run([]string{"--version"}, &out, &errBuf); code != 0 {
		t.Fatalf("--version exit=%d stderr=%s", code, errBuf.String())
	}
	if !strings.Contains(out.String(), "voidcastd") || !strings.Contains(out.String(), "0x00010000") {
		t.Fatalf("unexpected --version output: %q", out.String())
	}

	out.Reset()
	errBuf.Reset()
	if code := run([]string{"--check-redlines"}, &out, &errBuf); code != 0 {
		t.Fatalf("--check-redlines exit=%d stderr=%s", code, errBuf.String())
	}
	if !strings.Contains(out.String(), "redlines OK") ||
		!strings.Contains(out.String(), "Deck=8Lx64Cx8D") ||
		!strings.Contains(out.String(), "Mod=256Slots") ||
		!strings.Contains(out.String(), "ProDJLink") ||
		!strings.Contains(out.String(), "StageLinQ") ||
		!strings.Contains(out.String(), "AbletonLinkSidecar") ||
		!strings.Contains(out.String(), "SMPTE") ||
		!strings.Contains(out.String(), "UserMIDILearn") ||
		!strings.Contains(out.String(), "APC40Map") {
		t.Fatalf("unexpected --check-redlines output: %q", out.String())
	}

	out.Reset()
	errBuf.Reset()
	if code := run([]string{"--mode=authoring"}, &out, &errBuf); code != 0 {
		t.Fatalf("--mode=authoring exit=%d stderr=%s", code, errBuf.String())
	}
	if !strings.Contains(out.String(), "mode=authoring") {
		t.Fatalf("unexpected authoring output: %q", out.String())
	}

	out.Reset()
	errBuf.Reset()
	if code := run([]string{"--mode=invalid"}, &out, &errBuf); code != 2 {
		t.Fatalf("--mode=invalid exit=%d, want 2", code)
	}
}
