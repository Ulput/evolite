//! Restricted Dash Core RPC client. The wallet never delegates construction or signing.
use std::io::Read;
use std::path::Path;
use std::sync::{Arc, Weak};
use std::time::Duration;

use base64::{Engine, engine::general_purpose::STANDARD};
use evolite_api::{BudgetProposalRpcError as Error, ProposalRpcAuth};
use evolite_gov::GovernanceObject;
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use ureq::http::HeaderValue;
use url::Url;
use zeroize::Zeroizing;

const RESPONSE_LIMIT: u64 = 256 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(8);

#[cfg(test)]
impl super::GovernanceService {
    pub(crate) const RPC_REQUEST_TIMEOUT: Duration = REQUEST_TIMEOUT;
}

// Core v24.0.5, configure.ac and src/{clientversion,version}.h.
const CORE_VERSION: u32 = 240_005;
const PROTOCOL_VERSION: u32 = 70_242;

#[derive(Clone)]
pub(super) struct Client {
    endpoint: Url,
    auth: Arc<ProposalRpcAuth>,
}

impl Client {
    pub(super) fn new(
        endpoint: &str,
        auth: ProposalRpcAuth,
        remote_consent: Option<&str>,
    ) -> Result<Self, Error> {
        let (endpoint, local) = endpoint_url(endpoint, remote_consent == Some(endpoint))?;
        match &auth {
            ProposalRpcAuth::Basic { username, password } => {
                let user = username.expose();
                let pass = password.expose();
                if user.is_empty()
                    || pass.is_empty()
                    || user.contains(':')
                    || user.len() > 256
                    || pass.len() > 4096
                    || user.chars().chain(pass.chars()).any(char::is_control)
                {
                    return Err(Error::AuthFailed);
                }
            }
            ProposalRpcAuth::Cookie { path } => {
                if !local {
                    return Err(Error::ConsentRequired);
                }
                validate_cookie_path(Path::new(path.expose()))?;
            }
        }
        Ok(Self {
            endpoint,
            auth: Arc::new(auth),
        })
    }

    pub(super) fn host(&self) -> String {
        self.endpoint.origin().ascii_serialization()
    }

    pub(super) fn same_endpoint(&self, raw: &str, consent: Option<&str>) -> Result<(), Error> {
        let (url, _) = endpoint_url(raw, consent == Some(raw))?;
        if self.endpoint != url {
            return Err(Error::NotConfigured);
        }
        Ok(())
    }

    // Only the two read calls are allowed from the connection check.
    pub(super) async fn check(&self, minimum_height: u32) -> Result<(), Error> {
        let info: NetworkInfo = self.call("getnetworkinfo", json!([])).await?;
        if info.version < CORE_VERSION
            || info.version / 10_000 != CORE_VERSION / 10_000
            || info.protocolversion != PROTOCOL_VERSION
        {
            return Err(Error::Unsupported);
        }
        let chain: BlockchainInfo = self.call("getblockchaininfo", json!([])).await?;
        if chain.chain != "test" {
            return Err(Error::WrongNetwork);
        }
        if chain.initialblockdownload
            || chain.blocks != chain.headers
            || chain.blocks < minimum_height
            || chain.blocks == 0
        {
            return Err(Error::NotSynced);
        }
        Ok(())
    }

    pub(super) async fn submit(&self, object: &GovernanceObject) -> Result<(), Error> {
        let expected = display_hash(object.hash());
        // Core src/rpc/server.cpp strips the subcommand before gobject_submit handles params.
        let params = json!([
            "submit",
            "0",
            1,
            object.time,
            object.data_hex(),
            display_hash(object.collateral_hash)
        ]);
        let returned: String = self.call("gobject", params).await?;
        if returned != expected {
            return Err(Error::BadResponse);
        }
        Ok(())
    }

    async fn call<T: DeserializeOwned + Send + 'static>(
        &self,
        method: &'static str,
        params: Value,
    ) -> Result<T, Error> {
        self.call_with_timeout(method, params, REQUEST_TIMEOUT)
            .await
    }

    async fn call_with_timeout<T: DeserializeOwned + Send + 'static>(
        &self,
        method: &'static str,
        params: Value,
        timeout: Duration,
    ) -> Result<T, Error> {
        // A dropped future revokes queued work and cookie retries. No blocking
        // worker owns the session credentials while waiting for the server.
        let permit = Arc::new(());
        let request = Request {
            endpoint: self.endpoint.clone(),
            auth: Arc::downgrade(&self.auth),
            permit: Arc::downgrade(&permit),
        };
        let worker = tokio::task::spawn_blocking(move || request.send(method, params, timeout));
        let result = tokio::time::timeout(timeout, worker).await;
        drop(permit);
        result
            .map_err(|_| Error::Timeout)?
            .map_err(|_| Error::Unavailable)?
    }
}

struct Request {
    endpoint: Url,
    auth: Weak<ProposalRpcAuth>,
    permit: Weak<()>,
}

impl Request {
    fn active(&self) -> Result<(), Error> {
        self.permit.upgrade().map(|_| ()).ok_or(Error::Unavailable)
    }

    fn send<T: DeserializeOwned>(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<T, Error> {
        self.active()?;
        let mut id = [0_u8; 8];
        getrandom::fill(&mut id).map_err(|_| Error::Unavailable)?;
        let id = u64::from_le_bytes(id).to_string();
        let request = json!({
            "jsonrpc": "1.0", "id": id, "method": method, "params": params
        })
        .to_string();
        let config = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .http_status_as_error(false)
            .max_response_header_size(16 * 1024)
            .timeout_global(Some(timeout))
            .build();
        let agent = ureq::Agent::new_with_config(config);
        for attempt in 0..=1 {
            self.active()?;
            let auth = self.auth.upgrade().ok_or(Error::Unavailable)?;
            let cookie = matches!(auth.as_ref(), ProposalRpcAuth::Cookie { .. });
            let header = authorization(&auth)?;
            drop(auth);
            let pending = agent
                .post(self.endpoint.as_str())
                .header("Content-Type", "application/json")
                .header("Accept-Encoding", "identity")
                .header("Authorization", header);
            // Once inside send, a request may already be on the wire. The
            // socket deadline bounds that request, and cancellation forbids another.
            self.active()?;
            let mut response = pending.send(request.as_bytes()).map_err(http_error)?;
            self.active()?;
            let status = response.status().as_u16();
            match status {
                401 if attempt == 0 && cookie => {
                    // A restarted Core node generates a new cookie. Never replay on a timeout.
                    continue;
                }
                401 | 403 => return Err(Error::AuthFailed),
                // Core httprpc.cpp JSONErrorReply returns a JSON envelope on these errors.
                200 | 400 | 404 | 500 => {}
                300..=399 => return Err(Error::BadResponse),
                _ => return Err(Error::Unavailable),
            }
            let response = response
                .body_mut()
                .with_config()
                .limit(RESPONSE_LIMIT)
                .read_to_vec()
                .map_err(http_error)?;
            return decode(&response, &id, status);
        }
        Err(Error::AuthFailed)
    }
}

fn endpoint_url(raw: &str, remote_consent: bool) -> Result<(Url, bool), Error> {
    if raw.is_empty()
        || raw.len() > 2048
        || raw.contains(['@', '\\', '#', '?', '%'])
        || raw.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(Error::NotConfigured);
    }
    let raw = if raw.contains("://") {
        raw.to_owned()
    } else {
        format!("http://{raw}")
    };
    // Parse the original authority first. URL parsing alone turns abbreviated,
    // hexadecimal and integer IPv4 names into canonical loopback addresses.
    let (_, authority) = raw.split_once("://").ok_or(Error::NotConfigured)?;
    let authority = authority.strip_suffix('/').unwrap_or(authority);
    if authority.ends_with(':') || authority.contains('/') {
        return Err(Error::NotConfigured);
    }
    let authority = authority
        .parse::<ureq::http::uri::Authority>()
        .map_err(|_| Error::NotConfigured)?;
    let host = authority.host();
    let host = host
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(host);
    let local = host
        .parse::<std::net::IpAddr>()
        .is_ok_and(|ip| ip.is_loopback());
    let url = Url::parse(&raw).map_err(|_| Error::NotConfigured)?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port_or_known_default() == Some(0)
        || url.path() != "/"
    {
        return Err(Error::NotConfigured);
    }
    if !local && (url.scheme() != "https" || !remote_consent) {
        return Err(Error::ConsentRequired);
    }
    Ok((url, local))
}

fn validate_cookie_path(path: &Path) -> Result<(), Error> {
    if !path.is_absolute() || path.file_name() != Some(std::ffi::OsStr::new(".cookie")) {
        return Err(Error::AuthFailed);
    }
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};

        // Even a metadata lookup on a UNC path can contact a remote host.
        // Windows treats mixed separators as a UNC prefix, too.
        let mut parts = path.components();
        if !matches!(parts.next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)))
            || parts.next() != Some(Component::RootDir)
            || !path.as_os_str().as_encoded_bytes().ends_with(b".cookie")
        {
            return Err(Error::AuthFailed);
        }
    }
    #[cfg(not(windows))]
    if path.to_string_lossy().starts_with("\\\\") || path.to_string_lossy().starts_with("//") {
        return Err(Error::AuthFailed);
    }
    Ok(())
}

fn read_cookie(path: &Path) -> Result<Zeroizing<String>, Error> {
    validate_cookie_path(path)?;
    if !std::fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.len() <= 128) {
        return Err(Error::AuthFailed);
    }
    let mut secret = Zeroizing::new(String::with_capacity(129));
    std::fs::File::open(path)
        .and_then(|file| file.take(129).read_to_string(&mut secret))
        .map_err(|_| Error::AuthFailed)?;
    let len = secret.trim_end_matches(['\r', '\n']).len();
    secret.truncate(len);
    // Core src/rpc/request.cpp generates a 32-byte random credential in lowercase hex.
    if !secret
        .strip_prefix("__cookie__:")
        .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err(Error::AuthFailed);
    }
    Ok(secret)
}

fn authorization(auth: &ProposalRpcAuth) -> Result<HeaderValue, Error> {
    let pair = match auth {
        ProposalRpcAuth::Basic { username, password } => {
            let mut value = Zeroizing::new(String::with_capacity(
                username.expose().len() + 1 + password.expose().len(),
            ));
            value.push_str(username.expose());
            value.push(':');
            value.push_str(password.expose());
            value
        }
        ProposalRpcAuth::Cookie { path } => read_cookie(Path::new(path.expose()))?,
    };
    let mut encoded = Zeroizing::new(String::with_capacity(6 + pair.len().div_ceil(3) * 4));
    encoded.push_str("Basic ");
    STANDARD.encode_string(pair.as_bytes(), &mut encoded);
    let mut header = HeaderValue::from_bytes(encoded.as_bytes()).map_err(|_| Error::AuthFailed)?;
    header.set_sensitive(true);
    Ok(header)
}

fn http_error(error: ureq::Error) -> Error {
    match error {
        ureq::Error::Timeout(_) => Error::Timeout,
        ureq::Error::BodyExceedsLimit(_) | ureq::Error::TooManyRedirects => Error::BadResponse,
        _ => Error::Unavailable,
    }
}

#[derive(Deserialize)]
struct NetworkInfo {
    version: u32,
    protocolversion: u32,
}

#[derive(Deserialize)]
struct BlockchainInfo {
    chain: String,
    initialblockdownload: bool,
    blocks: u32,
    headers: u32,
}

#[derive(Deserialize)]
#[serde(bound(deserialize = "T: Deserialize<'de>"))]
struct Envelope<T> {
    id: String,
    #[serde(deserialize_with = "Option::deserialize")]
    result: Option<T>,
    #[serde(deserialize_with = "Option::deserialize")]
    error: Option<RpcFailure>,
}

#[derive(Deserialize)]
struct RpcFailure {
    code: i64,
    message: String,
}

fn decode<T: DeserializeOwned>(body: &[u8], id: &str, status: u16) -> Result<T, Error> {
    let response: Envelope<T> = serde_json::from_slice(body).map_err(|_| Error::BadResponse)?;
    if response.id != id {
        return Err(Error::BadResponse);
    }
    match (response.result, response.error) {
        (Some(result), None) if status == 200 => Ok(result),
        (None, Some(error)) => Err(error.classify()),
        _ => Err(Error::BadResponse),
    }
}

impl RpcFailure {
    fn classify(self) -> Error {
        let text = self.message.to_ascii_lowercase();
        match self.code {
            -32601 => Error::Unsupported,
            -10 | -28 => Error::NotSynced,
            _ if text.contains("must wait for client to sync") => Error::NotSynced,
            _ if text.contains("can't find collateral tx") || text.contains("txindex") => {
                Error::CollateralNotFound
            }
            -32600 | -32700 => Error::BadResponse,
            _ => Error::Rejected,
        }
    }
}

pub(super) fn display_hash(mut bytes: [u8; 32]) -> String {
    bytes.reverse();
    evolite_common::hex(&bytes)
}

#[cfg(test)]
mod tests;
