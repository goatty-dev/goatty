package dev.goatty.mobile.core

import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyInfo
import android.security.keystore.KeyPermanentlyInvalidatedException
import android.security.keystore.KeyProperties
import android.security.keystore.StrongBoxUnavailableException
import android.util.AtomicFile
import android.util.Log
import java.io.File
import java.security.KeyFactory
import java.security.KeyPairGenerator
import java.security.KeyStore
import java.security.MessageDigest
import java.security.PrivateKey
import java.security.Signature
import java.security.spec.ECGenParameterSpec
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * Passwords and imported keys, each in a file of its own, encrypted with a
 * key that never leaves the phone's Keystore. [dir] isn't backed up: without
 * that key the files would be useless elsewhere.
 */
class Vault(private val dir: File) {
    private val keystore: KeyStore by lazy { KeyStore.getInstance(ANDROID).apply { load(null) } }

    private fun file(name: String): AtomicFile {
        val hash = MessageDigest.getInstance("SHA-256").digest(name.toByteArray())
        return AtomicFile(File(dir, hash.take(16).joinToString("") { "%02x".format(it) }))
    }

    @Synchronized
    private fun master(): SecretKey {
        (keystore.getKey(MASTER, null) as? SecretKey)?.let { return it }
        val spec = KeyGenParameterSpec.Builder(MASTER, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .build()
        return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, ANDROID).apply { init(spec) }.generateKey()
    }

    /** Null: there's nothing under this name. */
    fun get(name: String): ByteArray? {
        val data = try {
            file(name).readFully()
        } catch (_: java.io.FileNotFoundException) {
            return null
        }
        val cipher = Cipher.getInstance(AES)
        cipher.init(Cipher.DECRYPT_MODE, master(), GCMParameterSpec(128, data, 0, NONCE))
        // The name is part of it, so files can't be swapped.
        cipher.updateAAD(name.toByteArray())
        return cipher.doFinal(data, NONCE, data.size - NONCE)
    }

    fun put(name: String, value: ByteArray) {
        val cipher = Cipher.getInstance(AES)
        cipher.init(Cipher.ENCRYPT_MODE, master())
        cipher.updateAAD(name.toByteArray())
        val data = cipher.iv + cipher.doFinal(value)
        dir.mkdirs()
        val file = file(name)
        val out = file.startWrite()
        try {
            out.write(data)
            file.finishWrite(out)
        } catch (e: java.io.IOException) {
            file.failWrite(out)
            throw e
        }
    }

    fun delete(name: String) = file(name).delete()

    // ---- SSH keys that can't be read out ----

    /** Returns the public half as `SubjectPublicKeyInfo`. */
    fun createKey(id: String): ByteArray {
        val make = { strongBox: Boolean ->
            val spec = KeyGenParameterSpec.Builder(SSH + id, KeyProperties.PURPOSE_SIGN)
                .setAlgorithmParameterSpec(ECGenParameterSpec("secp256r1"))
                .setDigests(KeyProperties.DIGEST_SHA256)
                .setIsStrongBoxBacked(strongBox)
                .build()
            KeyPairGenerator.getInstance(KeyProperties.KEY_ALGORITHM_EC, ANDROID).apply { initialize(spec) }.generateKeyPair()
        }
        val pair = try {
            make(true)
        } catch (_: StrongBoxUnavailableException) {
            make(false)
        } catch (e: java.security.ProviderException) {
            // Some phones claim a StrongBox and then fail to use it.
            Log.w("goatty", "StrongBox: $e")
            make(false)
        }
        if (!inHardware(pair.private)) {
            deleteKey(id)
            throw IllegalStateException("This phone has no secure hardware for keys.")
        }
        return pair.public.encoded
    }

    @Suppress("DEPRECATION")
    private fun inHardware(key: PrivateKey): Boolean =
        (KeyFactory.getInstance(key.algorithm, ANDROID).getKeySpec(key, KeyInfo::class.java) as KeyInfo).isInsideSecureHardware

    fun deleteKey(id: String) {
        runCatching { keystore.deleteEntry(SSH + id) }
    }

    /** ECDSA with SHA-256, in ASN.1. */
    fun sign(id: String, data: ByteArray): ByteArray {
        val key = keystore.getKey(SSH + id, null) as? PrivateKey
            ?: throw IllegalStateException("The key is no longer on this phone. Create a new one and set it up again.")
        try {
            return Signature.getInstance("SHA256withECDSA").run {
                initSign(key)
                update(data)
                sign()
            }
        } catch (_: KeyPermanentlyInvalidatedException) {
            throw IllegalStateException("The phone's lock screen changed and Android threw the key away. Create a new one and set it up again.")
        }
    }

    private companion object {
        const val ANDROID = "AndroidKeyStore"
        const val AES = "AES/GCM/NoPadding"
        const val MASTER = "goatty-vault"
        const val SSH = "goatty-ssh-"
        const val NONCE = 12
    }
}
