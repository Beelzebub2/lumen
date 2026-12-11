package dev.lumen.screencast

import android.graphics.Color
import android.os.Bundle
import android.view.Gravity
import android.view.ViewGroup
import android.view.WindowManager
import android.widget.FrameLayout
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.lumen.screencast.rtc.Presentation
import dev.lumen.screencast.share.ShareNotifications
import dev.lumen.screencast.share.ShareState
import dev.lumen.screencast.ui.theme.LumenColors
import dev.lumen.screencast.ui.theme.LumenTheme
import kotlinx.coroutines.delay
import org.webrtc.RendererCommon
import org.webrtc.SurfaceViewRenderer

/**
 * Shows the screen a PC sends to this phone, edge to edge. Tapping shows the controls for a few seconds. The
 * activity closes by itself when the PC stops.
 */
class PresentActivity : ComponentActivity() {

    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge(
            statusBarStyle = SystemBarStyle.dark(Color.TRANSPARENT),
            navigationBarStyle = SystemBarStyle.dark(Color.TRANSPARENT),
        )
        super.onCreate(savedInstanceState)
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        WindowCompat.getInsetsController(window, window.decorView).apply {
            systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
            hide(WindowInsetsCompat.Type.systemBars())
        }
        ShareNotifications.hidePresentation(this)
        setContent {
            LumenTheme {
                val presentation by ShareState.presentation.collectAsStateWithLifecycle()
                val current = presentation
                LaunchedEffect(current) {
                    if (current == null) finish() else current.opened = true
                }
                if (current != null) {
                    PresentScreen(
                        presentation = current,
                        onClose = ::finish,
                        onStop = {
                            current.stop()
                            finish()
                        },
                    )
                }
            }
        }
    }
}

private val Emphasized = CubicBezierEasing(0.05f, 0.7f, 0.1f, 1f)

@Composable
private fun PresentScreen(presentation: Presentation, onClose: () -> Unit, onStop: () -> Unit) {
    var controlsVisible by remember { mutableStateOf(true) }
    var pokes by remember { mutableIntStateOf(0) }
    LaunchedEffect(pokes, controlsVisible) {
        if (controlsVisible) {
            delay(3_000)
            controlsVisible = false
        }
    }

    Box(
        Modifier
            .fillMaxSize()
            .background(androidx.compose.ui.graphics.Color.Black)
            .clickable(interactionSource = remember { MutableInteractionSource() }, indication = null) {
                controlsVisible = !controlsVisible
                pokes++
            }
    ) {
        PcScreen(presentation, Modifier.fillMaxSize())
        AnimatedVisibility(
            visible = controlsVisible,
            enter = fadeIn(tween(200)) + slideInVertically(tween(380, easing = Emphasized)) { -it / 2 },
            exit = fadeOut(tween(160)) + slideOutVertically(tween(240)) { -it / 2 },
            modifier = Modifier.align(Alignment.TopCenter),
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .background(
                        Brush.verticalGradient(
                            listOf(androidx.compose.ui.graphics.Color.Black.copy(alpha = 0.75f), androidx.compose.ui.graphics.Color.Transparent)
                        )
                    )
                    .windowInsetsPadding(WindowInsets.safeDrawing)
                    .padding(start = 8.dp, end = 16.dp, top = 8.dp, bottom = 28.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                IconButton(onClick = onClose) {
                    Icon(Icons.Rounded.Close, contentDescription = "Close", tint = LumenColors.TextPrimary)
                }
                Text(
                    presentation.source,
                    style = MaterialTheme.typography.titleMedium,
                    color = LumenColors.TextPrimary,
                    maxLines = 1,
                    modifier = Modifier.weight(1f),
                )
                Spacer(Modifier.width(4.dp))
                Button(
                    onClick = onStop,
                    shape = RoundedCornerShape(12.dp),
                    colors = ButtonDefaults.buttonColors(containerColor = LumenColors.Accent, contentColor = LumenColors.OnAccent),
                    modifier = Modifier.height(40.dp),
                ) {
                    Text("Stop", style = MaterialTheme.typography.labelLarge)
                }
            }
        }
    }
}

/** The WebRTC renderer, connected to the PC's frames for as long as it is on screen. */
@Composable
private fun PcScreen(presentation: Presentation, modifier: Modifier = Modifier) {
    val sink = presentation.sink
    val eglContext = presentation.eglContext
    var renderer by remember { mutableStateOf<SurfaceViewRenderer?>(null) }
    AndroidView(
        modifier = modifier,
        factory = { context ->
            val view = SurfaceViewRenderer(context).apply {
                init(eglContext, null)
                setScalingType(RendererCommon.ScalingType.SCALE_ASPECT_FIT)
                setEnableHardwareScaler(false)
            }
            renderer = view
            // Sized to fit inside the screen with the PC's shape. At the screen's full size the renderer would
            // crop the picture to the screen's shape instead.
            FrameLayout(context).apply {
                addView(
                    view,
                    FrameLayout.LayoutParams(
                        ViewGroup.LayoutParams.WRAP_CONTENT,
                        ViewGroup.LayoutParams.WRAP_CONTENT,
                        Gravity.CENTER,
                    ),
                )
            }
        },
    )
    // Declared first so it is disposed last: frames stop flowing before the renderer is released.
    DisposableEffect(Unit) {
        onDispose { renderer?.release() }
    }
    DisposableEffect(sink, renderer) {
        val view = renderer
        if (view != null) sink.target = view
        onDispose {
            if (sink.target === view) sink.target = null
        }
    }
}
