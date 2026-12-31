package main

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"io"
	"strings"
	"testing"
	"time"

	"github.com/LaokeQwQ/VoidCast-Community-Ver/internal/media/ndi"
	"github.com/LaokeQwQ/VoidCast-Community-Ver/internal/netadapters"
)

func TestNDIInputArguments(t *testing.T) {
	stop := errors.New("adapter fixture")
	adapters := func() ([]netadapters.Adapter, error) { return nil, stop }
	id := strings.Repeat("f", 64)
	for _, args := range [][]string{
		{"--list-ndi"}, {"--receive-ndi", "--source-id", id},
	} {
		if err := runWithAdapters(args, nil, io.Discard, adapters); !errors.Is(err, stop) {
			t.Fatal(args, err)
		}
	}
	for _, args := range [][]string{
		{"--list-ndi", "--send-ndi"}, {"--list-ndi", "--probe-ndi"}, {"--list-ndi", "--list"},
		{"--list-ndi", "--source-id", id}, {"--receive-ndi"}, {"--source-id", id},
		{"--receive-ndi", "--source-id", "invalid"}, {"--receive-ndi", "--source-id", id, "--width", "640", "--height", "360"},
		{"--receive-ndi", "--source-id", id, "--send-ndi"}, {"--list-ndi", "--receive-ndi", "--source-id", id},
		{"--list-ndi", "--source-id="},
	} {
		if err := runWithAdapters(args, nil, io.Discard, adapters); err == nil || errors.Is(err, stop) {
			t.Fatal(args, err)
		}
	}
}

type inputFixture struct {
	sources   []ndi.Source
	truncated bool
	id        string
	started   chan struct{}
}

func (f *inputFixture) Sources(context.Context) ([]ndi.Source, bool, error) {
	return f.sources, f.truncated, nil
}
func (f *inputFixture) Receive(ctx context.Context, id string, w io.Writer, delivered func()) error {
	f.id = id
	if _, err := w.Write([]byte("VND1")); err != nil {
		return err
	}
	delivered()
	close(f.started)
	<-ctx.Done()
	return ctx.Err()
}

func TestNDIListWireAndCloseControl(t *testing.T) {
	id := strings.Repeat("5b", 32)
	for _, fixture := range []*inputFixture{
		{}, {sources: []ndi.Source{{ID: id, Name: "舞台 (Camera)"}}, truncated: true},
	} {
		r, w := io.Pipe()
		var out bytes.Buffer
		if err := receiveInput(r, &out, fixture, "", nil); err != nil {
			t.Fatal(err)
		}
		w.Close()
		r.Close()
		var msg struct {
			Sources   []ndi.Source `json:"sources"`
			Truncated bool         `json:"truncated"`
			Available bool         `json:"ndi_available"`
		}
		if err := json.Unmarshal(out.Bytes(), &msg); err != nil || !msg.Available || msg.Sources == nil || len(msg.Sources) != len(fixture.sources) || msg.Truncated != fixture.truncated {
			t.Fatalf("unexpected response %s: %v", out.Bytes(), err)
		}
		if len(msg.Sources) > 0 && msg.Sources[0] != fixture.sources[0] {
			t.Fatal("lost selected id")
		}
	}

	f := &inputFixture{started: make(chan struct{})}
	r, w := io.Pipe()
	defer r.Close()
	var out bytes.Buffer
	deliveries := 0
	done := make(chan error, 1)
	go func() { done <- receiveInput(r, &out, f, id, func() { deliveries++ }) }()
	select {
	case <-f.started:
	case <-time.After(time.Second):
		t.Fatal("receiver did not start")
	}
	w.Close()
	select {
	case err := <-done:
		if err != nil || deliveries != 1 || f.id != id || out.String() != "VND1" {
			t.Fatal(err, deliveries, f.id, out.String())
		}
	case <-time.After(time.Second):
		t.Fatal("receiver did not stop on EOF")
	}
}
