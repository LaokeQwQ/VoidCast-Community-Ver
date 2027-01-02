package ndi

import (
	"context"
	"crypto/rand"
	"errors"
	"fmt"
	"io"
	"net/netip"
	"os"
	"runtime"
	"slices"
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
	api, err := sdk.testSender()
	if err != nil {
		t.Fatal(err)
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
					tx := api.create(&sendDescriptor{name: &n[0], groups: &g[0]})
					if tx == 0 {
						t.Fatal("cannot create private sender")
					}
					defer api.destroy(tx)
					own := api.source(tx)
					if own == nil || !ownRateSource(*own, name) || api.connections(tx, 0) != 0 {
						t.Fatal("could not isolate sender descriptor; no receiver opened")
					}
					measureRate(t, size, fps, recv, *own, func(in io.Reader, submit func(*videoFrame)) error {
						return mode.run(size, in, submit)
					}, func(f *videoFrame) { api.send(tx, f) }, func() int32 { return api.connections(tx, 0) })
				}) {
					return
				}
			}
		}
	}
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
	meter := newRateMeter(size, count)
	verify := io.MultiWriter(&colorBars{size: size}, meter)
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
		// Match the private probe's cold-start budget. Once a video
		// frame arrives, every route keeps the ordinary five-second
		// interruption limit. No numbered frame is part of this warm-up.
		rxDone <- recv.streamWithStartup(ctx, own, verify, nil, rateWarmup)
		cancel()
	}()
	// All shutdown paths join both workers before destroying the sender.
	write := func() error {
		if err := ctx.Err(); err != nil {
			return err
		}
		// Mirror write_program_frame in Studio, including the unpadded
		// tail. Only one complete frame is submitted to the SDK.
		if runtime.GOOS == "windows" && len(bars.frame) >= 16<<20 {
			for remaining := bars.frame; len(remaining) > 0; {
				n := min(4<<20, len(remaining))
				if err := writeFrameBytes(out, remaining[:n]); err != nil {
					return err
				}
				remaining = remaining[n:]
			}
			return nil
		}
		return writeFrameBytes(out, bars.frame)
	}
	markers := func(id int, seen <-chan struct{}) (int, error) {
		stampRateFrame(bars.frame, size.Width, id)
		limit := rateDrain
		if id == 0 {
			limit = rateWarmup
		}
		deadline := time.Now().Add(limit)
		for i := 0; time.Now().Before(deadline); i++ {
			if err := write(); err != nil {
				return i, err
			}
			select {
			case <-seen:
				return i + 1, nil
			case <-ctx.Done():
				return i + 1, ctx.Err()
			case <-time.After(time.Second / 24):
			}
		}
		return 0, fmt.Errorf("marker %d not received within %v", id, limit)
	}
	starts := make([]time.Time, count+1)
	writes := make([]time.Duration, 0, count)
	warm, err := markers(0, meter.ready)
	// Log warm-up separately. First-frame discovery and drain must
	// not inflate the throughput or encoder percentiles.
	t.Logf("warm-up markers=%d", warm)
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
