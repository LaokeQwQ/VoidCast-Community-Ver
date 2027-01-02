package main

import (
	"bytes"
	"errors"
	"flag"
	"io"
	"os"
	"path/filepath"
	"testing"
)

func TestPublish(t *testing.T) {
	dir := t.TempDir()
	key, pub := filepath.Join(dir, "publisher.key"), filepath.Join(dir, "transfer.pub")
	manifest := filepath.Join(dir, "sample.voidasset.json")
	if err := run([]string{"--help"}, io.Discard); !errors.Is(err, flag.ErrHelp) {
		t.Fatal(err)
	}
	if err := run([]string{"keygen", "--private", key, "--public", pub}, io.Discard); err != nil {
		t.Fatal(err)
	}
	args := []string{"sign", "--private", key, "--file", "../../assets/samples/stage_kinetic_loop.gif", "--out", manifest, "--url", "https://media.example/scene.gif"}
	if err := run(args, io.Discard); err != nil {
		t.Fatal(err)
	}
	if _, err := os.Stat(manifest); err != nil {
		t.Fatal(err)
	}
	var status bytes.Buffer
	verify := []string{"verify", "--public", pub, "--file", args[4], "--manifest", manifest}
	if err := run(verify, &status); err != nil || !bytes.Contains(status.Bytes(), []byte("ML-DSA-65")) {
		t.Fatalf("verify: %v, %s", err, status.String())
	}
	for _, args := range [][]string{verify[:5], {"verify", "--private", key}, {"verify", "--public", key, "--file", verify[4], "--manifest", manifest}, {"verify", "--public", pub, "--file", pub, "--manifest", manifest}} {
		if err := run(args, io.Discard); err == nil {
			t.Error("verification should fail", args)
		}
	}
	if err := run(args, io.Discard); err == nil {
		t.Fatal("overwrote manifest")
	}
}

func TestKeygenExistingPublicOutputIsNonDestructive(t *testing.T) {
	dir := t.TempDir()
	key, pub := filepath.Join(dir, "test.key"), filepath.Join(dir, "test.pub")
	if err := os.WriteFile(pub, []byte("unrelated"), 0o600); err != nil {
		t.Fatal(err)
	}
	if err := run([]string{"keygen", "--private", key, "--public", pub}, io.Discard); err == nil {
		t.Fatal("expected output conflict")
	}
	if previous, err := os.ReadFile(pub); err != nil || string(previous) != "unrelated" {
		t.Fatal("existing output changed")
	}
	if _, err := os.Lstat(key); !errors.Is(err, os.ErrNotExist) {
		t.Fatal("created a private file without a matching public file")
	}
}
