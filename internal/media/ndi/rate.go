package ndi

import (
	"context"
	"crypto/rand"
	"encoding/binary"
	"encoding/json"
	"errors"
	"io"
	"net/netip"
	"os"
	"path/filepath"
	"runtime"
	"slices"
	"strings"
	"time"
)

const (
	rateFPS = 60
	// When the SDK exposes only a qualified name, successive private
	// senders can take over four seconds to resolve even on loopback.
	// Give just this handshake more time, at reduced encoder load.
	rateWarmup = 9 * time.Second
	rateDrain  = 2 * time.Second
	rateWindow = 6 * time.Second
	rateFrames = rateFPS * int(rateWindow/time.Second)
)

// RateResult describes a paced local SDK round trip, not NIC utilization.
// Received excludes duplicate markers. RawMbps is the equivalent throughput
// of those unique, decoded BGRA buffers; no compressed bit rate is inferred.
type RateResult struct {
	Version    int     `json:"version"`
	Width      int     `json:"width"`
	Height     int     `json:"height"`
	TargetFPS  int     `json:"target_fps"`
	Sent       int     `json:"sent"`
	Received   int     `json:"received"`
	Missing    int     `json:"missing"`
	Repeats    int     `json:"repeats"`
	ElapsedMS  int64   `json:"elapsed_ms"`
	SendFPS    float64 `json:"send_fps"`
	ReceiveFPS float64 `json:"receive_fps"`
	P95MS      float64 `json:"p95_ms"`
	RawMbps    float64 `json:"raw_mbps"`
}

// Only use a new, empty, helper-owned directory. In particular never inherit
// discovery servers, peer addresses, default groups, or adapter preferences.
func loopbackProfile(dir string) (string, error) {
	if !filepath.IsAbs(dir) {
		return "", errors.New("expected absolute NDI loopback profile path")
	}
	entries, err := os.ReadDir(dir)
	if err != nil {
		return "", err
	}
	if len(entries) != 0 {
		return "", errors.New("NDI loopback requires a fresh private directory")
	}
	group := "VC" + rand.Text()
	data, err := json.Marshal(map[string]any{"ndi": map[string]any{
		"groups":   map[string]string{"send": group, "recv": group},
		"adapters": map[string][]string{"allowed": {"127.0.0.1"}},
	}})
	if err != nil {
		return "", err
	}
	if err := atomicFile(filepath.Join(dir, "ndi-config.v1.json"), data); err != nil {
		return "", err
	}
	return group, nil
}

// MeasureLoopback is for a dedicated short-lived helper. The caller owns
// dir and deletes it after the SDK shuts down, including on cancellation.
func MeasureLoopback(ctx context.Context, info RuntimeInfo, size ProgramSize, dir string) (RateResult, error) {
	if err := size.Validate(); err != nil {
		return RateResult{}, err
	}
	if err := ctx.Err(); err != nil {
		return RateResult{}, err
	}
	if info.VersionMajor < 5 {
		return RateResult{}, errors.New("NDI loopback requires adapter isolation")
	}
	group, err := loopbackProfile(dir)
	if err != nil {
		return RateResult{}, err
	}
	sdk, err := Open(info, dir)
	if err != nil {
		return RateResult{}, err
	}
	defer sdk.Close()
	tx, err := sdk.testSender()
	if err != nil {
		return RateResult{}, err
	}
	rx, err := sdk.receiver()
	if err != nil {
		return RateResult{}, err
	}
	return tx.measure(ctx, rx, size, group)
}

type testSenderAPI struct {
	senderAPI
	source      func(uintptr) *sdkSource
	connections func(uintptr, uint32) int32
}

func (r *Runtime) testSender() (testSenderAPI, error) {
	sender, err := r.sender()
	if err != nil {
		return testSenderAPI{}, err
	}
	api := testSenderAPI{senderAPI: sender}
	if err := r.bind("NDIlib_send_get_source_name", &api.source); err != nil {
		return testSenderAPI{}, err
	}
	if err := r.bind("NDIlib_send_get_no_connections", &api.connections); err != nil {
		return testSenderAPI{}, err
	}
	return api, nil
}

func ownRateSource(src sdkSource, token string) bool {
	full := sourceName(src.name)
	if full != token && !strings.HasSuffix(full, " ("+token+")") {
		return false
	}
	// Some runtimes return only the sender's qualified name. The receiver
	// uses that exact high-entropy name in the isolated loopback profile.
	if src.address == nil {
		return true
	}
	addr, err := netip.ParseAddrPort(sourceName(src.address))
	return err == nil && addr.Addr() == netip.MustParseAddr("127.0.0.1")
}

func (tx testSenderAPI) measure(ctx context.Context, rx receiverAPI, size ProgramSize, group string) (RateResult, error) {
	if err := ctx.Err(); err != nil {
		return RateResult{}, err
	}
	name := "VCtest" + rand.Text()
	n, g := []byte(name+"\x00"), []byte(group+"\x00")
	defer runtime.KeepAlive(n)
	defer runtime.KeepAlive(g)
	handle := tx.create(&sendDescriptor{name: &n[0], groups: &g[0]})
	if handle == 0 {
		return RateResult{}, errors.New("cannot create private NDI sender")
	}
	defer tx.destroy(handle)
	own := tx.source(handle)
	if own == nil || !ownRateSource(*own, name) || tx.connections(handle, 0) != 0 {
		return RateResult{}, errors.New("could not isolate NDI sender; no receiver opened")
	}
	// Only this sender's descriptor. No finder and no retry against a
	// different source, adapter, profile, or public group.
	meter := newRateMeter(size, rateFrames)
	stream, cancel := context.WithCancel(ctx)
	defer cancel()
	done := make(chan error, 1)
	go func() {
		done <- rx.streamWithStartup(stream, *own, meter, nil, rateWarmup)
		cancel()
	}()
	starts, elapsed, err := meter.transmit(stream, func(f *videoFrame) { tx.send(handle, f) })
	active := tx.connections(handle, 0)
	cancel()
	rxErr := <-done // join before reading the meter or destroying its source
	if ctx.Err() != nil {
		return RateResult{}, ctx.Err()
	}
	if rxErr != nil && !errors.Is(rxErr, context.Canceled) {
		return RateResult{}, rxErr
	}
	if err != nil {
		return RateResult{}, err
	}
	if active < 1 {
		return RateResult{}, errors.New("NDI loopback disconnected")
	}
	// One receiver can represent several SDK connections. After teardown
	// none may remain; never report a shared or ambiguous measurement.
	for until := time.Now().Add(2 * time.Second); tx.connections(handle, 0) != 0; {
		if time.Now().After(until) {
			return RateResult{}, errors.New("NDI loopback did not disconnect")
		}
		select {
		case <-ctx.Done():
			return RateResult{}, ctx.Err()
		case <-time.After(20 * time.Millisecond):
		}
	}
	return meter.result(starts, elapsed)
}

// Use a small Gray-coded marker and its complement. Only one pair of
// blocks changes per numbered frame and total luminance is constant. The
// 8x4 layout fits even the smallest supported 64x64 canvas.
func stampRateFrame(data []byte, width, id int) {
	gray := uint16(id ^ (id >> 1))
	code := uint32(gray) | uint32(^gray)<<16
	for bit := range 32 {
		pixel := uint32(0xff404040)
		if code&(1<<bit) != 0 {
			pixel = 0xffbfbfbf
		}
		for y := range 8 {
			off := ((8*(bit/8)+y)*width + 8*(bit%8)) * 4
			for range 8 {
				binary.LittleEndian.PutUint32(data[off:], pixel)
				off += 4
			}
		}
	}
}

func readRateFrame(data []byte, width int) (int, bool) {
	var code uint32
	for bit := range 32 {
		off := ((8*(bit/8)+4)*width + 8*(bit%8) + 4) * 4
		if data[off+1] > 128 {
			code |= 1 << bit
		}
	}
	gray := uint16(code)
	if uint16(code>>16) != ^gray {
		return 0, false
	}
	id := gray
	for mask := gray >> 1; mask != 0; mask >>= 1 {
		id ^= mask
	}
	return int(id), true
}

type rateMeter struct {
	size                ProgramSize
	ready, drained      chan struct{}
	arrived             []time.Time
	expectData          bool
	warm, last, repeats int
}

func newRateMeter(size ProgramSize, count int) *rateMeter {
	return &rateMeter{size: size, ready: make(chan struct{}), drained: make(chan struct{}), arrived: make([]time.Time, count+1)}
}

// Consume exactly the same VND1 header and validated packed BGRA body as
// Studio. Never retain a borrowed SDK buffer after the capture callback.
func (m *rateMeter) Write(data []byte) (int, error) {
	w, h := m.size.Width, m.size.Height
	if !m.expectData {
		if len(data) != 16 || string(data[:4]) != "VND1" ||
			int(binary.LittleEndian.Uint32(data[4:])) != w ||
			int(binary.LittleEndian.Uint32(data[8:])) != h ||
			int(binary.LittleEndian.Uint32(data[12:])) != 4*w*h {
			return 0, errors.New("unexpected NDI loopback frame dimensions")
		}
		m.expectData = true
		return len(data), nil
	}
	m.expectData = false
	if len(data) != 4*w*h {
		return 0, io.ErrUnexpectedEOF
	}
	now := time.Now()
	id, ok := readRateFrame(data, w)
	if !ok || id > len(m.arrived) || id < m.last {
		return 0, errors.New("invalid or out-of-order NDI loopback marker")
	}
	switch {
	case id == 0:
		m.warm++
		if m.warm == 12 {
			close(m.ready)
		}
	case id == len(m.arrived):
		if id != m.last {
			close(m.drained)
		}
	case id == m.last:
		m.repeats++
	default:
		m.arrived[id] = now
	}
	m.last = id
	return len(data), nil
}

func (m *rateMeter) result(starts []time.Time, elapsed time.Duration) (RateResult, error) {
	ms := elapsed.Round(time.Millisecond).Milliseconds()
	sent := len(starts) - 1
	latencies := make([]time.Duration, 0, sent)
	for id, arrival := range m.arrived {
		if arrival.IsZero() {
			continue
		}
		if id > sent || starts[id].IsZero() || arrival.Before(starts[id]) {
			return RateResult{}, errors.New("unexpected NDI loopback sequence")
		}
		latencies = append(latencies, arrival.Sub(starts[id]))
	}
	got := len(latencies)
	if got < 2 || ms <= 0 {
		return RateResult{}, errors.New("insufficient unique NDI loopback frames")
	}
	slices.Sort(latencies)
	receivedFPS := float64(got*1000) / float64(ms)
	return RateResult{
		Version: 1, Width: m.size.Width, Height: m.size.Height, TargetFPS: rateFPS,
		Sent: sent, Received: got, Missing: sent - got, Repeats: m.repeats, ElapsedMS: ms,
		SendFPS: float64(sent*1000) / float64(ms), ReceiveFPS: receivedFPS,
		P95MS:   latencies[(95*got-1)/100].Seconds() * 1000,
		RawMbps: receivedFPS * float64(m.size.Width*m.size.Height*32) / 1e6,
	}, nil
}

// A scrolling teal/blue gradient. Build one periodic line once, then shift
// each row by a different phase. No desktop, Program or user media input.
func (m *rateMeter) transmit(ctx context.Context, send func(*videoFrame)) ([]time.Time, time.Duration, error) {
	w, h := m.size.Width, m.size.Height
	row := make([]byte, 8*w)
	for x := range w {
		t := min(x, w-x) * 256 / w
		i := 4 * x
		row[i], row[i+1], row[i+2], row[i+3] = byte(185-t/2), byte(55+t), byte(90-t/2), 255
	}
	copy(row[4*w:], row[:4*w])
	data := make([]byte, 4*w*h)
	frame := m.size.header()
	frame.data = &data[0]
	defer runtime.KeepAlive(data)
	draw := func(id int) {
		for y := range h {
			shift := (y*w/h + id*w/180) % w
			copy(data[y*4*w:(y+1)*4*w], row[shift*4:])
		}
		stampRateFrame(data, w, id)
	}
	// Send unnumbered markers through the same encoder during discovery
	// and drain. No numbered images are generated outside the timed window.
	mark := func(id int, ack <-chan struct{}, limit time.Duration) error {
		draw(id)
		until := time.Now().Add(limit)
		for time.Now().Before(until) {
			if err := ctx.Err(); err != nil {
				return err
			}
			send(&frame)
			select {
			case <-ctx.Done():
				return ctx.Err()
			case <-ack:
				return nil
			case <-time.After(time.Second / 24):
			}
		}
		if id == 0 {
			return errors.New("NDI loopback warm-up timed out")
		}
		return errors.New("NDI loopback drain timed out")
	}
	if err := mark(0, m.ready, rateWarmup); err != nil {
		return nil, 0, err
	}
	starts := make([]time.Time, 1, rateFrames+1)
	start := time.Now()
	end := start.Add(rateWindow)
	next := start
	interval := time.Second / rateFPS
	for id := 1; id <= rateFrames; id++ {
		if err := ctx.Err(); err != nil {
			return nil, 0, err
		}
		draw(id)
		if wait := time.Until(next); wait > 0 {
			select {
			case <-ctx.Done():
				return nil, 0, ctx.Err()
			case <-time.After(wait):
			}
		}
		now := time.Now()
		if !now.Before(end) {
			break
		}
		starts = append(starts, now)
		send(&frame)
		next = next.Add(interval)
		// Keep a stable cadence without replaying a backlog after a stall.
		if next.Before(now) {
			next = now.Add(interval)
		}
	}
	if wait := time.Until(end); wait > 0 {
		select {
		case <-ctx.Done():
			return nil, 0, ctx.Err()
		case <-time.After(wait):
		}
	}
	elapsed := time.Since(start)
	if err := mark(len(m.arrived), m.drained, rateDrain); err != nil {
		return nil, 0, err
	}
	return starts, elapsed, nil
}
