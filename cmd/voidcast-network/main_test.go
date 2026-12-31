package main

import (
	"bytes"
	"encoding/json"
	"errors"
	"github.com/LaokeQwQ/VoidCast-Community-Ver/internal/media/ndi"
	"github.com/LaokeQwQ/VoidCast-Community-Ver/internal/netadapters"
	"io"
	"net/netip"
	"os"
	"path/filepath"
	"testing"
	"testing/synctest"
	"time"
)

func TestSendDimensionsValidatedBeforeAdaptersOrSDK(t *testing.T) {
	stop := errors.New("adapter fixture")
	adapters := func() ([]netadapters.Adapter, error) { return nil, stop }
	for _, args := range [][]string{
		{"--send-ndi"}, {"--send-ndi", "--width=768", "--height=432"},
		{"--send-ndi", "--width=1280", "--height=720"},
		{"--send-ndi", "--width=1920", "--height=1080"},
		{"--height=2160", "--send-ndi", "--width=3840"},
		{"--send-ndi", "--width=1920", "--height=720"},
		{"--send-ndi", "--width=2048", "--height=1152"},
		{"--send-ndi", "--width=1080", "--height=1920"},
	} {
		if err := runWithAdapters(args, nil, io.Discard, adapters); !errors.Is(err, stop) {
			t.Errorf("%v: expected valid options, got %v", args, err)
		}
	}
	for _, args := range [][]string{
		{"--send-ndi", "--width=768"}, {"--send-ndi", "--height=432"},
		{"--send-ndi", "--width=-1", "--height=432"},
		{"--send-ndi", "--width=1919", "--height=720"},
		{"--send-ndi", "--width=8192", "--height=1081"},
		{"--send-ndi", "--width=640", "--height=63"},
		{"--list", "--width=768", "--height=432"},
		{"--probe-ndi", "--width=768", "--height=432"},
	} {
		if err := runWithAdapters(args, nil, io.Discard, adapters); err == nil || errors.Is(err, stop) {
			t.Errorf("%v: did not reject before enumeration: %v", args, err)
		}
	}
}

func TestSenderHandshakeReportsExactProgramSize(t *testing.T) {
	var buf bytes.Buffer
	size := ndi.ProgramSize{Width: 3840, Height: 2160}
	if err := senderReady(&buf, size, false); err != nil {
		t.Fatal(err)
	}
	var result struct {
		Width, Height int
		Available     bool `json:"ndi_available"`
		Message       string
	}
	if err := json.Unmarshal(buf.Bytes(), &result); err != nil || result.Width != size.Width ||
		result.Height != size.Height || !result.Available || result.Message != "VoidCast Program" {
		t.Fatalf("unexpected NDI handshake: %q, %v", buf.String(), err)
	}
}

func TestListAndConfigureWithoutSDK(t *testing.T) {
	t.Setenv(ndi.EnvRuntimeDirV6, "")
	t.Setenv(ndi.EnvRuntimeDirV5, "")
	t.Setenv("NDI_CONFIG_DIR", "unrelated")
	// Do not enumerate the developer machine's interfaces or use a vendor SDK.
	run := func(args []string, in io.Reader, out io.Writer) error {
		return runWithServices(args, in, out, func() ([]netadapters.Adapter, error) {
			return []netadapters.Adapter{{Name: "Fixture", IP: netip.MustParseAddr("192.0.2.5"), Prefix: 24, Index: 3}}, nil
		}, func() (ndi.RuntimeInfo, error) { return ndi.RuntimeInfo{}, ndi.ErrRuntimeNotFound })
	}
	var buf bytes.Buffer
	if err := run([]string{"--list"}, nil, &buf); err != nil {
		t.Fatal(err)
	}
	var result struct {
		Adapters  []netadapters.Adapter `json:"adapters"`
		Available bool                  `json:"ndi_available"`
	}
	if err := json.Unmarshal(buf.Bytes(), &result); err != nil || result.Available || len(result.Adapters) != 1 || result.Adapters[0].Name != "Fixture" {
		t.Fatalf("list: %s, %v", buf.String(), err)
	}
	dir := t.TempDir()
	if err := run([]string{"--ndi-ip", "0.0.0.0", "--config-dir", dir}, nil, &buf); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(filepath.Join(dir, "ndi-config.v1.json")); err != nil {
		t.Fatal(err)
	}
	if os.Getenv("NDI_CONFIG_DIR") != "unrelated" {
		t.Fatal("changed environment for a profile-only operation")
	}
	if err := run([]string{"--ndi-ip", "239.0.0.1", "--config-dir", dir}, nil, &buf); err == nil {
		t.Fatal("accepted non-local IP")
	}
	if err := run([]string{"--probe-ndi", "--config-dir", dir}, nil, &buf); err != ndi.ErrRuntimeNotFound {
		t.Fatalf("expected missing runtime, got %v", err)
	}
}

type testSender struct {
	supported bool
	samples   []int32
}

func (s testSender) SendSizedWithStatus(_ io.Reader, _ ndi.ProgramSize, ready func(bool) error, counts chan<- int32) error {
	active := s.supported && counts != nil
	if err := ready(active); err != nil {
		return err
	}
	if active {
		for _, n := range s.samples {
			counts <- n
		}
	}
	return nil
}

func TestSenderNegotiatesConnectionCountsAndKeepsLegacyHeader(t *testing.T) {
	for _, tc := range []struct {
		env          string
		sdk, enabled bool
	}{{"", true, false}, {"0", true, false}, {"true", true, false}, {"1", false, false}, {"1", true, true}} {
		t.Setenv("VOIDCAST_NDI_TX_STATUS", tc.env)
		var buf bytes.Buffer
		started := false
		sdk := testSender{tc.sdk, []int32{0, 2, -1, 1}}
		if err := sendProgram(nil, &buf, sdk, ndi.ProgramSize{Width: 64, Height: 64}, func() { started = true }); err != nil || !started {
			t.Fatalf("handshake: started=%t err=%v", started, err)
		}
		first, tail, ok := bytes.Cut(buf.Bytes(), []byte{'\n'})
		var header map[string]any
		if !ok || json.Unmarshal(first, &header) != nil || header["message"] != "VoidCast Program" || header["ndi_available"] != true {
			t.Fatalf("bad handshake: %q", first)
		}
		if !tc.enabled {
			if _, sent := header["tx_status"]; sent || len(tail) > 0 {
				t.Fatalf("%+v: changed legacy wire: %q", tc, buf.Bytes())
			}
		} else if header["tx_status"] != true || string(tail) != "{\"receivers\":0}\n{\"receivers\":2}\n{\"receivers\":null}\n{\"receivers\":1}\n" {
			t.Fatalf("incorrect status stream: %q", buf.Bytes())
		}
	}
}

type statusPipe struct {
	writes int
	block  chan struct{}
}

func (w *statusPipe) Write(b []byte) (int, error) {
	w.writes++
	if w.writes == 1 {
		return len(b), nil
	}
	if w.block != nil {
		<-w.block
	}
	return 0, io.ErrClosedPipe
}

func TestSenderStatusCannotBlockShutdownOrFailVideo(t *testing.T) {
	t.Setenv("VOIDCAST_NDI_TX_STATUS", "1")
	synctest.Test(t, func(t *testing.T) {
		for _, block := range []chan struct{}{nil, make(chan struct{})} {
			pipe := &statusPipe{block: block}
			start := time.Now()
			err := sendProgram(nil, pipe, testSender{true, []int32{1}}, ndi.ProgramSize{Width: 64, Height: 64}, func() {})
			if block != nil {
				close(block)
			}
			synctest.Wait()
			if err != nil || pipe.writes != 2 || time.Since(start) > 250*time.Millisecond {
				t.Fatalf("status stopped sender: %v, writes=%d, took=%v", err, pipe.writes, time.Since(start))
			}
		}
	})
}
