package app.nova.android

import java.io.Closeable
import java.io.DataInputStream
import java.io.InputStream
import java.io.OutputStream
import java.net.Inet4Address
import java.net.Inet6Address
import java.net.InetAddress
import java.net.InetSocketAddress
import java.net.ServerSocket
import java.net.Socket
import java.security.MessageDigest
import java.security.SecureRandom
import java.util.Collections
import java.util.concurrent.Executors
import kotlin.concurrent.thread

/**
 * The door to one network: a SOCKS5 server on 127.0.0.1 whose outgoing sockets ([open]) and name lookups ([resolve])
 * belong to that network. The engine sends one route's connections through it; TLS stays end to end.
 *
 * Every app on the phone can reach 127.0.0.1, so it asks for a random password, and it never connects to a private,
 * local or reserved address. [close] cuts every tunnel at once (the network left, or a VPN came up).
 */
class RouteGateway(
    private val open: () -> Socket,
    private val resolve: (String) -> Array<InetAddress>,
    private val allowed: () -> Boolean,
    private val allowPrivate: Boolean = false,
) : Closeable {
    private val token = ByteArray(24).also { SecureRandom().nextBytes(it) }.joinToString("") { "%02x".format(it) }
    private val server = ServerSocket(0, 64, InetAddress.getByName("127.0.0.1"))
    private val sockets: MutableSet<Socket> = Collections.synchronizedSet(HashSet<Socket>())
    private val pool = Executors.newCachedThreadPool { r -> Thread(r, "nova-route").apply { isDaemon = true } }

    @Volatile
    private var closed = false

    val proxyUrl: String get() = "socks5h://nova:$token@127.0.0.1:${server.localPort}"

    init {
        thread(name = "nova-gateway", isDaemon = true) {
            while (!closed) {
                val client = runCatching { server.accept() }.getOrNull() ?: break
                track(client)
                runCatching { pool.execute { serve(client) } }.onFailure { drop(client) }
            }
        }
    }

    private fun track(s: Socket) {
        sockets.add(s)
        if (closed) drop(s)
    }

    private fun drop(s: Socket) {
        sockets.remove(s)
        runCatching { s.close() }
    }

    private fun serve(client: Socket) {
        var upstream: Socket? = null
        try {
            client.soTimeout = 15_000
            val input = DataInputStream(client.getInputStream())
            val out = client.getOutputStream()
            if (input.readUnsignedByte() != 5) return
            val methods = input.bytes(input.readUnsignedByte())
            if (2.toByte() !in methods) return out.send(5, 0xFF)
            out.send(5, 2)
            input.readUnsignedByte()
            val user = input.bytes(input.readUnsignedByte())
            val pass = input.bytes(input.readUnsignedByte())
            val ok = String(user) == "nova" && MessageDigest.isEqual(pass, token.toByteArray())
            out.send(1, if (ok) 0 else 1)
            if (!ok) return

            val head = input.bytes(4)
            if (head[0] != 5.toByte() || head[1] != 1.toByte()) return reply(out, 7)
            val host = when (head[3].toInt()) {
                1 -> InetAddress.getByAddress(input.bytes(4)).hostAddress!!
                4 -> InetAddress.getByAddress(input.bytes(16)).hostAddress!!
                3 -> String(input.bytes(input.readUnsignedByte()), Charsets.US_ASCII)
                else -> return reply(out, 8)
            }
            val port = input.readUnsignedShort()
            if (!allowed()) return reply(out, 2)
            val addresses = runCatching { resolve(host) }.getOrNull() ?: return reply(out, 4)
            if (addresses.isEmpty()) return reply(out, 4)
            if (!allowPrivate && addresses.any { forbidden(it) }) return reply(out, 2)
            for (address in addresses) {
                val socket = open()
                track(socket)
                if (runCatching { socket.connect(InetSocketAddress(address, port), 10_000) }.isSuccess) {
                    upstream = socket
                    break
                }
                drop(socket)
            }
            val remote = upstream ?: return reply(out, 5)
            if (!allowed()) return reply(out, 2)
            reply(out, 0)
            client.soTimeout = 0
            remote.tcpNoDelay = true
            pool.execute { pipe(input, remote.getOutputStream()); drop(remote); drop(client) }
            pipe(remote.getInputStream(), out)
        } catch (_: Exception) {
            // A broken tunnel is the engine's to retry, on this route or another.
        } finally {
            upstream?.let { drop(it) }
            drop(client)
        }
    }

    private fun DataInputStream.bytes(n: Int) = ByteArray(n).also { readFully(it) }

    private fun OutputStream.send(vararg b: Int) {
        write(ByteArray(b.size) { b[it].toByte() })
        flush()
    }

    private fun reply(out: OutputStream, code: Int) = out.send(5, code, 0, 1, 0, 0, 0, 0, 0, 0)

    private fun pipe(from: InputStream, to: OutputStream) {
        val buffer = ByteArray(64 * 1024)
        runCatching {
            while (!closed) {
                val n = from.read(buffer)
                if (n < 0) break
                to.write(buffer, 0, n)
            }
            to.flush()
        }
    }

    override fun close() {
        closed = true
        runCatching { server.close() }
        synchronized(sockets) { sockets.toList() }.forEach { drop(it) }
        pool.shutdown()
    }

    companion object {
        /** The same addresses the engine refuses (`is_forbidden_ip`): nothing local, private or reserved. */
        fun forbidden(a: InetAddress): Boolean {
            val b = a.address.map { it.toInt() and 0xFF }
            if (a is Inet4Address) return forbidden4(b)
            if (a !is Inet6Address) return true
            fun seg(i: Int) = (b[2 * i] shl 8) or b[2 * i + 1]
            val zeroTo = { n: Int -> (0 until n).all { seg(it) == 0 } }
            if (zeroTo(6)) return true // ::, ::1 and IPv4-compatible
            if (zeroTo(5) && seg(5) == 0xFFFF) return forbidden4(b.subList(12, 16))
            if (seg(0) == 0x64 && seg(1) == 0xFF9B && (2..5).all { seg(it) == 0 }) return forbidden4(b.subList(12, 16))
            if (seg(0) == 0x2002) return forbidden4(b.subList(2, 6))
            return a.isMulticastAddress || (seg(0) and 0xFE00) == 0xFC00 || (seg(0) and 0xFFC0) == 0xFE80 ||
                (seg(0) and 0xFFC0) == 0xFEC0 || (seg(0) == 0x2001 && (seg(1) == 0 || seg(1) == 0x0DB8)) ||
                (seg(0) == 0x0100 && (1..3).all { seg(it) == 0 })
        }

        private fun forbidden4(o: List<Int>): Boolean {
            val (a, b, c) = o
            return a == 0 || a == 10 || a == 127 || a >= 224 || (a == 169 && b == 254) || (a == 172 && b in 16..31) ||
                (a == 192 && b == 168) || (a == 100 && b in 64..127) || (a == 192 && b == 0 && (c == 0 || c == 2)) ||
                (a == 198 && (b == 18 || b == 19)) || (a == 198 && b == 51 && c == 100) || (a == 203 && b == 0 && c == 113) ||
                o == listOf(168, 63, 129, 16)
        }
    }
}
