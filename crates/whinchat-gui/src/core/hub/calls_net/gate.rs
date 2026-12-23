//! The rules every network use of a call passes, in this order (`docs/calls-architecture.md`,
//! section 5):
//!
//! 1. the organisation's `deny_hosts` (against the call server's name, and against the address of
//!    each datagram);
//! 2. "hide my IP address" (`relay_only`): no direct route, no STUN, relays only;
//! 3. the route of the network settings (`whinchat_plugin_net::Egress::route`, the one decision
//!    every path of the program uses): a proxy that applies is used, `require_proxy` turns every
//!    "direct" into a refusal, a broken proxy setting is a refusal. **UDP cannot pass a proxy**, so
//!    where a proxy applies only TCP and TLS (a TURN relay over `CONNECT`) are possible, and a
//!    datagram to a peer is never sent from this device;
//! 4. the address class: a host that a proxy will resolve must be a plain public name or a public
//!    address literal; a host that is resolved here must resolve to public addresses only, or to
//!    private ones when the account's own server is in a private network
//!    ([`Gate::private_servers`]). A server or a datagram is never at a loopback, link-local,
//!    unspecified or multicast address.
//!
//! There is no fallback: a refusal is a refusal, never a direct connection.

use std::net::IpAddr;

use whinchat_plugin_net::addr::is_public;
use whinchat_plugin_net::egress::check_host;
use whinchat_plugin_net::{Egress, Refusal};
use whinchat_tls::route::{ProxyTarget, Route};

use crate::core::calls::NetBlock;

/// The kind of ICE server an address names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scheme {
    Stun,
    Turn,
}

/// How the bytes travel to the server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wire {
    Udp,
    Tcp,
    /// TCP, then TLS (`turns:`).
    Tls,
}

/// An ICE server address, parsed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub scheme: Scheme,
    pub wire: Wire,
    /// A DNS name, or an address without brackets.
    pub host: String,
    pub port: u16,
}

impl Target {
    /// Parses `stun:`, `turn:` and `turns:` addresses (`stuns:` is not used: a reflexive address
    /// is learnt over UDP only). `None` for anything else, including a `turns` address that asks
    /// for UDP.
    #[must_use]
    pub fn parse(url: &str) -> Option<Self> {
        if !whinchat_media::proto::ice_url_is_valid(url) {
            return None;
        }
        let (scheme, rest) = url.split_once(':')?;
        let (hostport, query) = match rest.split_once('?') {
            Some((h, q)) => (h, Some(q)),
            None => (rest, None),
        };
        let (host, port) = if let Some(v6) = hostport.strip_prefix('[') {
            let (addr, tail) = v6.split_once(']')?;
            (addr, tail.strip_prefix(':'))
        } else {
            match hostport.split_once(':') {
                Some((h, p)) => (h, Some(p)),
                None => (hostport, None),
            }
        };
        let tcp = query == Some("transport=tcp");
        let udp = query == Some("transport=udp");
        let (scheme, wire, default_port) = match scheme {
            "stun" if !tcp => (Scheme::Stun, Wire::Udp, 3478),
            "turn" => (Scheme::Turn, if tcp { Wire::Tcp } else { Wire::Udp }, 3478),
            "turns" if !udp => (Scheme::Turn, Wire::Tls, 5349),
            _ => return None,
        };
        let port = match port {
            Some(p) => p.parse().ok().filter(|p| *p != 0)?,
            None => default_port,
        };
        Some(Self {
            scheme,
            wire,
            host: host.to_ascii_lowercase(),
            port,
        })
    }

    /// The address in text form, if the host is a literal.
    #[must_use]
    pub fn literal(&self) -> Option<IpAddr> {
        self.host.parse().ok()
    }
}

/// How a connection to a server is made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Plan {
    /// Resolved here, every address checked, then connected.
    Direct,
    /// Through the proxy's `CONNECT`; the proxy resolves the name.
    Proxy(ProxyTarget),
}

/// What an address is for the purpose of a datagram.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    Public,
    /// A private network (RFC 1918, shared address space, unique-local): a peer on the same
    /// network is a legitimate direct route, a call server there is not allowed.
    Private,
    /// Loopback, link-local, unspecified, multicast, broadcast, documentation and the rest.
    Never,
}

#[must_use]
pub fn class_of(ip: IpAddr) -> Class {
    let ip = ip.to_canonical();
    // (The media process's own rule first: it names the metadata services, too.)
    if !whinchat_media::sdp::address_is_allowed(ip) {
        return Class::Never;
    }
    if is_public(ip) {
        return Class::Public;
    }
    if whinchat_media::sdp::address_is_private(ip) {
        Class::Private
    } else {
        Class::Never
    }
}

/// An address that stands for "any public address" when only the settings are asked.
const PROBE: &str = "203.0.113.1";

/// The rules of one call.
#[derive(Clone)]
pub struct Gate {
    egress: Egress,
    relay_only: bool,
    /// Which addresses a server (or, resolved here, a name) may have. The program uses
    /// [`is_public`]; tests that run on the loopback replace it.
    server_addr_ok: fn(IpAddr) -> bool,
    /// Which class of address a datagram may go to. The program refuses [`Class::Never`]; tests
    /// that run on the loopback replace it.
    peer_class_ok: fn(Class) -> bool,
    /// The account's own server is in a private network: its STUN and TURN servers may be too.
    private_servers: bool,
}

impl std::fmt::Debug for Gate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Gate")
            .field("relay_only", &self.relay_only)
            .finish_non_exhaustive()
    }
}

fn of_refusal(r: Refusal) -> NetBlock {
    match r {
        Refusal::ProxyRequired => NetBlock::ProxyRequired,
        Refusal::Denied => NetBlock::DeniedHost,
        Refusal::Name | Refusal::Address | Refusal::Resolve => NetBlock::Address,
        Refusal::Setting => NetBlock::ProxySetting,
    }
}

impl Gate {
    #[must_use]
    pub fn with(egress: Egress, relay_only: bool) -> Self {
        Self {
            egress,
            relay_only,
            server_addr_ok: is_public,
            peer_class_ok: |c| c != Class::Never,
            private_servers: false,
        }
    }

    /// Lets STUN and TURN servers be in a private network (RFC 1918, carrier NAT, unique-local),
    /// for an account whose own server is in one. Loopback and link-local stay refused, and
    /// `deny_hosts` and the proxy rules apply as always.
    #[must_use]
    pub fn private_servers(mut self, on: bool) -> Self {
        self.private_servers = on;
        self
    }

    /// For tests that talk to servers on the loopback: lets every address through. Never used
    /// by the program.
    #[cfg(test)]
    #[must_use]
    pub fn permissive(mut self) -> Self {
        self.server_addr_ok = |_| true;
        self.peer_class_ok = |_| true;
        self
    }

    /// How to reach a call server (rules 1, 3 and 4, for the name).
    ///
    /// # Errors
    /// [`NetBlock`]: the connection must not be made.
    pub fn server(&self, t: &Target) -> Result<Plan, NetBlock> {
        if self.egress.is_denied(&t.host) {
            return Err(NetBlock::DeniedHost);
        }
        if let Some(ip) = t.literal()
            && self.egress.is_denied(&ip.to_string())
        {
            return Err(NetBlock::DeniedHost);
        }
        match self.egress.route(&t.host).map_err(of_refusal)? {
            Route::Direct => {
                // The addresses are checked after resolving ([`Gate::addresses`]); a literal now.
                if let Some(ip) = t.literal() {
                    self.addresses(&[ip])?;
                }
                Ok(Plan::Direct)
            }
            Route::Proxy(p) => {
                if t.wire == Wire::Udp {
                    return Err(NetBlock::ProxyNoUdp);
                }
                // The proxy resolves the name: only a plain public name, or a public literal,
                // is sent to it.
                match t.literal() {
                    Some(ip) => self.addresses(&[ip])?,
                    None => {
                        check_host(&t.host).map_err(|_| NetBlock::Address)?;
                    }
                }
                Ok(Plan::Proxy(p))
            }
        }
    }

    /// The addresses a name resolved to: every one must be allowed (a name that mixes public and
    /// private addresses is refused whole).
    ///
    /// # Errors
    /// [`NetBlock::Address`] (or [`NetBlock::DeniedHost`] for a denied literal).
    pub fn addresses(&self, ips: &[IpAddr]) -> Result<(), NetBlock> {
        if ips.is_empty() {
            return Err(NetBlock::Address);
        }
        for ip in ips {
            if self.egress.is_denied(&ip.to_string()) {
                return Err(NetBlock::DeniedHost);
            }
            let ip = ip.to_canonical();
            let allowed = (self.server_addr_ok)(ip)
                || (self.private_servers && class_of(ip) == Class::Private);
            if !allowed {
                return Err(NetBlock::Address);
            }
        }
        Ok(())
    }

    /// Whether a UDP socket for direct routes may be opened at all.
    ///
    /// # Errors
    /// [`NetBlock`].
    pub fn bind_udp(&self) -> Result<(), NetBlock> {
        if self.relay_only {
            return Err(NetBlock::DirectForbidden);
        }
        match self.egress.route(PROBE).map_err(of_refusal)? {
            Route::Direct => Ok(()),
            Route::Proxy(_) => Err(NetBlock::ProxyNoUdp),
        }
    }

    /// Whether a datagram may go to, or be taken from, `ip`. `via_relay`: the datagram travels
    /// through a TURN relay, so this device never sends to the address itself.
    ///
    /// # Errors
    /// [`NetBlock`].
    pub fn datagram(&self, ip: IpAddr, via_relay: bool) -> Result<(), NetBlock> {
        let ip = ip.to_canonical();
        if self.egress.is_denied(&ip.to_string()) {
            return Err(NetBlock::DeniedHost);
        }
        if !(self.peer_class_ok)(class_of(ip)) {
            return Err(NetBlock::Address);
        }
        if via_relay {
            return Ok(());
        }
        if self.relay_only {
            return Err(NetBlock::DirectForbidden);
        }
        match self.egress.route(&ip.to_string()).map_err(of_refusal)? {
            Route::Direct => Ok(()),
            Route::Proxy(_) => Err(NetBlock::ProxyNoUdp),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use whinchat_tls::netconf::{NetConf, ProxyMode};

    fn egress(proxy: ProxyMode, require: bool, deny: &[&str]) -> Egress {
        Egress::new(
            NetConf {
                proxy,
                require_proxy: require,
                ..NetConf::default()
            },
            None,
            deny.iter().map(ToString::to_string).collect(),
        )
    }

    fn manual() -> ProxyMode {
        ProxyMode::Manual {
            url: "http://proxy.example.com:3128".into(),
            no_proxy: "exempt.example.com,93.184.215.0/24".into(),
            auth: false,
        }
    }

    fn t(url: &str) -> Target {
        Target::parse(url).unwrap_or_else(|| panic!("{url}"))
    }

    #[test]
    fn parses_server_addresses() {
        let x = t("turn:turn.example.com");
        assert_eq!((x.scheme, x.wire, x.port), (Scheme::Turn, Wire::Udp, 3478));
        assert_eq!(t("turn:turn.example.com:443?transport=tcp").wire, Wire::Tcp);
        assert_eq!(t("turns:turn.example.com").port, 5349);
        assert_eq!(t("turns:turn.example.com").wire, Wire::Tls);
        assert_eq!(t("stun:stun.example.com:19302").port, 19302);
        assert_eq!(t("turn:[2001:db8::1]:3478").host, "2001:db8::1");
        assert_eq!(t("turn:Turn.Example.com").host, "turn.example.com");
        for bad in [
            "http://x",
            "stuns:x.example.com",
            "turns:x.example.com?transport=udp",
            "stun:x.example.com?transport=tcp",
            "turn:x.example.com:0",
            "turn:",
            "turn:a b",
            "turn:user@host",
        ] {
            assert!(Target::parse(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn deny_hosts_comes_first() {
        let g = Gate::with(
            egress(
                ProxyMode::Direct,
                false,
                &["*.bad.example.com", "198.51.100.7"],
            ),
            false,
        );
        assert_eq!(
            g.server(&t("turn:a.bad.example.com")),
            Err(NetBlock::DeniedHost)
        );
        assert_eq!(g.server(&t("turn:198.51.100.7")), Err(NetBlock::DeniedHost));
        // A datagram to a denied address is not sent either, on any route.
        assert_eq!(
            g.datagram("198.51.100.7".parse().unwrap(), true),
            Err(NetBlock::DeniedHost)
        );
        assert!(g.server(&t("turn:good.example.com")).is_ok());
    }

    #[test]
    fn a_direct_route_checks_the_addresses() {
        let g = Gate::with(egress(ProxyMode::Direct, false, &[]), false);
        // Literals are checked at once, names after they resolved.
        assert_eq!(g.server(&t("turn:10.0.0.5")), Err(NetBlock::Address));
        assert_eq!(g.server(&t("turn:127.0.0.1")), Err(NetBlock::Address));
        assert_eq!(g.server(&t("turn:169.254.169.254")), Err(NetBlock::Address));
        assert_eq!(g.server(&t("turn:[fd00::1]")), Err(NetBlock::Address));
        assert_eq!(g.server(&t("turn:93.184.216.34")), Ok(Plan::Direct));
        assert_eq!(
            g.addresses(&[
                "93.184.216.34".parse().unwrap(),
                "10.0.0.1".parse().unwrap()
            ]),
            Err(NetBlock::Address)
        );
        assert_eq!(g.addresses(&[]), Err(NetBlock::Address));
    }

    #[test]
    fn servers_in_a_private_network_only_with_a_private_account_server() {
        let deny = egress(ProxyMode::Direct, false, &["10.0.0.9"]);
        let g = Gate::with(deny.clone(), false).private_servers(true);
        assert_eq!(g.server(&t("turn:10.0.0.5")), Ok(Plan::Direct));
        assert_eq!(g.server(&t("turn:[fd00::1]")), Ok(Plan::Direct));
        assert_eq!(
            g.addresses(&[
                "192.168.1.5".parse().unwrap(),
                "100.64.0.9".parse().unwrap()
            ]),
            Ok(())
        );
        // Loopback, link-local and metadata services never; the deny list still holds.
        for bad in [
            "turn:127.0.0.1",
            "turn:[::1]",
            "turn:169.254.1.1",
            "turn:169.254.169.254",
            "turn:[fe80::1]",
            "turn:100.100.100.200",
        ] {
            assert_eq!(g.server(&t(bad)), Err(NetBlock::Address), "{bad}");
        }
        assert_eq!(g.server(&t("turn:10.0.0.9")), Err(NetBlock::DeniedHost));
        assert_eq!(
            g.addresses(&["10.0.0.9".parse().unwrap()]),
            Err(NetBlock::DeniedHost)
        );
        // Without it a private server is refused.
        let g = Gate::with(deny, false);
        assert_eq!(g.server(&t("turn:10.0.0.5")), Err(NetBlock::Address));
        // The proxy rules hold: no UDP through a proxy, require_proxy refuses direct.
        let g = Gate::with(egress(manual(), false, &[]), false).private_servers(true);
        assert_eq!(g.server(&t("turn:10.0.0.5")), Err(NetBlock::ProxyNoUdp));
        assert!(matches!(g.server(&t("turns:10.0.0.5")), Ok(Plan::Proxy(_))));
        let g = Gate::with(egress(ProxyMode::Direct, true, &[]), false).private_servers(true);
        assert_eq!(g.server(&t("turns:10.0.0.5")), Err(NetBlock::ProxyRequired));
    }

    #[test]
    fn a_proxy_carries_tcp_and_tls_but_not_udp() {
        let g = Gate::with(egress(manual(), false, &[]), false);
        assert_eq!(
            g.server(&t("turn:turn.example.com")),
            Err(NetBlock::ProxyNoUdp)
        );
        assert!(matches!(
            g.server(&t("turn:turn.example.com?transport=tcp")),
            Ok(Plan::Proxy(_))
        ));
        assert!(matches!(
            g.server(&t("turns:turn.example.com")),
            Ok(Plan::Proxy(_))
        ));
        // Names that must not be handed to a proxy.
        for bad in [
            "turns:localhost",
            "turns:intranet",
            "turns:a.internal",
            "turns:10-0-0-1.nip.io",
            "turns:10.0.0.1",
            "turns:127.0.0.1",
        ] {
            assert_eq!(g.server(&t(bad)), Err(NetBlock::Address), "{bad}");
        }
        // A public address literal is fine (it is checked, nothing is left to the proxy to resolve).
        assert!(matches!(
            g.server(&t("turns:93.184.216.34")),
            Ok(Plan::Proxy(_))
        ));
        // The exception list sends the host direct, where UDP is possible.
        assert_eq!(g.server(&t("turn:exempt.example.com")), Ok(Plan::Direct));
    }

    #[test]
    fn require_proxy_without_a_proxy_refuses_everything() {
        let g = Gate::with(egress(ProxyMode::Direct, true, &[]), false);
        for u in [
            "turn:turn.example.com",
            "turn:turn.example.com?transport=tcp",
            "turns:turn.example.com",
        ] {
            assert_eq!(g.server(&t(u)), Err(NetBlock::ProxyRequired), "{u}");
        }
        assert_eq!(g.bind_udp(), Err(NetBlock::ProxyRequired));
        assert_eq!(
            g.datagram("93.184.216.34".parse().unwrap(), false),
            Err(NetBlock::ProxyRequired)
        );
    }

    #[test]
    fn a_broken_proxy_setting_refuses_and_never_goes_direct() {
        let g = Gate::with(egress(ProxyMode::Blocked, false, &[]), false);
        assert_eq!(
            g.server(&t("turns:turn.example.com")),
            Err(NetBlock::ProxySetting)
        );
        assert_eq!(g.bind_udp(), Err(NetBlock::ProxySetting));
    }

    #[test]
    fn a_proxy_that_applies_leaves_no_direct_udp() {
        let g = Gate::with(egress(manual(), false, &[]), false);
        assert_eq!(g.bind_udp(), Err(NetBlock::ProxyNoUdp));
        assert_eq!(
            g.datagram("93.184.216.34".parse().unwrap(), false),
            Err(NetBlock::ProxyNoUdp)
        );
        // Through a relay the datagram does not leave from here.
        assert_eq!(g.datagram("93.184.216.34".parse().unwrap(), true), Ok(()));
        // An address on the exception list is direct.
        assert_eq!(g.datagram("93.184.215.9".parse().unwrap(), false), Ok(()));
    }

    #[test]
    fn hide_my_address_allows_relays_only() {
        let g = Gate::with(egress(ProxyMode::Direct, false, &[]), true);
        assert_eq!(g.bind_udp(), Err(NetBlock::DirectForbidden));
        assert_eq!(
            g.datagram("93.184.216.34".parse().unwrap(), false),
            Err(NetBlock::DirectForbidden)
        );
        assert_eq!(g.datagram("93.184.216.34".parse().unwrap(), true), Ok(()));
        assert!(g.server(&t("turns:turn.example.com")).is_ok());
    }

    #[test]
    fn datagrams_never_go_to_loopback_link_local_or_multicast() {
        let g = Gate::with(egress(ProxyMode::Direct, false, &[]), false);
        for ip in [
            "127.0.0.1",
            "169.254.1.1",
            "0.0.0.0",
            "224.0.0.1",
            "255.255.255.255",
            "::1",
            "fe80::1",
            "ff02::1",
            "::ffff:127.0.0.1",
        ] {
            assert_eq!(
                g.datagram(ip.parse().unwrap(), false),
                Err(NetBlock::Address),
                "{ip}"
            );
            assert_eq!(
                g.datagram(ip.parse().unwrap(), true),
                Err(NetBlock::Address),
                "{ip}"
            );
        }
        // A peer on the same private network is a legitimate direct route.
        for ip in [
            "192.168.1.7",
            "10.1.2.3",
            "172.20.0.1",
            "fd12::1",
            "100.64.0.9",
        ] {
            assert_eq!(g.datagram(ip.parse().unwrap(), false), Ok(()), "{ip}");
        }
        assert_eq!(g.datagram("93.184.216.34".parse().unwrap(), false), Ok(()));
    }

    #[test]
    fn address_classes() {
        let c = |s: &str| class_of(s.parse().unwrap());
        assert_eq!(c("93.184.216.34"), Class::Public);
        assert_eq!(c("2606:2800:220:1::1"), Class::Public);
        assert_eq!(c("192.168.0.1"), Class::Private);
        assert_eq!(c("::ffff:192.168.0.1"), Class::Private);
        assert_eq!(c("127.0.0.1"), Class::Never);
        assert_eq!(c("203.0.113.5"), Class::Never);
        assert_eq!(c("fe80::1"), Class::Never);
        // Metadata services, also where they look public or private.
        assert_eq!(c("168.63.129.16"), Class::Never);
        assert_eq!(c("100.100.100.200"), Class::Never);
        assert_eq!(c("fd00:ec2::254"), Class::Never);
        // IPv4 addresses inside IPv6 spellings: whatever is inside, the pump never sends there
        // (IPv4-compatible, 6to4, Teredo, NAT64 well-known and local-use, IPv4-translated,
        // site-local), nor to the reserved IPv4 block.
        for s in [
            "::127.0.0.1",
            "::a9fe:a9fe",
            "2002:7f00:1::1",
            "2002:a9fe:a9fe::1",
            "2002:c0a8:101::1",
            "2001:0:7f00:1::1",
            "64:ff9b::127.0.0.1",
            "64:ff9b::169.254.169.254",
            "64:ff9b::192.168.1.1",
            "64:ff9b:1::7f00:1",
            "::ffff:0:127.0.0.1",
            "::ffff:169.254.169.254",
            "::ffff:0.0.0.0",
            "fec0::1",
            "240.0.0.1",
            "255.255.255.255",
        ] {
            assert_eq!(c(s), Class::Never, "{s}");
        }
    }
}
