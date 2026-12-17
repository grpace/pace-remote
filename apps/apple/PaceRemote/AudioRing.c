#include "AudioRing.h"

#include <stdatomic.h>
#include <stdlib.h>
#include <string.h>

// Power-of-two capacity: 4096 stereo frames (~85 ms at 48 kHz).
#define PACE_AUDIO_RING_CAP 4096u
#define PACE_AUDIO_RING_MASK (PACE_AUDIO_RING_CAP - 1u)

struct PaceAudioRing {
    _Atomic uint32_t read_pos;
    _Atomic uint32_t write_pos;
    float left[PACE_AUDIO_RING_CAP];
    float right[PACE_AUDIO_RING_CAP];
};

PaceAudioRing * _Nonnull pace_audio_ring_new(void) {
    PaceAudioRing *ring = (PaceAudioRing *)calloc(1, sizeof(PaceAudioRing));
    atomic_init(&ring->read_pos, 0);
    atomic_init(&ring->write_pos, 0);
    return ring;
}

void pace_audio_ring_free(PaceAudioRing * _Nonnull ring) {
    free(ring);
}

void pace_audio_ring_clear(PaceAudioRing * _Nonnull ring) {
    atomic_store_explicit(&ring->read_pos, 0, memory_order_relaxed);
    atomic_store_explicit(&ring->write_pos, 0, memory_order_release);
}

uint32_t pace_audio_ring_available(const PaceAudioRing * _Nonnull ring) {
    uint32_t w = atomic_load_explicit(&ring->write_pos, memory_order_acquire);
    uint32_t r = atomic_load_explicit(&ring->read_pos, memory_order_acquire);
    return w - r;
}

uint32_t pace_audio_ring_push_interleaved(
    PaceAudioRing * _Nonnull ring,
    const float * _Nonnull interleaved,
    uint32_t frames)
{
    uint32_t w = atomic_load_explicit(&ring->write_pos, memory_order_relaxed);
    uint32_t r = atomic_load_explicit(&ring->read_pos, memory_order_acquire);
    uint32_t free_frames = PACE_AUDIO_RING_CAP - (w - r);
    uint32_t n = frames < free_frames ? frames : free_frames;
    for (uint32_t i = 0; i < n; i++) {
        uint32_t idx = (w + i) & PACE_AUDIO_RING_MASK;
        ring->left[idx] = interleaved[2 * i];
        ring->right[idx] = interleaved[2 * i + 1];
    }
    atomic_store_explicit(&ring->write_pos, w + n, memory_order_release);
    return n;
}

uint32_t pace_audio_ring_pop_planar(
    PaceAudioRing * _Nonnull ring,
    float * _Nonnull left,
    float * _Nonnull right,
    uint32_t frames)
{
    uint32_t r = atomic_load_explicit(&ring->read_pos, memory_order_relaxed);
    uint32_t w = atomic_load_explicit(&ring->write_pos, memory_order_acquire);
    uint32_t avail = w - r;
    uint32_t n = frames < avail ? frames : avail;
    for (uint32_t i = 0; i < n; i++) {
        uint32_t idx = (r + i) & PACE_AUDIO_RING_MASK;
        left[i] = ring->left[idx];
        right[i] = ring->right[idx];
    }
    if (n < frames) {
        size_t tail = (size_t)(frames - n) * sizeof(float);
        memset(left + n, 0, tail);
        memset(right + n, 0, tail);
    }
    atomic_store_explicit(&ring->read_pos, r + n, memory_order_release);
    return n;
}
