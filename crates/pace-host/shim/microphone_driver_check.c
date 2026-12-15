// A check of Pace Remote Microphone's plug-in (shim/microphone_driver.c)
// from outside, for the host's test of who may play into the microphone
// (src/macos/microphone_driver.rs). It loads the bundle the way macOS's
// audio server does, by the factory its Info.plist names, and then stands
// in for that server: it is the plug-in's host, tells it which process
// each request comes from, and asks for sound the way an IO cycle does.
//
// What it cannot say is whether coreaudiod itself takes the bundle: that
// needs the bundle in /Library/Audio/Plug-Ins/HAL, which is an
// administrator's to do (docs/verification.md).

#include <CoreAudio/AudioServerPlugIn.h>
#include <CoreFoundation/CFPlugInCOM.h>
#include <CoreFoundation/CoreFoundation.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>

#define FEED_UID "com.paceremote.microphone.feed"
#define MIC_UID "com.paceremote.microphone"
#define kPropertyKey ((AudioObjectPropertySelector)'pkey')
#define KEY_BYTES 32
#define CHANNELS 2
#define FRAMES 512

static int gFailed;

#define CHECK(what, condition)                              \
    do {                                                    \
        if (!(condition)) {                                 \
            fprintf(stderr, "microphone check: %s\n", what); \
            gFailed++;                                      \
        }                                                   \
    } while (0)

// The audio server's side of the interface: it only has to be there.
static OSStatus properties_changed(AudioServerPlugInHostRef host, AudioObjectID object, UInt32 count,
                                   const AudioObjectPropertyAddress *addresses) {
    (void)host, (void)object, (void)count, (void)addresses;
    return 0;
}

static OSStatus copy_from_storage(AudioServerPlugInHostRef host, CFStringRef key, CFPropertyListRef *out) {
    (void)host, (void)key;
    *out = NULL;
    return kAudioHardwareUnknownPropertyError;
}

static OSStatus write_to_storage(AudioServerPlugInHostRef host, CFStringRef key, CFPropertyListRef data) {
    (void)host, (void)key, (void)data;
    return 0;
}

static OSStatus delete_from_storage(AudioServerPlugInHostRef host, CFStringRef key) {
    (void)host, (void)key;
    return 0;
}

static OSStatus request_change(AudioServerPlugInHostRef host, AudioObjectID device, UInt64 action, void *info) {
    (void)host, (void)device, (void)action, (void)info;
    return 0;
}

static const AudioServerPlugInHostInterface gServer = {
    properties_changed, copy_from_storage, write_to_storage, delete_from_storage, request_change,
};

#ifdef __APPLE__
// As coreaudiod finds it: the bundle's factory for the audio server
// plug-in type, then the driver interface of what the factory makes.
static AudioServerPlugInDriverRef load(const char *path) {
    CFStringRef text = CFStringCreateWithCString(NULL, path, kCFStringEncodingUTF8);
    CFURLRef url = text ? CFURLCreateWithFileSystemPath(NULL, text, kCFURLPOSIXPathStyle, true) : NULL;
    if (text) CFRelease(text);
    if (!url) return NULL;
    CFPlugInRef plugin = CFPlugInCreate(NULL, url);
    CFRelease(url);
    if (!plugin) {
        fprintf(stderr, "microphone check: the bundle did not load as a plug-in\n");
        return NULL;
    }
    CFArrayRef factories = CFPlugInFindFactoriesForPlugInTypeInPlugIn(kAudioServerPlugInTypeUUID, plugin);
    if (!factories || CFArrayGetCount(factories) != 1) {
        fprintf(stderr, "microphone check: the bundle names no factory for an audio server plug-in\n");
        if (factories) CFRelease(factories);
        return NULL;
    }
    CFUUIDRef factory = CFArrayGetValueAtIndex(factories, 0);
    IUnknownVTbl **made = CFPlugInInstanceCreate(NULL, factory, kAudioServerPlugInTypeUUID);
    CFRelease(factories);
    if (!made) {
        fprintf(stderr, "microphone check: the factory made nothing\n");
        return NULL;
    }
    void *driver = NULL;
    (*made)->QueryInterface(made, CFUUIDGetUUIDBytes(kAudioServerPlugInDriverInterfaceUUID), &driver);
    return driver;
}
#else
// Elsewhere there is no CFPlugIn: a stand-in links the plug-in in.
extern void *PaceRemoteMicrophone_Create(CFAllocatorRef allocator, CFUUIDRef requested);
static AudioServerPlugInDriverRef load(const char *path) {
    (void)path;
    return PaceRemoteMicrophone_Create(NULL, kAudioServerPlugInTypeUUID);
}
#endif

static AudioServerPlugInDriverRef gDriver;

static UInt32 number(AudioObjectID object, AudioObjectPropertySelector selector, AudioObjectPropertyScope scope) {
    AudioObjectPropertyAddress address = {selector, scope, 0};
    UInt32 value = 0xFFFFFFFF, used = 0;
    if ((*gDriver)->GetPropertyData(gDriver, object, 0, &address, 0, NULL, sizeof(value), &used, &value) != 0) {
        return 0xFFFFFFFF;
    }
    return value;
}

// The plug-in's devices, as the server would list them now.
static UInt32 devices(AudioObjectID out[4]) {
    AudioObjectPropertyAddress address = {kAudioPlugInPropertyDeviceList, kAudioObjectPropertyScopeGlobal, 0};
    UInt32 used = 0;
    if ((*gDriver)->GetPropertyData(gDriver, kAudioObjectPlugInObject, 0, &address, 0, NULL,
                                    4 * sizeof(AudioObjectID), &used, out) != 0) {
        return 0;
    }
    return used / sizeof(AudioObjectID);
}

static AudioObjectID device_for(CFStringRef uid) {
    AudioObjectPropertyAddress address = {kAudioPlugInPropertyTranslateUIDToDevice, kAudioObjectPropertyScopeGlobal,
                                          0};
    AudioObjectID device = kAudioObjectUnknown;
    UInt32 used = 0;
    (*gDriver)->GetPropertyData(gDriver, kAudioObjectPlugInObject, 0, &address, sizeof(uid), &uid, sizeof(device),
                                &used, &device);
    return device;
}

static AudioObjectID stream_of(AudioObjectID device, AudioObjectPropertyScope scope) {
    AudioObjectPropertyAddress address = {kAudioDevicePropertyStreams, scope, 0};
    AudioObjectID stream = kAudioObjectUnknown;
    UInt32 used = 0;
    (*gDriver)->GetPropertyData(gDriver, device, 0, &address, 0, NULL, sizeof(stream), &used, &stream);
    return used == sizeof(stream) ? stream : kAudioObjectUnknown;
}

// A process shows the feed a key.
static OSStatus show(AudioObjectID feed, pid_t pid, CFTypeRef key) {
    AudioObjectPropertyAddress address = {kPropertyKey, kAudioObjectPropertyScopeGlobal, 0};
    return (*gDriver)->SetPropertyData(gDriver, feed, pid, &address, 0, NULL, sizeof(key), &key);
}

static void client(AudioObjectID device, UInt32 id, pid_t pid, Boolean add) {
    AudioServerPlugInClientInfo info = {id, pid, true, NULL};
    if (add) {
        (*gDriver)->AddDeviceClient(gDriver, device, &info);
    } else {
        (*gDriver)->RemoveDeviceClient(gDriver, device, &info);
    }
}

// One IO operation on a stream, for `FRAMES` frames from `at`, for one
// client.
static void io_for(UInt32 id, AudioObjectID device, AudioObjectID stream, UInt32 operation, Float64 at,
                   Float32 *buffer) {
    AudioServerPlugInIOCycleInfo cycle;
    memset(&cycle, 0, sizeof(cycle));
    cycle.mIOCycleCounter = 1;
    cycle.mNominalIOBufferFrameSize = FRAMES;
    cycle.mInputTime.mSampleTime = at;
    cycle.mOutputTime.mSampleTime = at;
    (*gDriver)->DoIOOperation(gDriver, device, stream, id, operation, FRAMES, &cycle, buffer, NULL);
}

// One IO operation on the mix, which is no one client's.
static void io(AudioObjectID device, AudioObjectID stream, UInt32 operation, Float64 at, Float32 *buffer) {
    io_for(0, device, stream, operation, at, buffer);
}

static Boolean silent(const Float32 *buffer) {
    for (int i = 0; i < FRAMES * CHANNELS; i++) {
        if (buffer[i] != 0.0f) return false;
    }
    return true;
}

// Checks the plug-in in the bundle at `bundle`, whose Info.plist lets
// `key` in and not `wrong` (each `KEY_BYTES`). Returns how many things
// were not as they must be, having said each on standard error.
int pace_mic_check(const char *bundle, const uint8_t *key, const uint8_t *wrong) {
    gFailed = 0;
    gDriver = load(bundle);
    if (!gDriver) return 1;
    CHECK("the plug-in did not start", (*gDriver)->Initialize(gDriver, &gServer) == 0);

    // What macOS is shown before any host plays: the feed alone, hidden,
    // and nobody's default.
    AudioObjectID list[4] = {0};
    CHECK("it shows a device other than the feed while nobody plays", devices(list) == 1);
    AudioObjectID feed = device_for(CFSTR(FEED_UID));
    CHECK("the feed is not found by its name", feed != kAudioObjectUnknown && list[0] == feed);
    CHECK("the microphone is there with nobody playing", device_for(CFSTR(MIC_UID)) == kAudioObjectUnknown);
    CHECK("the feed is not hidden", number(feed, kAudioDevicePropertyIsHidden, kAudioObjectPropertyScopeGlobal) == 1);
    CHECK("the feed can be the default output",
          number(feed, kAudioDevicePropertyDeviceCanBeDefaultDevice, kAudioObjectPropertyScopeOutput) == 0);
    AudioObjectID feed_stream = stream_of(feed, kAudioObjectPropertyScopeOutput);
    CHECK("the feed has no output stream", feed_stream != kAudioObjectUnknown);
    CHECK("the feed has an input stream", stream_of(feed, kAudioObjectPropertyScopeInput) == kAudioObjectUnknown);

    CFDataRef good = CFDataCreate(NULL, key, KEY_BYTES);
    CFDataRef bad = CFDataCreate(NULL, wrong, KEY_BYTES);
    CFDataRef cut = CFDataCreate(NULL, key, KEY_BYTES - 1);

    // Two processes, each a client of the feed: 1000 has no key, 2000 has.
    const pid_t stranger = 1000, host = 2000;
    client(feed, 7, stranger, true);
    client(feed, 8, host, true);
    CHECK("a process that showed no key started the feed", (*gDriver)->StartIO(gDriver, feed, 7) != 0);
    CHECK("a wrong key was taken", show(feed, stranger, bad) != 0);
    CHECK("part of a key was taken", show(feed, stranger, cut) != 0);
    CHECK("something that is not a key was taken", show(feed, stranger, CFSTR("key")) != 0);
    CHECK("a key from no process was taken", show(feed, 0, good) != 0);
    CHECK("a process whose key was wrong started the feed", (*gDriver)->StartIO(gDriver, feed, 7) != 0);
    CHECK("the microphone appeared for a process with no key", devices(list) == 1);

    CHECK("the right key was refused", show(feed, host, good) == 0);
    CHECK("another process started the feed on the host's key", (*gDriver)->StartIO(gDriver, feed, 7) != 0);
    CHECK("a client the plug-in was never told of started the feed", (*gDriver)->StartIO(gDriver, feed, 99) != 0);
    CHECK("the host could not start the feed", (*gDriver)->StartIO(gDriver, feed, 8) == 0);

    // The microphone exists while the host plays.
    CHECK("the microphone did not appear", devices(list) == 2);
    AudioObjectID mic = device_for(CFSTR(MIC_UID));
    CHECK("the microphone is not found by its name", mic != kAudioObjectUnknown);
    CHECK("the microphone is hidden", number(mic, kAudioDevicePropertyIsHidden, kAudioObjectPropertyScopeGlobal) == 0);
    CHECK("the microphone cannot be chosen as the input",
          number(mic, kAudioDevicePropertyDeviceCanBeDefaultDevice, kAudioObjectPropertyScopeInput) == 1);
    CHECK("the microphone can be chosen as an output",
          number(mic, kAudioDevicePropertyDeviceCanBeDefaultDevice, kAudioObjectPropertyScopeOutput) == 0);
    AudioObjectID mic_stream = stream_of(mic, kAudioObjectPropertyScopeInput);
    CHECK("the microphone has no input stream", mic_stream != kAudioObjectUnknown);
    CHECK("the microphone has an output stream", stream_of(mic, kAudioObjectPropertyScopeOutput) == kAudioObjectUnknown);

    // While the host plays, nobody else's key changes whose microphone it
    // is, a right one included.
    CHECK("a second process took the feed over while the host played", show(feed, stranger, good) != 0);
    CHECK("a second process started the feed while the host played", (*gDriver)->StartIO(gDriver, feed, 7) != 0);

    // The server lets a process join a running feed without asking the
    // plug-in, and mixes what every client plays: before the mix, the
    // plug-in silences each client but the host.
    Boolean processes = false, in_place = false;
    (*gDriver)->WillDoIOOperation(gDriver, feed, 7, kAudioServerPlugInIOOperationProcessOutput, &processes,
                                  &in_place);
    CHECK("the plug-in does not look at each client's sound before the mix", processes);
    Float32 own[FRAMES * CHANNELS];
    for (int i = 0; i < FRAMES * CHANNELS; i++) own[i] = 0.25f;
    io_for(7, feed, feed_stream, kAudioServerPlugInIOOperationProcessOutput, 0, own);
    CHECK("a process that joined the running feed without a key is mixed in", silent(own));
    for (int i = 0; i < FRAMES * CHANNELS; i++) own[i] = 0.25f;
    io_for(8, feed, feed_stream, kAudioServerPlugInIOOperationProcessOutput, 0, own);
    CHECK("the host's own sound was silenced before the mix", own[0] == 0.25f && own[FRAMES * CHANNELS - 1] == 0.25f);

    // One clock for both: what the host plays for a moment is what a
    // program records for that moment, and nothing else is ever heard.
    Float64 feed_time = 0, mic_time = 0;
    UInt64 host_time = 0, seed = 0;
    CHECK("the feed has no clock", (*gDriver)->GetZeroTimeStamp(gDriver, feed, 8, &feed_time, &host_time, &seed) == 0);
    CHECK("the microphone has no clock",
          (*gDriver)->GetZeroTimeStamp(gDriver, mic, 0, &mic_time, &host_time, &seed) == 0);
    CHECK("the two devices keep different clocks", feed_time == mic_time);
    Float64 at = feed_time + 4096;
    Float32 played[FRAMES * CHANNELS], heard[FRAMES * CHANNELS];
    for (int i = 0; i < FRAMES * CHANNELS; i++) played[i] = (Float32)(i + 1) / (FRAMES * CHANNELS);
    io(feed, feed_stream, kAudioServerPlugInIOOperationWriteMix, at, played);
    memset(heard, 0x55, sizeof(heard));
    io(mic, mic_stream, kAudioServerPlugInIOOperationReadInput, at, heard);
    CHECK("what was played is not what is recorded", memcmp(played, heard, sizeof(played)) == 0);
    memset(heard, 0x55, sizeof(heard));
    io(mic, mic_stream, kAudioServerPlugInIOOperationReadInput, at + FRAMES, heard);
    CHECK("a moment nobody played for is not silent", silent(heard));
    memset(heard, 0x55, sizeof(heard));
    io(mic, mic_stream, kAudioServerPlugInIOOperationReadInput, at - FRAMES, heard);
    CHECK("a moment before the host played is not silent", silent(heard));
    // Half of a read lies past what was played: that half is silence.
    memset(heard, 0x55, sizeof(heard));
    io(mic, mic_stream, kAudioServerPlugInIOOperationReadInput, at + FRAMES / 2, heard);
    CHECK("the played half of a read is wrong",
          memcmp(heard, played + (FRAMES / 2) * CHANNELS, (FRAMES / 2) * CHANNELS * sizeof(Float32)) == 0);
    Boolean rest_silent = true;
    for (int i = (FRAMES / 2) * CHANNELS; i < FRAMES * CHANNELS; i++) rest_silent &= heard[i] == 0.0f;
    CHECK("the unplayed half of a read is not silent", rest_silent);

    // A cycle the server skipped is silence, between two that are heard.
    io(feed, feed_stream, kAudioServerPlugInIOOperationWriteMix, at + 2 * FRAMES, played);
    memset(heard, 0x55, sizeof(heard));
    io(mic, mic_stream, kAudioServerPlugInIOOperationReadInput, at, heard);
    CHECK("what was played before a skipped cycle is lost", memcmp(played, heard, sizeof(played)) == 0);
    memset(heard, 0x55, sizeof(heard));
    io(mic, mic_stream, kAudioServerPlugInIOOperationReadInput, at + FRAMES, heard);
    CHECK("a skipped cycle is not silent", silent(heard));
    memset(heard, 0x55, sizeof(heard));
    io(mic, mic_stream, kAudioServerPlugInIOOperationReadInput, at + 2 * FRAMES, heard);
    CHECK("what was played after a skipped cycle is not recorded", memcmp(played, heard, sizeof(played)) == 0);

    // The host stops: the microphone goes, what it played is not heard
    // again, and its key must be shown again to play.
    CHECK("the host could not stop the feed", (*gDriver)->StopIO(gDriver, feed, 8) == 0);
    CHECK("the microphone stayed after the host stopped", devices(list) == 1);
    memset(heard, 0x55, sizeof(heard));
    io(mic, mic_stream, kAudioServerPlugInIOOperationReadInput, at, heard);
    CHECK("what a host played is heard after it stopped", silent(heard));
    CHECK("the feed started again without a key", (*gDriver)->StartIO(gDriver, feed, 8) != 0);
    for (int i = 0; i < FRAMES * CHANNELS; i++) own[i] = 0.25f;
    io_for(8, feed, feed_stream, kAudioServerPlugInIOOperationProcessOutput, 0, own);
    CHECK("a host that stopped is still mixed in", silent(own));

    // A host that goes away while playing is a host that stopped.
    CHECK("the right key was refused the second time", show(feed, host, good) == 0);
    CHECK("the host could not start the feed again", (*gDriver)->StartIO(gDriver, feed, 8) == 0);
    io(feed, feed_stream, kAudioServerPlugInIOOperationWriteMix, at + 8192, played);
    client(feed, 8, host, false);
    CHECK("the microphone stayed after the host went away", devices(list) == 1);
    memset(heard, 0x55, sizeof(heard));
    io(mic, mic_stream, kAudioServerPlugInIOOperationReadInput, at + 8192, heard);
    CHECK("what a host played is heard after it went away", silent(heard));
    client(feed, 7, stranger, false);
    CFRelease(good);
    CFRelease(bad);
    CFRelease(cut);
    return gFailed;
}
