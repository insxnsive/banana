//! The proxy Banana's own requests go through.
//!
//! ureq has a `win-system-proxy` feature for this. It is not used: it reads `https=host:port` or `http://host:port`
//! as the name of a computer, and then no request gets through.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, UdpSocket};
use ureq::{Proxy, ProxyProtocol};

/// Where Windows keeps the proxy of Settings, Network & internet, Proxy, under the current user.
#[cfg(windows)]
const WINDOWS_SETTINGS: &str = r"Software\Microsoft\Windows\CurrentVersion\Internet Settings";

/// The proxy for Banana's own requests: the one named by `HTTPS_PROXY` and its relatives, and else the one set in
/// Windows, which a browser uses too. A setup script and automatic detection are not followed. Read again on every
/// call.
pub fn system_proxy() -> Option<Proxy> {
    Proxy::try_from_env().or_else(windows_proxy)
}

#[cfg(windows)]
fn windows_proxy() -> Option<Proxy> {
    settings_proxy(WINDOWS_SETTINGS)
}

/// The proxy an add-on is told about, as `HTTPS_PROXY`. The bypass list is not passed on: on a work PC it names
/// internal hosts, and add-ons only reach services on the internet, where it never applies.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AddonProxy {
    pub https_proxy: String,
}

/// The same proxy as [`system_proxy`], for an add-on. None when there is none, when it is on this PC (an add-on's
/// sandbox can't reach this PC, not by its address in the network either), when its address holds a name or password (an
/// add-on gets no sign-in of the user's), and when the bypass list sends everything direct. This PC's addresses are read
/// on every call too, because they change with the network.
pub fn addon_proxy() -> Option<AddonProxy> {
    let name = std::env::var("COMPUTERNAME").ok();
    let this_pc = ThisPc {
        name: name.as_deref(),
        has_address: &has_address,
    };
    match env_addon_proxy(|name| std::env::var(name).ok(), this_pc) {
        Some(found) => found,
        None => windows_addon_proxy(this_pc),
    }
}

/// How a proxy can name this PC.
#[derive(Clone, Copy)]
struct ThisPc<'a> {
    name: Option<&'a str>,
    /// Whether one of its network adapters has the address now.
    has_address: &'a dyn Fn(IpAddr) -> bool,
}

/// Whether `address` is one of this PC's own right now: only then does a connection to it also start from it. Connecting
/// a UDP socket picks that start and sends nothing.
fn has_address(address: IpAddr) -> bool {
    let any: IpAddr = match address {
        IpAddr::V4(_) => Ipv4Addr::UNSPECIFIED.into(),
        IpAddr::V6(_) => Ipv6Addr::UNSPECIFIED.into(),
    };
    // Any port does.
    UdpSocket::bind((any, 0))
        .and_then(|socket| {
            socket.connect((address, 9))?;
            socket.local_addr()
        })
        .is_ok_and(|start| start.ip() == address)
}

/// The names ureq reads a proxy from, in its order, so this is the one Banana uses itself. Windows ignores the case.
const PROXY_NAMES: [&str; 6] = [
    "ALL_PROXY",
    "all_proxy",
    "HTTPS_PROXY",
    "https_proxy",
    "HTTP_PROXY",
    "http_proxy",
];

/// From Banana's own environment: None when it names no proxy that reads, else what the add-on gets of the first one.
fn env_addon_proxy(
    get: impl Fn(&str) -> Option<String>,
    this_pc: ThisPc<'_>,
) -> Option<Option<AddonProxy>> {
    let proxy = PROXY_NAMES
        .iter()
        .find_map(|name| get(name).and_then(|value| Proxy::new(&value).ok()))?;
    let bypass = ["NO_PROXY", "no_proxy"]
        .iter()
        .find_map(|name| get(name))
        .unwrap_or_default();
    Some(for_addon(&proxy, bypass.split(','), this_pc))
}

#[cfg(windows)]
fn windows_addon_proxy(this_pc: ThisPc<'_>) -> Option<AddonProxy> {
    use winreg::{RegKey, enums::HKEY_CURRENT_USER};

    let settings = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(WINDOWS_SETTINGS)
        .ok()?;
    if settings.get_value::<u32, _>("ProxyEnable").ok()? != 1 {
        return None;
    }
    let server: String = settings.get_value("ProxyServer").ok()?;
    let bypass: String = settings.get_value("ProxyOverride").unwrap_or_default();
    for_addon(&from_windows(&server, &bypass)?, bypass.split(';'), this_pc)
}

#[cfg(not(windows))]
fn windows_addon_proxy(_this_pc: ThisPc<'_>) -> Option<AddonProxy> {
    None
}

/// `proxy` written for an add-on: `scheme://host:port` only. A bypass list of `*` sends everything direct.
fn for_addon<'a>(
    proxy: &Proxy,
    bypass: impl Iterator<Item = &'a str>,
    this_pc: ThisPc<'_>,
) -> Option<AddonProxy> {
    if proxy.username().is_some() || proxy.password().is_some() || on_this_pc(proxy.host(), this_pc)
    {
        return None;
    }
    let scheme = match proxy.protocol() {
        ProxyProtocol::Http => "http",
        ProxyProtocol::Https => "https",
        _ => return None,
    };
    let host = proxy.host();
    let host = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_owned()
    };
    if bypass.map(str::trim).any(|entry| entry == "*") {
        return None;
    }
    Some(AddonProxy {
        https_proxy: format!("{scheme}://{host}:{}", proxy.port()),
    })
}

/// Whether `host` names this PC: a loopback or unspecified address, one of its own, `localhost`, or the PC's own name.
fn on_this_pc(host: &str, this_pc: ThisPc<'_>) -> bool {
    let host = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.');
    if let Ok(address) = host.parse::<IpAddr>() {
        // An IPv4 address written as IPv6 counts as itself.
        let address = address.to_canonical();
        return address.is_loopback() || address.is_unspecified() || (this_pc.has_address)(address);
    }
    let host = host.to_ascii_lowercase();
    if host == "localhost" || host.ends_with(".localhost") {
        return true;
    }
    this_pc.name.is_some_and(|name| {
        let name = name.to_ascii_lowercase();
        host == name
            || host
                .strip_prefix(&name)
                .is_some_and(|rest| rest.starts_with('.'))
    })
}

#[cfg(not(windows))]
fn windows_proxy() -> Option<Proxy> {
    None
}

#[cfg(windows)]
fn settings_proxy(key: &str) -> Option<Proxy> {
    use winreg::{RegKey, enums::HKEY_CURRENT_USER};

    let settings = RegKey::predef(HKEY_CURRENT_USER).open_subkey(key).ok()?;
    if settings.get_value::<u32, _>("ProxyEnable").ok()? != 1 {
        return None;
    }
    let server: String = settings.get_value("ProxyServer").ok()?;
    let bypass: String = settings.get_value("ProxyOverride").unwrap_or_default();
    from_windows(&server, &bypass)
}

/// Windows writes one `host:port` for everything, or one for each protocol, as in `http=a:1;https=b:2`. Every
/// request of Banana's is HTTPS, so there only the `https` one counts. `bypass` is the list of hosts to reach
/// directly. None for a value that does not read, and for SOCKS, which Banana is not built with.
#[cfg(any(windows, test))]
fn from_windows(server: &str, bypass: &str) -> Option<Proxy> {
    let server = server.trim();
    let address = if server.contains('=') {
        server.split(';').find_map(|entry| {
            let (protocol, address) = entry.split_once('=')?;
            protocol
                .trim()
                .eq_ignore_ascii_case("https")
                .then_some(address.trim())
        })?
    } else {
        server
    };
    let (protocol, address) = match address.split_once("://") {
        None => (ProxyProtocol::Http, address),
        Some((scheme, rest)) if scheme.eq_ignore_ascii_case("http") => (ProxyProtocol::Http, rest),
        Some((scheme, rest)) if scheme.eq_ignore_ascii_case("https") => {
            (ProxyProtocol::Https, rest)
        }
        Some(_) => return None,
    };
    let address = address.trim_end_matches('/');
    let (host, port) = match address.rsplit_once(':') {
        // An address in brackets without a port ends in `]`.
        Some((host, port)) if !address.ends_with(']') => (host, Some(port.parse::<u16>().ok()?)),
        _ => (address, None),
    };
    if host.is_empty()
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-_[]:".contains(&b))
    {
        return None;
    }
    let mut proxy = Proxy::builder(protocol).host(host);
    if let Some(port) = port {
        proxy = proxy.port(port);
    }
    for entry in bypass
        .split(';')
        .map(str::trim)
        .filter(|one| !one.is_empty())
    {
        proxy = proxy.no_proxy(entry);
    }
    proxy.build().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(server: &str) -> Option<(String, u16)> {
        from_windows(server, "").map(|proxy| (proxy.host().to_owned(), proxy.port()))
    }

    #[test]
    fn every_way_windows_writes_a_proxy_is_read() {
        let local = |port| Some(("127.0.0.1".to_owned(), port));
        for server in [
            "127.0.0.1:8080",
            " http://127.0.0.1:8080/ ",
            "http=10.0.0.1:1;https=127.0.0.1:8080",
            "HTTPS=http://127.0.0.1:8080",
        ] {
            assert_eq!(read(server), local(8080), "{server}");
        }
        assert_eq!(read("proxy.example"), Some(("proxy.example".into(), 80)));
    }

    #[test]
    fn what_cannot_be_used_is_no_proxy() {
        for server in [
            "",
            "http=127.0.0.1:8080",
            "socks=127.0.0.1:1080",
            "socks5://127.0.0.1:1080",
            "127.0.0.1:port",
            "a b:80",
        ] {
            assert_eq!(read(server), None, "{server}");
        }
    }

    fn for_pc(server: &str, bypass: &str) -> Option<AddonProxy> {
        for_addon(&from_windows(server, bypass)?, bypass.split(';'), NATE_PC)
    }

    /// A PC in a home network, with Tailscale.
    const NATE_PC: ThisPc<'static> = ThisPc {
        name: Some("NATE-PC"),
        has_address: &|address| {
            ["192.168.1.20", "100.101.102.103", "fd7a:115c:a1e0::1"]
                .iter()
                .any(|own| own.parse::<IpAddr>() == Ok(address))
        },
    };

    #[test]
    fn an_add_on_gets_a_proxy_elsewhere_without_the_bypass_list() {
        assert_eq!(
            for_pc("proxy.corp:8080", "<local>; *.corp ;10.0.0.5;192.168.*"),
            Some(AddonProxy {
                https_proxy: "http://proxy.corp:8080".into(),
            })
        );
        assert_eq!(
            for_pc("http=10.0.0.1:1;https=https://10.0.0.2:3128", "").map(|p| p.https_proxy),
            Some("https://10.0.0.2:3128".into())
        );
        assert_eq!(
            for_pc("proxy.corp:8080", "*"),
            None,
            "everything goes direct"
        );
    }

    #[test]
    fn an_add_on_gets_no_proxy_on_this_pc_or_with_a_sign_in() {
        for server in [
            "127.0.0.1:8080",
            "127.8.9.1:8080",
            "localhost:8080",
            "[::1]:8080",
            "0.0.0.0:8080",
            "nate-pc:8080",
            "NATE-PC.home:8080",
            "192.168.1.20:8080",
            "http=10.0.0.1:1;https=http://192.168.1.20:8080",
            "100.101.102.103:3128",
            "[fd7a:115c:a1e0::1]:3128",
            "[::ffff:192.168.1.20]:8080",
        ] {
            assert_eq!(for_pc(server, ""), None, "{server}");
        }
        for elsewhere in [
            "nate-pc2:8080",
            "192.168.1.21:8080",
            "100.101.102.104:3128",
            "[fd7a:115c:a1e0::2]:3128",
        ] {
            assert!(for_pc(elsewhere, "").is_some(), "{elsewhere}");
        }
        let signed = Proxy::new("http://user:secret@proxy.corp:8080").unwrap();
        assert_eq!(for_addon(&signed, "".split(','), NATE_PC), None);
        let named = Proxy::new("http://user@proxy.corp:8080").unwrap();
        assert_eq!(for_addon(&named, "".split(','), NATE_PC), None);
    }

    #[test]
    fn a_proxy_banana_inherited_reaches_an_add_on_only_when_it_can_and_without_a_sign_in() {
        let from = |pairs: &[(&str, &str)]| {
            let pairs: Vec<(String, String)> = pairs
                .iter()
                .map(|(k, v)| ((*k).into(), (*v).into()))
                .collect();
            env_addon_proxy(
                move |name| {
                    pairs
                        .iter()
                        .find(|(k, _)| k == name)
                        .map(|(_, v)| v.clone())
                },
                NATE_PC,
            )
        };
        assert_eq!(
            from(&[]),
            None,
            "nothing set: Windows' own setting is asked"
        );
        for (name, value) in [
            ("ALL_PROXY", "http://127.0.0.1:7890"),
            ("all_proxy", "http://localhost:7890"),
            ("HTTPS_PROXY", "http://[::1]:8888"),
            ("https_proxy", "http://nate-pc:3128"),
            ("https_proxy", "http://192.168.1.20:3128"),
            ("HTTP_PROXY", "http://user:secret@proxy.corp:8080"),
            ("http_proxy", "http://user@proxy.corp:8080"),
        ] {
            assert_eq!(from(&[(name, value)]), Some(None), "{name}={value}");
        }
        // The first one ureq reads wins, as for Banana's own requests.
        assert_eq!(
            from(&[
                ("HTTPS_PROXY", "http://proxy.corp:8080"),
                ("ALL_PROXY", "http://127.0.0.1:1")
            ]),
            Some(None)
        );
        assert_eq!(
            from(&[
                ("HTTPS_PROXY", "http://proxy.corp:8080"),
                ("NO_PROXY", "*.corp, intranet")
            ]),
            Some(Some(AddonProxy {
                https_proxy: "http://proxy.corp:8080".into(),
            }))
        );
    }

    #[test]
    fn this_pcs_own_addresses_are_told_from_others() {
        assert!(has_address(Ipv4Addr::LOCALHOST.into()));
        // Reserved for documentation, so no PC has it.
        let other = Ipv4Addr::new(192, 0, 2, 1);
        assert!(!has_address(other.into()));
        // The address this PC would reach it from, when there is a network. Nothing is sent.
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
        if socket.connect((other, 9)).is_ok() {
            assert!(has_address(socket.local_addr().unwrap().ip()));
        }
    }

    #[test]
    fn hosts_on_the_bypass_list_are_reached_directly() {
        let proxy = from_windows("127.0.0.1:8080", "<local>; *.test ;192.168.*").unwrap();
        let direct = |url: &str| proxy.is_no_proxy(&url.parse().unwrap());
        assert!(direct("https://a.test/x"));
        assert!(direct("https://192.168.1.2/x"));
        assert!(!direct("https://github.com/x"));
    }
}
