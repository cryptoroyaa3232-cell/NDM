package app.nova.android

import android.content.Context
import android.content.pm.PackageInfo
import android.content.pm.PackageManager
import android.os.Environment
import java.io.File

/** Rejects wrong-package, downgraded, incorrectly signed, or out-of-directory APKs before Android sees them. */
internal object UpdateApkVerifier {
    fun verify(context: Context, apkFile: File, expectedVersionCode: Long): Boolean {
        return try {
            val downloadDirectory = context.getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS)?.canonicalFile
                ?: return false
            val apk = apkFile.canonicalFile
            if (!apk.path.startsWith(downloadDirectory.path + File.separator)) return false
            if (!apk.isFile || apk.length() < 1_000_000L || !apk.name.endsWith(".apk", ignoreCase = true)) return false

            val flags = PackageManager.GET_SIGNING_CERTIFICATES
            val archive = context.packageManager.getPackageArchiveInfo(apk.absolutePath, flags) ?: return false
            if (archive.packageName != context.packageName || archive.longVersionCode != expectedVersionCode) return false

            val installed = context.packageManager.getPackageInfo(context.packageName, flags)
            val archivedSigners = signerSet(archive)
            val installedSigners = signerSet(installed)
            archivedSigners.isNotEmpty() && archivedSigners == installedSigners
        } catch (_: Exception) {
            false
        }
    }

    private fun signerSet(info: PackageInfo): Set<String> =
        info.signingInfo?.apkContentsSigners
            ?.map { it.toCharsString() }
            ?.toSet()
            ?: emptySet()
}
