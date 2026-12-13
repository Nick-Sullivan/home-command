package com.homecommand.app

import java.io.ByteArrayInputStream
import java.io.File
import java.io.IOException
import java.net.ServerSocket
import java.net.Socket
import java.security.KeyFactory
import java.security.KeyStore
import java.security.SecureRandom
import java.security.cert.CertificateFactory
import java.security.cert.X509Certificate
import java.security.spec.PKCS8EncodedKeySpec
import java.util.concurrent.TimeUnit
import javax.net.ssl.KeyManagerFactory
import javax.net.ssl.SSLContext
import javax.net.ssl.SSLSession
import javax.net.ssl.TrustManagerFactory
import kotlin.concurrent.thread
import org.junit.AfterClass
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.BeforeClass
import org.junit.Test

/**
 * The app's relay ([HubRelay], [RelayMqtt]) on the JVM, against the fake
 * IoT Core and the hub's own relay code: `hub/examples/relay_harness.rs`,
 * started here with cargo. Behind the hub's tunnel is an echo server, so
 * what goes in through the local port must come back unchanged.
 *
 * The fake gives every message a chance of arriving twice or out of order
 * (its chaos seed), and drops the phone's first login while it registers
 * the certificate, as IoT Core does.
 *
 * Not covered here, only on a phone: the Android Keystore, Android's own
 * TLS and loopback quirks (getLoopbackAddress() is ::1 there).
 */
class HubRelayTest {
    companion object {
        private lateinit var harness: Process
        private lateinit var relay: HubRelay
        private lateinit var hubId: String
        private var iotPort = 0

        @BeforeClass
        @JvmStatic
        fun start() {
            val dir = File.createTempFile("relay-harness", "").apply { delete(); mkdirs() }
            val log = File(dir, "harness.log")
            harness = ProcessBuilder(
                "cargo", "run", "-q", "-p", "hub", "--example", "relay_harness", "--",
                dir.path, "--chaos", "7",
            )
                .directory(repoRoot())
                .redirectError(log)
                .start()
            val lines = harness.inputStream.bufferedReader()
            val values = mutableMapOf<String, String>()
            while (true) {
                val line = lines.readLine()
                    ?: error("the relay harness stopped:\n${log.readText()}")
                if (line == "ready") break
                val (k, v) = line.split('=', limit = 2)
                values[k] = v
            }
            iotPort = values.getValue("port").toInt()
            hubId = values.getValue("hub")

            val certs = CertificateFactory.getInstance("X.509")
            fun cert(bytes: ByteArray) = certs.generateCertificate(ByteArrayInputStream(bytes)) as X509Certificate
            val phone = cert(File(dir, "phone.der").readBytes())
            val hubCa = cert(File(dir, "hub-ca.der").readBytes())
            val iotCa = cert(File(dir, "iot-ca.pem").readBytes())
            val key = KeyFactory.getInstance("EC")
                .generatePrivate(PKCS8EncodedKeySpec(File(dir, "phone.pk8").readBytes()))

            // The phone's key and chain as the Keystore would give them.
            val keys = KeyStore.getInstance("PKCS12").apply {
                load(null)
                setKeyEntry("phone", key, CharArray(0), arrayOf(phone, hubCa))
            }
            val trust = KeyStore.getInstance("PKCS12").apply {
                load(null)
                setCertificateEntry("iot", iotCa)
            }
            val context = SSLContext.getInstance("TLS").apply {
                init(
                    KeyManagerFactory.getInstance("PKIX").apply { init(keys, CharArray(0)) }.keyManagers,
                    TrustManagerFactory.getInstance("PKIX").apply { init(trust) }.trustManagers,
                    SecureRandom(),
                )
            }
            relay = HubRelay(
                sockets = { context.socketFactory },
                certificate = { phone.encoded },
                mqttPort = iotPort,
                alpn = true,
                verifyHost = ::certificateNames,
            )
        }

        @AfterClass
        @JvmStatic
        fun stop() {
            harness.outputStream.close()
            if (!harness.waitFor(5, TimeUnit.SECONDS)) harness.destroy()
        }

        /** The fake's certificate is for the IP address 127.0.0.1. */
        private fun certificateNames(host: String, session: SSLSession): Boolean =
            (session.peerCertificates[0] as X509Certificate).subjectAlternativeNames
                .orEmpty().any { it[1] == host }

        /** The repository root: where the Cargo workspace is. */
        private fun repoRoot(): File {
            var dir: File? = File(System.getProperty("user.dir") ?: ".").absoluteFile
            while (dir != null) {
                val cargo = File(dir, "Cargo.toml")
                if (cargo.exists() && cargo.readText().contains("[workspace]")) return dir
                dir = dir.parentFile
            }
            error("no Cargo workspace above ${System.getProperty("user.dir")}")
        }
    }

    private fun localPort() = relay.port("127.0.0.1", hubId, "pin")

    /** Writes [sent] into a new session and reads back as much. */
    private fun echo(sent: ByteArray): ByteArray {
        Socket("127.0.0.1", localPort()).use { socket ->
            socket.soTimeout = 15_000
            thread { socket.getOutputStream().write(sent) }
            val back = ByteArray(sent.size)
            var read = 0
            val input = socket.getInputStream()
            while (read < sent.size) {
                val n = try {
                    input.read(back, read, sent.size - read)
                } catch (e: java.net.SocketTimeoutException) {
                    throw AssertionError("stuck after $read of ${sent.size} bytes", e)
                }
                check(n > 0) { "the session ended after $read of ${sent.size} bytes" }
                read += n
            }
            return back
        }
    }

    @Test
    fun aSessionCarriesBytesBothWays() {
        val sent = "GET /api/health HTTP/1.1\r\n\r\n".toByteArray()
        assertArrayEquals(sent, echo(sent))
    }

    @Test
    fun largeWritesCrossInManyFrames() {
        // 200 KB: thirteen 16 KB frames each way, some repeated or reordered.
        val sent = ByteArray(200_000).also(SecureRandom()::nextBytes)
        assertArrayEquals(sent, echo(sent))
    }

    @Test
    fun sessionsAtOnceDontMix() {
        val results = arrayOfNulls<Boolean>(4)
        val threads = (0 until 4).map { i ->
            thread {
                val sent = ByteArray(40_000) { (it * (i + 1)).toByte() }
                results[i] = echo(sent).contentEquals(sent)
            }
        }
        threads.forEach { it.join() }
        assertEquals(listOf(true, true, true, true), results.toList())
    }

    @Test
    fun aRelayThatCantBeReachedFailsOnceAndFast() {
        // Nothing listens on this port: as when DNS or the network is down.
        val closed = ServerSocket(0).use { it.localPort }
        var logins = 0
        val unreachable = HubRelay(
            sockets = { logins++; SSLContext.getDefault().socketFactory },
            certificate = { ByteArray(1) },
            mqttPort = closed,
            alpn = true,
            verifyHost = { _, _ -> true },
        )
        val started = System.nanoTime()
        assertThrows(IOException::class.java) { unreachable.port("127.0.0.1", hubId, "pin") }
        // Not five tries a second apart.
        assertEquals(1, logins)
        assertTrue((System.nanoTime() - started) / 1_000_000 < 900)

        // Another session straight after doesn't try again...
        assertThrows(IOException::class.java) { unreachable.port("127.0.0.1", hubId, "pin") }
        assertEquals(1, logins)
        // ...until the network changes.
        unreachable.networkChanged()
        assertThrows(IOException::class.java) { unreachable.port("127.0.0.1", hubId, "pin") }
        assertEquals(2, logins)
    }

    @Test
    fun afterANetworkChangeASessionLogsInAgain() {
        val sent = "after the change".toByteArray()
        assertArrayEquals(sent, echo(sent))
        relay.networkChanged()
        assertArrayEquals(sent, echo(sent))
    }

    @Test
    fun theLocalPortIsOn127001() {
        // The app connects to 127.0.0.1 (Android's getLoopbackAddress() is
        // ::1, which once left the port unreachable).
        Socket("127.0.0.1", localPort()).close()
    }
}
