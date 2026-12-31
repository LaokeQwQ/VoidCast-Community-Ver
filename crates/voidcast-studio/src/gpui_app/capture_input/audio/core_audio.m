// The Rust capture worker owns this run loop. Queue callbacks run on the same thread.
#import <AVFoundation/AVFoundation.h>
#import <AudioToolbox/AudioToolbox.h>
#import <CoreAudio/CoreAudio.h>
#import <CoreAudio/HostTime.h>
#import <Foundation/Foundation.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

enum { VCNameBytes = 513, VCMaxDevices = 256, VCMaxFrames = 48000 };

typedef struct {
    AudioDeviceID id;
    char uid[VCNameBytes];
    char name[VCNameBytes];
} VCDevice;

typedef struct {
    AudioQueueRef queue;
    AudioDeviceID device;
    CFStringRef uid;
    UInt32 rate;
    UInt32 capacity;
    UInt32 count;
    UInt64 hostTime;
    UInt64 checked;
    atomic_bool routeChanged;
    bool failed;
    bool dropped;
    float samples[];
} VCInput;

static bool read_global(AudioObjectID id, AudioObjectPropertySelector selector,
                        void *dst, UInt32 size) {
    AudioObjectPropertyAddress addr = { selector, kAudioObjectPropertyScopeGlobal, 0 };
    UInt32 sizeOut = size;
    return AudioObjectGetPropertyData(id, &addr, 0, NULL, &sizeOut, dst) == noErr
        && sizeOut == size;
}

static bool device_string(AudioDeviceID id, AudioObjectPropertySelector property, char *dst) {
    CFStringRef value = NULL;
    if (!read_global(id, property, &value, sizeof(value)) || !value) return false;
    CFIndex len = CFStringGetLength(value), bytes = 0;
    bool ok = len > 0 && len < VCNameBytes &&
        CFStringGetBytes(value, CFRangeMake(0, len), kCFStringEncodingUTF8, 0, false,
                         (UInt8 *)dst, VCNameBytes - 1, &bytes) == len &&
        bytes > 0 && !memchr(dst, 0, (size_t)bytes);
    if (ok) dst[bytes] = 0;
    CFRelease(value);
    return ok;
}

static bool has_inputs(AudioDeviceID id) {
    AudioObjectPropertyAddress addr = {
        kAudioDevicePropertyStreams, kAudioObjectPropertyScopeInput, 0
    };
    UInt32 bytes = 0, alive = 0;
    return read_global(id, kAudioDevicePropertyDeviceIsAlive, &alive, sizeof(alive)) && alive
        && AudioObjectGetPropertyDataSize(id, &addr, 0, NULL, &bytes) == noErr
        && bytes >= sizeof(AudioStreamID);
}

// Read-only HAL metadata. Never set the shared device clock or period. Zero
// denotes unavailable so the UI never presents a guessed driver value.
void vc_audio_format(AudioDeviceID id, UInt32 *rate, UInt32 *period) {
    Float64 nominal = 0;
    UInt32 frames = 0;
    *rate = *period = 0;
    if (read_global(id, kAudioDevicePropertyNominalSampleRate, &nominal, sizeof(nominal))
        && nominal >= 8000 && nominal <= 192000 && nominal == (UInt32)nominal)
        *rate = (UInt32)nominal;
    if (read_global(id, kAudioDevicePropertyBufferFrameSize, &frames, sizeof(frames))
        && frames <= VCMaxFrames)
        *period = frames;
}

// A scan reads HAL metadata only. It never starts a queue or requests access.
int32_t vc_audio_scan(VCDevice *rows, uint32_t capacity) {
    if (!rows || !capacity) return -1;
    AudioObjectPropertyAddress addr = {
        kAudioHardwarePropertyDevices, kAudioObjectPropertyScopeGlobal, 0
    };
    AudioDeviceID ids[VCMaxDevices];
    UInt32 bytes = 0;
    if (AudioObjectGetPropertyDataSize(kAudioObjectSystemObject, &addr, 0, NULL, &bytes)
            != noErr || bytes > sizeof(ids) || bytes % sizeof(ids[0])) return -1;
    if (!bytes) return 0;
    if (!read_global(kAudioObjectSystemObject, addr.mSelector, ids, bytes)) return -1;
    uint32_t count = 0;
    for (size_t i = 0; i < bytes / sizeof(ids[0]); i++) {
        if (!has_inputs(ids[i])) continue;
        if (count == capacity) return -1;
        VCDevice *row = &rows[count++];
        row->id = ids[i];
        if (!device_string(ids[i], kAudioDevicePropertyDeviceUID, row->uid) ||
            !device_string(ids[i], kAudioObjectPropertyName, row->name)) row->id = 0;
        if (row->id && strncmp(row->uid, "io.voidcast.output.", sizeof("io.voidcast.output.") - 1) == 0)
            --count;
    }
    return (int32_t)count;
}

// 1 allowed, 0 undecided, -1 denied, -2 missing purpose string or unsupported system.
int32_t vc_audio_permission(int32_t request) {
    @autoreleasepool {
        if (@available(macOS 10.14, *)) {
            id purpose = [NSBundle.mainBundle objectForInfoDictionaryKey:@"NSMicrophoneUsageDescription"];
            if (![purpose isKindOfClass:NSString.class] || [(NSString *)purpose length] == 0)
                return -2;
            switch ([AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeAudio]) {
                case AVAuthorizationStatusAuthorized: return 1;
                case AVAuthorizationStatusNotDetermined:
                    if (request) {
                        // No worker or device state is retained by the permission dialog.
                        [AVCaptureDevice requestAccessForMediaType:AVMediaTypeAudio
                            completionHandler:^(BOOL granted) { (void)granted; }];
                    }
                    return 0;
                default: return -1;
            }
        }
        return -2;
    }
}

static bool same_device(VCInput *input) {
    CFStringRef uid = NULL;
    if (!has_inputs(input->device) ||
        !read_global(input->device, kAudioDevicePropertyDeviceUID, &uid, sizeof(uid)) || !uid)
        return false;
    bool same = CFEqual(input->uid, uid);
    CFRelease(uid);
    return same;
}

// The HAL device can still be alive after the queue has been rerouted.
// Only query these properties from the capture worker, never in a callback.
static bool queue_matches(VCInput *input) {
    CFStringRef current = NULL;
    UInt32 size = sizeof(current);
    return AudioQueueGetProperty(input->queue, kAudioQueueProperty_CurrentDevice,
                                 &current, &size) == noErr &&
        size == sizeof(current) && current && CFEqual(current, input->uid);
}

static void on_route(void *context, AudioQueueRef queue, AudioQueuePropertyID property) {
    (void)queue;
    (void)property;
    VCInput *input = context;
    atomic_store_explicit(&input->routeChanged, true, memory_order_release);
}

static void on_audio(void *context, AudioQueueRef queue, AudioQueueBufferRef buffer,
                     const AudioTimeStamp *start, UInt32 packets,
                     const AudioStreamPacketDescription *descriptions) {
    (void)packets;
    (void)descriptions;
    VCInput *input = context;
    if (input->failed) return;
    UInt32 size = buffer->mAudioDataByteSize;
    if (size > buffer->mAudioDataBytesCapacity || size > input->capacity * sizeof(float)
        || size % sizeof(float)) {
        input->failed = true;
        return;
    }
    if (size) {
        if (input->count) input->dropped = true;
        memcpy(input->samples, buffer->mAudioData, size);
        input->count = size / sizeof(float);
        input->hostTime = start && (start->mFlags & kAudioTimeStampHostTimeValid)
            ? start->mHostTime : 0;
    }
    if (AudioQueueEnqueueBuffer(queue, buffer, 0, NULL) != noErr) input->failed = true;
}

void vc_audio_close(VCInput *input) {
    if (!input) return;
    input->failed = true;
    if (input->queue) {
        AudioQueueStop(input->queue, true);
        // Failed disposal cannot prove that callbacks released their context.
        if (AudioQueueDispose(input->queue, true) != noErr) return;
    }
    if (input->uid) CFRelease(input->uid);
    free(input);
}

VCInput *vc_audio_open(uint32_t device, const char *uid, uint32_t rate, uint32_t frames) {
    if (!uid || !device || !frames || frames > VCMaxFrames || rate < 8000 || rate > 192000
        || vc_audio_permission(0) != 1) return NULL;
    VCInput *input = calloc(1, sizeof(VCInput) + frames * sizeof(float));
    if (!input) return NULL;
    atomic_init(&input->routeChanged, false);
    input->device = device;
    input->rate = rate;
    input->capacity = frames;
    input->uid = CFStringCreateWithCString(NULL, uid, kCFStringEncodingUTF8);
    const AudioStreamBasicDescription format = {
        .mSampleRate = rate,
        .mFormatID = kAudioFormatLinearPCM,
        .mFormatFlags = kAudioFormatFlagsNativeFloatPacked,
        .mBytesPerPacket = sizeof(float), .mFramesPerPacket = 1,
        .mBytesPerFrame = sizeof(float), .mChannelsPerFrame = 1, .mBitsPerChannel = 32,
    };
    if (!input->uid || !same_device(input)) goto fail;
    if (AudioQueueNewInput(&format, on_audio, input, CFRunLoopGetCurrent(),
                           kCFRunLoopDefaultMode, 0, &input->queue) != noErr) goto fail;
    if (AudioQueueSetProperty(input->queue, kAudioQueueProperty_CurrentDevice,
                              &input->uid, sizeof(input->uid)) != noErr) goto fail;
    for (unsigned i = 0; i < 3; i++) {
        AudioQueueBufferRef buffer = NULL;
        if (AudioQueueAllocateBuffer(input->queue, frames * sizeof(float), &buffer) != noErr ||
            AudioQueueEnqueueBuffer(input->queue, buffer, 0, NULL) != noErr) goto fail;
    }
    if (!same_device(input) || !queue_matches(input)) goto fail;
    if (AudioQueueStart(input->queue, NULL) != noErr) goto fail;
    if (AudioQueueAddPropertyListener(input->queue, kAudioQueueProperty_CurrentDevice,
                                      on_route, input) != noErr) goto fail;
    if (!queue_matches(input)) goto fail;
    return input;
fail:
    vc_audio_close(input);
    return NULL;
}

int32_t vc_audio_read(VCInput *input, float *samples, uint32_t capacity,
                      uint64_t *ageNs, uint32_t *dropped) {
    if (!input || !samples || !ageNs || !dropped || capacity < input->capacity) return -1;
    SInt32 status = CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.01, true);
    if (status == kCFRunLoopRunFinished || input->failed) return -1;
    // Disconnection can also stop all PCM callbacks. Do not wait for another
    // buffer before detecting a missing device or an unexpected fallback.
    UInt64 poll = AudioGetCurrentHostTime();
    if (!input->checked || AudioConvertHostTimeToNanos(poll - input->checked) >= 250000000u) {
        if (!same_device(input) || !queue_matches(input)) return -1;
        input->checked = poll;
    }
    if (atomic_load_explicit(&input->routeChanged, memory_order_acquire)) return -1;
    if (!input->count) return 0;
    UInt32 count = input->count;
    input->count = 0;
    *ageNs = 0;
    UInt64 now = AudioGetCurrentHostTime();
    if (input->hostTime && input->hostTime < now) {
        UInt64 elapsed = AudioConvertHostTimeToNanos(now - input->hostTime);
        UInt64 duration = ((UInt64)count * 1000000000u) / input->rate;
        if (elapsed > duration) *ageNs = elapsed - duration;
    }
    *dropped = input->dropped;
    input->dropped = false;
    memcpy(samples, input->samples, count * sizeof(float));
    return (int32_t)count;
}
