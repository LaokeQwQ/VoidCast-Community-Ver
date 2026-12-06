package main

import (
	"flag"
	"fmt"
	"io"
	"os"
	"runtime"
	"unsafe"

	"github.com/LaokeQwQ/VoidCast-Community-Ver/internal/arena"
	"github.com/LaokeQwQ/VoidCast-Community-Ver/internal/deck"
	"github.com/LaokeQwQ/VoidCast-Community-Ver/internal/graph"
	"github.com/LaokeQwQ/VoidCast-Community-Ver/internal/ipc"
	"github.com/LaokeQwQ/VoidCast-Community-Ver/internal/mod"
	"github.com/LaokeQwQ/VoidCast-Community-Ver/internal/nativebridge"
	"github.com/LaokeQwQ/VoidCast-Community-Ver/internal/runtimecfg"
	"github.com/LaokeQwQ/VoidCast-Community-Ver/internal/state"
	"github.com/LaokeQwQ/VoidCast-Community-Ver/pkg/prohook"
	"github.com/LaokeQwQ/VoidCast-Community-Ver/pkg/protocol"
)

const daemonVersion = "0.1.0-phase0"

func main() {
	os.Exit(run(os.Args[1:], os.Stdout, os.Stderr))
}

func run(args []string, stdout, stderr io.Writer) int {
	fs := flag.NewFlagSet("voidcastd", flag.ContinueOnError)
	fs.SetOutput(stderr)

	modeFlag := fs.String("mode", "authoring", "engine mode: authoring|on-air")
	probeNative := fs.String("probe-native", "", "path to voidcast_native shared library for C-ABI GPU probe")
	showVersion := fs.Bool("version", false, "print voidcastd version and exit")
	checkRedlines := fs.Bool("check-redlines", false, "run Phase 0 Go engine redline self-checks and exit")

	if err := fs.Parse(args); err != nil {
		return 2
	}

	if *showVersion {
		_, _ = fmt.Fprintf(stdout, "voidcastd %s (%s %s/%s, abi=0x%08x, edition=%s)\n",
			daemonVersion, runtime.Version(), runtime.GOOS, runtime.GOARCH,
			nativebridge.ExpectedABIVersion, prohook.NewCEProvider().Edition())
		return 0
	}

	if *checkRedlines {
		if err := runRedlineChecks(stdout); err != nil {
			_, _ = fmt.Fprintf(stderr, "redline check failed: %v\n", err)
			return 1
		}
		return 0
	}

	if *probeNative != "" {
		if err := runProbeNative(*probeNative, stdout); err != nil {
			_, _ = fmt.Fprintf(stderr, "probe-native failed: %v\n", err)
			return 1
		}
		return 0
	}

	gcMgr := runtimecfg.NewManager()
	sm := state.NewStateMachine()

	switch *modeFlag {
	case "authoring":
		if _, err := gcMgr.SwitchToAuthoring(); err != nil {
			_, _ = fmt.Fprintf(stderr, "gc switch failed: %v\n", err)
			return 1
		}
		_, _ = fmt.Fprintf(stdout, "voidcastd ready mode=authoring gogc=%d gomemlimit=%d\n",
			gcMgr.Current().GOGC, gcMgr.Current().MemoryLimit)
		return 0
	case "on-air":
		report := state.PreFlightReport{
			AssetsOK:        true,
			ShadersCompiled: true,
			EdidOnline:      true,
			VramWithinLimit: true,
			ClockLocked:     true,
		}
		if err := sm.EnterOnAir(report); err != nil {
			_, _ = fmt.Fprintf(stderr, "enter on-air failed: %v\n", err)
			return 1
		}
		if _, err := gcMgr.SwitchToOnAir(0); err != nil {
			_, _ = fmt.Fprintf(stderr, "gc switch failed: %v\n", err)
			return 1
		}
		_, _ = fmt.Fprintf(stdout, "voidcastd ready mode=%s gogc=%d gomemlimit=%d\n",
			sm.Mode(), gcMgr.Current().GOGC, gcMgr.Current().MemoryLimit)
		return 0
	default:
		_, _ = fmt.Fprintf(stderr, "invalid --mode %q (expected authoring or on-air)\n", *modeFlag)
		return 2
	}
}

func runProbeNative(libPath string, stdout io.Writer) (err error) {
	bridge, err := nativebridge.Load(libPath)
	if err != nil {
		return err
	}
	defer func() {
		if closeErr := bridge.Close(); closeErr != nil && err == nil {
			err = closeErr
		}
	}()

	abiVer, err := bridge.ABIVersion()
	if err != nil {
		return err
	}
	if err := bridge.Init(); err != nil {
		return err
	}
	gpuJSON, err := bridge.ProbeGPU()
	if err != nil {
		return err
	}
	if err := bridge.Shutdown(); err != nil {
		return err
	}
	_, _ = fmt.Fprintf(stdout, "ABI=0x%08x\n%s\n", abiVer, gpuJSON)
	return nil
}

func runRedlineChecks(stdout io.Writer) (err error) {
	if unsafe.Sizeof(protocol.TelemetryFrame64{}) != 64 {
		return fmt.Errorf("TelemetryFrame64 size = %d, want 64", unsafe.Sizeof(protocol.TelemetryFrame64{}))
	}
	if unsafe.Sizeof(ipc.ShmRingHeader{}) != 64 {
		return fmt.Errorf("ShmRingHeader size = %d, want 64", unsafe.Sizeof(ipc.ShmRingHeader{}))
	}

	a, err := arena.NewSlabArena(2, 64*1024)
	if err != nil {
		return err
	}
	defer func() {
		if closeErr := a.Close(); closeErr != nil && err == nil {
			err = closeErr
		}
	}()
	if a.BaseAddress()%arena.PageAlignment != 0 {
		return fmt.Errorf("arena base address not 64KiB aligned")
	}
	slot, err := a.Acquire()
	if err != nil {
		return err
	}
	if err := a.ReleaseAfterFence(slot, 1); err != nil {
		return err
	}
	if a.CompleteFence(1) != 1 {
		return fmt.Errorf("arena fence reclamation failed")
	}

	var rg graph.RenderGraph
	rg.Reset()
	src, _ := rg.AddNode(graph.NodeTOP)
	out, _ := rg.AddNode(graph.NodeTOP)
	if err := rg.Connect(src, out); err != nil {
		return err
	}
	if err := rg.SetOutput(out); err != nil {
		return err
	}
	s1, err := rg.Evaluate()
	if err != nil || s1.NodesCooked != 2 {
		return fmt.Errorf("graph first cook mismatch: stats=%+v err=%v", s1, err)
	}
	s2, err := rg.Evaluate()
	if err != nil || s2.NodesCooked != 0 {
		return fmt.Errorf("graph clean cook mismatch: stats=%+v err=%v", s2, err)
	}

	ce := prohook.NewCEProvider()
	if ce.LayerCap().MaxActiveLayers() != 4 || ce.OutputCap().MaxLogicalOutputs() != 2 {
		return fmt.Errorf("unexpected CE caps")
	}

	var de deck.DeckEngine
	de.Reset()
	if err := de.SetSlot(0, 0, 0, deck.DefaultClipSlot(1, 2.0)); err != nil {
		return fmt.Errorf("deck set slot failed: %w", err)
	}
	if err := de.TriggerClip(0, 0); err != nil {
		return fmt.Errorf("deck trigger failed: %w", err)
	}
	dStats := de.Step(0.5, 120.0, 0)
	if dStats.ActiveClips != 1 {
		return fmt.Errorf("deck active clips = %d, want 1", dStats.ActiveClips)
	}
	de.MasterOpacity = 0.9
	if !de.IsMasterOpacityDanger() {
		return fmt.Errorf("deck master opacity danger check failed")
	}

	var me mod.ModEngine
	me.Reset()
	if err := me.ConfigureSlot(0, mod.ParamSlot{
		Source:   mod.ModAudioFFT,
		RangeMin: 0.0,
		RangeMax: 1.0,
		FFT:      mod.AudioFFTConfig{Bank: mod.FFTLow, Gain: 1.0, Fall: 4.0},
	}); err != nil {
		return fmt.Errorf("mod configure slot failed: %w", err)
	}
	me.EvaluateAll(mod.ModFrameInput{DtSec: 0.016, FFTLow: 0.5})
	if me.Slots[0].Value != 0.5 {
		return fmt.Errorf("mod fft eval = %v, want 0.5", me.Slots[0].Value)
	}

	var sr mod.ShortcutRouter
	sr.Reset()
	midi := mod.MIDIAddr(0, 7)
	if _, err := sr.AddBinding(mod.ShortcutBinding{
		SlotID:       0,
		Addr:         midi,
		RangeMax:     1.0,
		SoftTakeover: mod.SoftTakeoverPickup,
	}); err != nil {
		return fmt.Errorf("mod add binding failed: %w", err)
	}
	if res := sr.HandleInput(&me, midi, 0.1); res.Applied {
		return fmt.Errorf("mod soft takeover pickup applied prematurely")
	}

	_, _ = fmt.Fprintf(stdout, "redlines OK: TelemetryFrame64=64B ShmRingHeader=64B Arena=64KiB Graph=LazyPull Deck=%dLx%dCx%dD Mod=%dSlots CE=4L/2Out\n",
		deck.MaxLayers, deck.MaxCols, deck.MaxDecks, mod.MaxParamSlots)
	return nil
}
