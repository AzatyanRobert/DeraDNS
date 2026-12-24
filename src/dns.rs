use serde_json::Value;
use std::net::{IpAddr, ToSocketAddrs};
use std::sync::mpsc;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

pub const HOSTS_MARKER: &str = "# DeraDNS";
const PAID_NODE_DNS: &str = "85.137.94.105";

pub const OPENAI_NAMES: [&str; 4] = [
    "chatgpt.com",
    "openai.com",
    "oaistatic.com",
    "oaiusercontent.com",
];
const HOSTS_OPENAI: [&str; 17] = [
    "chatgpt.com",
    "www.chatgpt.com",
    "ab.chatgpt.com",
    "ws.chatgpt.com",
    "realtime.chatgpt.com",
    "codex-cloud-backend.chatgpt.com",
    "api.openai.com",
    "auth.openai.com",
    "auth0.openai.com",
    "setup.auth.openai.com",
    "platform.openai.com",
    "chat.openai.com",
    "ios.chat.openai.com",
    "oaistatic.com",
    "cdn.oaistatic.com",
    "oaiusercontent.com",
    "files.oaiusercontent.com",
];
const BUILTIN_SERVERS: [&str; 2] = ["85.137.94.105", "80.74.27.193"];
const BUILTIN_POOL_NAMES: [&str; 7] = [
    "cursor.com",
    "www.cursor.com",
    "auth.cursor.com",
    "api2.cursor.sh",
    "prod.authentication.cursor.sh",
    "cr.m365copilotapp.svc.cloud.microsoft",
    "substrate.office.com",
];

static DNS_GATE: OnceLock<Mutex<()>> = OnceLock::new();

fn gate() -> &'static Mutex<()> {
    DNS_GATE.get_or_init(|| Mutex::new(()))
}

fn hosts_path() -> std::path::PathBuf {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_string());
    std::path::PathBuf::from(root).join("System32\\drivers\\etc\\hosts")
}

fn is_openai(name: &str) -> bool {
    let bare = name.trim_start_matches('.');
    OPENAI_NAMES
        .iter()
        .any(|domain| bare == *domain || bare.ends_with(&format!(".{domain}")))
}

fn valid_domain_name(raw: &str) -> bool {
    if raw.len() < 4 || raw.len() > 253 {
        return false;
    }
    let body = raw.strip_prefix('.').unwrap_or(raw);
    let parts: Vec<&str> = body.split('.').collect();
    if parts.len() < 2 {
        return false;
    }
    for (index, part) in parts.iter().enumerate() {
        if part.is_empty() || part.len() > 63 {
            return false;
        }
        let last = index + 1 == parts.len();
        if last {
            if part.len() < 2 || part.len() > 63 || !part.bytes().all(|b| b.is_ascii_alphabetic()) {
                return false;
            }
        } else {
            let bytes = part.as_bytes();
            if !bytes[0].is_ascii_alphanumeric()
                || !bytes[bytes.len() - 1].is_ascii_alphanumeric()
                || !bytes
                    .iter()
                    .all(|b| b.is_ascii_alphanumeric() || *b == b'-')
            {
                return false;
            }
        }
    }
    true
}

pub fn clean_names(value: Option<&Value>) -> Vec<String> {
    let mut names = Vec::new();
    let Some(items) = value.and_then(Value::as_array) else {
        return names;
    };
    for item in items {
        let Some(text) = item.as_str() else {
            continue;
        };
        let name = text.trim().to_ascii_lowercase();
        if valid_domain_name(&name) && !is_openai(&name) && !names.contains(&name) {
            names.push(name);
            if names.len() >= 50 {
                break;
            }
        }
    }
    names
}

fn is_public_ipv4(text: &str) -> bool {
    let parts: Vec<&str> = text.split('.').collect();
    if parts.len() != 4 {
        return false;
    }
    let mut octets = [0u16; 4];
    for (index, part) in parts.iter().enumerate() {
        if part.is_empty() || (part.len() > 1 && part.starts_with('0')) {
            return false;
        }
        let Ok(value) = part.parse::<u16>() else {
            return false;
        };
        if value > 255 {
            return false;
        }
        octets[index] = value;
    }
    let [a, b, c, _] = octets;
    if a == 0 || a == 10 || a == 127 || a >= 224 {
        return false;
    }
    if a == 100 && (64..=127).contains(&b) {
        return false;
    }
    if a == 169 && b == 254 {
        return false;
    }
    if a == 172 && (16..=31).contains(&b) {
        return false;
    }
    if a == 192 && b == 168 {
        return false;
    }
    if a == 198 && (b == 18 || b == 19) {
        return false;
    }
    let _ = c;
    true
}

pub fn clean_servers(value: Option<&Value>) -> Option<Vec<String>> {
    let items = value?.as_array()?;
    if items.is_empty() || items.len() > 8 {
        return None;
    }
    let mut servers = Vec::new();
    for item in items {
        let text = item.as_str()?.trim();
        if !is_public_ipv4(text) {
            return None;
        }
        if !servers.iter().any(|s: &String| s == text) {
            servers.push(text.to_string());
        }
    }
    Some(servers)
}

pub fn servers() -> Vec<String> {
    let settings = crate::settings::snapshot();
    clean_servers(settings.get("dnsServers"))
        .unwrap_or_else(|| BUILTIN_SERVERS.iter().map(|s| s.to_string()).collect())
}

pub fn openai_servers() -> Vec<String> {
    let mut result = vec![PAID_NODE_DNS.to_string()];
    for server in servers() {
        if server != PAID_NODE_DNS && !result.contains(&server) {
            result.push(server);
        }
    }
    result
}

pub fn v2_names() -> Vec<String> {
    let settings = crate::settings::snapshot();
    clean_names(settings.get("nrpt2"))
}

fn ag_allowed() -> bool {
    matches!(
        crate::settings::snapshot()
            .get("agState")
            .and_then(Value::as_str),
        None | Some("ok")
    )
}

pub fn active_v2_names() -> Vec<String> {
    if !ag_allowed() {
        return Vec::new();
    }
    v2_names()
}

pub fn pool_names() -> Vec<String> {
    let settings = crate::settings::snapshot();
    let mut result: Vec<String> = BUILTIN_POOL_NAMES.iter().map(|s| s.to_string()).collect();
    for name in clean_names(settings.get("nrptExtra"))
        .into_iter()
        .chain(active_v2_names())
    {
        if !result.contains(&name) {
            result.push(name);
        }
    }
    result
}

fn set_string_array(key: &str, values: &[String]) {
    crate::settings::set(
        key,
        Value::Array(values.iter().cloned().map(Value::String).collect()),
    );
}

pub fn update_extra_names(value: Option<&Value>, _reason: &str) {
    if !value.map(Value::is_array).unwrap_or(false) {
        return;
    }
    let fresh = clean_names(value);
    let settings = crate::settings::snapshot();
    let old = clean_names(settings.get("nrptExtra"));
    if fresh != old {
        set_string_array("nrptExtra", &fresh);
        if crate::core::is_on() && crate::settings::default_comss_dns() {
            std::thread::spawn(|| sync("список имён с сервера", None));
        }
    }
}

pub fn update_v2_names(value: Option<&Value>, _reason: &str) {
    if !value.map(Value::is_array).unwrap_or(false) {
        return;
    }
    let fresh = clean_names(value);
    if fresh != v2_names() {
        set_string_array("nrpt2", &fresh);
        if crate::core::is_on() {
            if crate::settings::default_comss_dns() {
                std::thread::spawn(|| sync("имена для 2.x с сервера", None));
            }
            if crate::settings::default_devtools() {
                std::thread::spawn(|| {
                    let _ = crate::envtools::sync("список nrpt2 с сервера", None);
                });
            }
        }
    }
}

pub fn update_servers(value: Option<&Value>, _reason: &str) {
    if value.is_none() {
        return;
    }
    let Some(fresh) = clean_servers(value) else {
        return;
    };
    let settings = crate::settings::snapshot();
    let old = servers();
    let stored = clean_servers(settings.get("dnsServers"));
    if stored.as_ref() == Some(&fresh) {
        return;
    }
    set_string_array("dnsServers", &fresh);
    if fresh != old && crate::core::is_on() && crate::settings::default_comss_dns() {
        std::thread::spawn(|| sync("адреса DNS с сервера", None));
    }
}

fn nrpt_remove_script() -> String {
    "$ErrorActionPreference = 'Stop'; Get-DnsClientNrptRule | Where-Object { $_.Comment -eq 'DeraDNS' } | ForEach-Object { Remove-DnsClientNrptRule -Name $_.Name -Force }".to_string()
}

fn quote_list(values: &[String]) -> String {
    values
        .iter()
        .map(|v| crate::winutil::ps_quote(v))
        .collect::<Vec<_>>()
        .join(",")
}

fn nrpt_script(on: bool) -> String {
    let remove = nrpt_remove_script();
    if !on {
        return format!("{remove}; Clear-DnsClientCache");
    }
    let mut namespaces = Vec::new();
    for name in OPENAI_NAMES {
        namespaces.push(name.to_string());
        namespaces.push(format!(".{name}"));
    }
    let openai = quote_list(&openai_servers());
    let pools = pool_names();
    let pool_servers = quote_list(&servers());
    let mut script = format!(
        "{remove}; Add-DnsClientNrptRule -Namespace {} -NameServers {openai} -Comment 'DeraDNS' | Out-Null; ",
        quote_list(&namespaces)
    );
    if !pools.is_empty() {
        script.push_str(&format!(
            "Add-DnsClientNrptRule -Namespace {} -NameServers {pool_servers} -Comment 'DeraDNS' | Out-Null; ",
            quote_list(&pools)
        ));
    }
    script.push_str("Clear-DnsClientCache");
    script
}

fn is_our_hosts_line(line: &str) -> bool {
    line.trim_end().to_ascii_lowercase().ends_with("# deradns")
}

fn hosts_fallback_names() -> Vec<String> {
    let mut names: Vec<String> = HOSTS_OPENAI.iter().map(|s| s.to_string()).collect();
    if ag_allowed() {
        for name in [
            "generativelanguage.googleapis.com",
            "cloudcode-pa.googleapis.com",
        ] {
            push_unique_ci(&mut names, name);
        }
        let v2 = active_v2_names();
        for name in &v2 {
            if !name.starts_with('.') {
                push_unique_ci(&mut names, name);
            }
        }
        if v2
            .iter()
            .any(|n| n.eq_ignore_ascii_case(".antigravity.google"))
        {
            push_unique_ci(&mut names, "www.antigravity.google");
        }
    }
    names
}

fn push_unique_ci(list: &mut Vec<String>, value: &str) {
    if !list.iter().any(|n| n.eq_ignore_ascii_case(value)) {
        list.push(value.to_string());
    }
}

fn write_hosts_lines(lines: &[String]) -> bool {
    let path = hosts_path();
    let contents = if lines.is_empty() {
        String::new()
    } else {
        format!("{}\r\n", lines.join("\r\n"))
    };
    for attempt in 0..3 {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        match std::fs::write(&path, contents.as_bytes()) {
            Ok(_) => return true,
            Err(_) if attempt < 2 => std::thread::sleep(Duration::from_millis(150)),
            Err(_) => return false,
        }
    }
    false
}

fn remove_hosts_lines() -> bool {
    let Ok(text) = std::fs::read_to_string(hosts_path()) else {
        return false;
    };
    let lines: Vec<String> = text.lines().map(str::to_string).collect();
    let kept: Vec<String> = lines
        .iter()
        .filter(|line| !is_our_hosts_line(line))
        .cloned()
        .collect();
    if kept.len() == lines.len() {
        return false;
    }
    write_hosts_lines(&kept)
}

fn write_hosts_fallback(names: &[String]) -> bool {
    let path = hosts_path();
    let mut lines: Vec<String> = match std::fs::read_to_string(&path) {
        Ok(text) => text
            .lines()
            .filter(|line| !is_our_hosts_line(line))
            .map(str::to_string)
            .collect(),
        Err(_) if !path.exists() => Vec::new(),
        Err(_) => return false,
    };
    for name in names {
        lines.push(format!("{PAID_NODE_DNS} {name} {HOSTS_MARKER}"));
    }
    write_hosts_lines(&lines)
}

fn flush_dns_cache() {
    let _ = crate::winutil::run_command(
        &crate::winutil::system32("ipconfig.exe"),
        &["/flushdns"],
        Duration::from_secs(10),
    );
}

fn resolve_ipv4(host: &str) -> Option<Vec<String>> {
    let host_owned = host.to_string();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let result = (host_owned.as_str(), 0u16)
            .to_socket_addrs()
            .ok()
            .map(|iter| {
                iter.filter_map(|addr| match addr.ip() {
                    IpAddr::V4(v4) => Some(v4.to_string()),
                    IpAddr::V6(_) => None,
                })
                .collect::<Vec<_>>()
            });
        let _ = tx.send(result);
    });
    rx.recv_timeout(Duration::from_millis(2500)).ok().flatten()
}

fn self_test_passed() -> bool {
    let mut hosts = vec!["codex-cloud-backend.chatgpt.com".to_string()];
    if ag_allowed()
        && active_v2_names()
            .iter()
            .any(|n| n == "daily-cloudcode-pa.googleapis.com")
    {
        hosts.push("daily-cloudcode-pa.googleapis.com".to_string());
    }
    let node_ips: Vec<&str> = crate::nodes::all().iter().map(|n| n.ip).collect();
    for host in hosts {
        let Some(addresses) = resolve_ipv4(&host) else {
            return false;
        };
        if !addresses
            .iter()
            .any(|ip| ip == PAID_NODE_DNS || node_ips.iter().any(|node_ip| *node_ip == ip))
        {
            return false;
        }
    }
    true
}

pub fn sync(_reason: &str, mode: Option<bool>) {
    let _guard = gate().lock().unwrap_or_else(|e| e.into_inner());
    let want = mode.unwrap_or_else(crate::core::is_on) && crate::settings::default_comss_dns();
    if !want {
        let _ = crate::winutil::powershell(&nrpt_script(false), Duration::from_secs(30));
        let removed_hosts = remove_hosts_lines();
        if removed_hosts {
            flush_dns_cache();
        }
        crate::settings::set("comssDnsHostsFallback", Value::Bool(false));
        crate::settings::set("comssDnsApplied", Value::Bool(false));
        return;
    }
    let had_old_hosts = remove_hosts_lines();
    let result = crate::winutil::powershell(&nrpt_script(true), Duration::from_secs(30));
    let nrpt_ok = result.code == 0 && self_test_passed();
    if !nrpt_ok {
        let _ = crate::winutil::powershell(&nrpt_script(false), Duration::from_secs(30));
    }
    let mut hosts_fallback = false;
    if !nrpt_ok {
        let names = hosts_fallback_names();
        hosts_fallback = write_hosts_fallback(&names);
        if hosts_fallback {
            flush_dns_cache();
        }
    } else if had_old_hosts {
        flush_dns_cache();
    }
    crate::settings::set("comssDnsHostsFallback", Value::Bool(hosts_fallback));
    crate::settings::set("comssDnsApplied", Value::Bool(nrpt_ok || hosts_fallback));
}

pub fn remove_now(_reason: &str) {
    let _guard = gate().lock().unwrap_or_else(|e| e.into_inner());
    let removed_hosts = remove_hosts_lines();
    if crate::settings::get_bool("comssDnsHostsFallback", false) {
        crate::settings::set("comssDnsHostsFallback", Value::Bool(false));
    }
    let _ = crate::winutil::powershell(&nrpt_script(false), Duration::from_secs(10));
    if crate::settings::get_bool("comssDnsApplied", false) {
        crate::settings::set("comssDnsApplied", Value::Bool(false));
    }
    if removed_hosts {
        flush_dns_cache();
    }
}

pub fn applied() -> bool {
    crate::settings::get_bool("comssDnsApplied", false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn domain_validation_matches_rules() {
        assert!(valid_domain_name("cursor.com"));
        assert!(valid_domain_name(".antigravity.google"));
        assert!(!valid_domain_name("localhost"));
        assert!(!valid_domain_name("-bad.com"));
        assert!(!valid_domain_name("bad-.com"));
        assert!(!valid_domain_name("bad..com"));
        assert!(is_public_ipv4("85.137.94.105"));
        assert!(!is_public_ipv4("192.168.1.1"));
        assert!(!is_public_ipv4("10.0.0.1"));
        assert!(!is_public_ipv4("100.64.0.1"));
    }
}
