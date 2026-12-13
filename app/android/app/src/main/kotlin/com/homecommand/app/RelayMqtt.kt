package com.homecommand.app

import android.util.Log
import java.io.BufferedInputStream
import java.io.BufferedOutputStream
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.EOFException
import java.io.IOException
import java.net.InetSocketAddress
import java.net.Socket
import javax.net.ssl.SSLSession
import javax.net.ssl.SSLSocket
import javax.net.ssl.SSLSocketFactory
import kotlin.concurrent.thread

/**
 * Just enough MQTT 3.1.1 for the relay (`HubRelay`): connect with a clean
 * session, subscribe, publish and receive at QoS 1, keep alive.
 *
 * Its own client rather than a library, to control the TLS socket: AWS IoT
 * on port 443 needs ALPN (`x-amzn-mqtt-ca`) and SNI, which a library's own
 * socket setup can drop. Outgoing QoS 1 messages aren't resent: a lost one
 * ends its tunnel session (the hub's gap timeout), which the app sees as a
 * failed request.
 */
class RelayMqtt private constructor(
    private val socket: SSLSocket,
    private val onMessage: (topic: String, payload: ByteArray) -> Unit,
    private val onClosed: () -> Unit,
) {
    private val input = DataInputStream(BufferedInputStream(socket.inputStream))
    private val output = DataOutputStream(BufferedOutputStream(socket.outputStream))
    private var nextId = 0

    @Volatile
    var open = true
        private set

    companion object {
        const val TAG = "HubRelay"
        private const val KEEP_ALIVE_SECONDS = 60
        private const val ALPN = "x-amzn-mqtt-ca"

        /**
         * Connects as [clientId] and subscribes to [filter]. With
         * just-in-time provisioning, IoT Core drops a new certificate's
         * connections while it registers it (its first two, a second apart,
         * when last seen), so this tries [attempts] times. Those drops come
         * after TLS; if IoT Core can't be reached at all (no network, or
         * DNS failing while the phone changes networks), it fails at once.
         */
        fun connect(
            factory: SSLSocketFactory,
            host: String,
            port: Int,
            alpn: Boolean,
            verifyHost: (String, SSLSession) -> Boolean,
            clientId: String,
            filter: String,
            onMessage: (String, ByteArray) -> Unit,
            onClosed: () -> Unit,
            attempts: Int = 5,
        ): RelayMqtt {
            var last: IOException? = null
            val started = System.nanoTime()
            repeat(attempts) { attempt ->
                if (attempt > 0) Thread.sleep(1_000)
                try {
                    val mqtt = RelayMqtt(tls(factory, host, port, alpn, verifyHost), onMessage, onClosed)
                    mqtt.handshake(clientId, filter)
                    Log.i(TAG, "connected as $clientId in ${(System.nanoTime() - started) / 1_000_000} ms")
                    return mqtt
                } catch (e: Unreachable) {
                    Log.w(TAG, "can't reach the relay: ${e.cause}")
                    throw e
                } catch (e: IOException) {
                    Log.w(TAG, "connect attempt ${attempt + 1} of $attempts failed: $e")
                    last = e
                }
            }
            throw last ?: IOException("couldn't connect to the relay")
        }

        /** TLS to [host]:[port], with IoT Core's ALPN if [alpn]. */
        private fun tls(
            factory: SSLSocketFactory,
            host: String,
            port: Int,
            alpn: Boolean,
            verifyHost: (String, SSLSession) -> Boolean,
        ): SSLSocket {
            val raw = Socket()
            try {
                raw.connect(InetSocketAddress(host, port), 10_000)
            } catch (e: IOException) {
                raw.close()
                throw Unreachable(e)
            }
            // Layered with the host name, so the handshake sends SNI.
            val socket = factory.createSocket(raw, host, raw.port, true) as SSLSocket
            if (alpn) {
                socket.sslParameters = socket.sslParameters.apply {
                    applicationProtocols = arrayOf(ALPN)
                }
            }
            socket.soTimeout = 15_000
            socket.startHandshake()
            if (!verifyHost(host, socket.session)) {
                socket.close()
                throw IOException("the relay's certificate isn't for $host")
            }
            return socket
        }
    }

    /** IoT Core couldn't be reached at all: no TCP connection. */
    class Unreachable(cause: IOException) : IOException("can't reach the relay: $cause", cause)

    /** CONNECT and SUBSCRIBE, waiting for each answer, then the reader. */
    private fun handshake(clientId: String, filter: String) {
        try {
            val connect = Packet().apply {
                string("MQTT")
                byte(4) // protocol level: 3.1.1
                byte(0x02) // clean session
                short(KEEP_ALIVE_SECONDS)
                string(clientId)
            }
            send(0x10, connect)
            val (type, connack) = read()
            if (type != 0x20 || connack.size != 2) throw IOException("expected CONNACK")
            if (connack[1].toInt() != 0) throw IOException("the relay refused the connection (${connack[1]})")

            val subscribe = Packet().apply {
                short(packetId())
                string(filter)
                byte(1) // QoS 1
            }
            send(0x82, subscribe)
            val (subType, suback) = read()
            if (subType != 0x90 || suback.size < 3) throw IOException("expected SUBACK")
            if (suback[2].toInt() and 0x80 != 0) throw IOException("the relay refused the subscription")
        } catch (e: IOException) {
            close()
            throw e
        }
        // Reads block until a packet; the keep-alive ping makes one arrive.
        socket.soTimeout = (KEEP_ALIVE_SECONDS + 30) * 1_000
        thread(isDaemon = true, name = "relay-mqtt-read") { readLoop() }
        thread(isDaemon = true, name = "relay-mqtt-ping") { pingLoop() }
    }

    fun publish(topic: String, payload: ByteArray) {
        val packet = Packet().apply {
            string(topic)
            short(packetId())
            bytes(payload)
        }
        send(0x32, packet) // PUBLISH, QoS 1
    }

    fun close() {
        if (!open) return
        open = false
        try {
            synchronized(output) {
                output.write(byteArrayOf(0xE0.toByte(), 0)) // DISCONNECT
                output.flush()
            }
        } catch (_: IOException) {
        }
        try {
            socket.close()
        } catch (_: IOException) {
        }
        onClosed()
    }

    private fun readLoop() {
        try {
            while (open) {
                val (type, body) = read()
                when (type and 0xF0) {
                    0x30 -> {
                        val qos = (type shr 1) and 3
                        val topicLength = ((body[0].toInt() and 0xFF) shl 8) or (body[1].toInt() and 0xFF)
                        val topic = String(body, 2, topicLength, Charsets.UTF_8)
                        var at = 2 + topicLength
                        if (qos > 0) {
                            val id = body.copyOfRange(at, at + 2)
                            at += 2
                            synchronized(output) {
                                output.write(byteArrayOf(0x40, 2, id[0], id[1])) // PUBACK
                                output.flush()
                            }
                        }
                        onMessage(topic, body.copyOfRange(at, body.size))
                    }
                    // PUBACK, PINGRESP and the like: nothing to do.
                    else -> {}
                }
            }
        } catch (e: IOException) {
            if (open) Log.w(TAG, "connection lost: $e")
        } finally {
            close()
        }
    }

    private fun pingLoop() {
        while (open) {
            try {
                Thread.sleep(KEEP_ALIVE_SECONDS * 1_000L / 2)
                synchronized(output) {
                    output.write(byteArrayOf(0xC0.toByte(), 0)) // PINGREQ
                    output.flush()
                }
            } catch (_: InterruptedException) {
                return
            } catch (_: IOException) {
                close()
                return
            }
        }
    }

    @Synchronized
    private fun packetId(): Int {
        nextId = nextId % 0xFFFF + 1
        return nextId
    }

    private fun send(header: Int, packet: Packet) {
        val body = packet.toByteArray()
        synchronized(output) {
            output.write(header)
            var length = body.size
            do {
                var digit = length % 128
                length /= 128
                if (length > 0) digit = digit or 0x80
                output.write(digit)
            } while (length > 0)
            output.write(body)
            output.flush()
        }
    }

    /** One packet: its first byte and its body. */
    private fun read(): Pair<Int, ByteArray> {
        val header = input.read()
        if (header < 0) throw EOFException("the relay closed the connection")
        var length = 0
        var shift = 0
        while (true) {
            val digit = input.readUnsignedByte()
            length = length or ((digit and 0x7F) shl shift)
            if (digit and 0x80 == 0) break
            shift += 7
            if (shift > 21) throw IOException("bad MQTT length")
        }
        val body = ByteArray(length)
        input.readFully(body)
        return header to body
    }

    private class Packet : java.io.ByteArrayOutputStream() {
        fun byte(b: Int) = write(b)
        fun short(s: Int) {
            write(s shr 8 and 0xFF)
            write(s and 0xFF)
        }
        fun string(s: String) {
            val bytes = s.toByteArray(Charsets.UTF_8)
            short(bytes.size)
            write(bytes)
        }
        fun bytes(b: ByteArray) = write(b)
    }
}
