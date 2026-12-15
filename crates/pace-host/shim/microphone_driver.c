// Pace Remote Microphone: the audio server plug-in that gives a Mac a
// microphone whose sound is a viewer's (docs/macos.md, "A Viewer's
// Microphone"). It is the whole of what `pace share microphone on` puts in
// /Library/Audio/Plug-Ins/HAL, and it is built with the host, which carries
// it (build.rs).
//
// macOS loads it into a sandboxed helper of coreaudiod, in user space: no
// kernel extension, no driver extension, and nothing from Apple but the
// plug-in interface in <CoreAudio/AudioServerPlugIn.h>, which this file is
// written against. It asks the sandbox for nothing (no network, no Mach
// service, no file outside its own bundle).
//
// Two devices on one clock:
//
// - "Pace Remote Microphone Feed", hidden, with one output stream. Only a
//   host plays into it. A hidden device is in nobody's list and can be
//   nobody's default; a program finds it by its UID alone.
// - "Pace Remote Microphone", with one input stream, which exists only
//   while a host is playing into the feed. What the host plays for a
//   moment of the clock is what a program recording reads for that moment.
//
// Who may play into the feed is the one decision made here. The bundle's
// Info.plist lists SHA-256 hashes of keys ("PaceFeedKeys"), one for each
// account an administrator turned the microphone on for; the key itself is
// in a file only that account reads. A host shows its key by setting the
// feed's "pkey" property, and the process that did may then start the
// feed. Every other process's start is refused, so nothing else on the Mac
// can put words in the microphone. Once the feed runs, the server lets any
// process's IO join without asking the plug-in again, and mixes what they
// all play: so each client's sound is also looked at before that mix
// (ProcessOutput), and only the started host's is kept. The audio server tells the plug-in
// which process each request comes from; a hash in a world-readable file
// gives nothing away of a 256-bit key.
//
// Everything is fixed: 48 kHz, two channels, 32-bit float. The server
// converts for programs that want something else.

#include <CommonCrypto/CommonDigest.h>
#include <CoreAudio/AudioServerPlugIn.h>
#include <CoreFoundation/CFPlugInCOM.h>
#include <CoreFoundation/CoreFoundation.h>
#include <dispatch/dispatch.h>
#include <mach/mach_time.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdint.h>
#include <string.h>

#define BUNDLE_ID "com.paceremote.microphone"
#define MIC_UID "com.paceremote.microphone"
#define FEED_UID "com.paceremote.microphone.feed"
#define MODEL_UID "com.paceremote.microphone.model"
// What a host reads back from "pkey": this file's version of the two
// devices and the key property. A host that knows another refuses to feed.
#define INTERFACE_VERSION "1"

enum {
    kObjectFeed = 2,
    kObjectFeedStream = 3,
    kObjectMic = 4,
    kObjectMicStream = 5,
};

// The feed's custom property: set with a key (CFData), read as the
// interface version (CFString).
#define kPropertyKey ((AudioObjectPropertySelector)'pkey')

#define RATE 48000.0
#define CHANNELS 2
#define BYTES_PER_FRAME (CHANNELS * sizeof(Float32))
// Frames between the clock's zero time stamps.
#define CLOCK_PERIOD 16384
// Frames the two devices share: a power of two, over a second, far more
// than the gap between writing a moment and reading it.
#define RING_FRAMES 65536
#define KEY_BYTES 32
#define MAX_KEYS 32
#define MAX_CLIENTS 64

static AudioServerPlugInHostRef gHost;
static pthread_mutex_t gLock = PTHREAD_MUTEX_INITIALIZER;

// The clock both devices keep: frame 0 was at gAnchor.
static UInt64 gAnchor;
static Float64 gTicksPerFrame;

// The sound, by frame number modulo the ring. Frames from gRunBegin up to
// gWrittenEnd are the feed's and good to read; everything else reads as
// silence, so what an earlier host left is never heard again.
static Float32 gRing[RING_FRAMES * CHANNELS];
static _Atomic int64_t gRunBegin = INT64_MAX;
static _Atomic int64_t gWrittenEnd = 0;

// The key hashes from the bundle, read once.
static UInt8 gKeys[MAX_KEYS][CC_SHA256_DIGEST_LENGTH];
static UInt32 gKeyCount;

// Under gLock: the feed's clients, the process whose key was good, and
// how many of each device's clients are doing IO.
struct Client {
    UInt32 id;
    pid_t pid;
    Boolean used;
    Boolean started;
};
static struct Client gFeedClients[MAX_CLIENTS];
// The feed clients whose sound is mixed in, by slot: the client's ID plus
// one while it is the admitted host's and started, 0 otherwise. Written
// under gLock, read on the server's real-time threads without it.
static _Atomic UInt32 gPlaying[MAX_CLIENTS];
static pid_t gAdmitted;
// When it showed its key. A process has ADMITTED_SECONDS from then to start
// the feed, so a key shown by a process that then went away without
// playing admits nobody who is later given its number. (The server's word
// that a client is gone is not used for this: it says nothing of when a
// client of the same process comes next.)
static UInt64 gAdmittedAt;
#define ADMITTED_SECONDS 10.0
static UInt32 gFeedRunning;
static UInt32 gMicRunning;
static _Atomic Boolean gMicPublished;

// ---------------------------------------------------------------------------
// Keys
// ---------------------------------------------------------------------------

static int hex_value(UniChar c) {
    if (c >= '0' && c <= '9') return c - '0';
    if (c >= 'a' && c <= 'f') return c - 'a' + 10;
    if (c >= 'A' && c <= 'F') return c - 'A' + 10;
    return -1;
}

// Reads "PaceFeedKeys" from this bundle's Info.plist: an array of strings,
// 64 hex digits each. Anything else in it is skipped.
static void load_keys(void) {
    gKeyCount = 0;
    CFBundleRef bundle = CFBundleGetBundleWithIdentifier(CFSTR(BUNDLE_ID));
    if (!bundle) return;
    CFTypeRef list = CFBundleGetValueForInfoDictionaryKey(bundle, CFSTR("PaceFeedKeys"));
    if (!list || CFGetTypeID(list) != CFArrayGetTypeID()) return;
    CFIndex count = CFArrayGetCount((CFArrayRef)list);
    for (CFIndex i = 0; i < count && gKeyCount < MAX_KEYS; i++) {
        CFTypeRef item = CFArrayGetValueAtIndex((CFArrayRef)list, i);
        if (!item || CFGetTypeID(item) != CFStringGetTypeID()) continue;
        CFStringRef text = (CFStringRef)item;
        if (CFStringGetLength(text) != 2 * CC_SHA256_DIGEST_LENGTH) continue;
        Boolean good = true;
        for (int b = 0; b < CC_SHA256_DIGEST_LENGTH; b++) {
            int high = hex_value(CFStringGetCharacterAtIndex(text, 2 * b));
            int low = hex_value(CFStringGetCharacterAtIndex(text, 2 * b + 1));
            if (high < 0 || low < 0) {
                good = false;
                break;
            }
            gKeys[gKeyCount][b] = (UInt8)(high << 4 | low);
        }
        if (good) gKeyCount++;
    }
}

// Whether `key` is one of the keys this Mac's administrator let in.
// Compared without stopping at the first difference.
static Boolean key_is_good(CFTypeRef key) {
    if (!key || CFGetTypeID(key) != CFDataGetTypeID()) return false;
    if (CFDataGetLength((CFDataRef)key) != KEY_BYTES) return false;
    UInt8 hash[CC_SHA256_DIGEST_LENGTH];
    CC_SHA256(CFDataGetBytePtr((CFDataRef)key), KEY_BYTES, hash);
    Boolean good = false;
    for (UInt32 k = 0; k < gKeyCount; k++) {
        UInt8 differs = 0;
        for (int b = 0; b < CC_SHA256_DIGEST_LENGTH; b++) differs |= hash[b] ^ gKeys[k][b];
        good |= differs == 0;
    }
    return good;
}

// ---------------------------------------------------------------------------
// The microphone comes and goes with the feed
// ---------------------------------------------------------------------------

// Tells the server the plug-in's list of devices changed. Never from the
// thread that is inside one of the server's own calls.
static void devices_changed(void *unused) {
    (void)unused;
    static const AudioObjectPropertyAddress changed[2] = {
        {kAudioPlugInPropertyDeviceList, kAudioObjectPropertyScopeGlobal, 0},
        {kAudioObjectPropertyOwnedObjects, kAudioObjectPropertyScopeGlobal, 0},
    };
    if (gHost) gHost->PropertiesChanged(gHost, kAudioObjectPlugInObject, 2, changed);
}

static void publish_mic(Boolean published) {
    if (atomic_exchange(&gMicPublished, published) == published) return;
    dispatch_async_f(dispatch_get_global_queue(QOS_CLASS_DEFAULT, 0), NULL, devices_changed);
}

// Under gLock: a feed client stopped, by asking or by going away.
static void feed_client_stopped(struct Client *client) {
    if (!client->started) return;
    client->started = false;
    atomic_store(&gPlaying[client - gFeedClients], 0);
    if (gFeedRunning > 0) gFeedRunning--;
    if (gFeedRunning == 0) {
        // Nothing it wrote is read from here on, and it must show its key
        // again to play.
        atomic_store(&gRunBegin, INT64_MAX);
        gAdmitted = 0;
        // The microphone goes, and whoever was recording from it with it.
        gMicRunning = 0;
        publish_mic(false);
    }
}

// ---------------------------------------------------------------------------
// The plug-in interface: housekeeping
// ---------------------------------------------------------------------------

static AudioServerPlugInDriverInterface gInterface;
static AudioServerPlugInDriverInterface *gInterfacePtr = &gInterface;
static AudioServerPlugInDriverRef gDriver = &gInterfacePtr;

static HRESULT QueryInterface(void *driver, REFIID uuid, LPVOID *out) {
    if (driver != gDriver || !out) return E_NOINTERFACE;
    CFUUIDRef asked = CFUUIDCreateFromUUIDBytes(NULL, uuid);
    Boolean ours = asked && (CFEqual(asked, IUnknownUUID) || CFEqual(asked, kAudioServerPlugInDriverInterfaceUUID));
    if (asked) CFRelease(asked);
    if (!ours) {
        *out = NULL;
        return E_NOINTERFACE;
    }
    *out = gDriver;
    return S_OK;
}

// The one driver object lives as long as the plug-in is loaded.
static ULONG AddRef(void *driver) {
    (void)driver;
    return 1;
}

static ULONG Release(void *driver) {
    (void)driver;
    return 1;
}

static OSStatus Initialize(AudioServerPlugInDriverRef driver, AudioServerPlugInHostRef host) {
    if (driver != gDriver) return kAudioHardwareBadObjectError;
    gHost = host;
    struct mach_timebase_info timebase;
    mach_timebase_info(&timebase);
    Float64 ticks_per_second = 1000000000.0 * (Float64)timebase.denom / (Float64)timebase.numer;
    gTicksPerFrame = ticks_per_second / RATE;
    gAnchor = mach_absolute_time();
    load_keys();
    return kAudioHardwareNoError;
}

static OSStatus CreateDevice(AudioServerPlugInDriverRef driver, CFDictionaryRef description,
                             const AudioServerPlugInClientInfo *client, AudioObjectID *out) {
    (void)driver, (void)description, (void)client, (void)out;
    return kAudioHardwareUnsupportedOperationError;
}

static OSStatus DestroyDevice(AudioServerPlugInDriverRef driver, AudioObjectID device) {
    (void)driver, (void)device;
    return kAudioHardwareUnsupportedOperationError;
}

static OSStatus AddDeviceClient(AudioServerPlugInDriverRef driver, AudioObjectID device,
                                const AudioServerPlugInClientInfo *client) {
    if (driver != gDriver || !client) return kAudioHardwareBadObjectError;
    if (device != kObjectFeed) return kAudioHardwareNoError;
    pthread_mutex_lock(&gLock);
    struct Client *slot = NULL;
    for (int i = 0; i < MAX_CLIENTS; i++) {
        if (gFeedClients[i].used && gFeedClients[i].id == client->mClientID) {
            slot = &gFeedClients[i];
            break;
        }
        if (!gFeedClients[i].used && !slot) slot = &gFeedClients[i];
    }
    // With no slot left the client is not written down, and so can never
    // start the feed.
    if (slot) {
        slot->used = true;
        slot->started = false;
        slot->id = client->mClientID;
        slot->pid = client->mProcessID;
    }
    pthread_mutex_unlock(&gLock);
    return kAudioHardwareNoError;
}

static OSStatus RemoveDeviceClient(AudioServerPlugInDriverRef driver, AudioObjectID device,
                                   const AudioServerPlugInClientInfo *client) {
    if (driver != gDriver || !client) return kAudioHardwareBadObjectError;
    if (device != kObjectFeed) return kAudioHardwareNoError;
    pthread_mutex_lock(&gLock);
    for (int i = 0; i < MAX_CLIENTS; i++) {
        if (gFeedClients[i].used && gFeedClients[i].id == client->mClientID) {
            feed_client_stopped(&gFeedClients[i]);
            gFeedClients[i].used = false;
        }
    }
    pthread_mutex_unlock(&gLock);
    return kAudioHardwareNoError;
}

static OSStatus PerformDeviceConfigurationChange(AudioServerPlugInDriverRef driver, AudioObjectID device,
                                                 UInt64 action, void *info) {
    (void)driver, (void)device, (void)action, (void)info;
    return kAudioHardwareNoError;
}

static OSStatus AbortDeviceConfigurationChange(AudioServerPlugInDriverRef driver, AudioObjectID device,
                                               UInt64 action, void *info) {
    (void)driver, (void)device, (void)action, (void)info;
    return kAudioHardwareNoError;
}

// ---------------------------------------------------------------------------
// Properties
// ---------------------------------------------------------------------------

static AudioStreamBasicDescription stream_format(void) {
    AudioStreamBasicDescription format = {
        .mSampleRate = RATE,
        .mFormatID = kAudioFormatLinearPCM,
        .mFormatFlags = kAudioFormatFlagIsFloat | kAudioFormatFlagsNativeEndian | kAudioFormatFlagIsPacked,
        .mBytesPerPacket = BYTES_PER_FRAME,
        .mFramesPerPacket = 1,
        .mBytesPerFrame = BYTES_PER_FRAME,
        .mChannelsPerFrame = CHANNELS,
        .mBitsPerChannel = 8 * sizeof(Float32),
    };
    return format;
}

static Boolean is_stream_format(const AudioStreamBasicDescription *format) {
    AudioStreamBasicDescription ours = stream_format();
    return format->mSampleRate == ours.mSampleRate && format->mFormatID == ours.mFormatID &&
           format->mFormatFlags == ours.mFormatFlags && format->mBytesPerFrame == ours.mBytesPerFrame &&
           format->mChannelsPerFrame == ours.mChannelsPerFrame && format->mBitsPerChannel == ours.mBitsPerChannel;
}

// One value of a property: its size when `out` is NULL, and the value too
// when it is not.
#define VALUE(type, value)                                                      \
    do {                                                                        \
        *used = sizeof(type);                                                   \
        if (out) {                                                              \
            if (cap < sizeof(type)) return kAudioHardwareBadPropertySizeError;  \
            *(type *)out = (value);                                             \
        }                                                                       \
        return kAudioHardwareNoError;                                           \
    } while (0)

// A list of objects: as many as there is room for.
static OSStatus objects(const AudioObjectID *ids, UInt32 count, UInt32 cap, UInt32 *used, void *out) {
    if (out) {
        UInt32 room = cap / sizeof(AudioObjectID);
        if (count > room) count = room;
        if (count > 0) memcpy(out, ids, count * sizeof(AudioObjectID));
    }
    *used = count * sizeof(AudioObjectID);
    return kAudioHardwareNoError;
}

static OSStatus plugin_property(const AudioObjectPropertyAddress *address, UInt32 qualifier_size,
                                const void *qualifier, UInt32 cap, UInt32 *used, void *out) {
    switch (address->mSelector) {
    case kAudioObjectPropertyBaseClass:
        VALUE(AudioClassID, kAudioObjectClassID);
    case kAudioObjectPropertyClass:
        VALUE(AudioClassID, kAudioPlugInClassID);
    case kAudioObjectPropertyOwner:
        VALUE(AudioObjectID, kAudioObjectUnknown);
    case kAudioObjectPropertyManufacturer:
        VALUE(CFStringRef, CFSTR("Pace Remote"));
    case kAudioObjectPropertyOwnedObjects:
    case kAudioPlugInPropertyDeviceList: {
        AudioObjectID devices[2] = {kObjectFeed, kObjectMic};
        return objects(devices, atomic_load(&gMicPublished) ? 2 : 1, cap, used, out);
    }
    case kAudioPlugInPropertyBoxList:
        return objects(NULL, 0, cap, used, out);
    case kAudioPlugInPropertyTranslateUIDToDevice: {
        AudioObjectID found = kAudioObjectUnknown;
        if (out && qualifier && qualifier_size == sizeof(CFStringRef)) {
            CFStringRef uid = *(const CFStringRef *)qualifier;
            if (uid && CFGetTypeID(uid) == CFStringGetTypeID()) {
                if (CFEqual(uid, CFSTR(FEED_UID))) {
                    found = kObjectFeed;
                } else if (CFEqual(uid, CFSTR(MIC_UID)) && atomic_load(&gMicPublished)) {
                    found = kObjectMic;
                }
            }
        }
        VALUE(AudioObjectID, found);
    }
    case kAudioPlugInPropertyTranslateUIDToBox:
        VALUE(AudioObjectID, kAudioObjectUnknown);
    case kAudioPlugInPropertyResourceBundle:
        VALUE(CFStringRef, CFSTR(""));
    default:
        return kAudioHardwareUnknownPropertyError;
    }
}

static OSStatus device_property(AudioObjectID device, const AudioObjectPropertyAddress *address, UInt32 cap,
                                UInt32 *used, void *out) {
    Boolean feed = device == kObjectFeed;
    // The feed plays and the microphone records; each has the one stream.
    Boolean in_scope = address->mScope == kAudioObjectPropertyScopeGlobal ||
                       address->mScope == (feed ? kAudioObjectPropertyScopeOutput : kAudioObjectPropertyScopeInput);
    switch (address->mSelector) {
    case kAudioObjectPropertyBaseClass:
        VALUE(AudioClassID, kAudioObjectClassID);
    case kAudioObjectPropertyClass:
        VALUE(AudioClassID, kAudioDeviceClassID);
    case kAudioObjectPropertyOwner:
        VALUE(AudioObjectID, kAudioObjectPlugInObject);
    case kAudioObjectPropertyName:
        VALUE(CFStringRef, feed ? CFSTR("Pace Remote Microphone Feed") : CFSTR("Pace Remote Microphone"));
    case kAudioObjectPropertyManufacturer:
        VALUE(CFStringRef, CFSTR("Pace Remote"));
    case kAudioDevicePropertyDeviceUID:
        VALUE(CFStringRef, feed ? CFSTR(FEED_UID) : CFSTR(MIC_UID));
    case kAudioDevicePropertyModelUID:
        VALUE(CFStringRef, CFSTR(MODEL_UID));
    case kAudioDevicePropertyTransportType:
        VALUE(UInt32, kAudioDeviceTransportTypeVirtual);
    case kAudioDevicePropertyRelatedDevices:
        return objects(&device, 1, cap, used, out);
    case kAudioDevicePropertyClockDomain:
        VALUE(UInt32, 0);
    case kAudioDevicePropertyDeviceIsAlive:
        VALUE(UInt32, feed || atomic_load(&gMicPublished) ? 1 : 0);
    case kAudioDevicePropertyDeviceIsRunning: {
        pthread_mutex_lock(&gLock);
        UInt32 running = (feed ? gFeedRunning : gMicRunning) > 0;
        pthread_mutex_unlock(&gLock);
        VALUE(UInt32, running);
    }
    case kAudioDevicePropertyDeviceCanBeDefaultDevice:
        // The microphone may be chosen as the Mac's input; nothing here is
        // an output anyone should choose.
        VALUE(UInt32, !feed && address->mScope == kAudioObjectPropertyScopeInput ? 1 : 0);
    case kAudioDevicePropertyDeviceCanBeDefaultSystemDevice:
        VALUE(UInt32, 0);
    case kAudioDevicePropertyIsHidden:
        VALUE(UInt32, feed ? 1 : 0);
    case kAudioDevicePropertyLatency:
    case kAudioDevicePropertySafetyOffset:
        VALUE(UInt32, 0);
    case kAudioObjectPropertyOwnedObjects:
    case kAudioDevicePropertyStreams: {
        AudioObjectID stream = feed ? kObjectFeedStream : kObjectMicStream;
        return objects(&stream, in_scope ? 1 : 0, cap, used, out);
    }
    case kAudioObjectPropertyControlList:
        return objects(NULL, 0, cap, used, out);
    case kAudioDevicePropertyNominalSampleRate:
        VALUE(Float64, RATE);
    case kAudioDevicePropertyAvailableNominalSampleRates: {
        AudioValueRange only = {RATE, RATE};
        VALUE(AudioValueRange, only);
    }
    case kAudioDevicePropertyZeroTimeStampPeriod:
        VALUE(UInt32, CLOCK_PERIOD);
    case kAudioDevicePropertyPreferredChannelsForStereo: {
        *used = 2 * sizeof(UInt32);
        if (out) {
            if (cap < 2 * sizeof(UInt32)) return kAudioHardwareBadPropertySizeError;
            ((UInt32 *)out)[0] = 1;
            ((UInt32 *)out)[1] = 2;
        }
        return kAudioHardwareNoError;
    }
    case kAudioDevicePropertyPreferredChannelLayout: {
        UInt32 size = offsetof(AudioChannelLayout, mChannelDescriptions) + CHANNELS * sizeof(AudioChannelDescription);
        *used = size;
        if (out) {
            if (cap < size) return kAudioHardwareBadPropertySizeError;
            AudioChannelLayout *layout = out;
            memset(layout, 0, size);
            layout->mChannelLayoutTag = kAudioChannelLayoutTag_UseChannelDescriptions;
            layout->mNumberChannelDescriptions = CHANNELS;
            layout->mChannelDescriptions[0].mChannelLabel = kAudioChannelLabel_Left;
            layout->mChannelDescriptions[1].mChannelLabel = kAudioChannelLabel_Right;
        }
        return kAudioHardwareNoError;
    }
    case kAudioObjectPropertyCustomPropertyInfoList: {
        if (!feed) {
            *used = 0;
            return kAudioHardwareNoError;
        }
        AudioServerPlugInCustomPropertyInfo key = {
            kPropertyKey,
            kAudioServerPlugInCustomPropertyDataTypeCFPropertyList,
            kAudioServerPlugInCustomPropertyDataTypeNone,
        };
        VALUE(AudioServerPlugInCustomPropertyInfo, key);
    }
    case kPropertyKey:
        if (!feed) return kAudioHardwareUnknownPropertyError;
        VALUE(CFPropertyListRef, CFSTR(INTERFACE_VERSION));
    default:
        return kAudioHardwareUnknownPropertyError;
    }
}

static OSStatus stream_property(AudioObjectID stream, const AudioObjectPropertyAddress *address, UInt32 cap,
                                UInt32 *used, void *out) {
    Boolean feed = stream == kObjectFeedStream;
    switch (address->mSelector) {
    case kAudioObjectPropertyBaseClass:
        VALUE(AudioClassID, kAudioObjectClassID);
    case kAudioObjectPropertyClass:
        VALUE(AudioClassID, kAudioStreamClassID);
    case kAudioObjectPropertyOwner:
        VALUE(AudioObjectID, feed ? kObjectFeed : kObjectMic);
    case kAudioObjectPropertyOwnedObjects:
        return objects(NULL, 0, cap, used, out);
    case kAudioObjectPropertyName:
        VALUE(CFStringRef, feed ? CFSTR("Feed") : CFSTR("Microphone"));
    case kAudioStreamPropertyIsActive:
        VALUE(UInt32, 1);
    case kAudioStreamPropertyDirection:
        // 1 is an input stream, 0 an output.
        VALUE(UInt32, feed ? 0 : 1);
    case kAudioStreamPropertyTerminalType:
        VALUE(UInt32, feed ? kAudioStreamTerminalTypeLine : kAudioStreamTerminalTypeMicrophone);
    case kAudioStreamPropertyStartingChannel:
        VALUE(UInt32, 1);
    case kAudioStreamPropertyLatency:
        VALUE(UInt32, 0);
    case kAudioStreamPropertyVirtualFormat:
    case kAudioStreamPropertyPhysicalFormat:
        VALUE(AudioStreamBasicDescription, stream_format());
    case kAudioStreamPropertyAvailableVirtualFormats:
    case kAudioStreamPropertyAvailablePhysicalFormats: {
        AudioStreamRangedDescription only = {.mFormat = stream_format(), .mSampleRateRange = {RATE, RATE}};
        VALUE(AudioStreamRangedDescription, only);
    }
    default:
        return kAudioHardwareUnknownPropertyError;
    }
}

static OSStatus property(AudioObjectID object, const AudioObjectPropertyAddress *address, UInt32 qualifier_size,
                         const void *qualifier, UInt32 cap, UInt32 *used, void *out) {
    UInt32 unused = 0;
    if (!used) used = &unused;
    if (!address) return kAudioHardwareIllegalOperationError;
    switch (object) {
    case kAudioObjectPlugInObject:
        return plugin_property(address, qualifier_size, qualifier, cap, used, out);
    case kObjectFeed:
    case kObjectMic:
        return device_property(object, address, cap, used, out);
    case kObjectFeedStream:
    case kObjectMicStream:
        return stream_property(object, address, cap, used, out);
    default:
        return kAudioHardwareBadObjectError;
    }
}

// Whether a program may set this property: the feed's key, and the two
// things a program sets out of habit, which take only what they already
// are.
static Boolean settable(AudioObjectID object, AudioObjectPropertySelector selector) {
    switch (object) {
    case kObjectFeed:
        return selector == kPropertyKey || selector == kAudioDevicePropertyNominalSampleRate;
    case kObjectMic:
        return selector == kAudioDevicePropertyNominalSampleRate;
    case kObjectFeedStream:
    case kObjectMicStream:
        return selector == kAudioStreamPropertyVirtualFormat || selector == kAudioStreamPropertyPhysicalFormat;
    default:
        return false;
    }
}

static Boolean HasProperty(AudioServerPlugInDriverRef driver, AudioObjectID object, pid_t client,
                           const AudioObjectPropertyAddress *address) {
    (void)client;
    UInt32 size = 0;
    return driver == gDriver && property(object, address, 0, NULL, 0, &size, NULL) == kAudioHardwareNoError;
}

static OSStatus IsPropertySettable(AudioServerPlugInDriverRef driver, AudioObjectID object, pid_t client,
                                   const AudioObjectPropertyAddress *address, Boolean *out) {
    (void)client;
    if (driver != gDriver) return kAudioHardwareBadObjectError;
    UInt32 size = 0;
    OSStatus status = property(object, address, 0, NULL, 0, &size, NULL);
    if (status != kAudioHardwareNoError) return status;
    if (out) *out = settable(object, address->mSelector);
    return kAudioHardwareNoError;
}

static OSStatus GetPropertyDataSize(AudioServerPlugInDriverRef driver, AudioObjectID object, pid_t client,
                                    const AudioObjectPropertyAddress *address, UInt32 qualifier_size,
                                    const void *qualifier, UInt32 *out) {
    (void)client;
    if (driver != gDriver) return kAudioHardwareBadObjectError;
    return property(object, address, qualifier_size, qualifier, 0, out, NULL);
}

static OSStatus GetPropertyData(AudioServerPlugInDriverRef driver, AudioObjectID object, pid_t client,
                                const AudioObjectPropertyAddress *address, UInt32 qualifier_size,
                                const void *qualifier, UInt32 cap, UInt32 *used, void *out) {
    (void)client;
    if (driver != gDriver) return kAudioHardwareBadObjectError;
    if (!out) return kAudioHardwareIllegalOperationError;
    return property(object, address, qualifier_size, qualifier, cap, used, out);
}

static OSStatus SetPropertyData(AudioServerPlugInDriverRef driver, AudioObjectID object, pid_t client,
                                const AudioObjectPropertyAddress *address, UInt32 qualifier_size,
                                const void *qualifier, UInt32 size, const void *data) {
    (void)qualifier_size, (void)qualifier;
    if (driver != gDriver) return kAudioHardwareBadObjectError;
    if (!address || !data) return kAudioHardwareIllegalOperationError;
    if (!settable(object, address->mSelector)) {
        UInt32 unused = 0;
        OSStatus has = property(object, address, 0, NULL, 0, &unused, NULL);
        return has == kAudioHardwareNoError ? kAudioHardwareIllegalOperationError : has;
    }
    switch (address->mSelector) {
    case kPropertyKey: {
        // A host shows its key. The process that showed a good one, and no
        // other, may start the feed until it stops.
        if (size != sizeof(CFPropertyListRef)) return kAudioHardwareBadPropertySizeError;
        if (client <= 0 || !key_is_good(*(const CFPropertyListRef *)data)) return kAudioDevicePermissionsError;
        pthread_mutex_lock(&gLock);
        // While one host is playing, another's key changes nothing.
        OSStatus status = kAudioHardwareNoError;
        if (gFeedRunning > 0 && gAdmitted != client) {
            status = kAudioDevicePermissionsError;
        } else {
            gAdmitted = client;
            gAdmittedAt = mach_absolute_time();
        }
        pthread_mutex_unlock(&gLock);
        return status;
    }
    case kAudioDevicePropertyNominalSampleRate:
        if (size != sizeof(Float64)) return kAudioHardwareBadPropertySizeError;
        return *(const Float64 *)data == RATE ? kAudioHardwareNoError : kAudioDeviceUnsupportedFormatError;
    case kAudioStreamPropertyVirtualFormat:
    case kAudioStreamPropertyPhysicalFormat:
        if (size != sizeof(AudioStreamBasicDescription)) return kAudioHardwareBadPropertySizeError;
        return is_stream_format(data) ? kAudioHardwareNoError : kAudioDeviceUnsupportedFormatError;
    default:
        return kAudioHardwareIllegalOperationError;
    }
}

// ---------------------------------------------------------------------------
// IO
// ---------------------------------------------------------------------------

static OSStatus StartIO(AudioServerPlugInDriverRef driver, AudioObjectID device, UInt32 client) {
    if (driver != gDriver) return kAudioHardwareBadObjectError;
    OSStatus status = kAudioHardwareNoError;
    pthread_mutex_lock(&gLock);
    if (device == kObjectMic) {
        gMicRunning++;
    } else if (device == kObjectFeed) {
        // Only the process whose key was good plays into the microphone.
        struct Client *found = NULL;
        for (int i = 0; i < MAX_CLIENTS; i++) {
            if (gFeedClients[i].used && gFeedClients[i].id == client) found = &gFeedClients[i];
        }
        Boolean in_time = gFeedRunning > 0 ||
                          (Float64)(mach_absolute_time() - gAdmittedAt) < ADMITTED_SECONDS * RATE * gTicksPerFrame;
        if (!found || gAdmitted <= 0 || found->pid != gAdmitted || !in_time) {
            status = kAudioDevicePermissionsError;
        } else if (!found->started) {
            found->started = true;
            atomic_store(&gPlaying[found - gFeedClients], client + 1);
            if (gFeedRunning++ == 0) publish_mic(true);
        }
    } else {
        status = kAudioHardwareBadObjectError;
    }
    pthread_mutex_unlock(&gLock);
    return status;
}

static OSStatus StopIO(AudioServerPlugInDriverRef driver, AudioObjectID device, UInt32 client) {
    if (driver != gDriver) return kAudioHardwareBadObjectError;
    pthread_mutex_lock(&gLock);
    if (device == kObjectMic) {
        if (gMicRunning > 0) gMicRunning--;
    } else if (device == kObjectFeed) {
        for (int i = 0; i < MAX_CLIENTS; i++) {
            if (gFeedClients[i].used && gFeedClients[i].id == client) feed_client_stopped(&gFeedClients[i]);
        }
    }
    pthread_mutex_unlock(&gLock);
    return kAudioHardwareNoError;
}

// The clock: both devices count frames from gAnchor at the nominal rate,
// so a frame number means the same moment on both.
static OSStatus GetZeroTimeStamp(AudioServerPlugInDriverRef driver, AudioObjectID device, UInt32 client,
                                 Float64 *sample_time, UInt64 *host_time, UInt64 *seed) {
    (void)client;
    if (driver != gDriver) return kAudioHardwareBadObjectError;
    if (device != kObjectFeed && device != kObjectMic) return kAudioHardwareBadObjectError;
    Float64 ticks_per_period = gTicksPerFrame * CLOCK_PERIOD;
    UInt64 periods = (UInt64)((Float64)(mach_absolute_time() - gAnchor) / ticks_per_period);
    *sample_time = (Float64)periods * CLOCK_PERIOD;
    *host_time = gAnchor + (UInt64)((Float64)periods * ticks_per_period);
    *seed = 1;
    return kAudioHardwareNoError;
}

static OSStatus WillDoIOOperation(AudioServerPlugInDriverRef driver, AudioObjectID device, UInt32 client,
                                  UInt32 operation, Boolean *will, Boolean *in_place) {
    (void)client;
    if (driver != gDriver) return kAudioHardwareBadObjectError;
    Boolean ours = (device == kObjectFeed && (operation == kAudioServerPlugInIOOperationWriteMix ||
                                              operation == kAudioServerPlugInIOOperationProcessOutput)) ||
                   (device == kObjectMic && operation == kAudioServerPlugInIOOperationReadInput);
    if (will) *will = ours;
    if (in_place) *in_place = true;
    return kAudioHardwareNoError;
}

static OSStatus BeginIOOperation(AudioServerPlugInDriverRef driver, AudioObjectID device, UInt32 client,
                                 UInt32 operation, UInt32 frames, const AudioServerPlugInIOCycleInfo *cycle) {
    (void)driver, (void)device, (void)client, (void)operation, (void)frames, (void)cycle;
    return kAudioHardwareNoError;
}

static OSStatus EndIOOperation(AudioServerPlugInDriverRef driver, AudioObjectID device, UInt32 client,
                               UInt32 operation, UInt32 frames, const AudioServerPlugInIOCycleInfo *cycle) {
    (void)driver, (void)device, (void)client, (void)operation, (void)frames, (void)cycle;
    return kAudioHardwareNoError;
}

// Copies `frames` frames between `buffer` and the ring, from frame number
// `at` on, around the ring's end.
static void ring_copy(Float32 *buffer, int64_t at, UInt32 frames, Boolean to_ring) {
    UInt32 start = (UInt32)((uint64_t)at & (RING_FRAMES - 1));
    UInt32 first = RING_FRAMES - start;
    if (first > frames) first = frames;
    if (to_ring) {
        memcpy(&gRing[start * CHANNELS], buffer, first * BYTES_PER_FRAME);
        memcpy(gRing, buffer + first * CHANNELS, (frames - first) * BYTES_PER_FRAME);
    } else {
        memcpy(buffer, &gRing[start * CHANNELS], first * BYTES_PER_FRAME);
        memcpy(buffer + first * CHANNELS, gRing, (frames - first) * BYTES_PER_FRAME);
    }
}

// Silences `frames` frames of the ring from frame number `at` on.
static void ring_silence(int64_t at, UInt32 frames) {
    UInt32 start = (UInt32)((uint64_t)at & (RING_FRAMES - 1));
    UInt32 first = RING_FRAMES - start;
    if (first > frames) first = frames;
    memset(&gRing[start * CHANNELS], 0, first * BYTES_PER_FRAME);
    memset(gRing, 0, (frames - first) * BYTES_PER_FRAME);
}

// Whether `client`'s sound goes into the feed's mix: it is the host whose
// key was good, and it started. Read without the lock.
static Boolean playing(UInt32 client) {
    for (int i = 0; i < MAX_CLIENTS; i++) {
        if (atomic_load(&gPlaying[i]) == client + 1) return true;
    }
    return false;
}

// On the server's real-time threads: nothing here waits or allocates.
static OSStatus DoIOOperation(AudioServerPlugInDriverRef driver, AudioObjectID device, AudioObjectID stream,
                              UInt32 client, UInt32 operation, UInt32 frames,
                              const AudioServerPlugInIOCycleInfo *cycle, void *buffer, void *secondary) {
    (void)secondary;
    if (driver != gDriver) return kAudioHardwareBadObjectError;
    if (!buffer || !cycle || frames == 0) return kAudioHardwareNoError;
    if (device == kObjectFeed && stream == kObjectFeedStream &&
        operation == kAudioServerPlugInIOOperationProcessOutput) {
        // One client's sound, before the server mixes it with the
        // others': a process that joined a running feed without showing
        // a key plays silence.
        if (!playing(client)) memset(buffer, 0, frames * BYTES_PER_FRAME);
        return kAudioHardwareNoError;
    }
    // More at once than the ring is made for is not carried: silence.
    Boolean fits = frames <= RING_FRAMES / 4;
    if (device == kObjectFeed && stream == kObjectFeedStream && operation == kAudioServerPlugInIOOperationWriteMix) {
        if (!fits) return kAudioHardwareNoError;
        int64_t at = (int64_t)cycle->mOutputTime.mSampleTime;
        int64_t end = atomic_load(&gWrittenEnd);
        if (atomic_load(&gRunBegin) == INT64_MAX || at < end || at - end > RING_FRAMES / 4) {
            // The first write, or one far from the last: a new run, and
            // nothing before it is good.
            atomic_store(&gRunBegin, at);
        } else if (at > end) {
            // A cycle the server skipped is silence, and what was played
            // before it stays good.
            ring_silence(end, (UInt32)(at - end));
        }
        ring_copy(buffer, at, frames, true);
        atomic_store(&gWrittenEnd, at + (int64_t)frames);
    } else if (device == kObjectMic && stream == kObjectMicStream &&
               operation == kAudioServerPlugInIOOperationReadInput) {
        int64_t at = (int64_t)cycle->mInputTime.mSampleTime;
        int64_t end = atomic_load(&gWrittenEnd);
        int64_t begin = atomic_load(&gRunBegin);
        // Nothing older than the ring holds, less what a write under way
        // may be replacing.
        int64_t oldest = end - (RING_FRAMES / 2);
        if (begin < oldest) begin = oldest;
        int64_t from = at > begin ? at : begin;
        int64_t to = at + (int64_t)frames < end ? at + (int64_t)frames : end;
        memset(buffer, 0, frames * BYTES_PER_FRAME);
        if (fits && begin != INT64_MAX && from < to) {
            ring_copy((Float32 *)buffer + (from - at) * CHANNELS, from, (UInt32)(to - from), false);
        }
    }
    return kAudioHardwareNoError;
}

static AudioServerPlugInDriverInterface gInterface = {
    NULL,
    QueryInterface,
    AddRef,
    Release,
    Initialize,
    CreateDevice,
    DestroyDevice,
    AddDeviceClient,
    RemoveDeviceClient,
    PerformDeviceConfigurationChange,
    AbortDeviceConfigurationChange,
    HasProperty,
    IsPropertySettable,
    GetPropertyDataSize,
    GetPropertyData,
    SetPropertyData,
    StartIO,
    StopIO,
    GetZeroTimeStamp,
    WillDoIOOperation,
    BeginIOOperation,
    DoIOOperation,
    EndIOOperation,
};

// The factory the bundle's Info.plist names (CFPlugInFactories).
__attribute__((visibility("default"))) void *PaceRemoteMicrophone_Create(CFAllocatorRef allocator,
                                                                          CFUUIDRef requested) {
    (void)allocator;
    if (!requested || !CFEqual(requested, kAudioServerPlugInTypeUUID)) return NULL;
    return gDriver;
}
