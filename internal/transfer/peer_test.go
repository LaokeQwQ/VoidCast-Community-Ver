package transfer

import (
	"bytes"
	"context"
	"crypto/sha256"
	"encoding/hex"
	"net"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"sync/atomic"
	"testing"
	"time"
)

// Exercise real UDP discovery replies and TCP streams without sending a
// multicast packet to any physical adapter. Each peer gets a private port.
func localPeer(t *testing.T, s *Service, group *net.UDPAddr) *peer {
	t.Helper()
	ip := net.IPv4(127, 0, 0, 1)
	udp, err := net.ListenUDP("udp4", &net.UDPAddr{IP: ip})
	if err != nil {
		t.Fatal(err)
	}
	tcp, err := net.ListenTCP("tcp4", &net.TCPAddr{IP: ip})
	if err != nil {
		udp.Close()
		t.Fatal(err)
	}
	if group == nil {
		group = udp.LocalAddr().(*net.UDPAddr)
	}
	p := runPeer(s, &net.IPNet{IP: ip, Mask: net.CIDRMask(8, 32)}, group, udp, tcp)
	s.peer = p
	return p
}

func TestPeerTransferAndFallback(t *testing.T) {
	data := bytes.Repeat([]byte("VoidCast"), minChunk)
	var requests atomic.Int32
	srv := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		requests.Add(1)
		_, _ = w.Write(data)
	}))
	defer srv.Close()
	x := makeFixture(t, data, srv.URL+"/a")
	sender := x.newService(t)
	a := x.signed.Asset
	result, err := sender.Fetch(t.Context(), x.path, nil)
	if err != nil {
		t.Fatal(err)
	}
	if sender.peer != nil {
		t.Fatal("disabled sharing must not open peer sockets")
	}
	// After opting in, an existing verified download is available immediately.
	host := localPeer(t, sender, nil)
	if _, ok := host.approved(a.SHA256); !ok {
		t.Fatal("approved media unavailable")
	}
	client := x.newService(t)
	localPeer(t, client, host.group)
	res, err := client.Fetch(t.Context(), x.path, nil)
	if err != nil || res.Source != "lan" || requests.Load() != 1 {
		t.Fatalf("expected LAN, got %+v, %v (origin requests %d)", res, err, requests.Load())
	}
	content, err := os.ReadFile(res.Path)
	if err != nil || !bytes.Equal(data, content) {
		t.Fatal("wrong LAN bytes")
	}
	// A same-size damaged cache is rejected by the sending peer. The next
	// receiver transparently falls back to the publisher origin.
	if err := os.WriteFile(result.Path, make([]byte, len(data)), 0o600); err != nil {
		t.Fatal(err)
	}
	next := x.newService(t)
	localPeer(t, next, host.group)
	fallback, err := next.Fetch(t.Context(), x.path, nil)
	if err != nil || fallback.Source != "origin" || requests.Load() != 2 {
		t.Fatalf("expected origin fallback, got %+v %v", fallback, err)
	}
}

func TestPeerBoundary(t *testing.T) {
	data := []byte("local media")
	x := makeFixture(t, data, "https://example.org/a")
	s := x.newService(t)
	p := localPeer(t, s, nil)
	a := x.signed.Asset
	if err := os.WriteFile(filepath.Join(s.cache, a.filename()), data, 0o600); err != nil {
		t.Fatal(err)
	}
	if err := s.storeReceipt(x.signed); err != nil {
		t.Fatal(err)
	}
	extra := sha256.Sum256([]byte("private"))
	hash := hex.EncodeToString(extra[:])
	if err := os.WriteFile(filepath.Join(s.cache, hash+".mov"), []byte("private"), 0o600); err != nil {
		t.Fatal(err)
	}
	check := func(addr, path string, want int) {
		t.Helper()
		r := httptest.NewRequest("GET", "http://127.0.0.1"+path, nil)
		r.RemoteAddr = addr
		w := httptest.NewRecorder()
		p.ServeHTTP(w, r)
		if w.Code != want || (want == 200 && !bytes.Equal(w.Body.Bytes(), data)) {
			t.Fatalf("unexpected %s status %d", path, w.Code)
		}
	}
	host := "127.0.0.1:12345"
	check(host, assetRoute+a.SHA256, 200)
	check("192.0.2.2:12345", assetRoute+a.SHA256, 404)
	for _, path := range []string{"/", assetRoute + "../publisher.key", assetRoute + hash, assetRoute + a.filename(), assetRoute + a.SHA256 + ".receipt", assetRoute + a.SHA256 + "?x=1"} {
		check(host, path, 404)
	}
	ctx, cancel := context.WithTimeout(t.Context(), 50*time.Millisecond)
	defer cancel()
	if p.discover(ctx, hash) != "" {
		t.Fatal("discovered unsigned cache item")
	}
	if err := os.WriteFile(filepath.Join(s.cache, a.SHA256+".receipt"), []byte("{}"), 0o600); err != nil {
		t.Fatal(err)
	}
	check(host, assetRoute+a.SHA256, 404)
}

func TestPeerNetworkPolicy(t *testing.T) {
	p := peer{subnet: &net.IPNet{IP: net.IPv4(192, 168, 9, 21), Mask: net.CIDRMask(24, 32)}}
	for _, ip := range []string{"127.0.0.1", "10.1.1.1", "192.168.8.21", "192.0.2.1", "not-an-ip"} {
		if p.allows(net.ParseIP(ip)) {
			t.Fatal("unexpected allowed remote", ip)
		}
	}
	if !p.allows(net.ParseIP("192.168.9.22")) {
		t.Fatal("rejected team peer")
	}
	publisher := makeFixture(t, []byte("peer"), "https://cdn.example/peer.mov").key
	cfg := Config{Key: publisher, Cache: t.TempDir(), Workers: 4, DownloadIP: "0.0.0.0", LANIP: "192.0.2.1", P2P: true}
	s, ready, err := New(cfg)
	if err != nil || s.peer != nil || !strings.Contains(ready, "unavailable") {
		t.Fatalf("unexpected unavailable adapter state %v", err)
	}
	s.Close()
	cfg.P2P = false
	for _, workers := range []int{0, 17} {
		cfg.Workers = workers
		if _, _, err := New(cfg); err == nil {
			t.Fatal("invalid workers")
		}
	}
}
