//! OpenAI's public-client flow for open-source apps. Only the issuer's HTTPS
//! endpoints see tokens. The browser callback carries a single-use code.
use std::net::Ipv4Addr;
use std::time::Duration;

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use jsonwebtoken::jwk::{JwkSet, KeyAlgorithm, PublicKeyUse};
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header};
use reqwest::{Client, StatusCode, Url};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tauri_plugin_opener::OpenerExt;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::db::now_millis;
use crate::error::{AppError, AppResult};

const ISSUER: &str = "https://auth.openai.com";
const DISCOVERY: &str = "https://auth.openai.com/.well-known/openid-configuration";
const JWKS: &str = "https://auth.openai.com/.well-known/jwks.json";
const AUTHORIZE: &str = "https://auth.openai.com/api/accounts/authorize";
const TOKEN: &str = "https://auth.openai.com/api/accounts/oauth/token";
const RESOURCE: &str = "https://api.openai.com/v1";
const DYNAMIC_CLIENT: &str = "dynamic_agent_client";
const SCOPES: &str =
    "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";

// No Debug or Serialize: the IPC layer only needs the account's public metadata.
pub(super) struct Grant {
    pub client_id: String,
    pub subject: String,
    pub email: Option<String>,
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_at_ms: i64,
    pub plan_enabled: bool,
}

fn login_error() -> AppError {
    AppError::new(
        "chatgpt_login",
        "The ChatGPT sign-in response could not be verified.",
    )
}

fn network_error() -> AppError {
    AppError::new(
        "network",
        "Could not reach the ChatGPT sign-in service. Please try again.",
    )
}

fn reconnect() -> AppError {
    AppError::new("chatgpt_reconnect", "Please sign in to ChatGPT again.")
}

fn client() -> AppResult<Client> {
    crate::http_client_builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        // A one-time code or rotating token must never be replayed automatically.
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(12))
        .build()
        .map_err(|_| network_error())
}

fn issued_client(id: &str) -> bool {
    !id.is_empty() && id != DYNAMIC_CLIENT && id.bytes().all(|b| b.is_ascii_graphic())
}

struct Attempt {
    host: String,
    redirect_uri: String,
    state: String,
    nonce: String,
    verifier: String,
}

struct Callback {
    code: String,
    client_id: String,
}

impl Attempt {
    fn new(port: u16) -> AppResult<Self> {
        let mut random = [0u8; 32];
        getrandom::getrandom(&mut random).map_err(|_| login_error())?;
        let host = format!("127.0.0.1:{port}");
        Ok(Self {
            redirect_uri: format!("http://{host}/auth/callback"),
            host,
            state: Uuid::new_v4().to_string(),
            nonce: Uuid::new_v4().to_string(),
            verifier: URL_SAFE_NO_PAD.encode(random),
        })
    }

    fn url(&self, host_id: &str, client_id: Option<&str>, request_consent: bool) -> AppResult<Url> {
        if host_id.trim().is_empty() || client_id.is_some_and(|id| !issued_client(id)) {
            return Err(login_error());
        }
        let mut url = Url::parse(AUTHORIZE).map_err(|_| login_error())?;
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(self.verifier.as_bytes()));
        url.query_pairs_mut().extend_pairs([
            ("client_id", client_id.unwrap_or(DYNAMIC_CLIENT)),
            ("ext_agent_host_id", host_id),
            ("response_type", "code"),
            ("redirect_uri", &self.redirect_uri),
            ("scope", SCOPES),
            ("resource", RESOURCE),
            ("state", &self.state),
            ("nonce", &self.nonce),
            ("code_challenge_method", "S256"),
            ("code_challenge", &challenge),
        ]);
        if client_id.is_none() {
            url.query_pairs_mut()
                .append_pair("agent_name_hint", "KnowStar");
        } else if request_consent {
            // Only after the user explicitly asks to enable a missing permission.
            url.query_pairs_mut().append_pair("prompt", "consent");
        }
        Ok(url)
    }

    // Ignore unrelated requests (including favicon fetches) until a callback
    // for this attempt arrives. Only a matching state may finish or cancel it.
    fn callback(&self, request: &str, registered: Option<&str>) -> Option<AppResult<Callback>> {
        let mut lines = request.split("\r\n");
        let mut first = lines.next()?.split(' ');
        let ("GET", target, "HTTP/1.1", None) =
            (first.next()?, first.next()?, first.next()?, first.next())
        else {
            return None;
        };
        let query = target.strip_prefix("/auth/callback?")?;
        let mut hosts = lines.filter_map(|line| {
            let (key, value) = line.split_once(':')?;
            key.eq_ignore_ascii_case("host").then_some(value.trim())
        });
        if hosts.next()? != self.host || hosts.next().is_some() || query.contains('#') {
            return None;
        }
        let url = Url::parse(&format!("{}?{query}", self.redirect_uri)).ok()?;
        let mut fields = std::collections::HashMap::new();
        for (name, value) in url.query_pairs() {
            if matches!(&*name, "state" | "code" | "client_id" | "error" | "iss")
                && fields.insert(name, value).is_some()
            {
                return None;
            }
        }
        if fields.get("state")?.as_ref() != self.state.as_str() {
            return None;
        }
        if fields.get("iss").is_some_and(|iss| iss.as_ref() != ISSUER) {
            return Some(Err(login_error()));
        }
        if let Some(error) = fields.get("error") {
            return Some(Err(if error.as_ref() == "access_denied" {
                AppError::new("chatgpt_permission", "ChatGPT authorization was declined.")
            } else {
                login_error()
            }));
        }
        let issued = fields.get("client_id").map(|id| id.as_ref()).or(registered);
        let Some(id) = issued.filter(|id| issued_client(id)) else {
            return Some(Err(login_error()));
        };
        if registered.is_some_and(|expected| expected != id) {
            return Some(Err(login_error()));
        }
        let Some(code) = fields.get("code").filter(|code| !code.trim().is_empty()) else {
            return Some(Err(login_error()));
        };
        Some(Ok(Callback {
            code: code.to_string(),
            client_id: id.to_owned(),
        }))
    }
}

async fn read_headers(socket: &mut TcpStream) -> Option<String> {
    let mut buffer = [0u8; 16 * 1024];
    let mut used = 0;
    while used < buffer.len() {
        let n = socket.read(&mut buffer[used..]).await.ok()?;
        if n == 0 {
            break;
        }
        used += n;
        if let Some(end) = buffer[..used].windows(4).position(|s| s == b"\r\n\r\n") {
            return Some(std::str::from_utf8(&buffer[..end]).ok()?.to_owned());
        }
    }
    None
}

async fn listen(
    listener: TcpListener,
    attempt: &Attempt,
    registered: Option<&str>,
) -> AppResult<Callback> {
    loop {
        let (mut socket, peer) = listener.accept().await.map_err(|_| login_error())?;
        if !peer.ip().is_loopback() {
            continue;
        }
        let result = match timeout(Duration::from_secs(2), read_headers(&mut socket)).await {
            Ok(Some(request)) => attempt.callback(&request, registered),
            _ => None,
        };
        let (status, text) = match result {
            Some(Ok(_)) => (
                "200 OK",
                "请返回 KnowStar 完成验证。\nReturn to KnowStar to finish verification.",
            ),
            Some(Err(_)) => (
                "400 Bad Request",
                "授权未完成，请返回 KnowStar。\nAuthorization was not completed. Return to KnowStar.",
            ),
            None => ("404 Not Found", "Not found"),
        };
        // Do not echo query parameters, include external resources, or require
        // the browser to stay open after the authorization code has arrived.
        let response = format!(
            "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\n\
             Content-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\n\
             Content-Security-Policy: default-src 'none'; frame-ancestors 'none'\r\n\
             X-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n{text}",
            text.len()
        );
        let _ = timeout(
            Duration::from_secs(1),
            socket.write_all(response.as_bytes()),
        )
        .await;
        if let Some(result) = result {
            return result;
        }
    }
}

/// Maximum wall-clock skew tolerated on OIDC ID Token `exp` and `nbf` claims
/// (RFC 7519 Sections 4.1.4-4.1.5). The 30-second boundary is inclusive
/// (`<= 30s` skew is accepted; `>= 31s` skew is rejected).
const ID_TOKEN_CLOCK_SKEW_SECS: u64 = 30;

#[derive(Deserialize)]
struct Claims {
    iss: String,
    sub: String,
    exp: u64,
    #[serde(default)]
    nbf: Option<u64>,
    nonce: Option<String>,
    email: Option<String>,
    email_verified: Option<bool>,
    aud: serde_json::Value,
    azp: Option<String>,
}

fn verify_id_token(
    jwt: &str,
    keys: &JwkSet,
    client_id: &str,
    nonce: Option<&str>,
) -> AppResult<Claims> {
    verify_id_token_at(
        jwt,
        keys,
        client_id,
        nonce,
        jsonwebtoken::get_current_timestamp(),
    )
}

fn verify_id_token_at(
    jwt: &str,
    keys: &JwkSet,
    client_id: &str,
    nonce: Option<&str>,
    now_secs: u64,
) -> AppResult<Claims> {
    let header = decode_header(jwt).map_err(|_| login_error())?;
    if header.alg != Algorithm::RS256 {
        return Err(login_error());
    }
    let kid = header
        .kid
        .as_deref()
        .filter(|id| !id.is_empty())
        .ok_or_else(login_error)?;
    let jwk = keys.find(kid).ok_or_else(login_error)?;
    if jwk.common.key_algorithm != Some(KeyAlgorithm::RS256)
        || jwk.common.public_key_use != Some(PublicKeyUse::Signature)
    {
        return Err(login_error());
    }
    let key = DecodingKey::from_jwk(jwk).map_err(|_| login_error())?;
    let mut validation = Validation::new(Algorithm::RS256);
    validation.set_required_spec_claims(&["iss", "aud", "sub", "exp"]);
    validation.set_issuer(&[ISSUER]);
    validation.set_audience(&[client_id]);
    validation.validate_exp = false;
    validation.validate_nbf = false;
    validation.leeway = 0;
    let claims = decode::<Claims>(jwt, &key, &validation)
        .map_err(|_| login_error())?
        .claims;
    let expired = now_secs > claims.exp.saturating_add(ID_TOKEN_CLOCK_SKEW_SECS);
    let not_yet_valid = claims
        .nbf
        .is_some_and(|nbf| now_secs.saturating_add(ID_TOKEN_CLOCK_SKEW_SECS) < nbf);
    if claims.iss != ISSUER
        || claims.sub.trim().is_empty()
        || expired
        || not_yet_valid
        || nonce.is_some_and(|value| claims.nonce.as_deref() != Some(value))
        || claims
            .azp
            .as_deref()
            .is_some_and(|party| party != client_id)
        || (claims.aud.as_array().is_some_and(|aud| aud.len() > 1) && claims.azp.is_none())
    {
        return Err(login_error());
    }
    Ok(claims)
}

#[derive(Deserialize)]
struct Tokens {
    access_token: String,
    refresh_token: Option<String>,
    id_token: Option<String>,
    token_type: String,
    expires_in: i64,
    #[serde(default)]
    scope: String,
}

enum Exchange<'a> {
    SignIn { code: &'a str, attempt: &'a Attempt },
    Refresh { token: &'a str, subject: &'a str },
}

impl Exchange<'_> {
    fn form<'a>(&'a self, client_id: &'a str) -> Vec<(&'static str, &'a str)> {
        let mut form = vec![("client_id", client_id), ("resource", RESOURCE)];
        match self {
            Self::SignIn { code, attempt } => form.extend([
                ("grant_type", "authorization_code"),
                ("code", *code),
                ("code_verifier", attempt.verifier.as_str()),
                ("redirect_uri", attempt.redirect_uri.as_str()),
            ]),
            Self::Refresh { token, .. } => {
                form.extend([("grant_type", "refresh_token"), ("refresh_token", *token)])
            }
        }
        form
    }
}

fn grant(
    tokens: Tokens,
    client_id: &str,
    exchange: &Exchange<'_>,
    keys: &JwkSet,
    received_at: i64,
) -> AppResult<Grant> {
    if !tokens.token_type.eq_ignore_ascii_case("Bearer")
        || tokens.access_token.trim().is_empty()
        || tokens.expires_in <= 0
    {
        return Err(login_error());
    }
    let expires_at_ms = tokens
        .expires_in
        .checked_mul(1_000)
        .and_then(|ms| received_at.checked_add(ms))
        .ok_or_else(login_error)?;
    let refresh_token = tokens.refresh_token.filter(|s| !s.trim().is_empty());
    let (subject, email) = match (exchange, tokens.id_token.as_deref()) {
        (Exchange::SignIn { .. }, None) => return Err(login_error()),
        (Exchange::Refresh { subject, .. }, None) => ((*subject).to_owned(), None),
        (_, Some(jwt)) => {
            let nonce = match exchange {
                Exchange::SignIn { attempt, .. } => Some(attempt.nonce.as_str()),
                Exchange::Refresh { .. } => None,
            };
            let claims = verify_id_token(jwt, keys, client_id, nonce)?;
            let email = claims
                .email
                .filter(|s| claims.email_verified != Some(false) && !s.trim().is_empty());
            (claims.sub, email)
        }
    };
    if let Exchange::Refresh {
        subject: expected, ..
    } = exchange
        && (subject != *expected || refresh_token.is_none())
    {
        return Err(reconnect());
    }
    Ok(Grant {
        client_id: client_id.to_owned(),
        subject,
        email,
        access_token: tokens.access_token,
        refresh_token,
        expires_at_ms,
        // Consent lives on the token response, not in the callback or ID token.
        plan_enabled: tokens
            .scope
            .split_ascii_whitespace()
            .any(|scope| scope == "chatgpt.tokens.use.direct"),
    })
}

pub(super) fn token_error(body: &serde_json::Value) -> AppError {
    let error = &body["error"];
    match error
        .as_str()
        .or_else(|| error["code"].as_str())
        .or_else(|| body["code"].as_str())
    {
        Some(
            "invalid_grant"
            | "invalid_refresh_token"
            | "token_expired"
            | "refresh_token_expired"
            | "refresh_token_invalidated"
            | "refresh_token_reused",
        ) => reconnect(),
        Some("access_denied" | "invalid_scope") => {
            AppError::new("chatgpt_permission", "ChatGPT access was not granted.")
        }
        _ => login_error(),
    }
}

async fn exchange_tokens(client_id: &str, exchange: Exchange<'_>) -> AppResult<Grant> {
    if !issued_client(client_id) {
        return Err(login_error());
    }
    let http = client()?;
    // Fetch the pinned issuer's current signing keys *before* a rotating
    // refresh, so a key-service outage cannot consume a saved refresh token.
    let keys = http
        .get(JWKS)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|_| network_error())?
        .json::<JwkSet>()
        .await
        .map_err(|_| network_error())?;
    let response = http
        .post(TOKEN)
        .form(&exchange.form(client_id))
        .send()
        .await
        .map_err(|_| network_error())?;
    if response.status().is_server_error() || response.status() == StatusCode::TOO_MANY_REQUESTS {
        return Err(network_error());
    }
    if response.status() != StatusCode::OK {
        let error = response
            .json::<serde_json::Value>()
            .await
            .unwrap_or_default();
        return Err(token_error(&error));
    }
    let received_at = now_millis();
    let tokens = response.json::<Tokens>().await.map_err(|_| login_error())?;
    grant(tokens, client_id, &exchange, &keys, received_at)
}

pub(super) async fn sign_in(
    app: &tauri::AppHandle,
    host_id: &str,
    client_id: Option<&str>,
    request_consent: bool,
    cancel: CancellationToken,
) -> AppResult<Grant> {
    let authorize = async {
        let mut registered = client_id.map(str::to_owned);
        for attempt_number in 0..2 {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
                .await
                .map_err(|_| login_error())?;
            let attempt = Attempt::new(listener.local_addr().map_err(|_| login_error())?.port())?;
            let url = attempt.url(host_id, registered.as_deref(), request_consent)?;
            app.opener()
                .open_url(url.as_str(), None::<&str>)
                .map_err(|_| {
                    AppError::new("chatgpt_login", "Could not open the system browser.")
                })?;
            let callback = listen(listener, &attempt, registered.as_deref()).await?;
            let result = exchange_tokens(
                &callback.client_id,
                Exchange::SignIn {
                    code: &callback.code,
                    attempt: &attempt,
                },
            )
            .await;
            // An unusable code is never replayed. Retry once with new random
            // values and the issued client ID, not a second registration.
            if let Err(err) = &result
                && err.code == "chatgpt_reconnect"
                && attempt_number == 0
            {
                registered = Some(callback.client_id);
                continue;
            }
            return result;
        }
        Err(login_error())
    };
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(AppError::new("chatgpt_cancelled", "ChatGPT sign-in cancelled.")),
        result = timeout(Duration::from_secs(300), authorize) => {
            result.map_err(|_| AppError::new("chatgpt_timeout", "ChatGPT sign-in timed out."))?
        }
    }
}

pub(super) async fn refresh(
    client_id: &str,
    refresh_token: &str,
    subject: &str,
) -> AppResult<Grant> {
    if refresh_token.trim().is_empty() || subject.trim().is_empty() {
        return Err(reconnect());
    }
    exchange_tokens(
        client_id,
        Exchange::Refresh {
            token: refresh_token,
            subject,
        },
    )
    .await
}

#[derive(Deserialize)]
struct Discovery {
    issuer: String,
    revocation_endpoint: String,
}

impl Discovery {
    fn revocation_url(&self) -> AppResult<Url> {
        let url = Url::parse(&self.revocation_endpoint).map_err(|_| login_error())?;
        if self.issuer != ISSUER
            || url.scheme() != "https"
            || url.origin().ascii_serialization() != ISSUER
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(login_error());
        }
        Ok(url)
    }
}

fn require_ok(status: StatusCode) -> AppResult<()> {
    if status == StatusCode::OK {
        Ok(())
    } else if status.is_server_error() {
        Err(network_error())
    } else {
        Err(login_error())
    }
}

async fn revoke_once(http: &Client, client_id: &str, refresh_token: &str) -> AppResult<()> {
    let response = http
        .get(DISCOVERY)
        .send()
        .await
        .map_err(|_| network_error())?;
    require_ok(response.status())?;
    let config = response.json::<Discovery>().await.map_err(|e| {
        if e.is_decode() {
            login_error()
        } else {
            network_error()
        }
    })?;
    let response = http
        .post(config.revocation_url()?)
        .form(&[
            ("client_id", client_id),
            ("token", refresh_token),
            ("token_type_hint", "refresh_token"),
        ])
        .send()
        .await
        .map_err(|_| network_error())?;
    // Revocation returns an empty 200, including for previously invalidated tokens.
    require_ok(response.status())
}

pub(super) async fn revoke(client_id: &str, refresh_token: &str) -> AppResult<()> {
    if !issued_client(client_id) || refresh_token.trim().is_empty() {
        return Err(login_error());
    }
    let http = client()?;
    // Bound the combined discovery and revocation time even during an outage.
    let attempt = || {
        timeout(
            Duration::from_secs(5),
            revoke_once(&http, client_id, refresh_token),
        )
    };
    match attempt().await {
        Ok(Ok(())) => return Ok(()),
        Ok(Err(err)) if err.code != "network" => return Err(err),
        _ => {}
    }
    tokio::time::sleep(Duration::from_millis(400)).await;
    attempt().await.map_err(|_| network_error())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const CLIENT_ID: &str = "oaiapp_test";

    // Offline fixtures signed by a disposable RSA test key. No private key,
    // browser account or OpenAI-issued token is used in these tests.
    const VALID: &str = concat!(
        "eyJhbGciOiJSUzI1NiIsInR5cCI6IkpXVCIsImtpZCI6Im1vY2stcnNhIn0.eyJpc3MiOiJodHRwczovL2F1dGgub3Blbm",
        "FpLmNvbSIsInN1YiI6ImZha2Utc3ViamVjdCIsImF1ZCI6Im9haWFwcF90ZXN0IiwiZXhwIjo0MTAyNDQ0ODAwLCJub25j",
        "ZSI6InNhbXBsZS1ub25jZSIsImVtYWlsIjoidGVzdEBleGFtcGxlLmludmFsaWQiLCJlbWFpbF92ZXJpZmllZCI6dHJ1ZX",
        "0.SvwuufRSBW1InuJ4K6QnobbBCy8kfuXOTVzimH_IQ5Yak47i60FIyKr2Nsfw4XAg-5_0O5cU5NOU0IZxs9h78mha9EdE",
        "qrklXMEgwLh0hF1WcAZG0lnZp1prWiZGcOu9a0FlXLSsGzlQ06Qs2OygjqXxuf1nIz8_AlQzaR4kLld0raJ20s1JiyQS7B",
        "O4y3z8SOL5l2e_1uUh_pJsSlmJKJ9qG1yBsejXtDlPclLlM6fs49rCm3q1DLK5CBILGNFTGIOFtuUPPUIMesFXOK0DMc-N",
        "YQzTOEOWMuEVdnXk689sNi6t9FWXOS9tpYUFENevk9lRWzajs1vaVq-bEXp6OQ",
    );
    const EXPIRED: &str = concat!(
        "eyJhbGciOiJSUzI1NiIsInR5cCI6IkpXVCIsImtpZCI6Im1vY2stcnNhIn0.eyJpc3MiOiJodHRwczovL2F1dGgub3Blbm",
        "FpLmNvbSIsInN1YiI6ImZha2Utc3ViamVjdCIsImF1ZCI6Im9haWFwcF90ZXN0IiwiZXhwIjoxLCJub25jZSI6InNhbXBs",
        "ZS1ub25jZSIsImVtYWlsIjoidGVzdEBleGFtcGxlLmludmFsaWQiLCJlbWFpbF92ZXJpZmllZCI6dHJ1ZX0.oaGuF7Y8jo",
        "hVthxUsNgUa0qh_e5ohkLVebtRBrrvzYaCgzOD6kXBBkh5aJFLHlZL5w1On5Zrmp8fiANffm-niZdwEioltu6hggXd4Fh6",
        "Q8dNr7zLsnIxjB3k4LVFjmD8BF4J2lJsVcWxUWT5guEFzThGdctdv9t54HXrCgDVLou6tIDAJJPMvwS-CpibXWd8JyUUix",
        "LZ-JjgblkqaZgig-ZKys9u38LarvI-avHvfKfWtLW6luya1HwZ_FIPnrJmD1XM8AZvhPMrUXg2GbP6fpjEigWpNen8uAIt",
        "UE0X9BGZavDSmds5SxRlEohTIX2KNSJJW0uEMIOu2GH1N1n8Rw",
    );
    const WRONG_ISSUER: &str = concat!(
        "eyJhbGciOiJSUzI1NiIsInR5cCI6IkpXVCIsImtpZCI6Im1vY2stcnNhIn0.eyJpc3MiOiJodHRwczovL2V4YW1wbGUuaW",
        "52YWxpZCIsInN1YiI6ImZha2Utc3ViamVjdCIsImF1ZCI6Im9haWFwcF90ZXN0IiwiZXhwIjo0MTAyNDQ0ODAwLCJub25j",
        "ZSI6InNhbXBsZS1ub25jZSIsImVtYWlsIjoidGVzdEBleGFtcGxlLmludmFsaWQiLCJlbWFpbF92ZXJpZmllZCI6dHJ1ZX",
        "0.k32JsFFXOrhkX2rqQ1ovRS2nt-d5kgTlE_1I6YVe-8E4lI-UuHS8c8v1E8mWiGTSaZH38drCzJgrW5tlLVcGO50E1Rl9",
        "t7Kipt8rygTML6vlF1yUOGqe5yLVuuSZDcIanVCBnmRIG1JHExJdrfmZA3Ipn3OpjRjrO6Vl7Z6RDxOs8TinyP281TyCjL",
        "KXW0CZYTREOp1W6b0NbdB2GdIwytE2vV4e_YYA2E-GDbtuoKIXXKRgUYa0eAjNTQONmFWKPjKcvmEe14UrHJZLS4Nr8Zth",
        "Q8x_WlI-vUSoPdWJBEmWJNxXaO2jc2cCo3cXWxA5WJ_yt5F0JO65zV8XAVGoKw",
    );
    const MODULUS: &str = concat!(
        "opiAAIMCGLhnI34mV15cCq4GSjQEydonqZbYsan03PeXgrkqYolTbLeS6HCs403c110m_EY8_1yA6dUFwGHClxLRE2bG5Y",
        "eD2q4QTnj3goiIKZNZ03ClKAZVroD_aplNNCNkuxPAWBQTcwvoMI-tBXxHPehR3YGQ6qLS5ZmTIRTdmUUL-SsiUnsLxuG2",
        "Iwtv281oak0vHUMJ1rmB9A0ah61rezJqFj0_t9mOfVdFmdxRD8SySgFehuKQSgj1czB4pQhN8W-zvds3qwyUrA1H1hUugF",
        "wgn0nZ09l9bSRBpHbFJ8sfgwgFUQLTf088J-gPD0nlibvCHcsCMLORSDojJw",
    );

    fn fake_keys() -> JwkSet {
        serde_json::from_value(json!({"keys": [{
            "kty": "RSA", "use": "sig", "alg": "RS256", "kid": "mock-rsa",
            "n": MODULUS, "e": "AQAB"
        }]}))
        .unwrap()
    }

    fn fake_tokens() -> Tokens {
        Tokens {
            access_token: "mock access".to_owned(),
            refresh_token: Some("mock replacement".to_owned()),
            id_token: Some(VALID.to_owned()),
            token_type: "Bearer".to_owned(),
            expires_in: 3600,
            scope: SCOPES.to_owned(),
        }
    }

    #[test]
    fn dynamic_registration_and_returning_sign_in_use_distinct_requests() {
        let mut first = Attempt::new(50711).unwrap();
        let second = Attempt::new(50920).unwrap();
        assert_ne!(first.state, second.state);
        assert_ne!(first.nonce, second.nonce);
        assert_ne!(first.verifier, second.verifier);
        assert_eq!(first.verifier.len(), 43);
        // RFC 7636 Appendix B.
        first.verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk".into();
        let url = first.url("urn:uuid:fake", None, false).unwrap();
        let args: std::collections::HashMap<_, _> = url.query_pairs().collect();
        assert_eq!(args["client_id"], DYNAMIC_CLIENT);
        assert_eq!(args["agent_name_hint"], "KnowStar");
        assert_eq!(args["redirect_uri"], "http://127.0.0.1:50711/auth/callback");
        assert_eq!(args["code_challenge_method"], "S256");
        assert_eq!(
            args["code_challenge"],
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
        assert_eq!(args["resource"], RESOURCE);
        assert_eq!(args["scope"], SCOPES);
        assert!(!url.as_str().contains(&first.verifier));
        let exchange = Exchange::SignIn {
            code: "code",
            attempt: &first,
        };
        let form: std::collections::HashMap<_, _> = exchange.form(CLIENT_ID).into_iter().collect();
        assert_eq!(form["client_id"], CLIENT_ID);
        assert_eq!(form["redirect_uri"], args["redirect_uri"]);
        assert_eq!(form["code_verifier"], first.verifier);
        assert_eq!(form["resource"], RESOURCE);
        assert!(!form.contains_key("client_secret"));
        let refresh = Exchange::Refresh {
            token: "mock",
            subject: "fake-subject",
        };
        let form: std::collections::HashMap<_, _> = refresh.form(CLIENT_ID).into_iter().collect();
        assert_eq!(form["grant_type"], "refresh_token");
        assert_eq!(form["refresh_token"], "mock");
        assert!(!form.contains_key("scope"));
        assert!(!form.contains_key("redirect_uri"));
        let url = second.url("urn:uuid:fake", Some(CLIENT_ID), false).unwrap();
        let args: std::collections::HashMap<_, _> = url.query_pairs().collect();
        assert_eq!(args["client_id"], CLIENT_ID);
        assert_eq!(args["ext_agent_host_id"], "urn:uuid:fake");
        assert!(!args.contains_key("agent_name_hint"));
        assert!(!args.contains_key("prompt"));
        let url = second.url("urn:uuid:fake", Some(CLIENT_ID), true).unwrap();
        let args: std::collections::HashMap<_, _> = url.query_pairs().collect();
        assert_eq!(args["prompt"], "consent");
        assert!(!args.contains_key("force_reconsent"));
        assert!(second.url("host", Some(DYNAMIC_CLIENT), false).is_err());
    }

    #[test]
    fn callback_binds_state_host_path_and_existing_client_before_taking_a_code() {
        let pending = Attempt::new(50821).unwrap();
        let request = |query: &str| {
            format!(
                "GET /auth/callback?state={}&{query} HTTP/1.1\r\nHost: {}\r\n\r\n",
                pending.state, pending.host
            )
        };
        let valid = request("code=sample");
        for invalid in [
            valid.replace(&pending.state, "unrelated"),
            valid.replace(&pending.host, "localhost:50821"),
            valid.replace("/auth/callback", "/callback"),
            request("state=duplicate&code=sample"),
            request("code=a&code=b"),
        ] {
            assert!(pending.callback(&invalid, Some(CLIENT_ID)).is_none());
        }
        assert!(pending.callback(&valid, None).unwrap().is_err());
        let returning = pending.callback(&valid, Some(CLIENT_ID)).unwrap().unwrap();
        assert_eq!(returning.client_id, CLIENT_ID);
        let changed = request("code=sample&client_id=unexpected");
        assert!(
            pending
                .callback(&changed, Some(CLIENT_ID))
                .unwrap()
                .is_err()
        );
        let placeholder = request("code=sample&client_id=dynamic_agent_client");
        assert!(pending.callback(&placeholder, None).unwrap().is_err());
        let denied = request("code=sample&error=access_denied");
        let err = pending.callback(&denied, None).unwrap().err().unwrap();
        assert_eq!(err.code, "chatgpt_permission");
    }

    #[tokio::test]
    async fn loopback_only_returns_a_generic_browser_confirmation() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let pending = Attempt::new(addr.port()).unwrap();
        let browser = async {
            let mut stream = TcpStream::connect(addr).await.unwrap();
            let request = format!(
                "GET /auth/callback?code=fake%2Bcode&state={}&client_id={CLIENT_ID} HTTP/1.1\r\nHost: {addr}\r\n\r\n",
                pending.state
            );
            stream.write_all(request.as_bytes()).await.unwrap();
            let mut response = String::new();
            stream.read_to_string(&mut response).await.unwrap();
            assert!(response.starts_with("HTTP/1.1 200"));
            assert!(response.contains("Cache-Control: no-store"));
            assert!(!response.contains("fake"));
            assert!(!response.contains(&pending.state));
        };
        let (result, ()) = timeout(Duration::from_secs(5), async {
            tokio::join!(listen(listener, &pending, None), browser)
        })
        .await
        .unwrap();
        let callback = result.unwrap();
        assert_eq!(callback.client_id, CLIENT_ID);
        assert_eq!(callback.code, "fake+code");
    }

    #[test]
    fn validates_signature_issuer_audience_expiry_nonce_and_subject() {
        let keys = fake_keys();
        let check = |jwt, client_id, nonce| verify_id_token(jwt, &keys, client_id, Some(nonce));
        let identity = check(VALID, CLIENT_ID, "sample-nonce").unwrap();
        assert_eq!(identity.sub, "fake-subject");
        assert!(check(VALID, CLIENT_ID, "another-nonce").is_err());
        assert!(check(VALID, "another-client", "sample-nonce").is_err());
        assert!(check(EXPIRED, CLIENT_ID, "sample-nonce").is_err());
        assert!(check(WRONG_ISSUER, CLIENT_ID, "sample-nonce").is_err());
        let mut tampered = VALID.to_string();
        let offset = tampered.rfind('.').unwrap() + 1;
        tampered.replace_range(
            offset..offset + 1,
            if tampered.as_bytes()[offset] == b'A' {
                "B"
            } else {
                "A"
            },
        );
        assert!(check(&tampered, CLIENT_ID, "sample-nonce").is_err());
        let wrong_account = Exchange::Refresh {
            token: "mock",
            subject: "unrelated",
        };
        assert!(grant(fake_tokens(), CLIENT_ID, &wrong_account, &keys, 0).is_err());
    }

    #[test]
    fn separates_sign_in_from_plan_permission_and_requires_refresh_rotation() {
        let keys = fake_keys();
        let mut attempt = Attempt::new(50821).unwrap();
        attempt.nonce = "sample-nonce".into();
        let sign_in = Exchange::SignIn {
            code: "code",
            attempt: &attempt,
        };
        let mut tokens = fake_tokens();
        tokens.scope = "openid profile chatgpt.tokens.use.direct.other".to_owned();
        let result = grant(tokens, CLIENT_ID, &sign_in, &keys, 1000).unwrap();
        assert_eq!(result.email.as_deref(), Some("test@example.invalid"));
        assert_eq!(result.expires_at_ms, 3_601_000);
        assert!(!result.plan_enabled);
        let mut tokens = fake_tokens();
        tokens.id_token = None;
        assert!(grant(tokens, CLIENT_ID, &sign_in, &keys, 0).is_err());
        let refresh = Exchange::Refresh {
            token: "mock",
            subject: "fake-subject",
        };
        let mut tokens = fake_tokens();
        tokens.id_token = None;
        let result = grant(tokens, CLIENT_ID, &refresh, &keys, 0).unwrap();
        assert!(result.plan_enabled);
        assert_eq!(result.subject, "fake-subject");
        assert_eq!(result.refresh_token.as_deref(), Some("mock replacement"));
        let mut missing = fake_tokens();
        missing.refresh_token = None;
        assert!(grant(missing, CLIENT_ID, &refresh, &keys, 0).is_err());
    }

    #[test]
    fn explicit_revocations_require_reauthorization_and_never_echo_remote_error_text() {
        assert!(require_ok(StatusCode::OK).is_ok());
        assert_eq!(
            require_ok(StatusCode::BAD_GATEWAY).unwrap_err().code,
            "network"
        );
        assert_eq!(
            require_ok(StatusCode::BAD_REQUEST).unwrap_err().code,
            "chatgpt_login"
        );
        for body in [
            json!({"error":"invalid_grant"}),
            json!({"error":{"code":"refresh_token_reused"}}),
        ] {
            assert_eq!(token_error(&body).code, "chatgpt_reconnect");
        }
        let err = token_error(
            &json!({"error":"invalid_client","error_description":"sensitive mock message"}),
        );
        assert_eq!(err.code, "chatgpt_login");
        assert!(!err.message.contains("sensitive"));
        let discovery = |url: &str| Discovery {
            issuer: ISSUER.into(),
            revocation_endpoint: url.into(),
        };
        assert!(
            discovery("https://auth.openai.com/api/accounts/oauth/revoke")
                .revocation_url()
                .is_ok()
        );
        assert!(
            discovery("https://example.invalid/revoke")
                .revocation_url()
                .is_err()
        );
        assert!(
            discovery("http://auth.openai.com/revoke")
                .revocation_url()
                .is_err()
        );
    }

    const TEST_SKEW_KID: &str = "test-skew-rsa";
    const TEST_SKEW_MODULUS: &str = concat!(
        "zjVWrhgbZhl_6gMlXDyV_XUcxDsebPLmdbGcK9se8HCiU5KA1Uv-Ww2rCdPd3wl-2wTCNg7Nt1a5Tw7SQLLo1IJUq4SzIY5N",
        "FR5fNNwvLl4PM8Ifni_YjlBVCdhmEJA3ehPjQRNo6yVLlsAfi7i0oir2MBbq3pdRoZ4ZOwWlIMN-Nif6Lqbn7eLTjkbM2zAU",
        "4a8a-qeKqHXniF_zRc_m7h3kP7cOrGjw3Inr7TTGz0xKgW6ZsopFZVxRoPltHf4R1Oj6fpwuKw3qBBHkUJMGCFTAGjN20xKE",
        "1x3KVGlZhTw8I5Bx4pwrZ96fV9JcPRb-S8zk8D5wIOGnQ7N_8_sH7w",
    );
    const TEST_SKEW_PRIVATE_PEM: &[u8] = b"-----BEGIN PRIVATE KEY-----
MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQDONVauGBtmGX/q
AyVcPJX9dRzEOx5s8uZ1sZwr2x7wcKJTkoDVS/5bDasJ093fCX7bBMI2Ds23VrlP
DtJAsujUglSrhLMhjk0VHl803C8uXg8zwh+eL9iOUFUJ2GYQkDd6E+NBE2jrJUuW
wB+LuLSiKvYwFurel1Ghnhk7BaUgw342J/oupuft4tOORszbMBThrxr6p4qodeeI
X/NFz+buHeQ/tw6saPDcievtNMbPTEqBbpmyikVlXFGg+W0d/hHU6Pp+nC4rDeoE
EeRQkwYIVMAaM3bTEoTXHcpUaVmFPDwjkHHinCtn3p9X0lw9Fv5LzOTwPnAg4adD
s3/z+wfvAgMBAAECggEAIUuvgVDXK7c2VjzHzYri1RgR2wWItiLKX3qcMuCgsEYf
j8r6DnbEzUL5uQ6Cpr7LwuWTzlK5mL7iEQfdnyDEQ3v/2+oDWom1nJFY4hojbCM3
5S2VGV+0YdZKxNoyML54lrebXCicKkvNVrwS2+apE/5H3h/1MJfSUHxMqqEQtqdQ
COafqX3DRlwD0ME4bcqxepDE9RI51AkeNavG36njkHta+P76Own9GTpor4MSu15B
w+5mrZVpum0rwP3PA/oSAF/nWwRgqoe8/CQ3pbhF6MLFVbn19U3vdhRgkV7BGoFB
RpswkYk1LZ8j+8iNEI9WGgsJauEFTrjTB1FOCpXGUQKBgQDm4lb7h710ylKIuk7O
AcBEDGaBUFCqG6nEMND+MZE16hWUILxAnlhpQLZoFnoLOnnMhs4hl3JzE9SchMP+
wHG2mre7hMvUSfCH2fKAm0844HKE7+8auCLcR68b0GrM9DvJnuiE3MjtH6JFBdQC
8f/fgANjeMm2XQ2B254ReKQYqwKBgQDko9PiWDR5ki/PbhhiWdImWH7A6KEf+aN9
UThu+NdQPRp4XjgHiOgHaPApEn1T1dOT2BObw+cdjz8UIe25zSTdB+xzThr3in9f
dTvkjmoVB4v1xTW1ASZpIODy/DJbYLSu56NyNNwg8P3ZpQ5X6WSp9q0eChjvxI0f
1sdCKifVzQKBgF9wwsoZM3zawcFZWogX+zVl9t2PqLiY1NWP5GSfcspZqG/iFE+V
5TAlGwHuAKcxlfWw5/bE1v+w+9tzml1tidQVIsw2OdfYdMCDnJYDHX2CcnR3hlyC
L47lZwJVZkCw2SIgOTfq2HgE8pwbq6dICCCIl14AKUnkL1g1w6KvPw4fAoGACiJ8
7OaOBOmG9wHhUNK8bvizPafSJJGzPoXQI5MiMCtVNgqvHx5hcpqjMp7gMUwkIcSN
MfVgFD5aRHEwkXDXdni4cW//4AMinD+dFQd/CkmYWZ+RPuG7KyPK9Npa/RPvTmV0
KEbRjyA/kFsxpJHy5VnK2K8H5fDndIbXtEYcF+0CgYEA13F8vskDs0IKunWBU4Hx
86O58zcMXDpZyW+q4/udvVEdwTc0E1R6xshC5ADYmzI8AEaGZAarHPeukGksiB3B
6k/FGJfSWGJgsWEIVPUZfuUTBs2YAO8jHfUyCITd3uuCbC+CpbzyU1KywE3Zzn0h
O8eLoP4c271yNJUurhZZfr0=
-----END PRIVATE KEY-----";

    fn skew_test_keys() -> JwkSet {
        serde_json::from_value(json!({"keys": [{
            "kty": "RSA",
            "use": "sig",
            "alg": "RS256",
            "kid": TEST_SKEW_KID,
            "n": TEST_SKEW_MODULUS,
            "e": "AQAB"
        }]}))
        .unwrap()
    }

    fn sign_offline_id_token(claims: serde_json::Value) -> String {
        let mut header = jsonwebtoken::Header::new(Algorithm::RS256);
        header.kid = Some(TEST_SKEW_KID.to_owned());
        let key = jsonwebtoken::EncodingKey::from_rsa_pem(TEST_SKEW_PRIVATE_PEM).unwrap();
        jsonwebtoken::encode(&header, &claims, &key).unwrap()
    }

    #[test]
    fn id_token_allows_small_clock_skew_on_exp_and_nbf_within_30s() {
        let keys = skew_test_keys();
        let now = jsonwebtoken::get_current_timestamp();

        // Expired by 10s (local clock 10s ahead of issuer) -> must pass within 30s tolerance.
        let expired_10s = sign_offline_id_token(json!({
            "iss": ISSUER,
            "sub": "skew-subject",
            "aud": CLIENT_ID,
            "exp": now - 10,
            "nonce": "sample-nonce",
            "email": "skew@example.invalid",
            "email_verified": true
        }));
        let claims_exp =
            verify_id_token(&expired_10s, &keys, CLIENT_ID, Some("sample-nonce")).unwrap();
        assert_eq!(claims_exp.sub, "skew-subject");

        // Premature nbf by 10s (local clock 10s behind issuer) -> must pass within 30s tolerance.
        let premature_10s = sign_offline_id_token(json!({
            "iss": ISSUER,
            "sub": "skew-subject",
            "aud": CLIENT_ID,
            "exp": now + 300,
            "nbf": now + 10,
            "nonce": "sample-nonce"
        }));
        let claims_nbf =
            verify_id_token(&premature_10s, &keys, CLIENT_ID, Some("sample-nonce")).unwrap();
        assert_eq!(claims_nbf.sub, "skew-subject");

        // Fixed reference clock REF_NOW = 2_000_000_000 verifying inclusive +/-30s boundaries.
        const REF_NOW: u64 = 2_000_000_000;
        for delta_expired in [10_u64, ID_TOKEN_CLOCK_SKEW_SECS] {
            let tok = sign_offline_id_token(json!({
                "iss": ISSUER,
                "sub": "skew-subject",
                "aud": CLIENT_ID,
                "exp": REF_NOW - delta_expired,
                "nonce": "sample-nonce"
            }));
            let ok = verify_id_token_at(&tok, &keys, CLIENT_ID, Some("sample-nonce"), REF_NOW)
                .expect("token within <=30s exp skew must pass");
            assert_eq!(ok.sub, "skew-subject");
        }
        for delta_premature in [10_u64, ID_TOKEN_CLOCK_SKEW_SECS] {
            let tok = sign_offline_id_token(json!({
                "iss": ISSUER,
                "sub": "skew-subject",
                "aud": CLIENT_ID,
                "exp": REF_NOW + 300,
                "nbf": REF_NOW + delta_premature,
                "nonce": "sample-nonce"
            }));
            let ok = verify_id_token_at(&tok, &keys, CLIENT_ID, Some("sample-nonce"), REF_NOW)
                .expect("token within <=30s nbf skew must pass");
            assert_eq!(ok.sub, "skew-subject");
        }
    }

    #[test]
    fn id_token_rejects_clock_skew_beyond_30s_and_preserves_strict_claim_checks() {
        const REF_NOW: u64 = 2_000_000_000;
        let keys = skew_test_keys();
        let now = jsonwebtoken::get_current_timestamp();

        let exact_31s_exp = sign_offline_id_token(json!({
            "iss": ISSUER,
            "sub": "skew-subject",
            "aud": CLIENT_ID,
            "exp": REF_NOW - (ID_TOKEN_CLOCK_SKEW_SECS + 1),
            "nonce": "sample-nonce"
        }));
        assert_eq!(
            verify_id_token_at(&exact_31s_exp, &keys, CLIENT_ID, Some("sample-nonce"), REF_NOW)
                .err()
                .unwrap()
                .code,
            "chatgpt_login"
        );

        let exact_31s_nbf = sign_offline_id_token(json!({
            "iss": ISSUER,
            "sub": "skew-subject",
            "aud": CLIENT_ID,
            "exp": REF_NOW + 300,
            "nbf": REF_NOW + ID_TOKEN_CLOCK_SKEW_SECS + 1,
            "nonce": "sample-nonce"
        }));
        assert_eq!(
            verify_id_token_at(&exact_31s_nbf, &keys, CLIENT_ID, Some("sample-nonce"), REF_NOW)
                .err()
                .unwrap()
                .code,
            "chatgpt_login"
        );

        // Expired by 31s -> rejected.
        let expired_31s = sign_offline_id_token(json!({
            "iss": ISSUER,
            "sub": "skew-subject",
            "aud": CLIENT_ID,
            "exp": now - 31,
            "nonce": "sample-nonce"
        }));
        assert_eq!(
            verify_id_token(&expired_31s, &keys, CLIENT_ID, Some("sample-nonce"))
                .err()
                .unwrap()
                .code,
            "chatgpt_login"
        );

        // Premature nbf by 31s -> rejected.
        let premature_31s = sign_offline_id_token(json!({
            "iss": ISSUER,
            "sub": "skew-subject",
            "aud": CLIENT_ID,
            "exp": now + 300,
            "nbf": now + 31,
            "nonce": "sample-nonce"
        }));
        assert_eq!(
            verify_id_token(&premature_31s, &keys, CLIENT_ID, Some("sample-nonce"))
                .err()
                .unwrap()
                .code,
            "chatgpt_login"
        );

        // Missing exp claim -> rejected.
        let missing_exp = sign_offline_id_token(json!({
            "iss": ISSUER,
            "sub": "skew-subject",
            "aud": CLIENT_ID,
            "nonce": "sample-nonce"
        }));
        assert_eq!(
            verify_id_token(&missing_exp, &keys, CLIENT_ID, Some("sample-nonce"))
                .err()
                .unwrap()
                .code,
            "chatgpt_login"
        );

        // Wrong azp -> rejected; multi-aud without azp -> rejected; multi-aud with matching azp -> ok.
        let wrong_azp = sign_offline_id_token(json!({
            "iss": ISSUER,
            "sub": "skew-subject",
            "aud": CLIENT_ID,
            "azp": "other_client",
            "exp": now + 300,
            "nonce": "sample-nonce"
        }));
        assert!(verify_id_token(&wrong_azp, &keys, CLIENT_ID, Some("sample-nonce")).is_err());

        let multi_aud_no_azp = sign_offline_id_token(json!({
            "iss": ISSUER,
            "sub": "skew-subject",
            "aud": [CLIENT_ID, "other_aud"],
            "exp": now + 300,
            "nonce": "sample-nonce"
        }));
        assert!(
            verify_id_token(&multi_aud_no_azp, &keys, CLIENT_ID, Some("sample-nonce")).is_err()
        );

        let multi_aud_ok_azp = sign_offline_id_token(json!({
            "iss": ISSUER,
            "sub": "skew-subject",
            "aud": [CLIENT_ID, "other_aud"],
            "azp": CLIENT_ID,
            "exp": now + 300,
            "nonce": "sample-nonce"
        }));
        assert!(
            verify_id_token(&multi_aud_ok_azp, &keys, CLIENT_ID, Some("sample-nonce")).is_ok()
        );
    }
}
