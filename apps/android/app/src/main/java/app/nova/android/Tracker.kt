package app.nova.android

import android.content.Context
import android.os.Handler
import android.os.Looper
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.util.concurrent.Executors

/** What the notification panel shows, read from the engine's real list of downloads. */
data class Snapshot(
    val queue: Int,
    val finished: Int,
    val active: Int,
    val speed: Long,
    /** Overall progress of the running downloads, 0..100. */
    val percent: Int = 0,
    /** True while the size of the running downloads is not known yet: the bar then animates by itself. */
    val indeterminate: Boolean = false,
)

/**
 * Follows every download the engine knows, so the foreground service, the notification panel and the "finished"
 * notifications work with or without the screen. It starts from the engine's own list (`list_tasks`) and is then kept
 * up to date by `task-updated` / `task-removed`.
 *
 * Queue = every download that is not done; Finished = done.
 */
object Tracker {
    private val status = HashMap<String, String>()
    private val speed = HashMap<String, Long>()
    private val done = HashMap<String, Long>()     // bytes received, for the running downloads
    private val size = HashMap<String, Long>()     // their total size (0 = unknown)
    private val worker = Executors.newSingleThreadExecutor()
    private val main = Handler(Looper.getMainLooper())
    private lateinit var app: Context
    private var lastSync = 0L
    private var syncQueued = false
    private val failedOnce = HashSet<String>()

    /** True once the engine's list of downloads has arrived. */
    @Volatile
    var loaded = false
        private set

    /** Waits (on a worker thread) until the list is known, or the time is up. */
    fun awaitLoaded(maxMs: Long) {
        var waited = 0L
        while (!loaded && waited < maxMs) {
            Thread.sleep(50)
            waited += 50
        }
    }

    /** False after the user pressed Exit, until the app is opened again. */
    @Volatile
    var panelEnabled = true

    val isAttached get() = ::app.isInitialized

    fun attach(context: Context) {
        app = context.applicationContext
        refresh()
    }

    /** Asks the engine for its list again; the answer arrives in [onResult]. */
    fun refresh() = Bridge.call("list_tasks")

    private fun isActive(s: String) = s == "queued" || s == "downloading" || s == "muxing" || s == "validating"

    @Synchronized
    fun snapshot(): Snapshot {
        var active = 0
        var finished = 0
        var got = 0L
        var all = 0L
        var unknown = false
        for ((id, s) in status) {
            if (s == "done") finished++
            if (isActive(s)) {
                active++
                val total = size[id] ?: 0L
                if (total > 0) { got += (done[id] ?: 0L).coerceAtMost(total); all += total } else unknown = true
            }
        }
        val percent = if (all > 0) ((got * 100) / all).toInt().coerceIn(0, 100) else 0
        return Snapshot(status.size - finished, finished, active, speed.values.sum(), percent, active > 0 && (all == 0L || unknown && percent == 0))
    }

    @Synchronized
    fun ids(predicate: (String) -> Boolean): List<String> = status.filterValues(predicate).keys.toList()

    fun idsToStart() = ids { it == "paused" || it == "failed" || it == "queued" }

    fun idsToStop() = ids { isActive(it) }

    /** What schedules wait for: the engine's settings, and then the answer to saving them. */
    private val settingsReaders = ArrayList<(JSONObject) -> Unit>()
    private val savedWaiters = ArrayList<() -> Unit>()

    fun patchSettings(change: (JSONObject) -> Unit) {
        synchronized(this) { settingsReaders.add(change) }
        Bridge.call("get_settings")
    }

    @Synchronized
    fun afterSaved(then: () -> Unit) {
        savedWaiters.add(then)
    }

    @Synchronized
    fun statusOf(id: String): String? = status[id]

    /** Brings the service and the panel up to date now. */
    fun resync() = schedule(force = true)

    @Synchronized
    fun onResult(cmd: String, ok: Boolean, json: String) {
        if (cmd == "route_usage") {
            if (ok) worker.execute { MultiNet.onUsage(json) }
            return
        }
        if (cmd == "get_settings") {
            val waiting = settingsReaders.toList()
            settingsReaders.clear()
            if (ok) worker.execute { waiting.forEach { change -> runCatching { change(JSONObject(json)) } } }
            return
        }
        if (cmd == "save_settings") {
            val waiting = savedWaiters.toList()
            savedWaiters.clear()
            worker.execute {
                waiting.forEach { it() }
                // The open screen holds a copy of the settings: it has to read them again.
                Bridge.listener?.onNotice("settings", "null")
            }
            return
        }
        if (!ok || cmd != "list_tasks") return
        try {
            val list = JSONArray(json)
            status.clear()
            speed.clear(); done.clear(); size.clear()
            loaded = true
            val pending = ArrayList<JSONObject>()
            for (i in 0 until list.length()) {
                val t = list.getJSONObject(i)
                val id = t.getString("id")
                status[id] = t.getString("status")
                if (isActive(status[id]!!)) { speed[id] = t.optLong("speed", 0); done[id] = t.optLong("downloaded", 0); size[id] = t.optLong("total", 0) }
                if (t.getString("status") == "done") pending.add(t)
            }
            // A download that finished while the app was being closed still has to reach the public folder.
            worker.execute { pending.forEach { publishIfNeeded(it, notify = false) } }
        } catch (_: Exception) {
            return
        }
        schedule(force = true)
    }

    @Synchronized
    fun onEvent(name: String, json: String) {
        if (!::app.isInitialized) return
        var finishedNow: JSONObject? = null
        var changed = false
        try {
            when (name) {
                "task-removed" -> {
                    changed = true
                    val id = JSONObject("{\"v\":$json}").getString("v")
                    status.remove(id)
                    speed.remove(id); done.remove(id); size.remove(id)
                    Publisher.forget(app, id)
                }
                "task-updated" -> {
                    val t = JSONObject(json)
                    val id = t.getString("id")
                    val s = t.getString("status")
                    val before = status[id]
                    status[id] = s
                    changed = before != s
                    if (isActive(s)) { speed[id] = t.optLong("speed", 0); done[id] = t.optLong("downloaded", 0); size[id] = t.optLong("total", 0) } else { speed.remove(id); done.remove(id); size.remove(id) }
                    if (s == "done" && before != null && before != "done") finishedNow = t
                    if (before == null && isActive(s)) worker.execute { NetworkGuard.holdIfNeeded(id) }
                }
                else -> return
            }
        } catch (_: Exception) {
            return
        }
        finishedNow?.let { t -> worker.execute { publishIfNeeded(t, notify = true) } }
        if (changed) worker.execute { Control.onQueueChanged(app) }
        // Counts change when a download starts or ends; progress ticks only refresh the speed, at most once a second.
        schedule(force = changed)
    }

    /** Copies a finished file into `Download/Nova download manager`; reports a failure instead of hiding it. */
    private fun publishIfNeeded(t: JSONObject, notify: Boolean) {
        val id = t.getString("id")
        val title = t.optString("title")
        val dest = File(t.optString("dest"))
        if (Publisher.has(app, id)) return
        // Only files in the app's own area are moved; anything else (an older version's folder) is left alone.
        val inPrivate = try { dest.canonicalPath.startsWith(Backend.privateDir(app).canonicalPath) } catch (_: Exception) { false }
        if (!inPrivate || !dest.isFile) return
        when (val r = Publisher.publish(app, id, dest)) {
            is Publisher.Result.Ok -> {
                Bridge.listener?.onEvent("task-published", JSONObject().put("id", id).put("path", r.path).put("name", r.name).toString())
                if (notify) Notices.done(app, id.hashCode(), title)
            }
            is Publisher.Result.Failed -> {
                synchronized(this) { if (!failedOnce.add(id)) return }
                Bridge.listener?.onNotice("publish-failed", JSONObject().put("id", id).put("name", title).put("reason", r.reason).toString())
                Notices.publishFailed(app, id.hashCode(), title)
            }
        }
    }

    /** Updates the panel: at once for a real change, otherwise at most once a second. */
    @Synchronized
    private fun schedule(force: Boolean) {
        if (!::app.isInitialized) return
        val now = System.currentTimeMillis()
        if (force || now - lastSync >= 1000) {
            lastSync = now
            main.post { DownloadService.sync(app, snapshot()) }
        } else if (!syncQueued) {
            syncQueued = true
            main.postDelayed({
                synchronized(this) { syncQueued = false; lastSync = System.currentTimeMillis() }
                DownloadService.sync(app, snapshot())
            }, 1000 - (now - lastSync))
        }
    }
}
