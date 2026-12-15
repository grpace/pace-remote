package com.paceremote.app.session

import android.annotation.SuppressLint
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.MediaRecorder
import android.os.Process
import android.util.Log
import uniffi.pace_client.Session
import java.nio.ByteBuffer
import java.nio.ByteOrder

/**
 * This device's microphone, while the computer takes it: 48 kHz mono handed
 * to the core, which encodes and sends it. The caller has the
 * `RECORD_AUDIO` permission.
 */
class MicrophoneRecorder {
    @Volatile
    private var running = false
    private var thread: Thread? = null
    private var record: AudioRecord? = null

    /** Starts recording for `session`. Returns why it could not. */
    @SuppressLint("MissingPermission")
    fun start(session: Session): String? {
        val least = AudioRecord.getMinBufferSize(RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_FLOAT)
        if (least <= 0) return "this device has no 48 kHz microphone"
        val record = try {
            AudioRecord(
                MediaRecorder.AudioSource.VOICE_COMMUNICATION,
                RATE,
                AudioFormat.CHANNEL_IN_MONO,
                AudioFormat.ENCODING_PCM_FLOAT,
                maxOf(least, RATE / 10 * 4),
            )
        } catch (e: Exception) {
            return "the microphone wouldn't start: ${e.message}"
        }
        if (record.state != AudioRecord.STATE_INITIALIZED) {
            record.release()
            return "the microphone wouldn't start"
        }
        this.record = record
        running = true
        thread = Thread({ capture(session, record) }, "pace-microphone").apply { start() }
        return null
    }

    fun stop() {
        running = false
        thread?.join(500)
        thread = null
        record?.let {
            runCatching { it.stop() }
            it.release()
        }
        record = null
    }

    private fun capture(session: Session, record: AudioRecord) {
        Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_AUDIO)
        // Ten milliseconds at a time: a microphone frame's worth.
        val samples = FloatArray(RATE / 100)
        val bytes = ByteBuffer.allocate(samples.size * 4).order(ByteOrder.LITTLE_ENDIAN)
        record.startRecording()
        while (running) {
            val read = record.read(samples, 0, samples.size, AudioRecord.READ_BLOCKING)
            if (read < 0) {
                Log.w("pace", "microphone: recording stopped ($read)")
                break
            }
            bytes.clear()
            for (i in 0 until read) bytes.putFloat(samples[i])
            session.microphoneFeed(bytes.array().copyOf(read * 4))
        }
    }

    private companion object {
        const val RATE = 48_000
    }
}
