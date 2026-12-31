package ndi

import (
	"bufio"
	"context"
	"crypto/rand"
	"encoding/binary"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"net/netip"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"slices"
	"strings"
	"testing"
	"time"
)

// TestPackagedNDI exercises a built helper, not a replacement network service.
// Run in its own test process: VOIDCAST_NDI_PACKAGE_TEST=1, VOIDCAST_NDI_HELPER
// set to the absolute packaged executable, go test -count=1 -v -run ^TestPackagedNDI$.
// Optional VOIDCAST_NDI_PACKAGE_STATUS=1 asserts the count stream before and during reception.
// Optional VOIDCAST_NDI_PACKAGE_LONG=1: 1800 UHD frames instead of 120 per size.
// Only on macOS, VOIDCAST_NDI_PACKAGE_LAN=1 opts into Bonjour on the LAN.
// Send deliberately tests Program even if the helper cannot discover any inputs.
func TestPackagedNDI(t *testing.T) {
	if os.Getenv("VOIDCAST_NDI_PACKAGE_TEST") != "1" {
		t.Skip("set VOIDCAST_NDI_PACKAGE_TEST=1 to test a packaged helper")
	}
	exe := os.Getenv("VOIDCAST_NDI_HELPER")
	name := "voidcast-network"
	if runtime.GOOS == "windows" {
		name += ".exe"
	}
	if !filepath.IsAbs(exe) || filepath.Base(exe) != name {
		t.Fatalf("VOIDCAST_NDI_HELPER must be an absolute path to %s", name)
	}
	if st, err := os.Lstat(exe); err != nil || !st.Mode().IsRegular() {
		t.Fatal("missing or invalid packaged executable")
	}
	ip := netip.MustParseAddr("127.0.0.1")
	if os.Getenv("VOIDCAST_NDI_PACKAGE_LAN") == "1" {
		if runtime.GOOS != "darwin" {
			t.Fatal("LAN discovery opt-in is macOS only")
		}
		ip = netip.IPv4Unspecified()
	}
	info, err := DiscoverRuntime(nil, "")
	if err != nil {
		t.Fatal(err)
	}
	sizes := []ProgramSize{{1920, 1080}, {3840, 2160}}
	count := 120
	if os.Getenv("VOIDCAST_NDI_PACKAGE_LONG") == "1" {
		sizes = sizes[1:]
		count = 1800
	}
	for _, size := range sizes {
		t.Run(fmt.Sprintf("%dx%d", size.Width, size.Height), func(t *testing.T) {
			for _, mode := range []string{"Send", "Duplex"} {
				t.Run(mode, func(t *testing.T) {
					group := "VC" + rand.Text()
					local := packageProfile(t, ip, group)
					t.Setenv("NDI_CONFIG_DIR", local)
					sdk, err := Open(info, local)
					if err != nil {
						t.Fatal(err)
					}
					t.Cleanup(sdk.Close)
					limit := 45 * time.Second
					if count > 120 {
						limit = 3 * time.Minute
					}
					ctx, cancel := context.WithTimeout(t.Context(), limit)
					defer cancel()
					p := packageRun{ctx, sdk, exe, packageProfile(t, ip, group), ip.String(), group, size}
					p.check(t, mode == "Duplex", count)
				})
			}
		})
	}
}

// Never read or mutate a default NDI profile. The SDK and the helper each get
// their own directory; only the freshly generated discovery group is shared.
func packageProfile(t *testing.T, ip netip.Addr, group string) string {
	t.Helper()
	dir := t.TempDir()
	config := fmt.Sprintf(`{"ndi":{"groups":{"send":%q,"recv":%q}}}`, group, group)
	if err := os.WriteFile(filepath.Join(dir, "ndi-config.v1.json"), []byte(config), 0600); err != nil {
		t.Fatal(err)
	}
	if err := WriteAdapterConfig(dir, ip); err != nil {
		t.Fatal(err)
	}
	return dir
}

type packageRun struct {
	ctx                     context.Context
	sdk                     *Runtime
	exe, profile, ip, group string
	size                    ProgramSize
}

type packageHelper struct {
	cmd *exec.Cmd
	in  io.WriteCloser
	out io.Reader
}

func (p packageRun) launch(t *testing.T, args ...string) packageHelper {
	t.Helper()
	cmd := exec.CommandContext(p.ctx, p.exe, append([]string{"--config-dir", p.profile, "--ndi-ip", p.ip}, args...)...)
	cmd.Env = append(os.Environ(), "NDI_CONFIG_DIR="+p.profile, "VOIDCAST_NDI_TX_STATUS="+os.Getenv("VOIDCAST_NDI_PACKAGE_STATUS"))
	in, err := cmd.StdinPipe()
	if err != nil {
		t.Fatal(err)
	}
	out, err := cmd.StdoutPipe()
	if err != nil {
		in.Close()
		t.Fatal(err)
	}
	if err := cmd.Start(); err != nil {
		in.Close()
		out.Close()
		t.Fatal(err)
	}
	t.Cleanup(func() {
		if cmd.ProcessState == nil {
			in.Close()
			_ = cmd.Process.Kill()
			_ = cmd.Wait()
		}
	})
	return packageHelper{cmd, in, out}
}

// EOF on stdin is the normal shutdown signal. Drain the last partial pipe
// transfer before Wait; CommandContext also bounds a stuck discovery or SDK.
func (h packageHelper) finish(t *testing.T) {
	t.Helper()
	h.in.Close()
	if _, err := io.Copy(io.Discard, h.out); err != nil {
		t.Fatal(err)
	}
	if err := h.cmd.Wait(); err != nil {
		t.Fatal(err)
	}
}

func (p packageRun) input(t *testing.T, bars *packageBars) packageHelper {
	t.Helper()
	name := p.group + " Camera"
	ready := make(chan struct{})
	done := make(chan error, 1)
	go func() { done <- sendTestCamera(p.sdk, bars, p.size, name, p.group, ready); close(done) }()
	t.Cleanup(func() {
		if err := <-done; err != nil {
			t.Error(err)
		}
	})
	select {
	case <-ready:
	case err := <-done:
		t.Fatalf("synthetic camera failed: %v", err)
	case <-p.ctx.Done():
		t.Fatal(p.ctx.Err())
	}
	for retry := 0; retry < 3; retry++ {
		list := p.launch(t, "--list-ndi")
		var rows struct{ Sources []Source }
		if err := json.NewDecoder(io.LimitReader(list.out, 1<<20)).Decode(&rows); err != nil {
			t.Fatal(err)
		}
		list.finish(t)
		var id string
		for _, s := range rows.Sources {
			if programName(s.Name) {
				t.Fatal("Program is selectable as input")
			}
			if strings.Contains(s.Name, name) {
				if id != "" {
					t.Fatal("ambiguous test camera")
				}
				id = s.ID
			}
		}
		if ValidSourceID(id) {
			return p.launch(t, "--receive-ndi", "--source-id", id)
		}
	}
	t.Fatal("packaged helper did not discover the synthetic camera")
	return packageHelper{}
}

// The isolated group is still empty and no BGRA bytes have been sent.
// Drain throughout the test, including the long run, as Studio would.
func (h packageHelper) monitorConnections(t *testing.T, scan *bufio.Scanner) func() {
	t.Helper()
	count := func() int32 {
		var row struct{ Receivers *int32 }
		if json.Unmarshal(scan.Bytes(), &row) != nil || row.Receivers == nil {
			return -1
		}
		return *row.Receivers
	}
	if !scan.Scan() || count() != 0 {
		t.Fatal("expected zero receivers while idle")
	}
	type samples struct{ total, active, invalid int }
	done := make(chan samples, 1)
	go func() {
		var s samples
		for scan.Scan() {
			s.total++
			n := count()
			if n < 0 {
				s.invalid++
			} else if n > 0 {
				s.active++
			}
		}
		done <- s
	}()
	return func() {
		t.Helper()
		h.in.Close()
		s := <-done
		if err := h.cmd.Wait(); err != nil {
			t.Fatal(err)
		}
		if scan.Err() != nil || s.active == 0 || s.invalid != 0 {
			t.Fatalf("invalid sender status: %+v, %v", s, scan.Err())
		}
		t.Logf("idle: 0 connections; active reports: %d/%d", s.active, s.total)
	}
}

func (p packageRun) check(t *testing.T, duplex bool, count int) {
	tx := p.launch(t, "--send-ndi", fmt.Sprintf("--width=%d", p.size.Width), fmt.Sprintf("--height=%d", p.size.Height))
	var hello struct {
		Message       string
		Width, Height int
		Status        bool `json:"tx_status"`
		Ready         bool `json:"ndi_available"`
	}
	scan := bufio.NewScanner(tx.out)
	scan.Buffer(make([]byte, 4096), 4096)
	if !scan.Scan() || json.Unmarshal(scan.Bytes(), &hello) != nil || !hello.Ready || hello.Message != "VoidCast Program" || hello.Width != p.size.Width || hello.Height != p.size.Height || hello.Status != (os.Getenv("VOIDCAST_NDI_PACKAGE_STATUS") == "1") {
		t.Fatal("invalid packaged sender handshake")
	}
	finish := func() { tx.finish(t) }
	if hello.Status {
		finish = tx.monitorConnections(t, scan)
	}

	bars := newPackageBars(p.ctx, p.size)
	t.Cleanup(bars.tick.Stop)
	var rx packageHelper
	if duplex {
		rx = p.input(t, bars)
	}
	source := packageMeter{colorBars: colorBars{size: p.size}}
	monitor := source
	capture, stop := context.WithCancel(p.ctx)
	end := make(chan error, 1)
	var first, last time.Time
	go func() {
		end <- receiveTestProgram(capture, p.sdk, p.group, &monitor, func() {
			if monitor.count == 1 {
				first = time.Now()
			}
			if monitor.count == count {
				last = time.Now()
				stop()
			}
		})
		close(end)
	}()
	defer func() { stop(); <-end }()
	header := make([]byte, 16)
	// The sender consumes a frame synchronously; it can use the generated
	// pixels until the next tick. Duplex must not share the camera's buffer.
	data := bars.frame
	var reads []time.Duration
	if duplex {
		data = make([]byte, len(bars.frame))
		reads = make([]time.Duration, 0, count+120)
	}
	writes := make([]time.Duration, 0, count+120)
	for {
		select {
		case err := <-end:
			if !errors.Is(err, context.Canceled) || monitor.count != count {
				t.Fatalf("monitor: %d/%d frames, %v", monitor.count, count, err)
			}
			if !monitor.motion() || (duplex && !source.motion()) {
				t.Fatal("missing moving marker")
			}
			dt := last.Sub(first)
			t.Logf("monitor: %d frames, marker dark/light %d/%d, %.2f fps over %v", count, monitor.dark, monitor.light, float64(count-1)/dt.Seconds(), dt)
			finish()
			if duplex {
				rx.finish(t)
				logPipeTimes(t, "receive + validate", reads)
			}
			logPipeTimes(t, "send pipe", writes)
			return
		case <-p.ctx.Done():
			t.Fatal(p.ctx.Err())
		default:
		}
		if duplex {
			start := time.Now()
			for _, buf := range [][]byte{header, data} {
				if _, err := io.ReadFull(rx.out, buf); err != nil {
					t.Fatalf("helper receive: %v", err)
				}
				if _, err := source.Write(buf); err != nil {
					t.Fatal(err)
				}
			}
			reads = append(reads, time.Since(start))
		} else if err := bars.advance(); err != nil {
			t.Fatal(err)
		}
		start := time.Now()
		if err := writeFrameBytes(tx.in, data); err != nil {
			t.Fatal(err)
		}
		writes = append(writes, time.Since(start))
	}
}

// Endpoint wall time includes scheduling and backpressure, not just I/O.
// Completed transfers can exceed monitor frames while that receiver starts
// and stops. Sort only after shutdown; no per-frame logging.
func logPipeTimes(t *testing.T, label string, samples []time.Duration) {
	n := len(samples)
	if n == 0 {
		t.Fatalf("%s: no transfers", label)
	}
	slices.Sort(samples)
	var slow int
	for _, d := range samples {
		if d > time.Second/30 {
			slow++
		}
	}
	t.Logf("%s: %d frames, p50=%v p95=%v over 1/30s=%d",
		label, n, samples[(n-1)/2], samples[(95*n-1)/100], slow)
}

// Red and blue bars at 30 Hz. The green channel in a small central square
// alternates every nine frames, so a sender repeating its first image fails.
type packageBars struct {
	ctx         context.Context
	tick        *time.Ticker
	frame, rest []byte
	size        ProgramSize
	index       int
}

func newPackageBars(ctx context.Context, s ProgramSize) *packageBars {
	data := make([]byte, 4*s.Width*s.Height)
	for i := 0; i < len(data); i += 4 {
		color := uint32(0xff1938da)
		if i/4%s.Width < s.Width/2 {
			color = 0xffda3819
		}
		binary.LittleEndian.PutUint32(data[i:], color)
	}
	return &packageBars{ctx: ctx, tick: time.NewTicker(time.Second / 30), frame: data, size: s}
}

func (b *packageBars) advance() error {
	select {
	case <-b.ctx.Done():
		return io.EOF
	case <-b.tick.C:
	}
	center := b.size.Height/2*b.size.Width + b.size.Width/2
	for y := -12; y < 12; y++ {
		for x := -12; x < 12; x++ {
			b.frame[(center+y*b.size.Width+x)*4+1] = byte((b.index/9%2)*190 + 30)
		}
	}
	b.index++
	return nil
}

func (b *packageBars) Read(buf []byte) (int, error) {
	if len(b.rest) == 0 {
		if err := b.advance(); err != nil {
			return 0, err
		}
		b.rest = b.frame
	}
	n := copy(buf, b.rest)
	b.rest = b.rest[n:]
	return n, nil
}

type packageMeter struct {
	colorBars
	dark, light int
}

func (m *packageMeter) motion() bool { return m.dark > 0 && m.light > 0 }

func (m *packageMeter) Write(data []byte) (int, error) {
	body := m.expectData
	n, err := m.colorBars.Write(data)
	if err == nil && body {
		g := data[(m.size.Height/2*m.size.Width+m.size.Width/2+5)*4+1]
		if g < 90 {
			m.dark++
		} else if g > 145 {
			m.light++
		}
	}
	return n, err
}
