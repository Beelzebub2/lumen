package dev.lumen.screencast.ui

import android.os.SystemClock
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.AnimatedVisibilityScope
import androidx.compose.animation.EnterTransition
import androidx.compose.animation.ExitTransition
import androidx.compose.animation.SizeTransform
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.animation.expandVertically
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.shrinkVertically
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutVertically
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsBottomHeight
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicText
import androidx.compose.foundation.text.TextAutoSize
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Info
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.Share
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.ripple
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.State
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.LineBreak
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.lumen.screencast.control.ControlState
import dev.lumen.screencast.rtc.Presentation
import dev.lumen.screencast.server.SavedPcs
import dev.lumen.screencast.share.BitrateOption
import dev.lumen.screencast.share.DeviceLimits
import dev.lumen.screencast.share.QualityPreset
import dev.lumen.screencast.share.ResolutionOption
import dev.lumen.screencast.share.SendSample
import dev.lumen.screencast.share.ShareStatus
import dev.lumen.screencast.share.StreamMeter
import dev.lumen.screencast.share.StreamSettings
import dev.lumen.screencast.ui.theme.FigureStyle
import dev.lumen.screencast.ui.theme.LumenColors
import dev.lumen.screencast.update.Release
import dev.lumen.screencast.update.UpdateState
import kotlinx.coroutines.delay
import java.util.Locale
import kotlin.math.max
import kotlin.math.roundToInt

/** Fast start, long soft landing: for things arriving on screen. */
private val Emphasized = CubicBezierEasing(0.05f, 0.7f, 0.1f, 1f)

/** For things leaving. */
private val Standard = CubicBezierEasing(0.2f, 0f, 0f, 1f)

internal val BalancedLines = LineBreak(
    strategy = LineBreak.Strategy.Balanced,
    strictness = LineBreak.Strictness.Normal,
    wordBreak = LineBreak.WordBreak.Default,
)

/** Room the bottom action bar takes over the scrolling content (top fade + button + bottom margin). */
private val ActionBarHeight = 112.dp

@Composable
fun HomeScreen(
    status: ShareStatus,
    settings: StreamSettings,
    limits: DeviceLimits,
    meter: StreamMeter,
    pin: String,
    error: String?,
    /** LAN addresses, or null while they are still being looked up. */
    addresses: List<String>?,
    onStart: () -> Unit,
    onStop: () -> Unit,
    onSettingsChange: (StreamSettings) -> Unit,
    onRegeneratePin: () -> Unit,
    onCopy: (String) -> Unit,
    onShare: (url: String, pin: String) -> Unit,
    onDismissError: () -> Unit,
    /** Whether the phone's own sound goes out with the picture. */
    sound: Boolean,
    onSoundChange: (Boolean) -> Unit,
    /** The PC screen a viewer is sending to this phone, or null. */
    presentation: Presentation?,
    onViewPresentation: () -> Unit,
    /** PCs that connect without the PIN. */
    savedPcs: List<SavedPcs.Pc>,
    onForgetPc: (String) -> Unit,
    /** A newer Lumen on GitHub, if any. */
    update: UpdateState,
    onUpdate: (Release) -> Unit,
    /** Whether PCs may control the phone, and the ways to set that up. */
    control: ControlState,
    controlAllowed: Boolean,
    onControlAllowedChange: (Boolean) -> Unit,
    onSetUpControl: () -> Unit,
    onOpenAppInfo: () -> Unit,
) {
    val scroll = rememberScrollState()
    // The banner keeps its last message while it collapses.
    val lastError = remember { arrayOf("") }
    if (error != null) lastError[0] = error
    // Likewise the saved PCs keep their last rows while the section closes.
    val lastSavedPcs = remember { arrayOf(savedPcs) }
    if (savedPcs.isNotEmpty()) lastSavedPcs[0] = savedPcs
    val lastUpdate = remember { arrayOf<UpdateState>(UpdateState.None) }
    if (update != UpdateState.None) lastUpdate[0] = update

    Box(
        Modifier
            .fillMaxSize()
            .background(LumenColors.Background)
    ) {
        Column(
            modifier = Modifier
                .fillMaxSize()
                // The scroll area starts below the status bar, so content never runs under the clock.
                .windowInsetsPadding(WindowInsets.statusBars)
                .fadeTopEdge(scroll, 24.dp)
                .verticalScroll(scroll)
                .windowInsetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Horizontal))
                .padding(horizontal = 24.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            Column(
                Modifier
                    .widthIn(max = 560.dp)
                    .fillMaxWidth()
            ) {
                Spacer(Modifier.height(14.dp))
                Header(status, addresses)
                Spacer(Modifier.height(44.dp))
                Headline(status)
                Spacer(Modifier.height(10.dp))
                Subline(status)
                AnimatedVisibility(
                    visible = error != null,
                    enter = fadeIn(tween(220)) + expandVertically(tween(320, easing = Emphasized)),
                    exit = fadeOut(tween(150)) + shrinkVertically(tween(260, easing = Standard)),
                ) {
                    ErrorBanner(lastError[0], onDismissError, Modifier.padding(top = 20.dp))
                }
                AnimatedVisibility(
                    visible = update != UpdateState.None,
                    enter = fadeIn(tween(260)) + expandVertically(spring(dampingRatio = 0.9f, stiffness = 420f)),
                    exit = fadeOut(tween(160)) + shrinkVertically(tween(260, easing = Standard)),
                ) {
                    UpdateCard(lastUpdate[0], live = status != ShareStatus.Idle, onUpdate, Modifier.padding(top = 20.dp))
                }
                Spacer(Modifier.height(36.dp))
                AnimatedContent(
                    targetState = status,
                    contentKey = { it is ShareStatus.Live },
                    transitionSpec = {
                        // The sections stagger in on their own (see Staggered); the old ones just fade.
                        EnterTransition.None togetherWith fadeOut(tween(160)) using
                            SizeTransform(clip = false) { _, _ -> spring(dampingRatio = 0.9f, stiffness = 380f) }
                    },
                    label = "sections",
                ) { shown ->
                    if (shown is ShareStatus.Live) {
                        LiveSections(shown, addresses, meter, presentation, onViewPresentation, onCopy, onShare)
                    } else {
                        SetupSections(pin, addresses, canRegenerate = shown == ShareStatus.Idle, onRegeneratePin)
                    }
                }
                AnimatedVisibility(
                    visible = savedPcs.isNotEmpty(),
                    enter = fadeIn(tween(260)) + expandVertically(spring(dampingRatio = 0.9f, stiffness = 420f)),
                    exit = fadeOut(tween(160)) + shrinkVertically(tween(260, easing = Standard)),
                ) {
                    SavedPcsSection(if (savedPcs.isEmpty()) lastSavedPcs[0] else savedPcs, onForgetPc)
                }
                SoundSection(sound, enabled = status == ShareStatus.Idle, onSoundChange)
                ControlSection(control, controlAllowed, onControlAllowedChange, onSetUpControl, onOpenAppInfo)
                QualitySection(settings, limits, enabled = status == ShareStatus.Idle, onSettingsChange)
                Footer()
                Spacer(Modifier.windowInsetsBottomHeight(WindowInsets.navigationBars))
                Spacer(Modifier.height(ActionBarHeight))
            }
        }
        ActionBar(status, onStart, onStop, Modifier.align(Alignment.BottomCenter))
    }
}

// ---------------------------------------------------------------- Top

@Composable
private fun Header(status: ShareStatus, addresses: List<String>?) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 40.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            "Lumen",
            style = MaterialTheme.typography.titleMedium,
            modifier = Modifier.weight(1f),
        )
        val (dot, label) = when (status) {
            is ShareStatus.Live -> LumenColors.Live to rememberElapsed(status.startedAt)
            ShareStatus.Starting -> LumenColors.Accent to "Starting"
            ShareStatus.Idle -> when {
                addresses == null -> LumenColors.TextMuted to "Checking Wi-Fi"
                addresses.isEmpty() -> LumenColors.Accent to "No Wi-Fi"
                else -> LumenColors.Ready to "On Wi-Fi"
            }
        }
        StatusDot(dot, pulsing = status is ShareStatus.Live)
        Spacer(Modifier.width(6.dp))
        RollingText(
            text = label,
            style = FigureStyle.copy(fontSize = 14.sp),
            color = LumenColors.TextSecondary,
            description = if (status is ShareStatus.Live) "Live for $label" else label,
        )
    }
}

/** A small status light. Only the live one breathes, so an idle screen runs no animation. */
@Composable
private fun StatusDot(color: Color, pulsing: Boolean) {
    val shown by animateColorAsState(color, tween(400), label = "dotColor")
    val pulse: State<Float>? = if (pulsing) {
        rememberInfiniteTransition(label = "dotPulse").animateFloat(
            initialValue = 0f,
            targetValue = 1f,
            animationSpec = infiniteRepeatable(tween(1600, easing = LinearEasing)),
            label = "pulse",
        )
    } else {
        null
    }
    Canvas(Modifier.size(16.dp)) {
        val radius = 3.5.dp.toPx()
        pulse?.let {
            val p = it.value
            drawCircle(shown, radius = radius * (1f + 1.5f * p), alpha = (1f - p) * 0.45f)
        }
        drawCircle(shown, radius = radius)
    }
}

/** "Off air" / "On air", rolled letter by letter like a departure board when it changes. */
@Composable
private fun Headline(status: ShareStatus) {
    val text = when (status) {
        ShareStatus.Idle -> "Off air"
        ShareStatus.Starting -> "Starting"
        is ShareStatus.Live -> "On air"
    }
    RollingText(
        text = text,
        style = MaterialTheme.typography.displayMedium,
        color = LumenColors.TextPrimary,
        staggerMillis = 30,
        isHeading = true,
    )
}

@Composable
private fun Subline(status: ShareStatus) {
    val text = when (status) {
        ShareStatus.Idle -> "Send this screen to your PC over Wi-⁠Fi. Watch it in any browser or in the Lumen desktop app."
        ShareStatus.Starting -> "Setting up the encoder and the local server."
        is ShareStatus.Live -> when (status.viewers) {
            0 -> "Waiting for your PC. Open the link below in its browser, or use the Lumen desktop app."
            1 -> "Your PC is watching."
            else -> "${status.viewers} viewers are watching."
        }
    }
    AnimatedContent(
        targetState = text,
        transitionSpec = {
            (fadeIn(tween(260, delayMillis = 80)) + slideInVertically(tween(380, delayMillis = 60, easing = Emphasized)) { it / 3 }) togetherWith
                fadeOut(tween(140)) using SizeTransform(clip = false)
        },
        label = "subline",
    ) { shown ->
        Text(
            shown,
            style = MaterialTheme.typography.bodyLarge.copy(lineBreak = BalancedLines),
            color = LumenColors.TextSecondary,
            modifier = Modifier
                .widthIn(max = 380.dp)
                .semantics { liveRegion = LiveRegionMode.Polite },
        )
    }
}

@Composable
private fun ErrorBanner(message: String, onDismiss: () -> Unit, modifier: Modifier = Modifier) {
    Row(
        modifier = modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(14.dp))
            .background(MaterialTheme.colorScheme.errorContainer)
            .padding(start = 14.dp, top = 4.dp, bottom = 4.dp, end = 4.dp)
            .semantics { liveRegion = LiveRegionMode.Polite },
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(Icons.Rounded.Warning, contentDescription = null, tint = MaterialTheme.colorScheme.error, modifier = Modifier.size(18.dp))
        Spacer(Modifier.width(10.dp))
        Text(
            message,
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onErrorContainer,
            modifier = Modifier.weight(1f),
        )
        IconButton(onClick = onDismiss) {
            Icon(Icons.Rounded.Close, contentDescription = "Dismiss", tint = MaterialTheme.colorScheme.onErrorContainer)
        }
    }
}

// ---------------------------------------------------------------- Sections

/** A ruled section: hairline, quiet title, content. */
@Composable
internal fun Section(
    title: String,
    modifier: Modifier = Modifier,
    trailing: (@Composable () -> Unit)? = null,
    content: @Composable ColumnScope.() -> Unit,
) {
    Column(
        modifier
            .fillMaxWidth()
            .padding(bottom = 30.dp)
    ) {
        HorizontalDivider(color = LumenColors.Hairline)
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = 48.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                title,
                style = MaterialTheme.typography.labelLarge,
                color = LumenColors.TextMuted,
                modifier = Modifier
                    .weight(1f)
                    .semantics { heading() },
            )
            trailing?.invoke()
        }
        Spacer(Modifier.height(4.dp))
        content()
    }
}

/** Slides a section in a beat after the one above it when the screen switches between idle and live. */
@Composable
private fun AnimatedVisibilityScope.Staggered(order: Int, content: @Composable () -> Unit) {
    val delay = 70 + order * 80
    Box(
        Modifier.animateEnterExit(
            enter = fadeIn(tween(300, delayMillis = delay)) +
                slideInVertically(tween(520, delayMillis = delay, easing = Emphasized)) { it / 4 },
            exit = ExitTransition.None,
        )
    ) {
        content()
    }
}

@Composable
private fun AnimatedVisibilityScope.SetupSections(
    pin: String,
    addresses: List<String>?,
    canRegenerate: Boolean,
    onRegeneratePin: () -> Unit,
) {
    Column {
        Staggered(0) {
            Section("How it works") {
                Step(1, "Join the same Wi-⁠Fi on this phone and your PC.")
                Step(2, "Tap Go live and allow screen capture.")
                Step(3, "Open the link that appears here in a browser on your PC, then type the PIN.")
                if (addresses != null && addresses.isEmpty()) {
                    Spacer(Modifier.height(10.dp))
                    NoNetworkNotice()
                }
            }
        }
        Staggered(1) {
            Section(
                "PIN",
                trailing = {
                    TextButton(onClick = onRegeneratePin, enabled = canRegenerate) {
                        Icon(Icons.Rounded.Refresh, contentDescription = null, modifier = Modifier.size(18.dp))
                        Spacer(Modifier.width(6.dp))
                        Text("New PIN", style = MaterialTheme.typography.labelLarge)
                    }
                },
            ) {
                PinDigits(pin)
                Spacer(Modifier.height(6.dp))
                Text(
                    "A browser asks for it once. A new PIN makes browsers ask again, except saved PCs.",
                    style = MaterialTheme.typography.bodySmall.copy(lineBreak = BalancedLines),
                    color = LumenColors.TextMuted,
                )
            }
        }
    }
}

@Composable
private fun Step(number: Int, text: String) {
    Row(Modifier.padding(vertical = 6.dp)) {
        Text(
            "$number",
            style = FigureStyle.copy(fontSize = 15.sp, lineHeight = 21.sp),
            color = LumenColors.Accent,
            modifier = Modifier.width(26.dp),
        )
        Text(
            text,
            style = MaterialTheme.typography.bodyMedium.copy(lineBreak = BalancedLines),
            color = LumenColors.TextSecondary,
            modifier = Modifier.weight(1f),
        )
    }
}

@Composable
private fun NoNetworkNotice() {
    Row(verticalAlignment = Alignment.Top) {
        Icon(
            Icons.Rounded.Warning,
            contentDescription = null,
            tint = LumenColors.Accent,
            modifier = Modifier
                .padding(top = 2.dp)
                .size(18.dp),
        )
        Spacer(Modifier.width(10.dp))
        Text(
            "No Wi-⁠Fi connection. Join the same Wi-⁠Fi as your PC, or turn on your hotspot and connect the PC to it.",
            style = MaterialTheme.typography.bodyMedium,
            color = LumenColors.OnAccentContainer,
        )
    }
}

/** The PIN in large figures, 3 + 3. A new PIN rolls in digit by digit. */
@Composable
private fun PinDigits(pin: String) {
    val grouped = if (pin.length == 6) pin.substring(0, 3) + " " + pin.substring(3) else pin
    RollingText(
        text = grouped,
        style = FigureStyle.copy(fontSize = 44.sp, lineHeight = 52.sp, fontWeight = FontWeight.SemiBold, letterSpacing = 3.sp),
        color = LumenColors.TextPrimary,
        staggerMillis = 40,
        description = "PIN " + pin.toCharArray().joinToString(" "),
    )
}

@Composable
private fun AnimatedVisibilityScope.LiveSections(
    status: ShareStatus.Live,
    addresses: List<String>?,
    meter: StreamMeter,
    presentation: Presentation?,
    onViewPresentation: () -> Unit,
    onCopy: (String) -> Unit,
    onShare: (String, String) -> Unit,
) {
    // The card keeps the last name while it collapses.
    val lastSource = remember { arrayOf("Your PC") }
    presentation?.let { lastSource[0] = it.source }
    Column {
        AnimatedVisibility(
            visible = presentation != null,
            enter = fadeIn(tween(260)) + expandVertically(spring(dampingRatio = 0.9f, stiffness = 420f)),
            exit = fadeOut(tween(160)) + shrinkVertically(tween(240, easing = Standard)),
        ) {
            PresentationCard(lastSource[0], onViewPresentation)
        }
        Staggered(0) {
            Section("Open on your PC") { LinkBlock(status, addresses, onCopy, onShare) }
        }
        Staggered(1) {
            Section("PIN") { PinDigits(status.pin) }
        }
        Staggered(2) {
            Section(
                "Sending",
                trailing = {
                    Text(
                        "Target ${status.fps} fps",
                        style = FigureStyle.copy(fontSize = 13.sp),
                        color = LumenColors.TextMuted,
                    )
                },
            ) {
                Meter(status, meter)
            }
        }
    }
}

@Composable
private fun LinkBlock(
    status: ShareStatus.Live,
    addresses: List<String>?,
    onCopy: (String) -> Unit,
    onShare: (String, String) -> Unit,
) {
    val primary = addresses?.firstOrNull()
    if (primary == null) {
        if (addresses == null) {
            Text("Looking up this phone's address…", style = MaterialTheme.typography.bodyMedium, color = LumenColors.TextSecondary)
        } else {
            NoNetworkNotice()
        }
        return
    }
    val url = "http://$primary:${status.port}"
    val haptics = LocalHapticFeedback.current
    var copied by remember { mutableStateOf(false) }
    LaunchedEffect(copied) {
        if (copied) {
            delay(1_800)
            copied = false
        }
    }
    val copy = {
        onCopy(url)
        copied = true
        haptics.performHapticFeedback(HapticFeedbackType.Confirm)
    }

    UrlText(host = primary, port = status.port, onClick = copy)
    Spacer(Modifier.height(12.dp))
    Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
        Button(
            onClick = copy,
            shape = RoundedCornerShape(14.dp),
            colors = ButtonDefaults.buttonColors(containerColor = LumenColors.Accent, contentColor = LumenColors.OnAccent),
            contentPadding = PaddingValues(horizontal = 16.dp),
            modifier = Modifier
                .weight(1f)
                .height(48.dp),
        ) {
            AnimatedContent(
                targetState = copied,
                transitionSpec = {
                    (slideInVertically(tween(320, easing = Emphasized)) { it } + fadeIn(tween(180))) togetherWith
                        (slideOutVertically(tween(220, easing = Standard)) { -it } + fadeOut(tween(120))) using
                        SizeTransform(clip = false)
                },
                label = "copied",
            ) { done ->
                if (done) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Icon(Icons.Rounded.Check, contentDescription = null, modifier = Modifier.size(18.dp))
                        Spacer(Modifier.width(6.dp))
                        Text("Copied", style = MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.SemiBold))
                    }
                } else {
                    Text("Copy link", style = MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.SemiBold))
                }
            }
        }
        OutlinedButton(
            onClick = { onShare(url, status.pin) },
            shape = RoundedCornerShape(14.dp),
            border = BorderStroke(1.dp, LumenColors.Hairline),
            colors = ButtonDefaults.outlinedButtonColors(contentColor = LumenColors.TextPrimary),
            contentPadding = PaddingValues(horizontal = 16.dp),
            modifier = Modifier
                .weight(1f)
                .height(48.dp),
        ) {
            Icon(Icons.Rounded.Share, contentDescription = null, modifier = Modifier.size(18.dp))
            Spacer(Modifier.width(8.dp))
            Text("Send to PC", style = MaterialTheme.typography.labelLarge)
        }
    }
    val others = addresses.drop(1)
    if (others.isNotEmpty()) {
        Spacer(Modifier.height(10.dp))
        Text(
            "Also reachable at " + others.joinToString { "$it:${status.port}" },
            style = MaterialTheme.typography.bodySmall,
            color = LumenColors.TextMuted,
        )
    }
}

/** The viewer link in large figures: scheme dimmed, host bright, port in the accent. Tapping copies it. */
@Composable
private fun UrlText(host: String, port: Int, onClick: () -> Unit) {
    val text = buildAnnotatedString {
        withStyle(SpanStyle(color = LumenColors.TextMuted)) { append("http://") }
        withStyle(SpanStyle(color = LumenColors.TextPrimary)) { append(host) }
        withStyle(SpanStyle(color = LumenColors.Accent)) { append(":$port") }
    }
    Box(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(14.dp))
            .background(LumenColors.Surface)
            .clickable(onClickLabel = "Copy link", onClick = onClick)
            .padding(horizontal = 16.dp, vertical = 16.dp),
    ) {
        BasicText(
            text = text,
            style = FigureStyle,
            maxLines = 1,
            softWrap = false,
            autoSize = TextAutoSize.StepBased(minFontSize = 12.sp, maxFontSize = 24.sp, stepSize = 0.5.sp),
        )
    }
}

// ---------------------------------------------------------------- Meter

/** What is really going out: frame rate and bitrate as WebRTC measured them, plus the last minute as a graph. */
@Composable
private fun Meter(status: ShareStatus.Live, meter: StreamMeter) {
    val sample = meter.current
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.Bottom) {
        Readout(
            value = sample?.fps?.roundToInt()?.toString() ?: "–",
            unit = "fps",
            level = sample?.fps?.toFloat() ?: 0f,
            modifier = Modifier.weight(1f),
        )
        Readout(
            value = sample?.bitrateBps?.let(::formatMbps) ?: "–",
            unit = "Mbps",
            level = sample?.bitrateBps?.toFloat() ?: 0f,
            modifier = Modifier.weight(1f),
        )
    }
    Spacer(Modifier.height(14.dp))
    FpsGraph(
        history = meter.fpsHistory,
        readings = meter.readings,
        target = status.fps,
        modifier = Modifier
            .fillMaxWidth()
            .height(64.dp),
    )
    Spacer(Modifier.height(12.dp))
    val size = sample?.takeIf { it.width > 0 }?.let { "${it.width} × ${it.height}" } ?: status.size.toString()
    Text(
        if (status.sound) "$size · ${status.codecLabel} · sound" else "$size · ${status.codecLabel}",
        style = FigureStyle.copy(fontSize = 13.sp, fontWeight = FontWeight.Normal),
        color = LumenColors.TextMuted,
    )
    val note = meterNote(status, sample)
    AnimatedVisibility(
        visible = note != null,
        enter = fadeIn(tween(220)) + expandVertically(tween(300, easing = Emphasized)),
        exit = fadeOut(tween(140)) + shrinkVertically(tween(220, easing = Standard)),
    ) {
        val (text, warn) = note ?: ("" to false)
        Text(
            text,
            style = MaterialTheme.typography.bodySmall.copy(lineBreak = BalancedLines),
            color = if (warn) LumenColors.Accent else LumenColors.TextSecondary,
            modifier = Modifier.padding(top = 8.dp),
        )
    }
}

private fun meterNote(status: ShareStatus.Live, sample: SendSample?): Pair<String, Boolean>? = when {
    sample == null -> if (status.viewers == 0) "Readings start when a browser connects." to false else null
    sample.limitation == "bandwidth" -> "The Wi-⁠Fi is limiting the bitrate." to true
    sample.limitation == "cpu" -> "The encoder is at its limit, so some frames are skipped." to true
    sample.fps < status.fps * 0.5 ->
        "Android sends a frame only when the screen changes, so a still screen reads low." to false
    else -> null
}

private fun formatMbps(bps: Long): String {
    val mbps = bps / 1_000_000.0
    return if (mbps < 10) String.format(Locale.ROOT, "%.1f", mbps) else mbps.roundToInt().toString()
}

@Composable
private fun Readout(value: String, unit: String, level: Float, modifier: Modifier = Modifier) {
    val rising = rememberRising(level)
    Row(modifier, verticalAlignment = Alignment.Bottom) {
        RollingText(
            text = value,
            style = FigureStyle.copy(fontSize = 40.sp, lineHeight = 44.sp, fontWeight = FontWeight.SemiBold, letterSpacing = (-1).sp),
            color = LumenColors.TextPrimary,
            upward = rising,
            staggerMillis = 0,
            description = "$value $unit",
        )
        Spacer(Modifier.width(6.dp))
        Text(
            unit,
            style = MaterialTheme.typography.bodyMedium,
            color = LumenColors.TextMuted,
            modifier = Modifier.padding(bottom = 6.dp),
        )
    }
}

/**
 * The last minute of frame rates against the target (dashed). Each new reading slides the line one step left
 * over the following second, so the graph moves continuously instead of jumping.
 */
@Composable
private fun FpsGraph(history: List<Float>, readings: Long, target: Int, modifier: Modifier = Modifier) {
    val glide = remember { Animatable(0f) }
    LaunchedEffect(readings) {
        glide.snapTo(1f)
        glide.animateTo(0f, tween(950, easing = LinearEasing))
    }
    Canvas(
        modifier
            .clipToBounds()
            .semantics { contentDescription = "Frame rate over the last minute" }
    ) {
        val step = size.width / (StreamMeter.HISTORY - 1)
        val ceiling = max(target.toFloat(), history.maxOrNull() ?: 0f) * 1.12f
        fun yOf(value: Float) = size.height - (value / ceiling).coerceIn(0f, 1f) * size.height

        val targetY = yOf(target.toFloat())
        val dash = 4.dp.toPx()
        drawLine(
            LumenColors.TextMuted.copy(alpha = 0.5f),
            Offset(0f, targetY),
            Offset(size.width, targetY),
            strokeWidth = 1.dp.toPx(),
            pathEffect = PathEffect.dashPathEffect(floatArrayOf(dash, dash)),
        )
        drawLine(LumenColors.Hairline, Offset(0f, size.height - 0.5f), Offset(size.width, size.height - 0.5f), strokeWidth = 1.dp.toPx())
        if (history.isEmpty()) return@Canvas

        val shift = glide.value * step
        val xs = FloatArray(history.size) { size.width - (history.size - 1 - it) * step + shift }
        val line = Path()
        history.forEachIndexed { i, value ->
            if (i == 0) line.moveTo(xs[i], yOf(value)) else line.lineTo(xs[i], yOf(value))
        }
        if (history.size > 1) {
            val area = Path().apply {
                addPath(line)
                lineTo(xs.last(), size.height)
                lineTo(xs.first(), size.height)
                close()
            }
            drawPath(area, Brush.verticalGradient(listOf(LumenColors.Accent.copy(alpha = 0.22f), Color.Transparent)))
            drawPath(line, LumenColors.Accent, style = Stroke(width = 1.75.dp.toPx(), cap = StrokeCap.Round, join = StrokeJoin.Round))
        }
        drawCircle(LumenColors.Accent, radius = 3.dp.toPx(), center = Offset(xs.last(), yOf(history.last())))
    }
}

// ---------------------------------------------------------------- Quality

@Composable
private fun QualitySection(
    settings: StreamSettings,
    limits: DeviceLimits,
    enabled: Boolean,
    onChange: (StreamSettings) -> Unit,
) {
    val preset = QualityPreset.matching(settings, limits)
    var expanded by rememberSaveable { mutableStateOf(preset == null) }
    val controlsAlpha by animateFloatAsState(if (enabled) 1f else 0.45f, tween(300), label = "qualityAlpha")
    Section(
        "Quality",
        trailing = {
            AnimatedVisibility(visible = !enabled, enter = fadeIn(), exit = fadeOut()) {
                Text("Locked while live", style = MaterialTheme.typography.bodySmall, color = LumenColors.TextMuted)
            }
        },
    ) {
        Segmented(
            options = QualityPreset.entries,
            selected = preset,
            label = { it.label },
            onSelect = { onChange(it.settings(limits)) },
            enabled = enabled,
            emphasized = true,
            modifier = Modifier.alpha(controlsAlpha),
        )
        Spacer(Modifier.height(14.dp))
        AnimatedContent(
            targetState = summary(settings) to presetHint(preset),
            transitionSpec = {
                (fadeIn(tween(220, delayMillis = 60)) + slideInVertically(tween(320, easing = Emphasized)) { it / 4 }) togetherWith
                    fadeOut(tween(120)) using SizeTransform(clip = false)
            },
            label = "qualitySummary",
        ) { (line, hint) ->
            Column {
                Text(line, style = FigureStyle.copy(fontSize = 16.sp), color = LumenColors.TextPrimary)
                Spacer(Modifier.height(2.dp))
                Text(hint, style = MaterialTheme.typography.bodySmall, color = LumenColors.TextMuted)
            }
        }
        Spacer(Modifier.height(8.dp))
        FineTuneToggle(expanded) { expanded = !expanded }
        AnimatedVisibility(
            visible = expanded,
            enter = expandVertically(spring(dampingRatio = 0.9f, stiffness = 420f), expandFrom = Alignment.Top) +
                fadeIn(tween(240, delayMillis = 60)),
            exit = shrinkVertically(tween(240, easing = Standard)) + fadeOut(tween(120)),
        ) {
            Column(
                verticalArrangement = Arrangement.spacedBy(18.dp),
                modifier = Modifier
                    .padding(top = 6.dp, bottom = 4.dp)
                    .alpha(controlsAlpha),
            ) {
                LabeledSegmented(
                    title = "Resolution",
                    options = ResolutionOption.entries,
                    selected = settings.resolution,
                    label = { it.label },
                    onSelect = { onChange(settings.copy(resolution = it)) },
                    enabled = enabled,
                )
                LabeledSegmented(
                    title = "Frame rate",
                    options = limits.frameRates,
                    selected = settings.frameRate,
                    label = { "${it.fps}" },
                    onSelect = { onChange(settings.copy(frameRate = it)) },
                    enabled = enabled,
                )
                LabeledSegmented(
                    title = "Max bitrate, Mbps",
                    options = BitrateOption.entries,
                    selected = settings.bitrate,
                    label = { it.label },
                    onSelect = { onChange(settings.copy(bitrate = it)) },
                    enabled = enabled,
                )
                rateLimitNote(limits)?.let { Note(it) }
            }
        }
        qualityNotes(settings).forEach {
            Spacer(Modifier.height(10.dp))
            Note(it)
        }
    }
}

private fun summary(settings: StreamSettings): String =
    "${settings.resolution.label} · ${settings.frameRate.fps} fps · ${settings.bitrate.mbps} Mbps"

private fun presetHint(preset: QualityPreset?): String = when (preset) {
    QualityPreset.MAXIMUM -> "Sharpest and smoothest. Best on 5 GHz Wi-⁠Fi."
    QualityPreset.HIGH -> "Full HD. Works on most Wi-⁠Fi."
    QualityPreset.BALANCED -> "Light on the network, for busy or distant Wi-⁠Fi."
    null -> "Your own settings."
}

private fun rateLimitNote(limits: DeviceLimits): String? {
    if (limits.maxFps >= 120) return null
    val reason = if (limits.displayMaxHz <= limits.encoderMaxFps) {
        "its screen refreshes at ${limits.displayMaxHz} Hz"
    } else {
        "its video encoder tops out at ${limits.encoderMaxFps} fps"
    }
    return "This phone streams up to ${limits.maxFps} fps: $reason."
}

private fun qualityNotes(settings: StreamSettings): List<String> = buildList {
    val fps = settings.frameRate.fps
    if (fps > 60) {
        add("$fps fps needs this screen running at $fps Hz. Check the refresh rate in Display settings.")
    }
    if (settings.resolution == ResolutionOption.NATIVE && settings.bitrate.mbps >= 50) {
        add("Native resolution at ${settings.bitrate.mbps} Mbps needs a strong 5 GHz or Wi-⁠Fi 6 connection.")
    }
}

@Composable
private fun Note(text: String) {
    Row(verticalAlignment = Alignment.Top) {
        Icon(
            Icons.Rounded.Info,
            contentDescription = null,
            tint = LumenColors.TextMuted,
            modifier = Modifier
                .padding(top = 1.dp)
                .size(16.dp),
        )
        Spacer(Modifier.width(8.dp))
        Text(
            text,
            style = MaterialTheme.typography.bodySmall.copy(lineBreak = BalancedLines),
            color = LumenColors.TextSecondary,
        )
    }
}

@Composable
private fun FineTuneToggle(expanded: Boolean, onToggle: () -> Unit) {
    val rotation by animateFloatAsState(
        targetValue = if (expanded) 180f else 0f,
        animationSpec = spring(dampingRatio = 0.7f, stiffness = Spring.StiffnessMediumLow),
        label = "chevron",
    )
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 48.dp)
            .clip(RoundedCornerShape(12.dp))
            .clickable(role = Role.Button, onClickLabel = if (expanded) "Hide" else "Show", onClick = onToggle)
            .semantics { stateDescription = if (expanded) "Expanded" else "Collapsed" },
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text("Fine-tune", style = MaterialTheme.typography.labelLarge, color = LumenColors.TextPrimary, modifier = Modifier.weight(1f))
        Icon(
            Icons.Rounded.KeyboardArrowDown,
            contentDescription = null,
            tint = LumenColors.TextSecondary,
            modifier = Modifier.rotate(rotation),
        )
    }
}

@Composable
private fun <T> LabeledSegmented(
    title: String,
    options: List<T>,
    selected: T,
    label: (T) -> String,
    onSelect: (T) -> Unit,
    enabled: Boolean,
) {
    Column {
        Text(title, style = MaterialTheme.typography.bodySmall, color = LumenColors.TextSecondary)
        Spacer(Modifier.height(8.dp))
        Segmented(options, selected, label, onSelect, enabled, emphasized = false)
    }
}

/**
 * A segmented control whose thumb slides between options on a spring. With nothing selected (custom quality)
 * the thumb fades out instead of pointing at a wrong option.
 */
@Composable
private fun <T> Segmented(
    options: List<T>,
    selected: T?,
    label: (T) -> String,
    onSelect: (T) -> Unit,
    enabled: Boolean,
    emphasized: Boolean,
    modifier: Modifier = Modifier,
) {
    val haptics = LocalHapticFeedback.current
    val index = options.indexOf(selected)
    val outer = RoundedCornerShape(14.dp)
    val inner = RoundedCornerShape(10.dp)
    BoxWithConstraints(
        modifier
            .fillMaxWidth()
            .height(if (emphasized) 48.dp else 42.dp)
            .clip(outer)
            .background(LumenColors.SurfaceRaised)
            .padding(4.dp)
    ) {
        val segment: Dp = maxWidth / options.size
        val thumbX by animateDpAsState(
            targetValue = segment * index.coerceAtLeast(0),
            animationSpec = spring(dampingRatio = 0.78f, stiffness = 520f),
            label = "thumb",
        )
        val thumbAlpha by animateFloatAsState(if (index >= 0) 1f else 0f, tween(200), label = "thumbAlpha")
        Box(
            Modifier
                .offset { IntOffset(thumbX.roundToPx(), 0) }
                .width(segment)
                .fillMaxHeight()
                .graphicsLayer { alpha = thumbAlpha }
                .clip(inner)
                .background(if (emphasized) LumenColors.Accent else LumenColors.SurfaceHigh)
        )
        Row(
            Modifier
                .fillMaxSize()
                .selectableGroup()
        ) {
            options.forEachIndexed { i, option ->
                val isSelected = i == index
                val textColor by animateColorAsState(
                    targetValue = when {
                        isSelected && emphasized -> LumenColors.OnAccent
                        isSelected -> LumenColors.TextPrimary
                        else -> LumenColors.TextSecondary
                    },
                    animationSpec = tween(220),
                    label = "segmentText",
                )
                Box(
                    modifier = Modifier
                        .weight(1f)
                        .fillMaxHeight()
                        .clip(inner)
                        .selectable(
                            selected = isSelected,
                            enabled = enabled,
                            role = Role.RadioButton,
                            onClick = {
                                if (!isSelected) {
                                    haptics.performHapticFeedback(HapticFeedbackType.SegmentTick)
                                    onSelect(option)
                                }
                            },
                        ),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        label(option),
                        style = MaterialTheme.typography.labelLarge.copy(
                            fontWeight = if (emphasized) FontWeight.SemiBold else FontWeight.Medium,
                            fontFeatureSettings = "tnum",
                        ),
                        color = textColor,
                        maxLines = 1,
                    )
                }
            }
        }
    }
}

/** A PC is sending its screen to this phone. */
@Composable
private fun PresentationCard(source: String, onView: () -> Unit) {
    Row(
        modifier = Modifier
            .padding(bottom = 30.dp)
            .fillMaxWidth()
            .clip(RoundedCornerShape(18.dp))
            .background(LumenColors.Surface)
            .border(1.dp, LumenColors.Accent.copy(alpha = 0.45f), RoundedCornerShape(18.dp))
            .padding(start = 18.dp, end = 12.dp, top = 14.dp, bottom = 14.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f)) {
            Text(
                "$source is showing its screen",
                style = MaterialTheme.typography.titleSmall,
                color = LumenColors.TextPrimary,
            )
            Spacer(Modifier.height(2.dp))
            Text(
                "Watch it full screen on this phone.",
                style = MaterialTheme.typography.bodySmall,
                color = LumenColors.TextSecondary,
            )
        }
        Spacer(Modifier.width(12.dp))
        Button(
            onClick = onView,
            shape = RoundedCornerShape(12.dp),
            colors = ButtonDefaults.buttonColors(containerColor = LumenColors.Accent, contentColor = LumenColors.OnAccent),
            modifier = Modifier.height(44.dp),
        ) {
            Text("View", style = MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.SemiBold))
        }
    }
}

/** The phone's own sound: on or off. Fixed while live, like the quality. */
@Composable
private fun SoundSection(sound: Boolean, enabled: Boolean, onChange: (Boolean) -> Unit) {
    val haptics = LocalHapticFeedback.current
    val alpha by animateFloatAsState(if (enabled) 1f else 0.45f, tween(300), label = "soundAlpha")
    Section(
        "Sound",
        trailing = {
            AnimatedVisibility(visible = !enabled, enter = fadeIn(), exit = fadeOut()) {
                Text("Locked while live", style = MaterialTheme.typography.bodySmall, color = LumenColors.TextMuted)
            }
        },
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .alpha(alpha)
                .clip(RoundedCornerShape(12.dp))
                .selectable(
                    selected = sound,
                    enabled = enabled,
                    role = Role.Switch,
                    onClick = {
                        haptics.performHapticFeedback(if (sound) HapticFeedbackType.ToggleOff else HapticFeedbackType.ToggleOn)
                        onChange(!sound)
                    },
                )
                .padding(vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Column(Modifier.weight(1f)) {
                Text("Send phone sound", style = MaterialTheme.typography.bodyLarge, color = LumenColors.TextPrimary)
                Spacer(Modifier.height(2.dp))
                Text(
                    "Music, videos and games play on your PC. Calls and the microphone are never sent.",
                    style = MaterialTheme.typography.bodySmall.copy(lineBreak = BalancedLines),
                    color = LumenColors.TextSecondary,
                )
            }
            Spacer(Modifier.width(16.dp))
            Switch(checked = sound, onCheckedChange = null, enabled = enabled, colors = lumenSwitchColors())
        }
    }
}

/** Lumen's switch: accent when on, quiet when off, unchanged when locked (the row dims instead). */
@Composable
internal fun lumenSwitchColors() = SwitchDefaults.colors(
    checkedThumbColor = LumenColors.OnAccent,
    checkedTrackColor = LumenColors.Accent,
    checkedBorderColor = LumenColors.Accent,
    uncheckedThumbColor = LumenColors.TextSecondary,
    uncheckedTrackColor = LumenColors.SurfaceRaised,
    uncheckedBorderColor = LumenColors.Hairline,
    disabledCheckedTrackColor = LumenColors.Accent,
    disabledCheckedThumbColor = LumenColors.OnAccent,
    disabledUncheckedTrackColor = LumenColors.SurfaceRaised,
    disabledUncheckedThumbColor = LumenColors.TextSecondary,
)

@Composable
private fun Footer() {
    Text(
        "Encrypted with DTLS-⁠SRTP. The stream stays on your local network.",
        style = MaterialTheme.typography.bodySmall.copy(lineBreak = BalancedLines),
        color = LumenColors.TextMuted,
        modifier = Modifier.padding(top = 2.dp),
    )
}

// ---------------------------------------------------------------- Action bar

@Composable
private fun ActionBar(status: ShareStatus, onStart: () -> Unit, onStop: () -> Unit, modifier: Modifier = Modifier) {
    Box(
        modifier = modifier
            .fillMaxWidth()
            .background(
                Brush.verticalGradient(
                    0f to Color.Transparent,
                    0.4f to LumenColors.Background.copy(alpha = 0.94f),
                    1f to LumenColors.Background,
                )
            )
            .windowInsetsPadding(WindowInsets.navigationBars.union(WindowInsets.safeDrawing.only(WindowInsetsSides.Horizontal)))
            .padding(start = 24.dp, end = 24.dp, top = 32.dp, bottom = 16.dp),
        contentAlignment = Alignment.Center,
    ) {
        ShareButton(
            status = status,
            onStart = onStart,
            onStop = onStop,
            modifier = Modifier
                .widthIn(max = 560.dp)
                .fillMaxWidth(),
        )
    }
}

/**
 * The one main control. Idle it is an amber "Go live" with a record dot; live it turns dark and the dot morphs
 * into a red stop square. While starting, a band of light sweeps across it.
 */
@Composable
private fun ShareButton(status: ShareStatus, onStart: () -> Unit, onStop: () -> Unit, modifier: Modifier = Modifier) {
    val live = status is ShareStatus.Live
    val starting = status == ShareStatus.Starting
    val haptics = LocalHapticFeedback.current
    val interaction = remember { MutableInteractionSource() }
    val pressed by interaction.collectIsPressedAsState()
    val scale by animateFloatAsState(
        targetValue = if (pressed) 0.97f else 1f,
        animationSpec = spring(dampingRatio = 0.55f, stiffness = Spring.StiffnessMedium),
        label = "press",
    )
    val colorSpec = spring<Color>(stiffness = Spring.StiffnessLow)
    val container by animateColorAsState(if (live) LumenColors.SurfaceHigh else LumenColors.Accent, colorSpec, label = "container")
    val content by animateColorAsState(if (live) LumenColors.TextPrimary else LumenColors.OnAccent, colorSpec, label = "content")
    val glyphColor by animateColorAsState(if (live) LumenColors.Live else LumenColors.OnAccent, colorSpec, label = "glyph")
    val rim by animateColorAsState(if (live) LumenColors.Hairline else Color.Transparent, colorSpec, label = "rim")
    val glyphRound by animateFloatAsState(
        targetValue = if (live) 0.24f else 0.5f,
        animationSpec = spring(dampingRatio = 0.6f, stiffness = Spring.StiffnessMediumLow),
        label = "glyphShape",
    )
    val glyphSize by animateDpAsState(
        targetValue = if (live) 15.dp else 13.dp,
        animationSpec = spring(dampingRatio = 0.6f, stiffness = Spring.StiffnessMediumLow),
        label = "glyphSize",
    )
    val sheen: State<Float>? = if (starting) {
        rememberInfiniteTransition(label = "sheen").animateFloat(
            initialValue = -0.4f,
            targetValue = 1.4f,
            animationSpec = infiniteRepeatable(tween(1_100, easing = LinearEasing)),
            label = "sheenX",
        )
    } else {
        null
    }
    val label = when {
        live -> "Stop sharing"
        starting -> "Starting"
        else -> "Go live"
    }
    val shape = RoundedCornerShape(20.dp)

    Box(
        modifier = modifier
            .height(64.dp)
            .graphicsLayer {
                scaleX = scale
                scaleY = scale
            }
            .clip(shape)
            .drawBehind {
                drawRect(container)
                sheen?.let {
                    val band = size.width * 0.35f
                    val x = it.value * size.width
                    drawRect(
                        Brush.horizontalGradient(
                            listOf(Color.Transparent, Color.White.copy(alpha = 0.3f), Color.Transparent),
                            startX = x - band,
                            endX = x + band,
                        )
                    )
                }
            }
            .border(1.dp, rim, shape)
            .clickable(
                interactionSource = interaction,
                indication = ripple(color = content),
                enabled = !starting,
                role = Role.Button,
            ) {
                haptics.performHapticFeedback(if (live) HapticFeedbackType.ToggleOff else HapticFeedbackType.ToggleOn)
                if (live) onStop() else onStart()
            }
            .padding(horizontal = 24.dp),
        contentAlignment = Alignment.CenterStart,
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.size(20.dp), contentAlignment = Alignment.Center) {
                Box(
                    Modifier
                        .size(glyphSize)
                        .clip(RoundedCornerShape(percent = (glyphRound * 100).roundToInt()))
                        .background(glyphColor)
                )
            }
            Spacer(Modifier.width(14.dp))
            AnimatedContent(
                targetState = label,
                transitionSpec = {
                    (slideInVertically(tween(380, easing = Emphasized)) { it } + fadeIn(tween(200))) togetherWith
                        (slideOutVertically(tween(260, easing = Standard)) { -it } + fadeOut(tween(140))) using
                        SizeTransform(clip = true)
                },
                label = "shareLabel",
            ) { shown ->
                Text(shown, style = MaterialTheme.typography.titleMedium, color = content)
            }
        }
    }
}

// ---------------------------------------------------------------- Motion helpers

/** Marks a slot that no longer holds a character; it collapses to zero width. */
private const val EMPTY_SLOT = '\u0000'

/**
 * Text that rolls each changed character vertically, like a split-flap board or an odometer. Characters change
 * one after another ([staggerMillis] apart). When the text gets shorter, the extra slots roll away and collapse.
 */
@Composable
private fun RollingText(
    text: String,
    style: TextStyle,
    color: Color,
    modifier: Modifier = Modifier,
    upward: Boolean = true,
    staggerMillis: Int = 22,
    description: String = text,
    isHeading: Boolean = false,
) {
    // One slot per character position ever shown, so shorter text can animate its tail away.
    val slots = remember { intArrayOf(0) }
    slots[0] = max(slots[0], text.length)
    val padded = text.padEnd(slots[0], EMPTY_SLOT)
    Row(
        modifier.clearAndSetSemantics {
            contentDescription = description
            if (isHeading) heading()
        }
    ) {
        padded.forEachIndexed { index, char ->
            val delay = index * staggerMillis
            AnimatedContent(
                targetState = char,
                transitionSpec = {
                    val sign = if (upward) 1 else -1
                    (slideInVertically(tween(440, delayMillis = delay, easing = Emphasized)) { it * sign } +
                        fadeIn(tween(220, delayMillis = delay))) togetherWith
                        (slideOutVertically(tween(300, delayMillis = delay, easing = Standard)) { -it * sign } +
                            fadeOut(tween(160, delayMillis = delay))) using
                        SizeTransform(clip = true) { _, _ -> tween(440, delayMillis = delay, easing = Emphasized) }
                },
                label = "roll",
            ) { shown ->
                if (shown == EMPTY_SLOT) {
                    Spacer(Modifier.width(0.dp))
                } else {
                    Text(shown.toString(), style = style, color = color, maxLines = 1, softWrap = false)
                }
            }
        }
    }
}

/** True when [value] went up (or stayed) since the previous composition; numbers then roll upward. */
@Composable
private fun rememberRising(value: Float): Boolean {
    val previous = remember { floatArrayOf(value) }
    val rising = value >= previous[0]
    SideEffect { previous[0] = value }
    return rising
}

/** Time since [startedAt] (elapsedRealtime) as m:ss or h:mm:ss, ticking on the second. */
@Composable
private fun rememberElapsed(startedAt: Long): String {
    var now by remember(startedAt) { mutableLongStateOf(SystemClock.elapsedRealtime()) }
    LaunchedEffect(startedAt) {
        while (true) {
            now = SystemClock.elapsedRealtime()
            delay(1_000 - (now - startedAt).mod(1_000L))
        }
    }
    val total = ((now - startedAt) / 1_000).coerceAtLeast(0)
    val hours = total / 3_600
    val minutes = (total % 3_600) / 60
    val seconds = total % 60
    fun two(value: Long) = value.toString().padStart(2, '0')
    return if (hours > 0) "$hours:${two(minutes)}:${two(seconds)}" else "${two(minutes)}:${two(seconds)}"
}

/** Fades content out under the top edge once the page has scrolled. At rest nothing is faded. */
private fun Modifier.fadeTopEdge(scroll: ScrollState, height: Dp): Modifier = this
    .graphicsLayer { compositingStrategy = CompositingStrategy.Offscreen }
    .drawWithContent {
        drawContent()
        val edge = height.toPx()
        val strength = (scroll.value / edge).coerceIn(0f, 1f)
        if (strength > 0f) {
            drawRect(
                brush = Brush.verticalGradient(
                    0f to Color.Black.copy(alpha = 1f - strength),
                    1f to Color.Black,
                    startY = 0f,
                    endY = edge,
                ),
                blendMode = BlendMode.DstIn,
            )
        }
    }
