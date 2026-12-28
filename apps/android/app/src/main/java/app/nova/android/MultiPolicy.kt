package app.nova.android

import org.json.JSONObject

/** The user's choices for multi-network downloading. Everything is off until [on] is switched on. */
data class MultiConfig(
    val on: Boolean = false,
    /** Every download uses it; otherwise only those switched on one by one. */
    val all: Boolean = false,
    val allow: Set<String> = setOf("wifi", "ethernet", "mobile"),
    /** Mobile data costs money: its own switch, off by default. */
    val mobile: Boolean = false,
    val priority: Map<String, Int> = emptyMap(),
    val connections: Int = 16,
    /** Mobile data this feature may use in a month, in MB; 0 = no limit. */
    val capMb: Long = 1024,
    val auto: Boolean = true,
) {
    companion object {
        val KINDS = listOf("wifi", "mobile", "ethernet")

        fun parse(json: String?): MultiConfig {
            val o = runCatching { JSONObject(json ?: "{}") }.getOrDefault(JSONObject())
            val d = MultiConfig()
            val allow = o.optJSONArray("allow")?.let { a -> (0 until a.length()).map { a.optString(it) }.filter { it in KINDS }.toSet() }
            val priority = o.optJSONObject("priority")?.let { p -> KINDS.associateWith { p.optInt(it, 2).coerceIn(1, 3) } }
            return MultiConfig(
                on = o.optBoolean("on", d.on),
                all = o.optBoolean("all", d.all),
                allow = allow ?: d.allow,
                mobile = o.optBoolean("mobile", d.mobile),
                priority = priority ?: d.priority,
                connections = o.optInt("connections", d.connections).coerceIn(1, 32),
                capMb = o.optLong("capMb", d.capMb).coerceIn(0, 1_000_000),
                auto = o.optBoolean("auto", d.auto),
            )
        }
    }
}

/** A network the phone has: its kind and Android's handle for it. */
data class Net(val kind: String, val handle: Long)

/** A route to open: [budget] is the engine's byte counter at which it must stop (mobile data limit). */
data class Pick(val net: Net, val priority: Int, val budget: Long?)

object MultiPolicy {
    /**
     * Which networks may carry downloads.
     *
     * A VPN that is up is the only way out: binding to the networks under it would go around the tunnel and show the
     * real address. [vpnLock] (a VPN was up while these downloads ran, and dropped) gives no route at all, so they
     * wait instead of carrying on in the clear.
     */
    fun choose(nets: List<Net>, vpnActive: Boolean, vpnLock: Boolean, wifiOnly: Boolean, c: MultiConfig, monthMobile: Long, engineMobile: Long): List<Pick> {
        if (vpnActive) return nets.filter { it.kind == "vpn" }.take(1).map { Pick(it, 2, null) }
        if (vpnLock) return emptyList()
        return nets.distinctBy { it.kind }.mapNotNull { n ->
            if (n.kind !in c.allow) return@mapNotNull null
            var budget: Long? = null
            if (n.kind == "mobile") {
                if (!c.mobile || wifiOnly) return@mapNotNull null
                if (c.capMb > 0) {
                    val left = c.capMb * 1024 * 1024 - monthMobile
                    if (left <= 0) return@mapNotNull null
                    budget = engineMobile + left
                }
            }
            Pick(n, c.priority[n.kind] ?: 2, budget)
        }
    }
}
