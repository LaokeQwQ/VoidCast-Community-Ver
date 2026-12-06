package sync

import "context"

// Timecode represents a pointer-free SMPTE timecode value (noscan).
type Timecode struct {
	Hours   uint8
	Minutes uint8
	Seconds uint8
	Frames  uint8
	FPS     uint8
	Drop    bool
	_       [2]byte
}

// MasterClock provides monotonic audio-locked timing and BPM phase.
type MasterClock interface {
	AudioClockNs() uint64
	MasterBpmX100() uint32
	Locked() bool
}

// LTCDecoder decodes linear timecode from an audio channel buffer.
type LTCDecoder interface {
	FeedPCM(samples []float32, sampleRate uint32) (Timecode, bool)
}

// OSCMessage is a decoded Open Sound Control packet target and numeric value.
type OSCMessage struct {
	Address string
	Float32 float32
	Int32   int32
}

// OSCHandler receives parsed OSC messages for clip triggers, faders, and BPM.
type OSCHandler interface {
	Serve(ctx context.Context, addr string, onMsg func(OSCMessage)) error
}

// DMXSender defines the common universe transmission contract for Art-Net 4 and sACN (E1.31).
type DMXSender interface {
	Protocol() string
	SendUniverse(universe uint16, channels *[512]byte) error
	Close() error
}

// MIDIMessage is a fixed 3-byte short MIDI channel message (noscan).
type MIDIMessage struct {
	Status uint8
	Data1  uint8
	Data2  uint8
	_      uint8
}

// MIDIRouter handles MIDI note/CC mapping without heap allocations on short messages.
type MIDIRouter interface {
	OnMessage(msg MIDIMessage)
}
