package app.nova.android

import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.wifi.WifiManager
import android.os.IBinder
import android.os.PowerManager
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat

/**
 * Keeps the process (and so the downloads) alive while something is downloading, and owns the panel notification
 * meanwhile. When nothing is left to do it lets go of the foreground state at once and stops; the panel stays as a
 * fixed summary (queue and finished counts) until Exit.
 */
class DownloadService : Service() {
    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        instance = this
    }

    private var wake: PowerManager.WakeLock? = null
    private var wifi: WifiManager.WifiLock? = null

    /** Full speed with the screen off: without these the phone sleeps and slows the Wi-Fi radio. */
    private fun keepAwake(on: Boolean) {
        if (on && getSharedPreferences("nova", Context.MODE_PRIVATE).getBoolean("keep_awake", true)) {
            if (wake == null) wake = (getSystemService(Context.POWER_SERVICE) as PowerManager)
                .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "nova:download").apply { setReferenceCounted(false) }
            if (wifi == null) {
                @Suppress("DEPRECATION")
                wifi = (applicationContext.getSystemService(Context.WIFI_SERVICE) as WifiManager)
                    .createWifiLock(WifiManager.WIFI_MODE_FULL_HIGH_PERF, "nova:download").apply { setReferenceCounted(false) }
            }
            runCatching { wake?.acquire(6 * 60 * 60 * 1000L) }
            runCatching { wifi?.acquire() }
        } else {
            runCatching { if (wake?.isHeld == true) wake?.release() }
            runCatching { if (wifi?.isHeld == true) wifi?.release() }
        }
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
        // A schedule starts the service a moment before its downloads are running.
        if (s.active > 0) keepAwake(true) else if (intent?.getBooleanExtra(EXTRA_HOLD, false) != true) windDown(s)
        return START_NOT_STICKY
    }

    /** The foreground part is over; keep the panel as a normal notification and stop. */
    fun windDown(s: Snapshot) {
        keepAwake(false)
        ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_DETACH)
        if (Tracker.panelEnabled) Notices.postPanel(this, s) else Notices.cancelPanel(this)
        stopSelf()
    }

    override fun onTimeout(startId: Int, fgsType: Int) {
        // Android limits data-sync services; the downloads go on while the app lives and the next event restarts us.
        stopSelf()
    }

    override fun onDestroy() {
        keepAwake(false)
        if (instance === this) instance = null
        super.onDestroy()
    }

    companion object {
        private const val EXTRA_HOLD = "hold"

        /** Starts the service before there is anything to count (a schedule's start). */
        fun hold(c: Context) {
            runCatching { ContextCompat.startForegroundService(c, Intent(c, DownloadService::class.java).putExtra(EXTRA_HOLD, true)) }
        }

        @Volatile
        private var instance: DownloadService? = null

        /** Called from the main thread whenever the numbers may have changed. */
        fun sync(c: Context, s: Snapshot) {
            MultiNet.onActive(s.active)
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
                    running.keepAwake(true)
                    Notices.postPanel(c, s)
                }
            } else if (running != null) {
                running.windDown(s)
            } else {
                // Also with nothing in the list: the panel does not come and go with the downloads.
                Notices.postPanel(c, s)
            }
        }

        fun stop(c: Context) {
            instance?.let { ServiceCompat.stopForeground(it, ServiceCompat.STOP_FOREGROUND_REMOVE); it.stopSelf() }
            c.stopService(Intent(c, DownloadService::class.java))
            Notices.cancelPanel(c)
        }
    }
}
