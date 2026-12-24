// SPDX-License-Identifier: AGPL-3.0-or-later
//! Names policy must never black-hole, whatever a list contains.

/// A name is protected when it equals an entry or is a subdomain of one.
const BUILT_IN: &[&str] = &[
    "localhost",
    "localhost.localdomain",
    // Licence, update and download servers of the product.
    "servalabs.com",
    // Windows Update, connectivity checks and Microsoft sign-in (domain, Entra and Microsoft accounts).
    "windowsupdate.com",
    "update.microsoft.com",
    "delivery.mp.microsoft.com",
    "msftconnecttest.com",
    "msftncsi.com",
    "login.microsoftonline.com",
    "login.microsoft.com",
    "login.live.com",
    "login.windows.net",
    "sts.windows.net",
    "enterpriseregistration.windows.net",
    "device.login.microsoftonline.com",
];

#[derive(Debug, Clone)]
pub struct Protected {
    entries: Vec<String>,
}

impl Protected {
    /// The built-in names plus the ones this PC adds: Fleet server, AD domain and search suffixes.
    pub fn new<I: IntoIterator<Item = String>>(extra: I) -> Self {
        let mut entries: Vec<String> = BUILT_IN.iter().map(|s| (*s).to_string()).collect();
        for e in extra {
            let e = e.trim().trim_matches('.').to_ascii_lowercase();
            if !e.is_empty() && !entries.contains(&e) {
                entries.push(e);
            }
        }
        Self { entries }
    }

    pub fn is_protected(&self, host: &str) -> bool {
        let host = host.trim_end_matches('.').to_ascii_lowercase();
        self.entries.iter().any(|p| host == *p || host.strip_suffix(p.as_str()).is_some_and(|rest| rest.ends_with('.')))
    }

    pub fn entries(&self) -> &[String] {
        &self.entries
    }
}

/// The host part of a URL or `host[:port]` text; `None` for an IP literal or text with no host.
pub fn host_of(text: &str) -> Option<String> {
    let t = text.trim();
    let t = t.split_once("://").map_or(t, |(_, rest)| rest);
    let t = t.split(['/', '?', '#']).next().unwrap_or("");
    let t = t.rsplit_once('@').map_or(t, |(_, host)| host);
    if t.starts_with('[') {
        return None;
    }
    let host = t.split(':').next().unwrap_or("").trim_matches('.').to_ascii_lowercase();
    let numeric = host.split('.').all(|l| !l.is_empty() && l.chars().all(|c| c.is_ascii_digit()));
    (!host.is_empty() && !numeric).then_some(host)
}

/// The explicit port of a URL or `host:port` text; the scheme's default port when there is none.
pub fn port_of(text: &str) -> Option<u16> {
    let t = text.trim();
    let (scheme, rest) = t.split_once("://").map_or(("", t), |(s, r)| (s, r));
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let authority = authority.rsplit_once('@').map_or(authority, |(_, a)| a);
    match authority.rsplit_once(':').filter(|_| !authority.ends_with(']')) {
        Some((_, port)) => port.parse().ok(),
        None => match scheme.to_ascii_lowercase().as_str() {
            "https" => Some(443),
            "http" => Some(80),
            _ => None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_port_of_a_url_is_explicit_or_the_scheme_default() {
        assert_eq!(port_of("https://fleet.corp.local:8787/api"), Some(8787));
        assert_eq!(port_of("https://fleet.corp.local"), Some(443));
        assert_eq!(port_of("http://u@h:81"), Some(81));
        assert_eq!(port_of("fleet.corp.local"), None);
        assert_eq!(port_of("https://[::1]"), Some(443));
    }

    #[test]
    fn exact_names_and_subdomains_are_protected_but_lookalikes_are_not() {
        let p = Protected::new(["Corp.Example.com.".to_string(), "fleet.lab.local".to_string()]);
        for host in ["localhost", "LOCALHOST", "dc1.corp.example.com", "corp.example.com", "licensing.servalabs.com", "download.windowsupdate.com", "login.live.com", "fleet.lab.local"] {
            assert!(p.is_protected(host), "{host}");
        }
        for host in ["evilcorp.example.com", "servalabs.com.evil.net", "facebook.com", "vortex.data.microsoft.com", "notlocalhost", "www.live.com"] {
            assert!(!p.is_protected(host), "{host}");
        }
    }

    #[test]
    fn the_host_of_a_url_or_server_text_is_found_and_ip_literals_are_not_names() {
        assert_eq!(host_of("https://Fleet.Corp.Local:8787/api").as_deref(), Some("fleet.corp.local"));
        assert_eq!(host_of("user@fleet.corp.local:8443").as_deref(), Some("fleet.corp.local"));
        assert_eq!(host_of("fleet").as_deref(), Some("fleet"));
        assert_eq!(host_of("https://10.0.0.5:8787"), None);
        assert_eq!(host_of("https://[::1]:8787"), None);
        assert_eq!(host_of("  "), None);
    }
}
