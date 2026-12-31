// Private, unmuted Core Audio taps. Only explicit start constructs a tap.
#import <Availability.h>
#import <Foundation/Foundation.h>
#import <CoreAudio/CoreAudio.h>
#import <CoreAudio/HostTime.h>
#include <stdint.h>
#include <stdbool.h>
#include <string.h>

enum {
    VCOldOS = -1, VCGone = -2, VCPolicy = -3, VCStart = -4,
    VCFormat = -5, VCRoute = -6, VCScan = -7,
    VCName = 513, VCFrames = 8192, VCSlots = 16, VCMaxProcesses = 2048
};
typedef struct { char uid[VCName], name[VCName]; } VCOutputRow;

#if __has_include(<CoreAudio/AudioHardwareTapping.h>) && \
    __has_include(<CoreAudio/CATapDescription.h>) && __MAC_OS_X_VERSION_MAX_ALLOWED >= 140200
#import <CoreAudio/AudioHardwareTapping.h>
#import <CoreAudio/CATapDescription.h>
#import <AppKit/NSRunningApplication.h>
#import <dispatch/dispatch.h>
#include <math.h>
#include <stdatomic.h>
#include <unistd.h>

static bool get_prop(AudioObjectID object, AudioObjectPropertySelector key,
                     void *dst, UInt32 bytes) {
    AudioObjectPropertyAddress addr = { key, kAudioObjectPropertyScopeGlobal, 0 };
    UInt32 count = bytes;
    return AudioObjectGetPropertyData(object, &addr, 0, NULL, &count, dst) == noErr
        && count == bytes;
}

static NSString *string_prop(AudioObjectID object, AudioObjectPropertySelector key) {
    CFStringRef string = NULL;
    if (!get_prop(object, key, &string, sizeof(string)) || !string) return nil;
    return CFBridgingRelease(string);
}

static bool copy_name(NSString *name, char *out) {
    if (!name.length || name.length >= VCName) return false;
    NSData *data = [name dataUsingEncoding:NSUTF8StringEncoding allowLossyConversion:NO];
    if (!data.length || data.length >= VCName || memchr(data.bytes, 0, data.length)) return false;
    memcpy(out, data.bytes, data.length);
    out[data.length] = 0;
    return true;
}

// HAL process IDs are transient. Resolve the exact bundle again at startup;
// helper processes under a different identifier are separate choices.
static NSArray<NSNumber *> *processes(NSString *bundle, VCOutputRow *rows,
                                      uint32_t capacity, uint32_t *count)
    API_AVAILABLE(macos(14.2)) {
    AudioObjectPropertyAddress addr = {
        kAudioHardwarePropertyProcessObjectList, kAudioObjectPropertyScopeGlobal, 0
    };
    AudioObjectID ids[VCMaxProcesses];
    UInt32 bytes = 0;
    if (AudioObjectGetPropertyDataSize(kAudioObjectSystemObject, &addr, 0, NULL, &bytes)
            != noErr || bytes > sizeof(ids) || bytes % sizeof(ids[0])) return nil;
    if (bytes && !get_prop(kAudioObjectSystemObject, addr.mSelector, ids, bytes)) return nil;
    NSMutableArray<NSNumber *> *matches = [NSMutableArray array];
    NSMutableSet<NSString *> *seen = [NSMutableSet set];
    for (size_t i = 0; i < bytes / sizeof(ids[0]); ++i) {
        AudioObjectID object = ids[i];
        UInt32 plays = 0;
        pid_t pid = 0;
        if (!object || !get_prop(object, kAudioProcessPropertyIsRunningOutput,
                                 &plays, sizeof(plays)) || !plays ||
            !get_prop(object, kAudioProcessPropertyPID, &pid, sizeof(pid)) ||
            pid <= 0 || pid == getpid()) continue;
        NSString *identifier = string_prop(object, kAudioProcessPropertyBundleID);
        if (!identifier.length) continue;
        if (bundle) {
            if ([identifier isEqualToString:bundle]) [matches addObject:@(object)];
            continue;
        }
        if ([seen containsObject:identifier]) continue;
        [seen addObject:identifier];
        if (*count >= capacity) return nil;
        VCOutputRow *row = &rows[(*count)++];
        NSRunningApplication *app = [NSRunningApplication runningApplicationWithProcessIdentifier:pid];
        NSString *label = app.localizedName;
        if (!copy_name([@"macos:app:" stringByAppendingString:identifier], row->uid) ||
            !copy_name(label.length ? label : identifier, row->name)) row->uid[0] = 0;
    }
    return matches;
}

int32_t vc_output_scan(uint32_t apps, VCOutputRow *rows, uint32_t capacity) {
    if (!rows || !capacity) return VCScan;
    @autoreleasepool {
        if (@available(macOS 14.2, *)) {
            if (!apps) {
                copy_name(@"macos:system", rows[0].uid);
                NSString *lang = NSLocale.preferredLanguages.firstObject;
                copy_name([lang hasPrefix:@"zh"] ? @"系统输出" : @"System output", rows[0].name);
                return 1;
            }
            uint32_t count = 0;
            if (!processes(nil, rows, capacity, &count)) return VCScan;
            return (int32_t)count;
        }
        return VCOldOS;
    }
}

typedef struct {
    UInt64 host;
    UInt32 frames;
    bool gap;
    float mono[VCFrames];
} VCBlock;

typedef struct {
    atomic_bool stopped;
    atomic_int status; // 0: opening; positive: stream rate; negative: error.
    atomic_uint write, read;
    bool gap;
    bool hasPosition;
    double nextPosition;
    VCBlock slots[VCSlots];
} VCStream;

// The HAL retains the block and the block retains this buffer. A late driver
// callback never touches the session, an Objective-C property or Rust memory.
@interface VCOutputBuffer : NSObject {
@public
    VCStream stream;
}
@end
@implementation VCOutputBuffer
@end

static void receive(VCStream *stream, const AudioBufferList *input, const AudioTimeStamp *time) {
    if (atomic_load_explicit(&stream->stopped, memory_order_acquire)) return;
    if (!input || !input->mNumberBuffers) { stream->gap = true; return; }
    const AudioBuffer *buf = &input->mBuffers[0];
    if (!buf->mData || !buf->mDataByteSize) { stream->gap = true; return; }
    if (input->mNumberBuffers != 1 || buf->mNumberChannels != 1 ||
        buf->mDataByteSize % sizeof(float) || buf->mDataByteSize > VCFrames * sizeof(float)) {
        atomic_store_explicit(&stream->status, VCFormat, memory_order_release);
        return;
    }
    unsigned write = atomic_load_explicit(&stream->write, memory_order_relaxed);
    unsigned next = (write + 1) % VCSlots;
    if (next == atomic_load_explicit(&stream->read, memory_order_acquire)) {
        stream->gap = true;
        return;
    }
    VCBlock *block = &stream->slots[write];
    block->frames = buf->mDataByteSize / sizeof(float);
    block->host = time && (time->mFlags & kAudioTimeStampHostTimeValid)
        ? time->mHostTime : 0;
    bool valid = time && (time->mFlags & kAudioTimeStampSampleTimeValid);
    block->gap = stream->gap || (valid && stream->hasPosition &&
                                  fabs(time->mSampleTime - stream->nextPosition) > 0.5);
    stream->hasPosition = valid;
    if (valid) stream->nextPosition = time->mSampleTime + block->frames;
    stream->gap = false;
    memcpy(block->mono, buf->mData, buf->mDataByteSize);
    atomic_store_explicit(&stream->write, next, memory_order_release);
}

@interface VCOutputSession : NSObject {
@public
    VCOutputBuffer *buffer;
    NSString *bundle;
    NSArray<NSNumber *> *members;
    AudioObjectID tap;
    AudioObjectID aggregate;
    AudioDeviceIOProcID io;
    bool started;
    atomic_ullong checked;
    atomic_bool checking;
}
@end
@implementation VCOutputSession
@end

// A permission dialog can block the first HAL start. Serialize starts and
// teardown here, not on the UI, audio callback or analysis worker.
static dispatch_queue_t control_queue(void) {
    static dispatch_queue_t queue;
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        queue = dispatch_queue_create("io.voidcast.audio.output", DISPATCH_QUEUE_SERIAL);
    });
    return queue;
}

static dispatch_semaphore_t session_slots(void) {
    static dispatch_semaphore_t slots;
    static dispatch_once_t once;
    dispatch_once(&once, ^{ slots = dispatch_semaphore_create(2); });
    return slots;
}

static bool still_present(VCOutputSession *s) API_AVAILABLE(macos(14.2)) {
    for (NSNumber *object in s->members) {
        NSString *identifier = string_prop(object.unsignedIntValue, kAudioProcessPropertyBundleID);
        if (![s->bundle isEqualToString:identifier]) return false;
    }
    return !s->bundle || s->members.count != 0;
}

static int stream_rate(VCOutputSession *s) API_AVAILABLE(macos(14.2)) {
    AudioStreamBasicDescription format = {0};
    Float64 rate = 0;
    if (!get_prop(s->tap, kAudioTapPropertyFormat, &format, sizeof(format)) ||
        format.mFormatID != kAudioFormatLinearPCM || format.mBitsPerChannel != 32 ||
        !(format.mFormatFlags & kAudioFormatFlagIsFloat) ||
        (format.mFormatFlags & kAudioFormatFlagIsBigEndian) ||
        format.mChannelsPerFrame != 1 || format.mBytesPerFrame != sizeof(float) ||
        !get_prop(s->aggregate, kAudioDevicePropertyNominalSampleRate, &rate, sizeof(rate)) ||
        !(rate >= 8000 && rate <= 192000) || rate != round(rate) ||
        rate != format.mSampleRate) return VCFormat;
    return (int)rate;
}

static void shutdown_session(VCOutputSession *s) API_AVAILABLE(macos(14.2)) {
    if (s->started) AudioDeviceStop(s->aggregate, s->io);
    if (s->io) AudioDeviceDestroyIOProcID(s->aggregate, s->io);
    if (s->aggregate) AudioHardwareDestroyAggregateDevice(s->aggregate);
    if (s->tap) AudioHardwareDestroyProcessTap(s->tap);
}

static int begin(VCOutputSession *s, NSString *uid) API_AVAILABLE(macos(14.2)) {
    id purpose = [NSBundle.mainBundle objectForInfoDictionaryKey:@"NSAudioCaptureUsageDescription"];
    if (![purpose isKindOfClass:NSString.class] || ![(NSString *)purpose length]) return VCPolicy;
    VCOutputBuffer *buffer = s->buffer;
    CATapDescription *desc = nil;
    if ([uid isEqualToString:@"macos:system"]) {
        desc = [[CATapDescription alloc] initMonoGlobalTapButExcludeProcesses:@[]];
    } else if ([uid hasPrefix:@"macos:app:"]) {
        s->bundle = [uid substringFromIndex:@"macos:app:".length];
        if (!s->bundle.length) return VCGone;
        s->members = processes(s->bundle, NULL, 0, NULL);
        if (!s->members.count) return VCGone;
        desc = [[CATapDescription alloc] initMonoMixdownOfProcesses:s->members];
    } else return VCGone;
    if (!desc || atomic_load(&buffer->stream.stopped)) return VCStart;
    [desc setName:@"VoidCast Beat"];
    [desc setPrivate:YES];
    [desc setMuteBehavior:CATapUnmuted];
    if (AudioHardwareCreateProcessTap(desc, &s->tap) != noErr || !s->tap) return VCStart;
    NSString *tapID = string_prop(s->tap, kAudioTapPropertyUID);
    if (!tapID.length || atomic_load(&buffer->stream.stopped)) return VCStart;
    NSDictionary *options = @{
        @kAudioAggregateDeviceNameKey: @"VoidCast Beat",
        @kAudioAggregateDeviceUIDKey: [@"io.voidcast.output." stringByAppendingString:NSUUID.UUID.UUIDString],
        @kAudioAggregateDeviceIsPrivateKey: @YES,
        @kAudioAggregateDeviceTapAutoStartKey: @NO,
        @kAudioAggregateDeviceTapListKey: @[@{
            @kAudioSubTapUIDKey: tapID, @kAudioSubTapDriftCompensationKey: @YES
        }]
    };
    if (AudioHardwareCreateAggregateDevice((__bridge CFDictionaryRef)options, &s->aggregate)
            != noErr || !s->aggregate) return VCStart;
    // Match the private, tap-only aggregate to the source. Never set the physical device rate.
    AudioStreamBasicDescription format = {0};
    Float64 current = 0;
    if (!get_prop(s->tap, kAudioTapPropertyFormat, &format, sizeof(format)) ||
        !(format.mSampleRate >= 8000 && format.mSampleRate <= 192000) ||
        !get_prop(s->aggregate, kAudioDevicePropertyNominalSampleRate, &current, sizeof(current)))
        return VCFormat;
    if (current != format.mSampleRate) {
        AudioObjectPropertyAddress rate = {
            kAudioDevicePropertyNominalSampleRate, kAudioObjectPropertyScopeGlobal, 0
        };
        if (AudioObjectSetPropertyData(s->aggregate, &rate, 0, NULL, sizeof(Float64),
                                       &format.mSampleRate) != noErr) return VCFormat;
    }
    if (!still_present(s) || atomic_load(&buffer->stream.stopped)) return VCGone;
    OSStatus status = AudioDeviceCreateIOProcIDWithBlock(&s->io, s->aggregate, NULL,
        ^(const AudioTimeStamp *now, const AudioBufferList *input, const AudioTimeStamp *time,
          AudioBufferList *output, const AudioTimeStamp *outputTime) {
            (void)now; (void)output; (void)outputTime;
            receive(&buffer->stream, input, time);
        });
    if (status != noErr || !s->io) return VCStart;
    if (!still_present(s) || atomic_load(&buffer->stream.stopped)) return VCGone;
    if (AudioDeviceStart(s->aggregate, s->io) != noErr) return VCStart;
    s->started = true;
    if (!still_present(s) || atomic_load(&buffer->stream.stopped)) return VCGone;
    atomic_store(&s->checked, AudioGetCurrentHostTime());
    return stream_rate(s);
}

void *vc_output_open(const char *source, int32_t *error) {
    *error = VCOldOS;
    @autoreleasepool {
        if (@available(macOS 14.2, *)) {
            *error = VCStart;
            if (!source) return NULL;
            NSString *uid = [NSString stringWithUTF8String:source];
            if (!uid.length) return NULL;
            VCOutputSession *s = [VCOutputSession new];
            if (!s) return NULL;
            s->buffer = [VCOutputBuffer new];
            if (!s->buffer) return NULL;
            if (dispatch_semaphore_wait(session_slots(), DISPATCH_TIME_NOW) != 0) return NULL;
            VCStream *stream = &s->buffer->stream;
            atomic_init(&stream->read, 0);
            atomic_init(&stream->write, 0);
            atomic_init(&stream->status, 0);
            atomic_init(&stream->stopped, false);
            atomic_init(&s->checked, 0);
            atomic_init(&s->checking, false);
            dispatch_async(control_queue(), ^{
                @autoreleasepool {
                    if (atomic_load(&stream->stopped)) return;
                    int result = begin(s, uid), opening = 0;
                    atomic_compare_exchange_strong(&stream->status, &opening, result);
                }
            });
            return (__bridge_retained void *)s;
        }
        return NULL;
    }
}

void vc_output_close(void *context) {
    if (!context) return;
    @autoreleasepool {
        VCOutputSession *s = (__bridge_transfer VCOutputSession *)context;
        atomic_store(&s->buffer->stream.stopped, true);
        if (@available(macOS 14.2, *)) {
            dispatch_async(control_queue(), ^{
                @autoreleasepool { shutdown_session(s); }
                dispatch_semaphore_signal(session_slots());
            });
        }
    }
}

int32_t vc_output_read(void *context, float *samples, uint32_t capacity,
                       uint32_t *rate, uint64_t *ageNs, uint32_t *gap) {
    if (!context || !samples || !rate || !ageNs || !gap) return VCFormat;
    @autoreleasepool {
        if (@available(macOS 14.2, *)) {
            VCOutputSession *s = (__bridge VCOutputSession *)context;
            VCStream *stream = &s->buffer->stream;
            int hz = atomic_load_explicit(&stream->status, memory_order_acquire);
            if (hz <= 0) return hz;
            *rate = (uint32_t)hz;
            UInt64 now = AudioGetCurrentHostTime();
            UInt64 checked = atomic_load(&s->checked);
            UInt64 since = now > checked ? AudioConvertHostTimeToNanos(now - checked) : 0;
            if (since >= 1500000000ULL) return VCRoute;
            if (since >= 250000000ULL && !atomic_exchange(&s->checking, true)) {
                dispatch_async(control_queue(), ^{
                    @autoreleasepool {
                        if (atomic_load(&stream->stopped)) return;
                        if (!still_present(s) || stream_rate(s) != hz)
                            atomic_store(&stream->status, VCRoute);
                        atomic_store(&s->checked, AudioGetCurrentHostTime());
                        atomic_store(&s->checking, false);
                    }
                });
            }
            unsigned read = atomic_load_explicit(&stream->read, memory_order_relaxed);
            if (read == atomic_load_explicit(&stream->write, memory_order_acquire)) return 0;
            const VCBlock *block = &stream->slots[read];
            UInt32 frames = block->frames;
            if (frames > capacity) return VCFormat;
            *ageNs = 0;
            if (block->host && block->host < now) {
                UInt64 elapsed = AudioConvertHostTimeToNanos(now - block->host);
                UInt64 duration = ((UInt64)frames * 1000000000ULL) / hz;
                if (elapsed > duration) *ageNs = elapsed - duration;
            }
            *gap = block->gap;
            memcpy(samples, block->mono, frames * sizeof(float));
            atomic_store_explicit(&stream->read, (read + 1) % VCSlots, memory_order_release);
            return (int32_t)frames;
        }
        return VCOldOS;
    }
}
#else
int32_t vc_output_scan(uint32_t apps, VCOutputRow *rows, uint32_t capacity) {
    (void)apps; (void)rows; (void)capacity;
    return VCOldOS;
}
void *vc_output_open(const char *source, int32_t *error) {
    (void)source;
    *error = VCOldOS;
    return NULL;
}
void vc_output_close(void *context) { (void)context; }
int32_t vc_output_read(void *context, float *samples, uint32_t capacity,
                       uint32_t *rate, uint64_t *ageNs, uint32_t *gap) {
    (void)context; (void)samples; (void)capacity; (void)rate; (void)ageNs; (void)gap;
    return VCOldOS;
}
#endif
