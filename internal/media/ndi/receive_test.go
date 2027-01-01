package ndi

import (
	"bytes"
	"context"
	"encoding/binary"
	"errors"
	"fmt"
	"io"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"testing/synctest"
	"time"
	"unsafe"
)

func mockSource(name string) sdkSource {
	b := append([]byte(name), 0)
	return sdkSource{name: &b[0]}
}

func TestReceiverAndFinder64BitABI(t *testing.T) {
	if unsafe.Sizeof(uintptr(0)) != 8 {
		t.Skip("64-bit SDK only")
	}
	var r receiveDescriptor
	var f findDescriptor
	var s sdkSource
	if unsafe.Sizeof(r) != 40 || unsafe.Offsetof(r.source) != 0 || unsafe.Offsetof(r.color) != 16 ||
		unsafe.Offsetof(r.bandwidth) != 20 || unsafe.Offsetof(r.videoFields) != 24 || unsafe.Offsetof(r.name) != 32 ||
		unsafe.Sizeof(f) != 24 || unsafe.Offsetof(f.groups) != 8 || unsafe.Offsetof(f.extra) != 16 ||
		unsafe.Sizeof(s) != 16 || unsafe.Offsetof(s.address) != 8 {
		t.Fatal("SDK receiver descriptor layout changed")
	}
}

func TestDiscoveryFiltersLocalOutputAndAmbiguousLabels(t *testing.T) {
	a, b := mockSource("Booth (Camera)"), mockSource("远端 (VoidCast Program 2)")
	same := mockSource("BOOTH (VoidCast Program)")
	all := []sdkSource{b, same, mockSource("Booth (VoidCast Program 3)"), mockSource("FOH (Camera)"), a, mockSource("FOH (Camera) "), mockSource("Same"), mockSource("Same"), {}, mockSource("Bad\nname"), mockSource("bad\xff"), mockSource("test\u202eabc"), mockSource("   "), mockSource(strings.Repeat("x", 513))}
	rows := inventory(all, []sdkSource{b, same}, "booth.local")
	if len(rows) != 2 || rows[0].Name != "Booth (Camera)" || rows[1].Name != "远端 (VoidCast Program 2)" || rows[1].sdk.name != b.name {
		t.Fatalf("bad filtered rows: %+v", rows)
	}
	if !ValidSourceID(rows[1].ID) || rows[1].ID == rows[0].ID || rows[1].ID != inventory([]sdkSource{b}, []sdkSource{b}, "Booth")[0].ID {
		t.Fatal("identity changed with ordering")
	}
	if len(inventory([]sdkSource{b}, nil, "Booth")) != 0 {
		t.Fatal("unconfirmed Program passed")
	}
	name := strings.Repeat("z", maxNameBytes)
	if sourceName(mockSource(name).name) != name {
		t.Fatal("exact name limit rejected")
	}
	if sourceName(mockSource(name+"x").name) != "" {
		t.Fatal("oversize name not rejected")
	}
	for _, id := range []string{"", "12345", strings.Repeat("a", 65), strings.Repeat("A", 64), strings.Repeat("g", 64)} {
		if ValidSourceID(id) {
			t.Fatal(id)
		}
	}
}

func TestSelectedSourceLivesUntilReceiverReturns(t *testing.T) {
	text := "Fixture (Key)"
	all := []sdkSource{mockSource("Fixture (Other)"), mockSource(text)}
	wanted := inventory(all, nil, "")[0].ID
	active, waits := 0, 0
	api := finderAPI{
		create: func(d *findDescriptor) uintptr {
			active++
			if active == 1 && d.local == 0 || active == 2 && d.local != 0 {
				t.Fatal("local policy")
			}
			return uintptr(active)
		},
		destroy: func(uintptr) { active-- },
		wait: func(_ uintptr, ms uint32) bool {
			if ms == 0 || ms > 100 {
				t.Fatalf("cancel window too long: %d", ms)
			}
			waits++
			return true
		},
		current: func(f uintptr, n *uint32) *sdkSource {
			if f == 1 {
				*n = uint32(len(all))
				return &all[0]
			}
			return nil
		},
	}
	sentinel := errors.New("done")
	err := api.discover(context.Background(), wanted, func(rows []candidate) error {
		if active != 2 || len(rows) != 1 || sourceName(rows[0].sdk.name) != text {
			t.Fatal("wrong discovery lifetime/source")
		}
		return sentinel
	})
	if !errors.Is(err, sentinel) || active != 0 || waits != 1 {
		t.Fatalf("lifetime %d %d: %v", active, waits, err)
	}
	ctx, cancel := context.WithCancel(context.Background())
	api.wait = func(uintptr, uint32) bool { cancel(); return false }
	if !errors.Is(api.discover(ctx, wanted, nil), context.Canceled) || active != 0 {
		t.Fatal("did not stop discovery")
	}
	if !errors.Is(api.discover(ctx, "", nil), context.Canceled) || active != 0 {
		t.Fatal("started canceled discovery")
	}
	api.current = func(f uintptr, n *uint32) *sdkSource { *n = maxNativeSources + 1; return &all[0] }
	if _, err := api.sources(1); err == nil {
		t.Fatal("oversized SDK count")
	}
	api.current = func(f uintptr, n *uint32) *sdkSource { *n = 1; return nil }
	if _, err := api.sources(1); err == nil {
		t.Fatal("missing SDK source pointer")
	}
}

func TestReceivePackedFramesResizeAndAlpha(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	var output bytes.Buffer
	calls, frees, delivered := 0, 0, 0
	closed := false
	a := bytes.Repeat([]byte{0x01, 0x02, 0x03, 0x7f}, 64*64)
	b := bytes.Repeat([]byte{0x04, 0x05, 0x06, 0}, (66+2)*72)
	for y := range 72 {
		b[(y*68+66)*4] = 0xab
	}
	api := receiverAPI{
		create: func(d *receiveDescriptor) uintptr {
			if sourceName(d.source.name) != "Desk (RGBA)" || d.color != 0 || d.bandwidth != 100 || d.videoFields != 0 {
				t.Fatal("wrong receiver mode")
			}
			return 10
		},
		capture: func(recv uintptr, f *videoFrame, audio, meta uintptr, ms uint32) int32 {
			if recv != 10 || audio != 0 || meta != 0 || ms > 100 || closed {
				t.Fatal("wrong capture mode")
			}
			calls++
			switch calls {
			case 1:
				return 100
			case 2:
				*f = videoFrame{width: 64, height: 64, fourCC: bgra, data: &a[0], stride: 64 * 4, format: 1}
			case 3:
				return 0
			case 4:
				*f = videoFrame{width: 66, height: 72, fourCC: bgrx, data: &b[0], stride: 68 * 4, format: 0}
			default:
				t.Fatal("capture did not stop")
			}
			return captureVideo
		},
		free: func(recv uintptr, f *videoFrame) {
			if closed || f.data == nil {
				t.Fatal("free out of order")
			}
			frees++
		},
		destroy: func(uintptr) {
			if frees != 2 {
				t.Fatal("borrowed video leaked")
			}
			closed = true
		},
	}
	err := api.stream(ctx, mockSource("Desk (RGBA)"), &output, func() {
		delivered++
		if delivered == 2 {
			cancel()
		}
	})
	if !errors.Is(err, context.Canceled) || !closed || frees != 2 || delivered != 2 {
		t.Fatalf("cleanup: %d %d %v", frees, delivered, err)
	}
	for _, tc := range []struct {
		w, h     uint32
		expected []byte
	}{
		{64, 64, a}, {66, 72, bytes.Repeat([]byte{4, 5, 6, 255}, 66*72)},
	} {
		header := output.Next(16)
		if len(header) != 16 || string(header[:4]) != "VND1" || binary.LittleEndian.Uint32(header[4:]) != tc.w ||
			binary.LittleEndian.Uint32(header[8:]) != tc.h || binary.LittleEndian.Uint32(header[12:]) != tc.w*tc.h*4 {
			t.Fatalf("bad frame header %x", header)
		}
		if !bytes.Equal(output.Next(len(tc.expected)), tc.expected) {
			t.Fatal("pixels were misaligned, premultiplied or not opaque")
		}
	}
	if output.Len() != 0 || b[3] != 0 {
		t.Fatal("leaked padding or modified borrowed frame")
	}
}

type shortOutput struct{}

func (shortOutput) Write(b []byte) (int, error) { return len(b) - 1, nil }

func TestVideoBoundariesRejectBeforeWriting(t *testing.T) {
	var pipe framePipe
	buf := bytes.Repeat([]byte{1, 2, 3, 255}, 64*64)
	good := videoFrame{width: 64, height: 64, fourCC: bgrx, data: &buf[0], stride: 256, format: 1}
	if err := pipe.write(io.Discard, &good); err != nil || cap(pipe.packed) != 0 {
		t.Fatal("missed direct path", err)
	}
	if !errors.Is(pipe.write(shortOutput{}, &good), io.ErrShortWrite) {
		t.Fatal("short header was treated as a frame")
	}
	for _, edit := range []func(*videoFrame){
		func(f *videoFrame) { f.data = nil }, func(f *videoFrame) { f.stride = -256 },
		func(f *videoFrame) { f.stride = 255 }, func(f *videoFrame) { f.width = 63 }, func(f *videoFrame) { f.height = 0 },
		func(f *videoFrame) { f.stride = 1 << 30 }, func(f *videoFrame) { f.width = 1 << 30; f.height = 1 << 30 },
		func(f *videoFrame) { f.width = 4096; f.height = 2161; f.stride = 4096 * 4 },
		func(f *videoFrame) { f.format = 2 }, func(f *videoFrame) { f.fourCC = 0x59565955 },
	} {
		f := good
		edit(&f)
		var out bytes.Buffer
		if err := pipe.write(&out, &f); err == nil || out.Len() != 0 {
			t.Fatalf("invalid frame accepted: %+v", f)
		}
	}
}

func TestReceiverCleanupOnFailure(t *testing.T) {
	var count int
	for _, tc := range []struct {
		status int32
		w      io.Writer
		bad    bool
		frees  int
	}{
		{captureError, io.Discard, false, 0}, {captureVideo, io.Discard, true, 1}, {captureVideo, shortOutput{}, false, 1},
	} {
		frees, stops := 0, 0
		pixels := make([]byte, 64*64*4)
		api := receiverAPI{
			create: func(*receiveDescriptor) uintptr { return 7 },
			capture: func(_ uintptr, f *videoFrame, _, _ uintptr, _ uint32) int32 {
				count++
				if count > 3 {
					t.Fatal("capture continued after failure")
				}
				if !tc.bad {
					*f = videoFrame{width: 64, height: 64, fourCC: bgra, data: &pixels[0], stride: 256}
				}
				return tc.status
			},
			free: func(uintptr, *videoFrame) { frees++ }, destroy: func(uintptr) { stops++ },
		}
		if err := api.stream(context.Background(), sdkSource{}, tc.w, func() { t.Fatal("incomplete frame reported ready") }); err == nil || frees != tc.frees || stops != 1 {
			t.Fatal("failure leaked or retried a frame", err, frees, stops)
		}
	}
	r := Runtime{}
	if _, _, err := r.Sources(context.Background()); err == nil {
		t.Fatal("closed runtime accepted")
	}
	if err := r.Receive(context.Background(), strings.Repeat("f", 64), io.Discard, nil); err == nil {
		t.Fatal("closed runtime accepted")
	}
}

func TestInstalledRuntimePaths(t *testing.T) {
	dir := t.TempDir()
	exe := filepath.Join(dir, "VoidCast", "helper.exe")
	paths := defaultLocations("windows", exe, dir)
	if len(paths) != 5 {
		t.Fatal("Windows default locations", paths)
	}
	for _, v := range []int{5, 6} {
		dir := filepath.Join(dir, "NDI", fmt.Sprintf("NDI %d Runtime", v), fmt.Sprintf("v%d", v))
		if err := os.MkdirAll(dir, 0700); err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(filepath.Join(dir, "Processing.NDI.Lib.x64.dll"), []byte("not loaded"), 0600); err != nil {
			t.Fatal(err)
		}
		got, err := findRuntime("windows", paths)
		if err != nil || got.Dir != dir || got.VersionMajor != v {
			t.Fatalf("V%d: %+v %v", v, got, err)
		}
	}
	if len(defaultLocations("windows", "helper.exe", ".")) != 0 {
		t.Fatal("relative path accepted")
	}
	mac := defaultLocations("darwin", filepath.Join(dir, "Contents", "MacOS", "helper"), "")
	if len(mac) != 2 || mac[0].path != filepath.Join(dir, "Contents", "Frameworks", "NDI") || mac[1].path != "/usr/local/lib" {
		t.Fatal(mac)
	}
}

func TestEndpointChangeInvalidatesTheSelectedSource(t *testing.T) {
	a, b := mockSource("Booth (Camera)"), mockSource("Booth (Camera)")
	a.address = mockSource("192.0.2.10:6001").name
	b.address = mockSource("192.0.2.11:6001").name
	pick := func(src sdkSource) Source {
		rows := inventory([]sdkSource{src}, nil, "FOH")
		if len(rows) != 1 {
			t.Fatalf("bad row count: %d", len(rows))
		}
		return rows[0].Source
	}
	before := pick(a)
	after := pick(b)
	if before.ID == after.ID || before.Name != after.Name || before != pick(a) || !ValidSourceID(after.ID) {
		t.Fatal("the opaque selection did not follow the endpoint")
	}
	if len(inventory([]sdkSource{a, b}, nil, "FOH")) != 0 {
		t.Fatal("identical visible names are still ambiguous")
	}
	b.address = mockSource(strings.Repeat("a", maxNameBytes+1)).name
	if len(inventory([]sdkSource{b}, nil, "FOH")) != 0 {
		t.Fatal("bad locator silently downgraded to a name-only match")
	}
}

func TestDiscoveryWaitsForNetworkConvergence(t *testing.T) {
	for _, scenario := range []string{"quick", "late", "late-peer", "list", "list-late", "empty", "moved", "cancel"} {
		t.Run(scenario, func(t *testing.T) {
			synctest.Test(t, func(t *testing.T) {
				ctx, cancel := context.WithCancel(t.Context())
				defer cancel()
				start := time.Now()
				feed := mockSource("Other-A92134 (VoidCast Program)")
				feed.address = mockSource("camera-a").name
				rows := []sdkSource{feed}
				wanted := inventory(rows, rows, "desk")[0].ID
				if scenario == "moved" {
					rows[0].address = mockSource("camera-b").name
				}
				expected := wanted
				if scenario == "list" || scenario == "list-late" || scenario == "empty" {
					wanted = ""
				}
				active, reads := 0, 0
				api := finderAPI{
					create: func(*findDescriptor) uintptr {
						active++
						return uintptr(active)
					},
					destroy: func(uintptr) { active-- },
					wait: func(_ uintptr, ms uint32) bool {
						if ms == 0 || ms > 100 {
							t.Fatalf("unbounded wait %d", ms)
						}
						time.Sleep(time.Duration(ms) * time.Millisecond)
						if scenario == "cancel" {
							cancel()
						}
						return scenario == "quick" || scenario == "cancel"
					},
					current: func(f uintptr, n *uint32) *sdkSource {
						reads++
						late := scenario == "late" || scenario == "list-late" || (scenario == "late-peer" && f == 2)
						if scenario == "empty" || (late && time.Since(start) < 3500*time.Millisecond) {
							return nil
						}
						*n = 1
						return &rows[0]
					},
				}
				called := false
				err := api.discover(ctx, wanted, func(found []candidate) error {
					if called || active != 2 {
						t.Fatalf("bad finder lifetime")
					}
					called = true
					if scenario == "empty" {
						if len(found) != 0 {
							t.Fatalf("expected no sources")
						}
					} else if len(found) != 1 || found[0].ID != expected {
						t.Fatal("selected a different endpoint")
					}
					return nil
				})
				elapsed := time.Since(start)
				if active != 0 || reads > 50 {
					t.Fatalf("active=%d reads=%d", active, reads)
				}
				switch scenario {
				case "cancel":
					if !errors.Is(err, context.Canceled) || called || elapsed > 100*time.Millisecond {
						t.Fatalf("cancel: %v %v", elapsed, err)
					}
				case "moved":
					if err == nil || called || elapsed != discoveryLimit {
						t.Fatalf("rebound changed address: %v %v", elapsed, err)
					}
				default:
					if err != nil || !called || elapsed > discoveryLimit {
						t.Fatalf("discovery: %v %v", elapsed, err)
					}
					if scenario == "empty" && elapsed != discoveryLimit {
						t.Fatalf("early empty inventory %v", elapsed)
					}
					if scenario == "quick" && elapsed > 100*time.Millisecond {
						t.Fatalf("late selection %v", elapsed)
					}
					if scenario == "list" && elapsed != discoveryWindow {
						t.Fatalf("delayed listing %v", elapsed)
					}
					if (scenario == "late" || scenario == "late-peer" || scenario == "list-late") && (elapsed < 3500*time.Millisecond || elapsed > 3800*time.Millisecond) {
						t.Fatalf("late announcement: %v", elapsed)
					}
				}
			})
		})
	}
}
