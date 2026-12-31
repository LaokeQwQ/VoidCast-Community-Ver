// Optional Windows helper. Read one request per frame, so a closed Studio pipe
// also terminates an idle receiver. stdout is a binary protocol only.
#include <SpoutDX.h>
#include <algorithm>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <fcntl.h>
#include <io.h>
#include <string>
#include <vector>

namespace {
using Bytes = std::vector<unsigned char>;

bool valid_size(unsigned w, unsigned h) {
    return w && h && w <= 4096 && h <= 4096 && w * h <= 4096 * 2160;
}

bool write_all(const void* data, size_t size) {
    return fwrite(data, 1, size, stdout) == size;
}

// Each reply is a 4-byte tag, two little-endian u32 values, optional payload.
bool reply(const char* tag, uint32_t a = 0, uint32_t b = 0,
           const void* payload = nullptr, size_t size = 0) {
    uint32_t fields[] = {a, b};
    return write_all(tag, 4) && write_all(fields, sizeof(fields)) &&
           (!size || write_all(payload, size)) && fflush(stdout) == 0;
}

bool text_reply(const char* tag, const std::string& s) {
    return reply(tag, static_cast<uint32_t>(s.size()), 0, s.data(), s.size());
}

int fail(const char* err) {
    text_reply("FAIL", err);
    return 1;
}

int list(spoutDX& dx) {
    const int n = std::min(256, dx.GetSenderCount());
    for (int i = 0; i < n; ++i) {
        char name[256]{};
        if (dx.GetSender(i, name, sizeof(name))) {
            name[255] = '\0';
            if (*name && !text_reply("NAME", name)) return 1;
        }
    }
    return reply("DONE") ? 0 : 1;
}

int send(spoutDX& dx, const std::string& name) {
    // The SDK may append an index to a duplicate name.
    if (name.size() > 220 || !dx.SetSenderName(name.c_str()))
        return fail("Invalid Spout sender name");
    dx.SetSenderFormat(DXGI_FORMAT_B8G8R8A8_UNORM);
    Bytes frame;
    bool first = true;
    for (;;) {
        const int request = getchar();
        if (request == EOF) return ferror(stdin) ? 1 : 0;
        uint32_t size[2]{};
        if (request != 'S' || fread(size, sizeof(uint32_t), 2, stdin) != 2 ||
            !valid_size(size[0], size[1]))
            return fail("Invalid Spout frame header");
        frame.resize(size[0] * size[1] * 4);
        if (fread(frame.data(), 1, frame.size(), stdin) != frame.size())
            return fail("Incomplete Spout frame");
        if (!dx.SendImage(frame.data(), size[0], size[1]) || !dx.IsInitialized() ||
            FAILED(dx.GetDX11Device()->GetDeviceRemovedReason()))
            return fail("Spout shared texture unavailable");
        if (first) {
            const char* published_name = dx.GetName();
            if (!published_name || !*published_name ||
                !text_reply("NAME", published_name)) return 1;
        } else if (!reply("SENT")) {
            return 1;
        }
        first = false;
    }
}

// Use one staging texture with CopyResource/Map in the helper, outside of
// Studio's render thread. Inspect the actual DXGI format and row pitch before
// copying. This also delivers a single static frame without a second update.
class Readback {
    ID3D11Texture2D* staging = nullptr;
    Bytes pixels;
    // CopyResource requires the source and destination descriptions to match.
    // Spout senders may change resolution or format while keeping the same
    // sender name, so retain the description used to create the staging
    // texture and recreate it when the source changes.
    UINT width = 0;
    UINT height = 0;
    DXGI_FORMAT format = DXGI_FORMAT_UNKNOWN;
    UINT sample_count = 0;
    UINT array_size = 0;
    UINT mip_levels = 0;
public:
    ~Readback() { reset(); }
    void reset() {
        if (staging) staging->Release();
        staging = nullptr;
        width = height = sample_count = array_size = mip_levels = 0;
        format = DXGI_FORMAT_UNKNOWN;
    }
    int copy(spoutDX& dx) {
        ID3D11Texture2D* src = dx.GetSenderTexture();
        if (!src) return fail("Spout texture could not be opened");
        D3D11_TEXTURE2D_DESC desc{};
        src->GetDesc(&desc);
        if (!valid_size(desc.Width, desc.Height) || desc.SampleDesc.Count != 1 ||
            desc.ArraySize != 1 || desc.MipLevels != 1)
            return fail("Unsupported Spout texture size or layout");
        const bool rgba = desc.Format == DXGI_FORMAT_R8G8B8A8_UNORM ||
                          desc.Format == DXGI_FORMAT_R8G8B8A8_UNORM_SRGB;
        const bool rgbx = desc.Format == DXGI_FORMAT_B8G8R8X8_UNORM ||
                          desc.Format == DXGI_FORMAT_B8G8R8X8_UNORM_SRGB;
        if (!rgba && !rgbx && desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM &&
            desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM_SRGB)
            return fail("Spout input requires BGRA8 or RGBA8");
        const bool description_changed =
            !staging || width != desc.Width || height != desc.Height ||
            format != desc.Format || sample_count != desc.SampleDesc.Count ||
            array_size != desc.ArraySize || mip_levels != desc.MipLevels;
        if (description_changed) {
            reset();
            desc.Usage = D3D11_USAGE_STAGING;
            desc.BindFlags = desc.MiscFlags = 0;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
            if (FAILED(dx.GetDX11Device()->CreateTexture2D(&desc, nullptr, &staging)))
                return fail("Spout staging texture allocation failed");
            width = desc.Width;
            height = desc.Height;
            format = desc.Format;
            sample_count = desc.SampleDesc.Count;
            array_size = desc.ArraySize;
            mip_levels = desc.MipLevels;
        }

        const size_t pitch = desc.Width * 4;
        pixels.resize(pitch * desc.Height);
        auto* context = dx.GetDX11Context();
        context->CopyResource(staging, src);
        D3D11_MAPPED_SUBRESOURCE mapped{};
        if (FAILED(context->Map(staging, 0, D3D11_MAP_READ, 0, &mapped)))
            return fail("Spout texture readback failed");
        if (!mapped.pData || mapped.RowPitch < pitch) {
            context->Unmap(staging, 0);
            return fail("Invalid Spout row pitch");
        }
        for (unsigned y = 0; y < desc.Height; ++y) {
            auto* dst = pixels.data() + y * pitch;
            memcpy(dst, static_cast<const unsigned char*>(mapped.pData) +
                        static_cast<size_t>(y) * mapped.RowPitch, pitch);
            if (rgba) {
                for (size_t x = 0; x < pitch; x += 4)
                    std::swap(dst[x], dst[x + 2]);
            } else if (rgbx) {
                for (size_t x = 3; x < pitch; x += 4) dst[x] = 255;
            }
        }
        context->Unmap(staging, 0);
        return reply("BGRA", desc.Width, desc.Height, pixels.data(), pixels.size()) ? 0 : 1;
    }
};

int receive(spoutDX& dx, const std::string& name) {
    dx.SetAdapterAuto(true);
    dx.SetReceiverName(name.c_str());
    Readback readback;
    for (;;) {
        const int request = getchar();
        if (request == EOF) return ferror(stdin) ? 1 : 0;
        if (request != 'P') return fail("Invalid Spout poll");
        unsigned w = 0, h = 0;
        HANDLE handle = nullptr;
        DWORD format = 0;
        if (!dx.GetSenderInfo(name.c_str(), w, h, handle, format)) {
            readback.reset();
            dx.ReleaseReceiver();
            if (!reply("WAIT")) return 1;
            continue;
        }
        if (!handle || !valid_size(w, h))
            return fail("Spout input exceeds 4096 x 2160 pixels or has no shared handle");
        if (!dx.ReceiveTexture()) {
            readback.reset();
            if (!reply("WAIT")) return 1;
            continue;
        }
        const bool updated = dx.IsUpdated(); // Clears the SDK's pending update.
        if (updated) readback.reset();
        if (!dx.GetDX11Device() || !dx.GetDX11Context() ||
            FAILED(dx.GetDX11Device()->GetDeviceRemovedReason()))
            return fail("Spout graphics device unavailable");
        // A sender can disappear between GetSenderInfo and ReceiveTexture.
        // Keep the comparison null-safe so a stale registry entry never turns
        // into an undefined std::string/char* comparison.
        const char* current_name = dx.GetSenderName();
        if (!current_name || name != current_name)
            return fail("Spout source changed");
        if (!updated && dx.IsFrameCountEnabled() && !dx.IsFrameNew()) {
            if (!reply("IDLE")) return 1;
        } else if (readback.copy(dx)) {
            return 1;
        }
    }
}

// Keep names byte-exact, even for senders using a local Windows code page.
std::string decode_name(const char* hex) {
    size_t len = strlen(hex);
    if (len % 2 || len > 510) return {};
    std::string result;
    const char* digits = "0123456789abcdef";
    for (size_t i = 0; i < len; i += 2) {
        const char* hi = strchr(digits, hex[i]);
        const char* lo = strchr(digits, hex[i + 1]);
        if (!hi || !lo) return {};
        const int byte = static_cast<int>((hi - digits) * 16 + (lo - digits));
        if (!byte) return {};
        result.push_back(static_cast<char>(byte));
    }
    return result;
}
} // namespace

int main(int argc, char** argv) {
    _setmode(_fileno(stdin), _O_BINARY);
    _setmode(_fileno(stdout), _O_BINARY);
    spoututils::DisableSpoutLog();
    spoutDX dx;
    if (argc == 2 && !strcmp(argv[1], "--list")) return list(dx);
    if (argc != 3) return fail("Expected --list, --send HEX or --receive HEX");
    auto name = decode_name(argv[2]);
    if (name.empty()) return fail("Invalid Spout source name");
    if (!dx.OpenDirectX11() || !dx.GetDX11Device() || !dx.GetDX11Context())
        return fail("Spout requires Direct3D 11");
    if (!strcmp(argv[1], "--send")) return send(dx, name);
    if (!strcmp(argv[1], "--receive")) return receive(dx, name);
    return fail("Unknown Spout command");
}
