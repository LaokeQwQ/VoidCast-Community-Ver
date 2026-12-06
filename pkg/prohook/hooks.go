package prohook

import "errors"

// ErrProFeatureRequired indicates a capability that is physically hosted in the
// commercial voidcast-pro distribution rather than the open-core CE build.
var ErrProFeatureRequired = errors.New("prohook: capability requires VoidCast Pro")

// CapabilityProvider defines the Open-Core boundary contract injected at startup.
// Community Edition builds inject CEProvider; Pro builds inject a commercial provider.
type CapabilityProvider interface {
	Edition() string
	LayerCap() LayerCap
	OutputCap() OutputCap
	ClusterSync() ClusterSyncHook
	Mapping() MappingHook
	Laser() LaserHook
	FFGLBridge() FFGLBridgeHook
	License() LicenseLease
}

// LayerCap constrains composition layer count and nested graph features.
type LayerCap interface {
	MaxActiveLayers() int
	AllowNestedSubgraphs() bool
}

// OutputCap constrains logical stage output count, resolution, refresh rate, and HDR.
type OutputCap interface {
	MaxLogicalOutputs() int
	MaxWidth() uint32
	MaxHeight() uint32
	MaxRefreshHz() uint32
	AllowHDR10() bool
}

// ClusterSyncHook defines the dual-machine hot-standby/active-active sync contract.
type ClusterSyncHook interface {
	Enabled() bool
	Role() string
	SyncFrame(frameSeq uint64, audioClockNs uint64) error
	Healthy() bool
}

// MappingHook defines multi-projector warp, edge-blend, and 3D camera calibration hooks.
type MappingHook interface {
	Enabled() bool
	MaxProjectors() int
	SupportsEdgeBlend() bool
	Supports3DCalibration() bool
}

// LaserHook defines ILDA laser vector frame output hooks.
type LaserHook interface {
	Enabled() bool
	OutputILDA(frameSeq uint64, points []byte) error
}

// FFGLBridgeHook defines isolated out-of-process legacy C++ FFGL 2.2 plugin hosting.
type FFGLBridgeHook interface {
	Enabled() bool
	SpawnIsolatedPlugin(path string) (uint64, error)
	ShutdownPlugin(handle uint64) error
}

// LicenseLease defines offline Ed25519 subscription lease validation with venue grace periods.
type LicenseLease interface {
	IsProLicensed() bool
	InVenueGracePeriod() bool
	GraceDaysRemaining() int
	VerifyOfflineLease() error
}

const (
	ceMaxActiveLayers   = 4
	ceMaxLogicalOutputs = 2
	ceMaxOutputWidth    = 3840
	ceMaxOutputHeight   = 2160
	ceMaxRefreshHz      = 60
)

// CEProvider is the default Open-Core Community Edition capability provider.
// It enforces 4 active layers, 2 logical outputs up to 4K60, and safe no-op Pro hooks.
type CEProvider struct{}

// NewCEProvider returns a stateless CEProvider instance.
func NewCEProvider() CEProvider {
	return CEProvider{}
}

func (CEProvider) Edition() string             { return "CE" }
func (CEProvider) LayerCap() LayerCap          { return ceLayerCap{} }
func (CEProvider) OutputCap() OutputCap        { return ceOutputCap{} }
func (CEProvider) ClusterSync() ClusterSyncHook { return noopClusterSync{} }
func (CEProvider) Mapping() MappingHook        { return ceMappingHook{} }
func (CEProvider) Laser() LaserHook            { return noopLaserHook{} }
func (CEProvider) FFGLBridge() FFGLBridgeHook  { return noopFFGLBridgeHook{} }
func (CEProvider) License() LicenseLease       { return ceLicenseLease{} }

type ceLayerCap struct{}

func (ceLayerCap) MaxActiveLayers() int       { return ceMaxActiveLayers }
func (ceLayerCap) AllowNestedSubgraphs() bool { return false }

type ceOutputCap struct{}

func (ceOutputCap) MaxLogicalOutputs() int { return ceMaxLogicalOutputs }
func (ceOutputCap) MaxWidth() uint32       { return ceMaxOutputWidth }
func (ceOutputCap) MaxHeight() uint32      { return ceMaxOutputHeight }
func (ceOutputCap) MaxRefreshHz() uint32   { return ceMaxRefreshHz }
func (ceOutputCap) AllowHDR10() bool       { return false }

type noopClusterSync struct{}

func (noopClusterSync) Enabled() bool                                  { return false }
func (noopClusterSync) Role() string                                   { return "standalone" }
func (noopClusterSync) SyncFrame(frameSeq uint64, audioClockNs uint64) error { return nil }
func (noopClusterSync) Healthy() bool                                  { return true }

type ceMappingHook struct{}

func (ceMappingHook) Enabled() bool                { return false }
func (ceMappingHook) MaxProjectors() int           { return 1 }
func (ceMappingHook) SupportsEdgeBlend() bool      { return false }
func (ceMappingHook) Supports3DCalibration() bool  { return false }

type noopLaserHook struct{}

func (noopLaserHook) Enabled() bool                                { return false }
func (noopLaserHook) OutputILDA(frameSeq uint64, points []byte) error { return nil }

type noopFFGLBridgeHook struct{}

func (noopFFGLBridgeHook) Enabled() bool { return false }
func (noopFFGLBridgeHook) SpawnIsolatedPlugin(path string) (uint64, error) {
	return 0, ErrProFeatureRequired
}
func (noopFFGLBridgeHook) ShutdownPlugin(handle uint64) error { return nil }

type ceLicenseLease struct{}

func (ceLicenseLease) IsProLicensed() bool        { return false }
func (ceLicenseLease) InVenueGracePeriod() bool   { return false }
func (ceLicenseLease) GraceDaysRemaining() int    { return 0 }
func (ceLicenseLease) VerifyOfflineLease() error  { return nil }

// CheckLayerAllocation verifies whether requesting activeLayers fits within LayerCap.
func CheckLayerAllocation(p CapabilityProvider, activeLayers int) bool {
	if p == nil {
		p = NewCEProvider()
	}
	return activeLayers >= 0 && activeLayers <= p.LayerCap().MaxActiveLayers()
}

// CheckOutputSpec verifies whether outputCount, width, height, and hz fit within OutputCap.
func CheckOutputSpec(p CapabilityProvider, outputCount int, width, height, hz uint32) bool {
	if p == nil {
		p = NewCEProvider()
	}
	if outputCount < 0 {
		return false
	}
	if outputCount > 0 && (width == 0 || height == 0 || hz == 0) {
		return false
	}
	oc := p.OutputCap()
	return outputCount <= oc.MaxLogicalOutputs() &&
		width <= oc.MaxWidth() &&
		height <= oc.MaxHeight() &&
		hz <= oc.MaxRefreshHz()
}
