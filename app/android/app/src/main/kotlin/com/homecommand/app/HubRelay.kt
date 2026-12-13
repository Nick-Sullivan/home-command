package com.homecommand.app

import android.util.Log
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket
import java.nio.ByteBuffer
import java.security.MessageDigest
import java.security.SecureRandom
import java.util.TreeMap
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executors
import javax.net.ssl.SSLSession
import javax.net.ssl.SSLSocketFactory
import kotlin.concurrent.thread

/**
 * The phone's end of the relay (the hub's is `hub/src/relay/`): reaching
 * the hub through AWS IoT Core when it isn't on the same network.
 *
 * It listens on a local port. Each connection to that port becomes one
 * tunnel session over MQTT to the hub's own HTTPS listener, so `HubTls`
 * talks to `https://127.0.0.1:<port>` exactly as it talks to the hub on the
 * LAN: same pinned CA, same client certificate, end-to-end TLS. IoT Core
 * only carries ciphertext.
 *
 * It logs in to IoT Core with the phone's paired certificate, as the thing
 * just-in-time provisioning names after it: the certificate's hex SHA-256.
 *
 * Frames, as the hub's `hub/src/relay/frame.rs`: a kind byte (0 data,
 * 1 close), a big-endian sequence number, then the data. Topics:
 * `hc/<hub>/t/<client>/<session>/up` (to the hub) and `.../down`.
 */
class HubRelay(
    /** TLS to AWS showing the phone's certificate for the hub with [pin]. */
    private val sockets: (pin: String) -> SSLSocketFactory,
    /** The phone's certificate (DER), if paired with the hub with [pin]. */
    private val certificate: (pin: String) -> ByteArray?,
    /** IoT Core's port: 443 with ALPN, or 8883 without. */
    private val mqttPort: Int,
    private val alpn: Boolean,
    /** Whether the relay's TLS session is for the host asked for. */
    private val verifyHost: (String, SSLSession) -> Boolean,
) {
    private data class Target(val endpoint: String, val hubId: String, val pin: String)

    private var target: Target? = null
    private var server: ServerSocket? = null
    private var mqtt: RelayMqtt? = null
    private var clientId: String? = null
    private val sessions = ConcurrentHashMap<String, Session>()
    private val sessionThreads = Executors.newCachedThreadPool()
    private val random = SecureRandom()

    @Volatile
    private var lastUsed = System.currentTimeMillis()

    companion object {
        private const val MAX_DATA = 16 * 1024
        private const val REORDER_LIMIT = 64

        /** With no session for this long, the MQTT connection is closed. */
        private const val IDLE_MS = 60_000L

        /** After a failed login, new sessions fail at once for this long. */
        private const val RETRY_AFTER_MS = 5_000L

        fun thingName(certificate: ByteArray): String =
            MessageDigest.getInstance("SHA-256").digest(certificate)
                .joinToString("") { "%02x".format(it) }
    }

    /**
     * The local port that reaches the hub [hubId] through [endpoint],
     * connecting to the relay first if it isn't connected. Blocks; throws
     * IOException if the relay can't be reached.
     */
    @Synchronized
    fun port(endpoint: String, hubId: String, pin: String): Int {
        val wanted = Target(endpoint, hubId, pin)
        if (target != wanted) {
            mqtt?.close()
            mqtt = null
            failed = null
            target = wanted
        }
        connected()
        // 127.0.0.1 itself: Android's getLoopbackAddress() is ::1, which
        // the app's 127.0.0.1 requests don't reach.
        val listening = server ?: ServerSocket(0, 16, InetAddress.getByName("127.0.0.1")).also {
            server = it
            thread(isDaemon = true, name = "relay-accept") { acceptLoop(it) }
            thread(isDaemon = true, name = "relay-idle") { idleLoop() }
        }
        return listening.localPort
    }

    /**
     * The network changed (Wi-Fi, mobile data, a VPN on or off): the MQTT
     * connection went out the old way, so drop it and its sessions, and
     * forget a failure on the old network.
     */
    @Synchronized
    fun networkChanged() {
        mqtt?.close()
        mqtt = null
        failed = null
    }

    /** The last failed login and when, so a burst of sessions doesn't each retry. */
    private var failed: Pair<Long, IOException>? = null

    /** The MQTT connection, connecting if it isn't. */
    @Synchronized
    private fun connected(): RelayMqtt {
        mqtt?.let { if (it.open) return it }
        failed?.let { (at, e) ->
            if (System.currentTimeMillis() - at < RETRY_AFTER_MS) throw IOException("the relay just failed: $e", e)
        }
        val t = target ?: throw IOException("the relay isn't set up")
        val cert = certificate(t.pin) ?: throw IOException("this phone isn't paired with that hub")
        val id = thingName(cert)
        clientId = id
        lastUsed = System.currentTimeMillis()
        return try {
            login(t, id).also { failed = null }
        } catch (e: IOException) {
            failed = System.currentTimeMillis() to e
            throw e
        }
    }

    private fun login(t: Target, id: String): RelayMqtt =
        RelayMqtt.connect(
            factory = sockets(t.pin),
            host = t.endpoint,
            port = mqttPort,
            alpn = alpn,
            verifyHost = verifyHost,
            clientId = id,
            filter = "hc/${t.hubId}/t/$id/+/down",
            onMessage = ::deliver,
            onClosed = {
                // Every session dies with the connection.
                sessions.values.forEach { it.close() }
            },
        ).also { mqtt = it }

    private fun acceptLoop(server: ServerSocket) {
        while (true) {
            val socket = try {
                server.accept()
            } catch (_: IOException) {
                return
            }
            sessionThreads.execute { serve(socket) }
        }
    }

    private fun idleLoop() {
        while (true) {
            Thread.sleep(15_000)
            synchronized(this) {
                if (sessions.isEmpty() && System.currentTimeMillis() - lastUsed > IDLE_MS) {
                    mqtt?.close()
                    mqtt = null
                }
            }
        }
    }

    /** One connection to the local port: one tunnel session. */
    private fun serve(socket: Socket) {
        val (connection, t, client) = try {
            synchronized(this) { Triple(connected(), target!!, clientId!!) }
        } catch (e: Exception) {
            Log.w(RelayMqtt.TAG, "no relay for a new session: $e")
            socket.close()
            return
        }
        val name = ByteArray(8).also(random::nextBytes).joinToString("") { "%02x".format(it) }
        val session = Session(socket, socket.getOutputStream())
        sessions[name] = session
        lastUsed = System.currentTimeMillis()
        val topic = "hc/${t.hubId}/t/$client/$name/up"
        var seq = 0
        try {
            val input: InputStream = socket.getInputStream()
            val buf = ByteArray(MAX_DATA)
            while (true) {
                val n = input.read(buf)
                if (n < 0) break
                connection.publish(topic, frame(0, seq++, buf, n))
                lastUsed = System.currentTimeMillis()
            }
            connection.publish(topic, frame(1, seq, buf, 0))
        } catch (_: IOException) {
        } finally {
            session.close()
            sessions.remove(name)
        }
    }

    /** A frame from the hub, for the session its topic names. */
    private fun deliver(topic: String, payload: ByteArray) {
        val name = topic.split('/').getOrNull(4) ?: return
        if (payload.size < 5) return
        sessions[name]?.receive(
            kind = payload[0].toInt(),
            seq = ByteBuffer.wrap(payload, 1, 4).int,
            data = payload.copyOfRange(5, payload.size),
        )
        lastUsed = System.currentTimeMillis()
    }

    private fun frame(kind: Int, seq: Int, data: ByteArray, length: Int): ByteArray =
        ByteBuffer.allocate(5 + length).put(kind.toByte()).putInt(seq).put(data, 0, length).array()

    /** Puts the hub's frames back in order and writes them to the socket. */
    private class Session(private val socket: Socket, private val output: OutputStream) {
        private var next = 0
        private val early = TreeMap<Int, Pair<Int, ByteArray>>()

        @Synchronized
        fun receive(kind: Int, seq: Int, data: ByteArray) {
            if (seq < next) return // a duplicate
            if (seq > next) {
                if (early.size >= REORDER_LIMIT) close() else early[seq] = kind to data
                return
            }
            try {
                var frame: Pair<Int, ByteArray>? = kind to data
                while (frame != null) {
                    if (frame.first != 0) {
                        close()
                        return
                    }
                    output.write(frame.second)
                    next++
                    frame = early.remove(next)
                }
                output.flush()
            } catch (_: IOException) {
                close()
            }
        }

        fun close() {
            try {
                socket.close()
            } catch (_: IOException) {
            }
        }
    }
}
