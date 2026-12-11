package dev.lumen.screencast.ui

import android.os.Build
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.SizeTransform
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import dev.lumen.screencast.control.ControlState
import dev.lumen.screencast.ui.theme.LumenColors

/**
 * Control from the PC. Until Lumen's accessibility service is on, a way to turn it on; after that, a switch the
 * person can flip at any time, live or not.
 */
@Composable
internal fun ControlSection(
    state: ControlState,
    allowed: Boolean,
    onAllowedChange: (Boolean) -> Unit,
    onSetUp: () -> Unit,
    onAppInfo: () -> Unit,
) {
    Section("Control") {
        AnimatedContent(
            targetState = state == ControlState.SETUP,
            transitionSpec = {
                fadeIn(tween(220, delayMillis = 90)) togetherWith fadeOut(tween(120)) using
                    SizeTransform(clip = false) { _, _ -> spring(dampingRatio = 0.9f, stiffness = 420f) }
            },
            label = "control",
        ) { setup ->
            if (setup) SetUpRow(onSetUp, onAppInfo) else AllowRow(allowed, onAllowedChange)
        }
    }
}

@Composable
private fun SetUpRow(onSetUp: () -> Unit, onAppInfo: () -> Unit) {
    Column(Modifier.fillMaxWidth()) {
        Row(Modifier.padding(vertical = 6.dp), verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text("Control from your PC", style = MaterialTheme.typography.bodyLarge, color = LumenColors.TextPrimary)
                Spacer(Modifier.height(2.dp))
                Text(
                    "Click, scroll, type and change the volume from the Lumen window. Turn on Lumen in Accessibility first.",
                    style = MaterialTheme.typography.bodySmall.copy(lineBreak = BalancedLines),
                    color = LumenColors.TextSecondary,
                )
            }
            Spacer(Modifier.width(16.dp))
            OutlinedButton(
                onClick = onSetUp,
                shape = RoundedCornerShape(12.dp),
                border = BorderStroke(1.dp, LumenColors.Hairline),
                colors = ButtonDefaults.outlinedButtonColors(contentColor = LumenColors.TextPrimary),
                contentPadding = PaddingValues(horizontal = 16.dp),
                modifier = Modifier.height(44.dp),
            ) {
                Text("Set up", style = MaterialTheme.typography.labelLarge)
            }
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            // Android 13 and later keep accessibility off for apps installed from a file until the person allows it.
            Spacer(Modifier.height(6.dp))
            Text(
                "If Android says the setting is restricted, open App info, tap the menu at the top and choose " +
                    "Allow restricted settings. Then try again.",
                style = MaterialTheme.typography.bodySmall.copy(lineBreak = BalancedLines),
                color = LumenColors.TextMuted,
            )
            TextButton(onClick = onAppInfo, contentPadding = PaddingValues(horizontal = 0.dp)) {
                Text("Open App info", style = MaterialTheme.typography.labelLarge, color = LumenColors.Accent)
            }
        }
    }
}

@Composable
private fun AllowRow(allowed: Boolean, onChange: (Boolean) -> Unit) {
    val haptics = LocalHapticFeedback.current
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(12.dp))
            .selectable(
                selected = allowed,
                role = Role.Switch,
                onClick = {
                    haptics.performHapticFeedback(if (allowed) HapticFeedbackType.ToggleOff else HapticFeedbackType.ToggleOn)
                    onChange(!allowed)
                },
            )
            .padding(vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f)) {
            Text("Allow control from your PC", style = MaterialTheme.typography.bodyLarge, color = LumenColors.TextPrimary)
            Spacer(Modifier.height(2.dp))
            Text(
                "PCs you let in can tap, scroll, type and press the volume, Back and Home buttons while you share.",
                style = MaterialTheme.typography.bodySmall.copy(lineBreak = BalancedLines),
                color = LumenColors.TextSecondary,
            )
        }
        Spacer(Modifier.width(16.dp))
        Switch(checked = allowed, onCheckedChange = null, colors = lumenSwitchColors())
    }
}
