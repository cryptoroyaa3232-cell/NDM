package app.nova.android

import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import org.json.JSONObject

/**
 * "Wi-Fi only" (an Android-phone feature, as in ADM): while it is on and the phone is on a metered connection (mobile
 * data), running downloads are paused, and they continue by themselves when an unmetered network (Wi-Fi) returns.
 * Only the downloads this guard paused are resumed; one the user paused stays paused.
 */
object NetworkGuard {
    private const val PREFS = "nova"
    private const val KEY = "wifi_only"
    private lateinit var app: Context
    private val pausedByGuard = LinkedHashSet<String>()
    private var registered = false

    @Volatile
    var wifiOnly = false
        private set

    /** "Wi-Fi only" asked for by the schedule that is running; the user's own switch is not touched. */
    @Volatile
    private var scheduleWifi = false
    private val on get() = wifiOnly || scheduleWifi
    val restricted get() = on

    @Synchronized
    fun setScheduleWifiOnly(value: Boolean) {
        if (!::app.isInitialized) return
        scheduleWifi = value
        if (value) register()
        evaluate()
        MultiNet.policyChanged()
    }

    @Synchronized
    fun isHolding() = pausedByGuard.isNotEmpty()

    @Synchronized
    fun init(context: Context) {
        app = context.applicationContext
        wifiOnly = app.getSharedPreferences(PREFS, Context.MODE_PRIVATE).getBoolean(KEY, false)
        if (wifiOnly) register()
    }

    @Synchronized
    fun setWifiOnly(on: Boolean) {
        if (!::app.isInitialized) return
        wifiOnly = on
        app.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().putBoolean(KEY, on).apply()
        if (on) register()
        evaluate()
    }

    private fun manager() = app.getSystemService(Context.CONNECTIVITY_SERVICE) as ConnectivityManager

    private fun register() {
        if (registered) return
        registered = true
        try {
            manager().registerDefaultNetworkCallback(object : ConnectivityManager.NetworkCallback() {
                override fun onCapabilitiesChanged(network: Network, caps: NetworkCapabilities) = evaluate()
                override fun onLost(network: Network) = evaluate()
            })
        } catch (_: Exception) {
            registered = false
        }
    }

    /** True on mobile data (or any metered network); false on Wi-Fi or with no network at all. */
    fun onMetered(): Boolean {
        if (!::app.isInitialized) return false
        val m = manager()
        val caps = m.getNetworkCapabilities(m.activeNetwork) ?: return false
        return !caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED)
    }

    /** A download that just started while the phone is on mobile data waits for Wi-Fi. */
    fun holdIfNeeded(id: String): Boolean {
        if (!on || !onMetered()) return false
        synchronized(this) { pausedByGuard.add(id) }
        Bridge.call("pause_task", JSONObject().put("id", id))
        Bridge.listener?.onNotice("wifi-paused", "null")
        return true
    }

    @Synchronized
    private fun evaluate() {
        if (!::app.isInitialized) return
        if (on && onMetered()) {
            val running = Tracker.idsToStop()
            if (running.isEmpty()) return
            pausedByGuard.addAll(running)
            running.forEach { Bridge.call("pause_task", JSONObject().put("id", it)) }
            Bridge.listener?.onNotice("wifi-paused", "null")
        } else if (pausedByGuard.isNotEmpty()) {
            val resumable = Tracker.ids { it == "paused" }.filter { it in pausedByGuard }
            pausedByGuard.clear()
            resumable.forEach { Bridge.call("resume_task", JSONObject().put("id", it)) }
        }
    }
}
