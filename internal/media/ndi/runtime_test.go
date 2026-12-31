package ndi

import (
	"bytes"
	"encoding/json"
	"errors"
	"io"
	"net/netip"
	"os"
	"path/filepath"
	"sync/atomic"
	"testing"
	"testing/synctest"
	"time"
	"unsafe"
)

func TestScopedProfileRespectsOtherKeysAndAutomaticMode(t *testing.T) {
	dir := t.TempDir()
	path := filepath.Join(dir, "ndi-config.v1.json")
	original := []byte(`{"ndi":{"groups":{"recv":"crew"},"adapters":{"keep":true}},"n":9007199254740993}`)
	if err := os.WriteFile(path, original, 0600); err != nil {
		t.Fatal(err)
	}
	if err := WriteAdapterConfig(dir, netip.MustParseAddr("192.168.88.42")); err != nil {
		t.Fatal(err)
	}
	data, err := os.ReadFile(path)
	if err != nil {
		t.Fatal(err)
	}
	backup, err := os.ReadFile(path + ".previous")
	if err != nil || !bytes.Equal(backup, original) {
		t.Fatalf("unexpected backup %q: %v", backup, err)
	}
	var root struct {
		NDI struct {
			Adapters struct {
				Allowed []string
				Keep    bool
			}
			Groups map[string]string
		}
		N uint64
	}
	if json.Unmarshal(data, &root) != nil || len(root.NDI.Adapters.Allowed) != 1 || root.NDI.Adapters.Allowed[0] != "192.168.88.42" ||
		!root.NDI.Adapters.Keep || root.NDI.Groups["recv"] != "crew" || root.N != 9007199254740993 {
		t.Fatalf("lost settings: %s", data)
	}
	if err := WriteAdapterConfig(dir, netip.IPv4Unspecified()); err != nil {
		t.Fatal(err)
	}
	data, err = os.ReadFile(path)
	if err != nil || bytes.Contains(data, []byte("allowed")) || !bytes.Contains(data, []byte("crew")) {
		t.Fatalf("unexpected auto profile: %s", data)
	}
	if err := os.WriteFile(path, []byte("bad"), 0600); err != nil {
		t.Fatal(err)
	}
	if WriteAdapterConfig(dir, netip.IPv4Unspecified()) == nil {
		t.Fatal("damaged profile was overwritten")
	}
	if data, _ = os.ReadFile(path); string(data) != "bad" {
		t.Fatal("damaged profile lost")
	}
}

func TestNDIBGRAFrameAndShortRead(t *testing.T) {
	if unsafe.Sizeof(uintptr(0)) == 8 && (unsafe.Sizeof(videoFrame{}) != 72 || unsafe.Offsetof(videoFrame{}.data) != 40 || unsafe.Sizeof(sendDescriptor{}) != 24) {
		t.Fatal("unexpected SDK ABI layout")
	}
	n := 0
	frames := bytes.NewReader(bytes.Repeat([]byte{0x6a}, 2*FrameBytes+1))
	size := ProgramSize{Width, Height}
	err := size.stream(frames, func(f *videoFrame) {
		if f.width != Width || f.height != Height || f.stride != Width*4 || *f.data != 0x6a || f.rateN != 60 || f.format != 1 || f.fourCC != 0x41524742 {
			t.Fatalf("bad frame: %+v", f)
		}
		n++
	})
	if n != 2 || !errors.Is(err, io.ErrUnexpectedEOF) {
		t.Fatalf("expected two full frames, got %d (%v)", n, err)
	}
	if err := size.stream(bytes.NewReader(nil), nil); err != nil {
		t.Fatal(err)
	}
}

// Single frame plus one trailing byte without keeping a second UHD buffer.
type testBGRA struct{ firstRead int }

func (r *testBGRA) Read(p []byte) (int, error) {
	if len(p) > 0 && r.firstRead == 0 {
		r.firstRead = len(p)
		p[0] = 0x23
	}
	return len(p), nil
}

func TestProgramSizePipeAndStride(t *testing.T) {
	for _, size := range []ProgramSize{
		{768, 432}, {1280, 720}, {1920, 1080}, {3840, 2160},
		{1080, 1920}, {1920, 720}, {3840, 432}, {640, 360},
		{1366, 767}, {64, 64}, {8192, 1080}, {1080, 8192},
	} {
		length := size.Width * size.Height * 4
		calls := 0
		input := &testBGRA{}
		err := size.stream(io.LimitReader(input, int64(length)+1), func(f *videoFrame) {
			calls++
			if int(f.width) != size.Width || int(f.height) != size.Height || int(f.stride) != size.Width*4 ||
				f.fourCC != 0x41524742 || f.format != 1 || f.rateN != 60 || f.rateD != 1 ||
				f.aspect != float32(size.Width)/float32(size.Height) || *f.data != 0x23 || input.firstRead != length {
				t.Fatalf("%+v: unexpected BGRA header or payload: %+v", size, f)
			}
		})
		if calls != 1 || !errors.Is(err, io.ErrUnexpectedEOF) {
			t.Fatalf("%+v: calls=%d, err=%v; expected one complete frame only", size, calls, err)
		}
	}
}

func TestProgramSizeRejectsInvalidPairsBeforeRead(t *testing.T) {
	for _, size := range []ProgramSize{
		{0, 0}, {-1, 432}, {62, 720}, {64, 63}, {1919, 1080}, {8192, 1081},
		{8194, 64}, {64, 8193}, {1 << 30, 1 << 30},
	} {
		if size.Validate() == nil || size.stream(nil, nil) == nil {
			t.Fatalf("accepted unsupported size %+v", size)
		}
	}
}

func TestOversizedReformatPreservesProfile(t *testing.T) {
	dir := t.TempDir()
	path := filepath.Join(dir, "ndi-config.v1.json")
	original := append([]byte(`{"keep":"`), bytes.Repeat([]byte("X"), (1<<20)-16)...)
	original = append(original, '"', '}')
	if err := os.WriteFile(path, original, 0600); err != nil {
		t.Fatal(err)
	}
	if err := WriteAdapterConfig(dir, netip.MustParseAddr("192.168.1.2")); err == nil {
		t.Fatal("wrote a profile that cannot be reopened")
	}
	got, err := os.ReadFile(path)
	if err != nil || !bytes.Equal(got, original) {
		t.Fatalf("profile changed: %v", err)
	}
}

func TestClosedRuntimeDoesNotCallSDK(t *testing.T) {
	r := &Runtime{}
	r.Close()
	if _, err := r.CountSources(); err == nil {
		t.Fatal("closed runtime allowed discovery")
	}
	if err := r.Send(bytes.NewReader(nil), nil); err == nil {
		t.Fatal("closed runtime allowed send")
	}
}

func TestSenderCountsWhileIdleAndDuringShortRead(t *testing.T) {
	synctest.Test(t, func(t *testing.T) {
		size := ProgramSize{64, 64}
		in, frames := io.Pipe()
		counts := make(chan int32, 1)
		done := make(chan error, 1)
		var sent, polled atomic.Int32
		go func() {
			done <- size.streamWithReceivers(in, func(f *videoFrame) {
				if f.width != 64 || f.height != 64 || f.stride != 256 {
					t.Errorf("wrong frame shape")
				}
				sent.Add(1)
			}, func() int32 {
				return polled.Add(1) - 1
			}, counts)
		}()
		synctest.Wait()
		time.Sleep(249 * time.Millisecond)
		synctest.Wait()
		if polled.Load() != 0 {
			t.Fatal("early status sample")
		}
		time.Sleep(time.Millisecond)
		synctest.Wait()
		if polled.Load() != 1 || <-counts != 0 {
			t.Fatal("missing idle status")
		}
		// Input stalls mid-frame, then the status reader also stops.
		if _, err := frames.Write([]byte{0}); err != nil {
			t.Fatal(err)
		}
		time.Sleep(time.Second)
		synctest.Wait()
		if polled.Load() != 5 || sent.Load() != 0 {
			t.Fatalf("%d samples, %d frames", polled.Load(), sent.Load())
		}
		if _, err := frames.Write(make([]byte, 64*64*4)); err != nil {
			t.Fatal(err)
		}
		frames.Close()
		if err := <-done; !errors.Is(err, io.ErrUnexpectedEOF) {
			t.Fatalf("truncated frame: %v", err)
		}
		close(counts)
		time.Sleep(time.Second)
		synctest.Wait()
		if polled.Load() != 5 || sent.Load() != 1 {
			t.Fatalf("post shutdown: %d samples, %d frames", polled.Load(), sent.Load())
		}
	})
}
