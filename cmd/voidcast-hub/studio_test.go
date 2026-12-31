package main

import (
	"net/http/httptest"
	"net/url"
	"os"
	"os/exec"
	"strings"
	"testing"

	"github.com/LaokeQwQ/VoidCast-Community-Ver/internal/communityhub"
)

// TestStudioRoundtrip is opt-in so Go-only builders do not need a GPU toolchain.
// The isolated feed and loopback listener are destroyed when the test exits.
func TestStudioRoundtrip(t *testing.T) {
	if os.Getenv("VOIDCAST_TEST_STUDIO") != "1" {
		t.Skip("set VOIDCAST_TEST_STUDIO=1 to run the native Studio client")
	}
	handler, err := communityhub.Open(t.TempDir(), "local-test")
	if err != nil {
		t.Fatal(err)
	}
	srv := httptest.NewServer(handler)
	defer srv.Close()
	endpoint, err := url.Parse(srv.URL)
	if err != nil {
		t.Fatal(err)
	}
	const test = "hub_client::tests::roundtrip_against_go_hub"
	cmd := exec.CommandContext(t.Context(), "cargo", "test", "--locked", "--offline", "-p", "voidcast-studio", "--features", "gpui-ui", test, "--", "--ignored", "--exact")
	cmd.Dir = "../.."
	cmd.Env = append(cmd.Environ(), "VOIDCAST_TEST_HUB_PORT="+endpoint.Port())
	out, err := cmd.CombinedOutput()
	if err != nil || !strings.Contains(string(out), test+" ... ok") {
		t.Fatalf("Studio roundtrip: %v\n%s", err, out)
	}
}
