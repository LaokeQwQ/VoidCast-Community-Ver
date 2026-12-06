package prohook

import (
	"errors"
	"testing"
)

func TestCEProviderLimitsAndNoops(t *testing.T) {
	var p CapabilityProvider = NewCEProvider()

	if got := p.Edition(); got != "CE" {
		t.Fatalf("Edition() = %q, want CE", got)
	}

	if got := p.LayerCap().MaxActiveLayers(); got != 4 {
		t.Fatalf("MaxActiveLayers() = %d, want 4", got)
	}
	if p.LayerCap().AllowNestedSubgraphs() {
		t.Fatal("CE must not allow nested subgraphs")
	}

	oc := p.OutputCap()
	if oc.MaxLogicalOutputs() != 2 || oc.MaxWidth() != 3840 || oc.MaxHeight() != 2160 || oc.MaxRefreshHz() != 60 || oc.AllowHDR10() {
		t.Fatalf("unexpected CE OutputCap: outputs=%d %dx%d@%d hdr=%v",
			oc.MaxLogicalOutputs(), oc.MaxWidth(), oc.MaxHeight(), oc.MaxRefreshHz(), oc.AllowHDR10())
	}

	if !CheckLayerAllocation(p, 4) || CheckLayerAllocation(p, 5) {
		t.Fatal("CheckLayerAllocation failed boundary check for CE 4-layer cap")
	}
	if !CheckOutputSpec(p, 2, 3840, 2160, 60) {
		t.Fatal("CheckOutputSpec rejected valid 2x 4K60 CE output")
	}
	if CheckOutputSpec(p, 3, 3840, 2160, 60) {
		t.Fatal("CheckOutputSpec allowed 3 logical outputs on CE")
	}
	if CheckOutputSpec(p, 1, 7680, 4320, 60) {
		t.Fatal("CheckOutputSpec allowed 8K output on CE")
	}
	if CheckOutputSpec(p, 1, 3840, 2160, 120) {
		t.Fatal("CheckOutputSpec allowed 120Hz output on CE")
	}
	if CheckOutputSpec(p, 1, 0, 2160, 60) || CheckOutputSpec(p, 1, 3840, 0, 60) || CheckOutputSpec(p, 1, 3840, 2160, 0) {
		t.Fatal("CheckOutputSpec allowed zero width/height/hz for active output")
	}

	if p.ClusterSync().Enabled() || p.ClusterSync().Role() != "standalone" || !p.ClusterSync().Healthy() {
		t.Fatal("unexpected ClusterSync state on CE")
	}
	if err := p.ClusterSync().SyncFrame(42, 1_000_000); err != nil {
		t.Fatalf("noop ClusterSync.SyncFrame returned error: %v", err)
	}

	if p.Mapping().Enabled() || p.Mapping().MaxProjectors() != 1 || p.Mapping().SupportsEdgeBlend() || p.Mapping().Supports3DCalibration() {
		t.Fatal("unexpected MappingHook state on CE")
	}

	if p.Laser().Enabled() {
		t.Fatal("CE LaserHook must be disabled")
	}
	if err := p.Laser().OutputILDA(1, []byte{1, 2, 3}); err != nil {
		t.Fatalf("noop LaserHook.OutputILDA returned error: %v", err)
	}

	if p.FFGLBridge().Enabled() {
		t.Fatal("CE FFGLBridgeHook must be disabled")
	}
	if _, err := p.FFGLBridge().SpawnIsolatedPlugin("bad.dll"); !errors.Is(err, ErrProFeatureRequired) {
		t.Fatalf("SpawnIsolatedPlugin error = %v, want ErrProFeatureRequired", err)
	}
	if err := p.FFGLBridge().ShutdownPlugin(0); err != nil {
		t.Fatalf("ShutdownPlugin returned error: %v", err)
	}

	if p.License().IsProLicensed() || p.License().InVenueGracePeriod() || p.License().GraceDaysRemaining() != 0 {
		t.Fatal("unexpected LicenseLease state on CE")
	}
	if err := p.License().VerifyOfflineLease(); err != nil {
		t.Fatalf("CE VerifyOfflineLease returned error: %v", err)
	}
}
