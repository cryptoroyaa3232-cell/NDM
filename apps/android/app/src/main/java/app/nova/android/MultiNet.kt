package app.nova.android

import android.content.Context
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import org.json.JSONArray
import org.json.JSONObject
import java.util.Calendar

/**
 * Watches the phone's networks and tells the engine which routes it may use. Does nothing at all while the feature is
 * off: no listeners, no gateways, mobile data is not woken.
 */
object MultiNet {
    private const val PREFS = "nova"
    private const val KEY = "multi"

    private lateinit var app: Context
    private lateinit var cm: ConnectivityManager
    private var config = MultiConfig()
    private val networks = LinkedHashMap<Network, NetworkCapabilities>()
    private var defaultIsVpn = false
    private var vpnLock = false
    private var active = 0
    private var screenOpen = false
    private var watching: ConnectivityManager.NetworkCallback? = null
    private var watchingDefault: ConnectivityManager.NetworkCallback? = null
    private var holdingMobile: ConnectivityManager.NetworkCallback? = null
    private val gateways = HashMap<Net, RouteGateway>()
    private var lastPlan = ""
    private var engineMobile = 0L
    private var poller: Thread? = null

    private fun prefs() = app.getSharedPreferences(PREFS, Context.MODE_PRIVATE)

    @Synchronized
    fun init(context: Context) {
        if (::app.isInitialized) return
        app = context.applicationContext
        cm = app.getSystemService(Context.CONNECTIVITY_SERVICE) as ConnectivityManager
        config = MultiConfig.parse(prefs().getString(KEY, null))
        if (config.on) start()
    }

    @Synchronized
    fun configure(json: String) {
        if (!::app.isInitialized) return
        val next = MultiConfig.parse(json)
        val was = config.on
        config = next
        prefs().edit().putString(KEY, json).apply()
        if (next.on && !was) start() else if (!next.on && was) stop() else if (next.on) refresh()
    }

    private fun start() {
        val watch = object : ConnectivityManager.NetworkCallback() {
            override fun onCapabilitiesChanged(network: Network, caps: NetworkCapabilities) = changed { networks[network] = caps }
            override fun onLost(network: Network) = changed { networks.remove(network) }
        }
        val default = object : ConnectivityManager.NetworkCallback() {
            override fun onCapabilitiesChanged(network: Network, caps: NetworkCapabilities) =
                changed { defaultIsVpn = caps.hasTransport(NetworkCapabilities.TRANSPORT_VPN) }
            override fun onLost(network: Network) = changed { defaultIsVpn = false }
        }
        // Known before the first route is offered, so nothing goes around a VPN while the listeners start up.
        defaultIsVpn = vpnNow()
        runCatching {
            val all = NetworkRequest.Builder().addCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
                .removeCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN).build()
            cm.registerNetworkCallback(all, watch)
            watching = watch
            cm.registerDefaultNetworkCallback(default)
            watchingDefault = default
        }
        refresh()
    }

    private fun vpnNow(): Boolean =
        runCatching { cm.getNetworkCapabilities(cm.activeNetwork)?.hasTransport(NetworkCapabilities.TRANSPORT_VPN) == true }.getOrDefault(false)

    /** "Wi-Fi only" or another rule outside this object changed. */
    @Synchronized
    fun policyChanged() {
        if (::app.isInitialized && config.on) refresh()
    }

    private fun stop() {
        for (c in listOf(watching, watchingDefault, holdingMobile)) c?.let { runCatching { cm.unregisterNetworkCallback(it) } }
        watching = null
        watchingDefault = null
        holdingMobile = null
        networks.clear()
        vpnLock = false
        gateways.values.forEach { it.close() }
        gateways.clear()
        publish(JSONObject().put("enabled", false))
    }

    @Synchronized
    private fun changed(update: () -> Unit) {
        if (!config.on) return
        update()
        refresh()
    }

    private fun kindOf(c: NetworkCapabilities): String? = when {
        c.hasTransport(NetworkCapabilities.TRANSPORT_VPN) -> "vpn"
        !c.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET) -> null
        c.hasTransport(NetworkCapabilities.TRANSPORT_WIFI) -> "wifi"
        c.hasTransport(NetworkCapabilities.TRANSPORT_CELLULAR) -> "mobile"
        c.hasTransport(NetworkCapabilities.TRANSPORT_ETHERNET) -> "ethernet" // USB adapters and USB network
        else -> null
    }

    private fun month(): String = Calendar.getInstance().let { "${it.get(Calendar.YEAR)}-${it.get(Calendar.MONTH) + 1}" }

    private fun monthMobile(): Long = if (prefs().getString("multi_month", "") == month()) prefs().getLong("multi_bytes", 0) else 0

    /** Android turns mobile data's radio off while Wi-Fi is up; asking for it keeps it, only while it is needed. */
    private fun holdMobile() {
        val wanted = config.mobile && "mobile" in config.allow && !NetworkGuard.restricted && !defaultIsVpn && (active > 0 || screenOpen)
        if (wanted && holdingMobile == null) {
            val callback = object : ConnectivityManager.NetworkCallback() {}
            val request = NetworkRequest.Builder().addTransportType(NetworkCapabilities.TRANSPORT_CELLULAR)
                .addCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET).build()
            if (runCatching { cm.requestNetwork(request, callback) }.isSuccess) holdingMobile = callback
        } else if (!wanted) {
            holdingMobile?.let { runCatching { cm.unregisterNetworkCallback(it) } }
            holdingMobile = null
        }
    }

    private fun current(): List<Pair<Network, Net>> =
        networks.mapNotNull { (network, caps) -> kindOf(caps)?.let { network to Net(it, network.networkHandle) } }

    private fun refresh() {
        if (!config.on) return
        if (vpnNow()) defaultIsVpn = true
        if (defaultIsVpn && active > 0) vpnLock = true
        holdMobile()
        val found = current()
        val picks = MultiPolicy.choose(found.map { it.second }, defaultIsVpn, vpnLock, NetworkGuard.restricted, config, monthMobile(), engineMobile)
        // Gateways of networks no longer chosen are closed first: their tunnels die with them.
        val keep = picks.map { it.net }.toSet()
        gateways.keys.filter { it !in keep }.forEach { gateways.remove(it)?.close() }
        val routes = JSONArray()
        for (pick in picks) {
            val network = found.firstOrNull { it.second == pick.net }?.first ?: continue
            val gateway = gateways[pick.net] ?: runCatching {
                RouteGateway(
                    open = { network.socketFactory.createSocket() },
                    resolve = { network.getAllByName(it) },
                    allowed = { pick.net.kind == "vpn" || !(defaultIsVpn || vpnNow()) },
                )
            }.getOrNull()?.also { gateways[pick.net] = it } ?: continue
            routes.put(
                JSONObject().put("id", pick.net.kind).put("proxy", gateway.proxyUrl).put("priority", pick.priority)
                    .put("max_connections", config.connections).put("budget", pick.budget ?: JSONObject.NULL),
            )
        }
        publish(JSONObject().put("enabled", true).put("all", config.all).put("auto", config.auto).put("routes", routes))
    }

    private fun publish(plan: JSONObject) {
        val text = plan.toString()
        if (text == lastPlan) return
        lastPlan = text
        Bridge.call("set_routes", JSONObject().put("plan", plan))
    }

    /** Called with the number of running downloads whenever it may have changed. */
    @Synchronized
    fun onActive(count: Int) {
        if (!::app.isInitialized || !config.on) return
        val before = active
        active = count
        if (count == 0) vpnLock = false
        if ((before == 0) != (count == 0)) refresh()
        if (count > 0 && poller == null) {
            poller = Thread({
                while (synchronized(this) { active > 0 && config.on }) {
                    Bridge.call("route_usage")
                    Thread.sleep(2000)
                }
                Bridge.call("route_usage")
                synchronized(this) { poller = null }
            }, "nova-usage").apply { isDaemon = true; start() }
        }
    }

    /** The engine's per-route counters: mobile data is added to this month's total. */
    @Synchronized
    fun onUsage(json: String) {
        val total = runCatching { JSONObject(json).optLong("mobile") }.getOrDefault(0)
        val delta = total - engineMobile
        engineMobile = total
        if (delta <= 0) return
        val used = monthMobile() + delta
        prefs().edit().putString("multi_month", month()).putLong("multi_bytes", used).apply()
        if (config.capMb > 0 && used >= config.capMb * 1024 * 1024) refresh()
    }

    /** The dashboard is open: mobile data is woken so it can be shown. */
    @Synchronized
    fun watch(open: Boolean) {
        if (screenOpen == open) return
        screenOpen = open
        if (config.on) refresh()
    }

    /** The user accepts to go on without the VPN that dropped. */
    @Synchronized
    fun releaseVpnLock() {
        vpnLock = false
        active = 0
        if (config.on) refresh()
    }

    @Synchronized
    fun info(): String {
        val out = JSONObject()
        if (!::app.isInitialized) return out.toString()
        val nets = JSONArray()
        current().map { it.second.kind }.distinct().forEach { nets.put(it) }
        return out.put("networks", nets).put("vpn", defaultIsVpn).put("locked", vpnLock && !defaultIsVpn)
            .put("monthMobile", monthMobile()).toString()
    }
}
