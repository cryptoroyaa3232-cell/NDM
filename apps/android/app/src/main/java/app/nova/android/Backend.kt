package app.nova.android

import android.content.Context
import android.os.Environment
import java.io.File

/**
 * Starts the Rust engine from anywhere (the Activity, the foreground service, a notification button) and says where
 * files live.
 *
 * A running download is written to the app's own area, `getExternalFilesDir(DIRECTORY_DOWNLOADS)`, which needs no
 * permission. When it is complete [Publisher] places it in the public `Download/Nova download manager` folder through
 * MediaStore, which also needs no "all files access".
 */
object Backend {
    /** Shown to the user; the real location is `Environment.DIRECTORY_DOWNLOADS/Nova download manager`. */
    const val PUBLIC_FOLDER = "Download/Nova download manager"
    const val PUBLIC_SUBFOLDER = "Nova download manager"

    fun privateDir(c: Context): File {
        val dir = c.getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS) ?: File(c.filesDir, "downloads")
        dir.mkdirs()
        return dir
    }

    @Volatile
    private var attached = false

    /** Safe to call many times. Returns false when the engine could not start. */
    @Synchronized
    fun ensureStarted(c: Context): Boolean {
        val app = c.applicationContext
        // FFmpeg, when the APK ships it, sits among the native libraries.
        val ok = Bridge.start(File(app.filesDir, "data").absolutePath, privateDir(app).absolutePath, app.applicationInfo.nativeLibraryDir ?: "")
        if (ok && !attached) {
            attached = true
            // The proxy password goes from the Keystore into the core's memory for this session.
            ProxyStore.restore(app)
            Tracker.attach(app)
            NetworkGuard.init(app)
            MultiNet.init(app)
            Scheduler.apply(app)
        }
        return ok
    }
}
