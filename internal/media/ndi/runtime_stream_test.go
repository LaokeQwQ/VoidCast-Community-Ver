package ndi

import (
	"bytes"
	"errors"
	"io"
	"sync/atomic"
	"testing"
	"testing/iotest"
	"testing/synctest"
	"time"
	"unsafe"
)

type numberedFrames struct {
	next int
}

func (r *numberedFrames) Read(p []byte) (int, error) {
	if r.next == 6 {
		return 0, io.EOF
	}
	r.next++
	p[0], p[len(p)-1] = byte(r.next), byte(r.next)
	return len(p), nil
}

func TestProgramStreamOneFrameAheadAndNoInFlightReuse(t *testing.T) {
	synctest.Test(t, func(t *testing.T) {
		input := &numberedFrames{}
		gate := make(chan struct{})
		done := make(chan error, 1)
		var slots [2]*byte
		sent := 0
		go func() {
			done <- (ProgramSize{64, 64}).stream(input, func(f *videoFrame) {
				i := sent % 2
				sent++
				p := unsafe.Slice(f.data, int(f.stride*f.height))
				if sent == 1 {
					<-gate
				}
				if p[0] != byte(sent) || p[len(p)-1] != byte(sent) {
					t.Errorf("frame %d mutated or out of order: %d..%d", sent, p[0], p[len(p)-1])
				}
				if slots[i] != nil && slots[i] != f.data {
					t.Errorf("frame %d allocated another buffer", sent)
				}
				slots[i] = f.data
			})
		}()
		synctest.Wait()
		// The second complete frame must already be off the pipe, but the
		// third must wait for the SDK to release the first frame's storage.
		if sent != 1 || input.next != 2 {
			t.Errorf("held send: sent=%d reads=%d", sent, input.next)
		}
		close(gate)
		if err := <-done; err != nil || sent != 6 || slots[0] == slots[1] {
			t.Fatalf("sent=%d slots=%p/%p err=%v", sent, slots[0], slots[1], err)
		}
	})
}

func TestProgramStreamCompletesOnlyWholeFramesBeforeReadFailure(t *testing.T) {
	size := ProgramSize{68, 65}
	n := size.Width * size.Height * 4
	broken := errors.New("parent closed pipe")
	for _, tc := range []struct {
		name  string
		bytes int
		end   error
		want  error
	}{
		{"empty", 0, io.EOF, nil},
		{"eof", 2 * n, io.EOF, nil},
		{"partial-first", n - 1, io.EOF, io.ErrUnexpectedEOF},
		{"partial-last", 3*n + 1, io.EOF, io.ErrUnexpectedEOF},
		{"failed-first", 0, broken, broken},
		{"failed-between", 2 * n, broken, broken},
		{"failed-mid-read", n + n/2, broken, broken},
	} {
		t.Run(tc.name, func(t *testing.T) {
			data := make([]byte, tc.bytes)
			for i := range data {
				data[i] = byte(i*7 + i/n)
			}
			for mode, run := range map[string]func(io.Reader, func(*videoFrame)) error{
				"serial": size.streamSerial,
				"double": size.streamDouble,
			} {
				input := io.MultiReader(iotest.HalfReader(bytes.NewReader(data)), iotest.ErrReader(tc.end))
				sent := 0
				err := run(input, func(f *videoFrame) {
					start := sent * n
					if start+n > len(data) || !bytes.Equal(unsafe.Slice(f.data, n), data[start:start+n]) {
						t.Errorf("%s: partial or corrupt frame %d", mode, sent)
					}
					sent++
				})
				if !errors.Is(err, tc.want) || sent != tc.bytes/n {
					t.Fatalf("%s: sent=%d err=%v, want %d %v", mode, sent, err, tc.bytes/n, tc.want)
				}
			}
		})
	}
}

func TestProgramStreamSerializesPollingAndJoinsOnClose(t *testing.T) {
	synctest.Test(t, func(t *testing.T) {
		pipe, writer := io.Pipe()
		done := make(chan error, 1)
		polling, resume := make(chan struct{}), make(chan struct{})
		counts := make(chan int32) // Deliberately never drained.
		var sent, polls, inSDK atomic.Int32
		go func() {
			done <- (ProgramSize{64, 64}).streamWithReceivers(pipe, func(*videoFrame) {
				if inSDK.Add(1) != 1 {
					t.Error("overlapping SDK calls")
				}
				sent.Add(1)
				inSDK.Add(-1)
			}, func() int32 {
				if inSDK.Add(1) != 1 {
					t.Error("overlapping SDK calls")
				}
				if polls.Add(1) == 1 {
					close(polling)
					<-resume
				}
				inSDK.Add(-1)
				return 1
			}, counts)
		}()
		<-polling
		// Even while poll owns the SDK, both buffers can be filled. Only
		// after poll exits may the two sends complete, including on EOF.
		if _, err := writer.Write(make([]byte, 2*64*64*4)); err != nil {
			t.Error(err)
		}
		writer.Close()
		if sent.Load() != 0 {
			t.Error("sent before poll returned")
		}
		close(resume)
		if err := <-done; err != nil || sent.Load() != 2 || inSDK.Load() != 0 {
			t.Fatalf("sent=%d active=%d err=%v", sent.Load(), inSDK.Load(), err)
		}
		close(counts)
		time.Sleep(time.Second)
		synctest.Wait()
		if polls.Load() != 1 {
			t.Fatal("poll continued after close")
		}
	})
}

func TestProgramStreamBudget(t *testing.T) {
	for _, tc := range []struct {
		size    ProgramSize
		workers int
		single  bool
	}{
		{ProgramSize{1920, 1080}, 1, false},
		{ProgramSize{3840, 2159}, 2, false},
		{ProgramSize{3840, 2160}, 2, true},
		{ProgramSize{2160, 3840}, 1, true},
		{ProgramSize{7680, 1080}, 2, true},
		{ProgramSize{4096, 2160}, 2, true},
		{ProgramSize{4096, 2160}, 3, false},
	} {
		if err := tc.size.Validate(); err != nil || tc.size.singleBuffer(tc.workers) != tc.single {
			t.Errorf("unexpected buffer choice: %+v (%v)", tc, err)
		}
	}
}

func TestProgramStreamSingleBufferReuse(t *testing.T) {
	s := ProgramSize{64, 64}
	r := &numberedFrames{}
	var first *byte
	sent := 0
	err := s.streamSerial(r, func(f *videoFrame) {
		sent++
		if first == nil {
			first = f.data
		}
		if first != f.data || r.next != sent || int(*f.data) != sent {
			t.Errorf("frame %d: unexpected allocation, read-ahead or corrupt content", sent)
		}
	})
	if err != nil || sent != 6 {
		t.Fatalf("sent=%d err=%v", sent, err)
	}
}

type syntheticProgram struct {
	left   int
	pixels []byte
	starts chan time.Time
	wait   time.Duration
}

func (p *syntheticProgram) Read(dst []byte) (int, error) {
	if p.left == 0 {
		return 0, io.EOF
	}
	p.left--
	p.starts <- time.Now()
	time.Sleep(p.wait)
	return copy(dst, p.pixels), nil
}

func BenchmarkProgramStream(b *testing.B) {
	for _, test := range []struct {
		name string
		size ProgramSize
		wait time.Duration
	}{
		{"1080p-copy", ProgramSize{1920, 1080}, 0},
		{"UHD-copy", ProgramSize{3840, 2160}, 0},
		{"1080p-copy-plus-4ms-per-stage", ProgramSize{1920, 1080}, 4 * time.Millisecond},
		{"UHD-copy-plus-4ms-per-stage", ProgramSize{3840, 2160}, 4 * time.Millisecond},
	} {
		for _, mode := range []struct {
			name string
			run  func(ProgramSize, io.Reader, func(*videoFrame)) error
		}{
			{"serial", ProgramSize.streamSerial},
			{"double", ProgramSize.streamDouble},
		} {
			b.Run(test.name+"/"+mode.name, func(b *testing.B) {
				n := test.size.Width * test.size.Height * 4
				source := &syntheticProgram{
					left: b.N, pixels: bytes.Repeat([]byte{77}, n),
					starts: make(chan time.Time, 2), wait: test.wait,
				}
				sink := make([]byte, n)
				var latency time.Duration
				sent := 0
				b.SetBytes(int64(n))
				b.ResetTimer()
				err := mode.run(test.size, source, func(f *videoFrame) {
					start := <-source.starts
					copy(sink, unsafe.Slice(f.data, n))
					time.Sleep(test.wait)
					latency += time.Since(start)
					sent++
				})
				b.StopTimer()
				if err != nil || sent != b.N || sink[n-1] != 77 {
					b.Fatalf("sent=%d/%d err=%v", sent, b.N, err)
				}
				b.ReportMetric(float64(sent)/b.Elapsed().Seconds(), "frames/s")
				b.ReportMetric(float64(latency)/float64(sent)/1e6, "ms/read-to-return")
			})
		}
	}
}
