package app.nova.android

import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject
import org.json.JSONTokener
import java.io.File

/**
 * The native allowlist of the Android bridge. Nothing reaches the Rust core without passing [vet]; nothing here
 * trusts the web page or the JavaScript allowlist in `android-shim.js` (a page can call the `NovaHost` object
 * directly, with any command and any text).
 *
 * Per command: exact name, who may call it, the arguments' shape, the type, length and range of each field, and a
 * limit on the total size, depth and number of values. An unknown command is refused here, before JNI. The Rust
 * side (`crates/android-jni/src/guard.rs`) applies the same rules again; a test keeps the two command lists equal.
 *
 * Who is calling comes from the call id the page cannot choose freely: page ids are plain numbers, Kotlin's own
 * ids are made here (`k:<command>:<n>`), so a page can not claim to be Kotlin.
 */
object BridgeGuard {
    const val MAX_ARGS_BYTES = 256 * 1024
    const val MAX_DEPTH = 12
    const val MAX_NODES = 20_000

    /** A media plan lists every segment, so `add_media` gets more room (a 10-hour DASH stream has ~18,000). */
    const val MAX_MEDIA_ARGS_BYTES = 4 * 1024 * 1024
    const val MAX_MEDIA_NODES = 250_000
    private const val MAX_PLAN_STREAMS = 2
    private const val MAX_PLAN_SEGMENTS = 50_000

    /** What a finished file may be called: a plan chosen by the page cannot make the app write an `.apk` or a script. */
    private val OUTPUT_EXTENSIONS = setOf(
        "mp4", "m4a", "mp3", "webm", "mkv", "mov", "ts", "aac", "opus", "ogg", "flac", "wav", "jpg", "jpeg", "png", "webp", "gif",
    )

    /** Commands that exist in this build once their feature is on. The Android app ships with media downloads on. */
    val PRODUCT_FEATURES: Set<String> = setOf("media")

    enum class Origin { PAGE, KOTLIN }

    class Rejection(val code: String, val message: String) {
        /** The JSON the page gets for a refused call (same shape as the core's errors). */
        fun json(): String = JSONObject().put("code", code).put("message", message).put("message_fa", "درخواست نامعتبر است").toString()
    }

    /**
     * A call that passed [vet]. It can only be made here, and [Bridge.send] accepts nothing else, so the only road
     * to the native side goes through the checks. `args` is the validated JSON written out again, so the core sees
     * exactly what was checked.
     */
    class Vetted private constructor(val callId: String, val cmd: String, val args: String) {
        /** The same call with arguments Kotlin itself completed (the AI key from the Keystore, say). */
        fun withArgs(newArgs: String) = Vetted(callId, cmd, newArgs)

        companion object {
            internal fun of(callId: String, cmd: String, args: String) = Vetted(callId, cmd, args)
        }
    }

    sealed class Verdict {
        class Pass(val call: Vetted) : Verdict()
        class Refuse(val callId: String, val why: Rejection) : Verdict()
    }

    // ---- field types ----

    private sealed class Ty {
        object Id : Ty()
        object Url : Ty()
        object Name : Ty()
        object Bool : Ty()
        class Str(val max: Int) : Ty()
        class Num(val lo: Long, val hi: Long) : Ty()
        class StrList(val maxLen: Int, val max: Int) : Ty()
        class IntList(val maxLen: Int, val max: Long) : Ty()
        object Pairs : Ty()
        object Empty : Ty()
        object EmptyMap : Ty()
        object Obj : Ty()
        object Plan : Ty()
    }

    private class F(val key: String, val ty: Ty, val required: Boolean)

    private fun req(key: String, ty: Ty) = F(key, ty, true)
    private fun opt(key: String, ty: Ty) = F(key, ty, false)

    private sealed class Args {
        object None : Args()
        class Fields(val fields: List<F>) : Args()
        object Settings : Args()
        class Bounded(val fields: List<F>) : Args()
        object Media : Args()
    }

    private class Spec(val name: String, val origin: Origin, val feature: String?, val args: Args)

    private fun page(name: String, args: Args, feature: String? = null) = Spec(name, Origin.PAGE, feature, args)
    private fun kotlin(name: String, args: Args) = Spec(name, Origin.KOTLIN, null, args)

    private val ID = listOf(req("id", Ty.Id))

    /** Every setting the page may send back. Paths and commands are refused on the phone. */
    private val SETTINGS = listOf(
        opt("language", Ty.Str(16)), opt("theme", Ty.Str(16)), opt("download_dir", Ty.Empty),
        opt("connections", Ty.Num(1, 64)), opt("max_concurrent", Ty.Num(1, 32)), opt("deep_check", Ty.Bool),
        opt("allow_reencode", Ty.Bool), opt("cookies_file", Ty.Empty), opt("speed_limit_kbps", Ty.Num(0, 10_000_000)),
        opt("auto_install_tools", Ty.Bool), opt("ui", Ty.Obj), opt("max_retries", Ty.Num(0, 100)),
        opt("user_agent", Ty.Str(512)), opt("proxy", Ty.Str(2048)), opt("category_dirs", Ty.EmptyMap),
        opt("close_to_tray", Ty.Bool), opt("mark_of_web", Ty.Bool), opt("connect_timeout_secs", Ty.Num(1, 600)),
        opt("read_timeout_secs", Ty.Num(1, 3600)), opt("chunk_kb", Ty.Num(0, 1_048_576)), opt("dynamic_split", Ty.Bool),
        opt("browser", Ty.Obj), opt("after_download_command", Ty.Empty), opt("global_hotkeys", Ty.Obj),
        opt("effective_download_dir", Ty.Str(4096)), opt("proxy_credentials", Ty.Str(16)),
    )

    private val GRAB_OPTIONS = listOf(
        req("start_url", Ty.Url), opt("max_depth", Ty.Num(0, 10)), opt("max_pages", Ty.Num(1, 100_000)),
        opt("max_files", Ty.Num(1, 100_000)), opt("scope", Ty.Str(16)), opt("extensions", Ty.StrList(100, 16)),
        opt("files_any_host", Ty.Bool), opt("respect_robots", Ty.Bool), opt("delay_ms", Ty.Num(0, 60_000)),
        opt("concurrency", Ty.Num(1, 32)), opt("headers", Ty.Pairs),
    )

    private val AI = listOf(opt("api_key", Ty.Str(512)))
    private val AI_CANCEL = listOf(req("request_id", Ty.Id))

    /** The complete list. Anything not here does not exist. */
    private val COMMANDS: List<Spec> = listOf(
        page("list_tasks", Args.None),
        page("add_file", Args.Fields(listOf(req("url", Ty.Url), req("name", Ty.Name), opt("dir", Ty.Empty), opt("multi", Ty.Bool)))),
        page("multi_status", Args.Fields(ID)),
        page("set_task_multi", Args.Fields(listOf(req("id", Ty.Id), req("on", Ty.Bool)))),
        // Kotlin only: the page must never be able to say where connections go.
        kotlin("set_routes", Args.Fields(listOf(req("plan", Ty.Obj)))),
        kotlin("route_usage", Args.None),
        page("find_duplicates", Args.Fields(listOf(req("url", Ty.Url), opt("name", Ty.Name), opt("size", Ty.Num(0, Long.MAX_VALUE))))),
        page("pause_task", Args.Fields(ID)),
        page("resume_task", Args.Fields(ID)),
        page("cancel_task", Args.Fields(ID)),
        page("remove_task", Args.Fields(listOf(req("id", Ty.Id), opt("delete_file", Ty.Bool)))),
        page("resume_interrupted", Args.None),
        page("get_settings", Args.None),
        page("save_settings", Args.Settings),
        page("clear_proxy_credentials", Args.None),
        page("tools_status", Args.None),
        page("analyze_link", Args.Fields(listOf(req("url", Ty.Url)))),
        page("cancel_analyze", Args.None),
        page("grab_start", Args.Fields(listOf(req("options", Ty.Obj)))),
        page("grab_status", Args.Fields(ID)),
        page("grab_files", Args.Fields(ID)),
        page("grab_cancel", Args.Fields(ID)),
        page("grab_forget", Args.Fields(ID)),
        page("grab_queue", Args.Fields(listOf(req("id", Ty.Id), req("indexes", Ty.IntList(10_000, 1_000_000)), opt("subfolder", Ty.Bool)))),
        page("ai_verify", Args.Bounded(AI)),
        page("ai_chat", Args.Bounded(AI)),
        page("ai_link", Args.Bounded(AI)),
        page("ai_task", Args.Bounded(AI)),
        page("ai_categorize", Args.Bounded(AI)),
        page("ai_cancel", Args.Fields(AI_CANCEL)),
        page("ai_duplicates", Args.Bounded(emptyList())),
        page("ai_link_signals", Args.Bounded(emptyList())),
        // Kotlin only: hands the proxy password from the Keystore to the core's memory.
        kotlin("proxy_credentials_restore", Args.Fields(listOf(req("username", Ty.Str(256)), req("password", Ty.Str(1024)), opt("endpoint", Ty.Str(2048))))),
        // A media download chosen from an analysis. It exists only with the `media` feature, and only with this schema.
        page("add_media", Args.Media, feature = "media"),
    )

    /** Features switched on in this build. */
    val features: Set<String> = PRODUCT_FEATURES

    // ---- the entry point ----

    /** Checks one call. [fromKotlin] marks calls Kotlin makes itself; the page's calls are always [Origin.PAGE]. */
    fun vet(callId: String, cmd: String, args: String?, fromKotlin: Boolean = false, enabled: Set<String> = features): Verdict {
        val shownId = callId.take(80)
        fun no(code: String, msg: String) = Verdict.Refuse(shownId, Rejection(code, msg))
        val origin = originOf(callId) ?: return no("bad_call", "the call id is not valid")
        if (origin == Origin.KOTLIN && !fromKotlin) return no("bad_call", "the call id is not valid")
        if (cmd.isEmpty() || cmd.length > 48 || !cmd.all { it in 'a'..'z' || it == '_' }) return no("unsupported", "unknown command")
        val spec = COMMANDS.firstOrNull { it.name == cmd } ?: return no("unsupported", "'$cmd' is not available on this device")
        if (spec.origin == Origin.KOTLIN && origin != Origin.KOTLIN) return no("forbidden", "'$cmd' cannot be called from the page")
        if (spec.feature != null && spec.feature !in enabled) return no("unsupported", "'$cmd' is not available on this device")
        val text = args ?: ""
        val maxBytes = if (spec.args is Args.Media) MAX_MEDIA_ARGS_BYTES else MAX_ARGS_BYTES
        val maxNodes = if (spec.args is Args.Media) MAX_MEDIA_NODES else MAX_NODES
        // Bytes, not characters: that is what the core receives.
        if (text.length > maxBytes || text.toByteArray(Charsets.UTF_8).size > maxBytes) return no("args_too_large", "the arguments are too large")
        if (nesting(text) > MAX_DEPTH) return no("bad_arguments", "the arguments are nested too deeply")
        val value: Any? = try {
            if (text.isBlank()) JSONObject.NULL else JSONTokenerStrict.parse(text)
        } catch (_: JSONException) {
            return no("bad_json", "the arguments are not valid JSON")
        } catch (_: StackOverflowError) {
            return no("bad_json", "the arguments are not valid JSON")
        }
        if (count(value) > maxNodes) return no("args_too_large", "the arguments hold too many values")
        val problem = try {
            checkArgs(spec, cmd, value)
        } catch (_: Exception) {
            "the arguments are not valid"
        }
        if (problem != null) return no("bad_arguments", problem)
        val canonical = if (value === JSONObject.NULL || value == null) "null" else value.toString()
        return Verdict.Pass(Vetted.of(callId, cmd, canonical))
    }

    /** `Origin` from the call id, or null if the id is not acceptable. */
    fun originOf(callId: String): Origin? {
        if (callId.isNotEmpty() && callId.length <= 16 && callId.all { it in '0'..'9' }) return Origin.PAGE
        val p = callId.split(":")
        if (p.size == 3 && p[0] == "k" && callId.length <= 80 && p[1].isNotEmpty() && p[1].all { it in 'a'..'z' || it == '_' } &&
            p[2].isNotEmpty() && p[2].all { it in '0'..'9' }
        ) return Origin.KOTLIN
        return null
    }

    /** The commands the page may call, for tests and cross-checks. */
    fun pageCommands(): List<String> =
        COMMANDS.filter { it.origin == Origin.PAGE && (it.feature == null || it.feature in PRODUCT_FEATURES) }.map { it.name }

    fun kotlinCommands(): List<String> = COMMANDS.filter { it.origin == Origin.KOTLIN }.map { it.name }

    fun settingsKeys(): List<String> = SETTINGS.map { it.key }

    // ---- JSON handling ----

    /** org.json is lenient (single quotes, comments, unquoted keys); only strict JSON is accepted here. */
    private object JSONTokenerStrict {
        fun parse(text: String): Any {
            val t = text.trim()
            if (t.isEmpty()) throw JSONException("empty")
            // Strict JSON never starts a value with anything but these.
            val first = t[0]
            if (first != '{' && first != '[' && t != "null") throw JSONException("arguments must be an object, an array or null")
            if (hasLenientSyntax(t)) throw JSONException("not strict JSON")
            if (t == "null") return JSONObject.NULL
            // One value and nothing after it (the parser itself would ignore trailing text).
            val tokener = JSONTokener(t)
            val value = tokener.nextValue()
            if (tokener.nextClean() != '\u0000') throw JSONException("text after the value")
            return value
        }

        /** Single quotes, comments (slash-slash or slash-star) and `;` separators outside of double-quoted strings. */
        private fun hasLenientSyntax(s: String): Boolean {
            var inStr = false
            var i = 0
            while (i < s.length) {
                val c = s[i]
                if (inStr) {
                    if (c == '\\') i++ else if (c == '"') inStr = false
                } else when (c) {
                    '"' -> inStr = true
                    '\'', ';', '#' -> return true
                    '/' -> if (i + 1 < s.length && (s[i + 1] == '/' || s[i + 1] == '*')) return true
                    '=' -> return true
                }
                i++
            }
            return inStr
        }
    }

    /** Deepest nesting of `[` and `{` outside strings, found without recursion so it cannot overflow the stack. */
    private fun nesting(s: String): Int {
        var depth = 0
        var deepest = 0
        var inStr = false
        var i = 0
        while (i < s.length) {
            val c = s[i]
            if (inStr) {
                if (c == '\\') i++ else if (c == '"') inStr = false
            } else when (c) {
                '"' -> inStr = true
                '[', '{' -> { depth++; if (depth > deepest) deepest = depth; if (deepest > MAX_DEPTH + 1) return deepest }
                ']', '}' -> depth--
            }
            i++
        }
        return deepest
    }

    /** Number of values, counted with an explicit stack. */
    private fun count(root: Any?): Int {
        var n = 0
        val stack = ArrayDeque<Any?>()
        stack.addLast(root)
        while (stack.isNotEmpty()) {
            val v = stack.removeLast()
            n++
            if (n > MAX_MEDIA_NODES * 2) return n
            when (v) {
                is JSONObject -> v.keys().forEach { k -> stack.addLast(v.opt(k.toString())) }
                is JSONArray -> for (i in 0 until v.length()) stack.addLast(v.opt(i))
            }
        }
        return n
    }

    // ---- argument checks: null means fine, otherwise a short reason that never echoes the input ----

    private fun checkArgs(spec: Spec, cmd: String, v: Any?): String? {
        when (val a = spec.args) {
            Args.None -> return if (v === JSONObject.NULL || v == null || (v is JSONObject && v.length() == 0)) null else "'$cmd' takes no arguments"
            is Args.Fields -> fieldsOf(v, a.fields, true)?.let { return it }
            is Args.Bounded -> fieldsOf(v, a.fields, false)?.let { return it }
            Args.Settings -> {
                val o = v as? JSONObject ?: return "the arguments must be an object"
                if (o.length() != 1) return "expected { settings }"
                val s = o.opt("settings") ?: return "settings is missing"
                fieldsOf(s, SETTINGS, true)?.let { return it }
            }
            Args.Media -> {
                val o = v as? JSONObject ?: return "the arguments must be an object"
                val items = o.optJSONArray("items") ?: return "items is missing"
                if (o.length() != 1 || items.length() < 1 || items.length() > 100) return "items must hold 1 to 100 entries"
                val f = listOf(req("source_url", Ty.Url), req("title", Ty.Str(500)), req("plan", Ty.Plan))
                for (i in 0 until items.length()) fieldsOf(items.opt(i), f, true)?.let { return it }
            }
        }
        if (cmd == "grab_start") {
            val o = (v as? JSONObject)?.opt("options")
            fieldsOf(o, GRAB_OPTIONS, true)?.let { return it }
        }
        return null
    }

    private fun fieldsOf(v: Any?, fields: List<F>, strict: Boolean): String? {
        val o = v as? JSONObject ?: return "the arguments must be an object"
        if (strict) {
            val known = fields.map { it.key }.toSet()
            val it = o.keys()
            while (it.hasNext()) if (it.next().toString() !in known) return "an unexpected field was sent"
        }
        for (f in fields) {
            if (!o.has(f.key)) {
                if (f.required) return "'${f.key}' is required"
                continue
            }
            typed(f.key, f.ty, o.opt(f.key))?.let { return it }
        }
        return null
    }

    private fun noControl(s: String) = s.none { it.isISOControl() }

    private fun isIdChar(c: Char) = c in 'a'..'z' || c in 'A'..'Z' || c in '0'..'9' || c == '_' || c == '-'

    private fun typed(key: String, ty: Ty, v: Any?): String? {
        fun bad(why: String) = "'$key' $why"
        return when (ty) {
            Ty.Id -> if (v is String && v.length in 1..64 && v.all(::isIdChar)) null else bad("is not a valid id")
            Ty.Url -> if (v is String && v.length <= 8192 && noControl(v) &&
                (v.startsWith("http://", ignoreCase = true) || v.startsWith("https://", ignoreCase = true))
            ) null else bad("must be an http or https address")
            Ty.Name -> if (v is String && v.isNotEmpty() && v.codePointCount(0, v.length) <= 255 && noControl(v) &&
                '/' !in v && '\\' !in v && v != "." && v != ".."
            ) null else bad("is not a valid file name")
            Ty.Bool -> if (v is Boolean) null else bad("must be true or false")
            is Ty.Str -> if (v is String && v.codePointCount(0, v.length) <= ty.max && '\u0000' !in v) null else bad("is not valid text or is too long")
            is Ty.Num -> if ((v is Int || v is Long) && (v as Number).toLong() in ty.lo..ty.hi) null else bad("is out of range")
            is Ty.StrList -> if (v is JSONArray && v.length() <= ty.maxLen &&
                (0 until v.length()).all { val s = v.opt(it); s is String && s.codePointCount(0, s.length) <= ty.max }
            ) null else bad("is not a valid list")
            is Ty.IntList -> if (v is JSONArray && v.length() <= ty.maxLen &&
                (0 until v.length()).all { val n = v.opt(it); (n is Int || n is Long) && (n as Number).toLong() in 0..ty.max }
            ) null else bad("is not a valid list")
            Ty.Pairs -> if (v is JSONArray && v.length() <= 20 && (0 until v.length()).all { i ->
                    val p = v.opt(i)
                    p is JSONArray && p.length() == 2 && (0..1).all { j -> val s = p.opt(j); s is String && s.length <= 4096 && '\u0000' !in s }
                }
            ) null else bad("is not a valid list of header pairs")
            Ty.Empty -> if (v === JSONObject.NULL || v == null || (v is String && v.isBlank())) null else bad("cannot be set on this device")
            Ty.EmptyMap -> if (v === JSONObject.NULL || v == null || (v is JSONObject && v.length() == 0)) null else bad("cannot be set on this device")
            Ty.Obj -> if (v is JSONObject) null else bad("must be an object")
            Ty.Plan -> plan(key, v)
        }
    }

    // ---- a media plan ----

    private fun isHttpUrl(v: Any?): Boolean =
        v is String && v.length <= 8192 && noControl(v) && (v.startsWith("http://", ignoreCase = true) || v.startsWith("https://", ignoreCase = true))

    private fun hasOnly(o: JSONObject, names: Set<String>): Boolean {
        val it = o.keys()
        while (it.hasNext()) if (it.next().toString() !in names) return false
        return true
    }

    /** A plan as `DownloadPlan` writes it: only these fields, http(s) addresses, a closed list of file types. */
    private fun plan(key: String, v: Any?): String? {
        fun bad(why: String) = "'$key' $why"
        val o = v as? JSONObject ?: return bad("must be a download plan")
        if (!hasOnly(o, setOf("title", "streams", "output_ext", "expected_duration", "mux"))) return bad("has a field a plan does not have")
        typed("title", Ty.Str(500), o.opt("title"))?.let { return it }
        if (o.opt("output_ext") !in OUTPUT_EXTENSIONS) return bad("names a file type that is not allowed")
        val dur = o.opt("expected_duration")
        if (!(dur == null || dur === JSONObject.NULL || (dur is Number && dur.toDouble().let { it.isFinite() && it in 0.0..864_000.0 }))) return bad("has an invalid duration")
        val mux = o.opt("mux") as? JSONObject
        if (mux == null || mux.length() != 1 || mux.opt("allow_reencode") !is Boolean) return bad("has an invalid mux policy")
        val streams = o.opt("streams") as? JSONArray ?: return bad("has no streams")
        if (streams.length() < 1 || streams.length() > MAX_PLAN_STREAMS) return bad("must have one or two streams")
        for (i in 0 until streams.length()) stream(key, streams.opt(i))?.let { return it }
        return null
    }

    private fun stream(key: String, st: Any?): String? {
        fun bad(why: String) = "'$key' $why"
        val o = st as? JSONObject ?: return bad("has an invalid stream")
        if (!hasOnly(o, setOf("role", "source", "headers", "ext", "expect_video", "expect_audio", "est_size"))) return bad("has a stream field that does not exist")
        if (o.opt("role") !in setOf("Video", "Audio", "Muxed")) return bad("has an invalid stream role")
        val ext = o.opt("ext")
        if (!(ext is String && ext.length in 1..8 && ext.all { it in 'a'..'z' || it in 'A'..'Z' || it in '0'..'9' })) return bad("has an invalid stream extension")
        if (o.opt("expect_video") !is Boolean || o.opt("expect_audio") !is Boolean) return bad("has an invalid stream flag")
        val size = o.opt("est_size")
        if (!(size == null || size === JSONObject.NULL || ((size is Int || size is Long) && (size as Number).toLong() >= 0))) return bad("has an invalid size")
        val headers = o.opt("headers") as? JSONArray ?: return bad("has invalid headers")
        if (headers.length() > 20) return bad("has invalid headers")
        for (i in 0 until headers.length()) {
            val h = headers.opt(i) as? JSONArray
            val n = h?.opt(0)
            val x = h?.opt(1)
            val ok = h != null && h.length() == 2 && n is String && x is String && n.isNotEmpty() && n.length <= 4096 && x.length <= 4096 &&
                n.all { it in 'a'..'z' || it in 'A'..'Z' || it in '0'..'9' || it == '-' } && noControl(x)
            if (!ok) return bad("has invalid headers")
        }
        val src = o.opt("source") as? JSONObject ?: return bad("has an invalid source")
        if (src.length() != 1) return bad("has an invalid source")
        val kind = src.keys().next().toString()
        val body = src.opt(kind) as? JSONObject ?: return bad("has an invalid source")
        return when (kind) {
            "Progressive" -> if (body.length() == 1 && isHttpUrl(body.opt("url"))) null else bad("has an invalid source")
            "Hls" -> if (body.length() == 1 && isHttpUrl(body.opt("playlist_url"))) null else bad("has an invalid source")
            "Segments" -> {
                val init = body.opt("init")
                val segs = body.opt("segments") as? JSONArray
                val ok = body.length() == 2 && (init == null || init === JSONObject.NULL || isHttpUrl(init)) && segs != null &&
                    segs.length() in 1..MAX_PLAN_SEGMENTS && (0 until segs.length()).all { isHttpUrl(segs.opt(it)) }
                if (ok) null else bad("has an invalid segment list")
            }
            else -> bad("has an invalid source")
        }
    }

    // ---- what the WebView may load ----

    /** The only address the page itself and everything it loads may have: the app's own screens. */
    const val APP_PAGE = "file:///android_asset/ui/index.html"
    private const val APP_PREFIX = "file:///android_asset/ui/"

    /** True for the app's own files; false for the web, other files, content providers and everything else. */
    fun isAppAsset(url: String): Boolean {
        if (!url.startsWith(APP_PREFIX) || url.length > 512) return false
        val rest = url.substring(APP_PREFIX.length).substringBefore('?').substringBefore('#')
        return rest.isNotEmpty() && '\\' !in rest && rest.split('/').none { it == ".." || it == "." || it.contains("%2e", ignoreCase = true) || it.contains("%2f", ignoreCase = true) }
    }

    // ---- the other doors of NovaHost (not `invoke`) ----

    /** A task id as the engine makes them: letters, digits, `_` and `-`. */
    fun validId(s: String): Boolean = s.length in 1..64 && s.all(::isIdChar)

    /** The file for [path] only if it really is inside [root] (symbolic links and `..` resolved); otherwise null. */
    fun fileInside(root: File, path: String): File? {
        if (path.isEmpty() || path.length > 4096 || path.any { it.isISOControl() }) return null
        return try {
            val base = root.canonicalFile
            val f = File(path).canonicalFile
            if (f.path.startsWith(base.path + File.separator) && f.isFile) f else null
        } catch (_: Exception) {
            null
        }
    }

    /** A folder name for [Publisher]: short and without control characters ([Publisher.cleanPath] does the rest). */
    fun validFolderText(s: String): Boolean = s.length <= 200 && noControl(s)

    fun validSaveMode(mode: String) = mode == "single" || mode == "type"

    fun validText(s: String, max: Int) = s.length <= max && '\u0000' !in s

    /** An API key typed by the user: printable text, 8 to 512 characters. */
    fun validApiKey(s: String): Boolean = s.trim().length in 8..512 && noControl(s.trim())

    /**
     * The list of schedules the page sends. At most 8, each with only known fields of the right type
     * (see [Scheduler]). Returns the JSON to store, or null if the list is not acceptable.
     */
    fun vetSchedules(json: String): String? {
        if (json.length > 64 * 1024 || nesting(json) > 4) return null
        return try {
            val arr = JSONArray(json)
            if (arr.length() > 8) return null
            val known = setOf("id", "name", "on", "start", "stopOn", "stop", "days", "limit", "after", "mode", "date", "tasks", "parallel", "connections", "wifi", "retry")
            for (i in 0 until arr.length()) {
                val o = arr.optJSONObject(i) ?: return null
                val keys = o.keys()
                while (keys.hasNext()) if (keys.next().toString() !in known) return null
                if (o.has("id") && !(o.opt("id") is String && validId(o.getString("id")))) return null
                if (o.has("name") && !(o.opt("name") is String && o.getString("name").length <= 80 && noControl(o.getString("name")))) return null
                for (b in listOf("on", "stopOn", "wifi", "retry")) if (o.has(b) && o.opt(b) !is Boolean) return null
                for (t in listOf("start", "stop")) if (o.has(t) && !(o.opt(t) is String && o.getString(t).length <= 8)) return null
                if (o.has("limit") && !((o.opt("limit") is Int || o.opt("limit") is Long) && o.getLong("limit") in 0..10_000_000)) return null
                if (o.has("after") && o.opt("after") !in listOf("none", "exit")) return null
                if (o.has("mode") && o.opt("mode") !in listOf("repeat", "once")) return null
                if (o.has("date") && !(o.opt("date") is String && o.getString("date").let { it.isEmpty() || Regex("\\d{4}-\\d{2}-\\d{2}").matches(it) })) return null
                for ((k, max) in listOf("parallel" to 16, "connections" to 32)) if (o.has(k) && !((o.opt(k) is Int || o.opt(k) is Long) && o.getLong(k) in 0..max)) return null
                if (o.has("tasks")) {
                    val l = o.optJSONArray("tasks") ?: return null
                    if (l.length() > 200 || (0 until l.length()).any { l.opt(it).let { x -> !(x is String && validId(x)) } }) return null
                }
                if (o.has("days")) {
                    val d = o.optJSONArray("days") ?: return null
                    if (d.length() > 7 || (0 until d.length()).any { d.opt(it).let { x -> !((x is Int || x is Long) && (x as Number).toLong() in 0..6) } }) return null
                }
            }
            arr.toString()
        } catch (_: Exception) {
            null
        }
    }
}
