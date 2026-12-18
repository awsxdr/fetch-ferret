//! How requests reach the network: proxy, certificates and cookies.
//!
//! [`NetworkSettings`] is what's saved, per machine, in the app's settings. [`Network`] adds the
//! things that only live while the app runs: the proxy password, which is a secret and so is
//! never saved, and the cookie jar.

#[cfg(test)]
mod tests;

use std::{path::Path, sync::Arc};

use reqwest::{Certificate, ClientBuilder, Identity, NoProxy, Proxy};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::cookies::CookieJar;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "lowercase")]
pub enum ProxyMode {
    /// Whatever the system says: the usual proxy environment variables, and on Windows the
    /// system settings.
    #[default]
    System,
    None,
    Custom,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "camelCase", default)]
pub struct ProxySettings {
    pub mode: ProxyMode,
    /// For a custom proxy, such as `http://proxy.corp:8080`.
    pub url: String,
    pub username: String,
    /// Hosts that skip the proxy, separated by commas: `internal.corp,*.local,10.0.0.0/8`.
    /// Loopback addresses always skip it.
    pub no_proxy: String,
}

/// A client certificate for mutual TLS, used for requests to matching hosts.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "camelCase", default)]
pub struct ClientCert {
    /// A host such as `api.example.com`, or `*.example.com` for it and its subdomains.
    pub host: String,
    /// Path to a PEM file with the certificate, and the chain if there is one.
    pub cert: String,
    /// Path to a PEM file with the private key, which must not be encrypted.
    pub key: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "camelCase", default)]
pub struct NetworkSettings {
    pub proxy: ProxySettings,
    /// Extra certificate authorities to trust, as PEM or DER files, for every request.
    pub ca_files: Vec<String>,
    pub client_certs: Vec<ClientCert>,
}

/// Settings plus what only lives while the app is running.
#[derive(Default, Clone)]
pub struct Network {
    pub settings: NetworkSettings,
    /// The proxy's password. Typed each session, never saved.
    pub proxy_password: Option<String>,
    pub jar: Option<Arc<CookieJar>>,
    /// OAuth 2 tokens, which are secrets and so only live in memory.
    pub tokens: Arc<crate::oauth::TokenCache>,
    /// Opens an address in the browser, for signing in with OAuth 2.
    pub browser: Option<crate::oauth::Browser>,
}

/// Whether `host` matches a pattern: the same host, or `*.domain` for the domain and
/// everything under it.
pub fn host_matches(pattern: &str, host: &str) -> bool {
    let (pattern, host) = (pattern.trim().to_lowercase(), host.to_lowercase());
    match pattern.strip_prefix("*.") {
        Some(domain) => host == domain || host.ends_with(&format!(".{domain}")),
        None => pattern == host,
    }
}

fn read(path: &str, what: &str) -> Result<Vec<u8>, String> {
    if path.trim().is_empty() {
        return Err(format!("no {what} file is set"));
    }
    std::fs::read(Path::new(path.trim()))
        .map_err(|e| format!("couldn't read the {what} file {path}: {e}"))
}

fn is_pem(bytes: &[u8]) -> bool {
    bytes.windows(10).any(|w| w == b"-----BEGIN")
}

impl NetworkSettings {
    /// What's wrong with these settings, if anything: files that are missing or aren't
    /// certificates, an encrypted key, a custom proxy with no address. Meant for telling the
    /// user when they save, rather than when a request fails.
    pub fn problems(&self) -> Vec<String> {
        let mut found = vec![];
        let proxy = &self.proxy;
        if proxy.mode == ProxyMode::Custom {
            if proxy.url.trim().is_empty() {
                found.push("The proxy is set to custom, but has no address.".to_string());
            } else if let Err(e) = Proxy::all(proxy.url.trim()) {
                found.push(format!("`{}` isn't a valid proxy address: {e}", proxy.url));
            }
        }
        for path in &self.ca_files {
            let one = NetworkSettings {
                ca_files: vec![path.clone()],
                ..NetworkSettings::default()
            };
            if let Err(e) = one.authorities() {
                found.push(e);
            }
        }
        for cert in &self.client_certs {
            if cert.host.trim().is_empty() {
                found.push("A client certificate has no host.".into());
            }
            if let Err(e) = Self::identity_pem(cert).and_then(|pem| {
                Identity::from_pem(&pem)
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            }) {
                found.push(format!("Client certificate for {}: {e}", cert.host));
            }
        }
        found
    }

    pub fn client_cert_for(&self, host: &str) -> Option<&ClientCert> {
        self.client_certs
            .iter()
            .find(|c| host_matches(&c.host, host))
    }

    /// The certificate authorities, read from their files.
    fn authorities(&self) -> Result<Vec<Certificate>, String> {
        let mut out = vec![];
        for path in &self.ca_files {
            let bytes = read(path, "certificate authority")?;
            let certs = if is_pem(&bytes) {
                Certificate::from_pem_bundle(&bytes)
            } else {
                Certificate::from_der(&bytes).map(|c| vec![c])
            }
            .map_err(|e| format!("{path} isn't a certificate: {e}"))?;
            out.extend(certs);
        }
        Ok(out)
    }

    /// The certificate and key of a client certificate, as one PEM.
    fn identity_pem(cert: &ClientCert) -> Result<Vec<u8>, String> {
        let mut pem = read(&cert.cert, "client certificate")?;
        let key = read(&cert.key, "client certificate key")?;
        if String::from_utf8_lossy(&key).contains("ENCRYPTED") {
            return Err(format!(
                "the private key {} is encrypted, which isn't supported. Decrypt it first, \
                 for example: openssl pkey -in {} -out plain-key.pem",
                cert.key, cert.key
            ));
        }
        pem.extend_from_slice(b"\n");
        pem.extend_from_slice(&key);
        Ok(pem)
    }
}

impl Network {
    /// Applies the proxy, certificates and cookies to a client being built for a request to
    /// `host`. `cookies` is false if the request turned them off.
    pub fn configure(
        &self,
        mut client: ClientBuilder,
        host: &str,
        cookies: bool,
    ) -> Result<ClientBuilder, String> {
        let proxy = &self.settings.proxy;
        client = match proxy.mode {
            ProxyMode::System => client,
            ProxyMode::None => client.no_proxy(),
            ProxyMode::Custom => {
                if proxy.url.trim().is_empty() {
                    return Err("the proxy is set to custom, but has no URL".into());
                }
                let mut p = Proxy::all(proxy.url.trim())
                    .map_err(|e| format!("`{}` isn't a valid proxy URL: {e}", proxy.url))?;
                if !proxy.username.is_empty() {
                    p = p.basic_auth(
                        &proxy.username,
                        self.proxy_password.as_deref().unwrap_or(""),
                    );
                }
                let bypass = format!("localhost,127.0.0.1,::1,{}", proxy.no_proxy);
                client.proxy(p.no_proxy(NoProxy::from_string(&bypass)))
            }
        };
        for authority in self.settings.authorities()? {
            client = client.add_root_certificate(authority);
        }
        if let Some(cert) = self.settings.client_cert_for(host) {
            let identity = Identity::from_pem(&NetworkSettings::identity_pem(cert)?)
                .map_err(|e| format!("couldn't use the client certificate for {host}: {e}"))?;
            client = client.identity(identity);
        }
        if let (true, Some(jar)) = (cookies, &self.jar) {
            client = client.cookie_provider(jar.clone());
        }
        Ok(client)
    }

    /// Whether a custom proxy is set, which WebSockets can't use.
    pub fn has_custom_proxy(&self) -> bool {
        self.settings.proxy.mode == ProxyMode::Custom
    }

    /// TLS settings for a WebSocket to `host`, which isn't connected through reqwest.
    /// `None` means the defaults will do.
    pub fn websocket_tls(
        &self,
        host: &str,
        verify: bool,
    ) -> Result<Option<Arc<rustls::ClientConfig>>, String> {
        use rustls::pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};

        let client = self.settings.client_cert_for(host);
        if verify && self.settings.ca_files.is_empty() && client.is_none() {
            return Ok(None);
        }
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let builder = rustls::ClientConfig::builder_with_provider(provider.clone())
            .with_safe_default_protocol_versions()
            .map_err(|e| e.to_string())?;

        let builder = if verify {
            let mut roots = rustls::RootCertStore::empty();
            roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
            for path in &self.settings.ca_files {
                let bytes = read(path, "certificate authority")?;
                let certs: Vec<CertificateDer<'static>> = if is_pem(&bytes) {
                    CertificateDer::pem_slice_iter(&bytes)
                        .collect::<Result<_, _>>()
                        .map_err(|e| format!("{path} isn't a certificate: {e}"))?
                } else {
                    vec![CertificateDer::from(bytes)]
                };
                for cert in certs {
                    roots
                        .add(cert)
                        .map_err(|e| format!("{path} isn't a usable certificate: {e}"))?;
                }
            }
            builder.with_root_certificates(roots)
        } else {
            builder
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(AcceptAnything(provider)))
        };

        let config = match client {
            None => builder.with_no_client_auth(),
            Some(cert) => {
                let pem = NetworkSettings::identity_pem(cert)?;
                let chain: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(&pem)
                    .collect::<Result<_, _>>()
                    .map_err(|e| format!("{} isn't a certificate: {e}", cert.cert))?;
                let key = PrivateKeyDer::from_pem_slice(&pem)
                    .map_err(|e| format!("{} has no usable private key: {e}", cert.key))?;
                builder
                    .with_client_auth_cert(chain, key)
                    .map_err(|e| format!("couldn't use the client certificate: {e}"))?
            }
        };
        Ok(Some(Arc::new(config)))
    }
}

/// Accepts any certificate, for requests that turn TLS verification off.
#[derive(Debug)]
struct AcceptAnything(Arc<rustls::crypto::CryptoProvider>);

impl rustls::client::danger::ServerCertVerifier for AcceptAnything {
    fn verify_server_cert(
        &self,
        _: &rustls::pki_types::CertificateDer<'_>,
        _: &[rustls::pki_types::CertificateDer<'_>],
        _: &rustls::pki_types::ServerName<'_>,
        _: &[u8],
        _: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &rustls::pki_types::CertificateDer<'_>,
        _: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _: &[u8],
        _: &rustls::pki_types::CertificateDer<'_>,
        _: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

#[cfg(test)]
mod settings_tests {
    use super::*;

    #[test]
    fn hosts_match_exactly_or_by_wildcard() {
        assert!(host_matches("api.example.com", "API.example.com"));
        assert!(!host_matches("api.example.com", "other.example.com"));
        assert!(host_matches("*.example.com", "api.example.com"));
        assert!(host_matches("*.example.com", "a.b.example.com"));
        assert!(host_matches("*.example.com", "example.com"));
        assert!(!host_matches("*.example.com", "badexample.com"));
        assert!(!host_matches("", "example.com"));
    }

    #[test]
    fn the_first_matching_client_certificate_is_used() {
        let cert = |host: &str, name: &str| ClientCert {
            host: host.into(),
            cert: name.into(),
            key: String::new(),
        };
        let settings = NetworkSettings {
            client_certs: vec![
                cert("api.example.com", "specific"),
                cert("*.example.com", "wide"),
            ],
            ..NetworkSettings::default()
        };
        assert_eq!(
            settings.client_cert_for("api.example.com").unwrap().cert,
            "specific"
        );
        assert_eq!(
            settings.client_cert_for("www.example.com").unwrap().cert,
            "wide"
        );
        assert!(settings.client_cert_for("example.org").is_none());
    }

    #[test]
    fn settings_round_trip_and_tolerate_missing_fields() {
        let settings: NetworkSettings =
            serde_json::from_str(r#"{"proxy":{"mode":"custom","url":"http://p:1"}}"#).unwrap();
        assert_eq!(settings.proxy.mode, ProxyMode::Custom);
        assert!(settings.ca_files.is_empty());
        assert_eq!(NetworkSettings::default().proxy.mode, ProxyMode::System);
        let again: NetworkSettings =
            serde_json::from_str(&serde_json::to_string(&settings).unwrap()).unwrap();
        assert_eq!(again, settings);
    }

    #[test]
    fn problems_are_listed_for_the_user() {
        let ok = NetworkSettings::default();
        assert!(ok.problems().is_empty());
        let bad = NetworkSettings {
            proxy: ProxySettings {
                mode: ProxyMode::Custom,
                ..ProxySettings::default()
            },
            ca_files: vec!["/no/such/ca.pem".into()],
            client_certs: vec![ClientCert {
                host: String::new(),
                cert: "/no/cert.pem".into(),
                key: "/no/key.pem".into(),
            }],
        };
        let problems = bad.problems();
        assert!(
            problems.iter().any(|p| p.contains("no address")),
            "{problems:?}"
        );
        assert!(
            problems.iter().any(|p| p.contains("/no/such/ca.pem")),
            "{problems:?}"
        );
        assert!(
            problems.iter().any(|p| p.contains("has no host")),
            "{problems:?}"
        );
        assert!(
            problems.iter().any(|p| p.contains("/no/cert.pem")),
            "{problems:?}"
        );
    }

    #[test]
    fn a_missing_file_is_named() {
        let network = Network {
            settings: NetworkSettings {
                ca_files: vec!["/no/such/ca.pem".into()],
                ..NetworkSettings::default()
            },
            ..Network::default()
        };
        let e = network
            .configure(reqwest::Client::builder(), "x", true)
            .err()
            .unwrap();
        assert!(e.contains("/no/such/ca.pem"), "{e}");
    }

    #[test]
    fn a_custom_proxy_needs_a_url() {
        let network = Network {
            settings: NetworkSettings {
                proxy: ProxySettings {
                    mode: ProxyMode::Custom,
                    ..ProxySettings::default()
                },
                ..NetworkSettings::default()
            },
            ..Network::default()
        };
        assert!(
            network
                .configure(reqwest::Client::builder(), "x", true)
                .err()
                .unwrap()
                .contains("no URL")
        );
    }
}
