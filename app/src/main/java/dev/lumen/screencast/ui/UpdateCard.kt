package dev.lumen.screencast.ui

import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.spring
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.ProgressBarRangeInfo
import androidx.compose.ui.semantics.progressBarRangeInfo
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import dev.lumen.screencast.ui.theme.LumenColors
import dev.lumen.screencast.update.Release
import dev.lumen.screencast.update.UpdateState
import kotlin.math.roundToInt

/** A newer Lumen on GitHub: what it is, how far along the download is, and the button that installs it. */
@Composable
internal fun UpdateCard(state: UpdateState, live: Boolean, onUpdate: (Release) -> Unit, modifier: Modifier = Modifier) {
    val (release, title, detail) = when (state) {
        UpdateState.None -> return
        is UpdateState.Available -> Triple(
            state.release,
            "Lumen ${state.release.version} is out",
            if (live) "Stop sharing to update: Lumen closes while it installs." else "It downloads ${megabytes(state.release.apkSize)} MB, then Android asks you to install it.",
        )
        is UpdateState.Downloading -> Triple(
            state.release,
            "Downloading Lumen ${state.release.version}",
            "${(state.progress * 100).roundToInt()} % of ${megabytes(state.release.apkSize)} MB",
        )
        is UpdateState.Installing -> Triple(state.release, "Installing Lumen ${state.release.version}", "Confirm on the screen Android shows.")
        is UpdateState.Failed -> Triple(state.release, "Lumen ${state.release.version} isn't installed", state.message)
    }
    val button = when (state) {
        is UpdateState.Available -> "Update"
        is UpdateState.Failed -> "Try again"
        else -> null
    }
    Column(
        modifier = modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(18.dp))
            .background(LumenColors.Surface)
            .border(1.dp, LumenColors.Accent.copy(alpha = 0.45f), RoundedCornerShape(18.dp))
            .padding(start = 18.dp, end = 12.dp, top = 14.dp, bottom = 14.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text(title, style = MaterialTheme.typography.titleSmall, color = LumenColors.TextPrimary)
                Spacer(Modifier.height(2.dp))
                Text(detail, style = MaterialTheme.typography.bodySmall.copy(lineBreak = BalancedLines), color = LumenColors.TextSecondary)
            }
            if (button != null) {
                Spacer(Modifier.width(12.dp))
                Button(
                    onClick = { onUpdate(release) },
                    enabled = !live,
                    shape = RoundedCornerShape(12.dp),
                    colors = ButtonDefaults.buttonColors(containerColor = LumenColors.Accent, contentColor = LumenColors.OnAccent),
                    modifier = Modifier.height(44.dp),
                ) {
                    Text(button, style = MaterialTheme.typography.labelLarge.copy(fontWeight = FontWeight.SemiBold))
                }
            }
        }
        if (state is UpdateState.Downloading) {
            Spacer(Modifier.height(12.dp))
            DownloadBar(state.progress)
            Spacer(Modifier.height(2.dp))
        }
    }
}

@Composable
private fun DownloadBar(progress: Float) {
    val shown by animateFloatAsState(progress.coerceIn(0f, 1f), spring(dampingRatio = 1f, stiffness = 300f), label = "download")
    Box(
        Modifier
            .padding(end = 6.dp)
            .fillMaxWidth()
            .height(4.dp)
            .clip(RoundedCornerShape(2.dp))
            .background(LumenColors.Hairline)
            .semantics { progressBarRangeInfo = ProgressBarRangeInfo(progress, 0f..1f) },
    ) {
        Box(
            Modifier
                .fillMaxHeight()
                .fillMaxWidth(shown)
                .background(LumenColors.Accent),
        )
    }
}

private fun megabytes(bytes: Long): String = "%.1f".format(bytes / 1_000_000.0)
