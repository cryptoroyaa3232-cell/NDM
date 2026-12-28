package app.nova.android

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import kotlin.concurrent.thread

/** Receives the panel's Start all / Stop all / Exit buttons, and puts the panel back if it is swiped away. */
class ControlReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val action = intent.action ?: return
        val pending = goAsync()
        val app = context.applicationContext
        thread(name = "nova-panel") {
            try {
                if (!Backend.ensureStarted(app)) return@thread
                Tracker.awaitLoaded(2500)   // the engine's list must be known before "all" means anything
                when (action) {
                    Scheduler.ACTION_START -> {
                        val sc = Scheduler.find(app, intent.getStringExtra(Scheduler.EXTRA_ID) ?: "")
                        if (sc != null && sc.optBoolean("on")) {
                            Tracker.panelEnabled = true
                            // Now, while the alarm still allows a foreground service to be started from the background.
                            DownloadService.hold(app)
                            Control.runSchedule(app, sc)
                            var waited = 0
                            while (Tracker.snapshot().active == 0 && waited < 4000) { Thread.sleep(100); waited += 100 }
                            Tracker.resync()
                        }
                        Scheduler.apply(app)   // next run
                    }
                    Scheduler.ACTION_STOP -> {
                        val sc = Scheduler.find(app, intent.getStringExtra(Scheduler.EXTRA_ID) ?: "")
                        Control.endSchedule(app, pauseThem = true, mayExit = true)
                        // A run that already ended by itself may still have to close the app at the stop time.
                        if (sc?.optString("after") == "exit") Control.exit(app)
                        Scheduler.apply(app)
                    }
                    Notices.ACTION_START_ALL -> {
                        Tracker.panelEnabled = true
                        Control.startAll()
                    }
                    Notices.ACTION_STOP_ALL -> Control.stopAll()
                    Notices.ACTION_EXIT -> Control.exit(app)
                    Notices.ACTION_DISMISSED -> if (Tracker.panelEnabled) Notices.postPanel(app, Tracker.snapshot())
                }
            } finally {
                pending.finish()
            }
        }
    }
}
