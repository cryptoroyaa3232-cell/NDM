package app.nova.android

import android.content.Context
import org.json.JSONObject

/**
 * What the three panel buttons do. They send real commands to the engine, so the panel is never just a picture.
 *
 *  - Start all: every download that can continue (paused, failed or waiting). A finished one is never started again.
 *  - Stop all: pauses every running download. Partial files are kept, so Resume continues where it stopped.
 *  - Exit: pauses the running downloads, waits briefly for them to settle, stops the service and closes the screen.
 *    No file is deleted.
 */
object Control {
    fun startAll() {
        Tracker.idsToStart().forEach { Bridge.call("resume_task", JSONObject().put("id", it)) }
    }

    fun stopAll() {
        Tracker.idsToStop().forEach { Bridge.call("pause_task", JSONObject().put("id", it)) }
    }

    private const val PREFS = "nova"

    /** Sets the speed limit for a schedule's run and remembers the old one (read from the engine) to put back later. */
    fun setLimit(c: Context, kbps: Int) {
        Tracker.afterSettings = { current ->
            val p = c.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
            if (!p.contains("limit_before")) p.edit().putInt("limit_before", current.optInt("speed_limit_kbps", 0)).apply()
            writeLimit(current, kbps)
        }
        Bridge.call("get_settings")
    }

    fun restoreLimit(c: Context) {
        val p = c.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        if (!p.contains("limit_before")) return
        val before = p.getInt("limit_before", 0)
        p.edit().remove("limit_before").apply()
        Tracker.afterSettings = { current -> writeLimit(current, before) }
        Bridge.call("get_settings")
    }

    private fun writeLimit(current: JSONObject, kbps: Int) {
        current.remove("effective_download_dir")
        current.put("speed_limit_kbps", kbps)
        Bridge.call("save_settings", JSONObject().put("settings", current))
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
