package app.nova.android

import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.os.Build
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.work.BackoffPolicy
import androidx.work.Constraints
import androidx.work.ExistingPeriodicWorkPolicy
import androidx.work.ExistingWorkPolicy
import androidx.work.NetworkType
import androidx.work.OneTimeWorkRequestBuilder
import androidx.work.PeriodicWorkRequestBuilder
import androidx.work.WorkManager
import androidx.work.Worker
import androidx.work.WorkerParameters
import java.net.HttpURLConnection
import java.net.URL
import java.util.concurrent.TimeUnit

object Updates {
    const val PREFS = "nova_updates"
    const val CHANNEL_ID = "ndm_updates"
    const val NOTIFICATION_AVAILABLE = 6101
    const val NOTIFICATION_READY = 6102
    const val NOTIFICATION_FAILED = 6103
    const val ACTION_DOWNLOAD = "app.nova.android.DOWNLOAD_UPDATE"
    const val ACTION_AVAILABLE = "app.nova.android.UPDATE_AVAILABLE"
    const val EXTRA_AVAILABLE_VERSION = "available_update_version_code"
    const val EXTRA_AVAILABLE_TAG = "available_update_tag"
    const val EXTRA_AVAILABLE_SIZE = "available_update_size"

    const val EXTRA_URL = "github_apk_url"
    const val EXTRA_ASSET_NAME = "github_apk_asset_name"
    const val EXTRA_VERSION_CODE = "github_apk_version_code"
    const val EXTRA_SIZE = "github_apk_size"
    const val EXTRA_TAG = "github_release_tag"

    private const val WORK_NOW = "ndm_github_update_check_now"
    private const val WORK_PERIODIC = "ndm_github_update_check_periodic"
    private const val KEY_NOTIFIED_VERSION = "last_notified_update_version"
    private const val KEY_LAST_CHECKED_AT = "last_update_check_at"
    private const val KEY_AVAILABLE_VERSION = "available_update_version"
    private const val KEY_AVAILABLE_TAG = "available_update_tag"
    private const val KEY_AVAILABLE_ASSET = "available_update_asset"
    private const val KEY_AVAILABLE_URL = "available_update_url"
    private const val KEY_AVAILABLE_SIZE = "available_update_size"
    private const val CHECK_CACHE_MS = 6 * 60 * 60 * 1000L

    fun ensureChannel(context: Context) {
        if (Build.VERSION.SDK_INT < 26) return
        val manager = context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
        manager.createNotificationChannel(
            NotificationChannel(CHANNEL_ID, "به‌روزرسانی NDM", NotificationManager.IMPORTANCE_DEFAULT).apply {
                description = "اعلان نسخه‌های جدید NDM از GitHub"
                setShowBadge(true)
            },
        )
    }

    fun schedule(context: Context) {
        val constraints = Constraints.Builder()
            .setRequiredNetworkType(NetworkType.CONNECTED)
            .build()

        val immediate = OneTimeWorkRequestBuilder<UpdateCheckWorker>()
            .setConstraints(constraints)
            .setBackoffCriteria(BackoffPolicy.EXPONENTIAL, 30, TimeUnit.MINUTES)
            .build()
        val periodic = PeriodicWorkRequestBuilder<UpdateCheckWorker>(12, TimeUnit.HOURS)
            .setConstraints(constraints)
            .build()

        val work = WorkManager.getInstance(context)
        work.enqueueUniqueWork(WORK_NOW, ExistingWorkPolicy.KEEP, immediate)
        work.enqueueUniquePeriodicWork(WORK_PERIODIC, ExistingPeriodicWorkPolicy.KEEP, periodic)
    }

    /** Fetches the newest valid Android APK from the same GitHub release feed used by notifications. */
    internal fun fetchLatestRelease(): GithubApkRelease? {
        var connection: HttpURLConnection? = null
        return try {
            connection = URL(GithubReleaseParser.RELEASES_API).openConnection() as HttpURLConnection
            connection.connectTimeout = 12_000
            connection.readTimeout = 18_000
            connection.requestMethod = "GET"
            connection.useCaches = false
            connection.setRequestProperty("Accept", "application/vnd.github+json")
            connection.setRequestProperty("X-GitHub-Api-Version", "2022-11-28")
            connection.setRequestProperty("User-Agent", "NDM-Android-Updater")

            val response = connection.responseCode
            if (response !in 200..299) throw IllegalStateException("GitHub update check returned HTTP $response")
            val payload = connection.inputStream.bufferedReader(Charsets.UTF_8).use { it.readText() }
            GithubReleaseParser.findNewestApk(payload, BuildConfig.VERSION_CODE.toLong())
        } finally {
            connection?.disconnect()
        }
    }

    /** Sends a same-app event so an already-open Activity can show the in-app update notice immediately. */
    internal fun broadcastAvailable(context: Context, release: GithubApkRelease) {
        context.sendBroadcast(
            Intent(ACTION_AVAILABLE)
                .setPackage(context.packageName)
                .putExtra(EXTRA_AVAILABLE_VERSION, release.versionCode)
                .putExtra(EXTRA_AVAILABLE_TAG, release.tagName)
                .putExtra(EXTRA_AVAILABLE_SIZE, release.sizeBytes),
        )
    }

    /** Stores only a parser-validated release; a successful "no update" check is cached too. */
    internal fun rememberCheck(context: Context, release: GithubApkRelease?) {
        val prefs = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        val edit = prefs.edit().putLong(KEY_LAST_CHECKED_AT, System.currentTimeMillis())
        if (release == null) {
            edit.remove(KEY_AVAILABLE_VERSION)
                .remove(KEY_AVAILABLE_TAG)
                .remove(KEY_AVAILABLE_ASSET)
                .remove(KEY_AVAILABLE_URL)
                .remove(KEY_AVAILABLE_SIZE)
        } else {
            edit.putLong(KEY_AVAILABLE_VERSION, release.versionCode)
                .putString(KEY_AVAILABLE_TAG, release.tagName)
                .putString(KEY_AVAILABLE_ASSET, release.assetName)
                .putString(KEY_AVAILABLE_URL, release.downloadUrl)
                .putLong(KEY_AVAILABLE_SIZE, release.sizeBytes)
        }
        edit.apply()
    }

    internal fun hasFreshCheck(context: Context): Boolean {
        val checkedAt = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
            .getLong(KEY_LAST_CHECKED_AT, 0L)
        val age = System.currentTimeMillis() - checkedAt
        return checkedAt > 0L && age in 0..CHECK_CACHE_MS
    }

    /** Returns the cached release only while it is still newer than the installed app and its URL is valid. */
    internal fun cachedRelease(context: Context): GithubApkRelease? {
        val prefs = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        val versionCode = prefs.getLong(KEY_AVAILABLE_VERSION, -1L)
        val tagName = prefs.getString(KEY_AVAILABLE_TAG, null) ?: return null
        val assetName = prefs.getString(KEY_AVAILABLE_ASSET, null) ?: return null
        val downloadUrl = prefs.getString(KEY_AVAILABLE_URL, null) ?: return null
        val sizeBytes = prefs.getLong(KEY_AVAILABLE_SIZE, 0L)
        if (versionCode <= BuildConfig.VERSION_CODE.toLong() ||
            sizeBytes < 1_000_000L ||
            !GithubReleaseParser.isValidDownloadUrl(downloadUrl, assetName)
        ) return null
        return GithubApkRelease(versionCode, tagName, assetName, downloadUrl, sizeBytes)
    }

    /** Starts the existing DownloadManager receiver using the last validated release; no URL comes from JavaScript. */
    internal fun downloadLatest(context: Context): Boolean {
        val release = cachedRelease(context) ?: return false
        val download = Intent(context, UpdateDownloadReceiver::class.java)
            .setAction(ACTION_DOWNLOAD)
            .putExtra(EXTRA_URL, release.downloadUrl)
            .putExtra(EXTRA_ASSET_NAME, release.assetName)
            .putExtra(EXTRA_VERSION_CODE, release.versionCode)
            .putExtra(EXTRA_SIZE, release.sizeBytes)
            .putExtra(EXTRA_TAG, release.tagName)
        context.sendBroadcast(download)
        return true
    }

    internal fun notifyAvailable(context: Context, release: GithubApkRelease): Boolean {
        ensureChannel(context)
        val manager = NotificationManagerCompat.from(context)
        if (!manager.areNotificationsEnabled()) return false

        val download = Intent(context, UpdateDownloadReceiver::class.java)
            .setAction(ACTION_DOWNLOAD)
            .putExtra(EXTRA_URL, release.downloadUrl)
            .putExtra(EXTRA_ASSET_NAME, release.assetName)
            .putExtra(EXTRA_VERSION_CODE, release.versionCode)
            .putExtra(EXTRA_SIZE, release.sizeBytes)
            .putExtra(EXTRA_TAG, release.tagName)
        val pending = PendingIntent.getBroadcast(
            context,
            release.versionCode.toInt(),
            download,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val notification = NotificationCompat.Builder(context, CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_stat_nova)
            .setContentTitle("به‌روزرسانی جدید NDM")
            .setContentText("نسخه " + release.versionCode + " آماده دریافت است")
            .setStyle(NotificationCompat.BigTextStyle().bigText("نسخه جدید NDM در GitHub منتشر شده است. برای دانلود و نصب لمس کن."))
            .setContentIntent(pending)
            .addAction(0, "دانلود و نصب", pending)
            .setAutoCancel(true)
            .setCategory(NotificationCompat.CATEGORY_STATUS)
            .build()
        return try {
            manager.notify(NOTIFICATION_AVAILABLE, notification)
            true
        } catch (_: SecurityException) {
            false
        }
    }

    fun cancelAvailable(context: Context) {
        NotificationManagerCompat.from(context).cancel(NOTIFICATION_AVAILABLE)
    }

    fun notifyReady(context: Context, versionCode: Long, apkPath: String): Boolean {
        ensureChannel(context)
        val manager = NotificationManagerCompat.from(context)
        if (!manager.areNotificationsEnabled()) return false

        val openInstaller = Intent(context, MainActivity::class.java)
            .setAction(MainActivity.ACTION_INSTALL_UPDATE)
            .addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP)
            .putExtra(MainActivity.EXTRA_UPDATE_PATH, apkPath)
            .putExtra(MainActivity.EXTRA_UPDATE_VERSION_CODE, versionCode)
        val pending = PendingIntent.getActivity(
            context,
            versionCode.toInt() + 20_000,
            openInstaller,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val notification = NotificationCompat.Builder(context, CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_stat_nova)
            .setContentTitle("دانلود به‌روزرسانی کامل شد")
            .setContentText("نسخه " + versionCode + " آماده نصب است")
            .setContentIntent(pending)
            .addAction(0, "نصب به‌روزرسانی", pending)
            .setAutoCancel(true)
            .setCategory(NotificationCompat.CATEGORY_STATUS)
            .build()
        return try {
            manager.notify(NOTIFICATION_READY, notification)
            true
        } catch (_: SecurityException) {
            false
        }
    }

    fun notifyDownloadFailed(context: Context, versionCode: Long) {
        ensureChannel(context)
        val notification = NotificationCompat.Builder(context, CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_stat_nova)
            .setContentTitle("دانلود به‌روزرسانی ناموفق بود")
            .setContentText("دریافت نسخه " + versionCode + " کامل نشد؛ دوباره تلاش کن")
            .setAutoCancel(true)
            .build()
        try {
            NotificationManagerCompat.from(context).notify(NOTIFICATION_FAILED, notification)
        } catch (_: SecurityException) {
        }
    }

    fun wasNotified(context: Context, versionCode: Long): Boolean =
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).getLong(KEY_NOTIFIED_VERSION, -1L) == versionCode

    fun markNotified(context: Context, versionCode: Long) {
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
            .edit()
            .putLong(KEY_NOTIFIED_VERSION, versionCode)
            .apply()
    }
}

class UpdateCheckWorker(context: Context, params: WorkerParameters) : Worker(context, params) {
    override fun doWork(): Result = try {
        val release = Updates.fetchLatestRelease()
        Updates.rememberCheck(applicationContext, release)
        if (release != null) Updates.broadcastAvailable(applicationContext, release)
        if (release == null) {
            Updates.cancelAvailable(applicationContext)
            Result.success()
        } else if (Updates.wasNotified(applicationContext, release.versionCode)) {
            Result.success()
        } else {
            if (Updates.notifyAvailable(applicationContext, release)) {
                Updates.markNotified(applicationContext, release.versionCode)
            }
            Result.success()
        }
    } catch (_: Exception) {
        Result.retry()
    }
}
