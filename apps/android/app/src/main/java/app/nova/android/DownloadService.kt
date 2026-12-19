package app.nova.android

import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.IBinder
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat

/**
 * Keeps the process (and so the downloads) alive while something is downloading, and owns the panel notification
 * meanwhile. When nothing is left to do it lets go of the foreground state at once: the panel then stays as an
 * ordinary, dismissible summary (queue and finished counts) and the service stops.
 */
class DownloadService : Service() {
    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        instance = this
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        // The engine must be running for the counts (and the buttons) to mean anything.
        Backend.ensureStarted(this)
        val s = Tracker.snapshot()
        try {
            ServiceCompat.startForeground(this, Notices.PANEL_ID, Notices.panel(this, s), ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC)
        } catch (_: Exception) {
            stopSelf()
            return START_NOT_STICKY
        }
        if (s.active == 0) windDown(s)
        return START_NOT_STICKY
    }

    /** The foreground part is over; keep the panel as a normal notification and stop. */
    fun windDown(s: Snapshot) {
        ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_DETACH)
        if (Tracker.panelEnabled && (s.queue + s.finished) > 0) Notices.postPanel(this, s) else Notices.cancelPanel(this)
        stopSelf()
    }

    override fun onTimeout(startId: Int, fgsType: Int) {
        // Android limits data-sync services; the downloads go on while the app lives and the next event restarts us.
        stopSelf()
    }

    override fun onDestroy() {
        if (instance === this) instance = null
        super.onDestroy()
    }

    companion object {
        @Volatile
        private var instance: DownloadService? = null

        /** Called from the main thread whenever the numbers may have changed. */
        fun sync(c: Context, s: Snapshot) {
            if (!Tracker.panelEnabled) return
            val running = instance
            if (s.active > 0) {
                if (running == null) {
                    try {
                        ContextCompat.startForegroundService(c, Intent(c, DownloadService::class.java))
                    } catch (_: Exception) {
                        // Started from the background where Android forbids it: the downloads still run while the app lives.
                        Notices.postPanel(c, s)
                    }
                } else {
                    Notices.postPanel(c, s)
                }
            } else if (running != null) {
                running.windDown(s)
            } else if (s.queue + s.finished > 0) {
                Notices.postPanel(c, s)
            } else {
                Notices.cancelPanel(c)
            }
        }

        fun stop(c: Context) {
            instance?.let { ServiceCompat.stopForeground(it, ServiceCompat.STOP_FOREGROUND_REMOVE); it.stopSelf() }
            c.stopService(Intent(c, DownloadService::class.java))
            Notices.cancelPanel(c)
        }
    }
}
