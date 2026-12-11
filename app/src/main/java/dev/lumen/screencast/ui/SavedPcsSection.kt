package dev.lumen.screencast.ui

import android.text.format.DateUtils
import androidx.compose.animation.animateContentSize
import androidx.compose.animation.core.spring
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.produceState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.lumen.screencast.server.SavedPcs
import dev.lumen.screencast.ui.theme.LumenColors
import kotlinx.coroutines.delay

/** The PCs that connect without the PIN, each with a way to make it ask again. */
@Composable
internal fun SavedPcsSection(pcs: List<SavedPcs.Pc>, onForget: (String) -> Unit) {
    // "Seen 5 minutes ago" moves on while the screen stays open.
    val now by produceState(System.currentTimeMillis()) {
        while (true) {
            delay(30_000)
            value = System.currentTimeMillis()
        }
    }
    Section("Saved PCs") {
        Text(
            "They connect without the PIN as soon as you go live. Forget one to make it ask again.",
            style = MaterialTheme.typography.bodySmall.copy(lineBreak = BalancedLines),
            color = LumenColors.TextMuted,
        )
        Spacer(Modifier.height(8.dp))
        Column(
            Modifier.animateContentSize(spring(dampingRatio = 0.9f, stiffness = 420f)),
            verticalArrangement = Arrangement.spacedBy(2.dp),
        ) {
            for (pc in pcs) {
                key(pc.id) { SavedPcRow(pc, now, onForget) }
            }
        }
    }
}

@Composable
private fun SavedPcRow(pc: SavedPcs.Pc, now: Long, onForget: (String) -> Unit) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 56.dp)
            .padding(vertical = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        MonitorGlyph()
        Spacer(Modifier.width(14.dp))
        Column(Modifier.weight(1f)) {
            Text(
                pc.name,
                style = MaterialTheme.typography.bodyLarge,
                color = LumenColors.TextPrimary,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            Spacer(Modifier.height(2.dp))
            Text(seen(pc.lastSeenAt, now), style = MaterialTheme.typography.bodySmall, color = LumenColors.TextSecondary)
        }
        Spacer(Modifier.width(8.dp))
        TextButton(
            onClick = { onForget(pc.id) },
            modifier = Modifier.semantics { contentDescription = "Forget ${pc.name}" },
        ) {
            Text("Forget", style = MaterialTheme.typography.labelLarge)
        }
    }
}

/** A small monitor, drawn rather than taken from an icon set that has none. */
@Composable
private fun MonitorGlyph() {
    Box(
        Modifier
            .size(40.dp)
            .clip(RoundedCornerShape(12.dp))
            .background(LumenColors.Surface),
        contentAlignment = Alignment.Center,
    ) {
        Canvas(Modifier.size(20.dp)) {
            val stroke = 1.6.dp.toPx()
            val screenHeight = size.height * 0.66f
            drawRoundRect(
                color = LumenColors.Accent,
                topLeft = Offset(stroke / 2, stroke / 2),
                size = Size(size.width - stroke, screenHeight),
                cornerRadius = CornerRadius(2.5.dp.toPx()),
                style = Stroke(stroke),
            )
            val stand = size.width / 2
            drawLine(LumenColors.Accent, Offset(stand, screenHeight + stroke / 2), Offset(stand, size.height - stroke), stroke, StrokeCap.Round)
            drawLine(
                LumenColors.Accent,
                Offset(size.width * 0.28f, size.height - stroke / 2),
                Offset(size.width * 0.72f, size.height - stroke / 2),
                stroke,
                StrokeCap.Round,
            )
        }
    }
}

private fun seen(at: Long, now: Long): String {
    if (now - at < DateUtils.MINUTE_IN_MILLIS) return "Seen just now"
    val relative = DateUtils.getRelativeTimeSpanString(at, now, DateUtils.MINUTE_IN_MILLIS).toString()
    return "Seen " + if (relative == "Yesterday") "yesterday" else relative
}
