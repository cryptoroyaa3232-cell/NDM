package app.nova.android

import android.content.Context
import org.json.JSONArray
import org.json.JSONObject

/**
 * What the panel buttons and the schedules do. They send real commands to the engine, so the panel is never just a
 * picture.
 *
 *  - Start all: every download that can continue (paused, failed or waiting). A finished one is never started again.
 *  - Stop all: pauses every running download. Partial files are kept, so Resume continues where it stopped.
 *  - Exit: pauses the running downloads, waits briefly for them to settle, stops the service and closes the screen.
 *    No file is deleted.
 *  - A schedule's run: applies its own speed settings, starts its downloads, and puts the old settings back when it
 *    ends (at its stop time, or when nothing of it is running any more).
 */
object Control {
    private const val PREFS = "nova"
    private const val SESSION = "session"

    fun startAll() {
        Tracker.idsToStart().forEach { resume(it) }
    }

    fun stopAll() {
        Tracker.idsToStop().forEach { pause(it) }
    }

    private fun resume(id: String) = Bridge.call("resume_task", JSONObject().put("id", id))
    private fun pause(id: String) = Bridge.call("pause_task", JSONObject().put("id", id))

    private fun prefs(c: Context) = c.applicationContext.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
    private fun session(c: Context): JSONObject? = prefs(c).getString(SESSION, null)?.let { runCatching { JSONObject(it) }.getOrNull() }
    private fun keep(c: Context, s: JSONObject) = prefs(c).edit().putString(SESSION, s.toString()).apply()
    private fun strings(a: JSONArray?): List<String> = if (a == null) emptyList() else (0 until a.length()).map { a.optString(it) }

    /** Runs schedule [sc] now. */
    @Synchronized
    fun runSchedule(c: Context, sc: JSONObject) {
        val app = c.applicationContext
        endSchedule(app, pauseThem = false, mayExit = false)   // two runs never stack their settings
        val chosen = strings(sc.optJSONArray("tasks")).toSet()
        val wanted = if (sc.optBoolean("retry", true)) setOf("paused", "failed", "queued") else setOf("paused", "queued")
        val ids = Tracker.ids { it in wanted }.filter { chosen.isEmpty() || it in chosen }
        val running = Tracker.idsToStop().filter { chosen.isEmpty() || it in chosen }
        if (ids.isEmpty() && running.isEmpty()) return

        val patch = JSONObject()
        sc.optInt("limit", 0).takeIf { it > 0 }?.let { patch.put("speed_limit_kbps", it) }
        sc.optInt("parallel", 0).takeIf { it > 0 }?.let { patch.put("max_concurrent", it) }
        sc.optInt("connections", 0).takeIf { it > 0 }?.let { patch.put("connections", it) }
        keep(app, JSONObject().put("ids", JSONArray(ids + running)).put("after", sc.optString("after", "none")).put("before", JSONObject()))
        NetworkGuard.setScheduleWifiOnly(sc.optBoolean("wifi", false))

        val go = { ids.forEach { resume(it) } }
        if (patch.length() == 0) {
            go()
        } else {
            patchSettings(patch, remember = { before -> session(app)?.let { keep(app, it.put("before", before)) } }, then = go)
        }
    }

    /**
     * Ends the running schedule: its settings are put back. [pauseThem] is the stop time's job; [mayExit] lets
     * "close the app" happen (at the stop time, or when every download of the run is finished or failed).
     */
    @Synchronized
    fun endSchedule(c: Context, pauseThem: Boolean, mayExit: Boolean) {
        val app = c.applicationContext
        val s = session(app) ?: return
        prefs(app).edit().remove(SESSION).apply()
        if (pauseThem) strings(s.optJSONArray("ids")).filter { it in Tracker.idsToStop() }.forEach { pause(it) }
        NetworkGuard.setScheduleWifiOnly(false)
        val before = s.optJSONObject("before")
        if (before != null && before.length() > 0) patchSettings(before)
        if (mayExit && s.optString("after") == "exit") Thread({ exit(app) }, "nova-sched-exit").start()
    }

    /** Called whenever a download changes state: a run with nothing left to do ends by itself. */
    @Synchronized
    fun onQueueChanged(c: Context) {
        val s = session(c) ?: return
        val ids = strings(s.optJSONArray("ids")).toSet()
        val busy = Tracker.idsToStop().any { it in ids && Tracker.statusOf(it) != "queued" }
        if (busy) {
            if (!s.optBoolean("seen")) keep(c, s.put("seen", true))
            return
        }
        if (!s.optBoolean("seen") || NetworkGuard.isHolding()) return
        val waiting = ids.any { Tracker.statusOf(it) == "queued" }
        if (waiting) return
        val allOver = ids.all { Tracker.statusOf(it).let { st -> st == null || st == "done" || st == "failed" } }
        endSchedule(c, pauseThem = false, mayExit = allOver)
    }

    /** Reads the engine's settings, changes [patch]'s fields, saves, then runs [then]. */
    private fun patchSettings(patch: JSONObject, remember: (JSONObject) -> Unit = {}, then: () -> Unit = {}) {
        Tracker.patchSettings { current ->
            val before = JSONObject()
            for (k in patch.keys()) {
                if (current.has(k)) before.put(k, current.get(k))
                current.put(k, patch.get(k))
            }
            remember(before)
            current.remove("effective_download_dir")
            Tracker.afterSaved(then)
            Bridge.call("save_settings", JSONObject().put("settings", current))
        }
    }

    /** Blocks for up to a few seconds: call it from a worker thread. */
    fun exit(c: Context) {
        Tracker.panelEnabled = false
        stopAll()
        var waited = 0
        while (Tracker.snapshot().active > 0 && waited < 3000) {
            Thread.sleep(100)
            waited += 100
        }
        DownloadService.stop(c)
        MainActivity.finishApp()
    }
}
