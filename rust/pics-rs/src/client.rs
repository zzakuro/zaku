//! Anonymous WebSocket PICS client.
//!
//! Wire flow (same messages as ValvePython `steam`/SteamKit2):
//! 1. `wss://<cm>/cmsocket/` (endpoints from ISteamDirectory `GetCMListForConnect`)
//! 2. `ClientLogon` (5514) with an anonymous SteamID and `CMsgClientLogon`
//! 3. `ClientLogOff` (706) on the way out, then a clean WebSocket close
//! 4. `ClientPICSProductInfoRequest` (8903) as a job; accumulate
//!    `ClientPICSProductInfoResponse` (8904) chunks until `response_pending` is false.

use crate::PicsError;
use crate::proto::{
    ANON_STEAM_ID, ClientHello, ClientLogon, ClientLogonResponse, EMSG_CLIENT_HELLO,
    EMSG_CLIENT_LOG_OFF, EMSG_CLIENT_LOGON, EMSG_CLIENT_LOGON_RESPONSE,
    EMSG_CLIENT_PICS_PRODUCT_INFO_REQUEST, EMSG_CLIENT_PICS_PRODUCT_INFO_RESPONSE, EMSG_MULTI,
    MultiMessage, Packet, PicsProductInfoRequest, PicsProductInfoResponse, ProtoHeader,
    decode_packet, encode_packet,
};
use crate::vdf::{PicsAnswer, VdfValue, parse_app_buffer, public_body, render};
use futures_util::{SinkExt, StreamExt};
use std::collections::VecDeque;
use std::time::Duration;
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

/// The 60-second timeout the Python route uses for one PICS request.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(60);

type Ws = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

/// Identity the CM assigns on logon; every later message must carry it.
#[derive(Debug, Clone, Copy)]
struct Session {
    steamid: u64,
    client_sessionid: i32,
}

const CM_LIST_URL: &str = "https://api.steampowered.com/ISteamDirectory/GetCMListForConnect/v1/?cellid=0&realm=steamglobal";

const JOB_ID: u64 = 1;

fn refused(message: impl Into<String>) -> PicsError {
    PicsError::Refused(message.into())
}

fn login_refused(reason: impl std::fmt::Display) -> PicsError {
    refused(format!("anonymous PICS login failed: {reason}"))
}

/// One anonymous PICS request with the default 60-second timeout, rendered as
/// `app_info_print` output.
pub async fn fetch_text(appid: i64) -> Result<String, PicsError> {
    fetch_text_with_timeout(appid, DEFAULT_TIMEOUT).await
}

/// `fetch_text` with an explicit timeout for the whole exchange.
pub async fn fetch_text_with_timeout(appid: i64, timeout: Duration) -> Result<String, PicsError> {
    if appid <= 0 {
        return Err(PicsError::InvalidAppId(appid));
    }
    let deadline = Instant::now() + timeout;
    let request_timeout = timeout;
    let endpoints = tokio::task::spawn_blocking(move || cm_websocket_endpoints(request_timeout))
        .await
        .map_err(|error| login_refused(format!("CM directory lookup task failed: {error}")))?
        .map_err(login_refused)?;

    let mut last_error = String::from("no Steam CM endpoint was tried");
    for endpoint in endpoints.iter().take(8) {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            last_error = format!("timed out before connecting to {endpoint}");
            break;
        }
        match tokio::time::timeout(remaining, connect_async(endpoint.as_str())).await {
            Err(_) => {
                last_error = format!("timed out connecting to {endpoint}");
            }
            Ok(Err(error)) => {
                last_error = format!("{endpoint}: {error}");
            }
            Ok(Ok((socket, _response))) => {
                return run_session(socket, appid, deadline).await;
            }
        }
    }
    Err(login_refused(last_error))
}

/// Fetch one app's PICS info from a specific WebSocket endpoint (used by tests
/// with a loopback mock CM; production calls use `fetch_text`).
pub async fn fetch_text_from(
    endpoint: &str,
    appid: i64,
    timeout: Duration,
) -> Result<String, PicsError> {
    if appid <= 0 {
        return Err(PicsError::InvalidAppId(appid));
    }
    let deadline = Instant::now() + timeout;
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err(login_refused(format!("timed out connecting to {endpoint}")));
    }
    let (socket, _response) = match tokio::time::timeout(remaining, connect_async(endpoint)).await {
        Err(_) => {
            return Err(login_refused(format!("timed out connecting to {endpoint}")));
        }
        Ok(Err(error)) => return Err(login_refused(error)),
        Ok(Ok(pair)) => pair,
    };
    run_session(socket, appid, deadline).await
}

/// Blocking wrapper around `fetch_text` for synchronous callers.
pub fn fetch_text_blocking(appid: i64) -> Result<String, PicsError> {
    fetch_text_blocking_with_timeout(appid, DEFAULT_TIMEOUT)
}

/// Blocking wrapper around `fetch_text_with_timeout`.
pub fn fetch_text_blocking_with_timeout(
    appid: i64,
    timeout: Duration,
) -> Result<String, PicsError> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| refused(format!("could not start async runtime: {error}")))?;
    runtime.block_on(fetch_text_with_timeout(appid, timeout))
}

/// Ask Steam Directory for websocket CM endpoints, as `wss://host:port/cmsocket/`.
fn cm_websocket_endpoints(timeout: Duration) -> Result<Vec<String>, String> {
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .tls_config(tls)
        .build();
    let agent: ureq::Agent = config.into();
    let mut response = agent
        .get(CM_LIST_URL)
        .call()
        .map_err(|error| format!("Steam Directory request failed: {error}"))?;
    let body = response
        .body_mut()
        .read_to_string()
        .map_err(|error| format!("Steam Directory response unreadable: {error}"))?;
    let json: serde_json::Value = serde_json::from_str(&body)
        .map_err(|error| format!("Steam Directory response is not JSON: {error}"))?;
    let list = json
        .get("response")
        .and_then(|response| response.get("serverlist"))
        .and_then(|list| list.as_array())
        .ok_or_else(|| "Steam Directory response has no serverlist".to_string())?;

    let mut endpoints: Vec<String> = Vec::new();
    for entry in list {
        let kind = entry
            .get("type")
            .and_then(|kind| kind.as_str())
            .unwrap_or("");
        if kind != "websockets" && kind != "china" {
            continue;
        }
        if let Some(endpoint) = entry.get("endpoint").and_then(|value| value.as_str()) {
            let url = format!("wss://{endpoint}/cmsocket/");
            if !endpoints.contains(&url) {
                endpoints.push(url);
            }
        }
    }
    if endpoints.is_empty() {
        return Err("Steam Directory returned no websocket CM endpoints".into());
    }
    Ok(endpoints)
}

async fn run_session(mut socket: Ws, appid: i64, deadline: Instant) -> Result<String, PicsError> {
    // SteamKit2 sends ClientHello on a fresh connection before logon.
    let hello_packet = encode_packet(
        EMSG_CLIENT_HELLO,
        &ProtoHeader::default(),
        &ClientHello::anonymous().encode(),
    );
    if let Err(reason) = send_packet(&mut socket, &hello_packet, deadline).await {
        close_quietly(&mut socket).await;
        return Err(login_refused(reason));
    }
    let login_header = ProtoHeader {
        steamid: Some(ANON_STEAM_ID),
        ..ProtoHeader::default()
    };
    let login_packet = encode_packet(
        EMSG_CLIENT_LOGON,
        &login_header,
        &ClientLogon::anonymous().encode(),
    );
    if let Err(reason) = send_packet(&mut socket, &login_packet, deadline).await {
        close_quietly(&mut socket).await;
        return Err(login_refused(reason));
    }

    let mut pending: VecDeque<Packet> = VecDeque::new();
    let (logon_eresult, session) = loop {
        let packet = match next_protocol_packet(&mut socket, deadline, &mut pending).await {
            Ok(packet) => packet,
            Err(reason) => {
                close_quietly(&mut socket).await;
                return Err(login_refused(reason));
            }
        };
        if packet.emsg != EMSG_CLIENT_LOGON_RESPONSE {
            continue;
        }
        match ClientLogonResponse::decode(&packet.body) {
            Ok(response) => {
                let session = Session {
                    steamid: packet.header.steamid.unwrap_or(ANON_STEAM_ID),
                    client_sessionid: packet.header.client_sessionid.unwrap_or(0),
                };
                break (response.eresult, session);
            }
            Err(reason) => {
                close_quietly(&mut socket).await;
                return Err(login_refused(reason));
            }
        }
    };

    if logon_eresult != 1 {
        close_quietly(&mut socket).await;
        return Err(login_refused(format!("eresult {logon_eresult}")));
    }

    let outcome = request_product_info(&mut socket, appid, deadline, session, &mut pending).await;
    logout(&mut socket, session).await;
    outcome
}

async fn request_product_info(
    socket: &mut Ws,
    appid: i64,
    deadline: Instant,
    session: Session,
    pending: &mut VecDeque<Packet>,
) -> Result<String, PicsError> {
    let fail = |reason: String| refused(format!("PICS request for {appid} failed: {reason}"));
    let request = PicsProductInfoRequest::for_app(appid as u32);
    let header = ProtoHeader {
        steamid: Some(session.steamid),
        client_sessionid: Some(session.client_sessionid),
        jobid_source: Some(JOB_ID),
        ..ProtoHeader::default()
    };
    let packet = encode_packet(
        EMSG_CLIENT_PICS_PRODUCT_INFO_REQUEST,
        &header,
        &request.encode(),
    );
    if let Err(reason) = send_packet(socket, &packet, deadline).await {
        return Err(fail(reason));
    }

    let mut answer = PicsAnswer::default();
    loop {
        let packet = match next_protocol_packet(socket, deadline, pending).await {
            Ok(packet) => packet,
            Err(reason) => return Err(fail(reason)),
        };
        if packet.emsg != EMSG_CLIENT_PICS_PRODUCT_INFO_RESPONSE {
            continue;
        }
        let job_matches = match packet.header.jobid_target {
            Some(target) => target == JOB_ID,
            None => true,
        };
        if !job_matches {
            continue;
        }
        let response = match PicsProductInfoResponse::decode(&packet.body) {
            Ok(response) => response,
            Err(reason) => return Err(fail(reason)),
        };
        for info in &response.apps {
            let body = match app_body(info) {
                Ok(body) => body,
                Err(reason) => return Err(fail(reason)),
            };
            answer.apps.insert(info.appid, body);
        }
        if !response.response_pending {
            break;
        }
    }

    let body = public_body(&answer, appid as u32)?;
    Ok(render(&body, appid))
}

/// The app body with the private response keys appended, as ValvePython's
/// `get_product_info` builds it before `_public_body` filters them out.
fn app_body(info: &crate::proto::PicsAppInfo) -> Result<VdfValue, String> {
    let mut body = if info.buffer.is_empty() {
        VdfValue::map()
    } else {
        parse_app_buffer(&info.buffer, info.appid)?
    };
    if body.as_map().is_none() {
        return Err("app info buffer did not contain a KeyValues block".into());
    }
    body.insert("_missing_token", VdfValue::Bool(info.missing_token));
    body.insert(
        "_change_number",
        VdfValue::Str(info.change_number.to_string()),
    );
    let sha: String = info.sha.iter().map(|byte| format!("{byte:02x}")).collect();
    body.insert("_sha", VdfValue::Str(sha));
    body.insert("_size", VdfValue::Str(info.size.to_string()));
    Ok(body)
}

async fn send_packet(socket: &mut Ws, bytes: &[u8], deadline: Instant) -> Result<(), String> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err("timed out".into());
    }
    match tokio::time::timeout(remaining, socket.send(Message::binary(bytes.to_vec()))).await {
        Err(_) => Err("timed out".into()),
        Ok(Err(error)) => Err(error.to_string()),
        Ok(Ok(())) => Ok(()),
    }
}

/// Read the next logical Steam packet, unwrapping `CMsgMulti` containers.
async fn next_protocol_packet(
    socket: &mut Ws,
    deadline: Instant,
    pending: &mut VecDeque<Packet>,
) -> Result<Packet, String> {
    loop {
        let packet = match pending.pop_front() {
            Some(packet) => packet,
            None => read_packet(socket, deadline).await?,
        };
        if packet.emsg != EMSG_MULTI {
            return Ok(packet);
        }
        let multi = MultiMessage::decode(&packet.body)?;
        let nested = multi.unpack()?;
        pending.extend(nested);
    }
}

async fn read_packet(socket: &mut Ws, deadline: Instant) -> Result<Packet, String> {
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err("timed out".into());
        }
        match tokio::time::timeout(remaining, socket.next()).await {
            Err(_) => return Err("timed out".into()),
            Ok(None) => return Err("connection closed".into()),
            Ok(Some(Err(error))) => return Err(error.to_string()),
            Ok(Some(Ok(Message::Binary(bytes)))) => return decode_packet(bytes.as_ref()),
            Ok(Some(Ok(Message::Text(_)))) => {
                return Err("unexpected text websocket message".into());
            }
            Ok(Some(Ok(Message::Ping(payload)))) => {
                let rest = deadline.saturating_duration_since(Instant::now());
                let _ = tokio::time::timeout(rest, socket.send(Message::Pong(payload))).await;
                continue;
            }
            Ok(Some(Ok(Message::Pong(_)))) | Ok(Some(Ok(Message::Frame(_)))) => continue,
            Ok(Some(Ok(Message::Close(_)))) => return Err("connection closed".into()),
        }
    }
}

async fn logout(socket: &mut Ws, session: Session) {
    let header = ProtoHeader {
        steamid: Some(session.steamid),
        client_sessionid: Some(session.client_sessionid),
        ..ProtoHeader::default()
    };
    let packet = encode_packet(EMSG_CLIENT_LOG_OFF, &header, &[]);
    let _ = tokio::time::timeout(Duration::from_secs(2), async {
        if socket.send(Message::binary(packet)).await.is_ok() {
            let _ = socket.close(None).await;
        }
    })
    .await;
}

async fn close_quietly(socket: &mut Ws) {
    let _ = tokio::time::timeout(Duration::from_secs(1), socket.close(None)).await;
}
