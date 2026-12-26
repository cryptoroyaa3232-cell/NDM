# ArmanVPN adapter (`crates/arman-adapter`)

NDM can run the core of [ArmanVPN](https://github.com/armanlife/arman-vpn-client) as a **separate program** and download
through its local SOCKS5 port. This crate starts it, locks it down, turns the proxy on and off and hands out the
endpoint. **No app uses it yet**: there is no setting or screen, and nothing ships the core.

Contract read at upstream commit `d42be7573ae36d512dd178b54b61304174a53c3e`; behaviour tested on release `v1.0.24`.

## Open decision for the owner: licence and shipping

NDM is MIT. ArmanVPN is GPL-3.0 and its WARP engine (Aether) is AGPL-3.0. This crate copies and links none of their
code; it uses a command line, a JSON file and a loopback HTTP API. Whether NDM may **bundle or download** the program
for users, and on what terms, is not decided, and this document is not legal advice. Until then the core is fetched
only by the CI test.

## What the adapter does

| Rule | How |
|---|---|
| Only the pinned program runs | SHA-256 of the executable is checked before every start |
| Loopback only, own ports | free ports picked per start; 10810/10820 refused |
| New logins per start | 256-bit SOCKS5 user/password; dashboard password locked (below); removed from disk by `stop` |
| The API needs the token | a start whose API answers without `X-Local-Token` is refused |
| No system proxy | `system_proxy.mode=clear`; NDM never calls `/api/system-proxy` |
| Nothing goes around Mozilla | routing off, no region, WARP off, `warp_other_ports=false`, no upstream proxy, no shared relay |
| Fail closed | `endpoint` answers only after the running core confirmed all rules; a violation turns the proxy off |
| No orphan | the core exits when its standard input closes, so also when NDM crashes |

`dashboard.password_hash` is set to `!<random>` instead of a bcrypt hash: the core only needs the field to be filled,
and this way **no** password opens the dashboard (checked on the real core). It is entered with the local token, or
with a one-time link (`sign_in_url`) through which the user adds the Mozilla account.

Other keys of `config.json` (account order, chosen location, DNS, ...) are left as they are.

## Using the endpoint

The URL is `socks5h://`, so names are resolved at the exit. NDM's default `ProxyDnsPolicy::FailClosed` refuses such a
proxy for domain names because it cannot check where they resolve. For this managed endpoint `TrustProxy` is needed.
The reasoning: names resolve outside the user's network, and literal private addresses are still refused by NDM's URL
policy. The integration must make this exception **for this endpoint only**, not for user-typed proxies, and must drop
the endpoint when the proxy is turned off or `verify` fails. It must not fall back to a direct connection.

## Known limits of the core (upstream behaviour)

* `Running` means the listener is up, not that Mozilla is reachable. Use `ArmanStatus::link`.
* Loopback and private **IP literals** are dialled directly by the core. NDM's URL policy refuses them first.
* Google's push server (`mtalk.google.com`, ports 443 and 5228) is tried **directly** by the core even with routing off,
  and no setting turns this off.
* Only ports the Mozilla proxy accepts work. With WARP off, other ports fail.
* The sign-in link opens the full dashboard, where the user can change anything, including the system proxy. `verify`
  catches that only when it is called; the integration has to call it periodically.
* `shared_relay_enabled` is off for privacy. Where Mozilla answers HTTP 451 the connection then fails.
* The SOCKS5 password is in `config.json` while the core runs, because the core reads it from there.

## Tests

* `cargo test -p nova-arman-adapter`: unit tests, and contract tests against `fake-arman-core`.
* `NDM_ARMAN_CORE=<binary> cargo test -p nova-arman-adapter --test real_core -- --ignored`: the real core, offline,
  with a placeholder account. Passed on the Linux binary, and on the Windows binary under Wine 9.0.

**Not verified anywhere:** signing in with a real Mozilla account, traffic through Mozilla, changing location, WARP, and
behaviour on real Windows.
