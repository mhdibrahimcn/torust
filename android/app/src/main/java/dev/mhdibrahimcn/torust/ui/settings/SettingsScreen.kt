package dev.mhdibrahimcn.torust.ui.settings

import android.content.Intent
import android.os.Build
import android.os.PowerManager
import android.provider.Settings as AndroidSettings
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.Slider
import androidx.compose.material3.SliderDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.mhdibrahimcn.torust.BuildConfig
import dev.mhdibrahimcn.torust.Settings
import dev.mhdibrahimcn.torust.ui.Fmt
import dev.mhdibrahimcn.torust.ui.components.CircleIconButton
import dev.mhdibrahimcn.torust.ui.components.RowTile
import dev.mhdibrahimcn.torust.ui.components.SectionHeader
import dev.mhdibrahimcn.torust.ui.components.SegItem
import dev.mhdibrahimcn.torust.ui.components.Segments
import dev.mhdibrahimcn.torust.ui.components.Stepper
import dev.mhdibrahimcn.torust.ui.components.TorustSwitch
import dev.mhdibrahimcn.torust.ui.icons.Lucide
import dev.mhdibrahimcn.torust.ui.theme.TColors
import dev.mhdibrahimcn.torust.ui.theme.TShapes
import dev.mhdibrahimcn.torust.ui.theme.TType

@Composable
fun SettingsScreen(vm: SettingsViewModel, onBack: () -> Unit, modifier: Modifier = Modifier) {
    val s by vm.state.collectAsStateWithLifecycle()
    val ui = s.ui
    val engine = s.engine
    val context = LocalContext.current
    var limitsOpen by remember { mutableStateOf(false) }

    Column(modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(bottom = 32.dp)) {
        Row(Modifier.height(56.dp).padding(start = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            CircleIconButton(Lucide.ArrowLeft, "Back", onBack, bg = Color.Transparent, iconSize = 22.dp)
        }
        Column(Modifier.padding(horizontal = 20.dp)) {
            Text("Settings", style = TType.headlineLarge, color = TColors.text1)
            Spacer(Modifier.height(4.dp))
            Text("Saved on this phone. No ads, no telemetry.", style = TType.bodyMedium, color = TColors.text2)
        }

        SectionHeader("Network & battery")
        Group {
            SwitchRow(Lucide.Wifi, "Wi-Fi only", "Pause transfers on mobile data", engine?.wifiOnly ?: true, vm::setWifiOnly, tag = "wifiOnly")
            Divider()
            SwitchRow(
                Lucide.Battery, "Pause on low battery",
                "Below ${ui.batteryThreshold}%, resumes when charging · tap to change",
                ui.pauseOnLowBattery, vm::setPauseOnLowBattery,
                onRowClick = {
                    val steps = listOf(10, 15, 20, 30)
                    vm.setBatteryThreshold(steps[(steps.indexOf(ui.batteryThreshold) + 1) % steps.size])
                },
            )
            Divider()
            SwitchRow(Lucide.Plug, "Seed only while charging", "Keeps the phone cool in your pocket", ui.seedOnlyWhileCharging, vm::setSeedOnlyWhileCharging)
            Divider()
            SwitchRow(Lucide.Zap, "Run in background", "Shows a notification while active", ui.runInBackground, vm::setRunInBackground)
            Divider()
            val pm = context.getSystemService(PowerManager::class.java)
            val ignoring = pm?.isIgnoringBatteryOptimizations(context.packageName) == true
            NavRow(Lucide.Gauge, "Battery optimisation", if (ignoring) "Not optimised. Transfers keep running." else "Optimised. Android may stop long transfers.") {
                runCatching {
                    context.startActivity(
                        // The settings list, not the direct prompt: REQUEST_IGNORE_BATTERY_OPTIMIZATIONS is Play-restricted.
                        Intent(AndroidSettings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS),
                    )
                }
            }
        }

        SectionHeader("Downloads")
        Group {
            NavRow(Lucide.Folder, "Download folder", (engine?.downloadDir?.substringAfter("/files/")?.let { "App storage/$it" } ?: "…") + " · ${Fmt.bytes(s.freeBytes)} free") {}
            Divider()
            ListRow(Lucide.DownloadLine, "Max active downloads", "Others wait in the queue") {
                Stepper(engine?.maxDownloads ?: 3, vm::setMaxDownloads, label = { if (it == 0) "∞" else "$it" })
            }
            Divider()
            NavRow(
                Lucide.Gauge, "Speed limits",
                "Down ${limitText(ui.downLimitKbps)} · up ${limitText(ui.upLimitKbps)}",
            ) { limitsOpen = true }
            Divider()
            SwitchRow(Lucide.Plus, "Skip the Add sheet", "Add straight to the queue with defaults", ui.skipAddSheet, vm::setSkipAddSheet)
            Divider()
            SwitchRow(Lucide.Clipboard, "Watch clipboard for magnets", "Offers to add a copied magnet", ui.watchClipboard, vm::setWatchClipboard)
        }

        SectionHeader("Direct downloads")
        Group {
            ListRow(Lucide.Link, "Connections", "Per download, 1–32. More is faster on most servers", Modifier.testTag("httpConnections")) {
                Stepper(engine?.httpConnections ?: Settings.DEFAULT_HTTP_CONNECTIONS, vm::setHttpConnections, min = 1, max = Settings.MAX_HTTP_CONNECTIONS)
            }
            Divider()
            ChoiceRow(
                Lucide.Gauge, "Direct link speed", HTTP_LIMITS, engine?.httpSpeedLimit ?: 0L, vm::setHttpSpeedLimit,
                supporting = "All links together. Torrents use Speed limits above",
            )
        }

        SectionHeader("Seeding")
        Group {
            ChoiceRow(Lucide.TrendingUp, "Stop at ratio", listOf(1.0 to "1.0", 1.5 to "1.5", 2.0 to "2.0", 0.0 to "Never"), ui.stopAtRatio, vm::setStopAtRatio)
            Divider()
            ChoiceRow(Lucide.History, "Stop after time", listOf(30 to "30m", 120 to "2h", 1440 to "1d", 0 to "Never"), engine?.seedMinutes ?: 0, vm::setSeedMinutes)
        }

        SectionHeader("Sources")
        Group {
            FlowRow(
                Modifier.padding(16.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                s.sources.forEach { src ->
                    val on = src.id !in ui.disabledSources
                    Row(
                        Modifier
                            .height(34.dp)
                            .clip(TShapes.chipSquare)
                            .background(if (on) TColors.orangeContainer else Color.Transparent)
                            .border(1.dp, if (on) TColors.orange.copy(alpha = 0.7f) else TColors.outline, TShapes.chipSquare)
                            .clickable(role = Role.Checkbox) { vm.toggleSource(src.id) }
                            .padding(horizontal = 12.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        if (on) {
                            Icon(Lucide.Check, null, tint = TColors.orangeText, modifier = Modifier.size(14.dp))
                            Spacer(Modifier.width(6.dp))
                        }
                        Text(src.label, style = TType.bodySmall.copy(fontWeight = FontWeight.SemiBold), color = if (on) TColors.text1 else TColors.text2)
                    }
                }
                Row(
                    Modifier.height(34.dp).clip(TShapes.chipSquare).border(1.dp, TColors.outline, TShapes.chipSquare).padding(horizontal = 12.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Icon(Lucide.Plus, null, tint = TColors.orangeText, modifier = Modifier.size(14.dp))
                    Spacer(Modifier.width(6.dp))
                    Text("Custom indexer · soon", style = TType.bodySmall.copy(fontWeight = FontWeight.SemiBold), color = TColors.text2)
                }
            }
        }

        SectionHeader("Network privacy")
        Group {
            ChoiceRow(Lucide.Shield, "Encryption", listOf(false to "Prefer", true to "Require"), ui.requireEncryption, vm::setRequireEncryption)
            Divider()
            SwitchRow(Lucide.Globe, "DHT", "Find peers without trackers", ui.dht, vm::setDht)
            Divider()
            SwitchRow(Lucide.Shield, "Bind to VPN only", "Pause when no VPN is up", ui.vpnOnly, vm::setVpnOnly)
        }

        SectionHeader("Appearance")
        Group {
            ChoiceRow(Lucide.Palette, "Theme", listOf("System" to "System", "Dark" to "Dark", "Light" to "Light"), ui.theme, vm::setTheme)
        }

        SectionHeader("About")
        Group {
            ListRow(Lucide.Info, "torust ${BuildConfig.VERSION_NAME}", "No ads. No telemetry. Also on desktop and in the terminal.") {}
        }
    }

    if (limitsOpen) {
        var down by remember { mutableFloatStateOf(ui.downLimitKbps.toSliderPos()) }
        var up by remember { mutableFloatStateOf(ui.upLimitKbps.toSliderPos()) }
        AlertDialog(
            onDismissRequest = { limitsOpen = false },
            containerColor = TColors.surface1,
            title = { Text("Speed limits", style = TType.headlineMedium) },
            text = {
                Column {
                    Text("Download · ${limitText(down.toKbps())}", style = TType.bodyMedium, color = TColors.text2)
                    Slider(down, { down = it }, colors = sliderColors())
                    Spacer(Modifier.height(8.dp))
                    Text("Upload · ${limitText(up.toKbps())}", style = TType.bodyMedium, color = TColors.text2)
                    Slider(up, { up = it }, colors = sliderColors())
                }
            },
            confirmButton = {
                TextButton({ vm.setLimits(down.toKbps(), up.toKbps()); limitsOpen = false }) { Text("Save", color = TColors.orangeText) }
            },
            dismissButton = { TextButton({ limitsOpen = false }) { Text("Cancel", color = TColors.text2) } },
        )
    }
}

private const val MIB = 1024L * 1024
/** Speed-limit choices for direct downloads (all of them together). */
// Three, so "10 MB/s" fits its segment on a 360 dp phone.
private val HTTP_LIMITS = listOf(0L to "Off", 2 * MIB to "2 MB/s", 10 * MIB to "10 MB/s")

@Composable
private fun sliderColors() = SliderDefaults.colors(thumbColor = TColors.orange, activeTrackColor = TColors.orange, inactiveTrackColor = TColors.surface3)

/** Slider 0..1 maps to 256 KB/s .. 50 MB/s; the far right is Unlimited (0). */
private fun Float.toKbps(): Int = if (this >= 0.99f) 0 else (256 * Math.pow(200.0, this.toDouble())).toInt()
private fun Int.toSliderPos(): Float = if (this == 0) 1f else (Math.log(this / 256.0) / Math.log(200.0)).toFloat().coerceIn(0f, 0.98f)
private fun limitText(kbps: Int) = if (kbps == 0) "unlimited" else Fmt.rate(kbps * 1024L)

@Composable
private fun Group(content: @Composable () -> Unit) {
    Column(Modifier.padding(horizontal = 12.dp).fillMaxWidth().clip(TShapes.card).background(TColors.surface1)) { content() }
}

@Composable
private fun Divider() = HorizontalDivider(color = TColors.divider, modifier = Modifier.padding(start = 70.dp))

@Composable
private fun ListRow(
    icon: ImageVector,
    title: String,
    supporting: String?,
    modifier: Modifier = Modifier,
    trailing: @Composable () -> Unit,
) {
    Row(
        modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        RowTile(icon, TColors.surface3, TColors.tan, size = 40.dp)
        Spacer(Modifier.width(14.dp))
        Column(Modifier.weight(1f)) {
            Text(title, style = TType.bodyLarge, color = TColors.text1)
            if (supporting != null) Text(supporting, style = TType.bodySmall, color = TColors.text2, maxLines = 2, overflow = TextOverflow.Ellipsis)
        }
        Spacer(Modifier.width(8.dp))
        trailing()
    }
}

@Composable
private fun SwitchRow(
    icon: ImageVector,
    title: String,
    supporting: String,
    checked: Boolean,
    onChange: (Boolean) -> Unit,
    tag: String? = null,
    onRowClick: (() -> Unit)? = null,
) {
    ListRow(
        icon, title, supporting,
        Modifier.clickable(role = if (onRowClick == null) Role.Switch else Role.Button) { onRowClick?.invoke() ?: onChange(!checked) },
    ) {
        TorustSwitch(checked, onChange, if (tag != null) Modifier.testTag(tag) else Modifier)
    }
}

@Composable
private fun NavRow(icon: ImageVector, title: String, supporting: String, onClick: () -> Unit) {
    ListRow(icon, title, supporting, Modifier.clickable(onClick = onClick)) {
        Icon(Lucide.ChevronRight, null, tint = TColors.text2, modifier = Modifier.size(20.dp))
    }
}

@Composable
private fun <T> ChoiceRow(icon: ImageVector, title: String, options: List<Pair<T, String>>, value: T, onChange: (T) -> Unit, supporting: String? = null) {
    Column(Modifier.padding(horizontal = 16.dp, vertical = 12.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            RowTile(icon, TColors.surface3, TColors.tan, size = 40.dp)
            Spacer(Modifier.width(14.dp))
            Column {
                Text(title, style = TType.bodyLarge, color = TColors.text1)
                if (supporting != null) Text(supporting, style = TType.bodySmall, color = TColors.text2, maxLines = 2, overflow = TextOverflow.Ellipsis)
            }
        }
        Spacer(Modifier.height(10.dp))
        Segments(options.map { SegItem(it.first, it.second, null) }, value, onChange, Modifier.padding(start = 54.dp), fill = true)
    }
}

@Suppress("unused")
private val sdk = Build.VERSION.SDK_INT
