package app.nova.android

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent

/** Android drops every alarm on reboot, app update or clock change; this sets the schedules' alarms again. */
class BootReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        when (intent.action) {
            Intent.ACTION_BOOT_COMPLETED, Intent.ACTION_MY_PACKAGE_REPLACED, Intent.ACTION_TIME_CHANGED, Intent.ACTION_TIMEZONE_CHANGED,
            "android.app.action.SCHEDULE_EXACT_ALARM_PERMISSION_STATE_CHANGED",
            -> Scheduler.apply(context)
        }
    }
}
