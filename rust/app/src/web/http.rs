//! Request routing and responses for the web front end.
//!
//! One fallback handler does the dispatch so that every route answers the same
//! JSON `{"error": "no such route"}` for a missing path *and* for a method the
//! path does not take -- the Python server matches path per method the same way,
//! so `POST /api/status` is a 404 and not a 405.

use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use axum::body::{Body, to_bytes};
use axum::extract::State;
use axum::http::{HeaderMap, Method, Request, Response, StatusCode};

use super::data::{
    CSP, FIX_SOURCES, INDEX_HTML, MAX_UPLOAD_BYTES, REQUEST_KINDS, REQUEST_KINDS_TEXT, commas,
    py_repr, split_targets, text_of,
};
use super::jobs;
use super::state::Server;

fn respond(
    status: u16,
    headers: Vec<(&'static str, String)>,
    body: Vec<u8>,
    is_head: bool,
) -> Response<Body> {
    let len = body.len();
    let mut builder = Response::builder()
        .status(status)
        .header("Content-Security-Policy", CSP)
        .header("Content-Length", len.to_string());
    for (key, value) in headers {
        builder = builder.header(key, value);
    }
    let out = if is_head {
        Body::empty()
    } else {
        Body::from(body)
    };
    builder
        .body(out)
        .unwrap_or_else(|_| Response::new(Body::empty()))
}

fn json_bytes(value: &serde_json::Value) -> Vec<u8> {
    serde_json::to_string_pretty(value)
        .unwrap_or_else(|_| "null".to_string())
        .into_bytes()
}

fn json_response(status: u16, value: &serde_json::Value, is_head: bool) -> Response<Body> {
    respond(
        status,
        vec![
            (
                "Content-Type",
                "application/json; charset=utf-8".to_string(),
            ),
            ("Cache-Control", "no-store".to_string()),
        ],
        json_bytes(value),
        is_head,
    )
}

fn text_response(
    status: u16,
    body: &str,
    content_type: &str,
    extra: Vec<(&'static str, String)>,
    is_head: bool,
) -> Response<Body> {
    let mut headers = vec![("Content-Type", content_type.to_string())];
    headers.extend(extra);
    respond(status, headers, body.as_bytes().to_vec(), is_head)
}

fn no_route(is_head: bool) -> Response<Body> {
    json_response(404, &serde_json::json!({"error": "no such route"}), is_head)
}

fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
                if let Ok(v) = u8::from_str_radix(hex, 16) {
                    out.push(v);
                    i += 3;
                } else {
                    out.push(b'%');
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The parsed query pairs, with Python `parse_qs`'s default of dropping blank
/// values, which is why `?path=` reads the same as no `path` at all.
pub fn parse_query(query: &str) -> Vec<(String, String)> {
    let mut pairs = Vec::new();
    for piece in query.split('&') {
        if piece.is_empty() {
            continue;
        }
        let (k, v) = match piece.split_once('=') {
            Some((k, v)) => (k, v),
            None => (piece, ""),
        };
        let key = percent_decode(k);
        let val = percent_decode(v);
        if val.is_empty() {
            continue;
        }
        pairs.push((key, val));
    }
    pairs
}

fn query_first(query: &str, key: &str) -> Option<String> {
    parse_query(query)
        .into_iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v)
}

fn authorised(srv: &Server, headers: &HeaderMap, query: &str, from_query: bool) -> bool {
    if srv.token.is_empty() {
        return true;
    }
    let mut given = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    if let Some(rest) = given.strip_prefix("Bearer ") {
        given = rest.to_string();
    }
    if from_query && let Some(token) = query_first(query, "token") {
        given = token;
    }
    given == srv.token
}

fn parse_body(raw: &[u8]) -> serde_json::Value {
    if raw.is_empty() {
        return serde_json::json!({});
    }
    match serde_json::from_slice::<serde_json::Value>(raw) {
        Ok(v) => v,
        Err(_) => serde_json::json!({}),
    }
}

pub async fn handle(State(srv): State<Arc<Server>>, req: Request<Body>) -> Response<Body> {
    let method = req.method().clone();
    let is_head = method == Method::HEAD;
    let uri = req.uri().clone();
    let path = uri.path().to_string();
    let query = uri.query().unwrap_or("").to_string();
    let headers = req.headers().clone();

    // The event stream is authorised from the query string; everything else from
    // the header.
    let from_query = path.ends_with("/events");
    if !authorised(&srv, &headers, &query, from_query) {
        return text_response(
            401,
            "a token is needed: send Authorization: Bearer <token>",
            "text/plain; charset=utf-8",
            vec![("WWW-Authenticate", "Bearer realm=\"zaku\"".to_string())],
            is_head,
        );
    }

    if method == Method::POST {
        let declared = headers
            .get("content-length")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<usize>().ok())
            .unwrap_or(0);
        if path == "/api/upload" && declared > MAX_UPLOAD_BYTES {
            let msg = format!(
                "that is {} bytes; the limit is {}",
                commas(declared),
                commas(MAX_UPLOAD_BYTES)
            );
            return json_response(413, &serde_json::json!({"error": msg}), false);
        }
        let limit = if path == "/api/upload" {
            MAX_UPLOAD_BYTES + 1
        } else {
            32 * 1024 * 1024
        };
        let raw = match to_bytes(req.into_body(), limit).await {
            Ok(bytes) => bytes.to_vec(),
            Err(_) => Vec::new(),
        };
        return handle_post(&srv, &path, &query, &raw).await;
    }

    match method {
        Method::GET | Method::HEAD => handle_get(&srv, &path, &query, is_head),
        _ => no_route(is_head),
    }
}

fn handle_get(srv: &Arc<Server>, path: &str, query: &str, is_head: bool) -> Response<Body> {
    match path {
        "/" | "/index.html" => static_response("index.html", is_head),
        "/api/status" => json_response(200, &srv.status(), is_head),
        "/api/check-folder" => {
            let raw = query_first(query, "path").unwrap_or_default();
            let raw = raw.trim();
            json_response(200, &srv.folder_answer(raw), is_head)
        }
        "/api/library" => {
            let entries = srv.library_entries();
            let answer = serde_json::json!({"count": entries.len(), "entries": entries});
            json_response(200, &answer, is_head)
        }
        "/api/jobs" => json_response(200, &srv.jobs_list(), is_head),
        "/api/fixes" => fixes_route(srv, query, is_head),
        _ if path.starts_with("/static/") => static_response(&path["/static/".len()..], is_head),
        _ if path.starts_with("/api/jobs/") => {
            let rest = &path["/api/jobs/".len()..];
            if let Some(id) = rest.strip_suffix("/events") {
                events_route(srv, id, is_head)
            } else {
                match srv.jobs.get(rest) {
                    Some(job) => json_response(200, &job.to_dict(), is_head),
                    None => {
                        json_response(404, &serde_json::json!({"error": "no such job"}), is_head)
                    }
                }
            }
        }
        _ => no_route(is_head),
    }
}

fn content_type_for(name: &str) -> String {
    let ext = name
        .rsplit('.')
        .next()
        .map(|e| e.to_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "html" | "htm" => "text/html; charset=utf-8".to_string(),
        "css" => "text/css; charset=utf-8".to_string(),
        "js" | "mjs" => "application/javascript; charset=utf-8".to_string(),
        "json" => "application/json".to_string(),
        "png" => "image/png".to_string(),
        "jpg" | "jpeg" => "image/jpeg".to_string(),
        "svg" => "image/svg+xml".to_string(),
        "ico" => "image/vnd.microsoft.icon".to_string(),
        "txt" => "text/plain; charset=utf-8".to_string(),
        _ => "application/octet-stream".to_string(),
    }
}

fn static_response(name: &str, is_head: bool) -> Response<Body> {
    if name.split(['/', '\\']).any(|part| part == "..")
        || name.starts_with('/')
        || name.contains('\\')
    {
        return respond(
            403,
            vec![("Content-Type", "text/plain".to_string())],
            b"no".to_vec(),
            is_head,
        );
    }
    let clean = name.strip_prefix("./").unwrap_or(name);
    if clean == "index.html" {
        return respond(
            200,
            vec![
                ("Content-Type", content_type_for(clean)),
                ("Cache-Control", "no-cache".to_string()),
            ],
            INDEX_HTML.to_vec(),
            is_head,
        );
    }
    respond(
        404,
        vec![("Content-Type", "text/plain".to_string())],
        b"not found".to_vec(),
        is_head,
    )
}

fn fixes_route(_srv: &Arc<Server>, query: &str, is_head: bool) -> Response<Body> {
    let game = query_first(query, "game").unwrap_or_default();
    let game = game.trim().to_string();
    let source = {
        let raw = query_first(query, "source").unwrap_or_default();
        if raw.trim().is_empty() {
            "lua".to_string()
        } else {
            raw.trim().to_lowercase()
        }
    };
    if game.is_empty() {
        return json_response(
            400,
            &serde_json::json!({"error": "a game is required: /api/fixes?game=<appid or name>"}),
            is_head,
        );
    }
    if !matches!(source.as_str(), "lua" | "ryuu" | "hvauto" | "crakfiles") {
        return json_response(
            400,
            &serde_json::json!({"error": format!(
                "no such fix source: {}. It is one of: lua, ryuu, hvauto, crakfiles",
                py_repr(&source)
            )}),
            is_head,
        );
    }
    let answer = fixes_lookup(&game, &source);
    json_response(200, &answer, is_head)
}

pub(crate) fn fixes_lookup(game: &str, source: &str) -> serde_json::Value {
    // The browse route runs `zaku fixes <game> --<source> --json --dry-run`
    // through the same front door the CLI uses, capturing its two streams.
    let mut argv: Vec<String> = vec!["fixes".to_string(), game.to_string(), "--json".to_string()];
    let option = FIX_SOURCES
        .iter()
        .find(|(id, _, _)| *id == source)
        .map(|(_, _, option)| *option)
        .unwrap_or("");
    if !option.is_empty() {
        argv.push(format!("--{option}"));
    }
    argv.push("--dry-run".to_string());
    let (code, out, err) = run_cli(&argv);
    let text = out.trim();
    let payload: serde_json::Value = if text.starts_with('{') {
        serde_json::from_str(text).unwrap_or_else(|_| serde_json::json!({}))
    } else {
        serde_json::json!({})
    };
    let empty = payload.as_object().map(|m| m.is_empty()).unwrap_or(true);
    if empty || payload.get("ok") == Some(&serde_json::Value::Bool(false)) {
        let err_text = err.trim().to_string();
        let from_payload = payload.get("error").and_then(|v| v.as_str()).unwrap_or("");
        let message = if !err_text.is_empty() {
            err_text
        } else if !from_payload.is_empty() {
            from_payload.to_string()
        } else {
            format!("`zaku fixes` exited {code}")
        };
        return serde_json::json!({"ok": false, "source": source, "error": message});
    }
    let label = FIX_SOURCES
        .iter()
        .find(|(id, _, _)| *id == source)
        .map(|(_, label, _)| (*label).to_string())
        .unwrap_or_else(|| source.to_string());
    let rows = fix_rows(&label, &payload);
    let usable = rows
        .iter()
        .filter(|row| {
            row.get("applicable")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false)
                && !truthy(row.get("obstacle"))
        })
        .count();
    let count = rows.len();
    let mut answer = serde_json::Map::new();
    answer.insert("ok".into(), serde_json::Value::Bool(true));
    answer.insert(
        "source".into(),
        serde_json::Value::String(source.to_string()),
    );
    answer.insert("label".into(), serde_json::Value::String(label));
    answer.insert("game".into(), or_empty(payload.get("game")));
    answer.insert("appid".into(), or_empty(payload.get("appid")));
    answer.insert("count".into(), serde_json::json!(count));
    answer.insert("usable".into(), serde_json::json!(usable));
    answer.insert("fixes".into(), serde_json::Value::Array(rows));
    serde_json::Value::Object(answer)
}

fn truthy(value: Option<&serde_json::Value>) -> bool {
    match value {
        None | Some(serde_json::Value::Null) => false,
        Some(serde_json::Value::Bool(b)) => *b,
        Some(serde_json::Value::Number(n)) => n.as_f64().is_some_and(|v| v != 0.0),
        Some(serde_json::Value::String(s)) => !s.is_empty(),
        Some(serde_json::Value::Array(a)) => !a.is_empty(),
        Some(serde_json::Value::Object(m)) => !m.is_empty(),
    }
}

fn or_empty(value: Option<&serde_json::Value>) -> serde_json::Value {
    match value {
        Some(v) if truthy(Some(v)) => v.clone(),
        _ => serde_json::Value::String(String::new()),
    }
}

fn fix_rows(label: &str, payload: &serde_json::Value) -> Vec<serde_json::Value> {
    let mut rows = Vec::new();
    let fixes = payload
        .get("fixes")
        .and_then(serde_json::Value::as_array)
        .cloned()
        .unwrap_or_default();
    for fix in fixes {
        let tags: Vec<serde_json::Value> = fix
            .get("tags")
            .and_then(serde_json::Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .map(|tag| {
                        tag.get("name")
                            .cloned()
                            .unwrap_or_else(|| serde_json::Value::String(String::new()))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let badges_source = match fix.get("badges") {
            Some(v) if truthy(Some(v)) => v.as_array().cloned().unwrap_or_default(),
            _ => tags,
        };
        let badges: Vec<serde_json::Value> = badges_source
            .into_iter()
            .filter(|b| truthy(Some(b)))
            .collect();
        let slots: Vec<serde_json::Value> = ["manifest", "fix"]
            .into_iter()
            .filter(|slot| truthy(fix.get(format!("has_{slot}").as_str())))
            .map(|slot| serde_json::Value::String(slot.to_string()))
            .collect();
        let applicable = match fix.get("applicable") {
            None => true,
            Some(v) => truthy(Some(v)),
        };
        let name = ["filename", "name", "title"]
            .iter()
            .find_map(|key| {
                let v = fix.get(*key);
                if truthy(v) { Some(text_of(v)) } else { None }
            })
            .unwrap_or_default();
        let build = fix
            .get("buildid")
            .filter(|v| truthy(Some(v)))
            .or_else(|| fix.get("title").filter(|v| truthy(Some(v))))
            .cloned()
            .unwrap_or_else(|| serde_json::Value::String(String::new()));
        let obstacle = fix
            .get("obstacle")
            .filter(|v| truthy(Some(v)))
            .or_else(|| fix.get("refusal").filter(|v| truthy(Some(v))))
            .cloned()
            .unwrap_or_else(|| serde_json::Value::String(String::new()));
        let mut row = serde_json::Map::new();
        row.insert("name".into(), serde_json::Value::String(name));
        row.insert("build".into(), build);
        row.insert("filename".into(), or_empty(fix.get("filename")));
        row.insert("size".into(), or_empty(fix.get("size")));
        row.insert(
            "host".into(),
            match fix.get("host") {
                Some(v) if truthy(Some(v)) => v.clone(),
                _ => serde_json::Value::String(label.to_string()),
            },
        );
        row.insert("badges".into(), serde_json::Value::Array(badges));
        row.insert("slots".into(), serde_json::Value::Array(slots));
        row.insert("applicable".into(), serde_json::Value::Bool(applicable));
        row.insert("obstacle".into(), obstacle);
        rows.push(serde_json::Value::Object(row));
    }
    rows
}

fn run_cli(args: &[String]) -> (i32, String, String) {
    let exe = match std::env::current_exe() {
        Ok(path) => path,
        Err(err) => return (2, String::new(), err.to_string()),
    };
    // SPAWNS: runs this zaku binary again for a CLI job
    match crate::units::common::no_window(Command::new(exe)).args(args).output() {
        Ok(output) => (
            output.status.code().unwrap_or(2),
            String::from_utf8_lossy(&output.stdout).into_owned(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        ),
        Err(err) => (2, String::new(), err.to_string()),
    }
}

async fn handle_post(srv: &Arc<Server>, path: &str, query: &str, raw: &[u8]) -> Response<Body> {
    let body = parse_body(raw);
    match path {
        "/api/targets" => {
            let text = text_of(body.get("text"));
            let targets = split_targets(&text);
            json_response(200, &serde_json::json!({"targets": targets}), false)
        }
        "/api/credential" => {
            let service = text_of(body.get("service")).trim().to_lowercase();
            let value = text_of(body.get("value"));
            if service.is_empty() {
                return json_response(
                    400,
                    &serde_json::json!({"error": "a service is required: lua, ryuu_cookie, ryuu_key, hubcap, upload"}),
                    false,
                );
            }
            match srv.store_credential(&service, &value) {
                Ok(answer) => json_response(201, &answer, false),
                Err(msg) => json_response(400, &serde_json::json!({"error": msg}), false),
            }
        }
        "/api/credential/clear" => {
            let service = text_of(body.get("service")).trim().to_lowercase();
            match srv.clear_credential(&service) {
                Ok(answer) => json_response(200, &answer, false),
                Err(msg) => json_response(400, &serde_json::json!({"error": msg}), false),
            }
        }
        "/api/credential/test" => {
            let service = text_of(body.get("service")).trim().to_lowercase();
            if !matches!(
                service.as_str(),
                "lua" | "ryuu_cookie" | "ryuu_key" | "hubcap" | "upload"
            ) {
                return json_response(
                    400,
                    &serde_json::json!({"error": srv.unknown_credential(&service)}),
                    false,
                );
            }
            json_response(200, &test_credential(srv, &service), false)
        }
        "/api/ryuu/request" => ryuu_request_route(&body),
        "/api/jobs" => start_job_route(srv, &body),
        "/api/jobs/clear" => json_response(
            200,
            &serde_json::json!({"cleared": srv.clear_finished()}),
            false,
        ),
        "/api/library" => {
            let raw_path = text_of(body.get("path"));
            match srv.add_library(&raw_path) {
                Ok(answer) => json_response(201, &answer, false),
                Err(msg) => json_response(400, &serde_json::json!({"error": msg}), false),
            }
        }
        "/api/upload" => {
            if raw.len() > MAX_UPLOAD_BYTES {
                return json_response(
                    413,
                    &serde_json::json!({"error": format!(
                        "that is {} bytes; the limit is {}",
                        commas(raw.len()),
                        commas(MAX_UPLOAD_BYTES)
                    )}),
                    false,
                );
            }
            let name = query_first(query, "name").unwrap_or_default();
            match srv.upload(raw, &name) {
                Ok(answer) => json_response(201, &answer, false),
                Err(msg) => json_response(400, &serde_json::json!({"error": msg}), false),
            }
        }
        _ if path.starts_with("/api/jobs/") && path.ends_with("/cancel") => {
            let id = &path["/api/jobs/".len()..path.len() - "/cancel".len()];
            let cancelled = srv.jobs.cancel(id);
            json_response(
                if cancelled { 202 } else { 409 },
                &serde_json::json!({"cancelled": cancelled}),
                false,
            )
        }
        _ => no_route(false),
    }
}

fn ryuu_request_route(body: &serde_json::Value) -> Response<Body> {
    let game = text_of(body.get("game")).trim().to_string();
    let kind = text_of(body.get("request")).trim().to_lowercase();
    let branch = text_of(body.get("branch")).trim().to_string();
    if game.is_empty() {
        return json_response(
            400,
            &serde_json::json!({"error": "a game is required: POST {game, request, branch?}"}),
            false,
        );
    }
    if !REQUEST_KINDS.contains(&kind.as_str()) {
        return json_response(
            400,
            &serde_json::json!({"error": format!(
                "no such request: {}. It is one of: {}",
                py_repr(&kind),
                REQUEST_KINDS_TEXT
            )}),
            false,
        );
    }
    if kind == "branch" && branch.is_empty() {
        return json_response(
            400,
            &serde_json::json!({"error": "a branch ask needs a branch name: POST {game, request: \"branch\", branch: NAME}"}),
            false,
        );
    }
    let payload = ryuu_request_answer(&game, &kind, &branch);
    json_response(200, &payload, false)
}

pub(crate) fn ryuu_request_answer(game: &str, kind: &str, branch: &str) -> serde_json::Value {
    let mut argv: Vec<String> = vec![
        "fixes".to_string(),
        game.to_string(),
        "--ryuu".to_string(),
        "--ryuu-request".to_string(),
        kind.to_string(),
        "--json".to_string(),
    ];
    if !branch.trim().is_empty() {
        argv.push("--ryuu-branch".to_string());
        argv.push(branch.trim().to_string());
    }
    let (code, out, err) = run_cli(&argv);
    let text = out.trim();
    let payload: serde_json::Value = if text.starts_with('{') {
        serde_json::from_str(text).unwrap_or_else(|_| serde_json::json!({}))
    } else {
        serde_json::json!({})
    };
    let empty = payload.as_object().map(|m| m.is_empty()).unwrap_or(true);
    if empty {
        let said = err.trim().to_string();
        let message = if !said.is_empty() {
            said
        } else {
            format!("`zaku fixes` exited {code}")
        };
        return serde_json::json!({"ok": false, "request": kind, "error": message});
    }
    payload
}

fn http_get(
    url: &str,
    headers: &[(String, String)],
    timeout: i64,
) -> Result<(i64, Vec<u8>), String> {
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    let mut config = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .tls_config(tls);
    if timeout > 0 {
        config = config.timeout_global(Some(Duration::from_secs(timeout as u64)));
    }
    let agent: ureq::Agent = config.build().into();
    let mut builder = ureq::http::Request::builder()
        .method(ureq::http::Method::GET)
        .uri(url);
    for (name, value) in headers {
        builder = builder.header(name.as_str(), value.as_str());
    }
    let request = builder.body(Vec::new()).map_err(|e| e.to_string())?;
    let mut response = agent.run(request).map_err(|e| e.to_string())?;
    let status = i64::from(response.status().as_u16());
    let body = response
        .body_mut()
        .read_to_vec()
        .map_err(|e| e.to_string())?;
    Ok((status, body))
}

fn looks_like_html(body: &[u8]) -> bool {
    let head = body[..body.len().min(256)]
        .iter()
        .copied()
        .skip_while(|b| b.is_ascii_whitespace())
        .collect::<Vec<u8>>()
        .iter()
        .map(|b| b.to_ascii_lowercase())
        .collect::<Vec<u8>>();
    head.starts_with(b"<!doctype") || head.starts_with(b"<html")
}

pub(crate) fn test_credential(srv: &Server, service: &str) -> serde_json::Value {
    let (ok, detail) = match service {
        "lua" => {
            let token = srv.lua_token();
            match luatoolsauth_rs::port::check_token(token) {
                Ok(v) => (
                    v.get("ok")
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(false),
                    v.get("detail")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                ),
                Err(err) => (false, err),
            }
        }
        "ryuu_cookie" | "ryuu_key" => {
            let cookie = if service == "ryuu_cookie" {
                srv.ryuu_cookie()
            } else {
                String::new()
            };
            let key = if service == "ryuu_key" {
                srv.ryuu_key()
            } else {
                String::new()
            };
            if cookie.trim().is_empty() && key.trim().is_empty() {
                (
                    false,
                    "no Ryuu credential is stored, so there is nothing to ask".to_string(),
                )
            } else {
                let mut headers = vec![(
                    "User-Agent".to_string(),
                    "zaku/1 (+https://localhost)".to_string(),
                )];
                if !cookie.trim().is_empty() {
                    headers.push(("Cookie".to_string(), format!("session={}", cookie.trim())));
                }
                if !key.trim().is_empty() {
                    headers.push(("X-Auth-Key".to_string(), key.trim().to_string()));
                }
                let url = "https://generator.ryuu.lol/api/download/1";
                match http_get(url, &headers, 25) {
                    Err(reason) => (
                        false,
                        format!("could not reach https://generator.ryuu.lol: {reason}"),
                    ),
                    Ok((status, body)) => {
                        let said = serde_json::from_slice::<serde_json::Value>(&body)
                            .ok()
                            .and_then(|v| v.get("error").and_then(|e| e.as_str()).map(String::from))
                            .unwrap_or_default();
                        if status == 200 || status == 404 {
                            (
                                true,
                                format!(
                                    "the archive gate opened (HTTP {status}{})",
                                    if said.is_empty() {
                                        String::new()
                                    } else {
                                        format!(": {said}")
                                    }
                                ),
                            )
                        } else {
                            (
                                false,
                                format!(
                                    "refused: HTTP {status}{}",
                                    if said.is_empty() {
                                        String::new()
                                    } else {
                                        format!(" {said}")
                                    }
                                ),
                            )
                        }
                    }
                }
            }
        }
        "hubcap" => {
            let key = srv.hubcap_key();
            if key.is_empty() {
                (
                    false,
                    "no Hubcap key is set, so there is nothing to ask".to_string(),
                )
            } else {
                let headers = vec![
                    (
                        "User-Agent".to_string(),
                        "zaku/1 (+https://localhost)".to_string(),
                    ),
                    ("Authorization".to_string(), format!("Bearer {key}")),
                ];
                match http_get("https://hubcapmanifest.com/api/v1/user/stats", &headers, 30) {
                    Err(_) => (
                        false,
                        "could not reach https://hubcapmanifest.com/api/v1".to_string(),
                    ),
                    Ok((_, body)) if looks_like_html(&body) => (
                        false,
                        "Hubcap answered a web page rather than JSON, which is Cloudflare rather than the API"
                            .to_string(),
                    ),
                    Ok((status, body)) => {
                        let mut data = serde_json::from_slice::<serde_json::Value>(&body)
                            .ok()
                            .and_then(|v| v.as_object().cloned())
                            .unwrap_or_default();
                        if status == 200 {
                            let used = data.remove("daily_usage");
                            let limit = data.remove("daily_limit");
                            if used.as_ref().map(|v| v.is_null()).unwrap_or(true)
                                && limit.as_ref().map(|v| v.is_null()).unwrap_or(true)
                            {
                                (true, "the key is accepted".to_string())
                            } else {
                                let show = |v: Option<serde_json::Value>| match v {
                                    Some(val) if !val.is_null() => text_of(Some(&val)),
                                    _ => "?".to_string(),
                                };
                                (
                                    true,
                                    format!(
                                        "accepted; today {}/{}",
                                        show(used),
                                        show(limit)
                                    ),
                                )
                            }
                        } else {
                            let said = ["detail", "error"]
                                .iter()
                                .find_map(|k| {
                                    let v = data.get(*k);
                                    if truthy(v) {
                                        Some(text_of(v))
                                    } else {
                                        None
                                    }
                                })
                                .unwrap_or_default();
                            (
                                false,
                                format!(
                                    "refused: HTTP {status}{}",
                                    if said.is_empty() {
                                        String::new()
                                    } else {
                                        format!(" {said}")
                                    }
                                ),
                            )
                        }
                    }
                }
            }
        }
        "upload" => {
            let token = srv.upload_token();
            match upload_rs::port::check_token(token, None, 20) {
                Ok(v) => (
                    v.get("ok")
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(false),
                    v.get("detail")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                ),
                Err(err) => (false, err),
            }
        }
        _ => (false, format!("no probe for {service}")),
    };
    serde_json::json!({"service": service, "ok": ok, "detail": detail})
}

fn events_route(srv: &Arc<Server>, id: &str, is_head: bool) -> Response<Body> {
    let Some(job) = srv.jobs.get(id) else {
        return json_response(404, &serde_json::json!({"error": "no such job"}), is_head);
    };
    if is_head {
        return respond(
            200,
            vec![
                (
                    "Content-Type",
                    "text/event-stream; charset=utf-8".to_string(),
                ),
                ("Cache-Control", "no-store".to_string()),
                ("Connection", "keep-alive".to_string()),
            ],
            Vec::new(),
            true,
        );
    }
    let stream = futures_util::stream::unfold(
        (job, serde_json::Value::Null, false),
        |(job, last, done)| async move {
            if done {
                return None;
            }
            let mut last = last;
            loop {
                let state = job.to_dict();
                if state != last {
                    let terminal = matches!(
                        state.get("state").and_then(|v| v.as_str()),
                        Some("done" | "failed" | "cancelled")
                    );
                    let line = format!(
                        "data: {}\n\n",
                        serde_json::to_string(&state).unwrap_or_else(|_| "{}".to_string())
                    );
                    last = state;
                    return Some((Ok::<String, std::io::Error>(line), (job, last, terminal)));
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        },
    );
    Response::builder()
        .status(200)
        .header("Content-Security-Policy", CSP)
        .header("Content-Type", "text/event-stream; charset=utf-8")
        .header("Cache-Control", "no-store")
        .header("Connection", "keep-alive")
        .body(Body::from_stream(stream))
        .unwrap_or_else(|_| json_response(500, &serde_json::json!({"error": "stream"}), false))
}

fn start_job_route(srv: &Arc<Server>, body: &serde_json::Value) -> Response<Body> {
    let kind = text_of(body.get("kind"));
    if !jobs::KINDS.contains(&kind.as_str()) {
        return json_response(
            400,
            &serde_json::json!({"error": format!(
                "no such thing to run: {}. It is one of: {}.",
                py_repr(&kind),
                jobs::KINDS.join(", ")
            )}),
            false,
        );
    }
    let options = match body.get("options") {
        Some(value) if !value.is_null() => value.clone(),
        _ => serde_json::json!({}),
    };
    if let Some(serde_json::Value::Array(items)) = body.get("targets")
        && !items.is_empty()
    {
        let mut started = Vec::new();
        for item in items {
            let target = target_text(item);
            match srv.start_job(&kind, &target, &options) {
                Ok(job) => started.push(job),
                Err((status, message)) => {
                    return json_response(status, &serde_json::json!({"error": message}), false);
                }
            }
        }
        return json_response(
            202,
            &serde_json::json!({
                "started": started.len(),
                "max_running": srv.max_running,
                "jobs": started,
            }),
            false,
        );
    }
    let target = target_text(body.get("target").unwrap_or(&serde_json::Value::Null));
    match srv.start_job(&kind, &target, &options) {
        Ok(job) => json_response(202, &job, false),
        Err((status, message)) => {
            json_response(status, &serde_json::json!({"error": message}), false)
        }
    }
}

/// Python `str(value or "")` for the values a job body carries.
fn target_text(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::Null => String::new(),
        serde_json::Value::Bool(true) => "True".to_string(),
        serde_json::Value::Bool(false) => String::new(),
        other => text_of(Some(other)),
    }
}

/// Kept so the HTTP status constants are typed where they are used.
#[allow(dead_code)]
fn status_code(n: u16) -> StatusCode {
    StatusCode::from_u16(n).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR)
}
