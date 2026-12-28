package app.nova.android

import app.nova.android.BridgeGuard.Verdict
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.File

/** The native allowlist (see BridgeGuard). The same cases are tested for the Rust side in `guard/tests.rs`. */
class BridgeGuardTest {
    @get:Rule
    val tmp = TemporaryFolder()

    private fun pass(id: String, cmd: String, args: String?, kotlin: Boolean = false, features: Set<String> = BridgeGuard.features): BridgeGuard.Vetted {
        val v = BridgeGuard.vet(id, cmd, args, kotlin, features)
        if (v !is Verdict.Pass) fail("$cmd ${args?.take(120)} should pass, got ${(v as Verdict.Refuse).why.code}: ${v.why.message}")
        return (v as Verdict.Pass).call
    }

    private fun code(id: String, cmd: String, args: String?, kotlin: Boolean = false, features: Set<String> = BridgeGuard.features): String {
        val v = BridgeGuard.vet(id, cmd, args, kotlin, features)
        if (v is Verdict.Pass) fail("$cmd ${args?.take(80)} should be refused")
        return (v as Verdict.Refuse).why.code
    }

    @Test
    fun normalCallsPass() {
        pass("1", "list_tasks", null)
        pass("1", "list_tasks", "null")
        pass("1", "list_tasks", "{}")
        pass("2", "add_file", """{"url":"https://example.com/a.zip","name":"a.zip"}""")
        pass("2", "add_file", """{"url":"http://example.com/a?b=c","name":"فیلم ۱.mp4","dir":null}""")
        for (c in listOf("pause_task", "resume_task", "cancel_task")) pass("3", c, """{"id":"19e5a3f00001"}""")
        pass("4", "remove_task", """{"id":"abc-1_2","delete_file":true}""")
        pass("6", "analyze_link", """{"url":"https://example.com/v"}""")
        pass("6", "find_duplicates", """{"url":"https://example.com/a.zip"}""")
        pass("6", "find_duplicates", """{"url":"https://example.com/a.zip","name":"a.zip","size":5368709120}""")
        assertEquals("bad_arguments", code("6", "find_duplicates", """{"url":"https://example.com/a.zip","size":-1}"""))
        assertEquals("bad_arguments", code("6", "find_duplicates", """{"url":"https://example.com/a.zip","dir":"/sdcard"}"""))
        pass("7", "grab_start", """{"options":{"start_url":"https://example.com","max_depth":2,"extensions":["jpg","png"]}}""")
        pass("9", "grab_queue", """{"id":"g1","indexes":[0,1,2],"subfolder":true}""")
        pass("10", "ai_chat", """{"model":"m","history":[{"role":"user","text":"hi"}],"context":{"a":1}}""")
        pass("10", "ai_verify", """{"api_key":"${"k".repeat(30)}","request_id":"r1"}""")
        pass("10", "ai_cancel", """{"request_id":"r1"}""")
        assertEquals("bad_arguments", code("10", "ai_cancel", "{}"))
        assertEquals("bad_arguments", code("10", "ai_cancel", """{"request_id":"r1","extra":true}"""))
    }

    @Test
    fun settingsTheUiSendsBackPassAndPathsAreRefused() {
        pass("1", "save_settings", """{"settings":{"language":"fa","theme":"dark","download_dir":null,"connections":8,"cookies_file":null,"category_dirs":{},"after_download_command":"","ui":{"x":[1,2]},"proxy":"http://u:p@h:8080","effective_download_dir":"/x","proxy_credentials":"saved","browser":{},"global_hotkeys":{}}}""")
        for (bad in listOf(
            """{"download_dir":"/data/data/app.nova.android/files"}""",
            """{"cookies_file":"/data/x"}""",
            """{"category_dirs":{"video":"/sdcard"}}""",
            """{"after_download_command":"sh -c id"}""",
            """{"connections":9999}""",
            """{"connections":"8"}""",
            """{"surprise":1}""",
        )) assertEquals(bad, "bad_arguments", code("1", "save_settings", """{"settings":$bad}"""))
        assertEquals("bad_arguments", code("1", "save_settings", """{"settings":{},"extra":1}"""))
    }

    @Test
    fun unknownCommandsNeverGetFurther() {
        for (c in listOf("no_such_command", "add_torrent", "get_autostart", "ADD_FILE", "add-file", "../x", "", "a".repeat(500))) {
            assertEquals(c, "unsupported", code("1", c, "{}"))
        }
    }

    @Test
    fun theCallerCannotBeForged() {
        val args = """{"username":"u","password":"p"}"""
        assertEquals("forbidden", code("1", "proxy_credentials_restore", args))
        pass("k:proxy_credentials_restore:7", "proxy_credentials_restore", args, kotlin = true)
        // A page may not send a Kotlin id, even a well-formed one.
        assertEquals("bad_call", code("k:list_tasks:1", "list_tasks", null))
        for (id in listOf("", "a1", "-1", "1 ", "1.5", "k:", "k::1", "k:x", "k:x:", "k:X:1", "k:x:1:2", "1".repeat(17), "١٢٣")) {
            assertEquals(id, "bad_call", code(id, "list_tasks", null, kotlin = true))
        }
    }

    @Test
    fun badJsonIsRefused() {
        for (j in listOf("{", "}", "[1,", "not json", "{\"id\":", "{'id':'a'}", "{\"id\":\"a\"} trailing", "{\"id\":\"a\"; \"x\":1}", "{/*c*/\"id\":\"a\"}", "\"just text\"", "42")) {
            val c = code("1", "pause_task", j)
            assertTrue("$j -> $c", c == "bad_json" || c == "bad_arguments")
        }
        assertEquals("bad_arguments", code("1", "pause_task", ""))
        assertEquals("bad_arguments", code("1", "pause_task", "null"))
    }

    @Test
    fun idsUrlsAndNamesAreChecked() {
        for (id in listOf("", "../x", "a/b", "a b", "a\u0000b", "a".repeat(65), "id;rm")) {
            assertEquals(id, "bad_arguments", code("1", "pause_task", JSONObject().put("id", id).toString()))
        }
        for (u in listOf("ftp://x/y", "file:///etc/passwd", "javascript:alert(1)", "content://media/x", "data:text/plain,hi", "//x/y", "", "https://a\nb", "https://example.com/" + "a".repeat(9000))) {
            assertEquals("bad_arguments", code("1", "analyze_link", JSONObject().put("url", u).toString()))
        }
        for (n in listOf("", ".", "..", "a/b", "a\\b", "../../etc/passwd", "a\nb", "a".repeat(256))) {
            assertEquals("bad_arguments", code("1", "add_file", JSONObject().put("url", "https://e.com/a").put("name", n).toString()))
        }
        pass("1", "add_file", JSONObject().put("url", "https://e.com/a").put("name", "a".repeat(255)).toString())
        for (d in listOf("/data/data/app.nova.android/files", "../..", "x")) {
            assertEquals("bad_arguments", code("1", "add_file", JSONObject().put("url", "https://e.com/a").put("name", "a").put("dir", d).toString()))
        }
    }

    @Test
    fun hugeDeepAndBusyArgumentsAreRefusedWithoutCrashing() {
        assertEquals("args_too_large", code("1", "pause_task", """{"id":"${"a".repeat(BridgeGuard.MAX_ARGS_BYTES + 10)}"}"""))
        // Far deeper than a recursive parser survives.
        val deep = "[".repeat(100_000) + "1" + "]".repeat(100_000)
        val c = code("1", "ai_chat", deep)
        assertTrue(c, c == "bad_arguments" || c == "args_too_large")
        val nested = (0 until BridgeGuard.MAX_DEPTH + 2).fold("1") { acc, _ -> """{"a":$acc}""" }
        assertEquals("bad_arguments", code("1", "ai_chat", nested))
        val okDepth = (0 until BridgeGuard.MAX_DEPTH - 2).fold("1") { acc, _ -> """{"a":$acc}""" }
        pass("1", "ai_chat", okDepth)
        val many = "[" + List(BridgeGuard.MAX_NODES + 5) { "0" }.joinToString(",") + "]"
        assertTrue(many.length < BridgeGuard.MAX_ARGS_BYTES)
        assertEquals("args_too_large", code("1", "ai_chat", """{"history":$many}"""))
        assertEquals("bad_arguments", code("1", "grab_queue", """{"id":"g","indexes":[${List(10_001) { "0" }.joinToString(",")}]}"""))
        assertEquals("bad_arguments", code("1", "ai_verify", """{"api_key":"${"a".repeat(600)}"}"""))
        assertEquals("bad_arguments", code("1", "grab_start", """{"options":{"start_url":"file:///x"}}"""))
        assertEquals("bad_arguments", code("1", "grab_start", """{"options":{"start_url":"https://e.com","unknown":1}}"""))
        assertEquals("bad_arguments", code("1", "grab_start", """{"options":{"start_url":"https://e.com","max_depth":50}}"""))
    }

    private fun plan(
        ext: String = "mp4",
        sources: List<String> = listOf("""{"Hls":{"playlist_url":"https://cdn.example/master.m3u8"}}"""),
        extra: String = "",
        headers: String = "[]",
    ): String {
        val streams = sources.joinToString(",") {
            """{"role":"Muxed","source":$it,"headers":$headers,"ext":"mp4","expect_video":true,"expect_audio":true,"est_size":null}"""
        }
        return """{"title":"T","streams":[$streams],"output_ext":"$ext","expected_duration":12.5,"mux":{"allow_reencode":false}$extra}"""
    }

    private fun media(plan: String, url: String = "https://e.com/v") = """{"items":[{"source_url":"$url","title":"T","plan":$plan}]}"""

    @Test
    fun addMediaExistsOnlyWithItsFeatureAndSchema() {
        val good = media(plan())
        assertEquals("unsupported", code("1", "add_media", good, features = emptySet()))
        pass("1", "add_media", good, features = setOf("media"))
        pass("1", "add_media", good)   // the shipped build has the feature on
        for (src in listOf(
            """{"Progressive":{"url":"https://cdn.example/a.mp4"}}""",
            """{"Segments":{"init":"https://cdn.example/init.mp4","segments":["https://cdn.example/1.m4s","https://cdn.example/2.m4s"]}}""",
            """{"Segments":{"init":null,"segments":["http://cdn.example/1.ts"]}}""",
        )) pass("1", "add_media", media(plan(sources = listOf(src))))
        // Audio and video as two streams with their own headers: what a plan of separate streams looks like.
        pass("1", "add_media", media(plan(sources = listOf(
            """{"Progressive":{"url":"https://cdn.example/v.mp4"}}""", """{"Progressive":{"url":"https://cdn.example/a.m4a"}}"""), headers = """[["Referer","https://e.com/"]]""")))
        for (bad in listOf(
            "{}", """{"items":[]}""",
            media(plan(), url = "ftp://e.com"),
            media(plan(ext = "apk")), media(plan(ext = "sh")), media(plan(ext = "exe")), media(plan(ext = "../x")),
            media(plan(extra = ""","evil":1""")),
            media(plan(sources = listOf("""{"File":{"url":"https://e.com/a"}}"""))),
            media(plan(sources = listOf("""{"Progressive":{"url":"file:///etc/passwd"}}"""))),
            media(plan(sources = listOf("""{"Progressive":{"url":"https://e.com/a","extra":1}}"""))),
            media(plan(sources = listOf("""{"Hls":{"playlist_url":"content://x"}}"""))),
            media(plan(sources = listOf("""{"Segments":{"init":"ftp://x","segments":["https://e.com/1"]}}"""))),
            media(plan(sources = listOf("""{"Segments":{"init":null,"segments":[]}}"""))),
            media(plan(sources = List(3) { """{"Progressive":{"url":"https://e.com/a"}}""" })),
            media(plan(sources = emptyList())),
            media(plan(headers = """[["Bad Name","x"]]""")), media(plan(headers = """[["X","a\r\nHost: evil"]]""")),
            media(plan(headers = "[" + List(21) { """["A","b"]""" }.joinToString(",") + "]")),
            """{"items":[{"source_url":"https://e.com","title":"T","plan":{"kind":"x"}}]}""",
            """{"items":[{"source_url":"https://e.com","title":"T"}]}""",
            """{"items":[{"source_url":"https://e.com","title":"T","plan":${plan()},"extra":1}]}""",
            """{"items":[{"source_url":"https://e.com","title":"T","plan":${plan()}}],"x":1}""",
        )) assertEquals(bad.take(120), "bad_arguments", code("1", "add_media", bad))
    }

    @Test
    fun aLongStreamFitsButTheLimitsHold() {
        // A 10-hour DASH stream: about 18,000 segments, far beyond the ordinary 256 KiB, accepted for add_media only.
        val segs = List(18_000) { "\"https://cdn.example.com/video/segment-$it.m4s\"" }.joinToString(",")
        val long = media(plan(sources = listOf("""{"Segments":{"init":null,"segments":[$segs]}}""")))
        assertTrue(long.length > BridgeGuard.MAX_ARGS_BYTES && long.length < BridgeGuard.MAX_MEDIA_ARGS_BYTES)
        pass("1", "add_media", long)
        assertEquals("args_too_large", code("1", "ai_chat", """{"history":${long}}"""))
        // Over the segment bound, and over the byte bound.
        val tooMany = List(50_001) { "\"https://c.e/$it\"" }.joinToString(",")
        val c = code("1", "add_media", media(plan(sources = listOf("""{"Segments":{"init":null,"segments":[$tooMany]}}"""))))
        assertTrue(c, c == "bad_arguments" || c == "args_too_large")
        assertEquals("args_too_large", code("1", "add_media", media(plan(), url = "https://e.com/" + "a".repeat(BridgeGuard.MAX_MEDIA_ARGS_BYTES))))
    }

    @Test
    fun toolsStatusTakesNoArguments() {
        pass("1", "tools_status", null)
        assertEquals("bad_arguments", code("1", "tools_status", """{"x":1}"""))
    }

    @Test
    fun theCoreGetsExactlyWhatWasChecked() {
        // Lenient trailing text is dropped by writing the checked value out again.
        val v = pass("1", "pause_task", """{"id":"abc"}""")
        assertEquals("""{"id":"abc"}""", v.args)
        assertEquals("1", v.callId)
        assertEquals("null", pass("1", "list_tasks", "").args)
    }

    @Test
    fun errorsNeverEchoTheInput() {
        val secret = "s3cret-token-value"
        for ((cmd, args) in listOf(
            "save_settings" to JSONObject().put("settings", JSONObject().put("proxy", "http://u:$secret@h").put("connections", 9999)).toString(),
            "pause_task" to JSONObject().put("id", secret.repeat(10)).toString(),
            "add_file" to JSONObject().put("url", "https://e.com").put("name", "a").put("k$secret", 1).toString(),
        )) {
            val v = BridgeGuard.vet("1", cmd, args)
            assertTrue(cmd, v is Verdict.Refuse)
            assertTrue(cmd, !(v as Verdict.Refuse).why.json().contains(secret))
        }
    }

    @Test
    fun oneRefusalShapeForThePage() {
        val v = BridgeGuard.vet("5", "nope", "{}") as Verdict.Refuse
        val j = JSONObject(v.why.json())
        assertEquals("unsupported", j.getString("code"))
        assertTrue(j.has("message") && j.has("message_fa"))
        assertEquals("5", v.callId)
    }

    // ---- the other doors ----

    @Test
    fun filesMustBeInsideTheDownloadsFolder() {
        val root = tmp.newFolder("downloads")
        val inside = File(root, "a.bin").apply { writeText("x") }
        val outside = tmp.newFile("secret.txt")
        assertNotNull(BridgeGuard.fileInside(root, inside.path))
        assertNull(BridgeGuard.fileInside(root, outside.path))
        assertNull(BridgeGuard.fileInside(root, File(root, "../secret.txt").path))
        assertNull(BridgeGuard.fileInside(root, root.path))
        assertNull(BridgeGuard.fileInside(root, ""))
        assertNull(BridgeGuard.fileInside(root, "/etc/passwd"))
        assertNull(BridgeGuard.fileInside(root, inside.path + "\u0000.txt"))
        // A symbolic link inside the folder that points out of it.
        val link = File(root, "link.txt")
        try {
            java.nio.file.Files.createSymbolicLink(link.toPath(), outside.toPath())
            assertNull(BridgeGuard.fileInside(root, link.path))
        } catch (_: UnsupportedOperationException) {
        }
        // A folder whose name only starts with the root's name.
        val sibling = File(root.parentFile, "downloads-evil").apply { mkdirs() }
        assertNull(BridgeGuard.fileInside(root, File(sibling, "x").apply { writeText("x") }.path))
    }

    @Test
    fun theWebViewLoadsOnlyTheAppsOwnFiles() {
        for (ok in listOf(BridgeGuard.APP_PAGE, "file:///android_asset/ui/app.css", "file:///android_asset/ui/fonts/Vazirmatn-VF.woff2", "file:///android_asset/ui/index.html?x=1#a")) {
            assertTrue(ok, BridgeGuard.isAppAsset(ok))
        }
        for (bad in listOf(
            "https://evil.example/", "http://127.0.0.1:8080/", "file:///data/data/app.nova.android/files/data/settings.json",
            "file:///android_asset/other/x.js", "file:///android_asset/ui/", "file:///android_asset/ui/../secret", "file:///android_asset/ui/%2e%2e/x",
            "file:///android_asset/ui/a%2Fb", "file:///android_asset/ui/a\\b", "content://app.nova.android.files/x", "data:text/html,<script>1</script>",
            "javascript:alert(1)", "", "file:///android_asset/uix/index.html", "file:///android_asset/ui" + "/a".repeat(300),
        )) assertTrue(bad.take(60), !BridgeGuard.isAppAsset(bad))
    }

    @Test
    fun smallValidators() {
        assertTrue(BridgeGuard.validId("19e5a3f00001"))
        assertTrue(!BridgeGuard.validId("../x"))
        assertTrue(BridgeGuard.validSaveMode("type") && BridgeGuard.validSaveMode("single") && !BridgeGuard.validSaveMode("../"))
        assertTrue(BridgeGuard.validFolderText("Movies/Series") && !BridgeGuard.validFolderText("a\nb") && !BridgeGuard.validFolderText("a".repeat(201)))
        assertTrue(BridgeGuard.validApiKey("AIza12345678") && !BridgeGuard.validApiKey("short") && !BridgeGuard.validApiKey("a".repeat(600)) && !BridgeGuard.validApiKey("abcdefgh\nij"))
        assertTrue(BridgeGuard.validText("hello", 10) && !BridgeGuard.validText("a".repeat(11), 10))
    }

    @Test
    fun schedulesAreChecked() {
        val ok = """[{"id":"s1","name":"Night","on":true,"start":"23:00","stopOn":true,"stop":"07:00","days":[0,1,2],"limit":500,"after":"exit"}]"""
        assertNotNull(BridgeGuard.vetSchedules(ok))
        assertNotNull(BridgeGuard.vetSchedules("[]"))
        for (bad in listOf(
            "{", """{"a":1}""", """[{"id":"s1","evil":1}]""", """[{"id":"../x"}]""", """[{"on":"yes"}]""", """[{"days":[9]}]""",
            """[{"after":"format"}]""", """[{"limit":-5}]""", "[" + List(9) { "{}" }.joinToString(",") + "]", "[" + "{\"name\":\"" + "a".repeat(20000) + "\"}]",
            """[[[[[[1]]]]]]""",
        )) assertNull(bad.take(60), BridgeGuard.vetSchedules(bad))
    }

    @Test
    fun commandListsAreWhatTheGuardSays() {
        val page = BridgeGuard.pageCommands()
        assertTrue(page.contains("add_file") && page.contains("add_media") && page.contains("tools_status") && !page.contains("proxy_credentials_restore"))
        assertEquals(listOf("set_routes", "route_usage", "proxy_credentials_restore"), BridgeGuard.kotlinCommands())
        assertEquals(page.size, page.toSet().size)
    }
}
