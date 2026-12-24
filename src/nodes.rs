use serde_json::{Map, Value};
use std::sync::OnceLock;
use std::time::Duration;
use url::Url;

#[derive(Debug, Clone, Copy)]
pub struct AppNode {
    pub id: &'static str,
    pub pac_url: &'static str,
    pub dev_proxy: &'static str,
    pub pass_url: &'static str,
    pub ip: &'static str,
}

const NL1: AppNode = AppNode {
    id: "nl1",
    pac_url: "https://ai.comss.one/proxy-v2.pac",
    dev_proxy: "80.74.27.193:8890",
    pass_url: "https://80.74.27.193/pass",
    ip: "80.74.27.193",
};
const NL2: AppNode = AppNode {
    id: "nl2",
    pac_url: "https://ai.comss.one/proxy-nl2-v2.pac",
    dev_proxy: "85.137.94.105:8890",
    pass_url: "https://85.137.94.105:9443/pass",
    ip: "85.137.94.105",
};

pub const LEGACY_PAC_URLS: [&str; 3] = [
    "https://ai.comss.one/proxy.pac",
    "https://ai.comss.one/proxy-nl2.pac",
    "https://ai.comss.one/proxy_free.pac",
];

pub fn all() -> &'static [AppNode; 2] {
    static ALL: [AppNode; 2] = [NL1, NL2];
    &ALL
}

pub fn current() -> &'static AppNode {
    static CURRENT: OnceLock<()> = OnceLock::new();
    let _ = CURRENT;
    let id = crate::settings::get_str("appNode", "nl1");
    all().iter().find(|node| node.id == id).unwrap_or(&all()[0])
}

pub fn pin(id: &str) {
    if let Some(node) = all().iter().find(|node| node.id == id) {
        remember(node);
    }
}

fn remember(node: &AppNode) {
    crate::settings::patch(|map| {
        map.insert("appNode".to_string(), Value::String(node.id.to_string()));
        map.insert(
            "appNodeChosenAt".to_string(),
            Value::Number(crate::settings::now_unix_ms().into()),
        );
    });
}

fn parse_positive(value: &Value, key: &str) -> Option<f64> {
    value.get(key).and_then(|v| {
        v.as_f64()
            .or_else(|| v.as_i64().map(|n| n as f64))
            .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
    })
}

pub fn choose(reason: &str) -> &'static AppNode {
    let previous = current();
    let mut weights: Option<Vec<(&'static AppNode, f64)>> = None;
    let options = crate::http::HttpOptions {
        timeout: Some(Duration::from_secs(4)),
        headers: vec![("Cache-Control".to_string(), "no-cache".to_string())],
        ..Default::default()
    };
    match crate::http::get("https://ai.comss.one/nodes.json", &options) {
        Ok(response) if (200..300).contains(&response.status) => {
            if let Ok(Value::Object(data)) = serde_json::from_str::<Value>(&response.body) {
                apply_nodes_config(&data, reason);
                if let Some(items) = data.get("nodes").and_then(Value::as_array) {
                    let mut parsed = Vec::new();
                    for item in items {
                        let Some(id) = item.get("id").and_then(Value::as_str) else {
                            continue;
                        };
                        let Some(weight) = parse_positive(item, "weight") else {
                            continue;
                        };
                        if item.get("up").and_then(Value::as_bool) == Some(false) || weight <= 0.0 {
                            continue;
                        }
                        if let Some(node) = all().iter().find(|n| n.id == id) {
                            parsed.push((node, weight));
                        }
                    }
                    weights = Some(parsed);
                }
            }
        }
        Ok(response) => {
            let _ = (reason, response.status);
        }
        Err(_) => {}
    }
    let Some(mut candidates) = weights else {
        remember(previous);
        return previous;
    };
    if candidates.is_empty() {
        remember(previous);
        return previous;
    }
    let failing: Vec<&'static str> = candidates
        .iter()
        .filter(|(node, _)| {
            crate::pass::fail_run(node.id) >= 3 || crate::pass::proxy_fail_run(node.id) >= 2
        })
        .map(|(node, _)| node.id)
        .collect();
    if !failing.is_empty() && failing.len() < candidates.len() {
        candidates.retain(|(node, _)| !failing.contains(&node.id));
    }
    let total: f64 = candidates.iter().map(|(_, weight)| *weight).sum();
    if !total.is_finite() || total <= 0.0 {
        remember(previous);
        return previous;
    }
    let mut pick = fastrand::f64() * total;
    let mut chosen = candidates.last().map(|(node, _)| *node).unwrap_or(previous);
    for (node, weight) in &candidates {
        pick -= *weight;
        if pick <= 0.0 {
            chosen = *node;
            break;
        }
    }
    remember(chosen);
    chosen
}

fn apply_nodes_config(data: &Map<String, Value>, reason: &str) {
    crate::dns::update_extra_names(data.get("nrpt"), reason);
    crate::dns::update_v2_names(data.get("nrpt2"), reason);
    crate::dns::update_servers(data.get("dns"), reason);
    crate::pass::update_config(data.get("pass"), reason);
}

pub fn is_our_pac_url(value: Option<&str>) -> bool {
    let Some(raw) = value.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    if all().iter().any(|n| n.pac_url.eq_ignore_ascii_case(raw))
        || LEGACY_PAC_URLS.iter().any(|u| u.eq_ignore_ascii_case(raw))
    {
        return true;
    }
    if let Ok(url) = Url::parse(raw) {
        if url.scheme() == "http"
            && url.host_str() == Some("127.0.0.1")
            && url.path().eq_ignore_ascii_case("/proxy.pac")
        {
            if let Some(port) = url.port() {
                return port == crate::pac::current_port() || (19823..=19834).contains(&port);
            }
        }
    }
    false
}
