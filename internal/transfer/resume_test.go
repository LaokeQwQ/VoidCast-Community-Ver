package transfer

import (
	"bytes"
	"context"
	"errors"
	"fmt"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"sync/atomic"
	"testing"
	"time"
)

// A dropped HTTP connection is not an explicit user cancellation. Only a
// contiguous prefix may survive, never the final cache entry or a LAN receipt.
func TestRetryResumesOnlyDurablePrefix(t *testing.T) {
	data := bytes.Repeat([]byte("clip-content"), minChunk/3)
	cut := minChunk + 13
	for _, mode := range []string{"resume", "ignore", "416", "corrupt"} {
		t.Run(mode, func(t *testing.T) {
			var calls atomic.Int32
			origin := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
				nr := calls.Add(1)
				switch nr {
				case 1:
					w.Header().Set("Content-Length", fmt.Sprint(len(data)))
					_, _ = w.Write(data[:cut])
					return
				case 2:
					if got, want := r.Header.Get("Range"), fmt.Sprintf("bytes=%d-%d", cut, len(data)-1); got != want {
						t.Errorf("retry Range = %q, want %q", got, want)
					}
					if mode == "ignore" {
						_, _ = w.Write(data)
						return
					}
					if mode == "416" {
						w.WriteHeader(http.StatusRequestedRangeNotSatisfiable)
						return
					}
				default:
					if nr > 3 || r.Header.Get("Range") != "" {
						t.Error("expected at most one clean retry")
					}
				}
				http.ServeContent(w, r, "clip.mov", time.Time{}, bytes.NewReader(data))
			}))
			defer origin.Close()
			x := makeFixture(t, data, origin.URL+"/a")
			s := x.newService(t)
			s.workers = 1
			if _, err := s.Fetch(t.Context(), x.path, nil); err == nil {
				t.Fatal("expected interrupted transfer")
			}
			s.Close()
			files, err := os.ReadDir(s.cache)
			if err != nil || len(files) != 1 || filepath.Ext(files[0].Name()) != ".part" {
				t.Fatalf("expected one partial entry: %v %v", files, err)
			}
			part := filepath.Join(s.cache, files[0].Name())
			prefix, err := os.ReadFile(part)
			if err != nil || !bytes.Equal(prefix, data[:cut]) {
				t.Fatalf("invalid prefix: %v, %d", err, len(prefix))
			}
			if mode == "corrupt" {
				prefix[0] ^= 1
				if err := os.WriteFile(part, prefix, 0o600); err != nil {
					t.Fatal(err)
				}
			}
			// A different helper process can resume with the same cache.
			next, _, err := New(Config{Cache: s.cache, Key: x.key, Workers: 1, DownloadIP: "127.0.0.1", LANIP: "0.0.0.0"})
			if err != nil {
				t.Fatal(err)
			}
			defer next.Close()
			var progress int64
			res, err := next.Fetch(t.Context(), x.path, func(_ string, n, size int64) {
				if n > size || size != int64(len(data)) {
					t.Errorf("bad progress %d/%d", n, size)
				}
				progress = n
			})
			if err != nil || res.Source != "origin" || progress != int64(len(data)) {
				t.Fatalf("resume: %+v %v, progress %d", res, err, progress)
			}
			got, err := os.ReadFile(res.Path)
			if err != nil || !bytes.Equal(got, data) {
				t.Fatal("incorrect final cache entry")
			}
			expected := int32(2)
			if mode == "416" || mode == "corrupt" {
				expected = 3
			}
			if _, err := os.Stat(part); !errors.Is(err, os.ErrNotExist) || calls.Load() != expected {
				t.Fatalf("stale part or unnecessary retry: %v, %d calls", err, calls.Load())
			}
		})
	}
}

func TestCancelAfterProgressLeavesNoPartialOrReceipt(t *testing.T) {
	data := bytes.Repeat([]byte("x"), 2*minChunk)
	ctx, cancel := context.WithCancel(t.Context())
	defer cancel()
	origin := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("Content-Length", fmt.Sprint(len(data)))
		_, _ = w.Write(data[:minChunk])
		w.(http.Flusher).Flush()
		select {
		case <-r.Context().Done():
		case <-time.After(3 * time.Second):
			t.Error("client did not cancel")
		}
	}))
	defer origin.Close()
	x := makeFixture(t, data, origin.URL)
	s := x.newService(t)
	s.workers = 1
	_, err := s.Fetch(ctx, x.path, func(_ string, _, _ int64) { cancel() })
	if !errors.Is(err, context.Canceled) {
		t.Fatalf("cancel returned %v", err)
	}
	if files, err := os.ReadDir(s.cache); err != nil || len(files) != 0 {
		t.Fatalf("cancel left files %v %v", files, err)
	}
}

func TestParallelResumeDiscardsLaterRanges(t *testing.T) {
	data := bytes.Repeat([]byte("abcde"), 2*minChunk)
	cut := minChunk + 21
	var parallel atomic.Bool
	parallel.Store(true)
	var requests atomic.Int32
	later := make(chan struct{}, 3)
	origin := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		requests.Add(1)
		if !parallel.Load() {
			if got, want := r.Header.Get("Range"), fmt.Sprintf("bytes=%d-%d", cut, len(data)-1); got != want {
				t.Errorf("expected contiguous offset %s, got %s", want, got)
			}
			http.ServeContent(w, r, "clip.mov", time.Time{}, bytes.NewReader(data))
			return
		}
		chunk := len(data) / 4
		if r.Header.Get("Range") != fmt.Sprintf("bytes=0-%d", chunk-1) {
			http.ServeContent(w, r, "clip.mov", time.Time{}, bytes.NewReader(data))
			later <- struct{}{}
			return
		}
		w.Header().Set("Content-Range", fmt.Sprintf("bytes 0-%d/%d", chunk-1, len(data)))
		w.Header().Set("Content-Length", fmt.Sprint(chunk))
		w.WriteHeader(http.StatusPartialContent)
		w.(http.Flusher).Flush()
		for range 3 {
			select {
			case <-later:
			case <-time.After(3 * time.Second):
				t.Error("missing subsequent ranges")
				return
			}
		}
		_, _ = w.Write(data[:cut])
	}))
	defer origin.Close()
	x := makeFixture(t, data, origin.URL)
	s := x.newService(t)
	if _, err := s.Fetch(t.Context(), x.path, nil); !errors.Is(err, errInterrupted) {
		t.Fatalf("expected interruption, got %v", err)
	}
	partial, err := os.ReadFile(filepath.Join(s.cache, x.signed.Asset.filename()+".part"))
	if err != nil || !bytes.Equal(partial, data[:cut]) {
		t.Fatalf("wrong checkpoint size %d: %v", len(partial), err)
	}
	parallel.Store(false)
	s.workers = 1
	res, err := s.Fetch(t.Context(), x.path, nil)
	if err != nil || res.Source != "origin" || requests.Load() != 5 {
		t.Fatalf("incorrect retry: %+v %v %d", res, err, requests.Load())
	}
}

func TestCloseInterruptsFetchAndRejectsNewJobs(t *testing.T) {
	ready := make(chan struct{}, 2)
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		ready <- struct{}{}
		select {
		case <-r.Context().Done():
		case <-time.After(4 * time.Second):
			t.Error("service left request open")
		}
	}))
	defer srv.Close()
	ctx, cancel := context.WithCancel(t.Context())
	defer cancel()
	x := makeFixture(t, []byte("clip"), srv.URL)
	s := x.newService(t)
	done := make(chan error, 1)
	go func() { _, err := s.Fetch(ctx, x.path, nil); done <- err }()
	select {
	case <-ready:
	case <-time.After(2 * time.Second):
		t.Fatal("no request")
	}
	s.Close()
	select {
	case err := <-done:
		if !errors.Is(err, context.Canceled) {
			t.Fatal(err)
		}
	case <-time.After(2 * time.Second):
		t.Fatal("close did not stop fetch")
	}
	if _, err := s.Fetch(ctx, x.path, nil); !errors.Is(err, context.Canceled) {
		t.Fatal("accepted job after close")
	}
	if files, err := os.ReadDir(s.cache); err != nil || len(files) != 0 {
		t.Fatal("close left cache data", files, err)
	}
}
