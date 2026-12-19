package app.nova.android

import android.Manifest
import android.annotation.SuppressLint
import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Color
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import android.webkit.JavascriptInterface
import android.webkit.MimeTypeMap
import android.webkit.WebResourceRequest
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.FrameLayout
import android.widget.Toast
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.FileProvider
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import org.json.JSONObject
import java.io.File
import java.lang.ref.WeakReference
import kotlin.concurrent.thread

/**
 * Hosts the Android screens (`assets/ui/index.html`, the Android-only web UI) in a WebView. Commands go to the Rust
 * backend through [Bridge]; the page reaches it with `android-shim.js`.
 *
 * It asks for no storage permission at all. The notification permission is requested only when the page asks for it
 * (after the first download is added, with an explanation), never at start-up.
 */
class MainActivity : Activity(), Bridge.Listener {
    private lateinit var web: WebView
    private val main = Handler(Looper.getMainLooper())
    private var pageReady = false
    private var pendingUrl: String? = null
    private var started = false

    @SuppressLint("SetJavaScriptEnabled")
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        current = WeakReference(this)
        WindowCompat.setDecorFitsSystemWindows(window, false)
        web = WebView(this)
        web.setBackgroundColor(Color.TRANSPARENT)
        web.settings.javaScriptEnabled = true
        web.settings.domStorageEnabled = true
        web.addJavascriptInterface(Host(), "NovaHost")
        web.webViewClient = object : WebViewClient() {
            override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean {
                val u = request.url
                if (u.scheme == "http" || u.scheme == "https") {
                    try {
                        startActivity(Intent(Intent.ACTION_VIEW, u))
                    } catch (_: ActivityNotFoundException) {
                    }
                }
                return true
            }

            override fun onPageFinished(view: WebView, url: String) {
                pageReady = true
                pendingUrl?.let { deliver(it) }
                pendingUrl = null
            }
        }
        val root = FrameLayout(this)
        root.addView(web, FrameLayout.LayoutParams(FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT))
        setContentView(root)
        ViewCompat.setOnApplyWindowInsetsListener(root) { v, insets ->
            val bars = insets.getInsets(WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.ime())
            v.setPadding(bars.left, bars.top, bars.right, bars.bottom)
            WindowInsetsCompat.CONSUMED
        }
        remember(intent)
    }

    override fun onResume() {
        super.onResume()
        Tracker.panelEnabled = true
        if (!started) startBackend() else if (Tracker.isAttached) Tracker.refresh()
        js("window.__nova && window.__nova.notice('notifications', null)")
    }

    private fun startBackend() {
        if (!Backend.ensureStarted(this)) {
            Toast.makeText(this, R.string.engine_error, Toast.LENGTH_LONG).show()
            return
        }
        started = true
        Bridge.listener = this
        web.loadUrl("file:///android_asset/ui/index.html")
        Bridge.resumeInterrupted()
    }

    /** Light/dark follows the phone: the page is told on every change (and asks at start). */
    override fun onConfigurationChanged(newConfig: android.content.res.Configuration) {
        super.onConfigurationChanged(newConfig)
        js("window.__nova && window.__nova.notice('theme', null)")
    }

    private fun systemDark(): Boolean =
        (resources.configuration.uiMode and android.content.res.Configuration.UI_MODE_NIGHT_MASK) == android.content.res.Configuration.UI_MODE_NIGHT_YES

    /** Dark icons on a light page and light icons on a dark one, for the status and navigation bars. */
    private fun applyBars(dark: Boolean) {
        if (Build.VERSION.SDK_INT >= 30) {
            val mask = android.view.WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS or android.view.WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS
            window.insetsController?.setSystemBarsAppearance(if (dark) 0 else mask, mask)
        } else {
            @Suppress("DEPRECATION")
            window.decorView.systemUiVisibility = if (dark) 0 else (android.view.View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR or android.view.View.SYSTEM_UI_FLAG_LIGHT_NAVIGATION_BAR)
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        remember(intent)
    }

    /** A link shared to Nova ("Share" or a tapped link) opens the add dialog with it filled in. */
    private fun remember(i: Intent?) {
        val text = when (i?.action) {
            Intent.ACTION_SEND -> i.getStringExtra(Intent.EXTRA_TEXT)
            Intent.ACTION_VIEW -> i.dataString
            else -> null
        } ?: return
        val link = Regex("https?://\\S+").find(text)?.value ?: return
        if (pageReady) deliver(link) else pendingUrl = link
    }

    private fun deliver(url: String) = js("window.__nova && window.__nova.openUrl(${JSONObject.quote(url)})")

    private fun js(code: String) {
        main.post { if (::web.isInitialized) web.evaluateJavascript(code, null) }
    }

    override fun onResult(callId: String, ok: Boolean, json: String) =
        js("window.__nova.result(${JSONObject.quote(callId)},$ok,${JSONObject.quote(json)})")

    override fun onEvent(name: String, json: String) =
        js("window.__nova.event(${JSONObject.quote(name)},${JSONObject.quote(json)})")

    override fun onNotice(name: String, json: String) =
        js("window.__nova.notice(${JSONObject.quote(name)},${JSONObject.quote(json)})")

    /** Back closes the topmost dialog or sub-page first (the page decides); with nothing open it goes to the background. */
    @Deprecated("Back closes an open dialog first, then sends the app to the background")
    override fun onBackPressed() {
        web.evaluateJavascript("window.__nova ? window.__nova.back() : false") { r ->
            if (r != "true") moveTaskToBack(true)
        }
    }

    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<out String>, grantResults: IntArray) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        if (requestCode == REQ_NOTIFICATIONS) {
            js("window.__nova && window.__nova.notice('notifications', null)")
            if (Tracker.isAttached) Tracker.refresh()
        }
    }

    override fun onDestroy() {
        if (Bridge.listener === this) Bridge.listener = null
        if (current?.get() === this) current = null
        web.removeJavascriptInterface("NovaHost")
        web.destroy()
        super.onDestroy()
    }

    private fun notificationsAllowed(): Boolean {
        if (Build.VERSION.SDK_INT >= 33 && checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) return false
        return NotificationManagerCompat.from(this).areNotificationsEnabled()
    }

    private fun openNotificationSettings() {
        try {
            startActivity(Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS).putExtra(Settings.EXTRA_APP_PACKAGE, packageName))
        } catch (_: Exception) {
        }
    }

    /** What the page may ask of the phone. Called on a background thread. */
    private inner class Host {
        @JavascriptInterface
        fun invoke(callId: String, cmd: String, args: String) {
            // "Remove with file" also removes the copy in Downloads (the engine only knows the private copy).
            var send = args
            // AI calls get the key from the secure store here; the page never holds it after saving.
            if (cmd.startsWith("ai_") && cmd != "ai_cancel" && cmd != "ai_duplicates" && cmd != "ai_link_signals") {
                try {
                    val a = JSONObject(args.ifBlank { "{}" })
                    if (a.optString("api_key").isBlank()) SecureStore.load(this@MainActivity)?.let { a.put("api_key", it) }
                    send = a.toString()
                } catch (_: Exception) {
                }
            }
            if (cmd == "remove_task") {
                try {
                    val a = JSONObject(args)
                    if (a.optBoolean("delete_file", false)) Publisher.deleteFile(this@MainActivity, a.getString("id"))
                } catch (_: Exception) {
                }
            }
            Bridge.invoke(callId, cmd, send)
        }

        @JavascriptInterface
        fun openFile(id: String, path: String): Boolean {
            return try {
                Publisher.open(this@MainActivity, id)?.let { startActivity(it); return true }
                // Not published (yet): open the copy in the app's own area.
                val f = File(path)
                if (!f.isFile) return false
                val uri = FileProvider.getUriForFile(this@MainActivity, "$packageName.files", f)
                val mime = MimeTypeMap.getSingleton().getMimeTypeFromExtension(f.extension.lowercase()) ?: "*/*"
                val view = Intent(Intent.ACTION_VIEW).setDataAndType(uri, mime).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                startActivity(Intent.createChooser(view, f.name))
                true
            } catch (_: Exception) {
                false
            }
        }

        /** Android's share sheet for a finished file (send it to a chat, another app, a nearby phone…). */
        @JavascriptInterface
        fun shareFile(id: String, path: String): Boolean {
            return try {
                val uri = Publisher.uriOf(this@MainActivity, id)
                    ?: File(path).takeIf { it.isFile }?.let { FileProvider.getUriForFile(this@MainActivity, "$packageName.files", it) }
                    ?: return false
                val name = uri.lastPathSegment ?: File(path).name
                val send = Intent(Intent.ACTION_SEND).setType(Publisher.mimeOf(File(path).name.ifEmpty { name }))
                    .putExtra(Intent.EXTRA_STREAM, uri).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                startActivity(Intent.createChooser(send, null))
                true
            } catch (_: Exception) {
                false
            }
        }

        /** Opens Android's own Downloads app where the finished files are. */
        @JavascriptInterface
        fun openDownloads(): Boolean = try {
            startActivity(Intent(android.app.DownloadManager.ACTION_VIEW_DOWNLOADS).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
            true
        } catch (_: Exception) {
            false
        }

        /** Stores the API key encrypted in the Android Keystore. False if the phone could not do it. */
        @JavascriptInterface
        fun aiSaveKey(key: String): Boolean = key.trim().length >= 8 && SecureStore.save(this@MainActivity, key.trim())

        @JavascriptInterface
        fun aiHasKey(): Boolean = SecureStore.has(this@MainActivity)

        @JavascriptInterface
        fun aiDeleteKey() {
            SecureStore.delete(this@MainActivity)
        }

        @JavascriptInterface
        fun setSchedule(json: String) {
            Scheduler.set(this@MainActivity, json)
        }

        @JavascriptInterface
        fun setWifiOnly(on: Boolean) {
            NetworkGuard.setWifiOnly(on)
        }

        @JavascriptInterface
        fun isDark(): Boolean = this@MainActivity.systemDark()

        /** The page tells which theme it shows, so the system bars can match it. */
        @JavascriptInterface
        fun setBars(dark: Boolean) {
            main.post { applyBars(dark) }
        }

        /** Keeps the screen on while the app is open (the window flag needs no permission). */
        @JavascriptInterface
        fun setKeepScreenOn(on: Boolean) {
            main.post { if (on) window.addFlags(android.view.WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON) else window.clearFlags(android.view.WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON) }
        }

        /** Whether a finished download shows its own notification. */
        @JavascriptInterface
        fun setNotifyDone(on: Boolean) {
            Notices.setNotifyDone(this@MainActivity, on)
        }

        @JavascriptInterface
        fun toast(text: String) {
            main.post { Toast.makeText(this@MainActivity, text, Toast.LENGTH_LONG).show() }
        }

        @JavascriptInterface
        fun clipboard(): String {
            val cm = getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
            return cm.primaryClip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.coerceToText(this@MainActivity)?.toString() ?: ""
        }

        @JavascriptInterface
        fun copyText(text: String): Boolean {
            main.post {
                val cm = getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                cm.setPrimaryClip(ClipData.newPlainText("Nova", text))
            }
            return true
        }

        @JavascriptInterface
        fun notificationsAllowed(): Boolean = this@MainActivity.notificationsAllowed()

        /** Android 13+: the system permission prompt once; afterwards (or when blocked) the app's notification settings. */
        @JavascriptInterface
        fun requestNotifications() {
            main.post {
                val prefs = getSharedPreferences("nova", Context.MODE_PRIVATE)
                if (Build.VERSION.SDK_INT >= 33 &&
                    checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED &&
                    !prefs.getBoolean("asked_notifications", false)
                ) {
                    prefs.edit().putBoolean("asked_notifications", true).apply()
                    requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), REQ_NOTIFICATIONS)
                } else {
                    openNotificationSettings()
                }
            }
        }

        @JavascriptInterface
        fun openNotificationSettings() {
            main.post { this@MainActivity.openNotificationSettings() }
        }

        /** Pauses the running downloads (progress is kept), stops the service and closes the app. */
        @JavascriptInterface
        fun exitApp() {
            thread(name = "nova-exit") { Control.exit(applicationContext) }
        }

        @JavascriptInterface
        fun published(): String = Publisher.mapJson(this@MainActivity)

        @JavascriptInterface
        fun version(): String = try {
            packageManager.getPackageInfo(packageName, 0).versionName ?: ""
        } catch (_: Exception) {
            ""
        }

        @JavascriptInterface
        fun publicFolder(): String = Publisher.defaultFolder(this@MainActivity)

        /** How finished files are organized: "single" or "type" (a folder per kind), inside Download/<base>. */
        @JavascriptInterface
        fun setSaveConfig(mode: String, base: String) {
            Publisher.setConfig(this@MainActivity, mode, base)
        }

        /** A folder for one download only (a path inside Downloads); empty clears it. */
        @JavascriptInterface
        fun setTaskFolder(id: String, sub: String) {
            Publisher.setTaskFolder(this@MainActivity, id, sub)
        }
    }

    companion object {
        private const val REQ_NOTIFICATIONS = 7
        private var current: WeakReference<MainActivity>? = null

        /** Closes the screen from outside (the panel's Exit button). */
        fun finishApp() {
            val a = current?.get() ?: return
            Handler(Looper.getMainLooper()).post { a.finishAndRemoveTask() }
        }
    }
}
