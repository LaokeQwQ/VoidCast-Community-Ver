package sync

import (
	"encoding/binary"
	"errors"
	"math"
	"strconv"
	stdsync "sync"
	"unicode/utf16"
	"unicode/utf8"
)

const (
	// StageLinQDiscoveryPort is the official Denon DJ Engine OS StageLinQ UDP discovery port.
	StageLinQDiscoveryPort uint16 = 51337

	// MaxStageLinQDecks is the number of Engine OS decks (Deck1..Deck4).
	MaxStageLinQDecks = 4
	// MaxStageLinQDevices bounds discovered StageLinQ peers without heap allocation.
	MaxStageLinQDevices = 8
	// StageLinQTextMaxLen bounds song/artist/device strings inline (noscan).
	StageLinQTextMaxLen = 64
)

var (
	// StageLinQMagicDiscovery is the 4-byte UDP discovery header ("airD").
	StageLinQMagicDiscovery = [4]byte{'a', 'i', 'r', 'D'}
	// StageLinQMagicStateMap is the 4-byte StateMap frame header ("smaa").
	StageLinQMagicStateMap = [4]byte{'s', 'm', 'a', 'a'}
	// StageLinQMagicBeatInfo is the 4-byte BeatInfo frame header ("beat").
	StageLinQMagicBeatInfo = [4]byte{'b', 'e', 'a', 't'}

	ErrStageLinQShortPacket = errors.New("stagelinq: packet shorter than required frame")
	ErrStageLinQBadMagic    = errors.New("stagelinq: invalid frame magic")
	ErrStageLinQBadString   = errors.New("stagelinq: malformed UTF-16BE string")
	ErrStageLinQBadDeck     = errors.New("stagelinq: invalid deck index")
	ErrStageLinQBadBeat     = errors.New("stagelinq: invalid beat record or count")
)

// StageLinQDevice describes a discovered StageLinQ peer from UDP 51337 (noscan).
type StageLinQDevice struct {
	Active         bool
	SourceLen      uint8
	ActionLen      uint8
	SoftwareLen    uint8
	VersionLen     uint8
	_              [3]byte
	Token          [16]byte
	Source         [32]byte
	Action         [32]byte
	Software       [32]byte
	Version        [16]byte
	ServicePort    uint16
	_              [6]byte
	LastSeenNS     int64
}

// StageLinQDeckState holds pointer-free (noscan) Engine OS telemetry for one deck (1..4).
type StageLinQDeckState struct {
	DeckID              uint8
	Online              bool
	Playing             bool
	BeatWithinBar       uint8
	SongNameLen         uint8
	ArtistNameLen       uint8
	_                   [2]byte
	BPM                 float64
	ExternalMixerVolume float64
	ChannelFader        float64
	BeatIndex           float64
	TotalBeats          float64
	BeatPhase           float64
	SongName            [StageLinQTextMaxLen]byte
	ArtistName          [StageLinQTextMaxLen]byte
	LastUpdateNS        int64
}

// StageLinQStateEvent summarizes a parsed StateMap update (noscan).
type StageLinQStateEvent struct {
	DeckID      uint8
	IsMixer     bool
	Playing     bool
	Value       float64
	LastSeenNS  int64
}

// StageLinQBeatEvent summarizes a parsed BeatInfo update (noscan).
type StageLinQBeatEvent struct {
	Clock         uint64
	PlayerCount   uint8
	MasterDeckID  uint8
	BeatWithinBar uint8
	_             [5]byte
	MasterBPM     float64
	MasterPhase   float64
}

// StageLinQSnapshot is a value-type snapshot of all 4 Engine OS decks & mixer faders (noscan).
type StageLinQSnapshot struct {
	Decks           [MaxStageLinQDecks]StageLinQDeckState
	MixerFaders     [MaxStageLinQDecks]float64
	Devices         [MaxStageLinQDevices]StageLinQDevice
	DeviceCount     uint8
	MasterDeckID    uint8
	MasterWithinBar uint8
	_               [5]byte
	MasterBPM       float64
	MasterBeatPhase float64
	PacketsIngested uint64
	LastUpdateNS    int64
}

// StageLinQEngine parses UDP 51337 discovery, StateMap (`smaa`), and BeatInfo (`beat`) frames with 0 allocs (noscan).
type StageLinQEngine struct {
	mu              stdsync.Mutex
	Decks           [MaxStageLinQDecks]StageLinQDeckState
	MixerFaders     [MaxStageLinQDecks]float64
	Devices         [MaxStageLinQDevices]StageLinQDevice
	PacketsIngested uint64
	LastUpdateNS    int64
}

// Reset clears all StageLinQ state without allocating.
func (e *StageLinQEngine) Reset() {
	if e == nil {
		return
	}
	e.mu.Lock()
	e.Decks = [MaxStageLinQDecks]StageLinQDeckState{}
	e.MixerFaders = [MaxStageLinQDecks]float64{}
	e.Devices = [MaxStageLinQDevices]StageLinQDevice{}
	e.PacketsIngested = 0
	e.LastUpdateNS = 0
	e.mu.Unlock()
}

// IngestDiscovery parses an official UDP 51337 `airD` discovery frame with 0 B/op, 0 allocs/op.
func (e *StageLinQEngine) IngestDiscovery(pkt []byte, nowNS int64) (StageLinQDevice, error) {
	var dev StageLinQDevice
	if e == nil {
		return dev, ErrStageLinQBadDeck
	}
	if len(pkt) < 20+16+2 {
		return dev, ErrStageLinQShortPacket
	}
	if pkt[0] != StageLinQMagicDiscovery[0] || pkt[1] != StageLinQMagicDiscovery[1] ||
		pkt[2] != StageLinQMagicDiscovery[2] || pkt[3] != StageLinQMagicDiscovery[3] {
		return dev, ErrStageLinQBadMagic
	}

	copy(dev.Token[:], pkt[4:20])
	pos := 20

	var err error
	dev.SourceLen, pos, err = decodeUTF16BEString(pkt, pos, dev.Source[:])
	if err != nil {
		return dev, err
	}
	dev.ActionLen, pos, err = decodeUTF16BEString(pkt, pos, dev.Action[:])
	if err != nil {
		return dev, err
	}
	dev.SoftwareLen, pos, err = decodeUTF16BEString(pkt, pos, dev.Software[:])
	if err != nil {
		return dev, err
	}
	dev.VersionLen, pos, err = decodeUTF16BEString(pkt, pos, dev.Version[:])
	if err != nil {
		return dev, err
	}
	if pos+2 > len(pkt) {
		return dev, ErrStageLinQShortPacket
	}
	dev.ServicePort = binary.BigEndian.Uint16(pkt[pos : pos+2])
	dev.Active = true
	dev.LastSeenNS = nowNS

	isExit := bytesEqualASCII(dev.Action[:dev.ActionLen], "DISCOVERER_EXIT_")

	e.mu.Lock()
	slot := -1
	freeSlot := -1
	for i := 0; i < MaxStageLinQDevices; i++ {
		if e.Devices[i].Active {
			if e.Devices[i].Token == dev.Token {
				slot = i
				break
			}
		} else if freeSlot < 0 {
			freeSlot = i
		}
	}
	if slot < 0 {
		slot = freeSlot
	}
	if slot >= 0 {
		if isExit {
			e.Devices[slot] = StageLinQDevice{}
			dev.Active = false
		} else {
			e.Devices[slot] = dev
		}
	}
	e.PacketsIngested++
	e.LastUpdateNS = nowNS
	e.mu.Unlock()

	return dev, nil
}

// IngestStateMap parses a StageLinQ `smaa` key-value frame with 0 B/op, 0 allocs/op.
func (e *StageLinQEngine) IngestStateMap(pkt []byte, nowNS int64) (StageLinQStateEvent, error) {
	var ev StageLinQStateEvent
	if e == nil {
		return ev, ErrStageLinQBadDeck
	}
	if len(pkt) < 16 {
		return ev, ErrStageLinQShortPacket
	}
	if pkt[0] != StageLinQMagicStateMap[0] || pkt[1] != StageLinQMagicStateMap[1] ||
		pkt[2] != StageLinQMagicStateMap[2] || pkt[3] != StageLinQMagicStateMap[3] {
		return ev, ErrStageLinQBadMagic
	}

	var keyBuf [96]byte
	keyLen, pos, err := decodeUTF16BEString(pkt, 8, keyBuf[:])
	if err != nil {
		return ev, err
	}
	var valBuf [192]byte
	valLen, _, err := decodeUTF16BEString(pkt, pos, valBuf[:])
	if err != nil {
		return ev, err
	}

	key := keyBuf[:keyLen]
	val := valBuf[:valLen]
	ev.LastSeenNS = nowNS

	// Fast zero-alloc prefix match for:
	// - /Engine/Deck1..4/{Play,CurrentBPM,ExternalMixerVolume,Track/SongName,Track/ArtistName}
	// - /Mixer/CH1..4faderPosition
	if deckIdx, prop, ok := parseDeckStateKey(key); ok {
		ev.DeckID = deckIdx + 1

		e.mu.Lock()
		d := &e.Decks[deckIdx]
		d.DeckID = deckIdx + 1
		d.Online = true
		d.LastUpdateNS = nowNS

		switch {
		case bytesEqualASCII(prop, "Play"):
			b, ok := parseStateJSONBool(val)
			if ok {
				d.Playing = b
				ev.Playing = b
			}
		case bytesEqualASCII(prop, "CurrentBPM"):
			f, ok := parseStateJSONFloat(val)
			if ok {
				d.BPM = f
				ev.Value = f
			}
		case bytesEqualASCII(prop, "ExternalMixerVolume"):
			f, ok := parseStateJSONFloat(val)
			if ok {
				d.ExternalMixerVolume = f
				ev.Value = f
			}
		case bytesEqualASCII(prop, "Track/SongName"):
			d.SongNameLen = parseStateJSONString(val, &d.SongName)
		case bytesEqualASCII(prop, "Track/ArtistName"):
			d.ArtistNameLen = parseStateJSONString(val, &d.ArtistName)
		}
		e.PacketsIngested++
		e.LastUpdateNS = nowNS
		e.mu.Unlock()
		return ev, nil
	}

	if chIdx, ok := parseMixerFaderKey(key); ok {
		ev.DeckID = chIdx + 1
		ev.IsMixer = true
		f, hasNum := parseStateJSONFloat(val)

		e.mu.Lock()
		if hasNum {
			e.MixerFaders[chIdx] = f
			e.Decks[chIdx].ChannelFader = f
			ev.Value = f
		}
		e.PacketsIngested++
		e.LastUpdateNS = nowNS
		e.mu.Unlock()
		return ev, nil
	}

	e.mu.Lock()
	e.PacketsIngested++
	e.LastUpdateNS = nowNS
	e.mu.Unlock()
	return ev, nil
}

// IngestBeatInfo parses a StageLinQ `beat` frame containing deck BPM, beat index, total beats, and phase with 0 allocs.
func (e *StageLinQEngine) IngestBeatInfo(pkt []byte, nowNS int64) (StageLinQBeatEvent, error) {
	var ev StageLinQBeatEvent
	if e == nil {
		return ev, ErrStageLinQBadDeck
	}
	if len(pkt) < 13 {
		return ev, ErrStageLinQShortPacket
	}
	if pkt[0] != StageLinQMagicBeatInfo[0] || pkt[1] != StageLinQMagicBeatInfo[1] ||
		pkt[2] != StageLinQMagicBeatInfo[2] || pkt[3] != StageLinQMagicBeatInfo[3] {
		return ev, ErrStageLinQBadMagic
	}

	clock := binary.BigEndian.Uint64(pkt[4:12])
	count := pkt[12]
	const recSize = 28
	if len(pkt) < 13+int(count)*recSize {
		return ev, ErrStageLinQShortPacket
	}

	// Verify the complete frame before writing any decks. A non-finite phase
	// would otherwise propagate through the master clock to the entire show.
	for pos := 13; pos < 13+int(count)*recSize; pos += recSize {
		for field := pos + 4; field < pos+recSize; field += 8 {
			if !finiteClock(math.Float64frombits(binary.BigEndian.Uint64(pkt[field:]))) {
				return ev, ErrStageLinQBadBeat
			}
		}
	}
	ev.Clock = clock
	ev.PlayerCount = count

	e.mu.Lock()
	pos := 13
	for i := uint8(0); i < count; i++ {
		playerID := pkt[pos]
		withinBar := pkt[pos+1]
		beatIdx := math.Float64frombits(binary.BigEndian.Uint64(pkt[pos+4 : pos+12]))
		totalBeats := math.Float64frombits(binary.BigEndian.Uint64(pkt[pos+12 : pos+20]))
		bpm := math.Float64frombits(binary.BigEndian.Uint64(pkt[pos+20 : pos+28]))
		pos += recSize

		if playerID < 1 || playerID > MaxStageLinQDecks {
			continue
		}
		if withinBar < 1 || withinBar > 4 {
			if beatIdx >= 0 {
				withinBar = uint8(uint64(math.Floor(beatIdx))%4) + 1
			} else {
				withinBar = 1
			}
		}
		phase := frac(beatIdx)

		d := &e.Decks[playerID-1]
		d.DeckID = playerID
		d.Online = true
		d.BeatIndex = beatIdx
		d.TotalBeats = totalBeats
		d.BeatWithinBar = withinBar
		d.BeatPhase = phase
		if bpm > 0 {
			d.BPM = bpm
		}
		d.LastUpdateNS = nowNS
	}

	masterID := e.selectMasterDeckLocked()
	ev.MasterDeckID = masterID
	if masterID >= 1 && masterID <= MaxStageLinQDecks {
		m := e.Decks[masterID-1]
		ev.MasterBPM = m.BPM
		ev.MasterPhase = m.BeatPhase
		ev.BeatWithinBar = m.BeatWithinBar
	}

	e.PacketsIngested++
	e.LastUpdateNS = nowNS
	e.mu.Unlock()
	return ev, nil
}

// ExportSnapshot returns a value-type snapshot of all 4 StageLinQ decks and mixer faders with 0 allocs.
func (e *StageLinQEngine) ExportSnapshot() StageLinQSnapshot {
	var snap StageLinQSnapshot
	if e == nil {
		return snap
	}
	e.mu.Lock()
	snap.Decks = e.Decks
	snap.MixerFaders = e.MixerFaders
	snap.Devices = e.Devices
	snap.PacketsIngested = e.PacketsIngested
	snap.LastUpdateNS = e.LastUpdateNS
	for i := 0; i < MaxStageLinQDevices; i++ {
		if e.Devices[i].Active {
			snap.DeviceCount++
		}
	}
	snap.MasterDeckID = e.selectMasterDeckLocked()
	if snap.MasterDeckID >= 1 && snap.MasterDeckID <= MaxStageLinQDecks {
		m := e.Decks[snap.MasterDeckID-1]
		snap.MasterBPM = m.BPM
		snap.MasterBeatPhase = m.BeatPhase
		snap.MasterWithinBar = m.BeatWithinBar
	}
	e.mu.Unlock()
	return snap
}

func (e *StageLinQEngine) selectMasterDeckLocked() uint8 {
	var bestID uint8
	bestScore := -1
	var bestSeen int64
	for i := 0; i < MaxStageLinQDecks; i++ {
		d := &e.Decks[i]
		if !d.Online {
			continue
		}
		score := 0
		if d.Playing {
			score += 100
		}
		if d.ChannelFader > 0.05 || d.ExternalMixerVolume > 0.05 {
			score += 50
		}
		if d.BPM > 0 {
			score += 10
		}
		if score > bestScore || (score == bestScore && d.LastUpdateNS > bestSeen) {
			bestScore = score
			bestSeen = d.LastUpdateNS
			bestID = d.DeckID
		}
	}
	return bestID
}

// EncodeStageLinQDiscovery writes an `airD` discovery frame into dst with 0 allocs.
func EncodeStageLinQDiscovery(dst []byte, token [16]byte, source, action, software, version string, servicePort uint16) (int, error) {
	needed := 38 + utf16Bytes(source) + utf16Bytes(action) + utf16Bytes(software) + utf16Bytes(version)
	if len(dst) < needed {
		return 0, ErrStageLinQShortPacket
	}
	copy(dst[0:4], StageLinQMagicDiscovery[:])
	copy(dst[4:20], token[:])
	pos := 20
	pos = encodeUTF16BEString(dst, pos, source)
	pos = encodeUTF16BEString(dst, pos, action)
	pos = encodeUTF16BEString(dst, pos, software)
	pos = encodeUTF16BEString(dst, pos, version)
	binary.BigEndian.PutUint16(dst[pos:pos+2], servicePort)
	return pos + 2, nil
}

// EncodeStageLinQStateMap writes a `smaa` key-value StateMap frame into dst with 0 allocs.
func EncodeStageLinQStateMap(dst []byte, msgID uint32, key, jsonValue string) (int, error) {
	needed := 16 + utf16Bytes(key) + utf16Bytes(jsonValue)
	if len(dst) < needed {
		return 0, ErrStageLinQShortPacket
	}
	copy(dst[0:4], StageLinQMagicStateMap[:])
	binary.BigEndian.PutUint32(dst[4:8], msgID)
	pos := 8
	pos = encodeUTF16BEString(dst, pos, key)
	pos = encodeUTF16BEString(dst, pos, jsonValue)
	return pos, nil
}

// StageLinQBeatRecord defines one deck entry inside a BeatInfo frame.
type StageLinQBeatRecord struct {
	PlayerID      uint8
	BeatWithinBar uint8
	Flags         uint16
	BeatIndex     float64
	TotalBeats    float64
	BPM           float64
}

// EncodeStageLinQBeatInfo writes a `beat` BeatInfo frame into dst with 0 allocs.
func EncodeStageLinQBeatInfo(dst []byte, clock uint64, records []StageLinQBeatRecord) (int, error) {
	const recSize = 28
	if len(records) > 255 {
		return 0, ErrStageLinQBadBeat
	}
	needed := 13 + len(records)*recSize
	if len(dst) < needed {
		return 0, ErrStageLinQShortPacket
	}
	copy(dst[0:4], StageLinQMagicBeatInfo[:])
	binary.BigEndian.PutUint64(dst[4:12], clock)
	dst[12] = uint8(len(records))
	pos := 13
	for i := 0; i < len(records); i++ {
		r := records[i]
		dst[pos] = r.PlayerID
		dst[pos+1] = r.BeatWithinBar
		binary.BigEndian.PutUint16(dst[pos+2:pos+4], r.Flags)
		binary.BigEndian.PutUint64(dst[pos+4:pos+12], math.Float64bits(r.BeatIndex))
		binary.BigEndian.PutUint64(dst[pos+12:pos+20], math.Float64bits(r.TotalBeats))
		binary.BigEndian.PutUint64(dst[pos+20:pos+28], math.Float64bits(r.BPM))
		pos += recSize
	}
	return pos, nil
}

func utf16Bytes(s string) int {
	n := 0
	for _, r := range s {
		n += 2 * utf16.RuneLen(r)
	}
	return n
}

func encodeUTF16BEString(dst []byte, pos int, s string) int {
	start := pos
	pos += 4
	for _, r := range s {
		if r > 0xffff {
			hi, lo := utf16.EncodeRune(r)
			binary.BigEndian.PutUint16(dst[pos:], uint16(hi))
			pos += 2
			r = lo
		}
		binary.BigEndian.PutUint16(dst[pos:], uint16(r))
		pos += 2
	}
	binary.BigEndian.PutUint32(dst[start:], uint32(pos-start-4))
	return pos
}

func decodeUTF16BEString(pkt []byte, pos int, dst []byte) (uint8, int, error) {
	if pos < 0 || pos > len(pkt)-4 {
		return 0, pos, ErrStageLinQShortPacket
	}
	byteLen := int(binary.BigEndian.Uint32(pkt[pos:]))
	pos += 4
	if byteLen < 0 || byteLen%2 != 0 || byteLen > len(pkt)-pos {
		return 0, pos, ErrStageLinQBadString
	}
	end := pos + byteLen
	outLen := 0
	for pos < end && outLen < len(dst) {
		r := rune(binary.BigEndian.Uint16(pkt[pos:]))
		pos += 2
		if utf16.IsSurrogate(r) {
			if pos >= end {
				return 0, pos, ErrStageLinQBadString
			}
			r = utf16.DecodeRune(r, rune(binary.BigEndian.Uint16(pkt[pos:])))
			pos += 2
			if r == utf8.RuneError {
				return 0, pos, ErrStageLinQBadString
			}
		}
		if outLen+utf8.RuneLen(r) > len(dst) {
			break
		}
		outLen += utf8.EncodeRune(dst[outLen:], r)
	}
	return uint8(outLen), end, nil
}

func parseDeckStateKey(key []byte) (deckIdx uint8, prop []byte, ok bool) {
	const prefix = "/Engine/Deck"
	if len(key) <= len(prefix)+2 {
		return 0, nil, false
	}
	for i := 0; i < len(prefix); i++ {
		if key[i] != prefix[i] {
			return 0, nil, false
		}
	}
	d := key[len(prefix)]
	if d < '1' || d > '4' || key[len(prefix)+1] != '/' {
		return 0, nil, false
	}
	return d - '1', key[len(prefix)+2:], true
}

func parseMixerFaderKey(key []byte) (chIdx uint8, ok bool) {
	const prefix = "/Mixer/CH"
	const suffix = "faderPosition"
	if len(key) != len(prefix)+1+len(suffix) {
		return 0, false
	}
	for i := 0; i < len(prefix); i++ {
		if key[i] != prefix[i] {
			return 0, false
		}
	}
	d := key[len(prefix)]
	if d < '1' || d > '4' {
		return 0, false
	}
	for i := 0; i < len(suffix); i++ {
		if key[len(prefix)+1+i] != suffix[i] {
			return 0, false
		}
	}
	return d - '1', true
}

func bytesEqualASCII(b []byte, s string) bool {
	if len(b) != len(s) {
		return false
	}
	for i := 0; i < len(s); i++ {
		if b[i] != s[i] {
			return false
		}
	}
	return true
}

func parseStateJSONBool(val []byte) (bool, bool) {
	for i := 0; i+4 <= len(val); i++ {
		if val[i] == 't' && val[i+1] == 'r' && val[i+2] == 'u' && val[i+3] == 'e' {
			return true, true
		}
		if i+5 <= len(val) && val[i] == 'f' && val[i+1] == 'a' && val[i+2] == 'l' && val[i+3] == 's' && val[i+4] == 'e' {
			return false, true
		}
	}
	return false, false
}

func parseStateJSONFloat(val []byte) (float64, bool) {
	idx := findJSONKeyValueStart(val, "value")
	if idx < 0 {
		idx = findJSONKeyValueStart(val, "state")
	}
	if idx < 0 {
		return 0, false
	}
	var numBuf [32]byte
	n := 0
	for i := idx; i < len(val) && n < len(numBuf); i++ {
		c := val[i]
		if (c >= '0' && c <= '9') || c == '.' || c == '-' || c == '+' || c == 'e' || c == 'E' {
			numBuf[n] = c
			n++
		} else if n > 0 {
			break
		}
	}
	if n == 0 {
		return 0, false
	}
	// Parse ASCII float without string allocation via unsafe-free integer+fraction parser or strconv on byte slice?
	// strconv.ParseFloat(string(numBuf[:n]), 64) may escape if not inlined; write tiny 0-alloc parser!
	f, ok := parseASCIIFloat(numBuf[:n])
	if !ok {
		f2, err := strconv.ParseFloat(string(numBuf[:n]), 64)
		return f2, err == nil
	}
	return f, true
}

func parseStateJSONString(val []byte, dst *[StageLinQTextMaxLen]byte) uint8 {
	*dst = [StageLinQTextMaxLen]byte{}
	idx := findJSONKeyValueStart(val, "string")
	if idx < 0 {
		idx = findJSONKeyValueStart(val, "value")
	}
	if idx < 0 {
		return 0
	}
	for idx < len(val) && val[idx] != '"' {
		idx++
	}
	if idx >= len(val) {
		return 0
	}
	idx++
	n := 0
	for idx < len(val) && val[idx] != '"' && n < len(dst) {
		r, size := utf8.DecodeRune(val[idx:])
		idx += size
		if r == '\\' {
			if idx >= len(val) {
				break
			}
			r = rune(val[idx])
			idx++
			switch r {
			case 'u':
				r, idx = jsonUnicodeEscape(val, idx)
			case 'n':
				r = '\n'
			case 'r':
				r = '\r'
			case 't':
				r = '\t'
			case 'b':
				r = '\b'
			case 'f':
				r = '\f'
			}
		}
		if n+utf8.RuneLen(r) > len(dst) {
			break
		}
		n += utf8.EncodeRune(dst[n:], r)
	}
	return uint8(n)
}

func jsonUnicodeEscape(val []byte, pos int) (rune, int) {
	if pos+4 > len(val) {
		return utf8.RuneError, len(val)
	}
	first, err := strconv.ParseUint(string(val[pos:pos+4]), 16, 16)
	pos += 4
	if err != nil {
		return utf8.RuneError, pos
	}
	r := rune(first)
	if !utf16.IsSurrogate(r) {
		return r, pos
	}
	if pos+6 <= len(val) && val[pos] == '\\' && val[pos+1] == 'u' {
		second, err := strconv.ParseUint(string(val[pos+2:pos+6]), 16, 16)
		if err == nil {
			return utf16.DecodeRune(r, rune(second)), pos + 6
		}
	}
	return utf8.RuneError, pos
}

func findJSONKeyValueStart(jsonBytes []byte, key string) int {
	for i := 0; i+len(key)+2 < len(jsonBytes); i++ {
		if jsonBytes[i] != '"' {
			continue
		}
		match := true
		for j := 0; j < len(key); j++ {
			if jsonBytes[i+1+j] != key[j] {
				match = false
				break
			}
		}
		if !match || jsonBytes[i+1+len(key)] != '"' {
			continue
		}
		k := i + 2 + len(key)
		for k < len(jsonBytes) && (jsonBytes[k] == ' ' || jsonBytes[k] == ':' || jsonBytes[k] == '\t') {
			k++
		}
		if k < len(jsonBytes) {
			return k
		}
	}
	return -1
}

func parseASCIIFloat(b []byte) (float64, bool) {
	if len(b) == 0 {
		return 0, false
	}
	i := 0
	neg := false
	if b[i] == '-' {
		neg = true
		i++
	} else if b[i] == '+' {
		i++
	}
	if i >= len(b) {
		return 0, false
	}
	var intPart float64
	hasDigits := false
	for i < len(b) && b[i] >= '0' && b[i] <= '9' {
		intPart = intPart*10 + float64(b[i]-'0')
		hasDigits = true
		i++
	}
	var fracPart float64
	fracDiv := 1.0
	if i < len(b) && b[i] == '.' {
		i++
		for i < len(b) && b[i] >= '0' && b[i] <= '9' {
			fracPart = fracPart*10 + float64(b[i]-'0')
			fracDiv *= 10.0
			hasDigits = true
			i++
		}
	}
	if !hasDigits || i < len(b) {
		return 0, false
	}
	res := intPart + fracPart/fracDiv
	if neg {
		res = -res
	}
	return res, true
}

func frac(v float64) float64 {
	r := v - math.Floor(v)
	if r < 0 {
		r += 1.0
	}
	return r
}
