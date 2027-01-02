package transfer

import (
	"bytes"
	"context"
	"crypto/ed25519"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"os"
	"path/filepath"
	"time"
)

var (
	errInterrupted = errors.New("incomplete asset")
	errDigest      = errors.New("media SHA-256 mismatch")
)

type Config struct {
	Cache      string
	Key        ed25519.PublicKey
	Workers    int
	DownloadIP string
	LANIP      string
	P2P        bool
}

type Result struct {
	Source string
	Path   string
	Size   int64
}

type Progress func(source string, done, size int64)

type Service struct {
	cache    string
	key      ed25519.PublicKey
	workers  int
	origin   *http.Client
	peer     *peer
	lifetime context.Context
	stop     context.CancelFunc
}

// New starts only the selected LAN listener, and only when explicitly enabled.
// An unavailable LAN card leaves the origin download path usable.
func New(cfg Config) (*Service, string, error) {
	if len(cfg.Key) != ed25519.PublicKeySize || cfg.Cache == "" || cfg.Workers < 1 || cfg.Workers > 16 {
		return nil, "", errors.New("expected cache, trusted public key and 1-16 workers")
	}
	local := net.ParseIP(cfg.DownloadIP).To4()
	lan := net.ParseIP(cfg.LANIP).To4()
	if local == nil || lan == nil {
		return nil, "", errors.New("expected numeric IPv4 adapters")
	}
	dir, err := filepath.Abs(cfg.Cache)
	if err != nil {
		return nil, "", err
	}
	if err = os.MkdirAll(dir, 0o700); err != nil {
		return nil, "", err
	}
	s := &Service{cache: dir, key: cfg.Key, workers: cfg.Workers, origin: httpClient(local, false)}
	s.lifetime, s.stop = context.WithCancel(context.Background())
	if !cfg.P2P {
		return s, "LAN sharing off", nil
	}
	p, err := startPeer(s, lan)
	if err != nil {
		return s, "LAN unavailable, using origin: " + err.Error(), nil
	}
	s.peer = p
	return s, "LAN sharing on " + p.subnet.IP.String(), nil
}

// Close signals any in-flight fetch (including local hashing), in addition to
// closing idle connections. Fetch returns once its temporary files are released.
func (s *Service) Close() {
	s.stop()
	s.origin.CloseIdleConnections()
	if s.peer != nil {
		s.peer.close()
	}
}

// Fetch reads a manifest explicitly selected by the local caller. The Studio
// control pipe uses FetchManifest instead and cannot select a filesystem path.
func (s *Service) Fetch(ctx context.Context, path string, report Progress) (Result, error) {
	if err := s.lifetime.Err(); err != nil {
		return Result{}, err
	}
	if err := ctx.Err(); err != nil {
		return Result{}, err
	}
	data, err := readFile(path, manifestLimit)
	if err != nil {
		return Result{}, fmt.Errorf("read asset manifest: %w", err)
	}
	return s.FetchManifest(ctx, data, report)
}

// FetchManifest verifies the exact signed bytes from Studio before consulting
// the cache or contacting a source. Call fetch operations serially.
func (s *Service) FetchManifest(ctx context.Context, data []byte, report Progress) (Result, error) {
	if err := s.lifetime.Err(); err != nil {
		return Result{}, err
	}
	ctx, cancel := context.WithCancel(ctx)
	defer cancel()
	detach := context.AfterFunc(s.lifetime, cancel)
	defer detach()
	if err := ctx.Err(); err != nil {
		return Result{}, err
	}
	m, err := verifyManifest(data, s.key)
	if err != nil {
		return Result{}, err
	}
	a := m.Asset
	filename := filepath.Join(s.cache, a.filename())
	result := Result{Path: filename, Size: a.Size, Source: "cache"}
	if file, err := openVerified(ctx, filename, a); err == nil {
		file.Close()
	} else {
		if ctx.Err() != nil {
			return Result{}, ctx.Err()
		}
		received := false
		if s.peer != nil {
			if peerURL := s.peer.discover(ctx, a.SHA256); peerURL != "" {
				peerCtx, cancel := context.WithTimeout(ctx, 10*time.Minute)
				err = s.download(peerCtx, s.peer.client, peerURL, a, "lan", 1, report)
				cancel()
				if err == nil {
					result.Source = "lan"
					received = true
				}
			}
		}
		if !received {
			if ctx.Err() != nil {
				return Result{}, ctx.Err()
			}
			if err = s.download(ctx, s.origin, a.URL, a, "origin", s.workers, report); err != nil {
				return Result{}, err
			}
			result.Source = "origin"
		}
	}
	if err := ctx.Err(); err != nil {
		return Result{}, err
	}
	// A verified cache hit (including a LAN success) supersedes a prior interrupted origin.
	if part := filename + ".part"; regularPart(part, a.Size) != 0 {
		_ = os.Remove(part)
	}
	// Remember the signed proof even if sharing is off. Only startPeer creates
	// sockets, and both the signature and file are rechecked at serving time.
	if err := s.storeReceipt(m); err != nil {
		return Result{}, fmt.Errorf("save signed cache receipt: %w", err)
	}
	return result, nil
}

// Checkpoints are private, unverified data. Never offer these to Studio or LAN
// peers, and never open one for writing. A new helper may reuse only a regular
// prefix matching this digest/extension; the entire result must still verify.
func regularPart(path string, size int64) int64 {
	st, err := os.Lstat(path)
	if err == nil && st.Mode().IsRegular() && st.Size() > 0 && st.Size() < size {
		return st.Size()
	}
	return 0
}

func restorePart(ctx context.Context, dst *os.File, path string, size int64) int64 {
	n := regularPart(path, size)
	if n == 0 {
		return 0
	}
	src, err := os.Open(path)
	if err != nil {
		return 0
	}
	defer src.Close()
	if _, err = io.CopyN(io.NewOffsetWriter(dst, 0), contextReader{ctx, src}, n); err != nil {
		// The fresh download writes the entire file from zero in this case.
		return 0
	}
	return n
}

// Atomically promote a partial prefix only after the worker group has stopped.
// Truncation removes any holes and later chunks from the parallel fetch.
func checkpoint(ctx context.Context, f *os.File, path string, n int64) error {
	if err := f.Truncate(n); err != nil {
		return err
	}
	if err := f.Sync(); err != nil {
		return err
	}
	if err := f.Close(); err != nil {
		return err
	}
	if err := ctx.Err(); err != nil {
		return err
	}
	return os.Rename(f.Name(), path)
}

func (s *Service) download(ctx context.Context, client *http.Client, url string, a Asset, source string, workers int, report Progress) error {
	f, err := os.CreateTemp(s.cache, ".fetch-*")
	if err != nil {
		return err
	}
	defer os.Remove(f.Name())
	defer f.Close()
	partial := filepath.Join(s.cache, a.filename()+".part")
	var offset int64
	if source == "origin" {
		offset = restorePart(ctx, f, partial, a.Size)
	}
	for {
		p := &progress{report: report, source: source, size: a.Size}
		d := download{client: client, url: url, size: a.Size, output: f, progress: p}
		prefix, err := d.fetch(ctx, workers, offset)
		if ctx.Err() != nil {
			return ctx.Err()
		}
		if err != nil {
			if source == "origin" && errors.Is(err, errInterrupted) && prefix > offset && prefix < a.Size {
				if saveErr := checkpoint(ctx, f, partial, prefix); saveErr != nil {
					return fmt.Errorf("%w; could not save partial: %v", err, saveErr)
				}
				return fmt.Errorf("%w; retry the same manifest to resume at byte %d", err, prefix)
			}
			return err
		}
		err = verifyFile(ctx, f, a)
		if err == nil {
			break
		}
		if !d.resumed || !errors.Is(err, errDigest) {
			return err
		}
		// The local prefix or the origin changed. Retry from scratch at most once.
		_ = os.Remove(partial)
		offset = 0
	}
	if err := f.Sync(); err != nil {
		return err
	}
	if err := f.Close(); err != nil {
		return err
	}
	if ctx.Err() != nil {
		return ctx.Err()
	}
	return os.Rename(f.Name(), filepath.Join(s.cache, a.filename()))
}

func verifyFile(ctx context.Context, f *os.File, a Asset) error {
	info, err := f.Stat()
	if err != nil || !info.Mode().IsRegular() || info.Size() != a.Size {
		return errors.New("incorrect media size")
	}
	hash, err := digest(ctx, io.NewSectionReader(f, 0, a.Size+1), a.Size)
	if err != nil {
		return err
	}
	if hash != a.SHA256 {
		return errDigest
	}
	_, err = f.Seek(0, 0)
	return err
}

func openVerified(ctx context.Context, filename string, a Asset) (*os.File, error) {
	info, err := os.Lstat(filename)
	if err != nil || !info.Mode().IsRegular() {
		return nil, errors.New("missing regular cache file")
	}
	f, err := os.Open(filename)
	if err != nil {
		return nil, err
	}
	if err = verifyFile(ctx, f, a); err != nil {
		f.Close()
		return nil, err
	}
	return f, nil
}

func (s *Service) storeReceipt(m manifest) error {
	path := filepath.Join(s.cache, m.Asset.SHA256+".receipt")
	data := m.encode()
	if old, err := readReceipt(s.cache, m.Asset.SHA256); err == nil && bytes.Equal(old, data) {
		return nil
	}
	tmp, err := os.CreateTemp(s.cache, ".receipt-*")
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
	return os.Rename(tmp.Name(), path)
}
