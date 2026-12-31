// voidcast-hub hosts a shared, bounded Look feed for Studio.
// It runs independently of the engine, presenter and desktop UI.
package main

import (
	"context"
	"crypto/tls"
	"errors"
	"flag"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/netip"
	"os"
	"os/signal"
	"path/filepath"
	"syscall"
	"time"

	"github.com/LaokeQwQ/VoidCast-Community-Ver/internal/communityhub"
)

const localAddress = "127.0.0.1:47831"

func main() {
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()
	if err := run(ctx, os.Args[1:], os.Getenv("VOIDCAST_HUB_TOKEN"), os.Stdout); err != nil {
		if errors.Is(err, flag.ErrHelp) {
			return
		}
		fmt.Fprintln(os.Stderr, "voidcast-hub:", err)
		os.Exit(1)
	}
}

func run(ctx context.Context, args []string, token string, out io.Writer) error {
	fs := flag.NewFlagSet("voidcast-hub", flag.ContinueOnError)
	fs.SetOutput(out)
	addr := fs.String("listen", localAddress, "IP:port (non-loopback requires TLS and VOIDCAST_HUB_TOKEN)")
	data := fs.String("data", "", "feed directory (default: user config directory/VoidCast/Hub)")
	cert := fs.String("tls-cert", "", "PEM certificate chain for HTTPS")
	key := fs.String("tls-key", "", "PEM private key for HTTPS")
	if err := fs.Parse(args); err != nil {
		return err
	}
	if fs.NArg() != 0 {
		return errors.New("unexpected argument. Run voidcast-hub --help")
	}
	tlsCfg, err := listenerTLS(*addr, token, *cert, *key)
	if err != nil {
		return err
	}
	if *data == "" {
		dir, err := os.UserConfigDir()
		if err != nil {
			return fmt.Errorf("set --data to a writable directory: %w", err)
		}
		*data = filepath.Join(dir, "VoidCast", "Hub")
	}
	handler, err := communityhub.Open(*data, token)
	if err != nil {
		return fmt.Errorf("open feed: %w", err)
	}
	listener, err := net.Listen("tcp", *addr)
	if err != nil {
		return err
	}
	server := &http.Server{
		Handler:           handler,
		TLSConfig:         tlsCfg,
		ReadHeaderTimeout: 3 * time.Second,
		ReadTimeout:       5 * time.Second,
		WriteTimeout:      10 * time.Second,
		IdleTimeout:       30 * time.Second,
		MaxHeaderBytes:    16 << 10,
	}
	scheme := "http"
	if tlsCfg != nil {
		scheme = "https"
	}
	fmt.Fprintf(out, "VoidCast Hub listening on %s://%s/v1/looks (token required: %t, data: %s)\n", scheme, listener.Addr(), token != "", *data)
	done := make(chan error, 1)
	go func() {
		if tlsCfg != nil {
			done <- server.ServeTLS(listener, "", "")
		} else {
			done <- server.Serve(listener)
		}
	}()
	select {
	case err := <-done:
		return err
	case <-ctx.Done():
		timeout, cancel := context.WithTimeout(context.Background(), 10*time.Second)
		defer cancel()
		return server.Shutdown(timeout)
	}
}

func listenerTLS(addr, token, cert, key string) (*tls.Config, error) {
	ap, err := netip.ParseAddrPort(addr)
	if err != nil {
		return nil, errors.New("--listen must be a numeric IP:port, such as " + localAddress)
	}
	if len(token) > 512 {
		return nil, errors.New("VOIDCAST_HUB_TOKEN exceeds 512 bytes")
	}
	for _, c := range token {
		if c < 33 || c > 126 {
			return nil, errors.New("VOIDCAST_HUB_TOKEN must contain only printable ASCII without spaces")
		}
	}
	if !ap.Addr().IsLoopback() && len(token) < 16 {
		return nil, errors.New("outside loopback, set VOIDCAST_HUB_TOKEN to at least 16 characters, or use " + localAddress)
	}
	if cert == "" && key == "" && ap.Addr().IsLoopback() {
		return nil, nil
	}
	if cert == "" || key == "" {
		return nil, errors.New("provide both --tls-cert and --tls-key for HTTPS, or use " + localAddress)
	}
	pair, err := tls.LoadX509KeyPair(cert, key)
	if err != nil {
		return nil, fmt.Errorf("load TLS certificate: %w", err)
	}
	return &tls.Config{Certificates: []tls.Certificate{pair}}, nil
}
