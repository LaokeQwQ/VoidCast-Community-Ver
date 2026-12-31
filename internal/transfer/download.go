package transfer

import (
	"context"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"os"
	"sync"
	"time"
)

const minChunk = 256 << 10

// No proxy or redirects: each request goes to the signed origin or the
// selected in-subnet peer, from the requested adapter.
func httpClient(ip net.IP, lan bool) *http.Client {
	headers, idle := 12*time.Second, 30*time.Second
	if lan {
		headers, idle = 10*time.Second, 12*time.Second
	}
	dialer := net.Dialer{Timeout: 6 * time.Second}
	if !ip.IsUnspecified() {
		dialer.LocalAddr = &net.TCPAddr{IP: ip}
	}
	return &http.Client{
		Transport: &http.Transport{
			DialContext: func(ctx context.Context, network, addr string) (net.Conn, error) {
				conn, err := dialer.DialContext(ctx, network, addr)
				if err != nil {
					return nil, err
				}
				return &idleConn{conn, idle}, nil
			},
			DisableCompression:     true,
			TLSHandshakeTimeout:    10 * time.Second,
			ResponseHeaderTimeout:  headers,
			MaxResponseHeaderBytes: 32 << 10,
			IdleConnTimeout:        20 * time.Second,
		},
		CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse },
	}
}

type idleConn struct {
	net.Conn
	timeout time.Duration
}

func (c *idleConn) Read(p []byte) (int, error) {
	if err := c.SetReadDeadline(time.Now().Add(c.timeout)); err != nil {
		return 0, err
	}
	return c.Conn.Read(p)
}

type progress struct {
	mu         sync.Mutex
	last       time.Time
	done, size int64
	source     string
	report     Progress
}

func (p *progress) Write(data []byte) (int, error) {
	if p.report != nil {
		p.mu.Lock()
		defer p.mu.Unlock()
		p.done += int64(len(data))
		if time.Since(p.last) >= 150*time.Millisecond || p.done == p.size {
			p.report(p.source, p.done, p.size)
			p.last = time.Now()
		}
	}
	return len(data), nil
}

type download struct {
	client   *http.Client
	url      string
	size     int64
	output   *os.File
	progress *progress
	resumed  bool
}

// fetch returns the contiguous prefix that was written, not the aggregate progress.
// A sparse output's file size can reach the signed length while earlier ranges
// are still incomplete, so it must never be used as a resume offset.
func (d *download) fetch(ctx context.Context, workers int, offset int64) (int64, error) {
	remaining := d.size - offset
	workers = min(workers, int((remaining+minChunk-1)/minChunk))
	d.progress.done = offset
	if workers == 1 && offset == 0 {
		return d.get(ctx, 0, d.size, false)
	}
	chunk := (remaining + int64(workers) - 1) / int64(workers)
	ctx, cancel := context.WithCancel(ctx)
	defer cancel()
	resp, err := d.request(ctx, offset, offset+chunk, true)
	if err != nil {
		return offset, err
	}
	switch resp.StatusCode {
	case http.StatusOK:
		// Range ignored: consume this very stream from byte zero, not atop the prefix.
		d.progress.done = 0
		return d.consume(resp, 0, d.size, false)
	case http.StatusRequestedRangeNotSatisfiable:
		resp.Body.Close()
		d.progress.done = 0
		return d.get(ctx, 0, d.size, false)
	case http.StatusPartialContent:
		d.resumed = offset != 0
	default:
		resp.Body.Close()
		return offset, fmt.Errorf("media server returned HTTP %d", resp.StatusCode)
	}
	var wg sync.WaitGroup
	var firstErr error
	var once sync.Once
	written := make([]int64, workers)
	for index := range workers {
		start := offset + int64(index)*chunk
		wg.Go(func() {
			var err error
			if index == 0 {
				written[index], err = d.consume(resp, offset, offset+chunk, true)
			} else {
				written[index], err = d.get(ctx, start, min(start+chunk, d.size), true)
			}
			if err != nil {
				once.Do(func() { firstErr = err; cancel() })
			}
		})
	}
	wg.Wait()
	for _, n := range written {
		offset += n
		if n < chunk {
			break
		}
	}
	return offset, firstErr
}

func (d *download) request(ctx context.Context, start, end int64, ranged bool) (*http.Response, error) {
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, d.url, nil)
	if err != nil {
		return nil, errors.New("invalid asset URL")
	}
	if ranged {
		req.Header.Set("Range", fmt.Sprintf("bytes=%d-%d", start, end-1))
	}
	resp, err := d.client.Do(req)
	if err != nil {
		if ctx.Err() != nil {
			return nil, ctx.Err()
		}
		// URLs may contain temporary access tokens. Do not return net/url.Error.
		return nil, errors.New("media request failed, check network, TLS and selected adapter")
	}
	return resp, nil
}

func (d *download) get(ctx context.Context, start, end int64, ranged bool) (int64, error) {
	resp, err := d.request(ctx, start, end, ranged)
	if err != nil {
		return 0, err
	}
	return d.consume(resp, start, end, ranged)
}

func (d *download) consume(resp *http.Response, start, end int64, ranged bool) (int64, error) {
	defer resp.Body.Close()
	if ranged {
		want := fmt.Sprintf("bytes %d-%d/%d", start, end-1, d.size)
		if resp.StatusCode != http.StatusPartialContent || resp.Header.Get("Content-Range") != want {
			return 0, errors.New("media server returned an inconsistent range")
		}
	} else if resp.StatusCode != http.StatusOK {
		return 0, fmt.Errorf("media server returned HTTP %d", resp.StatusCode)
	}
	if resp.ContentLength >= 0 && resp.ContentLength != end-start {
		return 0, errors.New("asset length does not match signed manifest")
	}
	out := io.MultiWriter(io.NewOffsetWriter(d.output, start), d.progress)
	n, err := io.CopyN(out, resp.Body, end-start)
	if err != nil {
		// A short network read can be retried, but protocol, disk or integrity
		// failures are not checkpoints. Explicit cancellation is handled by Fetch.
		if _, diskError := errors.AsType[*os.PathError](err); diskError {
			return n, err
		}
		var networkError net.Error
		if errors.Is(err, io.EOF) || errors.Is(err, io.ErrUnexpectedEOF) || errors.As(err, &networkError) {
			return n, fmt.Errorf("%w: %w", errInterrupted, err)
		}
		return n, fmt.Errorf("incomplete asset: %w", err)
	}
	var extra [1]byte
	if n, err := io.ReadFull(resp.Body, extra[:]); n != 0 || err != io.EOF {
		return 0, errors.New("asset exceeds declared size or stream ended abnormally")
	}
	return n, nil
}
