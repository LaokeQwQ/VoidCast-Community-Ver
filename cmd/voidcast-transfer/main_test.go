package main

import (
	"encoding/hex"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"

	"github.com/LaokeQwQ/VoidCast-Community-Ver/internal/transfer"
)

func TestInlineManifestHandshake(t *testing.T) {
	for _, flags := range [][]string{nil, {"--require-inline-manifest=false"}} {
		dir := t.TempDir()
		cache := filepath.Join(dir, "cache")
		args := append(flags, "--cache", cache, "--public-key", filepath.Join(dir, "not-opened.pub"))
		if err := run(args, strings.NewReader(""), io.Discard); err == nil || !strings.Contains(err.Error(), "--require-inline-manifest") {
			t.Fatalf("expected protocol mismatch before loading the key: %v", err)
		}
		if _, err := os.Stat(cache); !os.IsNotExist(err) {
			t.Fatal("opened cache before handshake")
		}
	}
}

func TestInlineManifestJob(t *testing.T) {
	for _, value := range []string{"00", "fF", "a012FE", strings.Repeat("Af", 16<<10)} {
		raw, ok := decodeJob(` { "manifest_hex" : "` + value + `" } `)
		if !ok || hex.EncodeToString(raw) != strings.ToLower(value) {
			t.Fatalf("rejected %d hex characters", len(value))
		}
	}
	for _, job := range []string{
		"", `{}`, `null`, `[]`, `{"manifest":"sample.voidasset.json"}`, `{"manifest_hex":null}`,
		`{"manifest_hex":""}`, `{"manifest_hex":0}`, `{"manifest_hex":"a"}`, `{"manifest_hex":"ax"}`,
		`{"manifest_hex":"ff","manifest_hex":"00"}`, `{"manifest_hex":"ff","manifest":"ignored"}`,
		`{"MANIFEST_HEX":"ff"}`, `{"manifest_hex":"ff"}{}`, `{"manifest_hex":"` + strings.Repeat("00", (16<<10)+1) + `"}`,
	} {
		if data, ok := decodeJob(job); ok || data != nil {
			t.Fatalf("accepted an invalid %d byte request", len(job))
		}
	}
}

func TestStudioPipe(t *testing.T) {
	for _, shutdown := range []bool{false, true} {
		title := "download"
		if shutdown {
			title = "cancel"
		}
		t.Run(title, func(t *testing.T) {
			dir := t.TempDir()
			media := filepath.Join(dir, "media.png")
			manifest := filepath.Join(dir, "同名素材.voidasset.json")
			private, pub := filepath.Join(dir, "publisher.key"), filepath.Join(dir, "transfer.pub")
			raw, err := os.ReadFile("../../assets/samples/stage_monolith_still.png")
			if err != nil {
				t.Fatal(err)
			}
			if err := os.WriteFile(media, raw, 0o600); err != nil {
				t.Fatal(err)
			}
			if err := transfer.GenerateKeys(private, pub); err != nil {
				t.Fatal(err)
			}
			started := make(chan struct{}, 4)
			srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
				started <- struct{}{}
				if shutdown {
					select {
					case <-r.Context().Done():
					case <-time.After(5 * time.Second):
						t.Error("origin not canceled")
					}
					return
				}
				_, _ = w.Write(raw)
			}))
			defer srv.Close()
			if err := transfer.SignFile(t.Context(), private, media, srv.URL, manifest); err != nil {
				t.Fatal(err)
			}
			cache := filepath.Join(dir, "cache")
			args := []string{"--require-inline-manifest", "--require-format", "v2:ML-DSA-65", "--cache", cache, "--workers", "4", "--download-ip", "0.0.0.0", "--lan-ip", "0.0.0.0", "--public-key", pub}
			in, send := io.Pipe()
			defer send.Close()
			out, write := io.Pipe()
			defer out.Close()
			exited := make(chan error, 1)
			go func() {
				err := run(args, in, write)
				write.CloseWithError(err)
				exited <- err
			}()
			decoder := json.NewDecoder(out)
			read := func() event {
				t.Helper()
				var e event
				if err := decoder.Decode(&e); err != nil {
					t.Fatal(err)
				}
				return e
			}
			if e := read(); e.Event != "ready" || !strings.Contains(e.Message, "off") {
				t.Fatalf("startup: %+v", e)
			}
			if _, err := io.WriteString(send, "{}\n"); err != nil {
				t.Fatal(err)
			}
			if e := read(); e.Event != "error" {
				t.Fatal("expected bad request feedback")
			}
			// A valid local path is not a pipe message. Only the byte snapshot
			// should remain usable after the selected file has gone away.
			if err := json.NewEncoder(send).Encode(map[string]string{"manifest": manifest}); err != nil {
				t.Fatal(err)
			}
			if e := read(); e.Event != "error" || !strings.Contains(e.Message, "manifest_hex") {
				t.Fatalf("legacy path was not rejected: %+v", e)
			}
			data, err := os.ReadFile(manifest)
			if err != nil {
				t.Fatal(err)
			}
			if err := os.Remove(manifest); err != nil {
				t.Fatal(err)
			}
			request := func() {
				t.Helper()
				if err := json.NewEncoder(send).Encode(map[string]string{"manifest_hex": hex.EncodeToString(data)}); err != nil {
					t.Fatal(err)
				}
			}
			request()
			select {
			case <-started:
			case <-time.After(3 * time.Second):
				t.Fatal("no request")
			}
			if !shutdown {
				for e := read(); ; e = read() {
					if e.Event == "progress" {
						continue
					}
					if e.Event != "done" || e.Source != "origin" || e.Size != int64(len(raw)) || !filepath.IsAbs(e.Path) || filepath.Ext(e.Path) != ".png" {
						t.Fatalf("unexpected event %+v", e)
					}
					break
				}
				request()
				if e := read(); e.Source != "cache" || e.Event != "done" {
					t.Fatalf("expected cache hit, got %+v", e)
				}
			}
			send.Close()
			select {
			case err := <-exited:
				if err != nil {
					t.Fatal(err)
				}
			case <-time.After(2 * time.Second):
				t.Fatal("child did not exit on stdin EOF")
			}
			if shutdown {
				files, err := os.ReadDir(cache)
				if err != nil || len(files) != 0 {
					t.Fatal("cancellation left temporary files")
				}
			}
		})
	}
}

func TestEOFWithUnreadStatusPipe(t *testing.T) {
	dir := t.TempDir()
	pub := filepath.Join(dir, "transfer.pub")
	if err := transfer.GenerateKeys(filepath.Join(dir, "private.key"), pub); err != nil {
		t.Fatal(err)
	}
	in, send := io.Pipe()
	out, write := io.Pipe()
	defer out.Close()
	done := make(chan error, 1)
	go func() {
		done <- run([]string{"--require-inline-manifest", "--public-key", pub, "--cache", dir}, in, write)
	}()
	// No reads from stdout. Closing stdin must still terminate the service.
	send.Close()
	select {
	case err := <-done:
		if err != nil {
			t.Fatal(err)
		}
	case <-time.After(2 * time.Second):
		t.Fatal("unread status kept process alive")
	}
}

func TestStudioFormatAndErrors(t *testing.T) {
	for _, tc := range []struct {
		err  error
		code string
	}{
		{transfer.ErrPublisherKey, "publisher_key"}, {transfer.ErrManifestVersion, "manifest_version"}, {transfer.ErrMediaSignature, "media_signature"}, {io.EOF, ""},
	} {
		e := failure(fmt.Errorf("test: %w", tc.err))
		if e.Event != "error" || e.Code != tc.code || e.Message == "" {
			t.Fatalf("wrong event: %+v", e)
		}
	}
	if err := run([]string{"--require-format", "v1"}, strings.NewReader(""), io.Discard); err == nil || !strings.Contains(err.Error(), "v2:ML-DSA-65") {
		t.Fatalf("unexpected format error: %v", err)
	}
}

func TestFormatProbeIsOffline(t *testing.T) {
	var output strings.Builder
	if err := run([]string{"--print-format"}, nil, &output); err != nil || output.String() != "v2:ML-DSA-65\n" {
		t.Fatalf("format probe %q: %v", output.String(), err)
	}
	if err := run([]string{"--print-format", "--p2p"}, nil, io.Discard); err == nil {
		t.Fatal("probe accepted an operational flag")
	}
}
