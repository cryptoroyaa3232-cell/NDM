package app.nova.android

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class GithubReleaseParserTest {
    @Test
    fun selectsNewestPublishedApkAboveInstalledBuild() {
        val json = """
            [
              {
                "tag_name":"build-58",
                "draft":false,
                "body":"Build from commit abc\nAndroid versionCode: 58",
                "assets":[
                  {
                    "name":"Nova-0.0.0-abcdef0-android.apk",
                    "browser_download_url":"https://github.com/cryptoroyaa3232-cell/NDM/releases/download/build-58/Nova-0.0.0-abcdef0-android.apk",
                    "size":23000000
                  }
                ]
              },
              {
                "tag_name":"build-55",
                "draft":false,
                "body":"Android versionCode: 55",
                "assets":[
                  {
                    "name":"Nova-0.0.0-old0000-android.apk",
                    "browser_download_url":"https://github.com/cryptoroyaa3232-cell/NDM/releases/download/build-55/Nova-0.0.0-old0000-android.apk",
                    "size":23000000
                  }
                ]
              }
            ]
        """.trimIndent()

        val update = GithubReleaseParser.findNewestApk(json, 55L)

        assertEquals(58L, update?.versionCode)
        assertEquals("build-58", update?.tagName)
        assertEquals("Nova-0.0.0-abcdef0-android.apk", update?.assetName)
    }

    @Test
    fun ignoresDraftsInvalidAssetsAndOlderBuilds() {
        val json = """
            [
              {"tag_name":"build-80","draft":true,"assets":[]},
              {"tag_name":"build-54","draft":false,"assets":[]},
              {
                "tag_name":"build-70",
                "draft":false,
                "assets":[
                  {
                    "name":"Nova-installer.exe",
                    "browser_download_url":"https://github.com/cryptoroyaa3232-cell/NDM/releases/download/build-70/Nova-installer.exe",
                    "size":150000000
                  }
                ]
              }
            ]
        """.trimIndent()

        assertNull(GithubReleaseParser.findNewestApk(json, 55L))
    }

    @Test
    fun acceptsTaggedReleaseWhenItDeclaresAndroidVersionCode() {
        val json = """
            [
              {
                "tag_name":"v1.0.0",
                "draft":false,
                "body":"Stable release\nAndroid versionCode: 61",
                "assets":[
                  {
                    "name":"Nova-1.0.0-android.apk",
                    "browser_download_url":"https://github.com/cryptoroyaa3232-cell/NDM/releases/download/v1.0.0/Nova-1.0.0-android.apk",
                    "size":23000000
                  }
                ]
              }
            ]
        """.trimIndent()

        assertEquals(61L, GithubReleaseParser.findNewestApk(json, 60L)?.versionCode)
    }
}
