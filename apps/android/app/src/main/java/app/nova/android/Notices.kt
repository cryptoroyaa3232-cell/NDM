package app.nova.android

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import androidx.core.app.NotificationCompat
import java.util.Locale

/**
 * The permanent download panel (like ADM's) and the "finished" notifications.
 *
 * Panel: the app icon and name, "Queue N • Finished M", the service status, and three real actions (Start all, Stop
 * all, Exit) that send a broadcast to [ControlReceiver]. Android draws it; its exact look depends on the phone's
 * maker, but the content and the actions are standard notification API, collapsed and expanded by the system.
 */
object Notices {
    const val PROGRESS = "progress"
    const val DONE = "done"
    const val PANEL_ID = 1

    const val ACTION_START_ALL = "app.nova.android.START_ALL"
    const val ACTION_STOP_ALL = "app.nova.android.STOP_ALL"
    const val ACTION_EXIT = "app.nova.android.EXIT"
    const val ACTION_DISMISSED = "app.nova.android.PANEL_DISMISSED"

    fun ensureChannels(c: Context) {
        val m = nm(c)
        // Low importance: the panel never makes a sound or vibrates, however often its numbers change.
        m.createNotificationChannel(NotificationChannel(PROGRESS, c.getString(R.string.notif_progress), NotificationManager.IMPORTANCE_LOW).apply { setShowBadge(false) })
        m.createNotificationChannel(NotificationChannel(DONE, c.getString(R.string.notif_done_channel), NotificationManager.IMPORTANCE_DEFAULT))
    }

    private fun nm(c: Context): NotificationManager = c.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager

    private fun open(c: Context): PendingIntent {
        val i = Intent(c, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_NEW_TASK)
        return PendingIntent.getActivity(c, 0, i, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
    }

    private fun control(c: Context, action: String, code: Int): PendingIntent {
        val i = Intent(c, ControlReceiver::class.java).setAction(action)
        return PendingIntent.getBroadcast(c, code, i, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
    }

    private fun n(v: Int) = String.format(Locale.getDefault(), "%d", v)

    /**
     * The panel. It stays in the shade, downloading or not, until the user presses Exit: it is marked ongoing (which
     * keeps it through "Clear all"), and since Android 14 lets the user swipe even an ongoing notification away, the
     * delete intent puts it straight back (see [ControlReceiver]). While something is downloading it is also the
     * foreground service's notification.
     */
    fun panel(c: Context, s: Snapshot): Notification {
        val ongoing = s.active > 0
        val status = c.getString(if (ongoing) R.string.notif_service_on else R.string.notif_service_idle)
        val expanded = if (ongoing && s.speed > 0) "$status\n${c.getString(R.string.notif_active, n(s.active))} · ${rate(s.speed)}" else status
        return NotificationCompat.Builder(c, PROGRESS)
            .setSmallIcon(R.drawable.ic_stat_nova)
            .setContentTitle(c.getString(R.string.notif_counts, n(s.queue), n(s.finished)))
            .setContentText(status)
            .setStyle(NotificationCompat.BigTextStyle().bigText(expanded))
            .setContentIntent(open(c))
            .addAction(0, c.getString(R.string.notif_start_all), control(c, ACTION_START_ALL, 1))
            .addAction(0, c.getString(R.string.notif_stop_all), control(c, ACTION_STOP_ALL, 2))
            .addAction(0, c.getString(R.string.notif_exit), control(c, ACTION_EXIT, 3))
            .setProgress(if (s.active > 0) 100 else 0, if (s.active > 0) s.percent else 0, s.active > 0 && s.indeterminate)
            // Always: the panel is a fixed part of the shade, not a message to be cleared.
            .setOngoing(true)
            // Fired only when the user removes it, never when the app cancels it (Exit).
            .setDeleteIntent(control(c, ACTION_DISMISSED, 4))
            .setOnlyAlertOnce(true)
            .setSilent(true)
            .setShowWhen(false)
            .setCategory(NotificationCompat.CATEGORY_SERVICE)
            .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
            .build()
    }

    /** Updates the panel's notification without touching the service (used when the service is not the owner). */
    fun postPanel(c: Context, s: Snapshot) {
        try {
            nm(c).notify(PANEL_ID, panel(c, s))
        } catch (_: SecurityException) {
            // Notifications are not allowed: the downloads still run.
        }
    }

    fun cancelPanel(c: Context) {
        nm(c).cancel(PANEL_ID)
    }

    fun setNotifyDone(c: Context, on: Boolean) {
        c.applicationContext.getSharedPreferences("nova", Context.MODE_PRIVATE).edit().putBoolean("notify_done", on).apply()
    }

    fun done(c: Context, id: Int, title: String) {
        if (!c.applicationContext.getSharedPreferences("nova", Context.MODE_PRIVATE).getBoolean("notify_done", true)) return
        val n = NotificationCompat.Builder(c, DONE)
            .setSmallIcon(R.drawable.ic_stat_nova)
            .setContentTitle(c.getString(R.string.notif_done))
            .setContentText(title)
            .setContentIntent(open(c))
            .setAutoCancel(true)
            .build()
        try {
            nm(c).notify(id, n)
        } catch (_: SecurityException) {
            // Notifications were not allowed: nothing to show.
        }
    }

    fun publishFailed(c: Context, id: Int, title: String) {
        val n = NotificationCompat.Builder(c, DONE)
            .setSmallIcon(R.drawable.ic_stat_nova)
            .setContentTitle(c.getString(R.string.notif_publish_failed))
            .setContentText(title)
            .setStyle(NotificationCompat.BigTextStyle().bigText(c.getString(R.string.notif_publish_failed_d, title)))
            .setContentIntent(open(c))
            .setAutoCancel(true)
            .build()
        try {
            nm(c).notify(id, n)
        } catch (_: SecurityException) {
        }
    }

    private fun rate(bps: Long): String {
        val mb = bps / 1048576.0
        return if (mb >= 1) String.format(Locale.US, "%.1f MB/s", mb) else String.format(Locale.US, "%d KB/s", bps / 1024)
    }
}
