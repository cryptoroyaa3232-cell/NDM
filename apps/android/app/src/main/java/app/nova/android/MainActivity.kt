package app.nova.android

import android.Manifest
import android.annotation.SuppressLint
import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.BroadcastReceiver
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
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
import android.webkit.WebChromeClient
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.FrameLayout
import android.widget.Toast
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import androidx.core.content.FileProvider
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import org.json.JSONObject
import java.io.ByteArrayInputStream
import java.io.File
import java.lang.ref.WeakReference
import kotlin.concurrent.thread
import java.util.concurrent.atomic.AtomicBoolean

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
    private val updateCheckInFlight = AtomicBoolean(false)
    private val updateCheckPendingManual = AtomicBoolean(false)
    private var updateReceiverRegistered = false
    private val updateAvailableReceiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            if (intent.action != Updates.ACTION_AVAILABLE) return
            val versionCode = intent.getLongExtra(Updates.EXTRA_AVAILABLE_VERSION, 0L)
            val tagName = intent.getStringExtra(Updates.EXTRA_AVAILABLE_TAG) ?: return
            val sizeBytes = intent.getLongExtra(Updates.EXTRA_AVAILABLE_SIZE, 0L)
            if (versionCode <= BuildConfig.VERSION_CODE.toLong() || sizeBytes < 1_000_000L) return
            val payload = JSONObject()
                .put("status", "available")
                .put("manual", false)
                .put("versionCode", versionCode)
                .put("tagName", tagName)
                .put("sizeBytes", sizeBytes)
                .toString()
            js("window.__nova && window.__nova.notice('update-check', ${JSONObject.quote(payload)})")
        }
    }

    @SuppressLint("SetJavaScriptEnabled")
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        current = WeakReference(this)
        WindowCompat.setDecorFitsSystemWindows(window, false)
        web = WebView(this)
        web.setBackgroundColor(Color.TRANSPARENT)
        hardenWebView()
        web.addJavascriptInterface(Host(), "NovaHost")
        web.webChromeClient = object : WebChromeClient() {
            // No pop-up windows: nothing may open a second page that would also get the bridge.
            override fun onCreateWindow(view: WebView?, isDialog: Boolean, isUserGesture: Boolean, resultMsg: android.os.Message?): Boolean = false
        }
        web.webViewClient = object : WebViewClient() {
            /** Only the app's own screens load: any other request (web, files, content://) is answered with an empty 403. */
            override fun shouldInterceptRequest(view: WebView, request: WebResourceRequest): WebResourceResponse? =
                if (BridgeGuard.isAppAsset(request.url.toString())) null
                else WebResourceResponse("text/plain", "utf-8", 403, "Blocked", emptyMap(), ByteArrayInputStream(ByteArray(0)))

            override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean {
                val u = request.url
                // The page itself never navigates; a link the user taps goes to the browser, not into this WebView.
                if (request.hasGesture() && (u.scheme == "http" || u.scheme == "https")) {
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
        handleUpdateIntent(intent)
    }

    /**
     * The page is trusted only while it is the app's own screens. The bridge object cannot tell which frame calls it,
     * so the WebView is closed around it: no file or content access, no mixed content, no pop-ups, and every request
     * for anything but the app's own assets is refused (see `shouldInterceptRequest`); `index.html` also carries a
     * Content-Security-Policy that forbids frames, objects, forms and network connections.
     */
    @SuppressLint("SetJavaScriptEnabled")
    private fun hardenWebView() {
        with(web.settings) {
            javaScriptEnabled = true // the UI is a web page; it is the app's own code
            domStorageEnabled = true // the AI chat history
            allowFileAccess = false // the app's assets (file:///android_asset) still load
            allowContentAccess = false
            @Suppress("DEPRECATION")
            allowFileAccessFromFileURLs = false
            @Suppress("DEPRECATION")
            allowUniversalAccessFromFileURLs = false
            mixedContentMode = WebSettings.MIXED_CONTENT_NEVER_ALLOW
            javaScriptCanOpenWindowsAutomatically = false
            setSupportMultipleWindows(false)
            setGeolocationEnabled(false)
        }
    }

    override fun onStart() {
        super.onStart()
        ContextCompat.registerReceiver(
            this,
            updateAvailableReceiver,
            IntentFilter(Updates.ACTION_AVAILABLE),
            ContextCompat.RECEIVER_NOT_EXPORTED,
        )
        updateReceiverRegistered = true
    }

    override fun onStop() {
        if (updateReceiverRegistered) {
            unregisterReceiver(updateAvailableReceiver)
            updateReceiverRegistered = false
        }
        super.onStop()
    }

    override fun onResume() {
        super.onResume()
        Tracker.panelEnabled = true
        resumePendingUpdateInstall()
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
        web.loadUrl(BridgeGuard.APP_PAGE)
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
        setIntent(intent)
        remember(intent)
        handleUpdateIntent(intent)
    }

    /** A notification tap starts the system installer only after validating the downloaded APK. */
    private fun handleUpdateIntent(i: Intent?) {
        if (i?.action != ACTION_INSTALL_UPDATE) return
        val path = i.getStringExtra(EXTRA_UPDATE_PATH) ?: return
        val versionCode = i.getLongExtra(EXTRA_UPDATE_VERSION_CODE, -1L)
        val prefs = getSharedPreferences(Updates.PREFS, MODE_PRIVATE)
        prefs.edit()
            .putString(KEY_PENDING_UPDATE_PATH, path)
            .putLong(KEY_PENDING_UPDATE_VERSION, versionCode)
            .putBoolean(KEY_WAITING_INSTALL_PERMISSION, false)
            .apply()
        installPendingUpdate()
    }

    private fun resumePendingUpdateInstall() {
        val prefs = getSharedPreferences(Updates.PREFS, MODE_PRIVATE)
        if (!prefs.getBoolean(KEY_WAITING_INSTALL_PERMISSION, false)) return
        if (Build.VERSION.SDK_INT >= 26 && packageManager.canRequestPackageInstalls()) {
            prefs.edit().putBoolean(KEY_WAITING_INSTALL_PERMISSION, false).apply()
            installPendingUpdate()
        }
    }

    private fun installPendingUpdate() {
        val prefs = getSharedPreferences(Updates.PREFS, MODE_PRIVATE)
        val path = prefs.getString(KEY_PENDING_UPDATE_PATH, null) ?: return
        val versionCode = prefs.getLong(KEY_PENDING_UPDATE_VERSION, -1L)
        val apk = File(path)
        if (versionCode <= BuildConfig.VERSION_CODE.toLong() || !UpdateApkVerifier.verify(this, apk, versionCode)) {
            prefs.edit()
                .remove(KEY_PENDING_UPDATE_PATH)
                .remove(KEY_PENDING_UPDATE_VERSION)
                .putBoolean(KEY_WAITING_INSTALL_PERMISSION, false)
                .apply()
            Toast.makeText(this, "فایل به‌روزرسانی معتبر نیست یا با امضای NDM مطابقت ندارد", Toast.LENGTH_LONG).show()
            return
        }

        if (Build.VERSION.SDK_INT >= 26 && !packageManager.canRequestPackageInstalls()) {
            if (prefs.getBoolean(KEY_WAITING_INSTALL_PERMISSION, false)) return
            prefs.edit().putBoolean(KEY_WAITING_INSTALL_PERMISSION, true).apply()
            try {
                val settings = Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:" + packageName))
                startActivityForResult(settings, REQ_INSTALL_PERMISSION)
            } catch (_: Exception) {
                prefs.edit().putBoolean(KEY_WAITING_INSTALL_PERMISSION, false).apply()
                Toast.makeText(this, "اجازه نصب برنامه از NDM را در تنظیمات فعال کن", Toast.LENGTH_LONG).show()
                Updates.notifyReady(this, versionCode, path)
            }
            return
        }

        val uri = try {
            FileProvider.getUriForFile(this, packageName + ".files", apk)
        } catch (_: Exception) {
            Toast.makeText(this, "دسترسی به فایل به‌روزرسانی ممکن نیست", Toast.LENGTH_LONG).show()
            return
        }
        prefs.edit()
            .remove(KEY_PENDING_UPDATE_PATH)
            .remove(KEY_PENDING_UPDATE_VERSION)
            .putBoolean(KEY_WAITING_INSTALL_PERMISSION, false)
            .apply()
        val install = Intent(Intent.ACTION_VIEW)
            .setDataAndType(uri, "application/vnd.android.package-archive")
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        try {
            startActivity(install)
        } catch (_: Exception) {
            Toast.makeText(this, "نصاب اندروید در دسترس نیست", Toast.LENGTH_LONG).show()
            Updates.notifyReady(this, versionCode, apk.absolutePath)
        }
    }

    @Deprecated("Use the system settings result to continue update installation")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        super.onActivityResult(requestCode, resultCode, data)
        if (requestCode != REQ_INSTALL_PERMISSION) return
        val prefs = getSharedPreferences(Updates.PREFS, MODE_PRIVATE)
        prefs.edit().putBoolean(KEY_WAITING_INSTALL_PERMISSION, false).apply()
        if (Build.VERSION.SDK_INT < 26 || packageManager.canRequestPackageInstalls()) {
            installPendingUpdate()
        } else {
            Toast.makeText(this, "برای نصب آپدیت، اجازه نصب برنامه از این منبع را فعال کن", Toast.LENGTH_LONG).show()
            val path = prefs.getString(KEY_PENDING_UPDATE_PATH, null)
            if (!path.isNullOrBlank()) Updates.notifyReady(this, prefs.getLong(KEY_PENDING_UPDATE_VERSION, -1L), path)
        }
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
            // First of all: is this a command that exists, from a caller that may use it, with arguments of the
            // right shape and size? Nothing else in here runs, and nothing reaches the core, unless it is.
            val verdict = BridgeGuard.vet(callId, cmd, args)
            if (verdict is BridgeGuard.Verdict.Refuse) {
                Bridge.onResult(verdict.callId, false, verdict.why.json())
                return
            }
            var call = (verdict as BridgeGuard.Verdict.Pass).call
            val checked = call.args
            // The page never receives a saved key. Only network AI operations need it; key verification
            // always uses the value the user just entered in Settings.
            if (cmd == "ai_chat" || cmd == "ai_link" || cmd == "ai_task" || cmd == "ai_categorize") {
                try {
                    val a = JSONObject(checked.ifBlank { "{}" })
                    if (a.optString("api_key").isBlank()) {
                        val storedKey = SecureStore.load(this@MainActivity)
                        if (storedKey != null) {
                            a.put("api_key", storedKey)
                        } else if (SecureStore.hasStoredCiphertext(this@MainActivity)) {
                            val failure = JSONObject()
                                .put("code", "ai_key_unavailable")
                                .put("message", "The encrypted API key is still stored, but Android Keystore cannot decrypt it. Re-enter a verified key in AI settings; no network error deletes the saved key.")
                                .put("message_fa", "اطلاعات رمزگذاری‌شدهٔ کلید هنوز روی گوشی است، اما Android Keystore نمی‌تواند آن را بخواند. کلید را دوباره در تنظیمات AI وارد و تأیید کن؛ خطاهای شبکه کلید را حذف نمی‌کنند.")
                            Bridge.onResult(callId, false, failure.toString())
                            return
                        }
                    }
                    call = call.withArgs(a.toString())
                } catch (_: Exception) {
                    // Let the validated request reach the normal error path; never clear credentials here.
                }
            }
            // A proxy password typed into the address goes to the Keystore first. If the phone cannot store it
            // securely, the save is refused and the password is not kept anywhere else.
            if (cmd == "save_settings" && !ProxyStore.beforeSave(this@MainActivity, checked)) {
                Bridge.onResult(
                    callId,
                    false,
                    """{"code":"credential_store_failed","message":"The proxy password could not be saved securely, so nothing was saved.","message_fa":"رمز پروکسی به‌صورت امن ذخیره نشد، پس چیزی ذخیره نشد."}""",
                )
                return
            }
            if (cmd == "clear_proxy_credentials") ProxyStore.delete(this@MainActivity)
            // "Remove with file" also removes the copy in Downloads (the engine only knows the private copy).
            if (cmd == "remove_task") {
                try {
                    val a = JSONObject(checked)
                    if (a.optBoolean("delete_file", false)) Publisher.deleteFile(this@MainActivity, a.getString("id"))
                } catch (_: Exception) {
                }
            }
            Bridge.send(call)
        }

        @JavascriptInterface
        fun openFile(id: String, path: String): Boolean {
            if (!BridgeGuard.validId(id)) return false
            return try {
                Publisher.open(this@MainActivity, id)?.let { startActivity(it); return true }
                // Not published (yet): open the copy in the app's own download area, and only there.
                val f = BridgeGuard.fileInside(Backend.privateDir(this@MainActivity), path) ?: return false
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
            if (!BridgeGuard.validId(id)) return false
            return try {
                val own = BridgeGuard.fileInside(Backend.privateDir(this@MainActivity), path)
                val uri = Publisher.uriOf(this@MainActivity, id)
                    ?: own?.let { FileProvider.getUriForFile(this@MainActivity, "$packageName.files", it) }
                    ?: return false
                val name = uri.lastPathSegment ?: own?.name ?: ""
                val send = Intent(Intent.ACTION_SEND).setType(Publisher.mimeOf((own?.name ?: "").ifEmpty { name }))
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

        /** Stores a newly verified API key encrypted in Android Keystore. */
        @JavascriptInterface
        fun aiSaveKey(key: String): Boolean = BridgeGuard.validApiKey(key) && SecureStore.save(this@MainActivity, key.trim())

        /** True only when the encrypted key can be decrypted and used. */
        @JavascriptInterface
        fun aiHasKey(): Boolean = SecureStore.has(this@MainActivity)

        /** True when ciphertext remains but its Keystore key is unavailable; nothing is deleted. */
        @JavascriptInterface
        fun aiKeyNeedsReentry(): Boolean =
            SecureStore.hasStoredCiphertext(this@MainActivity) && !SecureStore.has(this@MainActivity)

        /** Called only after the user confirms the Delete key action in Settings. */
        @JavascriptInterface
        fun aiDeleteKey() {
            SecureStore.delete(this@MainActivity)
        }

        @JavascriptInterface
        fun setSchedule(json: String) {
            // Only a list of known fields of the right types is stored (see BridgeGuard.vetSchedules).
            BridgeGuard.vetSchedules(json)?.let { Scheduler.set(this@MainActivity, it) }
        }

        @JavascriptInterface
        fun setWifiOnly(on: Boolean) {
            NetworkGuard.setWifiOnly(on)
            thread(name = "nova-multi") { MultiNet.policyChanged() }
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

        /** Full speed with the screen off (wake and Wi-Fi locks while something downloads). */
        @JavascriptInterface
        fun setKeepAwake(on: Boolean) {
            getSharedPreferences("nova", Context.MODE_PRIVATE).edit().putBoolean("keep_awake", on).apply()
            main.post { DownloadService.sync(applicationContext, Tracker.snapshot()) }
        }

        /** The multi-network choices (the page keeps the master copy in its settings). */
        @JavascriptInterface
        fun setMulti(json: String) {
            if (json.length <= 2048) thread(name = "nova-multi") { MultiNet.configure(json) }
        }

        /** Which networks exist now, whether a VPN is up, and this month's mobile data used by the feature. */
        @JavascriptInterface
        fun multiInfo(): String = MultiNet.info()

        @JavascriptInterface
        fun watchNetworks(open: Boolean) {
            thread(name = "nova-multi") { MultiNet.watch(open) }
        }

        @JavascriptInterface
        fun continueWithoutVpn() {
            thread(name = "nova-multi") { MultiNet.releaseVpnLock() }
        }

        /** "Run now" on a saved schedule. */
        @JavascriptInterface
        fun runSchedule(id: String): Boolean {
            if (!BridgeGuard.validId(id)) return false
            val sc = Scheduler.find(this@MainActivity, id) ?: return false
            Tracker.panelEnabled = true
            thread(name = "nova-run") { Control.runSchedule(applicationContext, sc) }
            return true
        }

        @JavascriptInterface
        fun exactAlarms(): Boolean = Scheduler.exactAllowed(this@MainActivity)

        @JavascriptInterface
        fun requestExactAlarms() {
            if (Build.VERSION.SDK_INT < 31) return
            main.post {
                try {
                    startActivity(Intent(Settings.ACTION_REQUEST_SCHEDULE_EXACT_ALARM, Uri.parse("package:$packageName")))
                } catch (_: Exception) {
                }
            }
        }

        /** Whether a finished download shows its own notification. */
        @JavascriptInterface
        fun setNotifyDone(on: Boolean) {
            Notices.setNotifyDone(this@MainActivity, on)
        }

        @JavascriptInterface
        fun toast(text: String) {
            val shown = text.take(500)
            main.post { Toast.makeText(this@MainActivity, shown, Toast.LENGTH_LONG).show() }
        }

        @JavascriptInterface
        fun clipboard(): String {
            val cm = getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
            return cm.primaryClip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.coerceToText(this@MainActivity)?.toString() ?: ""
        }

        @JavascriptInterface
        fun copyText(text: String): Boolean {
            if (!BridgeGuard.validText(text, 100_000)) return false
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

        /** Checks GitHub off the UI thread and returns a small status event to the Android page. */
        @JavascriptInterface
        fun checkForUpdates(force: Boolean) {
            if (!updateCheckInFlight.compareAndSet(false, true)) {
                if (force) updateCheckPendingManual.set(true)
                return
            }
            thread(name = "ndm-update-check") {
                var manualCheck = force
                var payload: String
                do {
                    updateCheckPendingManual.set(false)
                    payload = try {
                        val release = if (!manualCheck && Updates.hasFreshCheck(this@MainActivity)) {
                            Updates.cachedRelease(this@MainActivity)
                        } else {
                            Updates.fetchLatestRelease().also {
                                Updates.rememberCheck(this@MainActivity, it)
                            }
                        }
                        val result = JSONObject()
                            .put("status", if (release == null) "current" else "available")
                            .put("manual", manualCheck)
                        if (release != null) {
                            result.put("versionCode", release.versionCode)
                                .put("tagName", release.tagName)
                                .put("sizeBytes", release.sizeBytes)
                        }
                        result.toString()
                    } catch (_: Exception) {
                        JSONObject().put("status", "error").put("manual", manualCheck).toString()
                    }
                    manualCheck = updateCheckPendingManual.get()
                } while (manualCheck)

                updateCheckInFlight.set(false)
                val runPendingManualCheck = updateCheckPendingManual.getAndSet(false)
                js("window.__nova && window.__nova.notice('update-check', ${JSONObject.quote(payload)})")
                if (runPendingManualCheck) checkForUpdates(true)
            }
        }

        /** The page supplies no URL or file path; the native side downloads only the cached validated GitHub APK. */
        @JavascriptInterface
        fun downloadLatestUpdate(): Boolean = Updates.downloadLatest(this@MainActivity)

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
            if (!BridgeGuard.validSaveMode(mode) || !BridgeGuard.validFolderText(base)) return
            Publisher.setConfig(this@MainActivity, mode, base)
        }

        /** A folder for one download only (a path inside Downloads); empty clears it. */
        @JavascriptInterface
        fun setTaskFolder(id: String, sub: String) {
            if (!BridgeGuard.validId(id) || !BridgeGuard.validFolderText(sub)) return
            Publisher.setTaskFolder(this@MainActivity, id, sub)
        }
    }

    companion object {
        const val ACTION_INSTALL_UPDATE = "app.nova.android.INSTALL_UPDATE"
        const val EXTRA_UPDATE_PATH = "update_apk_path"
        const val EXTRA_UPDATE_VERSION_CODE = "update_version_code"
        private const val REQ_NOTIFICATIONS = 7
        private const val REQ_INSTALL_PERMISSION = 8
        private const val KEY_PENDING_UPDATE_PATH = "pending_update_path"
        private const val KEY_PENDING_UPDATE_VERSION = "pending_update_version"
        private const val KEY_WAITING_INSTALL_PERMISSION = "waiting_install_permission"
        private var current: WeakReference<MainActivity>? = null

        /** Closes the screen from outside (the panel's Exit button). */
        fun finishApp() {
            val a = current?.get() ?: return
            Handler(Looper.getMainLooper()).post { a.finishAndRemoveTask() }
        }
    }
}
