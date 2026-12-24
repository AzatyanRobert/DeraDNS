use serde_json::{Map, Value};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

struct CachedPac {
    content: String,
}

struct PacState {
    worker: Mutex<Option<std::thread::JoinHandle<()>>>,
    running: AtomicBool,
    port: AtomicU16,
    current_url: Mutex<String>,
    cache: Mutex<Option<HashMap<String, CachedPac>>>,
}

fn state() -> &'static Arc<PacState> {
    static STATE: OnceLock<Arc<PacState>> = OnceLock::new();
    STATE.get_or_init(|| {
        Arc::new(PacState {
            worker: Mutex::new(None),
            running: AtomicBool::new(false),
            port: AtomicU16::new(19823),
            current_url: Mutex::new(String::new()),
            cache: Mutex::new(None),
        })
    })
}

pub fn current_port() -> u16 {
    state().port.load(Ordering::SeqCst)
}

pub fn local_url() -> String {
    format!("http://127.0.0.1:{}/proxy.pac", current_port())
}

pub fn set_current_url(url: &str) -> String {
    let mut current = state()
        .current_url
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    std::mem::replace(&mut *current, url.to_string())
}

fn cache_path() -> std::path::PathBuf {
    crate::settings::data_path("pac-cache.json")
}

fn load_cache() -> HashMap<String, CachedPac> {
    let mut result = HashMap::new();
    let map: Map<String, Value> = crate::settings::read_json(&cache_path());
    for (url, value) in map {
        if let Some(content) = value
            .get("content")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            result.insert(
                url,
                CachedPac {
                    content: content.to_string(),
                },
            );
        }
    }
    result
}

fn with_cache<T>(f: impl FnOnce(&mut HashMap<String, CachedPac>) -> T) -> T {
    let mut guard = state().cache.lock().unwrap_or_else(|e| e.into_inner());
    if guard.is_none() {
        *guard = Some(load_cache());
    }
    f(guard.as_mut().unwrap())
}

fn read_cache(url: &str) -> Option<String> {
    if url.is_empty() {
        return None;
    }
    with_cache(|cache| cache.get(url).map(|entry| entry.content.clone()))
}

fn save_cache(url: &str, content: &str) {
    with_cache(|cache| {
        if cache.get(url).map(|entry| entry.content.as_str()) == Some(content) {
            return;
        }
        cache.insert(
            url.to_string(),
            CachedPac {
                content: content.to_string(),
            },
        );
        let mut map = Map::new();
        for (key, entry) in cache.iter() {
            let mut item = Map::new();
            item.insert("content".to_string(), Value::String(entry.content.clone()));
            item.insert(
                "savedAt".to_string(),
                Value::Number(crate::settings::now_unix_ms().into()),
            );
            map.insert(key.clone(), Value::Object(item));
        }
        let _ = crate::settings::write_json(&cache_path(), &map);
    });
}

pub fn fetch_pac(url: &str) -> Option<String> {
    if url.is_empty() {
        return None;
    }
    let options = crate::http::HttpOptions {
        timeout: Some(Duration::from_secs(10)),
        ..Default::default()
    };
    match crate::http::get(url, &options) {
        Ok(response) if (200..300).contains(&response.status) => {
            if response.body.contains("FindProxyForURL") {
                save_cache(url, &response.body);
                Some(response.body)
            } else {
                None
            }
        }
        _ => None,
    }
}

pub fn start() -> bool {
    let state = state();
    let mut worker = state.worker.lock().unwrap_or_else(|e| e.into_inner());
    if worker.is_some() {
        return true;
    }
    let listener =
        TcpListener::bind(("127.0.0.1", 19823)).or_else(|_| TcpListener::bind(("127.0.0.1", 0)));
    let Ok(listener) = listener else {
        return false;
    };
    let Ok(addr) = listener.local_addr() else {
        return false;
    };
    if listener.set_nonblocking(true).is_err() {
        return false;
    }
    state.port.store(addr.port(), Ordering::SeqCst);
    state.running.store(true, Ordering::SeqCst);
    let shared = Arc::clone(state);
    *worker = Some(std::thread::spawn(move || {
        while shared.running.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((stream, _)) => {
                    std::thread::spawn(move || serve(stream));
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(40));
                }
                Err(_) => std::thread::sleep(Duration::from_millis(80)),
            }
        }
    }));
    true
}

pub fn stop() {
    let mut worker = state().worker.lock().unwrap_or_else(|e| e.into_inner());
    state().running.store(false, Ordering::SeqCst);
    if let Some(thread) = worker.take() {
        let _ = thread.join();
    }
}

#[cfg(test)]
#[test]
fn restart_releases_listener() {
    for _ in 0..2 {
        assert!(start());
        let addr = ("127.0.0.1", current_port());
        let mut client = TcpStream::connect(addr).unwrap();
        client
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        client
            .write_all(b"GET /proxy.pac.bak HTTP/1.1\r\n\r\n")
            .unwrap();
        let mut response = String::new();
        client.read_to_string(&mut response).unwrap();
        assert!(response.starts_with("HTTP/1.1 404"));
        stop();
        assert!(TcpStream::connect(addr).is_err());
    }
}

fn serve(mut stream: TcpStream) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let mut buffer = [0u8; 4096];
    let mut read = 0;
    while !buffer[..read].contains(&b'\n') {
        match stream.read(&mut buffer[read..]) {
            Ok(0) | Err(_) => return,
            Ok(n) => read += n,
        }
    }
    let request = String::from_utf8_lossy(&buffer[..read]);
    let first = request.lines().next().unwrap_or("");
    let mut parts = first.split_ascii_whitespace();
    let method = parts.next();
    let is_get = matches!(method, Some("GET" | "HEAD"))
        && parts.next().and_then(|path| path.split('?').next()) == Some("/proxy.pac");
    let is_head = method == Some("HEAD");
    let (status, mut body, source) = if is_get {
        let url = state()
            .current_url
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if let Some(cached) = read_cache(&url) {
            let refresh_url = url.clone();
            std::thread::spawn(move || {
                let _ = fetch_pac(&refresh_url);
            });
            ("200 OK", cached, "cache")
        } else if let Some(fetched) = fetch_pac(&url) {
            ("200 OK", fetched, "server")
        } else {
            (
                "500 Internal Server Error",
                "Error fetching PAC file".to_string(),
                "",
            )
        }
    } else {
        ("404 Not Found", "Not found".to_string(), "")
    };
    if status.starts_with("200") {
        body = decorate(&body);
    }
    let bytes = body.as_bytes();
    let mut headers = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/x-ns-proxy-autoconfig\r\nCache-Control: no-cache\r\n"
    );
    if !source.is_empty() {
        headers.push_str(&format!("X-DeraDNS-Pac-Source: {source}\r\n"));
    }
    headers.push_str(&format!(
        "Content-Length: {}\r\nConnection: close\r\n\r\n",
        bytes.len()
    ));
    let _ = stream.write_all(headers.as_bytes());
    if !is_head {
        let _ = stream.write_all(bytes);
    }
}

fn decorate(pac: &str) -> String {
    let names = crate::dns::active_v2_names();
    if names.is_empty() || !crate::dns::applied() {
        return pac.to_string();
    }
    let needle = "function FindProxyForURL(";
    let Some(position) = pac.find(needle) else {
        return pac.to_string();
    };
    if pac[position + needle.len()..].contains(needle) {
        return pac.to_string();
    }
    let condition = names
        .iter()
        .map(|name| {
            if let Some(domain) = name.strip_prefix('.') {
                format!("h == \"{domain}\" || dnsDomainIs(h, \".{domain}\")")
            } else {
                format!("h == \"{name}\"")
            }
        })
        .collect::<Vec<_>>()
        .join(" || ");
    format!(
        "{}function __comssPac({}\n// DeraDNS 2: Antigravity — напрямую, адрес узла даёт правило NRPT\nfunction FindProxyForURL(url, host) {{\n  var h = host.toLowerCase();\n  if ({condition}) return \"DIRECT\";\n  return __comssPac(url, host);\n}}\n",
        &pac[..position],
        &pac[position + needle.len()..]
    )
}

pub fn probe(url: &str) -> (bool, Option<String>) {
    let options = crate::http::HttpOptions {
        timeout: Some(Duration::from_secs(10)),
        ..Default::default()
    };
    match crate::http::get(url, &options) {
        Ok(response) if (200..300).contains(&response.status) => {
            if response.body.contains("FindProxyForURL(") {
                (true, None)
            } else {
                (
                    false,
                    Some(format!("ответ {} без FindProxyForURL", response.status)),
                )
            }
        }
        Ok(response) => (false, Some(format!("ответ {}", response.status))),
        Err(error) => (false, Some(error)),
    }
}
