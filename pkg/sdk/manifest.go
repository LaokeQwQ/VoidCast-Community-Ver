package sdk

import (
	"crypto/sha256"
	"crypto/subtle"
	"encoding/hex"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"path/filepath"
	"strings"
	"unicode/utf8"
)

// PluginKind enumerates the allowed .voidpkg community plugin asset types.
type PluginKind string

const (
	KindWGSLEffect    PluginKind = "wgsl-effect"
	KindWASMNode      PluginKind = "wasm-node"
	KindControllerMap PluginKind = "controller-map"
	KindShowTemplate  PluginKind = "show-template"
)

const (
	// DefaultMaxWasmFuel bounds deterministic per-frame WASM instruction budget.
	DefaultMaxWasmFuel uint64 = 1_000_000
	// DefaultMaxMemoryBytes bounds WASM linear memory (16 MiB).
	DefaultMaxMemoryBytes uint64 = 16 * 1024 * 1024
)

var (
	ErrInvalidManifest  = errors.New("voidpkg: invalid manifest")
	ErrUnsupportedKind  = errors.New("voidpkg: unsupported plugin kind")
	ErrNetworkDenied    = errors.New("voidpkg: network access denied by default zero-network policy")
	ErrFilesystemDenied = errors.New("voidpkg: filesystem access denied by default zero-filesystem policy")
	ErrInvalidSHA256    = errors.New("voidpkg: invalid sha256 digest format")
	ErrChecksumMismatch = errors.New("voidpkg: payload sha256 mismatch")
)

// Permissions defines the sandbox capabilities requested by a .voidpkg package.
// Zero-value Permissions enforces zero-network and zero-filesystem isolation.
type Permissions struct {
	AllowNetwork    bool     `json:"allow_network"`
	AllowFilesystem bool     `json:"allow_filesystem"`
	AllowedPaths    []string `json:"allowed_paths,omitempty"`
	MaxWasmFuel     uint64   `json:"max_wasm_fuel,omitempty"`
	MaxMemoryBytes  uint64   `json:"max_memory_bytes,omitempty"`
}

// Manifest describes a community .voidpkg package (manifest.json).
type Manifest struct {
	SchemaVersion string      `json:"schema_version"`
	ID            string      `json:"id"`
	Name          string      `json:"name"`
	Version       string      `json:"version"`
	Kind          PluginKind  `json:"kind"`
	Author        string      `json:"author,omitempty"`
	License       string      `json:"license,omitempty"`
	EntryPoint    string      `json:"entry_point"`
	SHA256        string      `json:"sha256"`
	EngineAPIMin  string      `json:"engine_api_min,omitempty"`
	Permissions   Permissions `json:"permissions"`
}

// IsValidKind reports whether k is one of the 4 supported .voidpkg asset kinds.
func IsValidKind(k PluginKind) bool {
	switch k {
	case KindWGSLEffect, KindWASMNode, KindControllerMap, KindShowTemplate:
		return true
	default:
		return false
	}
}

// ParseManifest decodes JSON bytes into a Manifest and validates it under the
// default zero-network and zero-filesystem sandbox policy.
func ParseManifest(data []byte) (Manifest, error) {
	// encoding/json otherwise replaces invalid bytes with U+FFFD, silently
	// changing package identifiers or entry names.
	if !utf8.Valid(data) {
		return Manifest{}, fmt.Errorf("%w: expected UTF-8", ErrInvalidManifest)
	}
	var m Manifest
	if err := json.Unmarshal(data, &m); err != nil {
		return Manifest{}, fmt.Errorf("%w: %v", ErrInvalidManifest, err)
	}
	if err := m.Validate(); err != nil {
		return Manifest{}, err
	}
	return m, nil
}

// Validate checks manifest fields, kind, SHA-256 format, and enforces the
// default zero-network and zero-filesystem permission policy.
func (m *Manifest) Validate() error {
	if m == nil {
		return ErrInvalidManifest
	}
	if strings.TrimSpace(m.SchemaVersion) == "" ||
		strings.TrimSpace(m.ID) == "" ||
		strings.TrimSpace(m.Name) == "" ||
		strings.TrimSpace(m.Version) == "" ||
		strings.TrimSpace(m.EntryPoint) == "" {
		return ErrInvalidManifest
	}
	if strings.ContainsRune(m.ID, 0) || strings.ContainsAny(m.ID, `/\`) || strings.Contains(m.ID, "..") {
		return fmt.Errorf("%w: invalid plugin id", ErrInvalidManifest)
	}
	if !isSafeRelativeEntryPoint(m.EntryPoint) {
		return fmt.Errorf("%w: entry_point must be relative without traversal", ErrInvalidManifest)
	}
	if !IsValidKind(m.Kind) {
		return fmt.Errorf("%w: %q", ErrUnsupportedKind, m.Kind)
	}
	if err := validateSHA256Hex(m.SHA256); err != nil {
		return err
	}
	if m.Permissions.AllowNetwork {
		return ErrNetworkDenied
	}
	if m.Permissions.AllowFilesystem || len(m.Permissions.AllowedPaths) > 0 {
		return ErrFilesystemDenied
	}
	if m.Permissions.MaxWasmFuel > DefaultMaxWasmFuel {
		return fmt.Errorf("%w: max_wasm_fuel exceeds ceiling %d", ErrInvalidManifest, DefaultMaxWasmFuel)
	}
	if m.Permissions.MaxMemoryBytes > DefaultMaxMemoryBytes {
		return fmt.Errorf("%w: max_memory_bytes exceeds ceiling %d", ErrInvalidManifest, DefaultMaxMemoryBytes)
	}
	if m.Permissions.MaxWasmFuel == 0 {
		m.Permissions.MaxWasmFuel = DefaultMaxWasmFuel
	}
	if m.Permissions.MaxMemoryBytes == 0 {
		m.Permissions.MaxMemoryBytes = DefaultMaxMemoryBytes
	}
	return nil
}

func isSafeRelativeEntryPoint(entry string) bool {
	if strings.ContainsRune(entry, 0) ||
		filepath.IsAbs(entry) ||
		filepath.VolumeName(entry) != "" ||
		hasDrivePrefix(entry) ||
		strings.HasPrefix(entry, "/") ||
		strings.HasPrefix(entry, `\`) {
		return false
	}
	normalized := strings.ReplaceAll(entry, `\`, "/")
	for _, seg := range strings.Split(normalized, "/") {
		if seg == ".." {
			return false
		}
	}
	return true
}

func hasDrivePrefix(p string) bool {
	return len(p) >= 2 && ((p[0] >= 'a' && p[0] <= 'z') || (p[0] >= 'A' && p[0] <= 'Z')) && p[1] == ':'
}

// VerifyPayloadSHA256 checks payload bytes against m.SHA256 in constant time.
func (m *Manifest) VerifyPayloadSHA256(payload []byte) error {
	if m == nil {
		return ErrInvalidManifest
	}
	if err := validateSHA256Hex(m.SHA256); err != nil {
		return err
	}
	expected, err := hex.DecodeString(strings.ToLower(m.SHA256))
	if err != nil {
		return ErrInvalidSHA256
	}
	sum := sha256.Sum256(payload)
	if subtle.ConstantTimeCompare(sum[:], expected) != 1 {
		return ErrChecksumMismatch
	}
	return nil
}

// VerifyReaderSHA256 streams an io.Reader and verifies its SHA-256 against m.SHA256.
func (m *Manifest) VerifyReaderSHA256(r io.Reader) error {
	if m == nil {
		return ErrInvalidManifest
	}
	if r == nil {
		return ErrInvalidManifest
	}
	if err := validateSHA256Hex(m.SHA256); err != nil {
		return err
	}
	expected, err := hex.DecodeString(strings.ToLower(m.SHA256))
	if err != nil {
		return ErrInvalidSHA256
	}
	h := sha256.New()
	if _, err := io.Copy(h, r); err != nil {
		return err
	}
	sum := h.Sum(nil)
	if subtle.ConstantTimeCompare(sum, expected) != 1 {
		return ErrChecksumMismatch
	}
	return nil
}

func validateSHA256Hex(s string) error {
	if len(s) != 64 {
		return ErrInvalidSHA256
	}
	for i := 0; i < len(s); i++ {
		c := s[i]
		if !((c >= '0' && c <= '9') || (c >= 'a' && c <= 'f') || (c >= 'A' && c <= 'F')) {
			return ErrInvalidSHA256
		}
	}
	return nil
}
