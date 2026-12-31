package ndi

import (
	"context"
	"encoding/binary"
	"errors"
	"fmt"
	"io"
	"net/netip"
	"os"
	"path/filepath"
	"runtime"
	"strings"
	"testing"
	"time"
)

// Run in its own test process, with the vendor runtime already installed.
// No real show, device, default NDI profile or external feed participates.
// The SDK is configured for loopback and an ephemeral discovery group.
func TestRuntimeVideoLoopback(t *testing.T) {
	if os.Getenv("VOIDCAST_NDI_LOOPBACK_TEST") != "1" {
		t.Skip("set VOIDCAST_NDI_LOOPBACK_TEST=1 to exercise the installed runtime")
	}
	info, err := DiscoverRuntime(nil, "")
	if err != nil {
		t.Fatal(err)
	}
	dir := t.TempDir()
	t.Setenv("NDI_CONFIG_DIR", dir)
	group := fmt.Sprintf("VoidCastQA%d", time.Now().UnixNano())
	config := fmt.Sprintf(`{"ndi":{"groups":{"send":%q,"recv":%q}}}`, group, group)
	if err := os.WriteFile(filepath.Join(dir, "ndi-config.v1.json"), []byte(config), 0600); err != nil {
		t.Fatal(err)
	}
	if err := WriteAdapterConfig(dir, netip.MustParseAddr("127.0.0.1")); err != nil {
		t.Fatal(err)
	}
	sdk, err := Open(info, dir)
	if err != nil {
		t.Fatal(err)
	}
	defer sdk.Close()
	for _, test := range []struct {
		name    string
		program bool
		size    ProgramSize
	}{
		{"program", true, ProgramSize{1280, 720}},
		{"input", false, ProgramSize{1920, 1080}},
		{"uhd-sender", true, ProgramSize{3840, 2160}},
		{"uhd-receiver", false, ProgramSize{3840, 2160}},
	} {
		t.Run(test.name, func(t *testing.T) {
			size := test.size
			ctx, cancel := context.WithTimeout(context.Background(), 15*time.Second)
			defer cancel()
			camera := group + " " + test.name
			pipe, frames := io.Pipe()
			ready := make(chan struct{})
			sent := make(chan error, 1)
			go func() {
				defer pipe.Close()
				if test.program {
					sent <- sdk.SendSized(pipe, size, func() error { close(ready); return nil })
				} else {
					sent <- sendTestCamera(sdk, pipe, size, camera, group, ready)
				}
			}()
			select {
			case err := <-sent:
				t.Fatalf("publisher could not start: %v", err)
			case <-ctx.Done():
				frames.Close()
				<-sent
				t.Fatal(ctx.Err())
			case <-ready:
			}
			stopped := make(chan struct{})
			go func() {
				defer close(stopped)
				ticker := time.NewTicker(time.Second / 30)
				defer ticker.Stop()
				bar := make([]byte, size.Width*size.Height*4)
				for i := 0; i < len(bar); i += 4 {
					value := uint32(0xff1938da) // blue
					if i/4%size.Width < size.Width/2 {
						value = 0xffda3819 // red
					}
					binary.LittleEndian.PutUint32(bar[i:], value)
				}
				for {
					select {
					case <-ctx.Done():
						return
					case <-ticker.C:
						if _, err := frames.Write(bar); err != nil {
							return
						}
					}
				}
			}()
			defer func() {
				cancel()
				frames.Close()
				<-stopped
				if err := <-sent; err != nil {
					t.Error(err)
				}
			}()
			list, _, err := sdk.Sources(ctx)
			if err != nil {
				t.Fatal(err)
			}
			var id string
			for _, entry := range list {
				if test.program && programName(entry.Name) {
					t.Fatal("own Program is selectable as an input")
				}
				if strings.Contains(entry.Name, camera) {
					id = entry.ID
				}
			}
			output := &colorBars{size: size}
			begin := time.Now()
			var first time.Duration
			onFrame := func() {
				if output.count == 1 {
					first = time.Since(begin)
				}
				if output.count == 20 {
					cancel()
				}
			}
			if test.program {
				// A separate monitor may receive Program; an input layer must not.
				err = receiveTestProgram(ctx, sdk, group, output, onFrame)
			} else {
				if !ValidSourceID(id) {
					t.Fatal("test camera not discovered")
				}
				err = sdk.Receive(ctx, id, output, onFrame)
			}
			if !errors.Is(err, context.Canceled) || output.count != 20 {
				t.Fatalf("received %d complete frames: %v", output.count, err)
			}
			t.Logf("%dx%d: %d frames; first after %v, remaining 19 over %v", size.Width, size.Height, output.count, first, time.Since(begin)-first)
		})
	}
}

func sendTestCamera(r *Runtime, in io.Reader, size ProgramSize, name, group string, ready chan struct{}) error {
	var create func(*sendDescriptor) uintptr
	var send func(uintptr, *videoFrame)
	var destroy func(uintptr)
	for k, v := range map[string]any{"NDIlib_send_create": &create, "NDIlib_send_send_video_v2": &send, "NDIlib_send_destroy": &destroy} {
		if err := r.bind(k, v); err != nil {
			return err
		}
	}
	label, groups := []byte(name+"\x00"), []byte(group+"\x00")
	defer runtime.KeepAlive(label)
	defer runtime.KeepAlive(groups)
	s := create(&sendDescriptor{name: &label[0], groups: &groups[0]})
	if s == 0 {
		return errors.New("could not start camera")
	}
	defer destroy(s)
	close(ready)
	return size.stream(in, func(f *videoFrame) { send(s, f) })
}

func receiveTestProgram(ctx context.Context, r *Runtime, group string, out io.Writer, onFrame func()) error {
	api, err := r.finder()
	if err != nil {
		return err
	}
	recv, err := r.receiver()
	if err != nil {
		return err
	}
	groups := []byte(group + "\x00")
	defer runtime.KeepAlive(groups)
	f := api.create(&findDescriptor{local: 1, groups: &groups[0]})
	if f == 0 {
		return errors.New("missing local finder")
	}
	defer api.destroy(f)
	for ctx.Err() == nil {
		api.wait(f, 100)
		rows, err := api.sources(f)
		if err != nil {
			return err
		}
		for _, row := range rows {
			if programName(sourceName(row.name)) {
				return recv.stream(ctx, row, out, onFrame)
			}
		}
	}
	return ctx.Err()
}

type colorBars struct {
	size       ProgramSize
	expectData bool
	count      int
}

func (b *colorBars) Write(data []byte) (int, error) {
	w, h := b.size.Width, b.size.Height
	if !b.expectData {
		if len(data) != 16 || string(data[:4]) != "VND1" || int(binary.LittleEndian.Uint32(data[4:])) != w || int(binary.LittleEndian.Uint32(data[8:])) != h || int(binary.LittleEndian.Uint32(data[12:])) != 4*w*h {
			return 0, errors.New("invalid wire frame")
		}
	} else {
		if len(data) != w*h*4 {
			return 0, io.ErrUnexpectedEOF
		}
		a, c := (h/2*w+w/4)*4, (h/2*w+3*w/4)*4
		if data[a+2] < 160 || data[a] > 75 || data[a+3] < 245 || data[c] < 160 || data[c+2] > 75 || data[c+3] < 245 {
			return 0, fmt.Errorf("unexpected test colors %v and %v", data[a:a+4], data[c:c+4])
		}
		b.count++
	}
	b.expectData = !b.expectData
	return len(data), nil
}
