//! What the running core must report before NDM sends a single byte through it.

use crate::api::{Settings, Status};

pub(crate) struct Expected<'a> {
    pub socks_listen: &'a str,
    pub socks_username: &'a str,
    pub socks_password: &'a str,
}

/// The broken rules, by short name; empty when the core is configured as required.
pub(crate) fn violations(status: &Status, settings: &Settings, expected: &Expected<'_>) -> Vec<&'static str> {
    let config = &settings.config;
    let mut broken = Vec::new();
    let mut rule = |ok: bool, name: &'static str| {
        if !ok {
            broken.push(name);
        }
    };
    rule(settings.dashboard_login_required, "api_login_off");
    rule(config.system_proxy.mode == "clear" && status.system_proxy == "clear", "system_proxy");
    rule(status.tun.as_ref().is_none_or(|t| t.state == "off"), "tun");
    rule(!config.routing.enabled, "direct_routing");
    let network = &config.network;
    rule(!network.warp_enabled && !network.warp_only && !network.warp_always, "warp_setting");
    rule(!status.warp.on && !status.warp.only && !status.warp.active, "warp_running");
    rule(!config.routing.warp_other_ports, "warp_other_ports");
    rule(
        !network.upstream_proxy_enabled && status.upstream_proxy.as_deref().is_none_or(str::is_empty),
        "upstream_proxy",
    );
    rule(!network.shared_relay_enabled, "shared_relay");
    rule(config.proxy.listen == expected.socks_listen, "socks_address");
    rule(
        config.proxy.username == expected.socks_username && config.proxy.password == expected.socks_password,
        "socks_login",
    );
    if let Some(proxy) = &status.proxy {
        rule(proxy.listen == expected.socks_listen, "socks_listener_address");
        rule(proxy.login_required, "socks_open");
    }
    broken
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    const EXPECTED: Expected<'static> =
        Expected { socks_listen: "127.0.0.1:41000", socks_username: "u", socks_password: "p" };

    fn status() -> Value {
        json!({
            "state": { "phase": "running" },
            "proxy": { "listen": "127.0.0.1:41000", "login_required": true },
            "system_proxy": "clear",
            "version": "1.0.24"
        })
    }

    fn settings() -> Value {
        json!({
            "dashboard_login_required": true,
            "config": {
                "proxy": { "listen": "127.0.0.1:41000", "username": "u", "password": "p" },
                "system_proxy": { "mode": "clear" },
                "routing": { "enabled": false, "warp_other_ports": false },
                "network": { "warp_enabled": false, "upstream_proxy_enabled": false, "shared_relay_enabled": false }
            }
        })
    }

    fn run(status: Value, settings: Value) -> Vec<&'static str> {
        violations(&serde_json::from_value(status).unwrap(), &serde_json::from_value(settings).unwrap(), &EXPECTED)
    }

    #[test]
    fn the_required_setup_passes() {
        assert!(run(status(), settings()).is_empty());
    }

    #[test]
    fn every_rule_is_checked() {
        let cases: [(&str, &str, Value, &str); 17] = [
            ("settings", "/dashboard_login_required", json!(false), "api_login_off"),
            ("settings", "/config/system_proxy/mode", json!("set"), "system_proxy"),
            ("status", "/system_proxy", json!("tun"), "system_proxy"),
            ("status", "/tun", json!({ "state": "on" }), "tun"),
            ("settings", "/config/routing/enabled", json!(true), "direct_routing"),
            ("settings", "/config/network/warp_enabled", json!(true), "warp_setting"),
            ("settings", "/config/network/warp_only", json!(true), "warp_setting"),
            ("status", "/warp", json!({ "active": true }), "warp_running"),
            ("settings", "/config/routing/warp_other_ports", json!(true), "warp_other_ports"),
            ("settings", "/config/network/upstream_proxy_enabled", json!(true), "upstream_proxy"),
            ("status", "/upstream_proxy", json!("10.0.0.1:1080"), "upstream_proxy"),
            ("settings", "/config/network/shared_relay_enabled", json!(true), "shared_relay"),
            ("settings", "/config/proxy/listen", json!("0.0.0.0:41000"), "socks_address"),
            ("settings", "/config/proxy/password", json!(""), "socks_login"),
            ("settings", "/config/proxy/username", json!("other"), "socks_login"),
            ("status", "/proxy/listen", json!("0.0.0.0:41000"), "socks_listener_address"),
            ("status", "/proxy/login_required", json!(false), "socks_open"),
        ];
        for (which, pointer, value, expected) in cases {
            let (mut st, mut se) = (status(), settings());
            let target = if which == "status" { &mut st } else { &mut se };
            // Keys the core leaves out when empty are added where they belong.
            let (parent, key) = pointer.rsplit_once('/').unwrap();
            target.pointer_mut(parent).unwrap().as_object_mut().unwrap().insert(key.to_owned(), value);
            assert_eq!(run(st, se), [expected], "{which} {pointer}");
        }
    }

    #[test]
    fn a_missing_required_field_is_not_read_as_safe() {
        for pointer in ["/config/routing", "/config/system_proxy", "/config/network"] {
            let mut se = settings();
            let (parent, key) = pointer.rsplit_once('/').unwrap();
            se.pointer_mut(parent).unwrap().as_object_mut().unwrap().remove(key);
            assert!(serde_json::from_value::<Settings>(se).is_err(), "{pointer}");
        }
    }
}
