// Spatial entry adapted from WelcomeSpace, Copyright 2025-2026 PICO, Apache-2.0.
package io.github.heeh02.aicompanion

import android.app.Application
import com.pico.spatial.ui.design.PicoTheme
import com.pico.spatial.ui.foundation.dsl.DefaultWindowContainer
import com.pico.spatial.ui.foundation.dsl.launch
import com.pico.spatial.ui.platform.stub.SpatialLaunchActivity

class CompanionActivity : SpatialLaunchActivity()

class CompanionApplication : Application() {
    override fun onCreate() {
        super.onCreate()
        launch {
            DefaultWindowContainer {
                PicoTheme { CompanionWindow() }
            }
        }
    }
}
