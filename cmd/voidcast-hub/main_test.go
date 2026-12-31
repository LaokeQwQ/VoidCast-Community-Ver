package main

import (
	"bufio"
	"context"
	"crypto/tls"
	"crypto/x509"
	"encoding/pem"
	"errors"
	"flag"
	"io"
	"net/http"
	"net/http/httptest"
	"net/url"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func TestListenPolicy(t *testing.T) {
	for _, tc := range []struct {
		addr, token string
		ok          bool
	}{
		{localAddress, "", true},
		{"[::1]:47831", "", true},
		{"localhost:47831", "", false},
		{"127.0.0.1:65536", "", false},
		{":47831", "", false},
		{"0.0.0.0:47831", "", false},
		{"[::]:47831", "short", false},
		{"192.0.2.1:47831", "example-long-token", false},
		{localAddress, "line\nbreak", false},
		{localAddress, " ", false},
		{localAddress, strings.Repeat("a", 513), false},
	} {
		_, err := listenerTLS(tc.addr, tc.token, "", "")
		if (err == nil) != tc.ok {
			t.Errorf("listenerTLS(%q): %v", tc.addr, err)
		}
	}
}

func TestCommandLine(t *testing.T) {
	var out strings.Builder
	if err := run(t.Context(), []string{"--help"}, "", &out); !errors.Is(err, flag.ErrHelp) || !strings.Contains(out.String(), localAddress) {
		t.Fatalf("help %v: %s", err, out.String())
	}
	for _, args := range [][]string{{"extra"}, {"--listen", "0.0.0.0:47831"}, {"--listen", "127.0.0.1:0", "--data", "main.go"}} {
		if err := run(t.Context(), args, "", io.Discard); err == nil {
			t.Fatalf("accepted invalid arguments %v", args)
		}
	}
}

// Use a real loopback listener on a free port to exercise the same path Studio uses.
func TestLoopbackSession(t *testing.T) {
	t.Run("HTTP", func(t *testing.T) { loopbackSession(t, false) })
	t.Run("HTTPS", func(t *testing.T) { loopbackSession(t, true) })
}

func loopbackSession(t *testing.T, https bool) {
	dir := t.TempDir()
	token := "test-loopback-token"
	args := []string{"--listen", "127.0.0.1:0", "--data", dir}
	transport := &http.Transport{}
	if https {
		// Use net/http's ephemeral local-test certificate without touching the machine trust store.
		fixture := httptest.NewTLSServer(nil)
		defer fixture.Close()
		roots := x509.NewCertPool()
		roots.AddCert(fixture.Certificate())
		transport.TLSClientConfig = &tls.Config{RootCAs: roots}
		pair := fixture.TLS.Certificates[0]
		der, err := x509.MarshalPKCS8PrivateKey(pair.PrivateKey)
		if err != nil {
			t.Fatal(err)
		}
		cert, key := filepath.Join(dir, "cert.pem"), filepath.Join(dir, "key.pem")
		if err := os.WriteFile(cert, pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: pair.Certificate[0]}), 0o600); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(key, pem.EncodeToMemory(&pem.Block{Type: "PRIVATE KEY", Bytes: der}), 0o600); err != nil {
			t.Fatal(err)
		}
		args = append(args, "--tls-cert", cert, "--tls-key", key)
		if _, err := listenerTLS("192.0.2.1:47831", "example-long-token", cert, key); err != nil {
			t.Fatal(err)
		}
	}
	ctx, cancel := context.WithTimeout(t.Context(), 15*time.Second)
	defer cancel()
	r, w := io.Pipe()
	defer r.Close()
	done := make(chan error, 1)
	go func() {
		err := run(ctx, args, token, w)
		w.CloseWithError(err)
		done <- err
	}()
	line, err := bufio.NewReader(r).ReadString('\n')
	if err != nil {
		t.Fatal(err)
	}
	fields := strings.Fields(line)
	if len(fields) < 5 || strings.Contains(line, token) {
		t.Fatal("invalid startup message")
	}
	endpoint, err := url.Parse(fields[4])
	if err != nil || endpoint.Hostname() != "127.0.0.1" || endpoint.Path != "/v1/looks" || (endpoint.Scheme == "https") != https {
		t.Fatalf("unexpected endpoint %v", endpoint)
	}

	client := &http.Client{Timeout: 5 * time.Second, Transport: transport}
	defer client.CloseIdleConnections()
	file, err := os.Open("../../assets/community/night-signal.json")
	if err != nil {
		t.Fatal(err)
	}
	defer file.Close()
	do := func(method string, body io.Reader, want int) string {
		t.Helper()
		req, err := http.NewRequestWithContext(ctx, method, endpoint.String(), body)
		if err != nil {
			t.Fatal(err)
		}
		req.Header.Set("Authorization", "Bearer "+token)
		req.Header.Set("Content-Type", "application/json")
		resp, err := client.Do(req)
		if err != nil {
			t.Fatal(err)
		}
		defer resp.Body.Close()
		data, err := io.ReadAll(resp.Body)
		if err != nil || resp.StatusCode != want || int64(len(data)) != resp.ContentLength {
			t.Fatalf("%s: %v, status %d, body %s", method, err, resp.StatusCode, data)
		}
		return string(data)
	}
	published := do("POST", file, 201)
	if got := do("GET", nil, 200); got != `{"looks":[`+published+"]}" {
		t.Fatalf("received %s", got)
	}
	cancel()
	if err := <-done; err != nil {
		t.Fatal(err)
	}
	snapshot, err := os.ReadFile(filepath.Join(dir, "looks.json"))
	if err != nil || string(snapshot) != "["+published+"]" {
		t.Fatalf("stored %s (%v)", snapshot, err)
	}
}
