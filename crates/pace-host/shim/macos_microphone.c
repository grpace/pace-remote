// The host's side of Pace Remote Microphone on a Mac: finds the feed
// device the plug-in makes (shim/microphone_driver.c), shows it this
// account's key, and plays a viewer's microphone into it, which programs
// then record from the microphone the plug-in shows them. Plain Core Audio,
// as any program that plays sound uses it; what is played and every
// decision are Rust's (src/microphone.rs, src/macos/microphone_driver.rs).

#include <CoreAudio/CoreAudio.h>
#include <CoreFoundation/CoreFoundation.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#define MIC_UID "com.paceremote.microphone"
#define FEED_UID "com.paceremote.microphone.feed"
// The plug-in's devices and key property as this file knows them
// (INTERFACE_VERSION in shim/microphone_driver.c).
#define INTERFACE_VERSION "1"
#define kPropertyKey ((AudioObjectPropertySelector)'pkey')

// Rust fills `frames` frames of interleaved 32-bit float, on Core Audio's
// own real-time thread.
typedef void (*pace_mic_fill_fn)(void *user, float *out, uint32_t frames);

struct pace_mic_feed {
    AudioObjectID device;
    AudioDeviceIOProcID proc;
    uint32_t channels;
    pace_mic_fill_fn fill;
    void *user;
};

static void say(char *err, size_t errlen, const char *what, OSStatus status) {
    if (!err || errlen == 0) return;
    if (status == 0) {
        snprintf(err, errlen, "%s", what);
    } else {
        snprintf(err, errlen, "%s (OSStatus %d)", what, (int)status);
    }
}

// The device with this UID, or kAudioObjectUnknown: a hidden device is
// found this way and no other.
static AudioObjectID device_for(CFStringRef uid) {
    AudioObjectPropertyAddress address = {kAudioHardwarePropertyTranslateUIDToDevice,
                                          kAudioObjectPropertyScopeGlobal, 0};
    AudioObjectID device = kAudioObjectUnknown;
    UInt32 size = sizeof(device);
    if (AudioObjectGetPropertyData(kAudioObjectSystemObject, &address, sizeof(uid), &uid, &size, &device) != 0) {
        return kAudioObjectUnknown;
    }
    return device;
}

// What the audio server has loaded of the plug-in: 0 nothing, 1 the feed
// (the plug-in is loaded), 2 the feed and the microphone (a host is
// playing into it), -1 the feed of another version than this host knows.
int pace_mic_loaded(void) {
    AudioObjectID feed = device_for(CFSTR(FEED_UID));
    if (feed == kAudioObjectUnknown) return 0;
    AudioObjectPropertyAddress address = {kPropertyKey, kAudioObjectPropertyScopeGlobal, 0};
    CFPropertyListRef version = NULL;
    UInt32 size = sizeof(version);
    int same = 0;
    if (AudioObjectGetPropertyData(feed, &address, 0, NULL, &size, &version) == 0 && version) {
        same = CFGetTypeID(version) == CFStringGetTypeID() &&
               CFStringCompare((CFStringRef)version, CFSTR(INTERFACE_VERSION), 0) == kCFCompareEqualTo;
        CFRelease(version);
    }
    if (!same) return -1;
    return device_for(CFSTR(MIC_UID)) == kAudioObjectUnknown ? 1 : 2;
}

static OSStatus play(AudioObjectID device, const AudioTimeStamp *now, const AudioBufferList *input,
                     const AudioTimeStamp *input_time, AudioBufferList *output, const AudioTimeStamp *output_time,
                     void *context) {
    (void)device, (void)now, (void)input, (void)input_time, (void)output_time;
    struct pace_mic_feed *feed = context;
    if (!output) return 0;
    for (UInt32 i = 0; i < output->mNumberBuffers; i++) {
        AudioBuffer *buffer = &output->mBuffers[i];
        if (!buffer->mData) continue;
        memset(buffer->mData, 0, buffer->mDataByteSize);
        // The feed has one stream, interleaved: the first buffer is it.
        if (i == 0 && buffer->mNumberChannels == feed->channels) {
            uint32_t frames = buffer->mDataByteSize / (uint32_t)(sizeof(float) * feed->channels);
            feed->fill(feed->user, buffer->mData, frames);
        }
    }
    return 0;
}

// Starts playing into the feed. `key` is this account's key, `KEY_BYTES`
// of it. `why` says which thing went wrong: 1 the plug-in is not loaded,
// 2 it is another version, 3 it refused the key, 4 anything else; `err`
// says it in words. `fill` is called until `pace_mic_feed_close` returns.
struct pace_mic_feed *pace_mic_feed_open(const uint8_t *key, size_t keylen, uint32_t rate, uint32_t channels,
                                         pace_mic_fill_fn fill, void *user, int *why, char *err,
                                         size_t errlen) {
    *why = 4;
    switch (pace_mic_loaded()) {
    case 0:
        *why = 1;
        say(err, errlen, "macOS has not loaded Pace Remote Microphone", 0);
        return NULL;
    case -1:
        *why = 2;
        say(err, errlen, "the Pace Remote Microphone installed on this Mac is another version", 0);
        return NULL;
    default:
        break;
    }
    AudioObjectID device = device_for(CFSTR(FEED_UID));

    // What the feed takes must be what Rust makes.
    AudioObjectPropertyAddress streams = {kAudioDevicePropertyStreams, kAudioObjectPropertyScopeOutput, 0};
    AudioObjectID stream = kAudioObjectUnknown;
    UInt32 size = sizeof(stream);
    OSStatus status = AudioObjectGetPropertyData(device, &streams, 0, NULL, &size, &stream);
    AudioStreamBasicDescription format;
    memset(&format, 0, sizeof(format));
    if (status == 0 && size == sizeof(stream)) {
        AudioObjectPropertyAddress format_address = {kAudioStreamPropertyVirtualFormat,
                                                     kAudioObjectPropertyScopeGlobal, 0};
        size = sizeof(format);
        status = AudioObjectGetPropertyData(stream, &format_address, 0, NULL, &size, &format);
    } else if (status == 0) {
        status = kAudioHardwareUnspecifiedError;
    }
    if (status != 0) {
        say(err, errlen, "the microphone's format could not be read", status);
        return NULL;
    }
    if (format.mSampleRate != (Float64)rate || format.mChannelsPerFrame != channels ||
        format.mFormatID != kAudioFormatLinearPCM || !(format.mFormatFlags & kAudioFormatFlagIsFloat) ||
        (format.mFormatFlags & kAudioFormatFlagIsNonInterleaved) || format.mBitsPerChannel != 32) {
        *why = 2;
        say(err, errlen, "the Pace Remote Microphone installed on this Mac takes another format", 0);
        return NULL;
    }

    CFDataRef shown = CFDataCreate(NULL, key, (CFIndex)keylen);
    if (!shown) {
        say(err, errlen, "out of memory", 0);
        return NULL;
    }
    AudioObjectPropertyAddress key_address = {kPropertyKey, kAudioObjectPropertyScopeGlobal, 0};
    status = AudioObjectSetPropertyData(device, &key_address, 0, NULL, sizeof(shown), &shown);
    CFRelease(shown);
    if (status != 0) {
        *why = 3;
        say(err, errlen, "Pace Remote Microphone refused this account's key", status);
        return NULL;
    }

    struct pace_mic_feed *feed = calloc(1, sizeof(*feed));
    if (!feed) {
        say(err, errlen, "out of memory", 0);
        return NULL;
    }
    feed->device = device;
    feed->channels = channels;
    feed->fill = fill;
    feed->user = user;
    status = AudioDeviceCreateIOProcID(device, play, feed, &feed->proc);
    if (status != 0) {
        say(err, errlen, "the microphone could not be opened", status);
        free(feed);
        return NULL;
    }
    status = AudioDeviceStart(device, feed->proc);
    if (status != 0) {
        // The plug-in refuses a start from any process but the one whose
        // key it took.
        *why = status == kAudioDevicePermissionsError ? 3 : 4;
        say(err, errlen, "the microphone could not be started", status);
        AudioDeviceDestroyIOProcID(device, feed->proc);
        free(feed);
        return NULL;
    }
    // The microphone appears once the feed runs: programs can pick it from
    // here on. Not waited for longer than a moment, and not an error if it
    // is late.
    for (int tries = 0; tries < 50 && device_for(CFSTR(MIC_UID)) == kAudioObjectUnknown; tries++) {
        usleep(20 * 1000);
    }
    *why = 0;
    return feed;
}

// Stops playing. After this `fill` is not called again and `user` is not
// read.
void pace_mic_feed_close(struct pace_mic_feed *feed) {
    if (!feed) return;
    AudioDeviceStop(feed->device, feed->proc);
    AudioDeviceDestroyIOProcID(feed->device, feed->proc);
    free(feed);
}
