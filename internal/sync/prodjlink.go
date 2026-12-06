package sync

import (
	"context"
	"encoding/binary"
	"errors"
	"net"
	stdsync "sync"
	"time"
)

const (
	// ProDJLinkPortKeepAlive is the Pioneer Pro DJ Link UDP discovery/keep-alive port.
	ProDJLinkPortKeepAlive uint16 = 50000
	// ProDJLinkPortBeat is the Pioneer Pro DJ Link UDP beat/tempo broadcast port.
	ProDJLinkPortBeat uint16 = 50001
	// ProDJLinkPortStatus is the Pioneer Pro DJ Link UDP CDJ/DJM status port.
	ProDJLinkPortStatus uint16 = 50002

	// ProDJLinkPacketKeepAlive is the keep-alive packet type on port 50000.
	ProDJLinkPacketKeepAlive uint8 = 0x06
	// ProDJLinkPacketBeat is the beat packet type on port 50001.
	ProDJLinkPacketBeat uint8 = 0x28
	// ProDJLinkPacketStatus is the CDJ status packet type on port 50002.
	ProDJLinkPacketStatus uint8 = 0x0a
	// ProDJLinkPacketMixerOnAir is the DJM mixer channel on-air tally packet type on port 50002.
	ProDJLinkPacketMixerOnAir uint8 = 0x03

	// MaxProDJLinkDecks is the maximum number of CDJ/XDJ players tracked without heap allocation.
	MaxProDJLinkDecks = 6
	// ProDJLinkMixerPlayerID is the standard Pioneer DJM mixer player ID (33).
	ProDJLinkMixerPlayerID uint8 = 33
	// ProDJLinkPitchCenter is the 1.0x (0.0%) pitch center value in Pro DJ Link packets.
	ProDJLinkPitchCenter uint32 = 0x00100000

	proDJLinkMinHeaderLen    = 11
	proDJLinkKeepAliveMinLen = 54
	proDJLinkBeatMinLen      = 96
	proDJLinkStatusMinLen    = 204
	proDJLinkMixerMinLen     = 40
)

// ProDJLinkMagic is the exact 10-byte Pioneer Pro DJ Link packet header ("Qspt1WmJOL").
var ProDJLinkMagic = [10]byte{0x51, 0x73, 0x70, 0x74, 0x31, 0x57, 0x6d, 0x4a, 0x4f, 0x4c}

var (
	ErrPacketTooShort        = errors.New("prodjlink: packet shorter than required header/payload")
	ErrInvalidMagic          = errors.New("prodjlink: invalid Pioneer magic header")
	ErrUnsupportedPort       = errors.New("prodjlink: unsupported UDP port")
	ErrUnsupportedPacketType = errors.New("prodjlink: packet type does not match UDP port")
	ErrInvalidPlayerID       = errors.New("prodjlink: player id out of range")
)

// PlayState represents the CDJ transport state decoded from status packet byte 0x7b.
type PlayState uint8

const (
	PlayStateEmpty PlayState = iota
	PlayStateLoading
	PlayStatePlaying
	PlayStatePaused
	PlayStateCueing
	PlayStateLooping
)

// StatusFlags bitmask bits from Pioneer Pro DJ Link CDJ status packets (offset 0x89).
const (
	StatusFlagBPMMaster uint8 = 1 << 2 // 0x04
	StatusFlagOnAir     uint8 = 1 << 3 // 0x08 (from DJM mixer fader tally)
	StatusFlagSync      uint8 = 1 << 4 // 0x10
	StatusFlagMaster    uint8 = 1 << 5 // 0x20
	StatusFlagPlaying   uint8 = 1 << 6 // 0x40
)

// CDJDeckState holds the complete, pointer-free (noscan) state for one CDJ deck (Player 1..6).
type CDJDeckState struct {
	PlayerID          uint8
	Online            bool
	DeviceNameLen     uint8
	BeatWithinBar     uint8
	PlayState         PlayState
	StatusFlags       uint8
	_                 [2]byte
	DeviceName        [20]byte
	IPv4              [4]byte
	MAC               [6]byte
	_                 [2]byte
	LoadedTrackID     uint32
	BeatNumber        uint32
	TrackBPMX100      uint16
	CueCountdownBeats uint16
	PitchRaw          uint32
	NextBeatMs        uint32
	NextBarMs         uint32
	ElapsedMs         uint32
	RemainingMs       uint32
	TrackBPM          float64
	PitchMultiplier   float64
	EffectiveBPM      float64
	LastSeenNS        int64
	LastBeatNS        int64
	LastStatusNS      int64
}

// DJMMixerState holds the pointer-free (noscan) state of a Pioneer DJM mixer (Player 33).
type DJMMixerState struct {
	PlayerID      uint8
	Online        bool
	DeviceNameLen uint8
	ChannelOnAir  [MaxProDJLinkDecks]bool
	_             [3]byte
	DeviceName    [20]byte
	IPv4          [4]byte
	MAC           [6]byte
	_             [2]byte
	LastSeenNS    int64
}

// ProDJLinkEvent summarizes one ingested UDP packet without heap allocations (noscan).
type ProDJLinkEvent struct {
	Port              uint16
	PacketType        uint8
	PlayerID          uint8
	BeatWithinBar     uint8
	PlayState         PlayState
	StatusFlags       uint8
	MasterChanged     bool
	_                 uint8
	BeatNumber        uint32
	CueCountdownBeats uint16
	_                 [2]byte
	EffectiveBPM      float64
}

// ProDJLinkSnapshot is a value-type telemetry snapshot exported for UI/GPU consumption (noscan).
type ProDJLinkSnapshot struct {
	Decks                   [MaxProDJLinkDecks]CDJDeckState
	Mixer                   DJMMixerState
	MasterPlayerID          uint8
	OnlineDeckCount         uint8
	MasterBeatWithinBar     uint8
	MasterOnAir             bool
	MasterPlayState         PlayState
	_                       [3]byte
	MasterBeatNumber        uint32
	MasterCueCountdownBeats uint16
	_                       [2]byte
	MasterBPM               float64
	MasterElapsedMs         uint32
	MasterRemainingMs       uint32
	PacketsIngested         uint64
	TimestampNS             int64
}

// ProDJLinkEngine is a fixed-size, pointer-free (noscan) 6-deck Pioneer Pro DJ Link state machine.
type ProDJLinkEngine struct {
	mu              stdsync.Mutex
	Decks           [MaxProDJLinkDecks]CDJDeckState
	Mixer           DJMMixerState
	MasterPlayerID  uint8
	PacketsIngested uint64
	LastPacketNS    int64
}

// Reset clears all deck, mixer, and master arbitration state without allocating.
func (e *ProDJLinkEngine) Reset() {
	if e == nil {
		return
	}
	e.mu.Lock()
	e.Decks = [MaxProDJLinkDecks]CDJDeckState{}
	e.Mixer = DJMMixerState{}
	e.MasterPlayerID = 0
	e.PacketsIngested = 0
	e.LastPacketNS = 0
	e.mu.Unlock()
}

// IngestPacket parses a raw Pro DJ Link UDP datagram for port 50000/50001/50002 with 0 B/op, 0 allocs/op.
func (e *ProDJLinkEngine) IngestPacket(port uint16, pkt []byte, nowNS int64) (ProDJLinkEvent, error) {
	var ev ProDJLinkEvent
	if e == nil {
		return ev, ErrInvalidPlayerID
	}
	if len(pkt) < proDJLinkMinHeaderLen {
		return ev, ErrPacketTooShort
	}
	if !hasMagicHeader(pkt) {
		return ev, ErrInvalidMagic
	}

	pktType := pkt[10]
	ev.Port = port
	ev.PacketType = pktType

	switch port {
	case ProDJLinkPortKeepAlive:
		if pktType != ProDJLinkPacketKeepAlive {
			return ev, ErrUnsupportedPacketType
		}
		if len(pkt) < proDJLinkKeepAliveMinLen {
			return ev, ErrPacketTooShort
		}
		playerID := pkt[0x24]
		if !isValidPlayerOrMixer(playerID) {
			return ev, ErrInvalidPlayerID
		}

		e.mu.Lock()
		if playerID == ProDJLinkMixerPlayerID {
			e.Mixer.PlayerID = playerID
			e.Mixer.Online = true
			e.Mixer.DeviceNameLen = copyFixedName(&e.Mixer.DeviceName, pkt[0x0c:0x20])
			copy(e.Mixer.MAC[:], pkt[0x26:0x2c])
			copy(e.Mixer.IPv4[:], pkt[0x2c:0x30])
			e.Mixer.LastSeenNS = nowNS
		} else {
			d := &e.Decks[playerID-1]
			d.PlayerID = playerID
			d.Online = true
			d.DeviceNameLen = copyFixedName(&d.DeviceName, pkt[0x0c:0x20])
			copy(d.MAC[:], pkt[0x26:0x2c])
			copy(d.IPv4[:], pkt[0x2c:0x30])
			d.LastSeenNS = nowNS
		}
		e.PacketsIngested++
		e.LastPacketNS = nowNS
		prevMaster := e.MasterPlayerID
		e.arbitrateMasterLocked()
		ev.MasterChanged = e.MasterPlayerID != prevMaster
		e.mu.Unlock()

		ev.PlayerID = playerID
		return ev, nil

	case ProDJLinkPortBeat:
		if pktType != ProDJLinkPacketBeat {
			return ev, ErrUnsupportedPacketType
		}
		if len(pkt) < proDJLinkBeatMinLen {
			return ev, ErrPacketTooShort
		}
		playerID := pkt[0x21]
		if !isValidCDJID(playerID) {
			return ev, ErrInvalidPlayerID
		}

		nextBeatMs := binary.BigEndian.Uint32(pkt[0x24:0x28])
		nextBarMs := binary.BigEndian.Uint32(pkt[0x2c:0x30])
		pitchRaw := binary.BigEndian.Uint32(pkt[0x54:0x58])
		rawBPMX100 := binary.BigEndian.Uint16(pkt[0x5a:0x5c])
		beatWithinBar := clampBeatWithinBar(pkt[0x5c])
		trackBPM, pitchMult, effBPM := computeTempo(rawBPMX100, pitchRaw)

		e.mu.Lock()
		d := &e.Decks[playerID-1]
		d.PlayerID = playerID
		d.Online = true
		d.DeviceNameLen = copyFixedName(&d.DeviceName, pkt[0x0b:0x1f])
		d.NextBeatMs = nextBeatMs
		d.NextBarMs = nextBarMs
		if pitchRaw != 0 {
			d.PitchRaw = pitchRaw
			d.PitchMultiplier = pitchMult
		} else if d.PitchRaw == 0 {
			d.PitchRaw = ProDJLinkPitchCenter
			d.PitchMultiplier = 1.0
		}
		if rawBPMX100 != 0 && rawBPMX100 != 0xFFFF {
			d.TrackBPMX100 = rawBPMX100
			d.TrackBPM = trackBPM
			d.EffectiveBPM = d.TrackBPM * d.PitchMultiplier
		} else if effBPM > 0 {
			d.EffectiveBPM = effBPM
		}
		d.BeatWithinBar = beatWithinBar
		d.LastBeatNS = nowNS
		d.LastSeenNS = nowNS
		if d.PlayState == PlayStateEmpty && d.EffectiveBPM > 0 {
			d.PlayState = PlayStatePlaying
		}

		e.PacketsIngested++
		e.LastPacketNS = nowNS
		prevMaster := e.MasterPlayerID
		e.arbitrateMasterLocked()
		ev.MasterChanged = e.MasterPlayerID != prevMaster
		ev.PlayerID = playerID
		ev.BeatWithinBar = beatWithinBar
		ev.PlayState = d.PlayState
		ev.StatusFlags = d.StatusFlags
		ev.BeatNumber = d.BeatNumber
		ev.CueCountdownBeats = d.CueCountdownBeats
		ev.EffectiveBPM = d.EffectiveBPM
		e.mu.Unlock()
		return ev, nil

	case ProDJLinkPortStatus:
		switch pktType {
		case ProDJLinkPacketStatus:
			if len(pkt) < proDJLinkStatusMinLen {
				return ev, ErrPacketTooShort
			}
			playerID := pkt[0x21]
			if !isValidCDJID(playerID) {
				return ev, ErrInvalidPlayerID
			}

			trackID := binary.BigEndian.Uint32(pkt[0x2c:0x30])
			playState := decodePlayState(pkt[0x7b])
			flags := pkt[0x89]
			pitchRaw := binary.BigEndian.Uint32(pkt[0x8c:0x90])
			rawBPMX100 := binary.BigEndian.Uint16(pkt[0x92:0x94])
			beatNum := binary.BigEndian.Uint32(pkt[0xa0:0xa4])
			rawCueBeats := binary.BigEndian.Uint16(pkt[0xa4:0xa6])
			beatWithinBar := clampBeatWithinBar(pkt[0xa6])

			trackBPM, pitchMult, effBPM := computeTempo(rawBPMX100, pitchRaw)

			var elapsedMs, remainingMs uint32
			if len(pkt) >= 0xb8 {
				elapsedMs = binary.BigEndian.Uint32(pkt[0xb0:0xb4])
				remainingMs = binary.BigEndian.Uint32(pkt[0xb4:0xb8])
			}
			if elapsedMs == 0 && beatNum > 0 && beatNum != 0xFFFFFFFF && effBPM > 0 {
				elapsedMs = uint32(float64(beatNum) * 60000.0 / effBPM)
			}
			cueCountdown := resolveCueCountdown(rawCueBeats, beatNum)

			e.mu.Lock()
			d := &e.Decks[playerID-1]
			d.PlayerID = playerID
			d.Online = true
			d.DeviceNameLen = copyFixedName(&d.DeviceName, pkt[0x0b:0x1f])
			d.LoadedTrackID = trackID
			d.PlayState = playState
			d.StatusFlags = flags
			if e.Mixer.Online && e.Mixer.ChannelOnAir[playerID-1] {
				d.StatusFlags |= StatusFlagOnAir
			}
			if pitchRaw != 0 {
				d.PitchRaw = pitchRaw
				d.PitchMultiplier = pitchMult
			}
			if rawBPMX100 != 0 && rawBPMX100 != 0xFFFF {
				d.TrackBPMX100 = rawBPMX100
				d.TrackBPM = trackBPM
				d.EffectiveBPM = effBPM
			}
			d.BeatNumber = beatNum
			d.BeatWithinBar = beatWithinBar
			d.CueCountdownBeats = cueCountdown
			d.ElapsedMs = elapsedMs
			d.RemainingMs = remainingMs
			d.LastStatusNS = nowNS
			d.LastSeenNS = nowNS

			// If this deck explicitly asserts Master, demote stale Master bits on sibling decks.
			if flags&StatusFlagMaster != 0 {
				for i := 0; i < MaxProDJLinkDecks; i++ {
					if uint8(i+1) != playerID {
						e.Decks[i].StatusFlags &^= StatusFlagMaster
					}
				}
			}

			e.PacketsIngested++
			e.LastPacketNS = nowNS
			prevMaster := e.MasterPlayerID
			e.arbitrateMasterLocked()
			ev.MasterChanged = e.MasterPlayerID != prevMaster
			ev.PlayerID = playerID
			ev.BeatWithinBar = beatWithinBar
			ev.PlayState = playState
			ev.StatusFlags = d.StatusFlags
			ev.BeatNumber = beatNum
			ev.CueCountdownBeats = cueCountdown
			ev.EffectiveBPM = d.EffectiveBPM
			e.mu.Unlock()
			return ev, nil

		case ProDJLinkPacketMixerOnAir:
			if len(pkt) < proDJLinkMixerMinLen {
				return ev, ErrPacketTooShort
			}
			playerID := pkt[0x21]
			if playerID != ProDJLinkMixerPlayerID {
				return ev, ErrInvalidPlayerID
			}

			e.mu.Lock()
			e.Mixer.PlayerID = playerID
			e.Mixer.Online = true
			e.Mixer.DeviceNameLen = copyFixedName(&e.Mixer.DeviceName, pkt[0x0b:0x1f])
			e.Mixer.LastSeenNS = nowNS
			for i := 0; i < 4; i++ {
				onAir := pkt[0x24+i] != 0
				e.Mixer.ChannelOnAir[i] = onAir
				if onAir {
					e.Decks[i].StatusFlags |= StatusFlagOnAir
				} else {
					e.Decks[i].StatusFlags &^= StatusFlagOnAir
				}
			}
			if len(pkt) >= 0x2c {
				for i := 4; i < MaxProDJLinkDecks; i++ {
					onAir := pkt[0x26+i] != 0
					e.Mixer.ChannelOnAir[i] = onAir
					if onAir {
						e.Decks[i].StatusFlags |= StatusFlagOnAir
					} else {
						e.Decks[i].StatusFlags &^= StatusFlagOnAir
					}
				}
			}
			e.PacketsIngested++
			e.LastPacketNS = nowNS
			prevMaster := e.MasterPlayerID
			e.arbitrateMasterLocked()
			ev.MasterChanged = e.MasterPlayerID != prevMaster
			ev.PlayerID = playerID
			e.mu.Unlock()
			return ev, nil

		default:
			return ev, ErrUnsupportedPacketType
		}

	default:
		return ev, ErrUnsupportedPort
	}
}

// ActiveMasterDeck returns the current Tempo Master / On-Air CDJ deck driving visual BPM & beat phase.
func (e *ProDJLinkEngine) ActiveMasterDeck() (CDJDeckState, bool) {
	if e == nil {
		return CDJDeckState{}, false
	}
	e.mu.Lock()
	defer e.mu.Unlock()

	if e.MasterPlayerID >= 1 && e.MasterPlayerID <= MaxProDJLinkDecks {
		d := e.Decks[e.MasterPlayerID-1]
		if d.Online {
			return d, true
		}
	}
	return CDJDeckState{}, false
}

// ExportTelemetrySnapshot exports a value-type snapshot of all 6 decks, DJM mixer, and master state with 0 allocs.
func (e *ProDJLinkEngine) ExportTelemetrySnapshot() ProDJLinkSnapshot {
	var snap ProDJLinkSnapshot
	if e == nil {
		return snap
	}
	e.mu.Lock()
	snap.Decks = e.Decks
	snap.Mixer = e.Mixer
	snap.MasterPlayerID = e.MasterPlayerID
	snap.PacketsIngested = e.PacketsIngested
	snap.TimestampNS = e.LastPacketNS

	for i := 0; i < MaxProDJLinkDecks; i++ {
		if e.Decks[i].Online {
			snap.OnlineDeckCount++
		}
	}
	if snap.MasterPlayerID >= 1 && snap.MasterPlayerID <= MaxProDJLinkDecks {
		m := e.Decks[snap.MasterPlayerID-1]
		snap.MasterBeatWithinBar = m.BeatWithinBar
		snap.MasterOnAir = (m.StatusFlags & StatusFlagOnAir) != 0
		snap.MasterPlayState = m.PlayState
		snap.MasterBeatNumber = m.BeatNumber
		snap.MasterCueCountdownBeats = m.CueCountdownBeats
		snap.MasterBPM = m.EffectiveBPM
		snap.MasterElapsedMs = m.ElapsedMs
		snap.MasterRemainingMs = m.RemainingMs
	}
	e.mu.Unlock()
	return snap
}

// StartUDPListeners opens UDP listeners on ports 50000, 50001, and 50002 bound to ifaceIP
// and feeds incoming packets into IngestPacket until ctx is canceled.
func (e *ProDJLinkEngine) StartUDPListeners(ctx context.Context, ifaceIP string) error {
	return e.StartUDPListenersOnPorts(ctx, ifaceIP, ProDJLinkPortKeepAlive, ProDJLinkPortBeat, ProDJLinkPortStatus)
}

// StartUDPListenersOnPorts opens UDP listeners on explicit ports (useful for loopback integration tests)
// and processes datagrams with zero per-packet heap allocation until ctx is canceled.
func (e *ProDJLinkEngine) StartUDPListenersOnPorts(ctx context.Context, ifaceIP string, portKeepAlive, portBeat, portStatus uint16) error {
	if e == nil {
		return ErrInvalidPlayerID
	}
	ip := net.ParseIP(ifaceIP)
	if ifaceIP == "" {
		ip = net.IPv4zero
	} else if ip == nil {
		return &net.AddrError{Err: "invalid IP address", Addr: ifaceIP}
	}

	ports := [3]uint16{portKeepAlive, portBeat, portStatus}
	var conns [3]*net.UDPConn
	for i, p := range ports {
		c, err := net.ListenUDP("udp4", &net.UDPAddr{IP: ip, Port: int(p)})
		if err != nil {
			for j := 0; j < i; j++ {
				_ = conns[j].Close()
			}
			return err
		}
		conns[i] = c
	}

	// Map bound local ports back to logical Pro DJ Link ports so IngestPacket routes properly.
	logicalPorts := [3]uint16{ProDJLinkPortKeepAlive, ProDJLinkPortBeat, ProDJLinkPortStatus}

	var wg stdsync.WaitGroup
	wg.Add(3)
	for i := 0; i < 3; i++ {
		conn := conns[i]
		logicalPort := logicalPorts[i]
		go func() {
			defer wg.Done()
			var buf [1024]byte
			for {
				n, _, err := conn.ReadFromUDP(buf[:])
				if err != nil {
					return
				}
				_, _ = e.IngestPacket(logicalPort, buf[:n], time.Now().UnixNano())
			}
		}()
	}

	<-ctx.Done()
	for i := 0; i < 3; i++ {
		_ = conns[i].Close()
	}
	wg.Wait()
	return nil
}

func (e *ProDJLinkEngine) arbitrateMasterLocked() {
	var bestID uint8
	bestScore := -1
	var bestSeen int64

	for i := 0; i < MaxProDJLinkDecks; i++ {
		d := &e.Decks[i]
		if !d.Online {
			continue
		}
		score := 0
		if d.StatusFlags&StatusFlagMaster != 0 {
			score += 1000
		}
		if d.StatusFlags&StatusFlagBPMMaster != 0 {
			score += 200
		}
		if d.StatusFlags&StatusFlagOnAir != 0 {
			score += 100
		}
		if d.StatusFlags&StatusFlagPlaying != 0 || d.PlayState == PlayStatePlaying || d.PlayState == PlayStateLooping {
			score += 50
		}
		if d.EffectiveBPM > 0 {
			score += 10
		}

		if score > bestScore || (score == bestScore && d.LastSeenNS > bestSeen) {
			bestScore = score
			bestSeen = d.LastSeenNS
			bestID = d.PlayerID
		}
	}
	e.MasterPlayerID = bestID
}

func hasMagicHeader(pkt []byte) bool {
	for i := 0; i < len(ProDJLinkMagic); i++ {
		if pkt[i] != ProDJLinkMagic[i] {
			return false
		}
	}
	return true
}

func isValidCDJID(id uint8) bool {
	return id >= 1 && id <= MaxProDJLinkDecks
}

func isValidPlayerOrMixer(id uint8) bool {
	return isValidCDJID(id) || id == ProDJLinkMixerPlayerID
}

func copyFixedName(dst *[20]byte, src []byte) uint8 {
	*dst = [20]byte{}
	var n uint8
	for i := 0; i < len(dst) && i < len(src); i++ {
		b := src[i]
		if b == 0 {
			break
		}
		dst[i] = b
		n++
	}
	return n
}

func computeTempo(rawBPMX100 uint16, pitchRaw uint32) (trackBPM, pitchMult, effBPM float64) {
	if rawBPMX100 != 0 && rawBPMX100 != 0xFFFF {
		trackBPM = float64(rawBPMX100) * 0.01
	}
	if pitchRaw != 0 {
		pitchMult = float64(pitchRaw) / float64(ProDJLinkPitchCenter)
	} else {
		pitchMult = 1.0
	}
	if trackBPM > 0 {
		effBPM = trackBPM * pitchMult
	}
	return trackBPM, pitchMult, effBPM
}

func clampBeatWithinBar(b uint8) uint8 {
	if b < 1 || b > 4 {
		return 1
	}
	return b
}

func decodePlayState(b uint8) PlayState {
	switch b {
	case 0x00:
		return PlayStateEmpty
	case 0x02:
		return PlayStateLoading
	case 0x03, 0x07, 0x08, 0x09:
		return PlayStatePlaying
	case 0x04:
		return PlayStateLooping
	case 0x05, 0x0e:
		return PlayStatePaused
	case 0x06:
		return PlayStateCueing
	default:
		return PlayStateEmpty
	}
}

func resolveCueCountdown(rawCueBeats uint16, beatNum uint32) uint16 {
	// Pro DJ Link uses 0x01ff or 0xffff when no cue countdown is reported by the CDJ.
	if rawCueBeats != 0 && rawCueBeats != 0xFFFF && rawCueBeats != 0x01FF {
		return rawCueBeats
	}
	if beatNum != 0 && beatNum != 0xFFFFFFFF {
		// Compute beats remaining to the next 16-beat (4-bar) phrase drop boundary.
		rem := 16 - (beatNum % 16)
		if rem == 0 {
			rem = 16
		}
		return uint16(rem)
	}
	return 0
}

// EncodeKeepAlivePacket writes a valid 54-byte Pro DJ Link Keep-Alive packet (port 50000, type 0x06) into dst with 0 allocs.
func EncodeKeepAlivePacket(dst []byte, playerID uint8, deviceName string, ip [4]byte, mac [6]byte) (int, error) {
	if len(dst) < proDJLinkKeepAliveMinLen {
		return 0, ErrPacketTooShort
	}
	if !isValidPlayerOrMixer(playerID) {
		return 0, ErrInvalidPlayerID
	}
	clear(dst[:proDJLinkKeepAliveMinLen])
	copy(dst[0:10], ProDJLinkMagic[:])
	dst[0x0a] = ProDJLinkPacketKeepAlive
	dst[0x0b] = 0x00
	copyDeviceString(dst[0x0c:0x20], deviceName)
	dst[0x20] = 0x01
	if playerID == ProDJLinkMixerPlayerID {
		dst[0x21] = 0x03
	} else {
		dst[0x21] = 0x01
	}
	binary.BigEndian.PutUint16(dst[0x22:0x24], proDJLinkKeepAliveMinLen)
	dst[0x24] = playerID
	copy(dst[0x26:0x2c], mac[:])
	copy(dst[0x2c:0x30], ip[:])
	dst[0x34] = 0x01
	return proDJLinkKeepAliveMinLen, nil
}

// EncodeBeatPacket writes a valid 96-byte Pro DJ Link Beat packet (port 50001, type 0x28) into dst with 0 allocs.
func EncodeBeatPacket(dst []byte, playerID uint8, deviceName string, trackBPMX100 uint16, pitchRaw uint32, beatWithinBar uint8, nextBeatMs, nextBarMs uint32) (int, error) {
	if len(dst) < proDJLinkBeatMinLen {
		return 0, ErrPacketTooShort
	}
	if !isValidCDJID(playerID) {
		return 0, ErrInvalidPlayerID
	}
	if pitchRaw == 0 {
		pitchRaw = ProDJLinkPitchCenter
	}
	clear(dst[:proDJLinkBeatMinLen])
	copy(dst[0:10], ProDJLinkMagic[:])
	dst[0x0a] = ProDJLinkPacketBeat
	copyDeviceString(dst[0x0b:0x1f], deviceName)
	dst[0x1f] = 0x01
	dst[0x21] = playerID
	binary.BigEndian.PutUint16(dst[0x22:0x24], 0x003c)
	binary.BigEndian.PutUint32(dst[0x24:0x28], nextBeatMs)
	binary.BigEndian.PutUint32(dst[0x28:0x2c], nextBeatMs*2)
	binary.BigEndian.PutUint32(dst[0x2c:0x30], nextBarMs)
	binary.BigEndian.PutUint32(dst[0x54:0x58], pitchRaw)
	binary.BigEndian.PutUint16(dst[0x5a:0x5c], trackBPMX100)
	dst[0x5c] = clampBeatWithinBar(beatWithinBar)
	dst[0x5f] = playerID
	return proDJLinkBeatMinLen, nil
}

// EncodeStatusPacket writes a valid 204-byte Pro DJ Link CDJ Status packet (port 50002, type 0x0a) into dst with 0 allocs.
func EncodeStatusPacket(dst []byte, playerID uint8, deviceName string, playState PlayState, statusFlags uint8, trackID, beatNum uint32, trackBPMX100 uint16, pitchRaw uint32, beatWithinBar uint8, cueCountdownBeats uint16, elapsedMs, remainingMs uint32) (int, error) {
	if len(dst) < proDJLinkStatusMinLen {
		return 0, ErrPacketTooShort
	}
	if !isValidCDJID(playerID) {
		return 0, ErrInvalidPlayerID
	}
	if pitchRaw == 0 {
		pitchRaw = ProDJLinkPitchCenter
	}
	clear(dst[:proDJLinkStatusMinLen])
	copy(dst[0:10], ProDJLinkMagic[:])
	dst[0x0a] = ProDJLinkPacketStatus
	copyDeviceString(dst[0x0b:0x1f], deviceName)
	dst[0x1f] = 0x01
	dst[0x20] = 0x03
	dst[0x21] = playerID
	binary.BigEndian.PutUint16(dst[0x22:0x24], 0x00a8)
	dst[0x24] = playerID
	binary.BigEndian.PutUint32(dst[0x2c:0x30], trackID)
	dst[0x7b] = encodePlayState(playState)
	dst[0x89] = statusFlags
	binary.BigEndian.PutUint32(dst[0x8c:0x90], pitchRaw)
	binary.BigEndian.PutUint16(dst[0x92:0x94], trackBPMX100)
	binary.BigEndian.PutUint32(dst[0xa0:0xa4], beatNum)
	binary.BigEndian.PutUint16(dst[0xa4:0xa6], cueCountdownBeats)
	dst[0xa6] = clampBeatWithinBar(beatWithinBar)
	binary.BigEndian.PutUint32(dst[0xb0:0xb4], elapsedMs)
	binary.BigEndian.PutUint32(dst[0xb4:0xb8], remainingMs)
	return proDJLinkStatusMinLen, nil
}

func encodePlayState(ps PlayState) uint8 {
	switch ps {
	case PlayStateEmpty:
		return 0x00
	case PlayStateLoading:
		return 0x02
	case PlayStatePlaying:
		return 0x03
	case PlayStateLooping:
		return 0x04
	case PlayStatePaused:
		return 0x05
	case PlayStateCueing:
		return 0x06
	default:
		return 0x00
	}
}

func copyDeviceString(dst []byte, s string) {
	for i := 0; i < len(dst) && i < len(s); i++ {
		dst[i] = s[i]
	}
}
