package main

import (
	"encoding/binary"
	"flag"
	"fmt"
	"io"
	"math"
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
	voidsync "github.com/LaokeQwQ/VoidCast-Community-Ver/internal/sync"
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

	if err := runSyncAndMIDIRedlines(); err != nil {
		return err
	}

	_, _ = fmt.Fprintf(stdout, "redlines OK: TelemetryFrame64=64B ShmRingHeader=64B Arena=64KiB Graph=LazyPull Deck=%dLx%dCx%dD Mod=%dSlots ProDJLink StageLinQ AbletonLinkSidecar SMPTE UserMIDILearn APC40Map CE=4L/2Out\n",
		deck.MaxLayers, deck.MaxCols, deck.MaxDecks, mod.MaxParamSlots)
	return nil
}

func runSyncAndMIDIRedlines() error {
	var hub voidsync.ShowSyncHub
	hub.Reset()

	// 1. Pro DJ Link (UDP 50000/50001/50002)
	var ka [54]byte
	if _, err := voidsync.EncodeKeepAlivePacket(ka[:], 1, "CDJ-3000", [4]byte{169, 254, 0, 11}, [6]byte{0, 1, 2, 3, 4, 5}); err != nil {
		return fmt.Errorf("prodjlink keepalive encode: %w", err)
	}
	if _, err := hub.ProDJLink.IngestPacket(voidsync.ProDJLinkPortKeepAlive, ka[:], 1000); err != nil {
		return fmt.Errorf("prodjlink keepalive ingest: %w", err)
	}
	var beat [96]byte
	if _, err := voidsync.EncodeBeatPacket(beat[:], 1, "CDJ-3000", 12800, voidsync.ProDJLinkPitchCenter, 2, 468, 937); err != nil {
		return fmt.Errorf("prodjlink beat encode: %w", err)
	}
	if _, err := hub.ProDJLink.IngestPacket(voidsync.ProDJLinkPortBeat, beat[:], 2000); err != nil {
		return fmt.Errorf("prodjlink beat ingest: %w", err)
	}
	var status [204]byte
	flags := voidsync.StatusFlagPlaying | voidsync.StatusFlagMaster | voidsync.StatusFlagOnAir
	if _, err := voidsync.EncodeStatusPacket(status[:], 1, "CDJ-3000", voidsync.PlayStatePlaying, flags, 0x101, 32, 12800, voidsync.ProDJLinkPitchCenter, 2, 4, 15000, 180000); err != nil {
		return fmt.Errorf("prodjlink status encode: %w", err)
	}
	if _, err := hub.ProDJLink.IngestPacket(voidsync.ProDJLinkPortStatus, status[:], 3000); err != nil {
		return fmt.Errorf("prodjlink status ingest: %w", err)
	}
	master, ok := hub.ProDJLink.ActiveMasterDeck()
	if !ok || master.PlayerID != 1 || math.Abs(master.EffectiveBPM-128.0) > 0.01 {
		return fmt.Errorf("prodjlink master check failed: ok=%v master=%+v", ok, master)
	}

	// 2. Denon StageLinQ (Discovery + StateMap + BeatInfo)
	var disc [192]byte
	dn, err := voidsync.EncodeStageLinQDiscovery(disc[:], [16]byte{1, 2, 3, 4}, "SC6000", "DISCOVERER_HOWDY_", "Engine OS", "4.1.0", 52100)
	if err != nil {
		return fmt.Errorf("stagelinq discovery encode: %w", err)
	}
	if _, err := hub.StageLinQ.IngestDiscovery(disc[:dn], 4000); err != nil {
		return fmt.Errorf("stagelinq discovery ingest: %w", err)
	}
	var sm [256]byte
	sn, err := voidsync.EncodeStageLinQStateMap(sm[:], 1, "/Engine/Deck1/CurrentBPM", `{"type":1,"value":130.0}`)
	if err != nil {
		return fmt.Errorf("stagelinq statemap encode: %w", err)
	}
	if _, err := hub.StageLinQ.IngestStateMap(sm[:sn], 5000); err != nil {
		return fmt.Errorf("stagelinq statemap ingest: %w", err)
	}
	var slBeat [128]byte
	bn, err := voidsync.EncodeStageLinQBeatInfo(slBeat[:], 99, []voidsync.StageLinQBeatRecord{{PlayerID: 1, BeatWithinBar: 1, BeatIndex: 16.5, TotalBeats: 400, BPM: 130.0}})
	if err != nil {
		return fmt.Errorf("stagelinq beat encode: %w", err)
	}
	if _, err := hub.StageLinQ.IngestBeatInfo(slBeat[:bn], 6000); err != nil {
		return fmt.Errorf("stagelinq beat ingest: %w", err)
	}

	// 3. Ableton Link isolated sidecar IPC frame (Redline R12)
	var linkFrame [voidsync.AbletonLinkSidecarFrameSize]byte
	if err := (voidsync.AbletonLinkState{Connected: true, Enabled: true, Peers: 2, Quantum: 4.0, BPM: 126.0, Beat: 8.25, BeatPhase: 0.25}).EncodeSidecarFrame(linkFrame[:]); err != nil {
		return fmt.Errorf("ableton link sidecar encode: %w", err)
	}
	if _, err := hub.UpdateAbletonLinkSidecar(linkFrame[:], 7000); err != nil {
		return fmt.Errorf("ableton link sidecar ingest: %w", err)
	}

	// 4. SMPTE Art-Net Timecode
	var artNet [19]byte
	copy(artNet[0:8], "Art-Net\x00")
	binary.LittleEndian.PutUint16(artNet[8:10], voidsync.ArtNetOpTimeCode)
	artNet[14] = 15
	artNet[15] = 30
	artNet[16] = 12
	artNet[17] = 1
	artNet[18] = 3
	if _, err := hub.IngestArtNetTimecode(artNet[:], 8000); err != nil {
		return fmt.Errorf("smpte artnet ingest: %w", err)
	}
	snap := hub.ExportUnifiedSnapshot(9000)
	if !snap.SMPTE.Locked || !snap.AbletonLink.Connected {
		return fmt.Errorf("showhub unified snapshot check failed")
	}

	// 5. Controller-agnostic User MIDI Learn + optional APC40 MKII map
	var me mod.ModEngine
	me.Reset()
	var learnRouter mod.ShortcutRouter
	learnRouter.Reset()
	umap := mod.NewBlankUserMap()
	if err := umap.ArmLearn(mod.UserMapTarget{
		SlotID:   0,
		Scope:    mod.ScopeSelectedLayer,
		Mode:     mod.ModeAbsolute,
		MIDILED:  true,
		RangeMax: 1.0,
	}); err != nil {
		return fmt.Errorf("user midi learn arm: %w", err)
	}
	res := umap.RouteMIDI(mod.MIDIMessage{Status: mod.MIDIStatusCC, Data1: 10, Data2: 127}, &me, &learnRouter)
	if !res.Learned || !res.Applied {
		return fmt.Errorf("user midi learn route failed: %+v", res)
	}
	var ledOut [64]mod.MIDIMessage
	if umap.EmitLEDFeedbackBatch(&ledOut) == 0 {
		return fmt.Errorf("user midi learn led feedback empty")
	}

	apcRouter := mod.BuildAPC40MkIIRouter()
	var apcSurf mod.MIDIControllerSurface
	apcSurf.Reset(mod.ProfileAPC40MkII)
	act := apcSurf.ProcessMIDI(mod.MIDIMessage{Status: mod.MIDIStatusNoteOn, Data1: mod.APC40ClipNote(0, 0), Data2: 127}, &me, apcRouter)
	if act.Kind != mod.ActionClipTrigger || !act.Applied {
		return fmt.Errorf("apc40 clip trigger failed: %+v", act)
	}
	if apcSurf.ComputeLEDFeedbackBatch(&ledOut) == 0 {
		return fmt.Errorf("apc40 led feedback batch empty")
	}
	return nil
}
