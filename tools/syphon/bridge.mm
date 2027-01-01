// macOS local GPU sharing. One process per direction. The pipe protocol
// matches tools/spout/bridge.cpp. --shared-v1 keeps pixels off that pipe and
// transfers only framed control messages over a socket. No NSApplication or UI.
#import <AppKit/AppKit.h>
#import <CoreFoundation/CoreFoundation.h>
#import <Foundation/Foundation.h>
#import <Metal/Metal.h>
#import <Syphon/SyphonMetalClient.h>
#import <Syphon/SyphonMetalServer.h>
#import <Syphon/SyphonServerDirectory.h>
#import <dispatch/dispatch.h>
#include <cerrno>
#include <csignal>
#include <cstdint>
#include <cstring>
#include <libkern/OSByteOrder.h>
#include <memory>
#include <sys/mman.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <unistd.h>

namespace {
constexpr size_t kMaxName = 255;
constexpr NSUInteger kMaxPixels = 4096 * 2160;
constexpr size_t kID = 36; // UUID, then a tab, then a UTF-8 display label
constexpr MTLPixelFormat kFormat = MTLPixelFormatBGRA8Unorm;

bool validSize(NSUInteger w, NSUInteger h) {
    return w && h && w <= 4096 && h <= 4096 && w * h <= kMaxPixels;
}

ssize_t readSome(void *p, size_t n) {
    ssize_t got;
    do { got = read(STDIN_FILENO, p, n); } while (got < 0 && errno == EINTR);
    return got;
}

bool readAll(void *p, size_t n) {
    auto *bytes = static_cast<uint8_t *>(p);
    while (n) {
        const ssize_t got = readSome(bytes, n);
        if (got <= 0) return false;
        bytes += got;
        n -= got;
    }
    return true;
}

bool writeAll(const void *p, size_t n) {
    auto *bytes = static_cast<const uint8_t *>(p);
    while (n) {
        const ssize_t sent = write(STDOUT_FILENO, bytes, n);
        if (sent < 0 && errno == EINTR) continue;
        if (sent <= 0) return false;
        bytes += sent;
        n -= sent;
    }
    return true;
}

bool reply(const char *tag, uint32_t a = 0, uint32_t b = 0,
           const void *body = nullptr, size_t size = 0) {
    uint32_t header[] = {0, OSSwapHostToLittleInt32(a), OSSwapHostToLittleInt32(b)};
    memcpy(header, tag, 4);
    return writeAll(header, sizeof(header)) && writeAll(body, size);
}

bool fail(const char *message) {
    const size_t n = strlen(message);
    reply("FAIL", uint32_t(n), 0, message, n);
    return false;
}

int digit(char c) {
    if (c >= '0' && c <= '9') return c - '0';
    if (c >= 'a' && c <= 'f') return c - 'a' + 10;
    if (c >= 'A' && c <= 'F') return c - 'A' + 10;
    return -1;
}

NSString *decode(const char *hex) {
    const size_t n = strlen(hex);
    if (!n || n % 2 || n > 2 * kMaxName) return nil;
    uint8_t raw[kMaxName];
    for (size_t i = 0; i < n / 2; ++i) {
        int hi = digit(hex[2 * i]), lo = digit(hex[2 * i + 1]);
        if (hi < 0 || lo < 0 || !(hi || lo)) return nil;
        raw[i] = uint8_t(hi * 16 + lo);
    }
    return [[NSString alloc] initWithBytes:raw length:n / 2 encoding:NSUTF8StringEncoding];
}

bool clean(NSString *s) {
    return [s isKindOfClass:NSString.class] && s.length &&
           [s rangeOfCharacterFromSet:NSCharacterSet.controlCharacterSet].location == NSNotFound &&
           [s stringByTrimmingCharactersInSet:NSCharacterSet.whitespaceAndNewlineCharacterSet].length;
}

NSString *canonicalID(NSString *s) {
    if (![s isKindOfClass:NSString.class] || s.length != kID) return nil;
    return [[NSUUID alloc] initWithUUIDString:s].UUIDString;
}

NSString *sourceID(NSDictionary *entry) {
    // Current Syphon IDs are info.v002.Syphon.<UUID>. Keep the original
    // dictionary (including the prefix) untouched for Syphon's IPC.
    NSString *raw = entry[SyphonServerDescriptionUUIDKey];
    if (![raw isKindOfClass:NSString.class]) return nil;
    NSString *prefix = @"info.v002.Syphon.";
    return canonicalID([raw hasPrefix:prefix] ? [raw substringFromIndex:prefix.length] : raw);
}

NSData *wireName(NSDictionary *entry, bool publishing = false) {
    NSString *uuid = sourceID(entry);
    NSString *name = entry[SyphonServerDescriptionNameKey] ?: @"";
    NSString *app = entry[SyphonServerDescriptionAppNameKey] ?: @"";
    if (!uuid || ![name isKindOfClass:NSString.class] || ![app isKindOfClass:NSString.class])
        return nil;

    // Only our own Program output is reserved. Another app may legitimately
    // use the same server name. Studio also compares the actual publisher ID.
    if (!publishing && [name isEqualToString:@"VoidCast Program"]) {
        NSString *local = NSRunningApplication.currentApplication.localizedName
                          ?: NSProcessInfo.processInfo.processName;
        if ([app isEqualToString:local]) return nil;
    }
    NSString *label = name.length ? name : app;
    if (app.length && name.length && ![app isEqualToString:name])
        label = [NSString stringWithFormat:@"%@ · %@", app, name];
    if (!clean(label)) return nil;
    // Truncate only the label, never a UUID or a UTF-8 code point.
    NSString *identity = [NSString stringWithFormat:@"%@\t%@", uuid, label];
    uint8_t raw[kMaxName];
    NSUInteger n = 0;
    [identity getBytes:raw maxLength:sizeof(raw) usedLength:&n encoding:NSUTF8StringEncoding
               options:0 range:NSMakeRange(0, identity.length) remainingRange:nullptr];
    return n > kID + 1 ? [NSData dataWithBytes:raw length:n] : nil;
}

bool sendName(NSData *identity) {
    return reply("NAME", uint32_t(identity.length), 0, identity.bytes, identity.length);
}

bool listSources() {
    // Discovery is asynchronous. A fresh process asks only the local Syphon
    // directory and services distributed notifications for a bounded interval.
    [NSRunLoop.currentRunLoop runUntilDate:[NSDate dateWithTimeIntervalSinceNow:0.55]];
    NSMutableSet *seen = [NSMutableSet set];
    for (NSDictionary *entry in SyphonServerDirectory.sharedDirectory.servers) {
        NSData *identity = wireName(entry);
        if (!identity) continue;
        NSString *uuid = sourceID(entry);
        if ([seen containsObject:uuid]) continue;
        if (!sendName(identity)) return false;
        [seen addObject:uuid];
        if (seen.count == 256) break;
    }
    return reply("DONE");
}

NSDictionary *findSource(NSString *target) {
    // Never fall back to the first, or to a similarly named, server. A new
    // publisher with a different UUID needs to be selected explicitly.
    NSDictionary *match = nil;
    for (NSDictionary *entry in SyphonServerDirectory.sharedDirectory.servers) {
        if (![sourceID(entry) isEqualToString:target] || !wireName(entry)) continue;
        if (match) return nil;
        match = entry;
    }
    return match;
}

// This object lives on the bridge worker. Only one request can be in flight;
// completing the command before replying also fences reuse of the same buffer.
struct Bridge {
    id<MTLDevice> device = MTLCreateSystemDefaultDevice();
    id<MTLCommandQueue> queue = [device newCommandQueue];
    id<MTLBuffer> staging = nil;
    id<MTLTexture> upload = nil;
    SyphonMetalServer *server = nil;
    SyphonMetalClient *client = nil;
    NSTimeInterval checkDirectoryAt = 0;

    ~Bridge() {
        [client stop];
        [server stop];
    }

    // Optional shared transport. The sender gives us a private, already
    // unlinked POSIX memory object on fd 0 and a local control socket on
    // fd 1. No names or paths on the wire. Acknowledgements fence reuse of
    // this one frame; waitUntilCompleted remains mandatory in both directions.
    std::shared_ptr<void> slot;
    bool direct = false;

    bool mapFrames() {
        constexpr NSUInteger bytes = kMaxPixels * 4;
        struct stat info{};
        // Darwin's anonymous shm descriptors have no file type and no links.
        // Never let this mode read or write a regular file.
        if (fstat(STDIN_FILENO, &info) != 0 || info.st_size != bytes ||
            info.st_nlink != 0 || (info.st_mode & S_IFMT) != 0) return false;
        void *p = mmap(nullptr, bytes, PROT_READ | PROT_WRITE, MAP_SHARED, STDIN_FILENO, 0);
        if (p == MAP_FAILED) return false;
        // Metal may retain the buffer after Bridge is destroyed. Capture
        // the mapping in the finalizer and release it exactly once, including
        // on a nil buffer or an exception during creation.
        slot = std::shared_ptr<void>(p, [](void *base) {
            munmap(base, bytes);
        });
        if (!device.hasUnifiedMemory) return true;
        const auto lifetime = slot;
        @try {
            staging = [device newBufferWithBytesNoCopy:p length:bytes
                                               options:MTLResourceStorageModeShared
                                           deallocator:^(void *, NSUInteger) { (void)lifetime; }];
        } @catch (NSException *exception) {
            (void)exception;
            staging = nil;
        }
        direct = staging != nil && staging.contents == p && staging.length >= bytes;
        if (!direct) staging = nil;
        return true;
    }

    bool negotiate() {
        int kind = 0;
        socklen_t n = sizeof(kind);
        struct sockaddr_storage address{};
        socklen_t len = sizeof(address);
        if (getsockopt(STDOUT_FILENO, SOL_SOCKET, SO_TYPE, &kind, &n) ||
            kind != SOCK_STREAM || getpeername(STDOUT_FILENO, (sockaddr *)&address, &len) ||
            address.ss_family != AF_UNIX) return false;
        const bool mapped = mapFrames();
        // In either mode, use the socket for subsequent control traffic.
        // If the OS cannot share this buffer, keep the original protocol.
        if (dup2(STDOUT_FILENO, STDIN_FILENO) < 0) return false;
        return reply(mapped ? "MAP1" : "PIPE");
    }

    bool reserve(NSUInteger n) {
        if (staging.length < n)
            staging = [device newBufferWithLength:n options:MTLResourceStorageModeShared];
        return staging && staging.contents;
    }

    bool prepareUpload(NSUInteger w, NSUInteger h) {
        if (upload.width == w && upload.height == h) return true;
        upload = nil;
        auto desc = [MTLTextureDescriptor texture2DDescriptorWithPixelFormat:kFormat
                                                        width:w height:h mipmapped:NO];
        desc.usage = MTLTextureUsageShaderRead;
        // Aligned Apple GPU frames can be published straight from a texture
        // view over the staging buffer. Intel and odd pitches use a GPU blit.
        if (@available(macOS 11.0, *)) {
            if ([device supportsFamily:MTLGPUFamilyApple1]) {
                NSUInteger align = [device minimumLinearTextureAlignmentForPixelFormat:kFormat];
                if (align && (w * 4) % align == 0) {
                    desc.storageMode = MTLStorageModeShared;
                    upload = [staging newTextureWithDescriptor:desc offset:0 bytesPerRow:w * 4];
                }
            }
        }
        if (!upload) {
            desc.storageMode = MTLStorageModePrivate;
            upload = [device newTextureWithDescriptor:desc];
        }
        return upload != nil;
    }

    bool publish(NSString *name) {
        uint32_t dims[2];
        if (!readAll(dims, sizeof(dims))) return fail("Incomplete Syphon frame header");
        const NSUInteger w = OSSwapLittleToHostInt32(dims[0]);
        const NSUInteger h = OSSwapLittleToHostInt32(dims[1]);
        if (!validSize(w, h)) return fail("Invalid Syphon frame size");
        if (!reserve(w * h * 4)) return fail("Metal upload buffer unavailable");
        if (slot) {
            if (!direct) memcpy(staging.contents, slot.get(), w * h * 4);
        } else if (!readAll(staging.contents, w * h * 4)) {
            return fail("Incomplete Syphon frame");
        }
        if (!prepareUpload(w, h)) return fail("Metal upload texture unavailable");

        const bool first = !server;
        if (first) {
            server = [[SyphonMetalServer alloc] initWithName:name device:device options:nil];
            if (!server) return fail("Could not start Syphon Metal server");
        }
        id<MTLCommandBuffer> command = [queue commandBuffer];
        if (!command) return fail("Metal command buffer unavailable");
        if (!upload.buffer) {
            id<MTLBlitCommandEncoder> blit = [command blitCommandEncoder];
            if (!blit) return fail("Metal upload encoder unavailable");
            [blit copyFromBuffer:staging sourceOffset:0 sourceBytesPerRow:w * 4
             sourceBytesPerImage:0 sourceSize:MTLSizeMake(w, h, 1)
                       toTexture:upload destinationSlice:0 destinationLevel:0
               destinationOrigin:MTLOriginMake(0, 0, 0)];
            [blit endEncoding];
        }
        // Top-left BGRA8, unmodified alpha. The matching Metal pixel format
        // and orientation let Syphon blit without resampling or color changes.
        [server publishFrameTexture:upload onCommandBuffer:command
                        imageRegion:NSMakeRect(0, 0, w, h) flipped:NO];
        [command commit];
        [command waitUntilCompleted];
        if (command.status != MTLCommandBufferStatusCompleted || ![server newFrameImage])
            return fail("Syphon Metal publish failed");
        if (!first) return reply("SENT");
        NSData *identity = wireName(server.serverDescription, true);
        return identity ? sendName(identity) : fail("Invalid Syphon server identity");
    }

    bool connected(NSString *uuid) {
        // Poll validity cheaply every frame. Also notice a directory retirement
        // if the final client message was lost when the producer shut down.
        const NSTimeInterval now = NSProcessInfo.processInfo.systemUptime;
        if (client.isValid && now < checkDirectoryAt) return true;
        NSDictionary *entry = findSource(uuid);
        checkDirectoryAt = now + 0.25;
        if (entry && client.isValid) return true;
        [client stop];
        client = nil;
        if (entry) {
            client = [[SyphonMetalClient alloc] initWithServerDescription:entry
                              device:device options:nil newFrameHandler:nil];
        }
        return client.isValid;
    }

    bool poll(NSString *uuid) {
        if (!connected(uuid)) return reply("WAIT");
        if (!client.hasNewFrame) return reply("IDLE");
        id<MTLTexture> image = [client newFrameImage];
        if (!image) return reply("WAIT");
        const NSUInteger w = image.width, h = image.height;
        if (!validSize(w, h) || image.pixelFormat != kFormat)
            return fail("Unsupported Syphon texture");
        const NSUInteger n = w * h * 4;
        if (!reserve(n)) return fail("Metal readback buffer unavailable");
        id<MTLCommandBuffer> command = [queue commandBuffer];
        id<MTLBlitCommandEncoder> blit = [command blitCommandEncoder];
        if (!blit) return fail("Metal readback encoder unavailable");
        // Let Metal handle the IOSurface pitch. Never copy padding or read
        // the surface on the CPU, including on machines with discrete GPUs.
        [blit copyFromTexture:image sourceSlice:0 sourceLevel:0
                 sourceOrigin:MTLOriginMake(0, 0, 0) sourceSize:MTLSizeMake(w, h, 1)
                     toBuffer:staging destinationOffset:0 destinationBytesPerRow:w * 4
      destinationBytesPerImage:0];
        [blit endEncoding];
        [command commit];
        [command waitUntilCompleted];
        if (command.status != MTLCommandBufferStatusCompleted)
            return fail("Syphon Metal readback failed");
        if (!client.isValid) return reply("WAIT");
        if (slot) {
            if (!direct) memcpy(slot.get(), staging.contents, n);
            return reply("MAPF", uint32_t(w), uint32_t(h));
        }
        return reply("BGRA", uint32_t(w), uint32_t(h), staging.contents, n);
    }
};

bool stream(bool sending, NSString *target, bool shared) {
    Bridge bridge;
    if (!bridge.queue) return fail("Metal device unavailable");
    if (shared && !bridge.negotiate()) return false;
    for (;;) {
        @autoreleasepool {
            char request;
            const ssize_t n = readSome(&request, 1);
            if (!n) return true; // Closing stdin retires the server even when idle.
            if (n < 0 || request != (sending ? 'S' : 'P'))
                return fail("Invalid Syphon request");
            if (!(sending ? bridge.publish(target) : bridge.poll(target))) return false;
        }
    }
}

int run(int argc, char **argv) {
    if (!SyphonMetalServer.class || !SyphonMetalClient.class) {
        fail("Syphon Metal framework unavailable");
        return 1;
    }
    if (argc == 2 && !strcmp(argv[1], "--version")) {
        constexpr char version[] = "VoidCast Syphon 1 (Metal)\n";
        return writeAll(version, sizeof(version) - 1) ? 0 : 1;
    }

    // The directory and server announce over NSDistributedNotificationCenter.
    // Keep the main run loop responsive even if Studio never sends another
    // request or is blocked reading a 4K frame. No window or event loop UI.
    NSRunLoop *loop = NSRunLoop.currentRunLoop;
    [loop addPort:[NSPort port] forMode:NSDefaultRunLoopMode];
    [SyphonServerDirectory sharedDirectory];
    if (argc == 2 && !strcmp(argv[1], "--list")) return listSources() ? 0 : 1;

    const bool shared = argc == 4 && !strcmp(argv[3], "--shared-v1");
    if (shared) --argc;
    NSString *arg = argc == 3 ? decode(argv[2]) : nil;
    const bool sending = argc == 3 && !strcmp(argv[1], "--send");
    NSString *target = nil;
    if (sending) {
        if (clean(arg) && strlen(argv[2]) <= 2 * (kMaxName - kID - 1)) target = arg;
    } else if (argc == 3 && !strcmp(argv[1], "--receive") && arg.length > kID + 1 &&
               [arg characterAtIndex:kID] == '\t' && clean([arg substringFromIndex:kID + 1])) {
        target = canonicalID([arg substringToIndex:kID]);
    }
    if (!target) {
        fail("Invalid Syphon mode, name or source UUID");
        return 1;
    }

    __block int status = -1;
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        @autoreleasepool {
            int result = 1;
            @try {
                result = stream(sending, target, shared) ? 0 : 1;
            } @catch (NSException *exception) {
                (void)exception;
                fail("Syphon or Metal rejected the operation");
            }
            dispatch_async(dispatch_get_main_queue(), ^{
                status = result;
                CFRunLoopStop(CFRunLoopGetMain());
            });
        }
    });
    while (status < 0) {
        @autoreleasepool {
            [loop runMode:NSDefaultRunLoopMode beforeDate:NSDate.distantFuture];
        }
    }
    return status;
}
} // namespace

int main(int argc, char **argv) {
    signal(SIGPIPE, SIG_IGN);
    @autoreleasepool {
        return run(argc, argv);
    }
}
