package app.nova.android

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.DataInputStream
import java.net.InetAddress
import java.net.ServerSocket
import java.net.Socket
import kotlin.concurrent.thread

class MultiTest {
    private val phone = listOf(Net("wifi", 1), Net("mobile", 2), Net("ethernet", 3))
    private val on = MultiConfig(on = true, mobile = true, capMb = 100)
    private fun kinds(p: List<Pick>) = p.map { it.net.kind }

    private fun choose(nets: List<Net> = phone, vpn: Boolean = false, lock: Boolean = false, wifiOnly: Boolean = false, c: MultiConfig = on, month: Long = 0) =
        MultiPolicy.choose(nets, vpn, lock, wifiOnly, c, month, 500)

    @Test
    fun it_is_off_and_mobile_data_is_not_used_until_asked() {
        assertFalse(MultiConfig.parse(null).on)
        assertFalse(MultiConfig.parse("{}").mobile)
        assertEquals(listOf("wifi", "ethernet"), kinds(choose(c = MultiConfig(on = true))))
        assertEquals(listOf("wifi", "mobile", "ethernet"), kinds(choose()))
    }

    @Test
    fun a_vpn_is_the_only_way_out_and_losing_it_stops_everything() {
        val withVpn = phone + Net("vpn", 9)
        assertEquals(listOf("vpn"), kinds(choose(withVpn, vpn = true)))
        assertEquals(emptyList<String>(), kinds(choose(vpn = true))) // VPN up but its network unknown: nothing, not the ones under it
        assertEquals(emptyList<String>(), kinds(choose(lock = true)))
    }

    @Test
    fun the_monthly_limit_and_wifi_only_keep_mobile_data_out() {
        val mb = 1024L * 1024
        assertEquals(500 + 40 * mb, choose(month = 60 * mb).first { it.net.kind == "mobile" }.budget)
        assertFalse("mobile" in kinds(choose(month = 100 * mb)))
        assertFalse("mobile" in kinds(choose(wifiOnly = true)))
        assertNull(choose(c = on.copy(capMb = 0)).first { it.net.kind == "mobile" }.budget)
    }

    @Test
    fun local_and_private_addresses_are_refused() {
        for (ip in listOf("127.0.0.1", "10.1.2.3", "192.168.1.1", "172.16.0.1", "169.254.169.254", "100.64.0.1", "0.0.0.0", "::1", "fd00::1", "fe80::1", "::ffff:192.168.0.1", "64:ff9b::a00:1"))
            assertTrue(ip, RouteGateway.forbidden(InetAddress.getByName(ip)))
        for (ip in listOf("93.184.216.34", "8.8.8.8", "2606:4700::1111", "64:ff9b::808:808"))
            assertFalse(ip, RouteGateway.forbidden(InetAddress.getByName(ip)))
    }

    /** A minimal SOCKS5 client, as the engine's HTTP library speaks it. */
    private fun connect(url: String, host: String, port: Int, password: String? = null): Pair<Socket, Int> {
        val u = java.net.URI(url)
        val (name, pass) = u.userInfo.split(":")
        val s = Socket(u.host, u.port)
        val o = s.getOutputStream()
        val i = DataInputStream(s.getInputStream())
        o.write(byteArrayOf(5, 1, 2))
        i.readFully(ByteArray(2))
        val p = (password ?: pass).toByteArray()
        o.write(byteArrayOf(1, name.length.toByte()) + name.toByteArray() + p.size.toByte() + p)
        val auth = ByteArray(2).also { i.readFully(it) }
        if (auth[1] != 0.toByte()) return s to -1
        o.write(byteArrayOf(5, 1, 0, 3, host.length.toByte()) + host.toByteArray() + byteArrayOf((port shr 8).toByte(), port.toByte()))
        val reply = ByteArray(10).also { i.readFully(it) }
        return s to reply[1].toInt()
    }

    @Test
    fun the_gateway_needs_its_password_relays_and_dies_on_close() {
        val echo = ServerSocket(0, 5, InetAddress.getByName("127.0.0.1"))
        thread(isDaemon = true) {
            while (true) {
                val c = runCatching { echo.accept() }.getOrNull() ?: break
                thread(isDaemon = true) { runCatching { c.getInputStream().copyTo(c.getOutputStream()) } }
            }
        }
        val loopback = { _: String -> arrayOf(InetAddress.getByName("127.0.0.1")) }
        val strict = RouteGateway({ Socket() }, loopback, { true })
        assertEquals(-1, connect(strict.proxyUrl, "x.example", echo.localPort, "wrong").second)
        assertEquals(2, connect(strict.proxyUrl, "x.example", echo.localPort).second) // private address
        strict.close()
        var vpnUp = false
        val g = RouteGateway({ Socket() }, loopback, { !vpnUp }, allowPrivate = true)
        val (s, code) = connect(g.proxyUrl, "x.example", echo.localPort)
        assertEquals(0, code)
        s.getOutputStream().write("hello".toByteArray())
        val back = ByteArray(5).also { DataInputStream(s.getInputStream()).readFully(it) }
        assertArrayEquals("hello".toByteArray(), back)
        vpnUp = true
        assertEquals(2, connect(g.proxyUrl, "x.example", echo.localPort).second)
        g.close()
        s.soTimeout = 3000
        assertEquals(-1, runCatching { s.getInputStream().read() }.getOrDefault(-1))
        echo.close()
    }
}
