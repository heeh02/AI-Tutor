package io.github.heeh02.aicompanion

import android.content.Context
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.media.MediaPlayer
import android.media.MediaRecorder
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.util.Log
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import java.io.File
import java.io.RandomAccessFile

/** A short headset-local microphone check. All calls and callbacks run on the main thread. */
internal class HeadsetAudio(private val context: Context) {
    enum class State { Idle, Recording, Ready, Preparing, Playing }

    var state by mutableStateOf(State.Idle)
        private set
    var message by mutableStateOf(R.string.mic_idle)
        private set

    private val handler = Handler(Looper.getMainLooper())
    private val finishRecording = Runnable { finish() }
    private val audioManager = context.getSystemService(AudioManager::class.java)
    private val attributes = AudioAttributes.Builder()
        .setUsage(AudioAttributes.USAGE_MEDIA)
        .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
        .build()
    private var audioFocus: AudioFocusRequest? = null
    private var recorder: MediaRecorder? = null
    private var player: MediaPlayer? = null
    private var clip: RandomAccessFile? = null

    fun permissionResult(granted: Boolean) {
        message = if (granted) R.string.mic_idle else R.string.mic_denied
    }

    @Suppress("DEPRECATION")
    fun record() {
        discard()
        try {
            val file = File.createTempFile("mic-", ".m4a", context.cacheDir)
            try {
                clip = RandomAccessFile(file, "rw")
            } finally {
                // Keep only an open descriptor. Process death also releases the recording.
                check(file.delete())
            }
            val next = if (Build.VERSION.SDK_INT >= 31) MediaRecorder(context) else MediaRecorder()
            recorder = next
            next.setAudioSource(MediaRecorder.AudioSource.MIC)
            next.setOutputFormat(MediaRecorder.OutputFormat.MPEG_4)
            next.setAudioEncoder(MediaRecorder.AudioEncoder.AAC)
            next.setOutputFile(checkNotNull(clip).fd)
            next.setOnErrorListener { sender, _, _ ->
                if (sender === recorder) fail(R.string.mic_error)
            }
            next.prepare()
            next.start()
            state = State.Recording
            message = R.string.mic_recording
            handler.postDelayed(finishRecording, 10_000L)
        } catch (_: SecurityException) {
            fail(R.string.mic_denied)
        } catch (_: Exception) {
            fail(R.string.mic_error)
        }
    }

    fun finish() {
        val active = recorder ?: return
        handler.removeCallbacks(finishRecording)
        try {
            active.stop()
            recorder = null
            releaseResource("recorder") { active.release() }
            state = State.Ready
            message = R.string.mic_ready
        } catch (_: RuntimeException) {
            // Some devices cannot encode a clip if the user stops immediately.
            fail(R.string.mic_error)
        }
    }

    fun play() {
        val recording = clip ?: return
        if (state != State.Ready) return
        try {
            val next = MediaPlayer()
            player = next
            val request = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT)
                .setAudioAttributes(attributes)
                .setOnAudioFocusChangeListener({ change ->
                    if (change < 0 && player === next) stopPlayback()
                }, handler)
                .build()
            if (audioManager?.requestAudioFocus(request) != AudioManager.AUDIOFOCUS_REQUEST_GRANTED) {
                stopPlayback()
                message = R.string.audio_busy
                return
            }
            audioFocus = request
            next.setAudioAttributes(attributes)
            recording.seek(0)
            next.setDataSource(recording.fd)
            next.setOnPreparedListener { prepared ->
                if (player === prepared) {
                    try {
                        prepared.start()
                        state = State.Playing
                        message = R.string.mic_playing
                    } catch (_: IllegalStateException) {
                        fail(R.string.play_error)
                    }
                }
            }
            next.setOnCompletionListener { if (player === it) stopPlayback() }
            next.setOnErrorListener { sender, _, _ ->
                if (player === sender) fail(R.string.play_error)
                true
            }
            state = State.Preparing
            message = R.string.mic_preparing
            next.prepareAsync()
        } catch (_: Exception) {
            fail(R.string.play_error)
        }
    }

    fun stopPlayback() {
        val active = player
        player = null
        val focus = audioFocus
        audioFocus = null
        releaseResource("player") { active?.release() }
        releaseResource("audio focus") { focus?.let { audioManager?.abandonAudioFocusRequest(it) } }
        if (clip != null) {
            state = State.Ready
            message = R.string.mic_ready
        }
    }

    fun onHidden() {
        // Keep an idle permission/error message when the system dialog obscures the window.
        if (state != State.Idle) discard()
    }

    fun discard() {
        handler.removeCallbacks(finishRecording)
        val active = recorder
        recorder = null
        val recording = clip
        clip = null
        stopPlayback()
        releaseResource("recorder") { active?.release() }
        releaseResource("clip") { recording?.close() }
        state = State.Idle
        message = R.string.mic_idle
    }

    private inline fun releaseResource(name: String, release: () -> Unit) {
        try {
            release()
        } catch (error: Exception) {
            // A disconnected media service must not prevent other owners from being released.
            Log.w("HeadsetAudio", "Failed to release $name", error)
        }
    }

    private fun fail(reason: Int) {
        discard()
        message = reason
    }
}
