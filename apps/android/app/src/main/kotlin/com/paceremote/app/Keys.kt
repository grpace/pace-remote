package com.paceremote.app

import android.app.KeyguardManager
import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.security.keystore.StrongBoxUnavailableException
import android.security.keystore.UserNotAuthenticatedException
import android.util.Log
import androidx.biometric.BiometricManager.Authenticators.BIOMETRIC_STRONG
import androidx.biometric.BiometricManager.Authenticators.DEVICE_CREDENTIAL
import androidx.biometric.BiometricPrompt
import androidx.core.content.ContextCompat
import androidx.fragment.app.FragmentActivity
import androidx.lifecycle.DefaultLifecycleObserver
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import uniffi.pace_client.AndroidKeystore
import uniffi.pace_client.ClientException
import uniffi.pace_client.RootKeyStore
import java.io.File
import java.io.FileOutputStream
import java.lang.ref.WeakReference
import java.security.KeyPairGenerator
import java.security.KeyStore
import java.security.PrivateKey
import java.security.Signature
import java.security.interfaces.ECPublicKey
import java.security.spec.ECGenParameterSpec
import java.util.concurrent.CountDownLatch
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

private const val PROVIDER = "AndroidKeyStore"

/**
 * The Android Keystore, as the Rust core's key store asks for it
 * (`pace_network::keystore::android`): the four calls it needs and nothing
 * else. Which key is made, the note that finds it again and every check
 * are in the core.
 *
 * A key made here is a P-256 signing key that never leaves the Keystore:
 * in the StrongBox chip where the device has one, else in its trusted
 * environment. It is usable while the device is unlocked or locked, like
 * the connection it signs for, and is not in a backup.
 */
class DeviceKeystore(private val context: Context) : AndroidKeystore {
    private val store: KeyStore by lazy { KeyStore.getInstance(PROVIDER).apply { load(null) } }

    private fun failed(what: String, e: Throwable? = null): ClientException =
        ClientException.Failed(if (e == null) what else "$what: ${e.message ?: e.javaClass.simpleName}")

    override fun create(alias: String): ByteArray {
        if (store.containsAlias(alias)) throw failed("the Keystore already has a key under that name")
        fun make(strongBox: Boolean) {
            val spec = KeyGenParameterSpec.Builder(alias, KeyProperties.PURPOSE_SIGN)
                .setAlgorithmParameterSpec(ECGenParameterSpec("secp256r1"))
                .setDigests(KeyProperties.DIGEST_SHA256)
                .apply { if (strongBox && Build.VERSION.SDK_INT >= 28) setIsStrongBoxBacked(true) }
                .build()
            KeyPairGenerator.getInstance(KeyProperties.KEY_ALGORITHM_EC, PROVIDER)
                .apply { initialize(spec) }
                .generateKeyPair()
        }
        val hasStrongBox = Build.VERSION.SDK_INT >= 28 &&
            context.packageManager.hasSystemFeature(PackageManager.FEATURE_STRONGBOX_KEYSTORE)
        try {
            try {
                make(hasStrongBox)
            } catch (e: Exception) {
                // A StrongBox that is there and will not make the key: the
                // trusted environment makes it.
                if (hasStrongBox && (e is StrongBoxUnavailableException || e.cause is StrongBoxUnavailableException)) {
                    make(false)
                } else {
                    throw e
                }
            }
        } catch (e: Exception) {
            throw failed("the Keystore wouldn't make a key", e)
        }
        Log.i("pace", "keystore: made the device key${if (hasStrongBox) " (StrongBox asked)" else ""}")
        return public(alias)
    }

    override fun public(alias: String): ByteArray {
        val certificate = try {
            store.getCertificate(alias)
        } catch (e: Exception) {
            throw failed("the Keystore couldn't be read", e)
        } ?: throw failed("the Keystore has no key under the name this device's note gives")
        val key = certificate.publicKey as? ECPublicKey ?: throw failed("the Keystore's key isn't a P-256 key")
        // An uncompressed point: 4, then X and Y as 32 bytes each.
        val out = ByteArray(65)
        out[0] = 4
        for ((value, end) in listOf(key.w.affineX to 33, key.w.affineY to 65)) {
            val bytes = value.toByteArray().dropWhile { it == 0.toByte() }.toByteArray()
            if (bytes.size > 32) throw failed("the Keystore's key isn't a P-256 key")
            bytes.copyInto(out, end - bytes.size)
        }
        return out
    }

    override fun sign(alias: String, message: ByteArray): ByteArray = try {
        val key = store.getKey(alias, null) as? PrivateKey ?: throw failed("the Keystore has no such key")
        Signature.getInstance("SHA256withECDSA").run {
            initSign(key)
            update(message)
            sign()
        }
    } catch (e: ClientException) {
        throw e
    } catch (e: Exception) {
        throw failed("the Keystore wouldn't sign", e)
    }

    override fun delete(alias: String) {
        runCatching { store.deleteEntry(alias) }
    }
}

/**
 * Where a phone or tablet that is an admin device keeps the fleet's root
 * key (docs/security.md, "The Root Key on a Phone"): a file in the app's
 * own no-backup folder, encrypted by a Keystore key that works only on a
 * device with a screen lock and only after its fingerprint, face, PIN,
 * pattern or password says the person is here. One check covers one
 * change (or one reading of the activity), which may read the key more
 * than once: the Rust core says which change each reading is for and
 * calls `forget()` when the change is done, and the app when it leaves
 * the foreground, so the next change, and any other change started
 * meanwhile, asks again. The system's prompt says the change ("Remove
 * studio from your fleet"). Only this app can use the Keystore key, so
 * the words are always the app's.
 *
 * The core asks for the key when it signs and lets it go when done; it is
 * never written anywhere but that encrypted file.
 */
class RootKeyVault(private val context: Context, name: String) : RootKeyStore {
    private val baseAlias = "pace-remote-root-$name"
    private val file = File(context.noBackupFilesDir, "root-key-$name.bin")
    private val store: KeyStore by lazy { KeyStore.getInstance(PROVIDER).apply { load(null) } }
    private val word get() = ThisDevice.word

    /** The activity the system's question is put over. */
    @Volatile
    var activity: WeakReference<FragmentActivity>? = null

    /** When the person was last checked: one check covers a minute. */
    @Volatile
    private var checkedAt = 0L

    /**
     * The change the person was last checked for; null when it was to
     * keep a key (a fleet created or taken over), whose walk the check
     * then covers.
     */
    @Volatile
    private var checkedFor: String? = null

    private fun noLock() = ClientException.Unavailable(
        "This $word has no screen lock",
        "Set a PIN, pattern or password in the Settings app first: the fleet key is kept only on a $word that has one.",
    )

    private fun needed() = ClientException.Unavailable(
        "Your fingerprint, face or screen lock is needed",
        "The fleet key is used only after one of them. Nothing changed.",
    )

    private fun secure(): Boolean =
        (context.getSystemService(Context.KEYGUARD_SERVICE) as KeyguardManager).isDeviceSecure

    private fun wrappingKey(keyAlias: String, create: Boolean): SecretKey? {
        (store.getKey(keyAlias, null) as? SecretKey)?.let { return it }
        if (!create) return null
        val spec = KeyGenParameterSpec.Builder(keyAlias, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .setUserAuthenticationRequired(true)
            .apply {
                if (Build.VERSION.SDK_INT >= 30) {
                    setUserAuthenticationParameters(
                        MAX_KEYSTORE_REUSE_SECONDS, KeyProperties.AUTH_BIOMETRIC_STRONG or KeyProperties.AUTH_DEVICE_CREDENTIAL,
                    )
                } else {
                    @Suppress("DEPRECATION")
                    setUserAuthenticationValidityDurationSeconds(MAX_KEYSTORE_REUSE_SECONDS)
                }
            }
            .build()
        return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, PROVIDER).run {
            init(spec)
            generateKey()
        }
    }

    var onStateChanged: ((Boolean) -> Unit)? = null

    /** Remaining minutes in the active foreground Admin Unlock session, or null when locked/expired. */
    val remainingMinutes: Int?
        get() {
            val windowSec = Settings.adminUnlock.seconds
            if (windowSec <= 0 || checkedAt <= 0L) {
                if (checkedAt > 0L) forget()
                return null
            }
            val leftMs = windowSec * 1000L - (System.currentTimeMillis() - checkedAt)
            if (leftMs <= 0L) {
                forget()
                return null
            }
            return maxOf(1, kotlin.math.ceil(leftMs / 60_000.0).toInt())
        }

    /**
     * Asks the person through the system's BiometricPrompt unless a foreground
     * Admin Unlock session is active for a routine fleet edit. High-impact
     * changes (`freshAuth == true`) and Ask Every Time always prompt fresh.
     * Returns true if an existing foreground session was reused without prompting.
     */
    private fun check(change: String?, freshAuth: Boolean): Boolean {
        if (!secure()) throw noLock()
        val windowSec = Settings.adminUnlock.seconds
        val allowReuse = !freshAuth && windowSec > 0
        if (allowReuse && checkedAt > 0L && System.currentTimeMillis() - checkedAt < windowSec * 1000L) {
            return true
        }
        val says = change?.takeIf { it.isNotEmpty() }?.replaceFirstChar { it.uppercase() }
            ?: "Keep the fleet key on this $word."
        val activity = activity?.get() ?: throw needed()
        Log.i("pace", "root key: asking for the person")
        val done = CountDownLatch(1)
        var ok = false
        // Asked while the app is away (a join code typed on the admin
        // device meanwhile): the question waits for the person to come
        // back, since a prompt over a window nobody sees never shows.
        fun whenInFront(show: () -> Unit) {
            val lifecycle = activity.lifecycle
            if (lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED)) return show()
            lifecycle.addObserver(object : DefaultLifecycleObserver {
                override fun onResume(owner: LifecycleOwner) {
                    lifecycle.removeObserver(this)
                    show()
                }

                override fun onDestroy(owner: LifecycleOwner) {
                    lifecycle.removeObserver(this)
                    done.countDown()
                }
            })
        }
        ContextCompat.getMainExecutor(context).execute { whenInFront {
            val prompt = BiometricPrompt(
                activity, ContextCompat.getMainExecutor(context),
                object : BiometricPrompt.AuthenticationCallback() {
                    override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult) {
                        ok = true
                        done.countDown()
                    }

                    override fun onAuthenticationError(code: Int, message: CharSequence) {
                        Log.i("pace", "root key: the check ended ($code): $message")
                        done.countDown()
                    }
                },
            )
            val info = BiometricPrompt.PromptInfo.Builder()
                .setTitle("Confirm Fleet Change")
                // One description of two sentences: the PIN screen joins a
                // subtitle and a description with a comma.
                .setDescription("${says.trimEnd('.')}. Pace Remote checks that it's you before it changes your fleet.")
                .apply {
                    if (Build.VERSION.SDK_INT >= 30) {
                        setAllowedAuthenticators(BIOMETRIC_STRONG or DEVICE_CREDENTIAL)
                    } else {
                        @Suppress("DEPRECATION")
                        setDeviceCredentialAllowed(true)
                    }
                }
                .build()
            try {
                prompt.authenticate(info)
            } catch (e: Exception) {
                Log.w("pace", "root key: the prompt would not open", e)
                done.countDown()
            }
        } }
        done.await()
        Log.i("pace", "root key: the person ${if (ok) "answered" else "did not answer"}")
        if (!ok) throw needed()
        if (allowReuse) {
            checkedAt = System.currentTimeMillis()
            checkedFor = change
            onStateChanged?.invoke(true)
        }
        return false
    }

    private data class SealedBlob(val alias: String, val iv: ByteArray, val cipherStart: Int)

    private fun parseBlob(sealed: ByteArray): SealedBlob {
        if (sealed.size >= 5 + 2 + 12 + 16 &&
            sealed[0] == BLOB_MAGIC[0] &&
            sealed[1] == BLOB_MAGIC[1] &&
            sealed[2] == BLOB_MAGIC[2] &&
            sealed[3] == BLOB_MAGIC[3]
        ) {
            val suffixLen = sealed[4].toInt() and 0xFF
            val headerLen = 5 + suffixLen
            if (suffixLen in 2..48 && sealed.size >= headerLen + 12 + 16 && sealed[5] == 'v'.code.toByte()) {
                val suffix = String(sealed, 5, suffixLen, Charsets.UTF_8)
                if (suffix.all { it in 'a'..'z' || it in '0'..'9' || it == '-' }) {
                    return SealedBlob(
                        alias = "$baseAlias-$suffix",
                        iv = sealed.copyOfRange(headerLen, headerLen + 12),
                        cipherStart = headerLen + 12,
                    )
                }
            }
        }
        throw ClientException.Failed("The fleet key on this $word can't be read.")
    }

    private fun cipher(keyAlias: String, mode: Int, iv: ByteArray?): Cipher {
        val key = wrappingKey(keyAlias, create = mode == Cipher.ENCRYPT_MODE) ?: throw ClientException.Failed(
            "The fleet key on this $word can't be opened: the key that protects it is gone from the Keystore.",
        )
        return Cipher.getInstance("AES/GCM/NoPadding").apply {
            if (iv == null) init(mode, key) else init(mode, key, GCMParameterSpec(128, iv))
        }
    }

    private fun writeWrapped(pkcs8: ByteArray) {
        val oldAlias = if (file.exists()) {
            runCatching { parseBlob(file.readBytes()).alias }.getOrNull()
        } else {
            null
        }
        var suffix = "v${System.currentTimeMillis()}-${java.util.UUID.randomUUID().toString().take(8)}"
        var newAlias = "$baseAlias-$suffix"
        if (newAlias == oldAlias) {
            suffix = "${suffix}b"
            newAlias = "$baseAlias-$suffix"
        }
        val beside = File(file.path + ".new")
        try {
            val cipher = cipher(newAlias, Cipher.ENCRYPT_MODE, null)
            val suffixBytes = suffix.toByteArray(Charsets.UTF_8)
            val sealed = BLOB_MAGIC + byteArrayOf(suffixBytes.size.toByte()) + suffixBytes + cipher.iv + cipher.doFinal(pkcs8)
            FileOutputStream(beside).use { out ->
                out.write(sealed)
                out.flush()
                out.fd.sync()
            }
            if (!beside.renameTo(file)) throw ClientException.Failed("Couldn't keep the fleet key on this $word.")
        } catch (e: Throwable) {
            runCatching { beside.delete() }
            runCatching { store.deleteEntry(newAlias) }
            throw e
        }
        // Only delete the previous Keystore wrapping key AFTER the new sealed
        // blob is atomically committed on disk.
        if (oldAlias != null && oldAlias != newAlias) {
            runCatching { store.deleteEntry(oldAlias) }
        }
    }

    override fun load(to: String, freshAuth: Boolean): ByteArray? {
        if (!holds()) return null
        val reused = check(to, freshAuth)
        val sealed = file.readBytes()
        val blob = parseBlob(sealed)
        return try {
            cipher(blob.alias, Cipher.DECRYPT_MODE, blob.iv).doFinal(sealed, blob.cipherStart, sealed.size - blob.cipherStart)
        } catch (e: UserNotAuthenticatedException) {
            if (!reused) {
                forget()
                throw needed()
            }
            // The Keystore's own window ended before this app's did (the
            // screen locked meanwhile): ask afresh, once.
            forget()
            check(to, freshAuth = true)
            val pkcs8 = try {
                cipher(blob.alias, Cipher.DECRYPT_MODE, blob.iv).doFinal(sealed, blob.cipherStart, sealed.size - blob.cipherStart)
            } catch (retryErr: UserNotAuthenticatedException) {
                forget()
                throw needed()
            }
            if (!freshAuth && Settings.adminUnlock.seconds > 0) {
                checkedAt = System.currentTimeMillis()
                checkedFor = to
                onStateChanged?.invoke(true)
            }
            pkcs8
        } catch (e: ClientException) {
            throw e
        } catch (e: Exception) {
            forget()
            Log.w("pace", "root key: could not be read", e)
            throw ClientException.Failed("Couldn't read the fleet key from this $word's Keystore (${e.message}).")
        }
    }

    override fun save(pkcs8: ByteArray) {
        // Keeping a key is signing for the fleet too (a fleet created or
        // taken over, an admin device's key handed over): the person is
        // asked, once.
        val reused = check(null, freshAuth = false)
        try {
            try {
                writeWrapped(pkcs8)
            } catch (e: UserNotAuthenticatedException) {
                if (!reused) throw e
                forget()
                check(null, freshAuth = true)
                writeWrapped(pkcs8)
                if (Settings.adminUnlock.seconds > 0) {
                    checkedAt = System.currentTimeMillis()
                    checkedFor = null
                    onStateChanged?.invoke(true)
                }
            }
        } catch (e: UserNotAuthenticatedException) {
            forget()
            throw needed()
        } catch (e: ClientException) {
            throw e
        } catch (e: Exception) {
            Log.w("pace", "root key: could not be kept", e)
            throw ClientException.Failed("Couldn't keep the fleet key in this $word's Keystore (${e.message}).")
        }
        Log.i("pace", "root key: kept on this $word, behind its screen lock")
    }

    /** Whether a key is kept, without asking the person. */
    override fun holds(): Boolean = file.exists()

    override fun delete() {
        val currentAlias = if (file.exists()) {
            runCatching { parseBlob(file.readBytes()).alias }.getOrNull()
        } else {
            null
        }
        file.delete()
        if (currentAlias != null) runCatching { store.deleteEntry(currentAlias) }
        runCatching {
            val prefix = "$baseAlias-"
            store.aliases().toList()
                .filter { it.startsWith(prefix) && VERSIONED_SUFFIX.matches(it.removePrefix(prefix)) }
                .forEach { store.deleteEntry(it) }
        }
        forget()
    }

    /**
     * Admin Unlock asked for ahead of a change: the screen lock now, so the
     * changes in the window Settings names don't ask again. Blocks until
     * the person answers: call it off the main thread.
     */
    fun unlock() {
        check("Unlock changes to your fleet.", freshAuth = false)
    }

    /** Immediately locks the active foreground Admin Unlock session. */
    override fun forget() {
        val was = checkedAt > 0
        checkedAt = 0
        checkedFor = null
        if (was) onStateChanged?.invoke(false)
    }

    /** Whether this device can keep the key at all: it has a screen lock. */
    override fun ready() {
        if (!secure()) throw noLock()
    }

    private companion object {
        /** Upper bound on Android Keystore wrapping-key validity (1 hour); app-level
         * `Settings.adminUnlock` enforces the user's exact window (0, 15m, or 1h). */
        const val MAX_KEYSTORE_REUSE_SECONDS = 60 * 60
        /** What a kept key's file starts with, before its Keystore alias. */
        val BLOB_MAGIC = byteArrayOf(0x50, 0x52, 0x4B, 0x32)
        /** Exact versioned alias suffix generated by `writeWrapped`, preventing sibling-vault matches. */
        val VERSIONED_SUFFIX = Regex("^v\\d+-[0-9a-f]{8}b?$")
    }
}
