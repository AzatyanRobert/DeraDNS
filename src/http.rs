use native_tls::TlsConnector;
use std::error::Error;
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::OnceLock;
use std::time::Duration;
use url::Url;

#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub body: String,
}

#[derive(Debug, Clone, Default)]
pub struct HttpOptions {
    pub timeout: Option<Duration>,
    pub connect_ip: Option<IpAddr>,
    pub headers: Vec<(String, String)>,
}

fn connector() -> Result<&'static TlsConnector, String> {
    static CONNECTOR: OnceLock<Result<TlsConnector, String>> = OnceLock::new();
    let built = CONNECTOR.get_or_init(|| {
        TlsConnector::builder()
            .build()
            .map_err(|e| format!("не удалось подготовить TLS: {e}"))
    });
    built.as_ref().map_err(|e| e.clone())
}

pub fn is_blocked_text(text: &str) -> bool {
    text.contains("[10013]")
        || text.contains("10013 AccessDenied")
        || text.contains("(os error 10013)")
}

fn tagged_error(error: &(dyn Error + 'static)) -> String {
    let mut chain = Vec::new();
    let mut current: Option<&(dyn Error + 'static)> = Some(error);
    let mut blocked = false;
    while let Some(e) = current {
        chain.push(e.to_string());
        if let Some(io) = e.downcast_ref::<std::io::Error>() {
            if io.raw_os_error() == Some(10013) {
                blocked = true;
            }
        }
        if e.to_string().contains("10013") || e.to_string().contains("AccessDenied") {
            blocked = true;
        }
        current = e.source();
    }
    let mut text = chain.join(": ");
    if text.is_empty() {
        text = "неизвестная сетевая ошибка".to_string();
    }
    if blocked && !text.contains("[10013]") {
        text.push_str(" [10013]");
    }
    text
}

trait ReadWrite: Read + Write {}
impl<T: Read + Write> ReadWrite for T {}

fn decode_chunked(raw: &[u8]) -> Option<Vec<u8>> {
    let mut body = Vec::new();
    let mut pos = 0usize;
    loop {
        let line_end = raw[pos..].windows(2).position(|w| w == b"\r\n")? + pos;
        let size_text = std::str::from_utf8(&raw[pos..line_end])
            .ok()?
            .split(';')
            .next()?
            .trim();
        let size = usize::from_str_radix(size_text, 16).ok()?;
        pos = line_end + 2;
        if size == 0 {
            let trailers = &raw[pos..];
            return (trailers.starts_with(b"\r\n")
                || trailers.windows(4).any(|w| w == b"\r\n\r\n"))
            .then_some(body);
        }
        if size > raw.len() - pos {
            return None;
        }
        body.extend_from_slice(&raw[pos..pos + size]);
        pos += size;
        if raw.get(pos..pos + 2) == Some(b"\r\n") {
            pos += 2;
        } else {
            return None;
        }
    }
}

fn exchange(
    method: &str,
    url: &str,
    body: Option<&str>,
    options: &HttpOptions,
) -> Result<HttpResponse, String> {
    let parsed = Url::parse(url).map_err(|e| format!("некорректный адрес {url}: {e}"))?;
    let scheme = parsed.scheme();
    if scheme != "http" && scheme != "https" {
        return Err(format!("неподдерживаемая схема адреса: {scheme}"));
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| "в адресе нет имени сервера".to_string())?;
    let port = parsed
        .port_or_known_default()
        .unwrap_or(if scheme == "https" { 443 } else { 80 });
    let timeout = options.timeout.unwrap_or(Duration::from_secs(20));
    let addrs: Vec<SocketAddr> = if let Some(ip) = options.connect_ip {
        vec![SocketAddr::new(ip, port)]
    } else {
        (host, port)
            .to_socket_addrs()
            .map_err(|e| tagged_error(&e))?
            .collect()
    };
    let mut last_error = String::new();
    let mut tcp: Option<TcpStream> = None;
    for addr in addrs {
        match TcpStream::connect_timeout(&addr, timeout) {
            Ok(stream) => {
                tcp = Some(stream);
                break;
            }
            Err(error) => last_error = tagged_error(&error),
        }
    }
    let tcp = tcp.ok_or_else(|| {
        if last_error.is_empty() {
            "не удалось определить адрес сервера".to_string()
        } else {
            last_error
        }
    })?;
    let _ = tcp.set_read_timeout(Some(timeout));
    let _ = tcp.set_write_timeout(Some(timeout));
    let mut stream: Box<dyn ReadWrite> = if scheme == "https" {
        let tls = connector()?
            .connect(host, tcp)
            .map_err(|e| format!("TLS: {e}"))?;
        Box::new(tls)
    } else {
        Box::new(tcp)
    };

    let mut target = parsed.path().to_string();
    if target.is_empty() {
        target.push('/');
    }
    if let Some(query) = parsed.query() {
        target.push('?');
        target.push_str(query);
    }
    let default_port = if scheme == "https" { 443 } else { 80 };
    let host_header = if port == default_port {
        host.to_string()
    } else {
        format!("{host}:{port}")
    };
    let mut request = format!(
        "{method} {target} HTTP/1.1\r\nHost: {host_header}\r\nUser-Agent: DeraDNS/{}\r\nAccept: */*\r\nConnection: close\r\n",
        crate::settings::VERSION
    );
    let payload = body.unwrap_or("");
    if body.is_some() {
        request.push_str("Content-Type: application/json; charset=utf-8\r\n");
    }
    for (name, value) in &options.headers {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    if body.is_some() {
        request.push_str(&format!("Content-Length: {}\r\n", payload.len()));
    }
    request.push_str("\r\n");
    stream
        .write_all(request.as_bytes())
        .map_err(|e| tagged_error(&e))?;
    if body.is_some() {
        stream
            .write_all(payload.as_bytes())
            .map_err(|e| tagged_error(&e))?;
    }
    let _ = stream.flush();
    let mut raw = Vec::with_capacity(4096);
    const LIMIT: u64 = 8 * 1024 * 1024;
    stream
        .take(LIMIT + 1)
        .read_to_end(&mut raw)
        .map_err(|e| tagged_error(&e))?;
    if raw.len() as u64 > LIMIT {
        return Err("HTTP-ответ превышает 8 МБ".to_string());
    }
    parse_response(&raw)
}

fn parse_response(raw: &[u8]) -> Result<HttpResponse, String> {
    let header_end = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| "сервер прислал неполный HTTP-ответ".to_string())?;
    let head = String::from_utf8_lossy(&raw[..header_end]);
    let mut lines = head.split("\r\n");
    let status_line = lines.next().unwrap_or("");
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|value| value.parse().ok())
        .ok_or_else(|| format!("не удалось разобрать HTTP-статус: {status_line}"))?;
    let mut chunked = false;
    let mut content_length: Option<usize> = None;
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            let name = name.trim().to_ascii_lowercase();
            let value = value.trim();
            if name == "transfer-encoding" && value.to_ascii_lowercase().contains("chunked") {
                chunked = true;
            } else if name == "content-length" {
                let length = value.parse().map_err(|_| "Некорректный Content-Length")?;
                if content_length.is_some_and(|old| old != length) {
                    return Err("Противоречивые значения Content-Length".to_string());
                }
                content_length = Some(length);
            }
        }
    }
    let raw_body = &raw[header_end + 4..];
    let body_bytes = if chunked {
        decode_chunked(raw_body).ok_or("Некорректный ответ HTTP chunked")?
    } else if let Some(length) = content_length {
        raw_body
            .get(..length)
            .ok_or("Неполный HTTP-ответ")?
            .to_vec()
    } else {
        raw_body.to_vec()
    };
    let body = String::from_utf8_lossy(&body_bytes).into_owned();
    Ok(HttpResponse { status, body })
}

pub fn request(
    method: &str,
    url: &str,
    body: Option<&str>,
    options: &HttpOptions,
) -> Result<HttpResponse, String> {
    exchange(method, url, body, options)
}

pub fn get(url: &str, options: &HttpOptions) -> Result<HttpResponse, String> {
    request("GET", url, None, options)
}

pub fn post_json(
    url: &str,
    json: &serde_json::Value,
    options: &HttpOptions,
) -> Result<HttpResponse, String> {
    let payload = serde_json::to_string(json).map_err(|e| e.to_string())?;
    request("POST", url, Some(&payload), options)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_content_length() {
        for size in ["5", "bad", "3\r\nContent-Length: 2"] {
            let raw = format!("HTTP/1.1 200 OK\r\nContent-Length: {size}\r\n\r\nabc");
            assert!(parse_response(raw.as_bytes()).is_err());
        }
    }

    #[test]
    fn validates_chunks() {
        assert_eq!(
            decode_chunked(b"3;ext=x\r\nabc\r\n0\r\n\r\n").unwrap(),
            b"abc"
        );
        assert!(decode_chunked(b"ffffffffffffffff\r\n").is_none());
        assert!(decode_chunked(b"0\r\n").is_none());
        assert!(
            parse_response(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4\r\nabc")
                .is_err()
        );
    }
}
