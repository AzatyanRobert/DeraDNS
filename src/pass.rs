use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use url::Url;

const FN_BUILTIN: &str = "https://functions.yandexcloud.net/d4e70okl1dgjekkjj5gr";
const MIN_LEFT_SECS: i64 = 3600;
const DENIED_RETRY_MS: i64 = 6 * 60 * 60 * 1000;
const POW_MAX_BITS: u32 = 28;
const PROBE_REQUEST: &[u8] =
    b"CONNECT comss-probe.invalid:443 HTTP/1.1\r\nHost: comss-probe.invalid:443\r\n\r\n";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Health {
    Unknown,
    Ok,
    Pending,
    Problem,
}

#[derive(Debug, Clone)]
pub struct NodeState {
    pub at: i64,
    pub ok: bool,
    pub code: u16,
    pub error: Option<String>,
    pub next_at: i64,
    pub ag: Option<String>,
}

#[derive(Debug, Clone)]
struct Ticket {
    ticket: String,
    kind: String,
    until: i64,
    refresh_after: i64,
    got_at: i64,
    pay_key: String,
}

#[derive(Default)]
struct DenialState {
    denied: String,
    last_ticket: Option<(i64, i32, Option<String>)>,
    retry_at: i64,
    fails: i32,
}

struct PassState {
    node_states: Mutex<HashMap<String, NodeState>>,
    node_fail_runs: Mutex<HashMap<String, i32>>,
    proxy_fail_runs: Mutex<HashMap<String, i32>>,
    denial: Mutex<DenialState>,
    busy: AtomicBool,
    probing: AtomicBool,
    last_probe_push: Mutex<i64>,
}

fn state() -> &'static PassState {
    static STATE: OnceLock<PassState> = OnceLock::new();
    STATE.get_or_init(|| PassState {
        node_states: Mutex::new(HashMap::new()),
        node_fail_runs: Mutex::new(HashMap::new()),
        proxy_fail_runs: Mutex::new(HashMap::new()),
        denial: Mutex::new(DenialState::default()),
        busy: AtomicBool::new(false),
        probing: AtomicBool::new(false),
        last_probe_push: Mutex::new(0),
    })
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

fn ticket_path() -> std::path::PathBuf {
    crate::settings::data_path("pass-ticket.json")
}

fn now_ms() -> i64 {
    crate::settings::now_unix_ms()
}

fn read_ticket() -> Option<Ticket> {
    let map: Map<String, Value> = crate::settings::read_json(&ticket_path());
    let ticket = map.get("ticket").and_then(Value::as_str)?.to_string();
    let number = |key: &str, default: i64| -> i64 {
        map.get(key)
            .and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|n| n as i64)))
            .unwrap_or(default)
    };
    Some(Ticket {
        ticket,
        kind: map
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("?")
            .to_string(),
        until: number("until", 0),
        refresh_after: number("refreshAfter", 43200),
        got_at: number("gotAt", 0),
        pay_key: map
            .get("payKey")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
    })
}

fn write_ticket(ticket: Option<&Ticket>) {
    let path = ticket_path();
    match ticket {
        None => {
            let _ = std::fs::remove_file(path);
        }
        Some(t) => {
            let mut map = Map::new();
            map.insert("ticket".to_string(), Value::String(t.ticket.clone()));
            map.insert("kind".to_string(), Value::String(t.kind.clone()));
            map.insert("until".to_string(), Value::Number(t.until.into()));
            map.insert(
                "refreshAfter".to_string(),
                Value::Number(t.refresh_after.into()),
            );
            map.insert("gotAt".to_string(), Value::Number(t.got_at.into()));
            map.insert("payKey".to_string(), Value::String(t.pay_key.clone()));
            let _ = crate::settings::write_json(&path, &map);
        }
    }
}

pub fn invalidate(_reason: &str) {
    if let Some(mut ticket) = read_ticket() {
        ticket.got_at = 0;
        write_ticket(Some(&ticket));
    }
    let mut denial = lock(&state().denial);
    denial.denied.clear();
    denial.retry_at = 0;
}

pub fn fail_run(node_id: &str) -> i32 {
    lock(&state().node_fail_runs)
        .get(node_id)
        .copied()
        .unwrap_or(0)
}

pub fn proxy_fail_run(node_id: &str) -> i32 {
    lock(&state().proxy_fail_runs)
        .get(node_id)
        .copied()
        .unwrap_or(0)
}

pub fn reset_proxy_fail_run(node_id: &str) {
    lock(&state().proxy_fail_runs).insert(node_id.to_string(), 0);
}

pub fn note_proxy_fail(node_id: &str) {
    let mut runs = lock(&state().proxy_fail_runs);
    let next = runs
        .get(node_id)
        .copied()
        .map(|v| (v + 1).max(2))
        .unwrap_or(2);
    runs.insert(node_id.to_string(), next);
}

pub fn node_state(node_id: &str) -> Option<NodeState> {
    lock(&state().node_states).get(node_id).cloned()
}

pub fn has_other_ok_node(
    exclude_id: &str,
    max_age_ms: i64,
) -> Option<&'static crate::nodes::AppNode> {
    let now = now_ms();
    let states = lock(&state().node_states);
    crate::nodes::all().iter().find(|node| {
        node.id != exclude_id
            && states
                .get(node.id)
                .map(|s| s.ok && now - s.at < max_age_ms)
                .unwrap_or(false)
    })
}

fn random_machine() -> String {
    format!(
        "{:016x}{:016x}{:016x}{:016x}",
        fastrand::u64(..),
        fastrand::u64(..),
        fastrand::u64(..),
        fastrand::u64(..)
    )
}

fn valid_fn_url(text: &str) -> bool {
    let Ok(url) = Url::parse(text) else {
        return false;
    };
    if url.scheme() != "https" || url.query().is_some() || url.fragment().is_some() {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    let path = url.path().trim_start_matches('/');
    if host == "functions.yandexcloud.net" {
        return path.len() == 20
            && path
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
    }
    if let Some(prefix) = host.strip_suffix(".comss.one") {
        if prefix.is_empty() || prefix.len() > 40 {
            return false;
        }
        if !prefix
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        {
            return false;
        }
        return path.len() <= 64
            && path
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'/' || b == b'-');
    }
    false
}

fn valid_node_url(text: &str) -> bool {
    let Ok(url) = Url::parse(text) else {
        return false;
    };
    if url.scheme() != "https"
        || url.path() != "/pass"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    if host != "ai.comss.one" && host.parse::<std::net::Ipv4Addr>().is_err() {
        return false;
    }
    url.port()
        .map(|p| (100..=u16::MAX).contains(&p))
        .unwrap_or(true)
}

fn fn_url() -> String {
    let configured = crate::settings::get_str("passFn", "");
    if valid_fn_url(&configured) {
        configured
    } else {
        FN_BUILTIN.to_string()
    }
}

pub fn node_url(node: &crate::nodes::AppNode) -> String {
    let map = crate::settings::snapshot();
    let configured = map
        .get("passNodes")
        .and_then(Value::as_object)
        .and_then(|nodes| nodes.get(node.id))
        .and_then(Value::as_str)
        .unwrap_or("");
    if valid_node_url(configured) {
        configured.to_string()
    } else {
        node.pass_url.to_string()
    }
}

pub fn update_config(value: Option<&Value>, _reason: &str) {
    let Some(config) = value.and_then(Value::as_object) else {
        return;
    };
    let settings = crate::settings::snapshot();
    let old_fn = settings.get("passFn").and_then(Value::as_str).unwrap_or("");
    let mut new_fn: Option<String> = None;
    if let Some(candidate) = config.get("fn").and_then(Value::as_str) {
        if valid_fn_url(candidate) && candidate != old_fn {
            new_fn = Some(candidate.to_string());
        }
    }
    let mut new_nodes: Option<Map<String, Value>> = None;
    if let Some(candidates) = config.get("nodes").and_then(Value::as_object) {
        let mut parsed = Map::new();
        for node in crate::nodes::all() {
            if let Some(url) = candidates.get(node.id).and_then(Value::as_str) {
                if valid_node_url(url) {
                    parsed.insert(node.id.to_string(), Value::String(url.to_string()));
                }
            }
        }
        let old_nodes = settings
            .get("passNodes")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        if Value::Object(parsed.clone()) != Value::Object(old_nodes) {
            new_nodes = Some(parsed);
        }
    }
    if new_fn.is_some() || new_nodes.is_some() {
        crate::settings::patch(|map| {
            if let Some(fn_url) = &new_fn {
                map.insert("passFn".to_string(), Value::String(fn_url.clone()));
            }
            if let Some(nodes) = &new_nodes {
                let mut object = Map::new();
                for (key, value) in nodes {
                    if value.is_string() {
                        object.insert(key.clone(), value.clone());
                    }
                }
                map.insert("passNodes".to_string(), Value::Object(object));
            }
        });
    }
}

fn base64url_decode(input: &str) -> Option<Vec<u8>> {
    let mut output = Vec::new();
    let mut buffer = 0u32;
    let mut bits = 0u32;
    for byte in input.bytes() {
        if byte == b'=' {
            break;
        }
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            _ => return None,
        } as u32;
        buffer = (buffer << 6) | value;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            output.push(((buffer >> bits) & 0xFF) as u8);
        }
    }
    Some(output)
}

fn ticket_kind(ticket: &str) -> String {
    let Some(payload) = ticket.split('.').nth(1) else {
        return "?".to_string();
    };
    let Some(bytes) = base64url_decode(payload) else {
        return "?".to_string();
    };
    serde_json::from_slice::<Value>(&bytes)
        .ok()
        .and_then(|value| value.get("k").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_else(|| "?".to_string())
}

fn solve_pow(prefix: &str, bits: u32) -> Option<String> {
    let deadline = Instant::now() + Duration::from_secs(120);
    let full_bytes = (bits / 8) as usize;
    let remainder = bits % 8;
    let mask: u8 = if remainder > 0 {
        255u8 << (8 - remainder)
    } else {
        0
    };
    let mut nonce: u64 = 0;
    while Instant::now() < deadline {
        let mut hasher = Sha256::new();
        hasher.update(prefix.as_bytes());
        hasher.update(nonce.to_string().as_bytes());
        let digest = hasher.finalize();
        if digest[..full_bytes].iter().all(|b| *b == 0)
            && (remainder == 0 || (digest[full_bytes] & mask) == 0)
        {
            return Some(nonce.to_string());
        }
        nonce += 1;
    }
    None
}

struct FnReply {
    status: i32,
    data: Option<Value>,
    error: Option<String>,
}

fn post_fn(body: &Value) -> FnReply {
    let options = crate::http::HttpOptions {
        timeout: Some(Duration::from_secs(20)),
        ..Default::default()
    };
    match crate::http::post_json(&fn_url(), body, &options) {
        Ok(response) => FnReply {
            status: response.status as i32,
            data: serde_json::from_str::<Value>(&response.body).ok(),
            error: None,
        },
        Err(error) => FnReply {
            status: 0,
            data: None,
            error: Some(error),
        },
    }
}

fn reason_of(data: Option<&Value>) -> Option<String> {
    data.and_then(|v| v.get("reason"))
        .and_then(Value::as_str)
        .map(str::to_string)
}

fn number_of(value: &Value, key: &str) -> Option<f64> {
    value.get(key).and_then(|v| {
        v.as_f64()
            .or_else(|| v.as_i64().map(|n| n as f64))
            .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
    })
}

fn request_ticket(_reason: &str) -> bool {
    let machine = random_machine();
    let mut body = Map::new();
    body.insert("machine".to_string(), Value::String(machine.clone()));
    let mut reply = post_fn(&Value::Object(body.clone()));
    if reply.status == 403 && reason_of(reply.data.as_ref()).as_deref() == Some("pow") {
        let data = reply.data.as_ref().unwrap();
        let bits = number_of(data, "bits").unwrap_or(0.0);
        let day = data.get("day").and_then(Value::as_str).unwrap_or("");
        if bits > 0.0
            && bits <= POW_MAX_BITS as f64
            && day.len() == 8
            && day.bytes().all(|b| b.is_ascii_digit())
        {
            let prefix = format!("comss-trial|{machine}|{day}|");
            if let Some(nonce) = solve_pow(&prefix, bits as u32) {
                let mut pow = Map::new();
                pow.insert("day".to_string(), Value::String(day.to_string()));
                pow.insert("nonce".to_string(), Value::String(nonce));
                body.insert("pow".to_string(), Value::Object(pow));
                reply = post_fn(&Value::Object(body));
            }
        }
    }
    let now = now_ms();
    let status = reply.status;
    let reason_text = reason_of(reply.data.as_ref()).or_else(|| reply.error.clone());
    let mut denial = lock(&state().denial);
    denial.last_ticket = Some((now, status, reason_text.clone()));
    if status == 200 {
        if let Some(data) = reply.data.as_ref() {
            if data.get("ok").and_then(Value::as_bool) == Some(true) {
                if let (Some(ticket), Some(until)) = (
                    data.get("ticket").and_then(Value::as_str),
                    number_of(data, "until"),
                ) {
                    let stored = Ticket {
                        kind: ticket_kind(ticket),
                        ticket: ticket.to_string(),
                        until: until as i64,
                        refresh_after: number_of(data, "refresh_after").unwrap_or(43200.0) as i64,
                        got_at: now,
                        pay_key: "t".to_string(),
                    };
                    write_ticket(Some(&stored));
                    denial.fails = 0;
                    denial.retry_at = 0;
                    denial.denied.clear();
                    return true;
                }
            }
        }
    }
    let reason = reason_text.unwrap_or_default();
    if status == 403 && matches!(reason.as_str(), "expired" | "no_payment" | "trial_used") {
        denial.denied = reason;
        denial.retry_at = now + DENIED_RETRY_MS;
        return false;
    }
    denial.fails += 1;
    let minutes = ((2.0f64).powi(denial.fails - 1)).min(10.0);
    denial.retry_at = now + (minutes * 60_000.0) as i64;
    let _ = (reason, status);
    false
}

fn set_ag(node_id: &str, ag: Option<&str>) {
    let Some(ag) = ag else {
        return;
    };
    if !matches!(ag, "ok" | "paid_only" | "too_many") {
        return;
    }
    let current = crate::settings::snapshot();
    let old = current
        .get("agState")
        .and_then(Value::as_str)
        .unwrap_or("ok");
    let old_allowed = old == "ok";
    let new_allowed = ag == "ok";
    if old == ag {
        return;
    }
    // The primary node already reflects the account's state. Do not let a fallback
    // node with a stale answer overwrite it within the next 30 minutes.
    if node_id != "nl2" {
        if let Some(primary) = node_state("nl2") {
            if primary.ag.is_some() && now_ms() - primary.at < 1_800_000 {
                return;
            }
        }
    }
    crate::settings::set("agState", Value::String(ag.to_string()));
    if old_allowed != new_allowed && crate::core::is_on() && crate::settings::default_comss_dns() {
        std::thread::spawn(|| crate::dns::sync("Antigravity: состояние доступа", None));
    }
}

fn send_to_node(node: &crate::nodes::AppNode, ticket: &Ticket, reason: &str) {
    let node_url = node_url(node);
    let parsed = Url::parse(&node_url).ok();
    let port = parsed.as_ref().and_then(|u| u.port()).unwrap_or(443);
    let path = parsed
        .as_ref()
        .map(|u| u.path().to_string())
        .unwrap_or_else(|| "/pass".to_string());
    let connect_ip = match parsed.as_ref().and_then(|u| u.host_str()) {
        Some(host) if host != "ai.comss.one" => host.parse::<IpAddr>().ok(),
        _ => None,
    }
    .or_else(|| node.ip.parse::<IpAddr>().ok());
    let target = format!("https://ai.comss.one:{port}{path}");
    let payload = serde_json::json!({
        "ticket": ticket.ticket,
        "app": crate::settings::VERSION,
    });
    let options = crate::http::HttpOptions {
        timeout: Some(Duration::from_secs(10)),
        connect_ip,
        ..Default::default()
    };
    let now = now_ms();
    match crate::http::post_json(&target, &payload, &options) {
        Ok(response) => {
            let data: Option<Value> = serde_json::from_str(&response.body).ok();
            let status = response.status;
            if status >= 500 {
                let mut runs = lock(&state().node_fail_runs);
                let next = runs.get(node.id).copied().unwrap_or(0) + 1;
                runs.insert(node.id.to_string(), next);
            } else {
                lock(&state().node_fail_runs).insert(node.id.to_string(), 0);
            }
            if status == 200
                && data
                    .as_ref()
                    .and_then(|d| d.get("ok"))
                    .and_then(Value::as_bool)
                    == Some(true)
            {
                let next = data
                    .as_ref()
                    .and_then(|d| number_of(d, "next"))
                    .unwrap_or(600.0)
                    .clamp(60.0, 1800.0) as i64;
                let ag = data
                    .as_ref()
                    .and_then(|d| d.get("ag"))
                    .and_then(Value::as_str)
                    .map(str::to_string);
                lock(&state().node_states).insert(
                    node.id.to_string(),
                    NodeState {
                        at: now,
                        ok: true,
                        code: 200,
                        error: None,
                        next_at: now + next * 1000,
                        ag: ag.clone(),
                    },
                );
                set_ag(node.id, ag.as_deref());
                return;
            }
            let why = reason_of(data.as_ref()).unwrap_or_else(|| format!("код {status}"));
            if status == 403 && why == "bad_ticket" {
                invalidate("узел не принял квитанцию");
            }
            lock(&state().node_states).insert(
                node.id.to_string(),
                NodeState {
                    at: now,
                    ok: false,
                    code: status,
                    error: Some(why),
                    next_at: now + 60_000,
                    ag: None,
                },
            );
        }
        Err(error) => {
            let mut runs = lock(&state().node_fail_runs);
            let next = runs.get(node.id).copied().unwrap_or(0) + 1;
            runs.insert(node.id.to_string(), next);
            drop(runs);
            lock(&state().node_states).insert(
                node.id.to_string(),
                NodeState {
                    at: now,
                    ok: false,
                    code: 0,
                    error: Some(error),
                    next_at: now + 60_000,
                    ag: None,
                },
            );
        }
    }
    let _ = reason;
}

fn tick(reason: &str, mut force: bool) {
    if (!force && !crate::core::is_on()) || state().busy.swap(true, Ordering::SeqCst) {
        return;
    }
    let _guard = BusyGuard;
    let now = now_ms();
    let mut ticket = read_ticket();
    let retry_at = lock(&state().denial).retry_at;
    let needs_refresh = ticket
        .as_ref()
        .map(|t| {
            t.pay_key != "t"
                || now
                    >= t.got_at
                        .saturating_add(t.refresh_after.saturating_mul(1000))
                || t.until.saturating_mul(1000).saturating_sub(now) < MIN_LEFT_SECS * 1000
        })
        .unwrap_or(true);
    if needs_refresh && now >= retry_at && request_ticket(reason) {
        ticket = read_ticket();
        force = true;
    }
    let Some(ticket) = ticket else {
        return;
    };
    if ticket.until.saturating_mul(1000) <= now_ms() {
        return;
    }
    let nodes = crate::nodes::all();
    std::thread::scope(|scope| {
        for node in nodes.iter() {
            let current = now_ms();
            let should_send = force
                || lock(&state().node_states)
                    .get(node.id)
                    .map(|s| current >= s.next_at)
                    .unwrap_or(true);
            if !should_send {
                continue;
            }
            let ticket_ref = &ticket;
            scope.spawn(move || send_to_node(node, ticket_ref, reason));
        }
    });
    if crate::core::is_on() && fail_run(crate::nodes::current().id) >= 3 {
        crate::core::failover_if_needed();
    }
}

struct BusyGuard;
impl Drop for BusyGuard {
    fn drop(&mut self) {
        state().busy.store(false, Ordering::SeqCst);
    }
}

pub fn ensure(reason: &str) {
    let (tx, rx) = mpsc::channel();
    let reason = reason.to_string();
    std::thread::spawn(move || {
        tick(&reason, true);
        let _ = tx.send(());
    });
    let _ = rx.recv_timeout(Duration::from_secs(8));
}

pub fn start_loop() {
    std::thread::spawn(|| loop {
        std::thread::sleep(Duration::from_secs(20));
        tick("по расписанию", false);
        probe();
    });
}

pub fn on_resume() {
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(5));
        tick("после сна", true);
    });
}

pub fn probe_8889(node: &crate::nodes::AppNode, timeout_ms: u64) -> (bool, bool, Option<String>) {
    let timeout = Duration::from_millis(timeout_ms);
    let Ok(ip) = node.ip.parse::<IpAddr>() else {
        return (false, false, Some("некорректный адрес узла".to_string()));
    };
    let addr = SocketAddr::new(ip, 8889);
    let mut stream = match TcpStream::connect_timeout(&addr, timeout) {
        Ok(stream) => stream,
        Err(error) if error.kind() == std::io::ErrorKind::ConnectionRefused => {
            return (false, true, Some("ConnectionRefused".to_string()));
        }
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
            ) =>
        {
            return (false, false, Some(format!("таймаут {timeout_ms} мс")));
        }
        Err(error) => return (false, false, Some(error.to_string())),
    };
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    if let Err(error) = stream.write_all(PROBE_REQUEST) {
        return (false, false, Some(error.to_string()));
    }
    let mut head = [0u8; 16];
    let mut head_len = 0usize;
    let mut total = 0usize;
    let mut buf = [0u8; 2048];
    let started = Instant::now();
    loop {
        if started.elapsed() > timeout || total >= 16_384 {
            break;
        }
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(count) => {
                if head_len < head.len() {
                    let copy = count.min(head.len() - head_len);
                    head[head_len..head_len + copy].copy_from_slice(&buf[..copy]);
                    head_len += copy;
                }
                total += count;
            }
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                break
            }
            Err(error) => return (false, false, Some(error.to_string())),
        }
    }
    let initial = String::from_utf8_lossy(&head[..head_len]);
    if head_len >= 7 && initial.starts_with("HTTP/1.") {
        (true, false, None)
    } else if head_len == 0 {
        (false, false, Some("пустой ответ :8889".to_string()))
    } else {
        (false, false, Some("не HTTP-ответ :8889".to_string()))
    }
}

fn probe() {
    if !crate::core::is_on() || state().probing.swap(true, Ordering::SeqCst) {
        return;
    }
    let mut need_failover = false;
    {
        let Some(ticket) = read_ticket() else {
            state().probing.store(false, Ordering::SeqCst);
            return;
        };
        if ticket.until.saturating_mul(1000) <= now_ms() {
            state().probing.store(false, Ordering::SeqCst);
            return;
        }
        let node = crate::nodes::current();
        let (reachable, refused, _error) = probe_8889(node, 4500);
        if reachable {
            reset_proxy_fail_run(node.id);
        } else if refused {
            let now = now_ms();
            let mut last = lock(&state().last_probe_push);
            if now - *last >= 60_000 {
                *last = now;
                drop(last);
                tick("узел не пустил адрес", true);
            }
        } else if node_state(node.id).map(|s| s.ok).unwrap_or(false) {
            note_proxy_fail(node.id);
            if proxy_fail_run(node.id) >= 2 {
                need_failover = true;
            }
        }
    }
    state().probing.store(false, Ordering::SeqCst);
    if need_failover && crate::core::is_on() {
        crate::core::failover_proxy_if_needed();
    }
}

pub fn summary(current_id: &str) -> (Health, String) {
    let denial = lock(&state().denial);
    if !denial.denied.is_empty() {
        let text = match denial.denied.as_str() {
            "expired" => "Сервер проверки временно недоступен. Попробуйте позже.",
            "no_payment" => "Сервер проверки не подтвердил доступ.",
            "no_local_payment" => "Сервер проверки не подтвердил доступ. Попробуйте позже.",
            "trial_used" => "Сервер проверки временно недоступен.",
            other => return (Health::Problem, format!("Сервер проверки отказал: {other}")),
        };
        return (Health::Problem, text.to_string());
    }
    let ticket = read_ticket();
    let now = now_ms();
    let ticket_valid = ticket
        .as_ref()
        .map(|t| t.until.saturating_mul(1000) > now)
        .unwrap_or(false);
    if !ticket_valid {
        if let Some((_, code, reason)) = &denial.last_ticket {
            if *code != 200 {
                let blocked = reason
                    .as_deref()
                    .map(crate::http::is_blocked_text)
                    .unwrap_or(false);
                return if blocked {
                    (Health::Problem, "Сервер проверки: соединение запрещено на этом компьютере – проверьте брандмауэр и антивирус.".to_string())
                } else {
                    (
                        Health::Problem,
                        "Нет связи с сервером проверки – повторим через минуту.".to_string(),
                    )
                };
            }
        }
        return (Health::Pending, "Подтверждаем доступ…".to_string());
    }
    let Some(current) = node_state(current_id) else {
        return (
            Health::Pending,
            "Подтверждаем доступ на сервере…".to_string(),
        );
    };
    if current.ok {
        return (Health::Ok, "Доступ подтверждён.".to_string());
    }
    let blocked = current
        .error
        .as_deref()
        .map(crate::http::is_blocked_text)
        .unwrap_or(false);
    if has_other_ok_node(current_id, i64::MAX / 2).is_none() {
        let text = if current.code == 403 {
            "Серверы не приняли подтверждение доступа. Попробуйте позже.".to_string()
        } else if blocked {
            "Серверы: соединение запрещено на этом компьютере – проверьте брандмауэр и антивирус."
                .to_string()
        } else {
            "Серверы не отвечают – проверьте подключение к интернету или VPN.".to_string()
        };
        (Health::Problem, text)
    } else if blocked {
        (
            Health::Pending,
            "Основной сервер: соединение запрещено на этом компьютере – проверьте брандмауэр и антивирус.".to_string(),
        )
    } else {
        (
            Health::Pending,
            "Основной сервер не отвечает – переключаемся на запасной.".to_string(),
        )
    }
}
