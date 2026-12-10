package dev.mhdibrahimcn.torust.ui.components

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.material3.pulltorefresh.PullToRefreshDefaults
import androidx.compose.material3.pulltorefresh.rememberPullToRefreshState
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import dev.mhdibrahimcn.torust.ui.icons.Lucide
import dev.mhdibrahimcn.torust.ui.theme.TColors
import dev.mhdibrahimcn.torust.ui.theme.TType

/** "torust" + gold spark, 26/700. */
@Composable
fun Wordmark(modifier: Modifier = Modifier) {
    Row(modifier) {
        Text("torust", style = TType.wordmark, color = TColors.text1)
        Icon(Lucide.Spark, null, tint = TColors.gold, modifier = Modifier.size(13.dp).offset(x = 1.dp, y = 2.dp))
    }
}

/** 56 dp row with the gear at the end; [start] holds the wordmark or nothing. */
@Composable
fun TopRow(onSettings: () -> Unit, modifier: Modifier = Modifier, height: Int = 56, start: @Composable () -> Unit = {}) {
    Row(
        modifier.fillMaxWidth().height(height.dp).padding(start = 20.dp, end = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        start()
        Spacer(Modifier.weight(1f))
        CircleIconButton(Lucide.Settings, "Settings", onSettings, bg = androidx.compose.ui.graphics.Color.Transparent, iconSize = 22.dp)
    }
}

/** Title block: headlineLarge + live subtitle (spec 2.1). */
@Composable
fun PageTitle(title: String, subtitle: AnnotatedString, modifier: Modifier = Modifier) {
    Column(modifier.padding(start = 20.dp, end = 20.dp, bottom = 14.dp)) {
        Text(title, style = TType.headlineLarge, color = TColors.text1)
        Spacer(Modifier.height(4.dp))
        Text(subtitle, style = TType.bodyMedium.merge(TType.num), color = TColors.text2)
    }
}

@Composable
fun TorustPullToRefresh(
    refreshing: Boolean,
    onRefresh: () -> Unit,
    modifier: Modifier = Modifier,
    content: @Composable BoxScope.() -> Unit,
) {
    val state = rememberPullToRefreshState()
    PullToRefreshBox(
        isRefreshing = refreshing,
        onRefresh = onRefresh,
        modifier = modifier,
        state = state,
        indicator = {
            PullToRefreshDefaults.LoadingIndicator(
                state = state,
                isRefreshing = refreshing,
                modifier = Modifier.align(Alignment.TopCenter),
                containerColor = TColors.surface2,
                color = TColors.orange,
            )
        },
        content = content,
    )
}

/** Empty / no-results layout: icon tile, headline, body, then actions. */
@Composable
fun EmptyState(
    icon: ImageVector,
    title: String,
    body: String,
    modifier: Modifier = Modifier,
    dashed: Boolean = false,
    actions: @Composable () -> Unit = {},
) {
    Column(
        modifier.fillMaxWidth().padding(horizontal = 24.dp, vertical = 24.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        val shape = RoundedCornerShape(30.dp)
        Box(
            Modifier
                .size(88.dp)
                .then(
                    if (dashed) Modifier.drawBehind {
                        drawRoundRect(
                            color = TColors.tan.copy(alpha = 0.6f),
                            style = Stroke(width = 2.dp.toPx(), pathEffect = PathEffect.dashPathEffect(floatArrayOf(10f, 8f))),
                            cornerRadius = CornerRadius(30.dp.toPx()),
                        )
                    } else Modifier.clip(shape).background(TColors.surface1).border(1.dp, TColors.outline, shape),
                ),
            contentAlignment = Alignment.Center,
        ) {
            Icon(icon, null, tint = if (dashed) TColors.tan else TColors.text1, modifier = Modifier.size(32.dp))
        }
        Spacer(Modifier.height(20.dp))
        Text(title, style = TType.titleLarge.copy(fontSize = androidx.compose.ui.unit.TextUnit(20f, androidx.compose.ui.unit.TextUnitType.Sp)), color = TColors.text1, textAlign = TextAlign.Center)
        Spacer(Modifier.height(8.dp))
        Text(body, style = TType.bodyMedium, color = TColors.text2, textAlign = TextAlign.Center)
        Spacer(Modifier.height(20.dp))
        actions()
    }
}

@Composable
fun Banner(text: String, icon: ImageVector, action: String?, onAction: () -> Unit, error: Boolean = false, modifier: Modifier = Modifier) {
    Row(
        modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(20.dp))
            .background(if (error) TColors.redContainer else TColors.tanContainer)
            .padding(start = 14.dp, end = 6.dp, top = 6.dp, bottom = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Icon(icon, null, tint = if (error) TColors.red else TColors.tan, modifier = Modifier.size(20.dp))
        Text(text, style = TType.bodySmall, color = TColors.text1, modifier = Modifier.weight(1f).padding(vertical = 8.dp))
        if (action != null) {
            androidx.compose.material3.TextButton(onClick = onAction) {
                Text(action, style = TType.bodyMedium.copy(fontWeight = androidx.compose.ui.text.font.FontWeight.SemiBold), color = TColors.orangeText)
            }
        } else Spacer(Modifier.width(8.dp))
    }
}
