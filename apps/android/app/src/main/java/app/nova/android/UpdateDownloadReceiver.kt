package app.nova.android

import android.app.DownloadManager
import android.app.DownloadManager.Query
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Environment
import java.io.File

class UpdateDownloadReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        when (intent.action) {
            Updates.ACTION_DOWNLOAD -> startDownload(context.applicationContext, intent)
            DownloadManager.ACTION_DOWNLOAD_COMPLETE -> completeDownload(context.applicationContext, intent)
        }
    }

    private fun startDownload(context: Context, intent: Intent) {
        val versionCode = intent.getLongExtra(Updates.EXTRA_VERSION_CODE, -1L)
        val url = intent.getStringExtra(Updates.EXTRA_URL) ?: return
        val assetName = intent.getStringExtra(Updates.EXTRA_ASSET_NAME) ?: return
        val sizeBytes = intent.getLongExtra(Updates.EXTRA_SIZE, 0L)
        if (versionCode <= BuildConfig.VERSION_CODE.toLong() ||
            sizeBytes < 1_000_000L ||
            !GithubReleaseParser.isValidDownloadUrl(url, assetName)
        ) {
            Updates.notifyDownloadFailed(context, versionCode)
            return
        }

        val manager = context.getSystemService(Context.DOWNLOAD_SERVICE) as? DownloadManager ?: run {
            Updates.notifyDownloadFailed(context, versionCode)
            return
        }
        val prefs = context.getSharedPreferences(Updates.PREFS, Context.MODE_PRIVATE)
        val existingId = prefs.getLong(KEY_DOWNLOAD_ID, -1L)
        if (existingId > 0L && isActive(manager, existingId)) return

        val fileName = "NDM-update-" + versionCode + ".apk"
        val target = File(context.getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS), fileName)
        target.delete()
        try {
            val request = DownloadManager.Request(Uri.parse(url))
                .setTitle("NDM update")
                .setDescription("Downloading update from GitHub")
                .setMimeType("application/vnd.android.package-archive")
                .setAllowedOverMetered(true)
                .setAllowedOverRoaming(false)
                .setNotificationVisibility(DownloadManager.Request.VISIBILITY_VISIBLE_NOTIFY_COMPLETED)
                .setDestinationInExternalFilesDir(context, Environment.DIRECTORY_DOWNLOADS, fileName)
                .addRequestHeader("Accept", "application/octet-stream")
            val downloadId = manager.enqueue(request)
            prefs.edit()
                .putLong(KEY_DOWNLOAD_ID, downloadId)
                .putLong(KEY_DOWNLOAD_VERSION, versionCode)
                .putLong(KEY_DOWNLOAD_SIZE, sizeBytes)
                .putString(KEY_DOWNLOAD_FILE, fileName)
                .apply()
        } catch (_: Exception) {
            Updates.notifyDownloadFailed(context, versionCode)
        }
    }

    private fun completeDownload(context: Context, intent: Intent) {
        val downloadId = intent.getLongExtra(DownloadManager.EXTRA_DOWNLOAD_ID, -1L)
        val prefs = context.getSharedPreferences(Updates.PREFS, Context.MODE_PRIVATE)
        if (downloadId <= 0L || downloadId != prefs.getLong(KEY_DOWNLOAD_ID, -2L)) return

        val versionCode = prefs.getLong(KEY_DOWNLOAD_VERSION, -1L)
        val expectedSize = prefs.getLong(KEY_DOWNLOAD_SIZE, -1L)
        val fileName = prefs.getString(KEY_DOWNLOAD_FILE, null)
        val manager = context.getSystemService(Context.DOWNLOAD_SERVICE) as? DownloadManager
        val status = manager?.let { downloadStatus(it, downloadId) } ?: STATUS_FAILED

        val directory = context.getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS)
        val apk = if (directory != null && !fileName.isNullOrBlank()) File(directory, fileName) else null
        if (status != DownloadManager.STATUS_SUCCESSFUL ||
            apk == null ||
            !apk.isFile ||
            apk.length() != expectedSize ||
            !UpdateApkVerifier.verify(context, apk, versionCode)
        ) {
            apk?.delete()
            Updates.notifyDownloadFailed(context, versionCode)
            prefs.edit().remove(KEY_DOWNLOAD_ID).apply()
            return
        }

        Updates.notifyReady(context, versionCode, apk.absolutePath)
    }

    private fun isActive(manager: DownloadManager, id: Long): Boolean {
        val cursor = manager.query(Query().setFilterById(id)) ?: return false
        return cursor.use {
            if (!it.moveToFirst()) return@use false
            when (it.getInt(it.getColumnIndexOrThrow(DownloadManager.COLUMN_STATUS))) {
                DownloadManager.STATUS_PENDING,
                DownloadManager.STATUS_RUNNING,
                DownloadManager.STATUS_PAUSED -> true
                else -> false
            }
        }
    }

    private fun downloadStatus(manager: DownloadManager, id: Long): Int {
        val cursor = manager.query(Query().setFilterById(id)) ?: return STATUS_FAILED
        return cursor.use {
            if (!it.moveToFirst()) STATUS_FAILED
            else it.getInt(it.getColumnIndexOrThrow(DownloadManager.COLUMN_STATUS))
        }
    }

    private companion object {
        const val KEY_DOWNLOAD_ID = "update_download_id"
        const val KEY_DOWNLOAD_VERSION = "update_download_version"
        const val KEY_DOWNLOAD_SIZE = "update_download_size"
        const val KEY_DOWNLOAD_FILE = "update_download_file"
        const val STATUS_FAILED = -1
    }
}
