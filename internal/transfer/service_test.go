package transfer

import (
	"bytes"
	"context"
	"crypto/rand"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"io"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"sync/atomic"
	"testing"
	"time"

	"github.com/cloudflare/circl/sign/mldsa/mldsa65"
)

type fixture struct {
	payload []byte
	key     PublisherKey
	signed  manifest
	path    string
}

func makeFixture(t *testing.T, data []byte, url string) fixture {
	t.Helper()
	dir := t.TempDir()
	seed, pub := filepath.Join(dir, "publisher.key"), filepath.Join(dir, "studio.pub")
	source, path := filepath.Join(dir, "file.MOV"), filepath.Join(dir, "test.voidasset.json")
	if err := GenerateKeys(seed, pub); err != nil {
		t.Fatal(err)
	}
	if err := GenerateKeys(seed, pub); err == nil {
		t.Fatal("overwrote publisher keys")
	}
	if err := os.WriteFile(source, data, 0o600); err != nil {
		t.Fatal(err)
	}
	if err := SignFile(t.Context(), seed, source, url, path); err != nil {
		t.Fatal(err)
	}
	key, err := LoadPublicKey(pub)
	if err != nil {
		t.Fatal(err)
	}
	raw, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	m, err := verifyManifest(raw, key)
	if err != nil {
		t.Fatal(err)
	}
	expected := sha256.Sum256(data)
	if m.Asset.Extension != "mov" || m.Asset.SHA256 != hex.EncodeToString(expected[:]) || m.Asset.URL != url || m.Asset.Size != int64(len(data)) {
		t.Fatal("wrong manifest")
	}
	return fixture{data, key, m, path}
}

func (x fixture) newService(t *testing.T) *Service {
	t.Helper()
	s, ready, err := New(Config{
		Key: x.key, Cache: t.TempDir(), Workers: 4, DownloadIP: "127.0.0.1", LANIP: "0.0.0.0",
	})
	if err != nil || s.peer != nil || !strings.Contains(ready, "off") {
		t.Fatalf("default service: %s, %v", ready, err)
	}
	t.Cleanup(s.Close)
	return s
}

func TestTrustedManifest(t *testing.T) {
	x := makeFixture(t, []byte("asset"), "https://cdn.example/asset.mp4?x=1&y=2")
	raw := x.signed.encode()
	pub, _, err := mldsa65.GenerateKey(rand.Reader)
	if err != nil {
		t.Fatal(err)
	}
	other := PublisherKey{pub}
	if _, err := verifyManifest(raw, other); err == nil {
		t.Fatal("accepted different publisher")
	}
	for _, data := range [][]byte{
		[]byte("{}"), bytes.Repeat([]byte(" "), manifestLimit+1),
		bytes.Replace(raw, []byte(`"asset"`), []byte(`"key":"other","asset"`), 1),
		bytes.Replace(raw, []byte(`"asset"`), []byte(`"asset":{},"asset"`), 1),
		bytes.Replace(raw, []byte("cdn.example"), []byte("untrusted.example"), 1),
		bytes.Replace(raw, []byte("mov"), []byte("exe"), 1),
		bytes.Replace(raw, []byte("mov"), []byte("mp4"), 1),
	} {
		if _, err := verifyManifest(data, x.key); err == nil {
			t.Fatal("accepted modified manifest")
		}
	}
	a := x.signed.Asset
	for _, url := range []string{"http://cdn.example/x", "http://localhost/x", "file:///d:/x", "https://name@host/x", "https://foo.example/x#y"} {
		a.URL = url
		if a.validate() == nil {
			t.Errorf("accepted %q", url)
		}
	}
	for _, name := range []string{"", "../cache", "dll", "exe"} {
		n := x.signed.Asset
		n.Extension = name
		if n.validate() == nil {
			t.Fatalf("accepted extension %s", name)
		}
	}
}

func TestParallelAndSequential(t *testing.T) {
	data := bytes.Repeat([]byte("abcdEFGh"), 3*minChunk+15)
	for _, mode := range []string{"ranges", "ignored", "unsupported", "single"} {
		t.Run(mode, func(t *testing.T) {
			var served, ranged atomic.Int32
			ready := make(chan struct{})
			origin := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
				served.Add(1)
				if r.Header.Get("Range") != "" {
					n := ranged.Add(1)
					switch mode {
					case "ranges":
						if n == 1 {
							w.Header().Set("Content-Type", "application/octet-stream")
						}
						if n == 4 {
							close(ready)
						}
						if n >= 2 {
							select {
							case <-ready:
							case <-time.After(3 * time.Second):
								t.Error("chunks not fetched concurrently")
							}
						}
						http.ServeContent(w, r, "clip.mov", time.Time{}, bytes.NewReader(data))
						return
					case "unsupported":
						w.WriteHeader(416)
						return
					case "single":
						t.Error("unexpected Range")
					}
				}
				_, _ = w.Write(data)
			}))
			defer origin.Close()
			x := makeFixture(t, data, origin.URL+"/video")
			s := x.newService(t)
			if mode == "single" {
				s.workers = 1
			}
			var last int64
			res, err := s.Fetch(t.Context(), x.path, func(source string, done, size int64) {
				if source != "origin" || done <= last || size != int64(len(data)) || done > size {
					t.Error("invalid progress")
				}
				last = done
			})
			if err != nil || last != int64(len(data)) || res.Source != "origin" {
				t.Fatalf("fetch: %v, %d", err, last)
			}
			got, err := os.ReadFile(res.Path)
			if err != nil || !bytes.Equal(data, got) || filepath.Base(res.Path) != x.signed.Asset.filename() {
				t.Fatal("incorrect cache entry")
			}
			cache, err := s.Fetch(t.Context(), x.path, nil)
			if err != nil || cache.Source != "cache" {
				t.Fatalf("cache: %v %v", cache, err)
			}
			expected := map[string]int32{"ranges": 4, "ignored": 1, "unsupported": 2, "single": 1}[mode]
			if served.Load() != expected {
				t.Errorf("origin requests %d, expected %d", served.Load(), expected)
			}
			if err := os.WriteFile(res.Path, make([]byte, len(data)), 0o600); err != nil {
				t.Fatal(err)
			}
			// Revalidate every cache hit, even if the byte count still matches.
			s.workers = 1
			repaired, err := s.Fetch(t.Context(), x.path, nil)
			if err != nil || repaired.Source != "origin" {
				t.Fatalf("repair: %v", err)
			}
		})
	}
}

func TestInvalidContentAndRedirects(t *testing.T) {
	data := bytes.Repeat([]byte("a"), 2*minChunk)
	for _, mode := range []string{"tamper", "short", "extra", "range", "redirect"} {
		t.Run(mode, func(t *testing.T) {
			origin := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
				if r.URL.Path == "/other" {
					t.Error("redirect followed")
				}
				switch mode {
				case "tamper":
					_, _ = io.Copy(w, bytes.NewReader(bytes.Repeat([]byte("b"), len(data))))
				case "short":
					_, _ = w.Write(data[:70])
				case "extra":
					w.(http.Flusher).Flush()
					_, _ = w.Write(append(data, '!'))
				case "range":
					w.Header().Set("Content-Range", "bytes 1-2/3")
					w.WriteHeader(206)
				case "redirect":
					http.Redirect(w, r, "/other", http.StatusFound)
				}
			}))
			defer origin.Close()
			x := makeFixture(t, data, origin.URL+"/video?signature=private")
			s := x.newService(t)
			if _, err := s.Fetch(t.Context(), x.path, nil); err == nil || strings.Contains(err.Error(), "private") {
				t.Fatalf("expected sanitized failure, got %v", err)
			}
			files, err := os.ReadDir(s.cache)
			if err != nil || len(files) != 0 {
				t.Fatal("failed download left data")
			}
		})
	}
}

func TestUntrustedManifestNeverFetches(t *testing.T) {
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) { t.Error("fetched unsigned media") }))
	defer srv.Close()
	x := makeFixture(t, []byte("test"), srv.URL)
	s := x.newService(t)
	x.signed.Asset.Size++
	raw, _ := json.Marshal(x.signed)
	if err := os.WriteFile(x.path, raw, 0o600); err != nil {
		t.Fatal(err)
	}
	if _, err := s.Fetch(context.Background(), x.path, nil); err == nil {
		t.Fatal("accepted signature for another size")
	}
}
