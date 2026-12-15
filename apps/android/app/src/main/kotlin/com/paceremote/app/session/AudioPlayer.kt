package com.paceremote.app.session

import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioTimestamp
import android.media.AudioTrack
import android.os.Process
import android.util.Log
import uniffi.pace_client.Session
import java.nio.ByteBuffer
import java.nio.ByteOrder

/**
 * Plays the host's sound. The Rust core keeps the buffer and decodes Opus
 * (the same buffer the desktop viewer uses); this asks it for samples on a
 * thread of its own, 5 ms (an Opus frame) at a time, and hands them to an
 * `AudioTrack` on Android's low-latency path as they are. The core itself
 * plays a fraction of a percent faster or slower to follow the host's
 * clock: a low-latency track takes no change of sample rate.
 *
 * It plays as media: the volume keys and Do Not Disturb treat it as such,
 * and it mixes with other apps' audio rather than stopping them (no audio
 * focus is taken).
 */
class AudioPlayer {
    @Volatile
    private var running = false
    private var thread: Thread? = null
    private var track: AudioTrack? = null

    /** Starts playing what `session` hands out. Returns why it could not. */
    fun start(session: Session): String? {
        val format = AudioFormat.Builder()
            .setSampleRate(RATE)
            .setEncoding(AudioFormat.ENCODING_PCM_FLOAT)
            .setChannelMask(AudioFormat.CHANNEL_OUT_STEREO)
            .build()
        val least = AudioTrack.getMinBufferSize(RATE, AudioFormat.CHANNEL_OUT_STEREO, AudioFormat.ENCODING_PCM_FLOAT)
        if (least <= 0) return "this device has no 48 kHz stereo output"
        // Room for two of the chunks written at a time at least, so the
        // track has one to play while the next is made.
        val size = maxOf(least, 2 * CHUNK * 2 * 4)
        val track = try {
            AudioTrack.Builder()
                .setAudioAttributes(
                    AudioAttributes.Builder()
                        .setUsage(AudioAttributes.USAGE_MEDIA)
                        .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
                        .build(),
                )
                .setAudioFormat(format)
                .setBufferSizeInBytes(size)
                .setTransferMode(AudioTrack.MODE_STREAM)
                .setPerformanceMode(AudioTrack.PERFORMANCE_MODE_LOW_LATENCY)
                .build()
        } catch (e: Exception) {
            return "the audio output wouldn't start: ${e.message}"
        }
        if (track.state != AudioTrack.STATE_INITIALIZED) {
            track.release()
            return "the audio output wouldn't start"
        }
        this.track = track
        running = true
        thread = Thread({ render(session, track) }, "pace-sound").apply { start() }
        Log.i("pace", "sound: buffer ${track.bufferSizeInFrames} frames at $RATE Hz")
        return null
    }

    /**
     * Stops the thread first, and waits for it, so the session it renders
     * from cannot be let go of while a render call could still run.
     */
    fun stop() {
        running = false
        thread?.join(500)
        thread = null
        track?.let {
            // Each one a gap in what was heard; the core's own count says
            // what it had to conceal.
            Log.i("pace", "sound: the output ran dry ${it.underrunCount} times")
            runCatching { it.pause() }
            runCatching { it.flush() }
            it.release()
        }
        track = null
    }

    private fun render(session: Session, track: AudioTrack) {
        Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_AUDIO)
        val buffer = ByteBuffer.allocateDirect(CHUNK * 2 * 4).order(ByteOrder.nativeOrder())
        val stamp = AudioTimestamp()
        var written = 0L
        track.play()
        while (running) {
            // What the device holds ahead of the samples handed over now:
            // what was written and has not been heard yet.
            val samples = session.audioRenderPcm(CHUNK.toUInt(), ahead(track, stamp, written).toULong())
            buffer.clear()
            buffer.put(samples, 0, minOf(samples.size, buffer.capacity()))
            buffer.flip()
            val wrote = track.write(buffer, buffer.remaining(), AudioTrack.WRITE_BLOCKING)
            if (wrote < 0) {
                Log.w("pace", "sound: the output stopped taking samples ($wrote)")
                break
            }
            written += wrote / 8
        }
    }

    /** Microseconds between a sample written now and its being heard. */
    private fun ahead(track: AudioTrack, stamp: AudioTimestamp, written: Long): Long {
        val heard = if (track.getTimestamp(stamp)) {
            stamp.framePosition + (System.nanoTime() - stamp.nanoTime) * RATE / 1_000_000_000L
        } else {
            // Until the device says: what the track has played, and its
            // buffer again for the mixer behind it.
            (track.playbackHeadPosition.toLong() and 0xFFFFFFFFL) - track.bufferSizeInFrames
        }
        return ((written - heard).coerceAtLeast(0) * 1_000_000L / RATE).coerceAtMost(500_000)
    }

    private companion object {
        const val RATE = 48_000

        /** Samples per channel written at a time: 5 ms, an Opus frame. */
        const val CHUNK = RATE / 200
    }
}
