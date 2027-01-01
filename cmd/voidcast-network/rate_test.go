package main

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"io"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/LaokeQwQ/VoidCast-Community-Ver/internal/media/ndi"
	"github.com/LaokeQwQ/VoidCast-Community-Ver/internal/netadapters"
)

func TestRateRequiresExplicitExclusiveDimensions(t *testing.T) {
	in, ctrl := io.Pipe()
	defer ctrl.Close()
	defer in.Close()
	stop := errors.New("runtime discovery requested")
	run := func(args ...string) error {
		return runWithServices(args, in, io.Discard, func() ([]netadapters.Adapter, error) {
			t.Fatal("must not enumerate adapters")
			return nil, nil
		}, func() (ndi.RuntimeInfo, error) { return ndi.RuntimeInfo{}, stop })
	}
	for _, args := range [][]string{
		{"--test-ndi", "--width", "1920", "--height", "1080"},
		{"--height=2160", "--test-ndi", "--width=4096"},
	} {
		if err := run(args...); !errors.Is(err, stop) {
			t.Errorf("%v: %v", args, err)
		}
	}
	valid := []string{"--test-ndi", "--width=1280", "--height=720"}
	for _, args := range [][]string{
		{"--test-ndi"}, {"--test-ndi", "--width=1280"}, {"--test-ndi=false", "--width=640", "--height=360"},
		{"--test-ndi", "--width=8192", "--height=8192"},
		{"--test-ndi", "--width=1919", "--height=1080"},
		{"--test-ndi", "--width=62", "--height=64"},
		append(valid, "--config-dir="+t.TempDir()), append(valid, "--ndi-ip=127.0.0.1"),
		append(valid, "--test-ndi"), append(valid, "--width=1920"), append(valid, "--source-id="),
		append(valid, "--list"), append(valid, "--probe-ndi"), append(valid, "--send-ndi"),
		append(valid, "--list-ndi"), append(valid, "--receive-ndi"), append(valid, "--send-ndi=false"),
	} {
		if err := run(args...); err == nil || errors.Is(err, stop) {
			t.Errorf("%v accepted: %v", args, err)
		}
	}
}

func TestRateControlAndWire(t *testing.T) {
	t.Setenv("VOIDCAST_NDI_TX_STATUS", "1")
	for _, mode := range []string{"success", "error", "eof", "byte"} {
		t.Run(mode, func(t *testing.T) {
			in, control := io.Pipe()
			defer in.Close()
			defer control.Close()
			var out bytes.Buffer
			var profile string
			failure := errors.New("SDK initialization failed")
			err := testNDI(in, &out, func(ctx context.Context, dir string) (ndi.RateResult, error) {
				profile = dir
				if err := os.WriteFile(filepath.Join(dir, "ndi-config.v1.json"), []byte("{}"), 0600); err != nil {
					t.Fatal(err)
				}
				switch mode {
				case "eof":
					control.Close()
					<-ctx.Done()
				case "byte":
					control.Write([]byte{1})
					<-ctx.Done()
				case "error":
					return ndi.RateResult{}, failure
				}
				return ndi.RateResult{Version: 1, Width: 1920, Height: 1080, TargetFPS: 60, Sent: 360, Received: 360, ElapsedMS: 6000, SendFPS: 60, ReceiveFPS: 60, P95MS: 2.3, RawMbps: 3981.312}, nil
			})
			if _, stat := os.Stat(profile); !errors.Is(stat, os.ErrNotExist) {
				t.Fatal("profile not removed", stat)
			}
			if mode == "error" {
				if !errors.Is(err, failure) || out.Len() != 0 {
					t.Fatal("invalid failure", err, out.String())
				}
				return
			}
			if err != nil {
				t.Fatal(err)
			}
			if mode != "success" {
				if out.Len() != 0 {
					t.Fatal("result after cancellation", out.String())
				}
				return
			}
			var got map[string]float64
			keys := strings.Fields("version width height target_fps sent received missing repeats elapsed_ms send_fps receive_fps p95_ms raw_mbps")
			if json.Unmarshal(out.Bytes(), &got) != nil || len(got) != len(keys) || bytes.Count(out.Bytes(), []byte{'\n'}) != 1 {
				t.Fatalf("invalid result: %s", out.String())
			}
			for _, k := range keys {
				if _, ok := got[k]; !ok {
					t.Error("missing key", k)
				}
			}
		})
	}
}
