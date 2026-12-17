#pragma once

#include <stdint.h>

// Lock-free single-producer, single-consumer stereo float ring buffer for
// feeding CoreAudio's realtime render callback from a producer thread without
// locks, allocations, or UniFFI calls on the realtime thread.
typedef struct PaceAudioRing PaceAudioRing;

PaceAudioRing * _Nonnull pace_audio_ring_new(void);
void pace_audio_ring_free(PaceAudioRing * _Nonnull ring);
void pace_audio_ring_clear(PaceAudioRing * _Nonnull ring);
uint32_t pace_audio_ring_available(const PaceAudioRing * _Nonnull ring);
uint32_t pace_audio_ring_push_interleaved(
    PaceAudioRing * _Nonnull ring,
    const float * _Nonnull interleaved,
    uint32_t frames);
uint32_t pace_audio_ring_pop_planar(
    PaceAudioRing * _Nonnull ring,
    float * _Nonnull left,
    float * _Nonnull right,
    uint32_t frames);
