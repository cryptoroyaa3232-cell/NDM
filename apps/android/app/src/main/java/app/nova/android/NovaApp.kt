package app.nova.android

import android.app.Application

class NovaApp : Application() {
    override fun onCreate() {
        super.onCreate()
        instance = this
        Notices.ensureChannels(this)
        Updates.ensureChannel(this)
        Updates.schedule(this)
    }

    companion object {
        lateinit var instance: NovaApp
            private set
    }
}
