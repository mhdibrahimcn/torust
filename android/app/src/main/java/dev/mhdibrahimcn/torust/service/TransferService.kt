package dev.mhdibrahimcn.torust.service

import android.Manifest
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import dev.mhdibrahimcn.torust.DownloadItem
import dev.mhdibrahimcn.torust.DownloadStatus
import dev.mhdibrahimcn.torust.MainActivity
import dev.mhdibrahimcn.torust.R
import dev.mhdibrahimcn.torust.SeedItem
import dev.mhdibrahimcn.torust.SeedStatus
import dev.mhdibrahimcn.torust.container
import dev.mhdibrahimcn.torust.data.RuleReason
import dev.mhdibrahimcn.torust.ui.Fmt
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull

/**
 * Foreground service (type dataSync) that keeps the repository alive while anything downloads or
 * seeds. One ongoing notification, updated at most once per second, plus "finished" notifications.
 */
class TransferService : Service() {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val knownHistory = mutableSetOf<String>()
    /** Direct downloads already finished (they stay in the downloads list, not history). */
    private val knownLinksDone = mutableSetOf<String>()
    @Volatile private var timedOut = false

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        createChannels(this)
        val c = container
        val started = runCatching {
            ServiceCompat.startForeground(
                this, ONGOING_ID, build(c.repository.downloads.value, c.repository.seeds.value, c.rules.reason.value),
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC else 0,
            )
        }
        if (started.isFailure) {
            // e.g. a sticky restart from the background on Android 12+, or the dataSync budget is used up.
            notifyWaiting(this, "Transfers waiting", "Open Torust to continue.")
            stopSelf()
            return
        }
        NotificationManagerCompat.from(this).cancel(WAITING_ID)
        knownHistory += c.repository.history.value.map { it.id }
        knownLinksDone += NotificationText.finishedLinks(c.repository.downloads.value)
        scope.launch {
            val since = System.currentTimeMillis()
            while (isActive) {
                // A sticky restart lands before the engine restored its queue: wait for it (bounded).
                if (!c.repository.ready.value && System.currentTimeMillis() - since < READY_WAIT_MS) {
                    delay(500)
                    continue
                }
                val d = c.repository.downloads.value
                val s = c.repository.seeds.value
                val working = d.any { it.status == DownloadStatus.DOWNLOADING || it.status == DownloadStatus.QUEUED } ||
                    s.any { it.status == SeedStatus.SEEDING }
                if (timedOut || !working || !c.prefs.value.runInBackground) {
                    // Everything held by Wi-Fi only / low battery: don't burn the daily dataSync budget
                    // while nothing moves. The app restarts the service when the rule clears.
                    val reason = c.rules.reason.value
                    if (!timedOut && reason != null && c.prefs.value.runInBackground &&
                        (d.any { c.rules.isHeldByRule(it.id) } || s.any { c.rules.isHeldByRule(it.id) })
                    ) {
                        notifyWaiting(this@TransferService, reason.notification, "Open Torust to continue.")
                    }
                    stopSelf()
                    break
                }
                notify(ONGOING_ID, build(d, s, c.rules.reason.value))
                delay(1000)
            }
        }
        scope.launch {
            c.repository.history.collect { h ->
                h.filter { it.id !in knownHistory }.forEach { item ->
                    knownHistory += item.id
                    notify(item.id.hashCode(), completed(item.name))
                }
            }
        }
        scope.launch {
            c.repository.downloads.collect { list ->
                NotificationText.finishedLinks(list).filter { it !in knownLinksDone }.forEach { id ->
                    knownLinksDone += id
                    list.firstOrNull { it.id == id }?.let { notify(id.hashCode(), completed(it.name)) }
                }
            }
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val c = container
        when (intent?.action) {
            ACTION_PAUSE_ALL -> scope.launch {
                c.repository.downloads.value
                    .filter { it.status == DownloadStatus.DOWNLOADING || it.status == DownloadStatus.QUEUED }
                    .forEach { c.repository.pause(it.id) }
            }
            ACTION_STOP_SEEDING -> scope.launch {
                c.repository.seeds.value.filter { it.status == SeedStatus.SEEDING }.forEach { c.repository.pause(it.id) }
            }
            ACTION_RESUME_ANYWAY -> c.rules.resumeAnyway()
        }
        // Sticky: after a low-memory kill the system recreates the service, the process restores the
        // engine, and onCreate either goes foreground again or posts "Transfers waiting".
        return START_STICKY
    }

    override fun onTimeout(startId: Int, fgsType: Int) {
        // Android 15+: dataSync services get ~6 h per day. Pause what runs (resumed when the app is
        // opened again), tell the user, then stop within the grace period.
        timedOut = true
        scope.launch {
            withTimeoutOrNull(3_000) { container.pauseForBackgroundLimit() }
            notifyWaiting(this@TransferService, "Paused: background limit reached", "Android limits background transfers. Open Torust to continue.")
            stopSelf()
        }
    }

    override fun onDestroy() {
        scope.cancel()
        super.onDestroy()
    }

    private fun notify(id: Int, n: android.app.Notification) {
        if (Build.VERSION.SDK_INT >= 33 &&
            ContextCompat.checkSelfPermission(this, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) return
        NotificationManagerCompat.from(this).notify(id, n)
    }

    private fun openIntent(): PendingIntent = PendingIntent.getActivity(
        this, 0, Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
        PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
    )

    private fun action(action: String, req: Int): PendingIntent = PendingIntent.getService(
        this, req, Intent(this, TransferService::class.java).setAction(action),
        PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
    )

    private fun build(downloads: List<DownloadItem>, seeds: List<SeedItem>, reason: RuleReason?): android.app.Notification {
        val content = NotificationText.ongoing(downloads, seeds, reason)
        val b = NotificationCompat.Builder(this, CHANNEL_TRANSFERS)
            .setSmallIcon(R.drawable.ic_notification)
            .setColor(0xFFF74C00.toInt())
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setSilent(true)
            .setCategory(NotificationCompat.CATEGORY_PROGRESS)
            .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
            .setContentTitle(content.title)
            .setContentText(content.text)
            .setStyle(NotificationCompat.BigTextStyle().setBigContentTitle(content.expandedTitle).bigText(content.text))
            .setContentIntent(openIntent())
        content.progress?.let { b.setProgress(1000, (it * 1000).toInt(), false) }
        when {
            reason != null -> b.addAction(0, "Resume anyway", action(ACTION_RESUME_ANYWAY, 3))
            content.downloading -> b.addAction(0, "Pause all", action(ACTION_PAUSE_ALL, 1))
            content.seeding -> b.addAction(0, "Stop seeding", action(ACTION_STOP_SEEDING, 2))
        }
        b.addAction(0, "Open", openIntent())
        return b.build()
    }

    private fun completed(name: String) = NotificationCompat.Builder(this, CHANNEL_COMPLETED)
        .setSmallIcon(R.drawable.ic_notification)
        .setColor(0xFFF74C00.toInt())
        .setContentTitle("$name finished")
        .setContentText("Saved on this phone. Export it to Downloads from the item.")
        .setAutoCancel(true)
        .setContentIntent(openIntent())
        .addAction(0, "Open", openIntent())
        .build()

    companion object {
        const val CHANNEL_TRANSFERS = "transfers"
        const val CHANNEL_COMPLETED = "completed"
        const val ONGOING_ID = 7
        const val WAITING_ID = 8
        private const val READY_WAIT_MS = 60_000L
        const val ACTION_PAUSE_ALL = "dev.mhdibrahimcn.torust.PAUSE_ALL"
        const val ACTION_STOP_SEEDING = "dev.mhdibrahimcn.torust.STOP_SEEDING"
        const val ACTION_RESUME_ANYWAY = "dev.mhdibrahimcn.torust.RESUME_ANYWAY"

        /** False when Android refused (background start on 12+, budget exhausted on 15+). */
        fun start(context: Context): Boolean =
            runCatching { ContextCompat.startForegroundService(context, Intent(context, TransferService::class.java)) }.isSuccess

        /** Plain (dismissable) notification for work that is pending but has no running service. */
        fun notifyWaiting(context: Context, title: String, text: String) {
            if (Build.VERSION.SDK_INT >= 33 &&
                ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
            ) return
            createChannels(context)
            val open = PendingIntent.getActivity(
                context, 0, Intent(context, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
                PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
            )
            val n = NotificationCompat.Builder(context, CHANNEL_TRANSFERS)
                .setSmallIcon(R.drawable.ic_notification)
                .setColor(0xFFF74C00.toInt())
                .setContentTitle(title)
                .setContentText(text)
                .setOnlyAlertOnce(true)
                .setAutoCancel(true)
                .setContentIntent(open)
                .build()
            NotificationManagerCompat.from(context).notify(WAITING_ID, n)
        }

        fun cancelWaiting(context: Context) = NotificationManagerCompat.from(context).cancel(WAITING_ID)

        fun createChannels(context: Context) {
            if (Build.VERSION.SDK_INT < 26) return
            val nm = context.getSystemService(NotificationManager::class.java)
            nm.createNotificationChannel(
                NotificationChannel(CHANNEL_TRANSFERS, "Transfers", NotificationManager.IMPORTANCE_LOW).apply {
                    description = "Ongoing downloads and seeding"
                    setSound(null, null)
                },
            )
            nm.createNotificationChannel(
                NotificationChannel(CHANNEL_COMPLETED, "Completed", NotificationManager.IMPORTANCE_DEFAULT).apply {
                    description = "A download finished"
                },
            )
        }
    }
}

/** Pure text for the ongoing notification (unit-tested). */
object NotificationText {
    data class Content(
        val title: String,
        val expandedTitle: String,
        val text: String,
        val progress: Double?,
        val downloading: Boolean,
        val seeding: Boolean,
    )

    /** Ids of direct downloads that are done (they stay in the downloads list). */
    fun finishedLinks(downloads: List<DownloadItem>): List<String> =
        downloads.filter { it.isLink && it.status == DownloadStatus.COMPLETED }.map { it.id }

    fun ongoing(downloads: List<DownloadItem>, seeds: List<SeedItem>, reason: RuleReason?): Content {
        val active = downloads.filter { it.status == DownloadStatus.DOWNLOADING }
        val seeding = seeds.filter { it.status == SeedStatus.SEEDING }
        val up = active.sumOf { it.uploadBps } + seeding.sumOf { it.uploadBps }
        if (reason != null) {
            return Content("Transfers paused", "Transfers paused", reason.notification, null, false, false)
        }
        if (active.isEmpty()) {
            val t = "Seeding ${seeding.size}"
            return Content(t, t, "Seeding ${seeding.size} · ↑ ${Fmt.rate(up)}", null, false, seeding.isNotEmpty())
        }
        // Direct downloads of unknown size count toward speed, not toward the percentage.
        val sized = active.filter { it.totalBytes > 0 }
        val total = sized.sumOf { it.totalBytes }
        val done = sized.sumOf { it.downloadedBytes }
        val p = if (total > 0) done.toDouble() / total else 0.0
        val down = active.sumOf { it.speedBps }
        val eta = if (down > 0 && total > 0) (total - done) / down else null
        val title = "${active.size} downloading · ${Fmt.percent(p)}"
        val expanded = active.first().name + if (active.size > 1) " and ${active.size - 1} more" else ""
        val text = buildString {
            // Spec 2.15: "↓ rate · ↑ rate · ETA". Links never upload: no "↑ 0 B/s" when only links run.
            append("↓ ${Fmt.rate(down)}")
            if (up > 0 || seeding.isNotEmpty() || active.any { !it.isLink }) append(" · ↑ ${Fmt.rate(up)}")
            if (eta != null) append(" · ${Fmt.etaShort(eta)}")
        }
        return Content(title, expanded, text, p, true, seeding.isNotEmpty())
    }
}
