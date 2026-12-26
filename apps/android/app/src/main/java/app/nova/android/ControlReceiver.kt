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
                        Tracker.panelEnabled = true
                        Control.startAll()
                        sc?.optInt("limit", 0)?.takeIf { it > 0 }?.let { Control.setLimit(app, it) }
                        Scheduler.apply(app)   // next run
                    }
                    Scheduler.ACTION_STOP -> {
                        val sc = Scheduler.find(app, intent.getStringExtra(Scheduler.EXTRA_ID) ?: "")
                        Control.stopAll()
                        if ((sc?.optInt("limit", 0) ?: 0) > 0) Control.restoreLimit(app)
                        Scheduler.apply(app)
                        if (sc?.optString("after") == "exit") Control.exit(app)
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
