package app.nova.android

import org.json.JSONArray
import java.net.URI

internal data class GithubApkRelease(
    val versionCode: Long,
    val tagName: String,
    val assetName: String,
    val downloadUrl: String,
    val sizeBytes: Long,
)

internal object GithubReleaseParser {
    const val RELEASES_API = "https://api.github.com/repos/cryptoroyaa3232-cell/NDM/releases"
    private const val RELEASE_PATH_PREFIX = "/cryptoroyaa3232-cell/NDM/releases/download/"
    private val buildTag = Regex("""^build-(\d+)$""", RegexOption.IGNORE_CASE)
    private val bodyVersion = Regex("""(?im)^\s*Android versionCode:\s*(\d+)\s*$""")
    private val apkName = Regex("""^Nova-[A-Za-z0-9._-]+-android\.apk$""")

    /** Includes GitHub pre-releases because the Android CI publishes each APK as a pre-release. */
    fun findNewestApk(json: String, currentVersionCode: Long): GithubApkRelease? {
        val releases = JSONArray(json)
        val candidates = mutableListOf<GithubApkRelease>()

        for (index in 0 until releases.length()) {
            val release = releases.optJSONObject(index) ?: continue
            if (release.optBoolean("draft", false)) continue

            val tag = release.optString("tag_name", "")
            val body = release.optString("body", "")
            val versionCode = bodyVersion.find(body)?.groupValues?.getOrNull(1)?.toLongOrNull()
                ?: buildTag.matchEntire(tag)?.groupValues?.getOrNull(1)?.toLongOrNull()
                ?: continue
            if (versionCode <= currentVersionCode) continue

            val assets = release.optJSONArray("assets") ?: continue
            for (assetIndex in 0 until assets.length()) {
                val asset = assets.optJSONObject(assetIndex) ?: continue
                val name = asset.optString("name", "")
                val url = asset.optString("browser_download_url", "")
                val size = asset.optLong("size", 0L)
                if (!apkName.matches(name) || size < 1_000_000L) continue
                if (!isValidDownloadUrl(url, name)) continue

                candidates += GithubApkRelease(
                    versionCode = versionCode,
                    tagName = tag,
                    assetName = name,
                    downloadUrl = url,
                    sizeBytes = size,
                )
            }
        }
        return candidates.maxByOrNull { it.versionCode }
    }

    fun isValidDownloadUrl(url: String, assetName: String): Boolean {
        if (!apkName.matches(assetName)) return false
        return try {
            val uri = URI(url)
            uri.scheme == "https" &&
                uri.host == "github.com" &&
                uri.userInfo == null &&
                uri.port == -1 &&
                uri.query == null &&
                uri.fragment == null &&
                uri.path.startsWith(RELEASE_PATH_PREFIX) &&
                uri.path.endsWith("/" + assetName)
        } catch (_: Exception) {
            false
        }
    }
}
