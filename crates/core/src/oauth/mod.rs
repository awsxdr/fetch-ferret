//! OAuth 2: client credentials, and authorization code with PKCE.
//!
//! A request whose auth type is OAuth 2 gets an access token before it is sent, and sends it as
//! a bearer token. Tokens, including refresh tokens, are secrets: they're kept in memory for the
//! project and environment, and are never written to disk or shown. Sign-in for the
//! authorization code grant opens the system browser and waits for it to be sent back to a
//! loopback address on this machine.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use base64::{
    Engine,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
};
use reqwest::{Url, header};
use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};
use ts_rs::TS;

use crate::{http::describe, model::Auth, network::Network, script::Cancel};

/// How long to wait for someone to finish signing in.
const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// A token this close to running out is replaced before it's used.
const EXPIRY_MARGIN: Duration = Duration::from_secs(30);
/// The redirect port when none is set. Providers need the redirect address registered, so it
/// has to be the same each time.
pub const DEFAULT_PORT: u16 = 8765;
const MAX_TOKEN_RESPONSE: usize = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Grant {
    ClientCredentials,
    AuthorizationCode,
}

impl Grant {
    fn name(self) -> &'static str {
        match self {
            Grant::ClientCredentials => "clientCredentials",
            Grant::AuthorizationCode => "authorizationCode",
        }
    }
}

/// What an `oauth2` auth block says, once its variables have been filled in.
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub grant: Grant,
    pub token_url: String,
    pub auth_url: String,
    pub client_id: String,
    pub client_secret: String,
    pub scope: String,
    pub audience: String,
    /// The port the browser is sent back to. 0 picks a free one.
    pub port: u16,
    /// Send the client's credentials in the form body, instead of in a Basic header.
    pub credentials_in_body: bool,
}

impl Config {
    pub fn from_auth(auth: &Auth) -> Result<Self, String> {
        let grant = match auth.get("grant") {
            "" | "clientCredentials" => Grant::ClientCredentials,
            "authorizationCode" => Grant::AuthorizationCode,
            other => {
                return Err(format!(
                    "OAuth 2 grant `{other}` isn't supported. Use clientCredentials or authorizationCode"
                ));
            }
        };
        let need = |key: &str, what: &str| -> Result<String, String> {
            let value = auth.get(key).trim();
            if value.is_empty() {
                Err(format!("OAuth 2 needs {what}"))
            } else {
                Ok(value.to_string())
            }
        };
        let http_url = |value: &str, what: &str| -> Result<(), String> {
            match Url::parse(value) {
                Ok(u) if matches!(u.scheme(), "http" | "https") && u.host_str().is_some() => Ok(()),
                _ => Err(format!(
                    "OAuth 2: the {what} must be an http:// or https:// address"
                )),
            }
        };
        let token_url = need("tokenUrl", "a token URL")?;
        http_url(&token_url, "token URL")?;
        let client_id = need("clientId", "a client ID")?;
        let auth_url = if grant == Grant::AuthorizationCode {
            let url = need("authUrl", "an authorization URL for the browser sign-in")?;
            http_url(&url, "authorization URL")?;
            url
        } else {
            String::new()
        };
        let port = match auth.get("redirectPort").trim() {
            "" => DEFAULT_PORT,
            text => text
                .parse::<u16>()
                .map_err(|_| format!("OAuth 2: `{text}` isn't a valid redirect port"))?,
        };
        let credentials_in_body = match auth.get("clientAuth") {
            "" | "basic" => false,
            "body" => true,
            other => {
                return Err(format!(
                    "OAuth 2: client authentication `{other}` isn't supported. Use basic or body"
                ));
            }
        };
        Ok(Self {
            grant,
            token_url,
            auth_url,
            client_id,
            client_secret: auth.get("clientSecret").to_string(),
            scope: auth.get("scope").trim().to_string(),
            audience: auth.get("audience").trim().to_string(),
            port,
            credentials_in_body,
        })
    }

    /// What identifies a token: another scope or client needs another token. The secret isn't
    /// part of it, so nothing sensitive is used as a key.
    fn key(&self) -> String {
        format!(
            "{}\n{}\n{}\n{}\n{}",
            self.grant.name(),
            self.token_url,
            self.client_id,
            self.scope,
            self.audience
        )
    }

    fn redirect_uri(&self, port: u16) -> String {
        format!("http://127.0.0.1:{port}/callback")
    }
}

#[derive(Clone)]
pub struct Token {
    access: String,
    refresh: Option<String>,
    /// Milliseconds since 1970. None if the server didn't say.
    expires_at: Option<u64>,
    scope: Option<String>,
}

impl std::fmt::Debug for Token {
    // Tokens are secrets, so they stay out of logs and test failures.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Token")
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

impl Token {
    pub fn access(&self) -> &str {
        &self.access
    }

    fn usable(&self) -> bool {
        self.expires_at
            .is_none_or(|t| t > now_ms() + EXPIRY_MARGIN.as_millis() as u64)
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// The tokens for one project and environment. Memory only.
#[derive(Default)]
pub struct TokenCache {
    tokens: Mutex<HashMap<String, Token>>,
    /// Held while a token is fetched, so that requests sent together share one sign-in.
    gate: tokio::sync::Mutex<()>,
}

/// Opens an address in the user's browser.
pub type Browser = Arc<dyn Fn(&str) -> Result<(), String> + Send + Sync>;

/// Whether there's a token, for showing in the app. Never the token itself.
#[derive(Debug, Clone, Serialize, TS)]
#[ts(export, export_to = "../../../src/lib/bindings/")]
#[serde(rename_all = "camelCase")]
pub struct OAuthStatus {
    pub grant: String,
    pub signed_in: bool,
    /// Milliseconds since 1970, if the server said when the token runs out.
    #[ts(type = "number | null")]
    pub expires_at: Option<u64>,
    /// An expired token can be replaced without signing in again.
    pub can_refresh: bool,
    pub scope: Option<String>,
}

/// What a token request needs to know about how it's being made.
pub struct Env<'a> {
    pub network: &'a Network,
    pub verify_tls: bool,
    pub cancel: &'a Cancel,
}

pub fn status(config: &Config, network: &Network) -> OAuthStatus {
    let tokens = network.tokens.tokens.lock().unwrap();
    let token = tokens.get(&config.key());
    OAuthStatus {
        grant: config.grant.name().into(),
        signed_in: token.is_some_and(Token::usable),
        expires_at: token.and_then(|t| t.expires_at),
        can_refresh: token.is_some_and(|t| t.refresh.is_some()),
        scope: token.and_then(|t| t.scope.clone()),
    }
}

pub fn sign_out(config: &Config, network: &Network) {
    network.tokens.tokens.lock().unwrap().remove(&config.key());
}

/// Gets a new token whether or not there is one, as the Sign in button does.
pub async fn sign_in(config: &Config, env: &Env<'_>) -> Result<OAuthStatus, String> {
    sign_out(config, env.network);
    access_token(config, env).await?;
    Ok(status(config, env.network))
}

/// A token that's good to use now. Uses the one held if it's still valid, then tries to
/// refresh, and otherwise gets a new one, which for the authorization code grant means
/// opening the browser.
pub async fn access_token(config: &Config, env: &Env<'_>) -> Result<Token, String> {
    let cache = &env.network.tokens;
    let _turn = tokio::select! {
        guard = cache.gate.lock() => guard,
        _ = env.cancel.cancelled() => return Err("cancelled".into()),
    };
    let key = config.key();
    let held = cache.tokens.lock().unwrap().get(&key).cloned();
    if let Some(token) = &held {
        if token.usable() {
            return Ok(token.clone());
        }
        if let Some(refresh) = &token.refresh {
            let form = vec![
                ("grant_type", "refresh_token".to_string()),
                ("refresh_token", refresh.clone()),
            ];
            // A refresh that's refused isn't an error: the old token is dropped and a new one
            // is asked for.
            if let Ok(mut fresh) = request_token(config, env, form).await {
                fresh.refresh = fresh.refresh.or_else(|| token.refresh.clone());
                cache.tokens.lock().unwrap().insert(key, fresh.clone());
                return Ok(fresh);
            }
        }
        cache.tokens.lock().unwrap().remove(&key);
    }
    let token = match config.grant {
        Grant::ClientCredentials => {
            request_token(
                config,
                env,
                vec![("grant_type", "client_credentials".to_string())],
            )
            .await?
        }
        Grant::AuthorizationCode => authorization_code(config, env).await?,
    };
    cache.tokens.lock().unwrap().insert(key, token.clone());
    Ok(token)
}

/// Asks the token endpoint for a token. `form` has the grant-specific fields.
async fn request_token(
    config: &Config,
    env: &Env<'_>,
    mut form: Vec<(&'static str, String)>,
) -> Result<Token, String> {
    // Scope and audience belong to a refresh too, though servers may ignore them.
    if !config.scope.is_empty() {
        form.push(("scope", config.scope.clone()));
    }
    if !config.audience.is_empty() {
        form.push(("audience", config.audience.clone()));
    }
    let use_header = !config.credentials_in_body && !config.client_secret.is_empty();
    if !use_header {
        form.push(("client_id", config.client_id.clone()));
        if !config.client_secret.is_empty() {
            form.push(("client_secret", config.client_secret.clone()));
        }
    }
    let mut body = Url::parse("http://form").expect("static URL");
    body.query_pairs_mut()
        .extend_pairs(form.iter().map(|(k, v)| (*k, v.as_str())));
    let body = body.query().unwrap_or_default().to_string();

    let url = Url::parse(&config.token_url).map_err(|e| format!("bad token URL: {e}"))?;
    let client = env
        .network
        .configure(
            reqwest::Client::builder()
                .user_agent(concat!("FetchFerret/", env!("CARGO_PKG_VERSION")))
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(30))
                .tls_danger_accept_invalid_certs(!env.verify_tls),
            url.host_str().unwrap_or_default(),
            false,
        )?
        .build()
        .map_err(describe)?;
    let mut request = client
        .post(url)
        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
        .header(header::ACCEPT, "application/json")
        .body(body);
    if use_header {
        // RFC 6749 asks for the id and secret to be form-encoded before they're joined.
        let encode = |s: &str| {
            Url::parse_with_params("http://x", [("", s)]).map_or_else(
                |_| s.to_string(),
                |u| {
                    u.query()
                        .unwrap_or_default()
                        .trim_start_matches('=')
                        .to_string()
                },
            )
        };
        let pair = format!(
            "{}:{}",
            encode(&config.client_id),
            encode(&config.client_secret)
        );
        request = request.header(
            header::AUTHORIZATION,
            format!("Basic {}", STANDARD.encode(pair)),
        );
    }

    let sent = async {
        let mut response = request.send().await.map_err(describe)?;
        let status = response.status();
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(describe)? {
            bytes.extend_from_slice(&chunk);
            if bytes.len() > MAX_TOKEN_RESPONSE {
                return Err("the token server's reply is too large".to_string());
            }
        }
        Ok((status, bytes))
    };
    let (status, bytes) = tokio::select! {
        r = sent => r.map_err(|e| format!("couldn't get an OAuth 2 token: {e}"))?,
        _ = env.cancel.cancelled() => return Err("cancelled".into()),
    };
    parse_token_reply(status.as_u16(), &bytes)
}

fn parse_token_reply(status: u16, bytes: &[u8]) -> Result<Token, String> {
    let json: serde_json::Value = serde_json::from_slice(bytes).unwrap_or_default();
    let text = |key: &str| json.get(key).and_then(|v| v.as_str()).map(str::to_string);
    if let Some(error) = text("error").or_else(|| (status >= 400).then(|| format!("HTTP {status}")))
    {
        let mut message = format!("the token server refused the request: {error}");
        if let Some(why) = text("error_description") {
            message += &format!(" ({})", why.chars().take(300).collect::<String>());
        }
        return Err(message);
    }
    let Some(access) = text("access_token").filter(|t| !t.is_empty()) else {
        return Err("the token server's reply has no access_token".into());
    };
    if let Some(kind) = text("token_type")
        && !kind.eq_ignore_ascii_case("bearer")
    {
        return Err(format!(
            "the token server returned a `{kind}` token, and only Bearer tokens are supported"
        ));
    }
    // Some servers send the lifetime as text.
    let lifetime = json.get("expires_in").and_then(|v| {
        v.as_f64()
            .or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
    });
    Ok(Token {
        access,
        refresh: text("refresh_token").filter(|t| !t.is_empty()),
        expires_at: lifetime
            .filter(|s| *s > 0.0)
            .map(|s| now_ms() + (s * 1000.0) as u64),
        scope: text("scope"),
    })
}

// Authorization code with PKCE.

fn random_text() -> String {
    // Two random UUIDs are 244 random bits, and hex digits are allowed in a verifier.
    format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}

fn challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

async fn authorization_code(config: &Config, env: &Env<'_>) -> Result<Token, String> {
    let open = env
        .network
        .browser
        .clone()
        .ok_or("this build can't open a web browser for signing in")?;
    let listener = TcpListener::bind(("127.0.0.1", config.port))
        .await
        .map_err(|e| {
            format!(
                "couldn't listen on port {} for the sign-in to come back to: {e}. \
                 Another program may be using it. The port can be changed in the auth settings",
                config.port
            )
        })?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    let redirect = config.redirect_uri(port);
    let (verifier, state) = (random_text(), random_text());

    let mut url =
        Url::parse(&config.auth_url).map_err(|e| format!("bad authorization URL: {e}"))?;
    {
        let mut query = url.query_pairs_mut();
        query
            .append_pair("response_type", "code")
            .append_pair("client_id", &config.client_id)
            .append_pair("redirect_uri", &redirect)
            .append_pair("state", &state)
            .append_pair("code_challenge", &challenge(&verifier))
            .append_pair("code_challenge_method", "S256");
        if !config.scope.is_empty() {
            query.append_pair("scope", &config.scope);
        }
        if !config.audience.is_empty() {
            query.append_pair("audience", &config.audience);
        }
    }
    open(url.as_str()).map_err(|e| format!("couldn't open the browser: {e}"))?;

    let code = wait_for_code(listener, &state, env.cancel).await?;
    request_token(
        config,
        env,
        vec![
            ("grant_type", "authorization_code".to_string()),
            ("code", code),
            ("redirect_uri", redirect),
            ("code_verifier", verifier),
        ],
    )
    .await
}

enum Callback {
    Code(String),
    Refused(String),
}

/// Waits for the browser to be sent back with a code. Anything else that comes to the port, such
/// as a request without the right state, is turned away and waited past.
async fn wait_for_code(
    listener: TcpListener,
    state: &str,
    cancel: &Cancel,
) -> Result<String, String> {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let accept = {
        let state = state.to_string();
        async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    return;
                };
                let (tx, state) = (tx.clone(), state.clone());
                // Browsers open connections they never use, so each is handled on its own.
                tokio::spawn(async move {
                    let reply = async {
                        let mut head = Vec::new();
                        let mut buf = [0u8; 2048];
                        while !head.windows(4).any(|w| w == b"\r\n\r\n") && head.len() < 16 * 1024 {
                            let n = stream.read(&mut buf).await.ok()?;
                            if n == 0 {
                                return None;
                            }
                            head.extend_from_slice(&buf[..n]);
                        }
                        Some(String::from_utf8_lossy(&head).into_owned())
                    };
                    let Ok(Some(head)) = tokio::time::timeout(Duration::from_secs(10), reply).await
                    else {
                        return;
                    };
                    let line = head.lines().next().unwrap_or_default();
                    let mut parts = line.split_whitespace();
                    let (method, target) = (parts.next(), parts.next().unwrap_or_default());
                    let parsed = Url::parse(&format!("http://127.0.0.1{target}")).ok();
                    let (status, page) = match parsed.as_ref().filter(|u| u.path() == "/callback") {
                        Some(u) if method == Some("GET") => {
                            let get = |k: &str| {
                                u.query_pairs()
                                    .find(|(name, _)| name == k)
                                    .map(|(_, v)| v.into_owned())
                            };
                            if get("state").as_deref() != Some(state.as_str()) {
                                (
                                    "400 Bad Request",
                                    "This sign-in link isn't one this app is waiting for.",
                                )
                            } else if let Some(error) = get("error") {
                                let why = get("error_description")
                                    .map(|d| format!(": {d}"))
                                    .unwrap_or_default();
                                let _ = tx.send(Callback::Refused(format!("{error}{why}")));
                                (
                                    "200 OK",
                                    "Sign-in was not completed. You can close this tab and go back to FetchFerret.",
                                )
                            } else if let Some(code) = get("code") {
                                let _ = tx.send(Callback::Code(code));
                                (
                                    "200 OK",
                                    "You're signed in. You can close this tab and go back to FetchFerret.",
                                )
                            } else {
                                ("400 Bad Request", "The sign-in reply had no code.")
                            }
                        }
                        _ => ("404 Not Found", "Not found."),
                    };
                    let body = format!(
                        "<!doctype html><meta charset=utf-8><title>FetchFerret</title>\
                         <body style=\"font-family:sans-serif;margin:3em\"><p>{page}</p></body>"
                    );
                    let response = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\n\
                         Content-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(response.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        }
    };
    let accept = tokio::spawn(accept);
    let outcome = tokio::select! {
        got = rx.recv() => got,
        _ = tokio::time::sleep(SIGN_IN_TIMEOUT) => {
            accept.abort();
            return Err("timed out waiting for the sign-in to finish in the browser".into());
        }
        _ = cancel.cancelled() => {
            accept.abort();
            return Err("cancelled".into());
        }
    };
    accept.abort();
    match outcome {
        Some(Callback::Code(code)) => Ok(code),
        Some(Callback::Refused(why)) => Err(format!("the sign-in was refused: {why}")),
        None => Err("the sign-in listener stopped".into()),
    }
}

#[cfg(test)]
mod tests;
