package com.homecommand.app

import android.os.Build
import android.os.Handler
import android.os.Looper
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import android.util.Log
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel
import java.io.ByteArrayInputStream
import java.io.IOException
import java.net.Socket
import java.net.URL
import java.security.KeyPairGenerator
import java.security.KeyStore
import java.security.MessageDigest
import java.security.Principal
import java.security.PrivateKey
import java.security.Signature
import java.security.cert.CertificateException
import java.security.cert.CertificateFactory
import java.security.cert.X509Certificate
import java.security.spec.ECGenParameterSpec
import java.util.concurrent.Executors
import javax.net.ssl.HttpsURLConnection
import javax.net.ssl.SSLContext
import javax.net.ssl.SSLEngine
import javax.net.ssl.SSLSocketFactory
import javax.net.ssl.X509ExtendedKeyManager
import javax.net.ssl.X509TrustManager

/**
 * The phone's side of pairing and of every request to the hub
 * (`lib/hub/hub_tls.dart` calls it).
 *
 * The phone's key is made in the Android Keystore and never leaves it. After
 * pairing, the Keystore entry also holds the certificate the hub signed and
 * the hub's CA. Every connection checks the hub's certificate chains to the CA
 * whose fingerprint the pairing QR code gave ("pin"), and shows the phone's
 * certificate if it was signed by that CA.
 */
class HubTls : MethodChannel.MethodCallHandler {
    companion object {
        const val CHANNEL = "homecommand/hub_tls"
        private const val ALIAS = "hub-client"

        /** base64url SHA-256, as the hub names certificates. */
        fun fingerprint(der: ByteArray): String = Base64.encodeToString(
            MessageDigest.getInstance("SHA-256").digest(der),
            Base64.URL_SAFE or Base64.NO_PADDING or Base64.NO_WRAP,
        )
    }

    /** The link the app was started with (debug builds use it to pair). */
    var startLink: String? = null

    private val executor = Executors.newCachedThreadPool()
    private val main = Handler(Looper.getMainLooper())

    /** Rebuilt whenever the pin or the stored certificate changes. */
    private var sockets: Pair<String, SSLSocketFactory>? = null

    private class WrongHubException : CertificateException("not the hub this phone pairs with")

    override fun onMethodCall(call: MethodCall, result: MethodChannel.Result) {
        if (call.method == "takeStartLink") {
            result.success(startLink)
            startLink = null
            return
        }
        // Keystore and network calls block, so off the main thread.
        executor.execute {
            try {
                val value = handle(call)
                main.post { result.success(value) }
            } catch (e: Exception) {
                val code = when {
                    e.hasCause<WrongHubException>() -> "wrong_hub"
                    e is IOException -> "unreachable"
                    else -> "failed"
                }
                Log.w("HubTls", "${call.method} failed: $e")
                main.post { result.error(code, e.toString(), null) }
            }
        }
    }

    private inline fun <reified T : Throwable> Throwable.hasCause(): Boolean =
        generateSequence(this) { it.cause }.any { it is T }

    private fun handle(call: MethodCall): Any? = when (call.method) {
        "publicKey" -> entry().certificate.publicKey.encoded
        "sign" -> Signature.getInstance("SHA256withECDSA").run {
            initSign(entry().privateKey)
            update(call.argument<ByteArray>("message")!!)
            sign()
        }
        "store" -> store(
            call.argument<ByteArray>("certificate")!!,
            call.argument<ByteArray>("ca")!!,
            call.argument<String>("pin")!!,
        )
        "forget" -> {
            keyStore().deleteEntry(ALIAS)
            synchronized(this) { sockets = null }
        }
        "request" -> request(call)
        "relayPort" -> relay.port(
            call.argument<String>("endpoint")!!,
            call.argument<String>("hubId")!!,
            call.argument<String>("pin")!!,
        )
        else -> throw IllegalArgumentException("no method ${call.method}")
    }

    /** The phone's network changed: the relay's connection went the old way. */
    fun networkChanged() = executor.execute { relay.networkChanged() }

    /** Away from home: AWS IoT Core, logged in with the paired certificate. */
    private val relay = HubRelay(
        sockets = { pin ->
            SSLContext.getInstance("TLS").apply {
                // AWS's own certificate, checked against the system's CAs.
                init(arrayOf(PairedKeyManager(pin)), null, null)
            }.socketFactory
        },
        certificate = { pin ->
            keyStore().getCertificateChain(ALIAS)
                ?.takeIf { it.size == 2 && fingerprint(it[1].encoded) == pin }
                ?.get(0)?.encoded
        },
        // ALPN needs Android 10; without it, IoT Core's MQTT port.
        mqttPort = if (Build.VERSION.SDK_INT >= 29) 443 else 8883,
        alpn = Build.VERSION.SDK_INT >= 29,
        verifyHost = { host, session ->
            HttpsURLConnection.getDefaultHostnameVerifier().verify(host, session)
        },
    )

    private fun keyStore(): KeyStore = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }

    /** The phone's key, made the first time it's needed. */
    private fun entry(): KeyStore.PrivateKeyEntry {
        val ks = keyStore()
        if (!ks.containsAlias(ALIAS)) {
            KeyPairGenerator.getInstance(KeyProperties.KEY_ALGORITHM_EC, "AndroidKeyStore").run {
                initialize(
                    KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_SIGN)
                        .setAlgorithmParameterSpec(ECGenParameterSpec("secp256r1"))
                        // TLS signs with any of these, or hashes itself (NONE).
                        .setDigests(
                            KeyProperties.DIGEST_NONE,
                            KeyProperties.DIGEST_SHA256,
                            KeyProperties.DIGEST_SHA384,
                            KeyProperties.DIGEST_SHA512,
                        )
                        .build(),
                )
                generateKeyPair()
            }
        }
        return ks.getEntry(ALIAS, null) as KeyStore.PrivateKeyEntry
    }

    private fun certificate(der: ByteArray): X509Certificate =
        CertificateFactory.getInstance("X.509")
            .generateCertificate(ByteArrayInputStream(der)) as X509Certificate

    /** Keeps the certificate the hub signed, with its CA, beside the key. */
    private fun store(certDer: ByteArray, caDer: ByteArray, pin: String): Any? {
        val cert = certificate(certDer)
        val ca = certificate(caDer)
        if (fingerprint(ca.encoded) != pin) throw WrongHubException()
        cert.verify(ca.publicKey)
        val entry = entry()
        check(cert.publicKey.encoded.contentEquals(entry.certificate.publicKey.encoded)) {
            "the hub signed a different key"
        }
        keyStore().setKeyEntry(ALIAS, entry.privateKey, null, arrayOf(cert, ca))
        synchronized(this) { sockets = null }
        return null
    }

    private fun request(call: MethodCall): Map<String, Any> {
        val started = System.nanoTime()
        val pin = call.argument<String>("pin")!!
        val connection = URL(call.argument<String>("url")!!).openConnection() as HttpsURLConnection
        try {
            connection.sslSocketFactory = socketFactory(pin)
            connection.hostnameVerifier = anyHost
            connection.connectTimeout = 5_000
            connection.readTimeout = call.argument<Int>("timeoutMs")!!
            connection.requestMethod = call.argument<String>("method")!!
            call.argument<Map<String, String>>("headers")!!.forEach { (name, value) ->
                connection.setRequestProperty(name, value)
            }
            val body = call.argument<ByteArray>("body")!!
            if (body.isNotEmpty()) {
                connection.doOutput = true
                connection.outputStream.use { it.write(body) }
            }
            val status = connection.responseCode
            val stream = if (status >= 400) connection.errorStream else connection.inputStream
            val reply = stream?.use { it.readBytes() } ?: ByteArray(0)
            Log.d("HubTls", "${connection.requestMethod} ${connection.url.path} $status in ${(System.nanoTime() - started) / 1_000_000} ms")
            // Read to the end, the connection goes back to the pool for the
            // next request: no new TLS handshake (nor, through the relay, a
            // new tunnel session). Only a failed one is closed.
            return mapOf("status" to status, "body" to reply)
        } catch (e: Exception) {
            connection.disconnect()
            throw e
        }
    }

    /**
     * The hub's address changes; the pinned CA is what identifies it. One
     * instance for every request: the connection pool reuses a connection
     * only for an equal verifier, and a new one each time left every
     * connection idle in the pool, holding its relay session open.
     */
    private val anyHost = javax.net.ssl.HostnameVerifier { _, _ -> true }

    @Synchronized
    private fun socketFactory(pin: String): SSLSocketFactory {
        sockets?.let { (forPin, factory) -> if (forPin == pin) return factory }
        val context = SSLContext.getInstance("TLS")
        context.init(arrayOf(PairedKeyManager(pin)), arrayOf(PinnedTrustManager(pin)), null)
        return context.socketFactory.also { sockets = pin to it }
    }

    /** Trusts only a hub whose chain includes the pinned CA. */
    private class PinnedTrustManager(private val pin: String) : X509TrustManager {
        override fun checkServerTrusted(chain: Array<X509Certificate>, authType: String) {
            val ca = chain.firstOrNull { fingerprint(it.encoded) == pin } ?: throw WrongHubException()
            val leaf = chain[0]
            if (leaf !== ca) {
                try {
                    leaf.verify(ca.publicKey)
                } catch (e: Exception) {
                    throw WrongHubException()
                }
            }
            leaf.checkValidity()
        }

        override fun checkClientTrusted(chain: Array<X509Certificate>, authType: String) =
            throw CertificateException("the phone is never a server")

        override fun getAcceptedIssuers(): Array<X509Certificate> = emptyArray()
    }

    /** Shows the phone's certificate, if the pinned hub signed it. */
    private inner class PairedKeyManager(private val pin: String) : X509ExtendedKeyManager() {
        private fun alias(): String? {
            val chain = keyStore().getCertificateChain(ALIAS) ?: return null
            return if (chain.size == 2 && fingerprint(chain[1].encoded) == pin) ALIAS else null
        }

        override fun chooseClientAlias(keyType: Array<String>?, issuers: Array<Principal>?, socket: Socket?) = alias()

        override fun chooseEngineClientAlias(keyType: Array<String>?, issuers: Array<Principal>?, engine: SSLEngine?) = alias()

        override fun getClientAliases(keyType: String?, issuers: Array<Principal>?) = alias()?.let { arrayOf(it) }

        override fun getCertificateChain(alias: String?): Array<X509Certificate>? =
            keyStore().getCertificateChain(alias)?.map { it as X509Certificate }?.toTypedArray()

        override fun getPrivateKey(alias: String?): PrivateKey? = keyStore().getKey(alias, null) as PrivateKey?

        override fun chooseServerAlias(keyType: String?, issuers: Array<Principal>?, socket: Socket?): String? = null

        override fun getServerAliases(keyType: String?, issuers: Array<Principal>?): Array<String>? = null
    }
}
