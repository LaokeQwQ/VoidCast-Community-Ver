package ndi

import (
	"context"
	"encoding/binary"
	"errors"
	"io"
	"time"
	"unsafe"
)

const (
	colorBGRXBGRA    = 0
	highestBandwidth = 100
	captureVideo     = 1
	captureError     = 4
	bgra             = 0x41524742
	bgrx             = 0x58524742
	frameTimeout     = 5 * time.Second
)

// NDIlib_recv_create_v3_t, on the 64-bit platforms checked by Open. Do
// not request "fastest": that mode can return fields and YUV planes.
type receiveDescriptor struct {
	source           sdkSource
	color, bandwidth int32
	videoFields      uint8
	name             *byte
}

type receiverAPI struct {
	create  func(*receiveDescriptor) uintptr
	capture func(uintptr, *videoFrame, uintptr, uintptr, uint32) int32
	free    func(uintptr, *videoFrame)
	destroy func(uintptr)
}

func (r *Runtime) receiver() (receiverAPI, error) {
	var api receiverAPI
	for name, fn := range map[string]any{
		"NDIlib_recv_create_v3":     &api.create,
		"NDIlib_recv_capture_v3":    &api.capture,
		"NDIlib_recv_free_video_v2": &api.free,
		"NDIlib_recv_destroy":       &api.destroy,
	} {
		if err := r.bind(name, fn); err != nil {
			return receiverAPI{}, err
		}
	}
	return api, nil
}

// Receive opens one freshly resolved discovery result, never a supplied URL or
// an ordinal in a previous discovery. Keep the finder alive through destroy:
// the receiver descriptor contains strings owned by the current finder list.
func (r *Runtime) Receive(ctx context.Context, id string, out io.Writer, delivered func()) error {
	if !ValidSourceID(id) {
		return errors.New("invalid NDI source id")
	}
	find, err := r.finder()
	if err != nil {
		return err
	}
	recv, err := r.receiver()
	if err != nil {
		return err
	}
	return find.discover(ctx, id, func(rows []candidate) error {
		if err := ctx.Err(); err != nil {
			return err
		}
		return recv.stream(ctx, rows[0].sdk, out, delivered)
	})
}

func (api receiverAPI) stream(ctx context.Context, source sdkSource, out io.Writer, delivered func()) error {
	return api.streamWithStartup(ctx, source, out, delivered, frameTimeout)
}

// Only the private loopback test uses a longer initial connection budget.
// Once any video arrives, a stall has the same deadline as normal capture.
func (api receiverAPI) streamWithStartup(ctx context.Context, source sdkSource, out io.Writer, delivered func(), startup time.Duration) error {
	desc := receiveDescriptor{source: source, color: colorBGRXBGRA, bandwidth: highestBandwidth}
	recv := api.create(&desc)
	if recv == 0 {
		return errors.New("could not create NDI receiver")
	}
	defer api.destroy(recv)
	var frame videoFrame
	var pipe framePipe
	deadline := time.Now().Add(startup)
	for {
		if err := ctx.Err(); err != nil {
			return err
		}
		if time.Now().After(deadline) {
			return errors.New("NDI source stopped delivering video")
		}
		// Do not capture, buffer or forward audio or metadata.
		frame = videoFrame{}
		switch api.capture(recv, &frame, 0, 0, 100) {
		case captureVideo:
			err := ctx.Err()
			if err == nil {
				err = pipe.write(out, &frame)
			}
			api.free(recv, &frame)
			if err != nil {
				return err
			}
			deadline = time.Now().Add(frameTimeout)
			if delivered != nil {
				delivered()
			}
		case captureError:
			return errors.New("NDI capture failed")
		default:
			// Includes timeouts and status changes. Neither keeps a
			// disconnected feed alive nor owns a video buffer.
		}
	}
}

// VND1 | width, height, packed byte count as LE uint32 | BGRA8 straight
// alpha. No framing is shared with the (fixed-size) outbound Program pipe.
type framePipe struct {
	header [16]byte
	packed []byte
}

func (p *framePipe) write(w io.Writer, f *videoFrame) error {
	size := ProgramSize{int(f.width), int(f.height)}
	if err := size.Validate(); err != nil {
		return errors.New("unsupported NDI input dimensions")
	}
	if f.data == nil || (f.fourCC != bgra && f.fourCC != bgrx) || (f.format != 0 && f.format != 1) {
		return errors.New("unsupported NDI input format")
	}
	row := size.Width * 4
	stride := int(f.stride)
	if stride < row || stride > row+16384 || int64(stride)*int64(size.Height) > 64<<20 {
		return errors.New("invalid NDI row stride")
	}
	n := row * size.Height
	src := unsafe.Slice(f.data, (size.Height-1)*stride+row)
	data := src
	// The SDK specifies BGRX to be BGRA with opaque alpha. Preserve the
	// usual no-copy path. Repair unexpected X bytes in reusable storage;
	// never modify the receiver's borrowed buffer or disclose row padding.
	if stride != row || (f.fourCC == bgrx && !opaque(src)) {
		if cap(p.packed) < n {
			p.packed = make([]byte, n)
		}
		data = p.packed[:n]
		for y := 0; y < size.Height; y++ {
			s, d := src[y*stride:y*stride+row], data[y*row:(y+1)*row]
			if f.fourCC == bgrx {
				// Fold the alpha repair into the only copy.
				for len(s) >= 32 && len(d) >= 32 {
					binary.LittleEndian.PutUint64(d, binary.LittleEndian.Uint64(s)|opaquePair)
					binary.LittleEndian.PutUint64(d[8:], binary.LittleEndian.Uint64(s[8:])|opaquePair)
					binary.LittleEndian.PutUint64(d[16:], binary.LittleEndian.Uint64(s[16:])|opaquePair)
					binary.LittleEndian.PutUint64(d[24:], binary.LittleEndian.Uint64(s[24:])|opaquePair)
					s, d = s[32:], d[32:]
				}
				for len(s) >= 8 {
					binary.LittleEndian.PutUint64(d, binary.LittleEndian.Uint64(s)|opaquePair)
					s, d = s[8:], d[8:]
				}
			} else {
				copy(d, s)
			}
		}
	}
	copy(p.header[:], "VND1")
	binary.LittleEndian.PutUint32(p.header[4:], uint32(size.Width))
	binary.LittleEndian.PutUint32(p.header[8:], uint32(size.Height))
	binary.LittleEndian.PutUint32(p.header[12:], uint32(n))
	if err := writeFrameBytes(w, p.header[:]); err != nil {
		return err
	}
	return writeFrameBytes(w, data)
}

// Width is even, hence every row has pairs of complete BGRA pixels.
const opaquePair uint64 = 0xff000000ff000000

func opaque(b []byte) bool {
	// Check a full cache line at once (4K input is over 8M pixels).
	for len(b) >= 64 {
		block := binary.LittleEndian.Uint64(b) & binary.LittleEndian.Uint64(b[8:]) &
			binary.LittleEndian.Uint64(b[16:]) & binary.LittleEndian.Uint64(b[24:]) &
			binary.LittleEndian.Uint64(b[32:]) & binary.LittleEndian.Uint64(b[40:]) &
			binary.LittleEndian.Uint64(b[48:]) & binary.LittleEndian.Uint64(b[56:])
		if block&opaquePair != opaquePair {
			return false
		}
		b = b[64:]
	}
	for len(b) >= 8 {
		if binary.LittleEndian.Uint64(b)&opaquePair != opaquePair {
			return false
		}
		b = b[8:]
	}
	return len(b) == 0
}
func writeFrameBytes(w io.Writer, b []byte) error {
	n, err := w.Write(b)
	if err == nil && n != len(b) {
		return io.ErrShortWrite
	}
	return err
}
