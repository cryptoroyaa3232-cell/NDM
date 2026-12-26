package app.nova.android

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import org.json.JSONObject
import java.net.URI
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * The proxy user name and password, encrypted with an AES-GCM key that lives in the Android Keystore under its own
 * alias (`ndm_proxy_cred`, never the AI key's). Only the ciphertext and its IV are stored, in the app's private
 * area. The proxy *address* (no credentials) the secret belongs to is kept next to it, so that a secret saved for
 * one server is never sent to another.
 *
 * Life cycle: created when the user saves a proxy address with credentials; handed to the Rust core in memory at
 * app start ([restore]); removed when the proxy is cleared, changes to another server, or the user removes it.
 * The page is only told "saved / not saved"; the value is never given back to it.
 */
object ProxyStore {
    private const val ALIAS = "ndm_proxy_cred"
    private const val PREFS = "nova_proxy_secure"

    private fun key(): SecretKey {
        val ks = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        (ks.getKey(ALIAS, null) as? SecretKey)?.let { return it }
        val gen = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
        gen.init(
            KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .build(),
        )
        return gen.generateKey()
    }

    /** The address without `user:password@`, as `scheme://host[:port]`, or null if it is not an address. */
    fun endpointOf(proxy: String): String? = try {
        val u = URI(proxy.trim())
        val host = u.host?.lowercase()
        if (u.scheme == null || host == null) null else "${u.scheme.lowercase()}://$host" + (if (u.port >= 0) ":${u.port}" else "")
    } catch (_: Exception) {
        null
    }

    /** `user` and `password` typed into the address (`scheme://user:password@host:port`), already decoded. */
    fun userInfoOf(proxy: String): Pair<String, String>? = try {
        val info = URI(proxy.trim()).userInfo
        if (info.isNullOrEmpty()) null else {
            val i = info.indexOf(':')
            if (i < 0) Pair(info, "") else Pair(info.substring(0, i), info.substring(i + 1))
        }
    } catch (_: Exception) {
        null
    }

    /** Encrypts and stores. False if the phone could not do it; nothing is kept then. */
    fun save(c: Context, endpoint: String, user: String, password: String): Boolean = try {
        val plain = JSONObject().put("u", user).put("p", password).toString()
        val cipher = Cipher.getInstance("AES/GCM/NoPadding").apply { init(Cipher.ENCRYPT_MODE, key()) }
        val ct = cipher.doFinal(plain.toByteArray(Charsets.UTF_8))
        // commit() (not apply()): the caller must know it is really stored before the proxy address is saved.
        c.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit()
            .putString("iv", Base64.encodeToString(cipher.iv, Base64.NO_WRAP))
            .putString("ct", Base64.encodeToString(ct, Base64.NO_WRAP))
            .putString("endpoint", endpoint)
            .commit()
    } catch (_: Exception) {
        false
    }

    fun has(c: Context): Boolean = c.getSharedPreferences(PREFS, Context.MODE_PRIVATE).contains("ct")

    fun endpoint(c: Context): String? = c.getSharedPreferences(PREFS, Context.MODE_PRIVATE).getString("endpoint", null)

    /** Decrypts for the Rust core only (in memory); wrong or damaged data gives null, never an exception. */
    private fun load(c: Context): Pair<String, String>? = try {
        val p = c.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        val iv = p.getString("iv", null)
        val ct = p.getString("ct", null)
        if (iv == null || ct == null) null else {
            val cipher = Cipher.getInstance("AES/GCM/NoPadding")
                .apply { init(Cipher.DECRYPT_MODE, key(), GCMParameterSpec(128, Base64.decode(iv, Base64.NO_WRAP))) }
            val o = JSONObject(String(cipher.doFinal(Base64.decode(ct, Base64.NO_WRAP)), Charsets.UTF_8))
            Pair(o.getString("u"), o.getString("p"))
        }
    } catch (_: Exception) {
        null
    }

    /** Removes the ciphertext, the endpoint and the Keystore key: nothing of it is left on the phone. */
    fun delete(c: Context) {
        c.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().clear().commit()
        runCatching { KeyStore.getInstance("AndroidKeyStore").apply { load(null) }.deleteEntry(ALIAS) }
    }

    /** At app start: gives the core its credentials for this session. Wrong or unreadable data is removed. */
    fun restore(c: Context) {
        if (!has(c)) return
        val cred = load(c)
        val endpoint = endpoint(c)
        if (cred == null || endpoint == null) {
            delete(c)
            return
        }
        Bridge.call(
            "proxy_credentials_restore",
            JSONObject().put("username", cred.first).put("password", cred.second).put("endpoint", endpoint),
        )
    }

    /**
     * Keeps the Keystore copy in step with a `save_settings` call before it reaches the core.
     * Returns true to go on; false means the phone could not store the password securely: the call must be
     * answered with an error and not sent on (so nothing is saved, and the password is not kept anywhere else).
     */
    fun beforeSave(c: Context, args: String): Boolean {
        return try {
            val proxy = JSONObject(args.ifBlank { "{}" }).optJSONObject("settings")?.optString("proxy", "")?.trim() ?: return true
            val endpoint = endpointOf(proxy)
            val typed = userInfoOf(proxy)
            when {
                endpoint == null -> { if (proxy.isEmpty()) delete(c); true }      // cleared (an unparsable address is left to the core)
                typed != null -> save(c, endpoint, typed.first, typed.second) // new credentials
                has(c) && endpoint(c) != endpoint -> { delete(c); true }      // another server: never send them there
                else -> true                                                  // same proxy: keep what is stored
            }
        } catch (_: Exception) {
            true
        }
    }
}
