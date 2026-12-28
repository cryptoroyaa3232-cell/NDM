package app.nova.android

import android.app.AlarmManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.os.Build
import org.json.JSONArray
import org.json.JSONObject
import java.util.Calendar

/**
 * Schedules (like IDM's). Each one starts downloads at a time, optionally stops them at another, either every week on
 * chosen days or once on one date, with its own speed limit, connection count and so on while it runs
 * ([Control.runSchedule]). The page sends the whole list; Android's alarm clock wakes [ControlReceiver] at each time.
 *
 * Alarms are exact: an inexact alarm can be many minutes late, and Android 12+ does not let it start the foreground
 * service that keeps the downloads alive. Without the exact-alarm right the schedule still runs, only less punctually.
 * Android forgets alarms on reboot, so [BootReceiver] sets them again.
 *
 * A schedule: `{id, name, on, mode: "repeat"|"once", date: "YYYY-MM-DD", start, stopOn, stop,
 * days:[0..6 as Calendar.DAY_OF_WEEK-1], tasks:[id] (empty = all), limit (KB/s), parallel, connections
 * (0 = keep), wifi, retry, after: "none"|"exit"}`.
 */
object Scheduler {
    const val ACTION_START = "app.nova.android.SCHED_START"
    const val ACTION_STOP = "app.nova.android.SCHED_STOP"
    const val EXTRA_ID = "sid"
    private const val PREFS = "nova"
    private const val KEY = "schedules"
    private const val MAX = 8
    private val EVERY_DAY = (0..6).toSet()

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

    fun exactAllowed(c: Context): Boolean =
        Build.VERSION.SDK_INT < 31 || (c.getSystemService(Context.ALARM_SERVICE) as AlarmManager).canScheduleExactAlarms()

    /** (Re)sets every alarm from the saved schedules. Safe to call again and again. */
    fun apply(c: Context) {
        val app = c.applicationContext
        val am = app.getSystemService(Context.ALARM_SERVICE) as AlarmManager
        for (i in 0 until MAX * 2) am.cancel(pending(app, if (i % 2 == 0) ACTION_START else ACTION_STOP, "", 100 + i))
        val exact = exactAllowed(app)
        fun arm(at: Long, p: PendingIntent) {
            if (exact) am.setExactAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, at, p) else am.setAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, at, p)
        }
        val l = list(app)
        for (i in 0 until minOf(l.length(), MAX)) {
            val s = l.getJSONObject(i)
            if (!s.optBoolean("on", false)) continue
            val id = s.optString("id")
            nextStart(s)?.let { arm(it, pending(app, ACTION_START, id, 100 + i * 2)) }
            nextStop(s)?.let { arm(it, pending(app, ACTION_STOP, id, 101 + i * 2)) }
        }
    }

    private fun pending(c: Context, action: String, id: String, code: Int): PendingIntent =
        PendingIntent.getBroadcast(c, code, Intent(c, ControlReceiver::class.java).setAction(action).putExtra(EXTRA_ID, id), PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)

    /** Days the schedule runs, as 0 = Sunday … 6 = Saturday. No list means every day. */
    fun daysOf(s: JSONObject): Set<Int> {
        val a = s.optJSONArray("days") ?: return EVERY_DAY
        val out = HashSet<Int>()
        for (i in 0 until a.length()) out.add(a.optInt(i))
        return if (out.isEmpty()) EVERY_DAY else out
    }

    private fun minutes(hhmm: String): Int {
        val parts = hhmm.split(":")
        val h = parts.getOrNull(0)?.toIntOrNull()?.coerceIn(0, 23) ?: 0
        val m = parts.getOrNull(1)?.toIntOrNull()?.coerceIn(0, 59) ?: 0
        return h * 60 + m
    }

    /** The next time the clock shows [hhmm] ("HH:MM") on one of [days] (0 = Sunday): later today, or a coming day. */
    fun nextMillis(hhmm: String, days: Set<Int> = EVERY_DAY, now: Calendar = Calendar.getInstance()): Long {
        val at = minutes(hhmm)
        val t = now.clone() as Calendar
        t.set(Calendar.HOUR_OF_DAY, at / 60); t.set(Calendar.MINUTE, at % 60); t.set(Calendar.SECOND, 0); t.set(Calendar.MILLISECOND, 0)
        var guard = 0
        while ((t.timeInMillis <= now.timeInMillis || (t.get(Calendar.DAY_OF_WEEK) - 1) !in days) && guard++ < 8) t.add(Calendar.DAY_OF_YEAR, 1)
        return t.timeInMillis
    }

    /** [hhmm] on the date "YYYY-MM-DD" (plus [plusDays]), or null if that is not a date or is already past. */
    private fun onDate(date: String, hhmm: String, plusDays: Int, now: Calendar): Long? {
        val d = date.split("-").mapNotNull { it.toIntOrNull() }
        if (d.size != 3 || d[1] !in 1..12 || d[2] !in 1..31) return null
        val at = minutes(hhmm)
        val t = now.clone() as Calendar
        t.set(d[0], d[1] - 1, d[2], at / 60, at % 60, 0); t.set(Calendar.MILLISECOND, 0)
        t.add(Calendar.DAY_OF_YEAR, plusDays)
        return t.timeInMillis.takeIf { it > now.timeInMillis }
    }

    fun nextStart(s: JSONObject, now: Calendar = Calendar.getInstance()): Long? {
        val start = s.optString("start", "23:00")
        return if (s.optString("mode") == "once") onDate(s.optString("date"), start, 0, now) else nextMillis(start, daysOf(s), now)
    }

    /** A stop time that is not after the start time belongs to the following day (23:00 → 07:00). */
    fun nextStop(s: JSONObject, now: Calendar = Calendar.getInstance()): Long? {
        if (!s.optBoolean("stopOn", false)) return null
        val stop = s.optString("stop", "07:00")
        val overnight = if (minutes(stop) <= minutes(s.optString("start", "23:00"))) 1 else 0
        return if (s.optString("mode") == "once") onDate(s.optString("date"), stop, overnight, now)
        else nextMillis(stop, daysOf(s).map { (it + overnight) % 7 }.toSet(), now)
    }
}
