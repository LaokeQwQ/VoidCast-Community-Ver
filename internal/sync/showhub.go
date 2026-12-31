package sync

import (
	"encoding/binary"
	"errors"
	"math"
	stdsync "sync"
)

const (
	// AbletonLinkSidecarMagic identifies isolated GPLv2+ Link sidecar IPC frames ("VCAL").
	AbletonLinkSidecarMagic uint32 = 0x5643414C
	// AbletonLinkSidecarFrameSize is the fixed binary IPC frame size (48 bytes).
	AbletonLinkSidecarFrameSize = 48

	// ArtNetPort is the standard Art-Net UDP port for ArtTimeCode (0x9700).
	ArtNetPort uint16 = 6454
	// ArtNetOpTimeCode is the little-endian Art-Net TimeCode opcode.
	ArtNetOpTimeCode uint16 = 0x9700
)

var (
	ErrBadLinkSidecarFrame = errors.New("showhub: invalid Ableton Link sidecar IPC frame")
	ErrBadArtNetTimeCode   = errors.New("showhub: invalid Art-Net TimeCode packet")
	ErrInvalidSMPTEFPS     = errors.New("showhub: unsupported SMPTE frame rate")
	ErrInvalidTimecode     = errors.New("showhub: invalid SMPTE timecode")
)

// SyncSource selects the active master clock/booth telemetry source in ShowSyncHub.
type SyncSource uint8

const (
	SyncSourceAuto SyncSource = iota
	SyncSourceProDJLink
	SyncSourceStageLinQ
	SyncSourceAbletonLink
	SyncSourceSMPTE
	SyncSourceInternal
)

// SMPTESourceMode identifies the physical/network SMPTE timecode carrier.
type SMPTESourceMode uint8

const (
	SMPTEModeLTC SMPTESourceMode = iota
	SMPTEModeMTC
	SMPTEModeArtNet
)

// AbletonLinkState holds isolated Ableton Link sidecar IPC telemetry (Redline R12, noscan).
type AbletonLinkState struct {
	Connected     bool
	Enabled       bool
	StartStopSync bool
	_             uint8
	Peers         uint32
	Quantum       float64
	BPM           float64
	Beat          float64
	BeatPhase     float64
	IsPlaying     bool
	_             [7]byte
	LastIPCNS     int64
}

// EncodeSidecarFrame writes AbletonLinkState into a 48-byte big-endian IPC buffer with 0 allocs.
func (s AbletonLinkState) EncodeSidecarFrame(dst []byte) error {
	if len(dst) < AbletonLinkSidecarFrameSize {
		return ErrBadLinkSidecarFrame
	}
	binary.BigEndian.PutUint32(dst[0:4], AbletonLinkSidecarMagic)
	var flags uint8
	if s.Connected {
		flags |= 1 << 0
	}
	if s.Enabled {
		flags |= 1 << 1
	}
	if s.StartStopSync {
		flags |= 1 << 2
	}
	if s.IsPlaying {
		flags |= 1 << 3
	}
	dst[4] = flags
	dst[5] = 0
	dst[6] = 0
	dst[7] = 0
	binary.BigEndian.PutUint32(dst[8:12], s.Peers)
	binary.BigEndian.PutUint32(dst[12:16], 0)
	binary.BigEndian.PutUint64(dst[16:24], math.Float64bits(s.Quantum))
	binary.BigEndian.PutUint64(dst[24:32], math.Float64bits(s.BPM))
	binary.BigEndian.PutUint64(dst[32:40], math.Float64bits(s.Beat))
	binary.BigEndian.PutUint64(dst[40:48], math.Float64bits(s.BeatPhase))
	return nil
}

// DecodeAbletonLinkSidecarFrame parses a 48-byte Link sidecar IPC frame with 0 allocs.
func DecodeAbletonLinkSidecarFrame(pkt []byte, nowNS int64) (AbletonLinkState, error) {
	var s AbletonLinkState
	if len(pkt) < AbletonLinkSidecarFrameSize {
		return s, ErrBadLinkSidecarFrame
	}
	if binary.BigEndian.Uint32(pkt[0:4]) != AbletonLinkSidecarMagic {
		return s, ErrBadLinkSidecarFrame
	}
	flags := pkt[4]
	s.Connected = flags&(1<<0) != 0
	s.Enabled = flags&(1<<1) != 0
	s.StartStopSync = flags&(1<<2) != 0
	s.IsPlaying = flags&(1<<3) != 0
	s.Peers = binary.BigEndian.Uint32(pkt[8:12])
	s.Quantum = math.Float64frombits(binary.BigEndian.Uint64(pkt[16:24]))
	s.BPM = math.Float64frombits(binary.BigEndian.Uint64(pkt[24:32]))
	s.Beat = math.Float64frombits(binary.BigEndian.Uint64(pkt[32:40]))
	s.BeatPhase = frac(math.Float64frombits(binary.BigEndian.Uint64(pkt[40:48])))
	if !finiteClock(s.Quantum) || !finiteClock(s.BPM) || !finiteClock(s.Beat) || !finiteClock(s.BeatPhase) {
		return AbletonLinkState{}, ErrBadLinkSidecarFrame
	}
	if s.Quantum <= 0 {
		s.Quantum = 4.0
	}
	s.LastIPCNS = nowNS
	return s, nil
}

// SMPTEState tracks frame-locked SMPTE LTC/MTC/Art-Net timecode without heap allocations (noscan).
type SMPTEState struct {
	Timecode     Timecode
	Mode         SMPTESourceMode
	Locked       bool
	_            [6]byte
	FrameRate    float64
	TotalFrames  uint64
	LastUpdateNS int64
}

// SetTimecode validates and updates the SMPTEState from a standard Timecode value.
func (s *SMPTEState) SetTimecode(tc Timecode, mode SMPTESourceMode, nowNS int64) error {
	if s == nil {
		return ErrInvalidSMPTEFPS
	}
	fpsRate, ok := smpteNominalRate(tc.FPS, tc.Drop)
	if !ok {
		return ErrInvalidSMPTEFPS
	}
	if tc.Hours >= 24 || tc.Minutes >= 60 || tc.Seconds >= 60 || tc.Frames >= tc.FPS ||
		(tc.Drop && (tc.FPS != 30 || (tc.Minutes%10 != 0 && tc.Seconds == 0 && tc.Frames < 2))) {
		return ErrInvalidTimecode
	}
	s.Timecode = tc
	s.Mode = mode
	s.Locked = true
	s.FrameRate = fpsRate
	s.TotalFrames = timecodeToFrames(tc)
	s.LastUpdateNS = nowNS
	return nil
}

// DJDeckState is the common, pointer-free (noscan) deck representation unifying Pro DJ Link and StageLinQ.
type DJDeckState struct {
	Source            SyncSource
	PlayerID          uint8
	Online            bool
	Playing           bool
	Master            bool
	OnAir             bool
	Sync              bool
	BeatWithinBar     uint8
	TrackID           uint32
	BeatNumber        uint32
	CueCountdownBeats uint16
	TitleLen          uint8
	ArtistLen         uint8
	_                 [4]byte
	BPM               float64
	PitchMultiplier   float64
	BeatIndex         float64
	BeatPhase         float64
	MixerFader        float64
	ElapsedMs         uint32
	RemainingMs       uint32
	Title             [StageLinQTextMaxLen]byte
	Artist            [StageLinQTextMaxLen]byte
	LastSeenNS        int64
}

// ShowSyncSnapshot is the unified multi-protocol telemetry export for GPU/UI/Clock consumers (noscan).
type ShowSyncSnapshot struct {
	ActiveSource        SyncSource
	PreferredSource     SyncSource
	MasterDeckID        uint8
	OnlineDeckCount     uint8
	MasterBeatWithinBar uint8
	Locked              bool
	_                   [2]byte
	MasterBPM           float64
	MasterBeatPhase     float64
	Decks               [MaxProDJLinkDecks]DJDeckState
	ProDJLink           ProDJLinkSnapshot
	StageLinQ           StageLinQSnapshot
	AbletonLink         AbletonLinkState
	SMPTE               SMPTEState
	TimestampNS         int64
}

// ShowSyncHub unifies Pioneer Pro DJ Link, Denon StageLinQ, Ableton Link sidecar, and SMPTE LTC/MTC/Art-Net (noscan).
type ShowSyncHub struct {
	mu              stdsync.Mutex
	ProDJLink       ProDJLinkEngine
	StageLinQ       StageLinQEngine
	AbletonLink     AbletonLinkState
	SMPTE           SMPTEState
	PreferredSource SyncSource
	InternalBPM     float64
}

// Reset clears all protocol engines and defaults InternalBPM=120.0 with 0 allocs.
func (h *ShowSyncHub) Reset() {
	if h == nil {
		return
	}
	h.mu.Lock()
	h.ProDJLink.Reset()
	h.StageLinQ.Reset()
	h.AbletonLink = AbletonLinkState{Quantum: 4.0}
	h.SMPTE = SMPTEState{}
	h.PreferredSource = SyncSourceAuto
	h.InternalBPM = 120.0
	h.mu.Unlock()
}

// SetPreferredSource selects Auto or an explicit sync source (Pro DJ Link, StageLinQ, Ableton Link, SMPTE, Internal).
func (h *ShowSyncHub) SetPreferredSource(src SyncSource) {
	if h == nil {
		return
	}
	h.mu.Lock()
	h.PreferredSource = src
	h.mu.Unlock()
}

// UpdateAbletonLinkSidecar ingests a 48-byte isolated Ableton Link sidecar IPC packet (Redline R12) with 0 allocs.
func (h *ShowSyncHub) UpdateAbletonLinkSidecar(pkt []byte, nowNS int64) (AbletonLinkState, error) {
	st, err := DecodeAbletonLinkSidecarFrame(pkt, nowNS)
	if err != nil {
		return st, err
	}
	if h != nil {
		h.mu.Lock()
		h.AbletonLink = st
		h.mu.Unlock()
	}
	return st, nil
}

// FeedSMPTEFromLTCDecoder runs an LTCDecoder over PCM audio samples and locks SMPTEState when decoded.
func (h *ShowSyncHub) FeedSMPTEFromLTCDecoder(dec LTCDecoder, samples []float32, sampleRate uint32, nowNS int64) (Timecode, bool) {
	if h == nil || dec == nil {
		return Timecode{}, false
	}
	tc, ok := dec.FeedPCM(samples, sampleRate)
	if !ok {
		return Timecode{}, false
	}
	h.mu.Lock()
	err := h.SMPTE.SetTimecode(tc, SMPTEModeLTC, nowNS)
	h.mu.Unlock()
	if err != nil {
		return Timecode{}, false
	}
	return tc, true
}

// IngestArtNetTimecode parses an Art-Net OpTimeCode (0x9700) UDP packet into SMPTEState with 0 allocs.
func (h *ShowSyncHub) IngestArtNetTimecode(pkt []byte, nowNS int64) (Timecode, error) {
	var tc Timecode
	if len(pkt) < 19 {
		return tc, ErrBadArtNetTimeCode
	}
	const artNetID = "Art-Net\x00"
	for i := 0; i < len(artNetID); i++ {
		if pkt[i] != artNetID[i] {
			return tc, ErrBadArtNetTimeCode
		}
	}
	if binary.LittleEndian.Uint16(pkt[8:10]) != ArtNetOpTimeCode {
		return tc, ErrBadArtNetTimeCode
	}

	tc.Frames = pkt[14]
	tc.Seconds = pkt[15]
	tc.Minutes = pkt[16]
	tc.Hours = pkt[17]
	switch pkt[18] {
	case 0:
		tc.FPS = 24
	case 1:
		tc.FPS = 25
	case 2:
		tc.FPS = 30
		tc.Drop = true
	case 3:
		tc.FPS = 30
	default:
		return tc, ErrInvalidSMPTEFPS
	}

	if h != nil {
		h.mu.Lock()
		err := h.SMPTE.SetTimecode(tc, SMPTEModeArtNet, nowNS)
		h.mu.Unlock()
		if err != nil {
			return tc, err
		}
	}
	return tc, nil
}

// IngestMTCFullFrame updates SMPTEState from MIDI Time Code Full Frame values (fpsType 0=24, 1=25, 2=29.97DF, 3=30).
func (h *ShowSyncHub) IngestMTCFullFrame(hours, minutes, seconds, frames, fpsType uint8, nowNS int64) (Timecode, error) {
	var tc Timecode
	tc.Hours = hours & 0x1F
	tc.Minutes = minutes & 0x3F
	tc.Seconds = seconds & 0x3F
	tc.Frames = frames & 0x1F
	switch fpsType & 0x03 {
	case 0:
		tc.FPS = 24
	case 1:
		tc.FPS = 25
	case 2:
		tc.FPS = 30
		tc.Drop = true
	case 3:
		tc.FPS = 30
	}
	if h != nil {
		h.mu.Lock()
		err := h.SMPTE.SetTimecode(tc, SMPTEModeMTC, nowNS)
		h.mu.Unlock()
		if err != nil {
			return tc, err
		}
	}
	return tc, nil
}

// ExportUnifiedSnapshot produces a unified, pointer-free snapshot across all 4 sync buses with 0 allocs.
func (h *ShowSyncHub) ExportUnifiedSnapshot(nowNS int64) ShowSyncSnapshot {
	var out ShowSyncSnapshot
	if h == nil {
		return out
	}

	h.mu.Lock()
	pref := h.PreferredSource
	internalBPM := h.InternalBPM
	link := h.AbletonLink
	smpte := h.SMPTE
	h.mu.Unlock()

	pioneer := h.ProDJLink.ExportTelemetrySnapshot()
	denon := h.StageLinQ.ExportSnapshot()

	out.PreferredSource = pref
	out.ProDJLink = pioneer
	out.StageLinQ = denon
	out.AbletonLink = link
	out.SMPTE = smpte
	out.TimestampNS = nowNS

	active := pref
	if active == SyncSourceAuto {
		switch {
		case pioneer.OnlineDeckCount > 0 && pioneer.MasterBPM > 0:
			active = SyncSourceProDJLink
		case denon.MasterDeckID > 0 && denon.MasterBPM > 0:
			active = SyncSourceStageLinQ
		case link.Connected && link.Enabled && link.BPM > 0:
			active = SyncSourceAbletonLink
		case smpte.Locked:
			active = SyncSourceSMPTE
		case pioneer.OnlineDeckCount > 0:
			active = SyncSourceProDJLink
		case denon.DeviceCount > 0:
			active = SyncSourceStageLinQ
		default:
			active = SyncSourceInternal
		}
	}
	out.ActiveSource = active

	switch active {
	case SyncSourceProDJLink:
		out.MasterDeckID = pioneer.MasterPlayerID
		out.OnlineDeckCount = pioneer.OnlineDeckCount
		out.MasterBPM = pioneer.MasterBPM
		out.MasterBeatWithinBar = pioneer.MasterBeatWithinBar
		out.Locked = pioneer.MasterPlayerID != 0 && pioneer.MasterBPM > 0
		for i := 0; i < MaxProDJLinkDecks; i++ {
			d := pioneer.Decks[i]
			out.Decks[i] = DJDeckState{
				Source:            SyncSourceProDJLink,
				PlayerID:          d.PlayerID,
				Online:            d.Online,
				Playing:           (d.StatusFlags&StatusFlagPlaying) != 0 || d.PlayState == PlayStatePlaying || d.PlayState == PlayStateLooping,
				Master:            d.Online && d.PlayerID != 0 && d.PlayerID == pioneer.MasterPlayerID,
				OnAir:             (d.StatusFlags & StatusFlagOnAir) != 0,
				Sync:              (d.StatusFlags & StatusFlagSync) != 0,
				BeatWithinBar:     d.BeatWithinBar,
				TrackID:           d.LoadedTrackID,
				BeatNumber:        d.BeatNumber,
				CueCountdownBeats: d.CueCountdownBeats,
				TitleLen:          d.DeviceNameLen,
				BPM:               d.EffectiveBPM,
				PitchMultiplier:   d.PitchMultiplier,
				BeatIndex:         float64(d.BeatNumber),
				ElapsedMs:         d.ElapsedMs,
				RemainingMs:       d.RemainingMs,
				LastSeenNS:        d.LastSeenNS,
			}
			copy(out.Decks[i].Title[:], d.DeviceName[:])
		}

	case SyncSourceStageLinQ:
		out.MasterDeckID = denon.MasterDeckID
		out.MasterBPM = denon.MasterBPM
		out.MasterBeatPhase = denon.MasterBeatPhase
		out.MasterBeatWithinBar = denon.MasterWithinBar
		out.Locked = denon.MasterDeckID != 0 && denon.MasterBPM > 0
		for i := 0; i < MaxStageLinQDecks; i++ {
			d := denon.Decks[i]
			if d.Online {
				out.OnlineDeckCount++
			}
			out.Decks[i] = DJDeckState{
				Source:          SyncSourceStageLinQ,
				PlayerID:        d.DeckID,
				Online:          d.Online,
				Playing:         d.Playing,
				Master:          d.DeckID == denon.MasterDeckID && d.DeckID != 0,
				OnAir:           d.ChannelFader > 0.05 || d.ExternalMixerVolume > 0.05,
				BeatWithinBar:   d.BeatWithinBar,
				TitleLen:        d.SongNameLen,
				ArtistLen:       d.ArtistNameLen,
				BPM:             d.BPM,
				PitchMultiplier: 1.0,
				BeatIndex:       d.BeatIndex,
				BeatPhase:       d.BeatPhase,
				MixerFader:      d.ChannelFader,
				LastSeenNS:      d.LastUpdateNS,
				Title:           d.SongName,
				Artist:          d.ArtistName,
			}
		}

	case SyncSourceAbletonLink:
		out.MasterBPM = link.BPM
		out.MasterBeatPhase = link.BeatPhase
		q := link.Quantum
		if q <= 0 {
			q = 4.0
		}
		out.MasterBeatWithinBar = uint8(math.Mod(math.Floor(math.Abs(link.Beat)), q)) + 1
		out.Locked = link.Connected && link.Enabled && link.BPM > 0

	case SyncSourceSMPTE:
		out.MasterBPM = internalBPM
		out.Locked = smpte.Locked

	default:
		out.MasterBPM = internalBPM
		out.MasterBeatWithinBar = 1
	}

	return out
}

func finiteClock(v float64) bool {
	return !math.IsNaN(v) && !math.IsInf(v, 0)
}

func smpteNominalRate(fps uint8, drop bool) (float64, bool) {
	switch fps {
	case 24:
		return 24.0, true
	case 25:
		return 25.0, true
	case 30:
		if drop {
			return 29.97, true
		}
		return 30.0, true
	default:
		return 0, false
	}
}

func timecodeToFrames(tc Timecode) uint64 {
	fps := uint64(tc.FPS)
	if fps == 0 {
		fps = 30
	}
	totalSecs := uint64(tc.Hours)*3600 + uint64(tc.Minutes)*60 + uint64(tc.Seconds)
	frames := totalSecs*fps + uint64(tc.Frames)
	if tc.Drop && tc.FPS == 30 {
		totalMins := uint64(tc.Hours)*60 + uint64(tc.Minutes)
		dropped := 2 * (totalMins - totalMins/10)
		if frames >= dropped {
			frames -= dropped
		}
	}
	return frames
}
