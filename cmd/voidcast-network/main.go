// voidcast-network is the studio's scoped adapter and NDI process.
package main

import (
	"context"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"io"
	"net/netip"
	"os"
	"os/signal"
	"path/filepath"
	"runtime"
	"strings"
	"syscall"
	"time"

	"github.com/LaokeQwQ/VoidCast-Community-Ver/internal/media/ndi"
	"github.com/LaokeQwQ/VoidCast-Community-Ver/internal/netadapters"
)

func main() {
	if err := run(os.Args[1:], os.Stdin, os.Stdout); err != nil {
		fmt.Fprintln(os.Stderr, err)
		os.Exit(1)
	}
}

func run(args []string, in io.Reader, out io.Writer) error {
	return runWithAdapters(args, in, out, netadapters.List)
}

func runWithAdapters(args []string, in io.Reader, out io.Writer, adapters func() ([]netadapters.Adapter, error)) error {
	return runWithServices(args, in, out, adapters, func() (ndi.RuntimeInfo, error) { return ndi.DiscoverRuntime(nil, "") })
}

func runWithServices(args []string, in io.Reader, out io.Writer, adapters func() ([]netadapters.Adapter, error), discover func() (ndi.RuntimeInfo, error)) error {
	fs := flag.NewFlagSet("voidcast-network", flag.ContinueOnError)
	list := fs.Bool("list", false, "enumerate active IPv4 adapters")
	addr := fs.String("ndi-ip", "0.0.0.0", "NDI local IPv4 (0.0.0.0 for automatic selection)")
	dir := fs.String("config-dir", "", "private profile directory")
	probe := fs.Bool("probe-ndi", false, "find visible NDI sources once")
	send := fs.Bool("send-ndi", false, "send fixed-size BGRA program frames from stdin")
	sources := fs.Bool("list-ndi", false, "list selectable NDI video sources")
	receive := fs.Bool("receive-ndi", false, "receive straight-alpha BGRA video until stdin closes")
	speed := fs.Bool("test-ndi", false, "measure private NDI High Bandwidth loopback at the specified dimensions")
	source := fs.String("source-id", "", "opaque id returned by --list-ndi")
	width := fs.Int("width", ndi.Width, "NDI Program width; supply together with --height")
	height := fs.Int("height", ndi.Height, "NDI Program height; supply together with --width")
	if err := fs.Parse(args); err != nil {
		return err
	}
	ops := 0
	for _, on := range []bool{*list, *probe, *send, *sources, *receive, *speed} {
		if on {
			ops++
		}
	}
	if fs.NArg() != 0 || ops > 1 {
		return errors.New("choose one network operation")
	}
	// Validate before touching adapters, profiles or the SDK.
	sourceFlag, speedFlag := false, false
	dimensions := 0
	fs.Visit(func(f *flag.Flag) {
		if f.Name == "test-ndi" {
			speedFlag = true
		}
		if f.Name == "source-id" {
			sourceFlag = true
		}
		if f.Name == "width" || f.Name == "height" {
			dimensions++
		}
	})
	if sourceFlag != *receive || (*receive && !ndi.ValidSourceID(*source)) {
		return errors.New("supply one valid --source-id with --receive-ndi")
	}
	if dimensions != 0 && (!*send && !*speed || dimensions != 2) {
		return errors.New("supply --width and --height together with --send-ndi or --test-ndi")
	}
	size := ndi.ProgramSize{Width: *width, Height: *height}
	if err := size.Validate(); err != nil {
		return err
	}
	if speedFlag {
		// A test owns its isolated profile. Even an explicitly supplied
		// default adapter, disabled operation or repeated flag is invalid.
		flags := 0
		for _, arg := range args {
			if strings.HasPrefix(arg, "-") {
				flags++
			}
		}
		if !*speed || flags != 3 || fs.NFlag() != 3 || dimensions != 2 {
			return errors.New("use only --test-ndi --width W --height H")
		}
		return testNDI(in, out, func(ctx context.Context, dir string) (ndi.RateResult, error) {
			info, err := discover()
			if err != nil {
				return ndi.RateResult{}, err
			}
			return ndi.MeasureLoopback(ctx, info, size, dir)
		})
	}
	inventory, err := adapters()
	if err != nil {
		return err
	}
	info, runtimeErr := discover()
	encoder := json.NewEncoder(out)
	if *list {
		return encoder.Encode(map[string]any{"adapters": inventory, "ndi_available": runtimeErr == nil})
	}
	ip, err := netip.ParseAddr(*addr)
	if err != nil || !ip.Is4() || !netadapters.Contains(inventory, ip) {
		return errors.New("selected IPv4 is not active on this host")
	}
	if !filepath.IsAbs(*dir) {
		return errors.New("supply an absolute --config-dir")
	}
	if err := ndi.WriteAdapterConfig(*dir, ip); err != nil {
		return err
	}
	notice := func(message string) error {
		return encoder.Encode(map[string]any{"message": message, "ndi_available": runtimeErr == nil})
	}
	if ops == 0 {
		return notice("NDI · " + ip.String() + " · " + filepath.Base(*dir) + "/ndi-config.v1.json")
	}
	if runtimeErr != nil {
		return runtimeErr
	}
	timeout := time.AfterFunc(12*time.Second, func() { fmt.Fprintln(os.Stderr, "NDI runtime timed out"); os.Exit(1) })
	defer timeout.Stop()
	sdk, err := ndi.Open(info, *dir)
	if err != nil {
		return err
	}
	defer sdk.Close()
	if *probe {
		count, err := sdk.CountSources()
		if err != nil {
			return err
		}
		return notice(fmt.Sprintf("NDI · %s · %d sources", ip, count))
	}
	if *sources || *receive {
		return receiveInput(in, out, sdk, *source, func() { timeout.Reset(8 * time.Second) })
	}
	return sendProgram(in, out, sdk, size, func() { timeout.Stop() })
}

// testNDI runs only in the disposable helper. Never copy or edit the user's
// NDI profile. A native call can stall beyond a context deadline, so keep
// the process watchdog active through SDK teardown and the final pipe write.
func testNDI(in io.Reader, out io.Writer, measure func(context.Context, string) (ndi.RateResult, error)) error {
	if in == nil {
		return errors.New("NDI loopback requires an open control pipe")
	}
	ctx, cancel := context.WithTimeout(context.Background(), 21*time.Second)
	defer cancel()
	go func() {
		var stop [1]byte
		_, _ = io.ReadFull(in, stop[:])
		cancel()
	}()
	dir, err := os.MkdirTemp("", "voidcast-ndi-loopback-")
	if err != nil {
		return err
	}
	watchdog := time.AfterFunc(23*time.Second, func() {
		_ = os.RemoveAll(dir)
		fmt.Fprintln(os.Stderr, "NDI loopback timed out")
		os.Exit(1)
	})
	defer watchdog.Stop()
	result, err := measure(ctx, dir)
	cleanup := os.RemoveAll(dir)
	if ctx.Err() == context.Canceled {
		return nil
	}
	if ctx.Err() != nil {
		return ctx.Err()
	}
	if err != nil {
		return err
	}
	if cleanup != nil {
		return cleanup
	}
	return json.NewEncoder(out).Encode(result)
}

// The parent keeps stdin open as a lifetime token. Closing that pipe stops
// discovery or capture. The independent process watchdog still caps stalls
// inside the vendor runtime and writes blocked by an unresponsive parent.
type inputRuntime interface {
	Sources(context.Context) ([]ndi.Source, bool, error)
	Receive(context.Context, string, io.Writer, func()) error
}

func receiveInput(in io.Reader, out io.Writer, sdk inputRuntime, id string, delivered func()) error {
	if in == nil {
		return errors.New("NDI input requires an open control pipe")
	}
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	go func() {
		var stop [1]byte
		_, _ = io.ReadFull(in, stop[:])
		cancel()
	}()
	if id == "" {
		sources, truncated, err := sdk.Sources(ctx)
		if err != nil {
			return err
		}
		if sources == nil {
			sources = []ndi.Source{}
		}
		return json.NewEncoder(out).Encode(map[string]any{"ndi_available": true, "sources": sources, "truncated": truncated})
	}
	err := sdk.Receive(ctx, id, out, delivered)
	if errors.Is(err, context.Canceled) {
		return nil
	}
	return err
}

type senderRuntime interface {
	SendSizedWithStatus(io.Reader, ndi.ProgramSize, func(bool) error, chan<- int32) error
}

func sendProgram(in io.Reader, out io.Writer, sdk senderRuntime, size ndi.ProgramSize, started func()) error {
	var counts chan int32
	var done chan struct{}
	if os.Getenv("VOIDCAST_NDI_TX_STATUS") == "1" {
		counts = make(chan int32)
	}
	err := sdk.SendSizedWithStatus(in, size, func(report bool) error {
		if report && runtime.GOOS != "windows" && out == os.Stdout {
			// This helper is single-purpose. Closing the status reader after
			// a successful handshake must not take the sender down on Unix.
			signal.Ignore(syscall.SIGPIPE)
		}
		if err := senderReady(out, size, report); err != nil {
			return err
		}
		started()
		if report {
			done = make(chan struct{})
			go func() {
				defer close(done)
				writeCounts(out, counts)
			}()
		}
		return nil
	}, counts)
	if done != nil {
		close(counts)
		// A parent can stop reading stdout before closing stdin. Only the
		// writer owns the pipe now, never the sender handle or frame memory.
		select {
		case <-done:
		case <-time.After(200 * time.Millisecond):
		}
	}
	return err
}

func senderReady(out io.Writer, size ndi.ProgramSize, report bool) error {
	header := map[string]any{
		"message": "VoidCast Program", "ndi_available": true,
		"width": size.Width, "height": size.Height,
	}
	if report {
		header["tx_status"] = true
	}
	return json.NewEncoder(out).Encode(header)
}

func writeCounts(out io.Writer, counts <-chan int32) {
	encoder := json.NewEncoder(out)
	for n := range counts {
		var sample struct {
			Receivers *int32 `json:"receivers"`
		}
		if n >= 0 {
			sample.Receivers = &n
		}
		if encoder.Encode(sample) != nil {
			return
		}
	}
}
