package app.nova.android

import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.provider.MediaStore
import android.webkit.MimeTypeMap
import org.json.JSONObject
import java.io.File
import java.io.IOException

/**
 * Puts a finished file in the public `Download/Nova download manager` folder with MediaStore (Android 10+), the
 * standard way for an app to add its own files to Downloads. It needs no storage permission and certainly not "all
 * files access".
 *
 * The file is only published when it was copied completely: a failed or short copy removes the half-written entry, so
 * an incomplete file is never presented as a finished one. A name that already exists is never overwritten: MediaStore
 * gives the new file a free name ("name (1).ext").
 */
object Publisher {
    private const val PREFS = "nova_published"

    sealed class Result {
        data class Ok(val uri: Uri, val name: String, val path: String) : Result()
        data class Failed(val reason: String) : Result()
    }

    private fun prefs(c: Context) = c.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
    private fun cfg(c: Context) = c.getSharedPreferences("nova_save", Context.MODE_PRIVATE)

    /** "single": everything in one folder. "type": a sub-folder per kind of file (Video, Music, …). */
    fun setConfig(c: Context, mode: String, base: String) {
        cfg(c).edit().putString("mode", if (mode == "type") "type" else "single").putString("base", cleanPath(base).ifEmpty { Backend.PUBLIC_SUBFOLDER }).apply()
    }

    private fun mode(c: Context) = cfg(c).getString("mode", "single") ?: "single"
    private fun base(c: Context) = cfg(c).getString("base", Backend.PUBLIC_SUBFOLDER) ?: Backend.PUBLIC_SUBFOLDER

    /** The folder files go to when nothing else was chosen, e.g. `Download/Nova download manager`. */
    fun defaultFolder(c: Context) = "Download/${base(c)}"

    /** A folder chosen for one download only (a path inside Downloads, such as `Movies/Series`). */
    fun setTaskFolder(c: Context, id: String, sub: String) {
        val clean = cleanPath(sub)
        cfg(c).edit().apply { if (clean.isEmpty()) remove("f:$id") else putString("f:$id", clean) }.apply()
    }

    /** Keeps a folder name safe: no "..", no odd characters, at most three levels. */
    fun cleanPath(raw: String): String =
        raw.replace('\\', '/').split('/').map { it.trim().replace(Regex("[:*?\"<>|]"), "_") }
            .filter { it.isNotEmpty() && it != "." && it != ".." }.take(3).joinToString("/") { it.take(40) }

    fun kindFolder(name: String): String = when (name.substringAfterLast('.', "").lowercase()) {
        "mp4", "mkv", "avi", "mov", "webm", "flv", "wmv", "m4v", "ts", "3gp", "mpg", "mpeg", "ogv" -> "Video"
        "mp3", "m4a", "aac", "flac", "wav", "ogg", "opus", "wma", "aiff", "mka" -> "Music"
        "zip", "rar", "7z", "tar", "gz", "bz2", "xz", "iso", "cab", "tgz", "zst" -> "Compressed"
        "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "txt", "epub", "csv", "rtf", "odt", "mobi" -> "Documents"
        "apk", "xapk", "apks", "aab", "jar" -> "Programs"
        "jpg", "jpeg", "png", "gif", "webp", "svg", "bmp", "heic", "avif" -> "Images"
        else -> "Other"
    }

    /** `Download/...` folder for this file: the one chosen for it, else the default (with a type folder if asked). */
    fun folderFor(c: Context, id: String, name: String): String {
        cfg(c).getString("f:$id", null)?.let { return "Download/$it" }
        val b = defaultFolder(c)
        return if (mode(c) == "type") "$b/${kindFolder(name)}" else b
    }

    fun mimeOf(name: String): String =
        MimeTypeMap.getSingleton().getMimeTypeFromExtension(name.substringAfterLast('.', "").lowercase()) ?: "application/octet-stream"

    fun has(c: Context, id: String) = prefs(c).contains(id)

    private fun entry(c: Context, id: String): JSONObject? = prefs(c).getString(id, null)?.let { runCatching { JSONObject(it) }.getOrNull() }

    /** `id -> { path }` for the page, so it can show where each finished file is. */
    fun mapJson(c: Context): String {
        val out = JSONObject()
        for ((id, v) in prefs(c).all) {
            val e = runCatching { JSONObject(v as String) }.getOrNull() ?: continue
            out.put(id, JSONObject().put("path", e.optString("path")))
        }
        return out.toString()
    }

    @Synchronized
    fun publish(c: Context, id: String, src: File): Result {
        entry(c, id)?.let { return Result.Ok(Uri.parse(it.getString("uri")), it.optString("name"), it.optString("path")) }
        if (!src.isFile) return Result.Failed("the downloaded file is missing")
        val resolver = c.contentResolver
        val values = ContentValues().apply {
            put(MediaStore.Downloads.DISPLAY_NAME, src.name)
            put(MediaStore.Downloads.MIME_TYPE, mimeOf(src.name))
            put(MediaStore.Downloads.RELATIVE_PATH, folderFor(c, id, src.name))
            put(MediaStore.Downloads.IS_PENDING, 1)
        }
        var uri: Uri? = null
        try {
            uri = resolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values) ?: throw IOException("MediaStore refused the new file")
            var copied = 0L
            resolver.openOutputStream(uri)?.use { out ->
                src.inputStream().use { input -> copied = input.copyTo(out) }
                out.flush()
            } ?: throw IOException("cannot open the new file for writing")
            if (copied != src.length()) throw IOException("the copy is incomplete ($copied of ${src.length()} bytes)")
            resolver.update(uri, ContentValues().apply { put(MediaStore.Downloads.IS_PENDING, 0) }, null, null)
            val name = resolver.query(uri, arrayOf(MediaStore.Downloads.DISPLAY_NAME), null, null, null)?.use { if (it.moveToFirst()) it.getString(0) else null } ?: src.name
            val path = "${folderFor(c, id, src.name)}/$name"
            prefs(c).edit().putString(id, JSONObject().put("uri", uri.toString()).put("name", name).put("path", path).toString()).apply()
            src.delete() // the finished file now lives in Downloads; keeping both would only waste storage
            return Result.Ok(uri, name, path)
        } catch (e: Exception) {
            // Never leave a half-written file behind, and keep the private copy so the next start can try again.
            uri?.let { runCatching { resolver.delete(it, null, null) } }
            return Result.Failed(e.message ?: e.javaClass.simpleName)
        }
    }

    fun uriOf(c: Context, id: String): Uri? = entry(c, id)?.let { Uri.parse(it.getString("uri")) }

    /** Opens the finished file with another app. False when it is gone. */
    fun open(c: Context, id: String): Intent? {
        val e = entry(c, id) ?: return null
        val uri = Uri.parse(e.getString("uri"))
        val exists = runCatching { c.contentResolver.query(uri, arrayOf(MediaStore.Downloads._ID), null, null, null)?.use { it.moveToFirst() } == true }.getOrDefault(false)
        if (!exists) return null
        val view = Intent(Intent.ACTION_VIEW).setDataAndType(uri, mimeOf(e.optString("name"))).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        return Intent.createChooser(view, e.optString("name"))
    }

    /** "Remove with file": deletes the published file too. */
    fun deleteFile(c: Context, id: String) {
        val e = entry(c, id) ?: return
        runCatching { c.contentResolver.delete(Uri.parse(e.getString("uri")), null, null) }
        prefs(c).edit().remove(id).apply()
    }

    /** The entry left the list; the file stays where it is. */
    fun forget(c: Context, id: String) {
        cfg(c).edit().remove("f:$id").apply()
        if (prefs(c).contains(id)) prefs(c).edit().remove(id).apply()
    }
}
