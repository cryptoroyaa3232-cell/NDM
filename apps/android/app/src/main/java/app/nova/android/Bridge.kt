package app.nova.android

import org.json.JSONObject

/**
 * The link to the Rust backend (`nova-app-core`, the same queue the Windows app uses).
 * The web UI calls [invoke]; answers and events come back through [onResult] / [onEvent], which Rust calls from its
 * own threads. Calls whose id starts with `k:` are Kotlin's own (the notification panel asks the engine for its list
 * that way) and never reach the page.
 */
object Bridge {
    interface Listener {
        fun onResult(callId: String, ok: Boolean, json: String)
        fun onEvent(name: String, json: String)
        fun onNotice(name: String, json: String)
    }

    @Volatile
    var listener: Listener? = null

    init {
        System.loadLibrary("nova_android")
    }

    @JvmStatic external fun start(dataDir: String, downloadsDir: String): Boolean

    @JvmStatic external fun invoke(callId: String, cmd: String, args: String)

    @JvmStatic external fun resumeInterrupted(): Int

    private var kSeq = 0L

    /** A command sent by Kotlin itself. */
    @Synchronized
    fun call(cmd: String, args: JSONObject? = null) {
        kSeq++
        invoke("k:$cmd:$kSeq", cmd, args?.toString() ?: "null")
    }

    @JvmStatic
    fun onResult(callId: String, ok: Boolean, json: String) {
        if (callId.startsWith("k:")) {
            Tracker.onResult(callId.split(":")[1], ok, json)
            return
        }
        listener?.onResult(callId, ok, json)
    }

    @JvmStatic
    fun onEvent(name: String, json: String) {
        Tracker.onEvent(name, json)
        listener?.onEvent(name, json)
    }
}
