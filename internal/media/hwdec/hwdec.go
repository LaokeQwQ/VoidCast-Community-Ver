package hwdec

import (
	"container/list"
	"errors"
	"sync"
)

// BackendKind identifies the OS hardware video decoder backend.
type BackendKind uint8

const (
	BackendNVDEC BackendKind = iota + 1
	BackendAMF
	BackendVideoToolbox
	BackendVAAPI
	BackendD3D11VA
)

var (
	ErrInvalidPoolCapacity = errors.New("hwdec: pool capacity must be > 0")
	ErrSessionClosed       = errors.New("hwdec: decoder pool is closed")
	ErrInvalidSessionArgs  = errors.New("hwdec: clip key and dimensions must be non-empty")
)

// SessionDesc represents an open hardware decoder session metadata entry.
type SessionDesc struct {
	ClipKey string
	Backend BackendKind
	Width   uint32
	Height  uint32
	Handle  uint64
}

// BackendFactory abstracts opening/closing native FFmpeg hardware decoder sessions via purego.
type BackendFactory interface {
	OpenSession(clipKey string, width, height uint32) (SessionDesc, error)
	CloseSession(desc SessionDesc) error
}

// LRUSessionPool bounds active hardware decoder sessions (e.g. NVDEC session cap on RTX GPUs).
type LRUSessionPool struct {
	mu      sync.Mutex
	maxCap  int
	closed  bool
	factory BackendFactory
	ll      *list.List
	items   map[string]*list.Element
	evicted int
}

// NewLRUSessionPool creates a hardware decoder session pool with maxCap concurrent sessions.
func NewLRUSessionPool(maxCap int, factory BackendFactory) (*LRUSessionPool, error) {
	if maxCap <= 0 {
		return nil, ErrInvalidPoolCapacity
	}
	return &LRUSessionPool{
		maxCap:  maxCap,
		factory: factory,
		ll:      list.New(),
		items:   make(map[string]*list.Element, maxCap),
	}, nil
}

// Acquire returns an existing cached session (promoting it to MRU) or opens a new one,
// evicting the least recently used session if at capacity.
func (p *LRUSessionPool) Acquire(clipKey string, width, height uint32) (SessionDesc, error) {
	if p == nil {
		return SessionDesc{}, ErrSessionClosed
	}
	if clipKey == "" || width == 0 || height == 0 {
		return SessionDesc{}, ErrInvalidSessionArgs
	}
	p.mu.Lock()
	defer p.mu.Unlock()
	if p.closed {
		return SessionDesc{}, ErrSessionClosed
	}

	if elem, ok := p.items[clipKey]; ok {
		cached := elem.Value.(SessionDesc)
		if cached.Width == width && cached.Height == height {
			p.ll.MoveToFront(elem)
			return cached, nil
		}
		// A replacement source can keep its clip key but require different
		// decoder surfaces. Retire it first so we never exceed the device cap.
		p.ll.Remove(elem)
		delete(p.items, clipKey)
		if p.factory != nil {
			if err := p.factory.CloseSession(cached); err != nil {
				return SessionDesc{}, err
			}
		}
	}

	for p.ll.Len() >= p.maxCap {
		tail := p.ll.Back()
		if tail == nil {
			break
		}
		evict := tail.Value.(SessionDesc)
		p.ll.Remove(tail)
		delete(p.items, evict.ClipKey)
		p.evicted++
		if p.factory != nil {
			if err := p.factory.CloseSession(evict); err != nil {
				return SessionDesc{}, err
			}
		}
	}

	var desc SessionDesc
	var err error
	if p.factory != nil {
		desc, err = p.factory.OpenSession(clipKey, width, height)
		if err != nil {
			return SessionDesc{}, err
		}
	} else {
		desc = SessionDesc{ClipKey: clipKey, Width: width, Height: height}
	}

	elem := p.ll.PushFront(desc)
	p.items[clipKey] = elem
	return desc, nil
}

// Len returns the current number of cached active sessions.
func (p *LRUSessionPool) Len() int {
	if p == nil {
		return 0
	}
	p.mu.Lock()
	defer p.mu.Unlock()
	return p.ll.Len()
}

// EvictionCount returns how many sessions have been evicted by LRU policy.
func (p *LRUSessionPool) EvictionCount() int {
	if p == nil {
		return 0
	}
	p.mu.Lock()
	defer p.mu.Unlock()
	return p.evicted
}

// Close closes all remaining active sessions cleanly.
func (p *LRUSessionPool) Close() error {
	if p == nil {
		return nil
	}
	p.mu.Lock()
	defer p.mu.Unlock()
	if p.closed {
		return nil
	}
	p.closed = true
	var errs []error
	for elem := p.ll.Front(); elem != nil; elem = elem.Next() {
		if p.factory != nil {
			if err := p.factory.CloseSession(elem.Value.(SessionDesc)); err != nil {
				errs = append(errs, err)
			}
		}
	}
	p.ll.Init()
	clear(p.items)
	return errors.Join(errs...)
}
