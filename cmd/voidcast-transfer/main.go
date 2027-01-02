// voidcast-transfer is a child of Studio. Its stdin owns the lifetime of
// downloads and LAN listeners. stdout is reserved for line-delimited JSON.
package main

import (
	"bufio"
	"bytes"
	"context"
	"encoding/hex"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"io"
	"os"

	"github.com/LaokeQwQ/VoidCast-Community-Ver/internal/transfer"
)

type event struct {
	Event   string `json:"event"`
	Message string `json:"message,omitempty"`
	Source  string `json:"source,omitempty"`
	Done    int64  `json:"done,omitempty"`
	Size    int64  `json:"size,omitempty"`
	Path    string `json:"path,omitempty"`
}

func main() {
	if err := run(os.Args[1:], os.Stdin, os.Stdout); err != nil {
		if errors.Is(err, flag.ErrHelp) {
			return
		}
		_ = json.NewEncoder(os.Stdout).Encode(event{Event: "error", Message: err.Error()})
		os.Exit(1)
	}
}

// Require one exact field. Go's default struct decoding would otherwise
// accept repeated fields, aliases differing in case, or a legacy path field.
func decodeJob(line string) ([]byte, bool) {
	var job struct {
		ManifestHex string `json:"manifest_hex"`
	}
	raw := []byte(line)
	if json.Unmarshal(raw, &job) != nil || len(job.ManifestHex) < 2 ||
		len(job.ManifestHex) > 2*transfer.MaxManifestBytes || len(job.ManifestHex)%2 != 0 {
		return nil, false
	}
	canonical, _ := json.Marshal(job)
	var compact bytes.Buffer
	if json.Compact(&compact, raw) != nil || !bytes.Equal(compact.Bytes(), canonical) {
		return nil, false
	}
	data, err := hex.DecodeString(job.ManifestHex)
	if err != nil {
		return nil, false
	}
	return data, true
}

func run(args []string, in io.Reader, out io.Writer) error {
	var cfg transfer.Config
	fs := flag.NewFlagSet("voidcast-transfer", flag.ContinueOnError)
	fs.SetOutput(os.Stderr)
	// Older helpers reject this switch before opening the cache or network.
	inline := fs.Bool("require-inline-manifest", false, "require signed manifest bytes in the manifest_hex field")
	key := fs.String("public-key", "", "trusted publisher's base64 Ed25519 public key file")
	fs.StringVar(&cfg.Cache, "cache", "", "cache directory")
	fs.IntVar(&cfg.Workers, "workers", 4, "parallel origin downloads 1-16")
	fs.StringVar(&cfg.DownloadIP, "download-ip", "0.0.0.0", "origin adapter IPv4")
	fs.StringVar(&cfg.LANIP, "lan-ip", "0.0.0.0", "private LAN sharing adapter IPv4")
	fs.BoolVar(&cfg.P2P, "p2p", false, "discover and serve signed cached media on the selected LAN")
	if err := fs.Parse(args); err != nil {
		return err
	}
	if !*inline {
		return errors.New("use --require-inline-manifest with a matching Studio build")
	}
	if fs.NArg() != 0 || *key == "" || cfg.Cache == "" {
		return errors.New("supply --public-key and --cache")
	}
	var err error
	cfg.Key, err = transfer.LoadPublicKey(*key)
	if err != nil {
		return fmt.Errorf("load trusted public key: %w", err)
	}
	s, ready, err := transfer.New(cfg)
	if err != nil {
		return err
	}
	defer s.Close()

	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	jobs := make(chan string, 1)
	finished := make(chan error, 1)
	go func() {
		scanner := bufio.NewScanner(in)
		for scanner.Scan() {
			line := scanner.Text()
			select {
			case jobs <- line:
			case <-ctx.Done():
				return
			default:
				cancel()
				finished <- errors.New("only one media job can be queued")
				return
			}
		}
		cancel()
		finished <- scanner.Err()
	}()

	// The parent can stop draining stdout before closing stdin. A blocked pipe
	// write must not keep the child or its LAN sockets alive after EOF.
	enc := json.NewEncoder(out)
	emit := func(e event) error {
		if ctx.Err() != nil {
			return nil
		}
		written := make(chan error, 1)
		go func() { written <- enc.Encode(e) }()
		select {
		case err := <-written:
			return err
		case <-ctx.Done():
			return nil
		}
	}
	if err := emit(event{Event: "ready", Message: ready}); err != nil {
		return err
	}
	for {
		select {
		case err := <-finished:
			return err
		case line := <-jobs:
			data, ok := decodeJob(line)
			if !ok {
				if err := emit(event{Event: "error", Message: "expected manifest_hex containing 1 to 16384 bytes of signed manifest data"}); err != nil {
					return err
				}
				continue
			}
			var writeErr error
			result, err := s.FetchManifest(ctx, data, func(source string, done, size int64) {
				if writeErr == nil {
					writeErr = emit(event{Event: "progress", Done: done, Size: size, Source: source})
					if writeErr != nil {
						cancel()
					}
				}
			})
			if writeErr != nil {
				return writeErr
			}
			if ctx.Err() != nil {
				return <-finished
			}
			e := event{Event: "done", Source: result.Source, Size: result.Size, Path: result.Path}
			if err != nil {
				e = event{Event: "error", Message: err.Error()}
			}
			if err := emit(e); err != nil {
				return err
			}
		}
	}
}
