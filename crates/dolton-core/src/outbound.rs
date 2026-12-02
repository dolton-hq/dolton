//! The rule for an address that the team's service connects to for an agent (the sign-in
//! to a connected product, the door of an app that the team built):
//!
//! - only `http` and `https`, with no name or password in the address;
//! - only public addresses: never this computer, its link (169.254.x.x holds the keys
//!   of a cloud machine), a private network (10/8, 172.16/12, 192.168/16), the shared
//!   space of carriers and Tailscale (100.64/10), unique local IPv6 (fc00::/7, Fly's
//!   6PN too), or a NAT64 or 6to4 address with such an address inside. The check is on
//!   the address that the connection uses (`resolve`), so a name cannot point elsewhere
//!   later. `local` lifts it, for a team on a person's own computer.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs};

/// The words of the resolver's refusal: they come back in the error of
/// the connection.
const NOT_PUBLIC: &str = "not a public address";

fn public_v4(v: Ipv4Addr) -> bool {
    let [a, b, c, _] = v.octets();
    !(a == 0 // this network
        || a == 10 // private
        || a == 127 // this computer
        || (a == 100 && (64..128).contains(&b)) // carriers' shared space, Tailscale
        || (a == 169 && b == 254) // the link: the keys of a cloud machine
        || (a == 172 && (16..32).contains(&b)) // private
        || (a == 192 && b == 168) // private
        || (a == 192 && b == 0 && (c == 0 || c == 2)) // protocol assignments, documentation
        || (a == 198 && (b == 18 || b == 19)) // benchmarks
        || (a == 198 && b == 51 && c == 100) // documentation
        || (a == 203 && b == 0 && c == 113) // documentation
        || a >= 224) // groups, reserved, broadcast
}

/// The IPv4 address in the last 32 bits of an IPv6 address.
fn tail_v4(s: &[u16; 8]) -> Ipv4Addr {
    Ipv4Addr::new((s[6] >> 8) as u8, s[6] as u8, (s[7] >> 8) as u8, s[7] as u8)
}

/// True for an IPv6 address of the public internet.
fn public_v6(v: Ipv6Addr) -> bool {
    let s = v.segments();
    if let Some(m) = v.to_ipv4_mapped() {
        return public_v4(m);
    }
    // NAT64: 64:ff9b::/96 carries an IPv4 address; the local 64:ff9b:1::/48 is no public one
    if (s[0], s[1]) == (0x64, 0xff9b) {
        return s[2..6] == [0, 0, 0, 0] && public_v4(tail_v4(&s));
    }
    // 6to4: 2002:AABB:CCDD::/48 carries the IPv4 address AA.BB.CC.DD
    if s[0] == 0x2002 {
        return public_v4(Ipv4Addr::new(
            (s[1] >> 8) as u8,
            s[1] as u8,
            (s[2] >> 8) as u8,
            s[2] as u8,
        ));
    }
    !(s[..6] == [0, 0, 0, 0, 0, 0] // ::, ::1 and the old IPv4-compatible addresses
        || (s[0] & 0xff00) == 0xff00 // groups
        || (s[0] & 0xffc0) == 0xfe80 // the link
        || (s[0] & 0xffc0) == 0xfec0 // the old site-local
        || (s[0] & 0xfe00) == 0xfc00 // unique local (Fly's 6PN is fdaa::/16)
        || (s[0], s[1]) == (0x2001, 0x0db8) // documentation
        || s[..4] == [0x100, 0, 0, 0]) // discard
}

/// True for an address of the public internet.
pub fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => public_v4(v),
        IpAddr::V6(v) => public_v6(v),
    }
}

/// The addresses of `netloc` (`host:port`) that a connection may use.
pub fn resolve(netloc: &str, local: bool) -> std::io::Result<Vec<SocketAddr>> {
    let all: Vec<SocketAddr> = netloc.to_socket_addrs()?.collect();
    if local {
        return Ok(all);
    }
    let ok: Vec<SocketAddr> = all.into_iter().filter(|a| public(a.ip())).collect();
    if ok.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            NOT_PUBLIC,
        ));
    }
    Ok(ok)
}

/// The host of an `http` or `https` address, in small letters.
pub fn host_of(url: &str) -> Result<String, String> {
    let u = url::Url::parse(url).map_err(|e| format!("{url:?} is no address: {e}"))?;
    if !matches!(u.scheme(), "http" | "https") {
        return Err(format!(
            "only an http or https address is read, not {}:",
            u.scheme()
        ));
    }
    if !u.username().is_empty() || u.password().is_some() {
        return Err("an address that is read holds no name or password".into());
    }
    u.host_str()
        .map(|h| {
            h.trim_start_matches('[')
                .trim_end_matches(']')
                .to_ascii_lowercase()
        })
        .filter(|h| !h.is_empty())
        .ok_or_else(|| format!("{url:?} has no host"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_public_address_is_reached() {
        for ip in [
            "127.0.0.1",
            "127.8.9.1",
            "0.0.0.0",
            "10.0.0.5",
            "172.16.0.1",
            "172.31.255.1",
            "192.168.1.1",
            "100.64.0.1",
            "100.127.0.1",
            "169.254.169.254",
            "224.0.0.1",
            "255.255.255.255",
            "::1",
            "::",
            "fe80::1",
            "fc00::1",
            "fd00::1",
            "fdaa::3",
            "ff02::1",
            "::ffff:127.0.0.1",
            "::ffff:10.1.2.3",
            "64:ff9b::a00:5",
            "64:ff9b::7f00:1",
            "64:ff9b:1::808:808",
            "2002:c0a8:101::1",
            "2001:db8::1",
        ] {
            assert!(!public(ip.parse().unwrap()), "{ip} is not public");
        }
        for ip in [
            "93.184.216.34",
            "8.8.8.8",
            "172.32.0.1",
            "100.128.0.1",
            "2606:4700::1",
            "::ffff:8.8.8.8",
            "64:ff9b::808:808",
            "2002:808:808::1",
        ] {
            assert!(public(ip.parse().unwrap()), "{ip} is public");
        }
        assert!(resolve("127.0.0.1:80", false)
            .unwrap_err()
            .to_string()
            .contains(NOT_PUBLIC));
        assert!(resolve("[::1]:80", false).is_err());
        assert!(
            resolve("127.0.0.1:80", true).is_ok(),
            "the person's switch lets it"
        );
    }

    #[test]
    fn an_address_is_http_or_https_with_no_name_or_password() {
        assert_eq!(
            host_of("https://API.example.com/q").unwrap(),
            "api.example.com"
        );
        assert!(host_of("file:///etc/passwd")
            .unwrap_err()
            .contains("http or https"));
        assert!(host_of("ftp://x.com/a")
            .unwrap_err()
            .contains("http or https"));
        assert!(host_of("https://me:pw@x.com/")
            .unwrap_err()
            .contains("no name or password"));
    }
}
