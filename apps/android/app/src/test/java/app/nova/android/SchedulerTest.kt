package app.nova.android

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Test
import java.util.Calendar

class SchedulerTest {
    // 2026-12-27 is a Sunday.
    private fun at(day: Int, h: Int, m: Int = 0) = Calendar.getInstance().apply { set(2026, Calendar.DECEMBER, day, h, m, 0); set(Calendar.MILLISECOND, 0) }
    private fun sc(json: String) = JSONObject(json)

    @Test
    fun a_stop_time_past_midnight_belongs_to_the_next_day() {
        val s = sc("""{"on":true,"start":"23:00","stopOn":true,"stop":"07:00","days":[0]}""")
        assertEquals(at(27, 23).timeInMillis, Scheduler.nextStart(s, at(27, 12)))
        assertEquals(at(28, 7).timeInMillis, Scheduler.nextStop(s, at(27, 12)))
        // Already running (Sunday night, after midnight): the stop is still this morning.
        assertEquals(at(28, 7).timeInMillis, Scheduler.nextStop(s, at(28, 1)))
    }

    @Test
    fun a_one_time_schedule_runs_once() {
        val s = sc("""{"on":true,"mode":"once","date":"2026-12-28","start":"02:00","stopOn":true,"stop":"08:00"}""")
        assertNotNull(Scheduler.nextStart(s, at(27, 12)))
        assertNull(Scheduler.nextStart(s, at(28, 3)))
        assertEquals(at(28, 8).timeInMillis, Scheduler.nextStop(s, at(28, 3)))
        assertNull(Scheduler.nextStop(s, at(28, 9)))
    }

    @Test
    fun the_new_schedule_fields_pass_the_bridge_and_bad_ones_do_not() {
        assertNotNull(BridgeGuard.vetSchedules("""[{"id":"a","mode":"once","date":"2026-12-28","tasks":["t1"],"parallel":3,"connections":32,"wifi":true,"retry":false}]"""))
        assertNull(BridgeGuard.vetSchedules("""[{"connections":99}]"""))
        assertNull(BridgeGuard.vetSchedules("""[{"tasks":["../x"]}]"""))
        assertNull(BridgeGuard.vetSchedules("""[{"mode":"hourly"}]"""))
    }

    @Test
    fun untouched_engine_defaults_can_be_saved() {
        val v = BridgeGuard.vet("1", "save_settings", """{"settings":{"chunk_kb":0,"connections":32}}""")
        assert(v is BridgeGuard.Verdict.Pass)
    }
}
