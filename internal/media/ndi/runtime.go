package ndi

import (
	"errors"
	"fmt"
	"io"
	"math"
	"os"
	"path/filepath"
	"runtime"
	"sync"
	"time"
	"unsafe"

	"github.com/ebitengine/purego"
)

// Only the isolated voidcast-network process loads the optional NDI runtime.
// No SDK code or proprietary library is distributed with Studio.
type Runtime struct {
	handle  uintptr
	destroy func()
}

func (r *Runtime) bind(name string, dst any) error {
	if r == nil || r.handle == 0 {
		return errors.New("NDI runtime is closed")
	}
	address, err := symbol(r.handle, name)
	if err != nil || address == 0 {
		return fmt.Errorf("NDI runtime does not export %s", name)
	}
	purego.RegisterFunc(dst, address)
	return nil
}

func Open(info RuntimeInfo, configDir string) (*Runtime, error) {
	if unsafe.Sizeof(uintptr(0)) != 8 {
		return nil, errors.New("NDI requires a 64-bit build")
	}
	if !filepath.IsAbs(info.LibraryPath) || !filepath.IsAbs(configDir) {
		return nil, errors.New("expected absolute runtime and configuration paths")
	}
	// This process is single-purpose and exits once the stream or probe ends.
	if err := os.Setenv("NDI_CONFIG_DIR", configDir); err != nil {
		return nil, err
	}
	h, err := openRuntime(info.LibraryPath)
	if err != nil {
		return nil, err
	}
	r := &Runtime{handle: h}
	var init func() bool
	if err := r.bind("NDIlib_initialize", &init); err != nil {
		unload(h)
		return nil, err
	}
	if err := r.bind("NDIlib_destroy", &r.destroy); err != nil {
		unload(h)
		return nil, err
	}
	if !init() {
		unload(h)
		return nil, errors.New("NDI initialization failed")
	}
	return r, nil
}

func (r *Runtime) Close() {
	if r.handle != 0 {
		r.destroy()
		unload(r.handle)
		r.handle = 0
	}
}

func (r *Runtime) CountSources() (uint32, error) {
	api, err := r.finder()
	if err != nil {
		return 0, err
	}
	finder := api.create(&findDescriptor{local: 1})
	if finder == 0 {
		return 0, errors.New("could not create NDI finder")
	}
	defer api.destroy(finder)
	api.wait(finder, uint32(discoveryWindow.Milliseconds()))
	rows, err := api.sources(finder)
	return uint32(len(rows)), err
}

// Defaults for senders started without explicit Program dimensions.
const (
	Width      = 768
	Height     = 432
	FrameBytes = Width * Height * 4
)

// ProgramSize is fixed for the lifetime of an unframed BGRA pipe. Validate
// the pair before any conversion to int32, multiplication or allocation.
type ProgramSize struct {
	Width, Height int
}

func (s ProgramSize) Validate() error {
	// Keep this in sync with Studio's valid_ndi_size. NDI converts to
	// 4:2:2 internally, so columns must come in pairs. Bound both sides
	// before computing the area, including when int is 32 bits.
	if s.Width < 64 || s.Width > 8192 || s.Height < 64 || s.Height > 8192 ||
		s.Width%2 != 0 || s.Width*s.Height > 4096*2160 {
		return fmt.Errorf("unsupported NDI Program size %dx%d: require even width, sides 64..8192 and at most 8847360 pixels", s.Width, s.Height)
	}
	return nil
}

type sendDescriptor struct {
	name                   *byte
	groups                 *byte
	clockVideo, clockAudio uint8
}

// 64-bit NDIlib_video_frame_v2_t. Header lives through each synchronous send.
type videoFrame struct {
	width, height int32
	fourCC        uint32
	rateN, rateD  int32
	aspect        float32
	format        int32
	timecode      int64
	data          *byte
	stride        int32
	metadata      *byte
	timestamp     int64
}

func (s ProgramSize) header() videoFrame {
	return videoFrame{
		width: int32(s.Width), height: int32(s.Height), fourCC: bgra, rateN: 60, rateD: 1,
		aspect: float32(s.Width) / float32(s.Height), format: 1, timecode: math.MaxInt64, stride: int32(s.Width * 4),
	}
}

func (s ProgramSize) stream(input io.Reader, send func(*videoFrame)) error {
	if err := s.Validate(); err != nil {
		return err
	}
	if s.singleBuffer(runtime.GOMAXPROCS(0)) {
		return s.streamSerial(input, send)
	}
	return s.streamDouble(input, send)
}

// Decide once per validated stream. With only two Go workers, overlapping
// a 32 MiB UHD pipe read with encoding increased backpressure at 60 Hz.
// Count pixels so portrait and wide canvases get the same memory budget.
func (s ProgramSize) singleBuffer(workers int) bool {
	return workers <= 2 && s.Width*s.Height >= 3840*2160
}

func (s ProgramSize) streamSerial(input io.Reader, send func(*videoFrame)) error {
	frame := s.header()
	data := make([]byte, int(frame.stride)*s.Height)
	frame.data = &data[0]
	for {
		if _, err := io.ReadFull(input, data); err != nil {
			if err == io.EOF {
				return nil
			}
			return err
		}
		send(&frame)
		runtime.KeepAlive(data)
	}
}

// Overlap pipe read N+1 with the synchronous SDK call for N. The unbuffered
// handoff and two owned buffers permit only one frame of read-ahead. Keep
// backpressure on Studio's latest-frame mailbox rather than building a FIFO.
func (s ProgramSize) streamDouble(input io.Reader, send func(*videoFrame)) error {
	frame := s.header()
	free := make(chan []byte, 2)
	for range cap(free) {
		// Validate bounds both sizes before allocation: 67.5 MiB total at DCI 4K.
		free <- make([]byte, int(frame.stride)*s.Height)
	}
	ready := make(chan []byte)
	var readErr error
	go func() {
		// Closing ready publishes readErr, including when a partial final
		// frame arrived while the SDK was still sending the last full one.
		defer close(ready)
		for {
			data := <-free
			if _, err := io.ReadFull(input, data); err != nil {
				if err != io.EOF {
					readErr = err
				}
				return
			}
			ready <- data
		}
	}()
	for data := range ready {
		frame.data = &data[0]
		send(&frame)
		runtime.KeepAlive(data)
		free <- data
	}
	return readErr
}

// Both Program and the local benchmark submit full-resolution progressive
// BGRA to the standard SDK's NDI High Bandwidth encoder. No HX bitstream,
// preview downsampling, or SDK frame clock: the application paces video.
type senderAPI struct {
	create  func(*sendDescriptor) uintptr
	send    func(uintptr, *videoFrame)
	destroy func(uintptr)
}

func (r *Runtime) sender() (senderAPI, error) {
	var api senderAPI
	for name, fn := range map[string]any{
		"NDIlib_send_create": &api.create, "NDIlib_send_send_video_v2": &api.send, "NDIlib_send_destroy": &api.destroy,
	} {
		if err := r.bind(name, fn); err != nil {
			return senderAPI{}, err
		}
	}
	return api, nil
}

// Send dispatches complete BGRA frames. GPUI clocks playback and can drop
// frames before they reach this pipe. A disconnect tears down the sender.
func (r *Runtime) Send(input io.Reader, ready func() error) error {
	return r.SendSized(input, ProgramSize{Width, Height}, ready)
}

// SendSized negotiates once at startup. Changing size requires a new sender.
func (r *Runtime) SendSized(input io.Reader, size ProgramSize, ready func() error) error {
	return r.SendSizedWithStatus(input, size, func(bool) error { return ready() }, nil)
}

// SendSizedWithStatus optionally reports the sender's connection count, not
// tally or delivery receipts. The caller owns counts and can close it on
// return. A nil channel or an older SDK preserves the original send path.
func (r *Runtime) SendSizedWithStatus(input io.Reader, size ProgramSize, ready func(bool) error, counts chan<- int32) error {
	if err := size.Validate(); err != nil {
		return err
	}
	tx, err := r.sender()
	if err != nil {
		return err
	}
	name := []byte("VoidCast Program\x00")
	desc := sendDescriptor{name: &name[0]}
	sender := tx.create(&desc)
	if sender == 0 {
		return errors.New("NDI sender creation failed")
	}
	defer runtime.KeepAlive(name)
	defer tx.destroy(sender)
	var connections func(uintptr, uint32) int32
	report := counts != nil && r.bind("NDIlib_send_get_no_connections", &connections) == nil
	if err := ready(report); err != nil {
		return err
	}
	submit := func(frame *videoFrame) { tx.send(sender, frame) }
	if !report {
		return size.stream(input, submit)
	}
	return size.streamWithReceivers(input, submit, func() int32 { return connections(sender, 0) }, counts)
}

// Sample while stdin is idle too: Studio may be sending only heartbeats.
// Serialize SDK calls on this handle (zero timeout) and join before destroy.
// No pipe writes, frame copies or unbounded queues on either SDK path.
func (s ProgramSize) streamWithReceivers(input io.Reader, send func(*videoFrame), poll func() int32, counts chan<- int32) error {
	var sdk sync.Mutex
	stop, done := make(chan struct{}), make(chan struct{})
	go func() {
		defer close(done)
		ticker := time.NewTicker(250 * time.Millisecond)
		defer ticker.Stop()
		for {
			select {
			case <-stop:
				return
			case <-ticker.C:
				sdk.Lock()
				n := poll()
				sdk.Unlock()
				select {
				case counts <- n:
				default: // Slow or gone reader: drop this sample rather than stall video.
				}
			}
		}
	}()
	err := s.stream(input, func(frame *videoFrame) {
		sdk.Lock()
		send(frame)
		sdk.Unlock()
	})
	close(stop)
	<-done
	return err
}
