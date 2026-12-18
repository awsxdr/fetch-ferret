//! The cookie jar.
//!
//! One jar is kept per project and environment, in memory only. It's used for HTTP requests
//! and server-sent events through reqwest's cookie support, and by hand for WebSocket handshakes.

use std::sync::Mutex;

use reqwest::{Url, header::HeaderValue};
use serde::Serialize;
use ts_rs::TS;

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "camelCase")]
pub struct CookieInfo {
    pub domain: String,
    pub path: String,
    pub name: String,
    pub value: String,
    pub secure: bool,
    pub http_only: bool,
    /// Sent only to exactly this host, not its subdomains.
    pub host_only: bool,
    /// Milliseconds since 1970, or null for a cookie that lasts until the app closes.
    #[ts(type = "number | null")]
    pub expires: Option<i64>,
}

#[derive(Default)]
pub struct CookieJar {
    store: Mutex<cookie_store::CookieStore>,
}

impl CookieJar {
    pub fn new() -> Self {
        Self::default()
    }

    /// Stores the `Set-Cookie` headers of a response from `url`.
    pub fn store(&self, url: &Url, set_cookie: impl IntoIterator<Item = impl AsRef<str>>) {
        let parsed = set_cookie
            .into_iter()
            .filter_map(|c| cookie_store::RawCookie::parse(c.as_ref().to_string()).ok());
        self.store
            .lock()
            .unwrap()
            .store_response_cookies(parsed, url);
    }

    /// The `Cookie` header a request to `url` would carry, if any.
    pub fn header_for(&self, url: &Url) -> Option<String> {
        let store = self.store.lock().unwrap();
        let pairs: Vec<String> = store
            .get_request_values(url)
            .map(|(name, value)| format!("{name}={value}"))
            .collect();
        (!pairs.is_empty()).then(|| pairs.join("; "))
    }

    pub fn list(&self) -> Vec<CookieInfo> {
        let store = self.store.lock().unwrap();
        let mut found: Vec<CookieInfo> = store
            .iter_unexpired()
            .map(|c| CookieInfo {
                // The jar's own fields. The `Domain` and `Path` attributes the server sent are
                // often missing, and then the jar works them out from the request.
                domain: c.domain.as_cow().unwrap_or_default().to_string(),
                path: c.path.as_ref().to_string(),
                name: c.name().to_string(),
                value: c.value().to_string(),
                secure: c.secure().unwrap_or(false),
                http_only: c.http_only().unwrap_or(false),
                host_only: matches!(c.domain, cookie_store::CookieDomain::HostOnly(_)),
                expires: match c.expires {
                    cookie_store::CookieExpiration::AtUtc(t) => Some(t.unix_timestamp() * 1000),
                    cookie_store::CookieExpiration::SessionEnd => None,
                },
            })
            .collect();
        found.sort_by(|a, b| (&a.domain, &a.path, &a.name).cmp(&(&b.domain, &b.path, &b.name)));
        found
    }

    /// Adds a cookie as if the server at `url` had set it. It lasts until the app closes.
    pub fn add(
        &self,
        url: &str,
        name: &str,
        value: &str,
        path: &str,
        secure: bool,
        http_only: bool,
    ) -> Result<(), String> {
        let url = Url::parse(url.trim())
            .map_err(|_| "the cookie needs a site, such as https://api.example.com".to_string())?;
        if url.host_str().is_none() || !matches!(url.scheme(), "http" | "https") {
            return Err("the cookie's site must be an http:// or https:// address".into());
        }
        let name = name.trim();
        let plain = |s: &str| !s.chars().any(|c| c.is_control() || c == ';');
        if name.is_empty() || name.contains('=') || !plain(name) {
            return Err(
                "a cookie name can't be empty or contain =, ; or control characters".into(),
            );
        }
        if !plain(value) {
            return Err("a cookie value can't contain ; or control characters".into());
        }
        let path = if path.trim().is_empty() {
            "/"
        } else {
            path.trim()
        };
        if !path.starts_with('/') || !plain(path) {
            return Err("a cookie path starts with / and can't contain ;".into());
        }
        let mut cookie = format!("{name}={value}; Path={path}");
        if secure {
            cookie.push_str("; Secure");
        }
        if http_only {
            cookie.push_str("; HttpOnly");
        }
        if secure && url.scheme() != "https" {
            return Err("a Secure cookie needs an https:// site".into());
        }
        self.store(&url, [cookie]);
        if !self.list().iter().any(|c| c.name == name && c.path == path) {
            return Err("the cookie wasn't accepted".into());
        }
        Ok(())
    }

    pub fn remove(&self, domain: &str, path: &str, name: &str) {
        self.store.lock().unwrap().remove(domain, path, name);
    }

    pub fn clear(&self) {
        self.store.lock().unwrap().clear();
    }
}

impl reqwest::cookie::CookieStore for CookieJar {
    fn set_cookies(&self, headers: &mut dyn Iterator<Item = &HeaderValue>, url: &Url) {
        let values: Vec<String> = headers
            .filter_map(|v| std::str::from_utf8(v.as_bytes()).ok().map(String::from))
            .collect();
        self.store(url, values);
    }

    fn cookies(&self, url: &Url) -> Option<HeaderValue> {
        HeaderValue::from_str(&self.header_for(url)?).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn a_cookie_is_sent_back_to_the_site_that_set_it() {
        let jar = CookieJar::new();
        jar.store(&url("http://api.test/login"), ["session=abc; Path=/"]);
        assert_eq!(
            jar.header_for(&url("http://api.test/orders")).as_deref(),
            Some("session=abc")
        );
        assert_eq!(jar.header_for(&url("http://other.test/")), None);
    }

    #[test]
    fn several_cookies_go_in_one_header() {
        let jar = CookieJar::new();
        jar.store(&url("http://api.test/"), ["a=1", "b=2"]);
        let header = jar.header_for(&url("http://api.test/")).unwrap();
        assert!(header == "a=1; b=2" || header == "b=2; a=1", "{header}");
    }

    #[test]
    fn paths_and_the_secure_flag_are_respected() {
        let jar = CookieJar::new();
        jar.store(
            &url("https://api.test/"),
            ["only=here; Path=/admin; Secure"],
        );
        assert!(jar.header_for(&url("https://api.test/admin/x")).is_some());
        assert!(jar.header_for(&url("https://api.test/other")).is_none());
        assert!(jar.header_for(&url("http://api.test/admin/x")).is_none());
    }

    #[test]
    fn a_domain_cookie_reaches_subdomains_and_a_host_cookie_does_not() {
        let jar = CookieJar::new();
        jar.store(
            &url("http://api.example.test/"),
            ["wide=1; Domain=example.test", "narrow=2"],
        );
        let sub = jar.header_for(&url("http://other.example.test/")).unwrap();
        assert_eq!(sub, "wide=1");
        let same = jar.header_for(&url("http://api.example.test/")).unwrap();
        assert!(same.contains("wide=1") && same.contains("narrow=2"));
    }

    #[test]
    fn an_expired_cookie_is_removed_and_one_set_again_replaces_it() {
        let jar = CookieJar::new();
        jar.store(&url("http://api.test/"), ["s=1"]);
        jar.store(&url("http://api.test/"), ["s=2"]);
        assert_eq!(
            jar.header_for(&url("http://api.test/")).as_deref(),
            Some("s=2")
        );
        jar.store(&url("http://api.test/"), ["s=; Max-Age=0"]);
        assert_eq!(jar.header_for(&url("http://api.test/")), None);
    }

    #[test]
    fn cookies_can_be_listed_removed_and_cleared() {
        let jar = CookieJar::new();
        jar.store(
            &url("http://api.test/"),
            ["a=1; HttpOnly", "b=2; Max-Age=3600", "c=3; Domain=api.test"],
        );
        let list = jar.list();
        assert_eq!(list.len(), 3);
        let a = list.iter().find(|c| c.name == "a").unwrap();
        assert!(a.http_only && a.host_only && a.expires.is_none() && a.path == "/");
        assert_eq!(a.domain, "api.test");
        assert!(
            list.iter()
                .find(|c| c.name == "b")
                .unwrap()
                .expires
                .is_some()
        );
        assert!(!list.iter().find(|c| c.name == "c").unwrap().host_only);
        jar.remove("api.test", "/", "a");
        assert_eq!(jar.list().len(), 2);
        jar.clear();
        assert!(jar.list().is_empty());
    }

    #[test]
    fn malformed_cookies_are_ignored() {
        let jar = CookieJar::new();
        jar.store(&url("http://api.test/"), ["", "=", "ok=1"]);
        assert_eq!(
            jar.header_for(&url("http://api.test/")).as_deref(),
            Some("ok=1")
        );
    }

    #[test]
    fn a_cookie_from_an_ip_address_can_be_removed_using_what_the_list_says() {
        let jar = CookieJar::new();
        jar.store(
            &url("http://127.0.0.1:8080/login"),
            ["sid=1; Path=/", "theme=dark; Path=/; Max-Age=3600"],
        );
        let list = jar.list();
        assert_eq!(list.len(), 2);
        let theme = list.iter().find(|c| c.name == "theme").unwrap();
        jar.remove(&theme.domain, &theme.path, &theme.name);
        let after: Vec<_> = jar.list().into_iter().map(|c| c.name).collect();
        assert_eq!(after, ["sid"], "listed domain was {:?}", theme.domain);
        assert_eq!(theme.domain, "127.0.0.1");
    }

    #[test]
    fn a_cookie_with_no_path_gets_the_default_from_the_request() {
        let jar = CookieJar::new();
        jar.store(&url("http://api.test/orders/list"), ["x=1"]);
        let c = &jar.list()[0];
        assert_eq!(
            (c.domain.as_str(), c.path.as_str()),
            ("api.test", "/orders")
        );
        jar.remove(&c.domain, &c.path, &c.name);
        assert!(jar.list().is_empty());
    }

    #[test]
    fn a_cookie_can_be_added_by_hand_and_is_then_sent() {
        let jar = CookieJar::new();
        jar.add("https://api.test/", "token", "xyz", "", true, true)
            .unwrap();
        assert_eq!(
            jar.header_for(&url("https://api.test/anything")).as_deref(),
            Some("token=xyz")
        );
        let c = &jar.list()[0];
        assert_eq!((c.domain.as_str(), c.path.as_str()), ("api.test", "/"));
        assert!(c.secure && c.http_only && c.host_only);
        assert_eq!(jar.header_for(&url("http://api.test/")), None);
    }

    #[test]
    fn bad_cookies_are_refused_with_a_reason() {
        let jar = CookieJar::new();
        let err = |r: Result<(), String>| r.unwrap_err();
        assert!(err(jar.add("nonsense", "a", "1", "/", false, false)).contains("site"));
        assert!(err(jar.add("ftp://x.test", "a", "1", "/", false, false)).contains("http"));
        assert!(err(jar.add("http://x.test", "", "1", "/", false, false)).contains("name"));
        assert!(err(jar.add("http://x.test", "a=b", "1", "/", false, false)).contains("name"));
        assert!(err(jar.add("http://x.test", "a", "1;2", "/", false, false)).contains("value"));
        assert!(err(jar.add("http://x.test", "a", "1", "x", false, false)).contains("path"));
        assert!(err(jar.add("http://x.test", "a", "1", "/", true, false)).contains("https"));
        assert!(jar.list().is_empty());
    }

    #[test]
    fn adding_a_cookie_again_replaces_it() {
        let jar = CookieJar::new();
        jar.add("http://x.test", "a", "1", "/", false, false)
            .unwrap();
        jar.add("http://x.test", "a", "2", "/", false, false)
            .unwrap();
        let list = jar.list();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].value, "2");
    }
}
