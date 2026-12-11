package io.github.heeh02.aicompanion

import android.Manifest
import android.content.pm.PackageManager
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.currentStateAsState
import com.pico.spatial.ui.design.Button
import com.pico.spatial.ui.design.Text
import com.pico.spatial.ui.design.windows.Toolbar
import com.pico.spatial.ui.foundation.content.Model
import com.pico.spatial.ui.foundation.content.ModelLoadingState
import com.pico.spatial.ui.foundation.content.Resizability
import com.pico.spatial.ui.foundation.content.Source
import com.pico.spatial.ui.foundation.content.SpatialModelView
import com.pico.spatial.ui.foundation.layout.requiredDepth
import com.pico.spatial.ui.platform.LocalSpatialContainerStateManager
import com.pico.spatial.ui.platform.containers.WindowContainerScope

@Composable
internal fun WindowContainerScope.CompanionWindow() {
    val context = LocalContext.current
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val activityState by lifecycle.currentStateAsState()
    val windowState = LocalSpatialContainerStateManager.current
    val sighted by windowState.isSighted
    val audio = remember { HeadsetAudio(context.applicationContext) }
    val permission = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) {
        // Permission UI can suspend the app. Starting always takes another explicit tap.
        audio.permissionResult(it)
    }

    LaunchedEffect(audio, sighted) {
        if (!sighted) audio.onHidden()
    }
    DisposableEffect(lifecycle, audio) {
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_PAUSE || event == Lifecycle.Event.ON_STOP) audio.onHidden()
        }
        lifecycle.addObserver(observer)
        onDispose {
            lifecycle.removeObserver(observer)
            audio.discard()
        }
    }

    // A queued click may run before Compose disables a button after suspension.
    fun whileVisible(action: () -> Unit) {
        if (lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED) && windowState.isSighted.value) {
            action()
        }
    }

    Box(
        modifier = Modifier.windowConstraints(width = 640.dp, height = 640.dp, depth = 480.dp),
        contentAlignment = Alignment.Center,
    ) {
        if (activityState.isAtLeast(Lifecycle.State.STARTED)) CompanionModel()
        Toolbar {
            AudioControls(
                audio = audio,
                enabled = sighted && activityState.isAtLeast(Lifecycle.State.RESUMED),
                start = {
                    whileVisible {
                        if (context.checkSelfPermission(Manifest.permission.RECORD_AUDIO) ==
                            PackageManager.PERMISSION_GRANTED
                        ) {
                            audio.record()
                        } else {
                            permission.launch(Manifest.permission.RECORD_AUDIO)
                        }
                    }
                },
                replay = { whileVisible(audio::play) },
            )
        }
    }
}

@Composable
private fun CompanionModel() {
    var attempt by remember { mutableIntStateOf(0) }
    val source = remember { Source.assets("companion/whale-child.glb") }
    key(attempt) {
        SpatialModelView(
            source = source,
            modifier = Modifier.size(570.dp).requiredDepth(450.dp),
            resizability = Resizability.FitInside,
        ) { state: ModelLoadingState ->
            when (state) {
                is ModelLoadingState.Success -> Model(state.model)
                ModelLoadingState.Loading -> Text(stringResource(R.string.model_loading))
                is ModelLoadingState.Error -> Column(horizontalAlignment = Alignment.CenterHorizontally) {
                    Text(stringResource(R.string.model_failed))
                    Button(onClick = { attempt++ }) { Text(stringResource(R.string.retry)) }
                }
            }
        }
    }
}

@Composable
private fun AudioControls(audio: HeadsetAudio, enabled: Boolean, start: () -> Unit, replay: () -> Unit) {
    Column(horizontalAlignment = Alignment.CenterHorizontally) {
        Text(stringResource(audio.message))
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            when (audio.state) {
                HeadsetAudio.State.Idle ->
                    Button(onClick = start, enabled = enabled) { Text(stringResource(R.string.mic_test)) }
                HeadsetAudio.State.Recording -> {
                    Button(onClick = audio::finish) { Text(stringResource(R.string.finish)) }
                    Button(onClick = audio::discard) { Text(stringResource(R.string.cancel)) }
                }
                HeadsetAudio.State.Ready -> {
                    Button(onClick = replay, enabled = enabled) { Text(stringResource(R.string.replay)) }
                    Button(onClick = audio::discard) { Text(stringResource(R.string.discard)) }
                }
                HeadsetAudio.State.Preparing, HeadsetAudio.State.Playing ->
                    Button(onClick = audio::stopPlayback) { Text(stringResource(R.string.stop)) }
            }
        }
    }
}
