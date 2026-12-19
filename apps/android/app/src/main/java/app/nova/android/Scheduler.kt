package app.nova.android

import android.app.AlarmManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import org.json.JSONArray
import org.json.JSONObject
import java.util.Calendar

/**
 * Schedules (like IDM's): each has a start time and an optional stop time, the days it runs, a speed limit while it
 * runs, and what happens when the downloads finish. The page sends the whole list; Android's alarm clock wakes
 * [ControlReceiver] at each time, which does what the panel's Start all / Stop all do, then sets the next alarm.
 * Inexact alarms are used on purpose (no exact-alarm permission), so a trigger can be a few minutes late.
 *
 * A schedule: `{id, name, on, start, stopOn, stop, days:[0..6 as Calendar.DAY_OF_WEEK-1], limit (KB/s, 0 = keep), after: "none"|"exit"}`.
 */
object Scheduler {
    const val ACTION_START = "app.nova.android.SCHED_START"
    const val ACTION_STOP = "app.nova.android.SCHED_STOP"
    const val EXTRA_ID = "sid"
    private const val PREFS = "nova"
    private const val KEY = "schedules"
    private const val MAX = 8

    fun set(c: Context, json: String) {
        c.applicationContext.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().putString(KEY, json).apply()
        apply(c)
    }

    fun list(c: Context): JSONArray =
        runCatching { JSONArray(c.applicationContext.getSharedPreferences(PREFS, Context.MODE_PRIVATE).getString(KEY, "[]")) }.getOrDefault(JSONArray())

    fun find(c: Context, id: String): JSONObject? {
        val l = list(c)
        for (i in 0 until l.length()) if (l.getJSONObject(i).optString("id") == id) return l.getJSONObject(i)
        return null
    }

    /** (Re)sets every alarm from the saved schedules. Safe to call again and again. */
    fun apply(c: Context) {
        val app = c.applicationContext
        val am = app.getSystemService(Context.ALARM_SERVICE) as AlarmManager
        for (i in 0 until MAX * 2) am.cancel(pending(app, if (i % 2 == 0) ACTION_START else ACTION_STOP, "", 100 + i))
        val l = list(app)
        for (i in 0 until minOf(l.length(), MAX)) {
            val s = l.getJSONObject(i)
            val id = s.optString("id")
            val days = daysOf(s)
            if (s.optBoolean("on", false)) am.setAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, nextMillis(s.optString("start", "23:00"), days), pending(app, ACTION_START, id, 100 + i * 2))
            if (s.optBoolean("on", false) && s.optBoolean("stopOn", false)) am.setAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, nextMillis(s.optString("stop", "07:00"), days), pending(app, ACTION_STOP, id, 101 + i * 2))
        }
    }

    private fun pending(c: Context, action: String, id: String, code: Int): PendingIntent =
        PendingIntent.getBroadcast(c, code, Intent(c, ControlReceiver::class.java).setAction(action).putExtra(EXTRA_ID, id), PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)

    /** Days the schedule runs, as 0 = Sunday … 6 = Saturday. No list means every day. */
    fun daysOf(s: JSONObject): Set<Int> {
        val a = s.optJSONArray("days") ?: return (0..6).toSet()
        val out = HashSet<Int>()
        for (i in 0 until a.length()) out.add(a.optInt(i))
        return if (out.isEmpty()) (0..6).toSet() else out
    }

    /** The next time the clock shows [hhmm] ("HH:MM") on one of [days] (0 = Sunday): later today, or a coming day. */
    fun nextMillis(hhmm: String, days: Set<Int> = (0..6).toSet(), now: Calendar = Calendar.getInstance()): Long {
        val parts = hhmm.split(":")
        val h = parts.getOrNull(0)?.toIntOrNull()?.coerceIn(0, 23) ?: 0
        val m = parts.getOrNull(1)?.toIntOrNull()?.coerceIn(0, 59) ?: 0
        val t = now.clone() as Calendar
        t.set(Calendar.HOUR_OF_DAY, h); t.set(Calendar.MINUTE, m); t.set(Calendar.SECOND, 0); t.set(Calendar.MILLISECOND, 0)
        var guard = 0
        while ((t.timeInMillis <= now.timeInMillis || (t.get(Calendar.DAY_OF_WEEK) - 1) !in days) && guard++ < 8) t.add(Calendar.DAY_OF_YEAR, 1)
        return t.timeInMillis
    }
}
