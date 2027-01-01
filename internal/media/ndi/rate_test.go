package ndi

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"os"
	"path/filepath"
	"strings"
	"sync/atomic"
	"testing"
	"testing/synctest"
	"time"
	"unsafe"
)

func TestRateProfileAndSourceIsolation(t *testing.T) {
	dir := t.TempDir()
	first, err := loopbackProfile(dir)
	if err != nil {
		t.Fatal(err)
	}
	other, err := loopbackProfile(t.TempDir())
	if err != nil || first == other || len(first) < 20 {
		t.Fatal("private groups must be independent", err)
	}
	path := filepath.Join(dir, "ndi-config.v1.json")
	data, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	var config struct {
		NDI struct {
			Groups   struct{ Send, Recv string }
			Adapters struct{ Allowed []string }
		}
	}
	if json.Unmarshal(data, &config) != nil || config.NDI.Groups.Send != first || config.NDI.Groups.Recv != first ||
		len(config.NDI.Adapters.Allowed) != 1 || config.NDI.Adapters.Allowed[0] != "127.0.0.1" {
		t.Fatalf("invalid profile %s", data)
	}
	if _, err := loopbackProfile(dir); err == nil {
		t.Fatal("reused existing profile")
	}
	if after, err := os.ReadFile(path); err != nil || !bytes.Equal(data, after) {
		t.Fatal("changed existing profile")
	}
	for _, tc := range []struct {
		name, address string
		ok            bool
	}{
		{"local (ours)", "127.0.0.1:5960", true},
		{"ours", "", true}, // SDK variants which return a name, not a URL
		{"local (ours)", "0.0.0.0:5960", false},
		{"local (ours)", "192.0.2.1:5960", false},
		{"local (ours)", "localhost:5960", false},
		{"local (other)", "127.0.0.1:5960", false},
		{"not-ours", "", false},
	} {
		src := mockSource(tc.name)
		if tc.address != "" {
			src.address = mockSource(tc.address).name
		}
		if ownRateSource(src, "ours") != tc.ok {
			t.Errorf("isolation: %+v", tc)
		}
	}
}

// Check both normal SDK descriptors: the benchmark uses the Program
// encoder's exact frame header and the external input's highest-bandwidth
// receiver. No vendor library or network is used by this test.
func TestRateHighBandwidthRoundTrip(t *testing.T) {
	synctest.Test(t, func(t *testing.T) {
		size := ProgramSize{64, 64}
		// Some Windows SDK runs resolve the sender only after the
		// ordinary five-second deadline. Keep setup out of the result.
		resolved := time.Now().Add(5600 * time.Millisecond)
		var active atomic.Bool
		var source sdkSource
		var closed bool
		frames := make(chan []byte, 2)
		tx := testSenderAPI{
			senderAPI: senderAPI{
				create: func(desc *sendDescriptor) uintptr {
					name := sourceName(desc.name)
					if !strings.HasPrefix(name, "VCtest") || len(name) < 20 || sourceName(desc.groups) != "private" || desc.clockVideo != 0 {
						t.Fatal("sender not isolated or paced by two clocks")
					}
					source = mockSource("test (" + name + ")")
					source.address = mockSource("127.0.0.1:5960").name
					return 1
				},
				send: func(_ uintptr, f *videoFrame) {
					if f.fourCC != 0x41524742 || f.format != 1 || f.width != 64 || f.height != 64 || f.stride != 256 || f.rateN != 60 || f.rateD != 1 {
						t.Fatalf("expected native 60p BGRA: %+v", f)
					}
					if time.Now().Before(resolved) {
						return
					}
					data := bytes.Clone(unsafe.Slice(f.data, 4*64*64))
					id, ok := readRateFrame(data, 64)
					if !ok {
						t.Fatal("invalid marker")
					}
					if id != 3 {
						frames <- data
					}
					if id == 5 {
						frames <- data
					}
				},
				destroy: func(uintptr) {
					if active.Load() {
						t.Error("sender destroyed before receiver")
					}
					closed = true
				},
			},
			source: func(uintptr) *sdkSource { return &source },
			connections: func(uintptr, uint32) int32 {
				if active.Load() {
					return 2
				}
				return 0
			},
		}
		rx := receiverAPI{
			create: func(desc *receiveDescriptor) uintptr {
				if desc.bandwidth != 100 || desc.color != 0 || desc.videoFields != 0 || desc.source != source {
					t.Error("expected highest progressive bandwidth and own source")
				}
				active.Store(true)
				return 2
			},
			capture: func(_ uintptr, f *videoFrame, _, _ uintptr, timeout uint32) int32 {
				select {
				case data := <-frames:
					time.Sleep(3 * time.Millisecond)
					*f = size.header()
					f.data = &data[0]
					return captureVideo
				case <-time.After(time.Duration(timeout) * time.Millisecond):
					return 0
				}
			},
			free:    func(uintptr, *videoFrame) {},
			destroy: func(uintptr) { active.Store(false) },
		}
		actual, err := tx.measure(t.Context(), rx, size, "private")
		if err != nil {
			t.Fatal(err)
		}
		fps := float64(359) / 6
		if !closed || actual.Version != 1 || actual.ElapsedMS != 6000 || actual.Sent != 360 || actual.Received != 359 || actual.Repeats != 1 || actual.Missing != 1 ||
			actual.SendFPS != 60 || actual.ReceiveFPS != fps || actual.RawMbps != fps*64*64*32/1e6 || actual.P95MS != 3 {
			t.Fatalf("wrong actual measurements: %+v", actual)
		}
	})
}

func TestRateRejectsUnexpectedDescriptorAndExistingListeners(t *testing.T) {
	for _, listener := range []bool{false, true} {
		var src sdkSource
		closed := false
		tx := testSenderAPI{
			senderAPI: senderAPI{
				create: func(desc *sendDescriptor) uintptr {
					src = sdkSource{name: desc.name}
					if !listener {
						src.address = mockSource("192.0.2.1:5960").name
					}
					return 1
				},
				destroy: func(uintptr) { closed = true },
			},
			source: func(uintptr) *sdkSource { return &src },
			connections: func(uintptr, uint32) int32 {
				if listener {
					return 1
				}
				return 0
			},
		}
		// A nil receiver API also asserts that no capture was attempted.
		if _, err := tx.measure(t.Context(), receiverAPI{}, ProgramSize{64, 64}, "private"); err == nil || !closed {
			t.Fatalf("listener=%t error=%v closed=%t", listener, err, closed)
		}
	}
}

func TestRateMarkerAndTimeout(t *testing.T) {
	for _, w := range []int{64, 66, 1920, 8192} {
		b := make([]byte, 4*w*64)
		for _, id := range []int{0, 1, 127, 256, 360, 361, 601} {
			stampRateFrame(b, w, id)
			if got, ok := readRateFrame(b, w); !ok || got != id {
				t.Fatalf("invalid marker w=%d id=%d", w, id)
			}
			b[(4*w+4)*4+1] ^= 255
			if _, ok := readRateFrame(b, w); ok {
				t.Fatal("accepted damaged marker")
			}
		}
	}
	synctest.Test(t, func(t *testing.T) {
		meter := newRateMeter(ProgramSize{64, 64}, rateFrames)
		if _, _, err := meter.transmit(t.Context(), func(*videoFrame) {}); err == nil {
			t.Fatal("no warmup timeout")
		}
		ctx, cancel := context.WithCancel(t.Context())
		defer cancel()
		if _, _, err := meter.transmit(ctx, func(*videoFrame) { cancel() }); !errors.Is(err, context.Canceled) {
			t.Fatal("ignored cancellation", err)
		}
	})
}

// A slow SDK must not turn six seconds of load into a fixed 360-frame test
// or report its advertised 60 Hz as the measured frame rate.
func TestRateSlowSenderWindow(t *testing.T) {
	synctest.Test(t, func(t *testing.T) {
		meter := newRateMeter(ProgramSize{66, 65}, rateFrames)
		var wire framePipe
		starts, elapsed, err := meter.transmit(t.Context(), func(frame *videoFrame) {
			time.Sleep(40 * time.Millisecond)
			if err := wire.write(meter, frame); err != nil {
				t.Fatal(err)
			}
		})
		if err != nil {
			t.Fatal(err)
		}
		actual, err := meter.result(starts, elapsed)
		if err != nil || actual.ElapsedMS != 6000 || actual.Sent != 150 || actual.SendFPS != 25 ||
			actual.Received != 150 || actual.ReceiveFPS != 25 || actual.P95MS != 40 {
			t.Fatalf("unexpected slow SDK measurement: %+v, %v", actual, err)
		}
	})
}
