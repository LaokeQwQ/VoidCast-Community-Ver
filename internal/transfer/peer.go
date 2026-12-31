package transfer

import (
	"context"
	"crypto/rand"
	"encoding/hex"
	"errors"
	"fmt"
	"io"
	"log"
	"net"
	"net/http"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"syscall"
	"time"
)

const (
	multicastPort  = 47832
	searchPrefix   = "VCMEDIA1? "
	responsePrefix = "VCMEDIA1! "
	assetRoute     = "/v1/media/"
)

type peer struct {
	service *Service
	subnet  *net.IPNet
	group   *net.UDPAddr
	udp     *net.UDPConn
	http    *http.Server
	port    int
	client  *http.Client
	uploads chan struct{}
}

func privateAdapter(requested net.IP) (*net.Interface, *net.IPNet, error) {
	cards, err := net.Interfaces()
	if err != nil {
		return nil, nil, err
	}
	for _, card := range cards {
		if card.Flags&net.FlagUp == 0 || card.Flags&net.FlagMulticast == 0 || card.Flags&net.FlagLoopback != 0 {
			continue
		}
		addrs, err := card.Addrs()
		if err != nil {
			continue
		}
		for _, addr := range addrs {
			subnet, ok := addr.(*net.IPNet)
			if ok && subnet.IP.To4() != nil && subnet.IP.IsPrivate() && (requested.IsUnspecified() || requested.Equal(subnet.IP)) {
				return &card, subnet, nil
			}
		}
	}
	return nil, nil, errors.New("select an active private IPv4 multicast adapter")
}

func startPeer(s *Service, ip net.IP) (*peer, error) {
	card, subnet, err := privateAdapter(ip)
	if err != nil {
		return nil, err
	}
	group := &net.UDPAddr{IP: net.IPv4(239, 255, 86, 67), Port: multicastPort}
	udp, err := net.ListenMulticastUDP("udp4", card, group)
	if err != nil {
		return nil, err
	}
	tcp, err := net.ListenTCP("tcp4", &net.TCPAddr{IP: subnet.IP})
	if err != nil {
		udp.Close()
		return nil, err
	}
	return runPeer(s, subnet, group, udp, tcp), nil
}

func runPeer(s *Service, subnet *net.IPNet, group *net.UDPAddr, udp *net.UDPConn, tcp *net.TCPListener) *peer {
	p := &peer{service: s, subnet: subnet, group: group, udp: udp,
		client: httpClient(subnet.IP, true), port: tcp.Addr().(*net.TCPAddr).Port, uploads: make(chan struct{}, 2)}
	p.http = &http.Server{
		Handler: p, ReadHeaderTimeout: 3 * time.Second, ReadTimeout: 5 * time.Second, WriteTimeout: 10 * time.Minute,
		IdleTimeout: 5 * time.Second, MaxHeaderBytes: 8 << 10, ErrorLog: log.New(io.Discard, "", 0),
	}
	go p.answer()
	go p.http.Serve(tcp)
	return p
}

func (p *peer) close() {
	p.udp.Close()
	p.http.Close()
	p.client.CloseIdleConnections()
}

func (p *peer) allows(ip net.IP) bool {
	// Loopback is used only by the isolated integration fixture. Production
	// listeners are created by privateAdapter on RFC1918 networks.
	return ip.To4() != nil && p.subnet.Contains(ip) && (ip.IsPrivate() || (p.subnet.IP.IsLoopback() && ip.IsLoopback()))
}

func validHex(s string, n int) bool {
	if len(s) != n {
		return false
	}
	_, err := hex.DecodeString(s)
	return err == nil && s == strings.ToLower(s)
}

// A digest can only select a local signed receipt, never an arbitrary path.
// Receipt contents (including the origin URL) stay on the local machine.
func (p *peer) approved(hash string) (Asset, bool) {
	if !validHex(hash, 64) {
		return Asset{}, false
	}
	data, err := readFile(filepath.Join(p.service.cache, hash+".receipt"), manifestLimit)
	if err != nil {
		return Asset{}, false
	}
	m, err := verifyManifest(data, p.service.key)
	if err != nil || m.Asset.SHA256 != hash {
		return Asset{}, false
	}
	st, err := os.Lstat(filepath.Join(p.service.cache, m.Asset.filename()))
	return m.Asset, err == nil && st.Mode().IsRegular() && st.Size() == m.Asset.Size
}

func (p *peer) answer() {
	// Read full UDP datagrams even on platforms reporting an error for truncation.
	var buf [65535]byte
	for {
		n, src, err := p.udp.ReadFromUDP(buf[:])
		if err != nil {
			return
		}
		if n != len(searchPrefix)+32+1+64 || !p.allows(src.IP) {
			continue
		}
		payload, ok := strings.CutPrefix(string(buf[:n]), searchPrefix)
		nonce, hash, found := strings.Cut(payload, " ")
		if !ok || !found || !validHex(nonce, 32) {
			continue
		}
		if _, ok := p.approved(hash); !ok {
			continue
		}
		response := responsePrefix + nonce + " " + strconv.Itoa(p.port)
		_, _ = p.udp.WriteToUDP([]byte(response), src)
	}
}

// Send a single on-demand query with a fresh nonce. Only the packet's actual
// source IP is trusted for routing, never a URL provided by a peer.
func (p *peer) discover(ctx context.Context, hash string) string {
	socket, err := net.ListenUDP("udp4", &net.UDPAddr{IP: p.subnet.IP})
	if err != nil {
		return ""
	}
	defer socket.Close()
	if p.group.IP.IsMulticast() {
		// Binding a local source address alone does not select the IPv4
		// multicast egress on every multi-NIC host.
		raw, err := socket.SyscallConn()
		if err != nil {
			return ""
		}
		var optionErr error
		if err := raw.Control(func(fd uintptr) {
			optionErr = syscall.SetsockoptInet4Addr(socketHandle(fd), syscall.IPPROTO_IP, syscall.IP_MULTICAST_IF, [4]byte(p.subnet.IP.To4()))
		}); err != nil || optionErr != nil {
			return ""
		}
	}
	stop := context.AfterFunc(ctx, func() { socket.Close() })
	defer stop()
	_ = socket.SetDeadline(time.Now().Add(550 * time.Millisecond))
	var salt [16]byte
	if _, err := rand.Read(salt[:]); err != nil {
		return ""
	}
	nonce := hex.EncodeToString(salt[:])
	if _, err := socket.WriteToUDP([]byte(searchPrefix+nonce+" "+hash), p.group); err != nil {
		return ""
	}
	var buf [160]byte
	for {
		n, src, err := socket.ReadFromUDP(buf[:])
		if err != nil {
			return ""
		}
		if !p.allows(src.IP) || src.Port != p.group.Port {
			continue
		}
		value, ok := strings.CutPrefix(string(buf[:n]), responsePrefix+nonce+" ")
		port, err := strconv.ParseUint(value, 10, 16)
		if !ok || err != nil || port < 1024 {
			continue
		}
		return fmt.Sprintf("http://%s:%d%s%s", src.IP, port, assetRoute, hash)
	}
}

func (p *peer) ServeHTTP(w http.ResponseWriter, r *http.Request) {
	host, _, err := net.SplitHostPort(r.RemoteAddr)
	hash, ok := strings.CutPrefix(r.URL.Path, assetRoute)
	if err != nil || !p.allows(net.ParseIP(host)) || !ok || r.Method != http.MethodGet || r.URL.RawQuery != "" {
		http.NotFound(w, r)
		return
	}
	select {
	case p.uploads <- struct{}{}:
		defer func() { <-p.uploads }()
	default:
		http.Error(w, "busy", http.StatusServiceUnavailable)
		return
	}
	a, ok := p.approved(hash)
	if !ok {
		http.NotFound(w, r)
		return
	}
	f, err := openVerified(r.Context(), filepath.Join(p.service.cache, a.filename()), a)
	if err != nil {
		http.NotFound(w, r)
		return
	}
	defer f.Close()
	w.Header().Set("Content-Type", "application/octet-stream")
	w.Header().Set("Content-Length", strconv.FormatInt(a.Size, 10))
	w.Header().Set("Cache-Control", "no-store")
	w.Header().Set("X-Content-Type-Options", "nosniff")
	_, _ = io.CopyN(w, f, a.Size)
}
