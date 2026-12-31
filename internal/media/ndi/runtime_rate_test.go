package ndi

import (
	"context"
	"crypto/rand"
	"encoding/binary"
	"errors"
	"fmt"
	"io"
	"net/netip"
	"os"
	"runtime"
	"slices"
	"strings"
	"testing"
	"time"
)

// TestRuntimeRateLoopback is opt-in. Run alone, without other NDI tests:
// VOIDCAST_NDI_RATE_TEST=1 go test -count=1 -v -timeout=5m ./internal/media/ndi -run '^TestRuntimeRateLoopback$'
// VOIDCAST_NDI_RATE_DOUBLE_FIRST=1 reverses the order to check for thermal bias.
// VOIDCAST_NDI_RATE_LONG=1 extends each 4-second target to 10 seconds.
//
// Real SDK, one process, one OS pipe; no Studio, GPU or remote receiver.
// Use only our own sender's source descriptor. Never enumerate sources or
// fall back to another adapter, default profile, group or a named camera.
func TestRuntimeRateLoopback(t *testing.T) {
	if os.Getenv("VOIDCAST_NDI_RATE_TEST") != "1" {
		t.Skip("set VOIDCAST_NDI_RATE_TEST=1 to run the installed SDK loopback")
	}
	info, err := DiscoverRuntime(nil, "")
	if err != nil {
		t.Fatal(err)
	}
	group := "VC" + rand.Text()
	dir := packageProfile(t, netip.MustParseAddr("127.0.0.1"), group)
	t.Setenv("NDI_CONFIG_DIR", dir)
	sdk, err := Open(info, dir)
	if err != nil {
		t.Fatal(err)
	}
	defer sdk.Close()
	recv, err := sdk.receiver()
	if err != nil {
		t.Fatal(err)
	}
	var create func(*sendDescriptor) uintptr
	var source func(uintptr) *sdkSource
	var send func(uintptr, *videoFrame)
	var destroy func(uintptr)
	var connections func(uintptr, uint32) int32
	for symbol, binding := range map[string]any{
		"NDIlib_send_create":             &create,
		"NDIlib_send_get_source_name":    &source,
		"NDIlib_send_send_video_v2":      &send,
		"NDIlib_send_destroy":            &destroy,
		"NDIlib_send_get_no_connections": &connections,
	} {
		if err := sdk.bind(symbol, binding); err != nil {
			t.Fatal(err)
		}
	}
	modes := []struct {
		name string
		run  func(ProgramSize, io.Reader, func(*videoFrame)) error
	}{{"serial", ProgramSize.streamSerial}, {"double", ProgramSize.streamDouble}, {"auto", ProgramSize.stream}}
	if os.Getenv("VOIDCAST_NDI_RATE_DOUBLE_FIRST") == "1" {
		modes[0], modes[1] = modes[1], modes[0]
	}
	for _, size := range []ProgramSize{{1920, 1080}, {3840, 2160}} {
		if err := size.Validate(); err != nil {
			t.Fatal(err)
		}
		for _, fps := range []int{30, 60, 0} {
			for _, mode := range modes {
				label := fmt.Sprintf("%dp/%d/%s", size.Height, fps, mode.name)
				if !t.Run(label, func(t *testing.T) {
					workers := runtime.GOMAXPROCS(0)
					t.Logf("GOMAXPROCS=%d auto_single=%t", workers, size.singleBuffer(workers))
					name := "VCtest" + rand.Text()
					n, g := []byte(name+"\x00"), []byte(group+"\x00")
					defer runtime.KeepAlive(n)
					defer runtime.KeepAlive(g)
					tx := create(&sendDescriptor{name: &n[0], groups: &g[0]})
					if tx == 0 {
						t.Fatal("cannot create private sender")
					}
					defer destroy(tx)
					own := source(tx)
					if own == nil || !ownRateSource(*own, name) || connections(tx, 0) != 0 {
						t.Fatal("could not isolate sender descriptor; no receiver opened")
					}
					measureRate(t, size, fps, recv, *own, func(in io.Reader, submit func(*videoFrame)) error {
						return mode.run(size, in, submit)
					}, func(f *videoFrame) { send(tx, f) }, func() int32 { return connections(tx, 0) })
				}) {
					return
				}
			}
		}
	}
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

// Encode an ID and its complement in 32 high-contrast blocks. Measure unique
// images, not capture callbacks, nominal frame metadata or SDK timestamps.
func stampRateFrame(data []byte, width, id int) {
	code := uint32(id) | uint32(^uint16(id))<<16
	for bit := range 32 {
		pixel := uint32(0xff101010)
		if code&(1<<bit) != 0 {
			pixel = 0xffeeeeee
		}
		for y := 16; y < 32; y++ {
			off := (y*width + 16*(1+bit)) * 4
			for range 16 {
				binary.LittleEndian.PutUint32(data[off:], pixel)
				off += 4
			}
		}
	}
}

type rateMeter struct {
	colorBars
	ready, drained chan struct{}
	arrived        []time.Time
	last, repeats  int
}

func (m *rateMeter) Write(data []byte) (int, error) {
	body := m.expectData
	n, err := m.colorBars.Write(data)
	if !body || err != nil {
		return n, err
	}
	now := time.Now()
	var code uint32
	for bit := range 32 {
		off := (24*m.size.Width + 16*(1+bit) + 8) * 4
		if data[off+1] > 128 {
			code |= 1 << bit
		}
	}
	id := int(uint16(code))
	if uint16(code>>16) != ^uint16(code) || id > len(m.arrived) || id < m.last {
		return 0, errors.New("invalid or out-of-order frame marker")
	}
	switch {
	case id == 0:
		if m.count == 12 {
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
	return n, nil
}

func measureRate(t *testing.T, size ProgramSize, fps int, recv receiverAPI, own sdkSource,
	run func(io.Reader, func(*videoFrame)) error, send func(*videoFrame), connections func() int32) {
	t.Helper()
	ctx, cancel := context.WithTimeout(t.Context(), 45*time.Second)
	defer cancel()
	// Zero is an unpaced saturation probe; use the 60 Hz frame count.
	seconds := 4
	if os.Getenv("VOIDCAST_NDI_RATE_LONG") == "1" {
		seconds = 10
	}
	count := seconds * fps
	if fps == 0 {
		count = seconds * 60
	}
	meter := rateMeter{
		colorBars: colorBars{size: size}, ready: make(chan struct{}),
		drained: make(chan struct{}), arrived: make([]time.Time, count+1),
	}
	bars := newPackageBars(ctx, size)
	bars.tick.Stop()
	in, out, err := os.Pipe()
	if err != nil {
		t.Fatal(err)
	}
	txDone, rxDone := make(chan error, 1), make(chan error, 1)
	var sends []time.Duration
	go func() {
		defer in.Close()
		txDone <- run(in, func(f *videoFrame) {
			start := time.Now()
			send(f)
			sends = append(sends, time.Since(start))
		})
	}()
	go func() {
		rxDone <- recv.stream(ctx, own, &meter, nil)
		cancel()
	}()
	// All shutdown paths join both workers before destroying the sender.
	write := func() error {
		if err := ctx.Err(); err != nil {
			return err
		}
		return writeFrameBytes(out, bars.frame)
	}
	markers := func(id int, seen <-chan struct{}) (int, error) {
		stampRateFrame(bars.frame, size.Width, id)
		for i := 0; i < 300; i++ {
			if err := write(); err != nil {
				return i, err
			}
			select {
			case <-seen:
				return i + 1, nil
			case <-time.After(time.Second / 60):
			}
		}
		return 0, errors.New("marker timeout")
	}
	starts := make([]time.Time, count+1)
	writes := make([]time.Duration, 0, count)
	warm, err := markers(0, meter.ready)
	begin := time.Now()
	for id := 1; id <= count && err == nil; id++ {
		stampRateFrame(bars.frame, size.Width, id)
		if fps != 0 {
			time.Sleep(time.Until(begin.Add(time.Duration(id-1) * time.Second / time.Duration(fps))))
		}
		starts[id] = time.Now()
		err = write()
		writes = append(writes, time.Since(starts[id]))
	}
	if err == nil {
		_, err = markers(count+1, meter.drained)
	}
	out.Close()
	txErr := <-txDone
	// Report SDK connections, not unique devices. One receiver may
	// contribute more than one SDK connection.
	active := connections()
	cancel()
	rxErr := <-rxDone
	after := connections()
	for i := 0; i < 100 && after > 0; i++ {
		time.Sleep(20 * time.Millisecond)
		after = connections()
	}
	if err != nil || txErr != nil || !errors.Is(rxErr, context.Canceled) || active < 1 || after != 0 || len(sends) < warm+count {
		t.Fatalf("loopback write=%v send=%v receive=%v SDK connections=0/%d/%d", err, txErr, rxErr, active, after)
	}
	latencies := make([]time.Duration, 0, count)
	var first, last time.Time
	for id, arrival := range meter.arrived {
		if !arrival.IsZero() {
			if first.IsZero() {
				first = arrival
			}
			last = arrival
			latencies = append(latencies, arrival.Sub(starts[id]))
		}
	}
	got := len(latencies)
	if got < 2 || !last.After(first) {
		t.Fatal("insufficient unique frames")
	}
	summary := func(d []time.Duration) string {
		slices.Sort(d)
		return fmt.Sprintf("%.2f/%.2f", d[(len(d)-1)/2].Seconds()*1e3, d[(95*len(d)-1)/100].Seconds()*1e3)
	}
	budget := time.Second / 60
	if fps > 0 {
		budget = time.Second / time.Duration(fps)
	}
	slow := 0
	for _, d := range writes {
		if d > budget {
			slow++
		}
	}
	t.Logf("SDK connections=0/%d/%d tx=%.2f rx=%.2f unique=%d/%d missing=%d repeats=%d p50/p95_ms latency=%s write=%s send=%s over_budget=%d",
		active, after, float64(count-1)/starts[count].Sub(starts[1]).Seconds(), float64(got-1)/last.Sub(first).Seconds(),
		got, count, count-got, meter.repeats, summary(latencies), summary(writes), summary(sends[warm:warm+count]), slow)
}
