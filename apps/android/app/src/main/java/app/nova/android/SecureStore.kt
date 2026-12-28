package app.nova.android

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * Keeps the user's AI API key encrypted with a key in Android Keystore.
 * A failed read never creates a replacement key and never erases the ciphertext.
 * The only destructive operation is [delete], which the UI calls after explicit confirmation.
 */
object SecureStore {
    private const val ALIAS = "ndm_ai_key"
    private const val PREFS = "nova_secure"

    private fun keystore(): KeyStore = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }

    /** Read-only lookup. In particular, this must not generate a new key when the old alias is missing. */
    private fun existingKey(): SecretKey? = try {
        keystore().getKey(ALIAS, null) as? SecretKey
    } catch (_: Exception) {
        null
    }

    /**
     * Called only while saving a newly verified key supplied by the user.
     * If an old alias exists but is no longer readable, replace that unusable alias only as part of this explicit
     * re-entry flow. A normal load or failed API request can never replace it.
     */
    private fun keyForSave(): SecretKey {
        existingKey()?.let { return it }

        val store = keystore()
        if (store.containsAlias(ALIAS)) {
            store.deleteEntry(ALIAS)
        }

        val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
        generator.init(
            KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .build(),
        )
        return generator.generateKey()
    }

    /** Save only a key the user has just verified. Commit synchronously and verify a read-back before reporting success. */
    fun save(c: Context, plain: String): Boolean {
        return try {
            if (plain.isBlank()) {
                false
            } else {
                val cipher = Cipher.getInstance("AES/GCM/NoPadding").apply { init(Cipher.ENCRYPT_MODE, keyForSave()) }
                val encrypted = cipher.doFinal(plain.toByteArray(Charsets.UTF_8))
                val saved = c.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit()
                    .putString("iv", Base64.encodeToString(cipher.iv, Base64.NO_WRAP))
                    .putString("ct", Base64.encodeToString(encrypted, Base64.NO_WRAP))
                    .commit()
                saved && load(c) == plain
            }
        } catch (_: Exception) {
            false
        }
    }

    /**
     * Decrypt with the existing Keystore entry only.
     * A missing, locked or invalidated alias returns null without generating a new key or clearing saved data.
     */
    fun load(c: Context): String? {
        return try {
            val prefs = c.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
            val iv = prefs.getString("iv", null) ?: return null
            val ciphertext = prefs.getString("ct", null) ?: return null
            val secret = existingKey() ?: return null
            val ivBytes = Base64.decode(iv, Base64.NO_WRAP)
            if (ivBytes.size != 12) return null
            val cipher = Cipher.getInstance("AES/GCM/NoPadding").apply {
                init(Cipher.DECRYPT_MODE, secret, GCMParameterSpec(128, ivBytes))
            }
            String(cipher.doFinal(Base64.decode(ciphertext, Base64.NO_WRAP)), Charsets.UTF_8)
        } catch (_: Exception) {
            null
        }
    }

    /** True only when the encrypted value can actually be decrypted on this device. */
    fun has(c: Context): Boolean = !load(c).isNullOrBlank()

    /** Lets the UI distinguish a missing key from ciphertext whose Keystore entry is currently unavailable. */
    fun hasStoredCiphertext(c: Context): Boolean {
        val prefs = c.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        return prefs.contains("iv") && prefs.contains("ct")
    }

    /** Removes the encrypted key and Keystore entry only after the user explicitly confirms deletion. */
    fun delete(c: Context) {
        c.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().clear().commit()
        runCatching { keystore().deleteEntry(ALIAS) }
    }
}
