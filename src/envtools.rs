use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use url::Url;
use windows_sys::Win32::System::Registry::HKEY_CURRENT_USER;

const ENV_KEY: &str = "Environment";
const DEV_VARS: [&str; 3] = ["HTTP_PROXY", "HTTPS_PROXY", "NO_PROXY"];
const BASE_NO_PROXY: [&str; 36] = [
    "localhost",
    "127.0.0.1",
    "::1",
    "*.local",
    "registry.npmjs.org",
    "registry.yarnpkg.com",
    "pypi.org",
    "files.pythonhosted.org",
    "crates.io",
    "index.crates.io",
    "static.crates.io",
    "proxy.golang.org",
    "sum.golang.org",
    "api.nuget.org",
    "rubygems.org",
    "repo.maven.apache.org",
    "github.com",
    "codeload.github.com",
    "objects.githubusercontent.com",
    "raw.githubusercontent.com",
    ".ru",
    ".su",
    ".xn--p1ai",
    "yandex.net",
    ".yandex.net",
    "yandex.com",
    ".yandex.com",
    "yastatic.net",
    ".yastatic.net",
    "yandexcloud.net",
    ".yandexcloud.net",
    "yandex.cloud",
    ".yandex.cloud",
    "daily-cloudcode-pa.googleapis.com",
    "antigravity.google",
    ".antigravity.google",
];
const GROK_VAR: &str = "SAND_HTTPS_PROXY";

static ENV_GATE: OnceLock<Mutex<()>> = OnceLock::new();
static ORPHAN_CHECKED: AtomicBool = AtomicBool::new(false);
static GROK_ORPHAN_CHECKED: AtomicBool = AtomicBool::new(false);

fn gate() -> &'static Mutex<()> {
    ENV_GATE.get_or_init(|| Mutex::new(()))
}

fn dev_backup_path() -> PathBuf {
    crate::settings::data_path("env-backup.json")
}

fn grok_backup_path() -> PathBuf {
    crate::settings::data_path("grokbot-env-backup.json")
}

fn cursor_backup_path() -> PathBuf {
    crate::settings::data_path("cursor-proxy-backup.json")
}

fn cursor_dir() -> PathBuf {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Cursor")
}

fn cursor_settings_path() -> PathBuf {
    cursor_dir().join("User").join("settings.json")
}

pub fn dev_proxy_url() -> Option<String> {
    let user = get_var("DERADNS_DEV_USER")?;
    let secret = get_var("DERADNS_DEV_SECRET")?;
    let mut url = Url::parse(&format!("http://{}", crate::nodes::current().dev_proxy)).ok()?;
    url.set_username(&user).ok()?;
    url.set_password(Some(&secret)).ok()?;
    Some(url.as_str().trim_end_matches('/').to_owned())
}

pub fn grok_proxy_url() -> String {
    format!("http://{}:8889", crate::nodes::current().ip)
}

fn get_var(name: &str) -> Option<String> {
    crate::winutil::reg_get_string(HKEY_CURRENT_USER, ENV_KEY, name).filter(|s| !s.is_empty())
}

fn set_vars(values: &HashMap<String, Option<String>>) {
    for (name, value) in values {
        match value {
            Some(value) => {
                let _ = crate::winutil::reg_set_string(HKEY_CURRENT_USER, ENV_KEY, name, value);
            }
            None => crate::winutil::reg_delete_value(HKEY_CURRENT_USER, ENV_KEY, name),
        }
    }
    crate::winutil::notify_environment_changed();
}

fn split_no_proxy(value: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for item in value.split([',', ' ', '\t', ';']) {
        let item = item.trim();
        if item.is_empty() {
            continue;
        }
        if seen.insert(item.to_ascii_lowercase()) {
            result.push(item.to_string());
        }
    }
    result
}

fn expand_v2(names: &[String]) -> Vec<String> {
    let mut result = Vec::new();
    for name in names {
        let name = name.trim().to_ascii_lowercase();
        if name.is_empty() {
            continue;
        }
        if let Some(bare) = name.strip_prefix('.') {
            if !bare.is_empty() {
                result.push(bare.to_string());
            }
            result.push(name);
        } else {
            result.push(name);
        }
    }
    result
}

fn current_no_proxy_list() -> Vec<String> {
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for item in BASE_NO_PROXY
        .iter()
        .map(|s| s.to_string())
        .chain(expand_v2(&crate::dns::v2_names()))
    {
        if seen.insert(item.to_ascii_lowercase()) {
            result.push(item);
        }
    }
    result
}

fn saved_added_no_proxy() -> Vec<String> {
    let settings = crate::settings::snapshot();
    settings
        .get("devToolsAddedNoProxy")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn remember_added_no_proxy(items: &[String]) {
    let mut seen = HashSet::new();
    let mut result = Vec::new();
    for item in saved_added_no_proxy()
        .into_iter()
        .chain(items.iter().cloned())
    {
        if seen.insert(item.to_ascii_lowercase()) {
            result.push(item);
        }
    }
    crate::settings::set(
        "devToolsAddedNoProxy",
        Value::Array(result.into_iter().map(Value::String).collect()),
    );
}

fn removable_keys() -> HashSet<String> {
    current_no_proxy_list()
        .into_iter()
        .chain(saved_added_no_proxy())
        .map(|s| s.to_ascii_lowercase())
        .collect()
}

fn merge_no_proxy(current: Option<&str>) -> String {
    let list = current_no_proxy_list();
    let keys: HashSet<String> = list.iter().map(|s| s.to_ascii_lowercase()).collect();
    let mut result = list;
    for item in split_no_proxy(current.unwrap_or("")) {
        if !keys.contains(&item.to_ascii_lowercase()) {
            result.push(item);
        }
    }
    result.join(",")
}

fn has_all_ours(current: Option<&str>) -> bool {
    let have: HashSet<String> = split_no_proxy(current.unwrap_or(""))
        .into_iter()
        .map(|s| s.to_ascii_lowercase())
        .collect();
    current_no_proxy_list()
        .iter()
        .all(|item| have.contains(&item.to_ascii_lowercase()))
}

fn strip_no_proxy(current: Option<&str>, before: Option<&str>) -> Option<String> {
    let remove = removable_keys();
    let keep: HashSet<String> = split_no_proxy(before.unwrap_or(""))
        .into_iter()
        .map(|s| s.to_ascii_lowercase())
        .collect();
    let result: Vec<String> = split_no_proxy(current.unwrap_or(""))
        .into_iter()
        .filter(|item| {
            let key = item.to_ascii_lowercase();
            !remove.contains(&key) || keep.contains(&key)
        })
        .collect();
    (!result.is_empty()).then(|| result.join(","))
}

fn expected_values(
    proxy: String,
    current_no_proxy: Option<&str>,
) -> HashMap<String, Option<String>> {
    let mut values = HashMap::new();

    values.insert("HTTP_PROXY".to_string(), Some(proxy.clone()));
    values.insert("HTTPS_PROXY".to_string(), Some(proxy));
    values.insert(
        "NO_PROXY".to_string(),
        Some(merge_no_proxy(current_no_proxy)),
    );
    values
}

fn apply_dev_vars(proxy: String) -> bool {
    let mut current = HashMap::new();
    for name in DEV_VARS {
        current.insert(name.to_string(), get_var(name));
    }
    if !dev_backup_path().exists() {
        let mut values = Map::new();
        for name in DEV_VARS {
            let value = current.get(name).cloned().flatten();
            let saved = if name == "NO_PROXY" {
                value
            } else {
                value.filter(|v| !is_our_proxy(Some(v)))
            };
            values.insert(
                name.to_string(),
                saved.map(Value::String).unwrap_or(Value::Null),
            );
        }
        let mut backup = Map::new();
        backup.insert(
            "savedAt".to_string(),
            Value::Number(crate::settings::now_unix_ms().into()),
        );
        backup.insert("values".to_string(), Value::Object(values));
        if crate::settings::write_json(&dev_backup_path(), &backup).is_err() {
            return false;
        }
    }
    remember_added_no_proxy(&current_no_proxy_list());
    let no_proxy = current.get("NO_PROXY").cloned().flatten();
    let expected = expected_values(proxy, no_proxy.as_deref());
    set_vars(&expected);
    if expected.iter().any(|(name, value)| get_var(name) != *value) {
        clear_dev_vars();
        return false;
    }
    true
}

fn restore_dev_values() -> HashMap<String, Option<String>> {
    let mut values: HashMap<String, Option<String>> = DEV_VARS
        .iter()
        .map(|name| (name.to_string(), None))
        .collect();
    let backup = crate::settings::read_json(&dev_backup_path());
    if let Some(saved) = backup.get("values").and_then(Value::as_object) {
        for name in DEV_VARS {
            if let Some(value) = saved
                .get(name)
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            {
                values.insert(name.to_string(), Some(value.to_string()));
            }
        }
    }
    for name in ["HTTP_PROXY", "HTTPS_PROXY"] {
        if !is_our_proxy(get_var(name).as_deref()) {
            values.remove(name);
        }
    }
    let current_np = get_var("NO_PROXY");
    let saved_np = values.get("NO_PROXY").cloned().flatten();
    values.insert(
        "NO_PROXY".to_string(),
        strip_no_proxy(current_np.as_deref(), saved_np.as_deref()),
    );
    values
}

fn clear_dev_vars() -> bool {
    let values = restore_dev_values();
    set_vars(&values);
    if values.iter().any(|(name, value)| get_var(name) != *value) {
        return false;
    }
    let _ = fs::remove_file(dev_backup_path());
    crate::settings::remove_key("devToolsAddedNoProxy");
    true
}

fn is_our_proxy(value: Option<&str>) -> bool {
    let Some(value) = value else { return false };
    let Ok(url) = Url::parse(value) else {
        return false;
    };
    let Some(host) = url.host_str() else {
        return false;
    };
    let hosts_ok = host.eq_ignore_ascii_case("ai.comss.one")
        || crate::nodes::all()
            .iter()
            .any(|n| n.ip.eq_ignore_ascii_case(host));
    hosts_ok && matches!(url.port(), Some(8888 | 8890))
}

fn is_our_grok_proxy(value: Option<&str>) -> bool {
    let Some(value) = value else { return false };
    let Ok(url) = Url::parse(value.trim()) else {
        return false;
    };
    let Some(host) = url.host_str() else {
        return false;
    };
    let hosts_ok = host.eq_ignore_ascii_case("ai.comss.one")
        || crate::nodes::all()
            .iter()
            .any(|n| n.ip.eq_ignore_ascii_case(host));
    hosts_ok && matches!(url.port(), Some(8888..=8890))
}

fn restore_grok_env() {
    let mut restore: Option<String> = None;
    if grok_backup_path().exists() {
        let backup = crate::settings::read_json(&grok_backup_path());
        if let Some(value) = backup.get("value").and_then(Value::as_str) {
            if !value.trim().is_empty() && !is_our_grok_proxy(Some(value)) {
                restore = Some(value.to_string());
            }
        }
    }
    let current = get_var(GROK_VAR);
    if is_our_grok_proxy(current.as_deref()) {
        set_vars(&HashMap::from([(GROK_VAR.to_string(), restore.clone())]));
        if get_var(GROK_VAR) != restore {
            return;
        }
    }
    let _ = fs::remove_file(grok_backup_path());
    if crate::settings::get_bool("grokBotProxyApplied", false) {
        crate::settings::set("grokBotProxyApplied", Value::Bool(false));
    }
}

fn apply_grok_env() {
    let current = get_var(GROK_VAR);
    let proxy = grok_proxy_url();
    if current.as_deref() != Some(proxy.as_str()) {
        if !grok_backup_path().exists() {
            if let Some(value) = current.as_ref().filter(|v| !is_our_grok_proxy(Some(v))) {
                let mut backup = Map::new();
                backup.insert(
                    "savedAt".to_string(),
                    Value::Number(crate::settings::now_unix_ms().into()),
                );
                backup.insert("value".to_string(), Value::String(value.clone()));
                if crate::settings::write_json(&grok_backup_path(), &backup).is_err() {
                    return;
                }
            }
        }
        let mut vars = HashMap::new();
        vars.insert(GROK_VAR.to_string(), Some(proxy));
        set_vars(&vars);
    }
    if !crate::settings::get_bool("grokBotProxyApplied", false) {
        crate::settings::set("grokBotProxyApplied", Value::Bool(true));
    }
}

fn parse_jsonc(text: &str) -> Option<Map<String, Value>> {
    let text = text.trim_start_matches('\u{feff}');
    if text.trim().is_empty() {
        return Some(Map::new());
    }
    if let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(text) {
        return Some(obj);
    }
    json5::from_str::<Value>(text)
        .ok()
        .and_then(|value| value.as_object().cloned())
}

fn read_cursor_settings() -> Option<(Map<String, Value>, bool)> {
    let path = cursor_settings_path();
    if !path.exists() {
        return Some((Map::new(), false));
    }
    let text = fs::read_to_string(&path).ok()?;
    parse_jsonc(&text).map(|map| (map, true))
}

fn write_cursor_settings(map: &Map<String, Value>) -> bool {
    let path = cursor_settings_path();
    for attempt in 0..3 {
        match crate::settings::write_json(&path, map) {
            Ok(_) => return true,
            Err(_) if attempt < 2 => std::thread::sleep(std::time::Duration::from_millis(100)),
            Err(_) => return false,
        }
    }
    false
}

fn read_cursor_proxy() -> Option<String> {
    let (map, _) = read_cursor_settings()?;
    map.get("http.proxy")
        .and_then(Value::as_str)
        .map(str::to_string)
}

fn apply_cursor() {
    if !cursor_dir().exists() {
        return;
    }
    let Some((mut map, existed)) = read_cursor_settings() else {
        return;
    };
    let proxy = grok_proxy_url();
    if !cursor_backup_path().exists() {
        let old_proxy = map
            .get("http.proxy")
            .and_then(Value::as_str)
            .map(str::to_string);
        let old_support = map
            .get("http.proxySupport")
            .and_then(Value::as_str)
            .map(str::to_string);
        let ours = is_our_grok_proxy(old_proxy.as_deref());
        let had_proxy = !ours && old_proxy.is_some();
        let support_is_override = old_support
            .as_deref()
            .map(|s| s.eq_ignore_ascii_case("override"))
            .unwrap_or(false);
        let had_support = !(ours && support_is_override)
            && old_support
                .as_deref()
                .map(|s| !s.is_empty())
                .unwrap_or(false);
        let mut backup = Map::new();
        backup.insert(
            "savedAt".to_string(),
            Value::Number(crate::settings::now_unix_ms().into()),
        );
        backup.insert("existed".to_string(), Value::Bool(existed));
        backup.insert("hadProxy".to_string(), Value::Bool(had_proxy));
        backup.insert(
            "proxy".to_string(),
            old_proxy
                .filter(|_| had_proxy)
                .map(Value::String)
                .unwrap_or(Value::Null),
        );
        backup.insert("hadSupport".to_string(), Value::Bool(had_support));
        backup.insert(
            "support".to_string(),
            old_support
                .filter(|_| had_support)
                .map(Value::String)
                .unwrap_or(Value::Null),
        );
        if crate::settings::write_json(&cursor_backup_path(), &backup).is_err() {
            return;
        }
    }
    let old_proxy = map.get("http.proxy").and_then(Value::as_str).unwrap_or("");
    let old_support = map
        .get("http.proxySupport")
        .and_then(Value::as_str)
        .unwrap_or("");
    if old_proxy != proxy || old_support != "override" {
        map.insert("http.proxy".to_string(), Value::String(proxy.clone()));
        map.insert(
            "http.proxySupport".to_string(),
            Value::String("override".to_string()),
        );
        if write_cursor_settings(&map) && !crate::settings::get_bool("grokBuildProxyApplied", false)
        {
            crate::settings::set("grokBuildProxyApplied", Value::Bool(true));
        }
    }
}

fn restore_cursor() {
    let backup = crate::settings::read_json(&cursor_backup_path());
    let had_proxy = backup.get("hadProxy").and_then(Value::as_bool) == Some(true);
    let saved_proxy = backup
        .get("proxy")
        .and_then(Value::as_str)
        .map(str::to_string);
    let restore_proxy = if had_proxy && !is_our_grok_proxy(saved_proxy.as_deref()) {
        saved_proxy
    } else {
        None
    };
    let had_support = backup.get("hadSupport").and_then(Value::as_bool) == Some(true);
    let saved_support = backup
        .get("support")
        .and_then(Value::as_str)
        .map(str::to_string);
    let restore_support = if had_support
        && saved_support
            .as_deref()
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false)
    {
        saved_support
    } else {
        None
    };
    let Some((mut map, exists)) = read_cursor_settings() else {
        return;
    };
    if exists {
        let mut changed = false;
        let old_proxy = map
            .get("http.proxy")
            .and_then(Value::as_str)
            .map(str::to_string);
        let old_support = map
            .get("http.proxySupport")
            .and_then(Value::as_str)
            .map(str::to_string);
        if is_our_grok_proxy(old_proxy.as_deref()) {
            if let Some(proxy) = restore_proxy {
                map.insert("http.proxy".to_string(), Value::String(proxy));
            } else {
                map.remove("http.proxy");
            }
            changed = true;
        }
        if old_support
            .as_deref()
            .map(|s| s.eq_ignore_ascii_case("override"))
            .unwrap_or(false)
        {
            if let Some(support) = restore_support {
                if old_support.as_deref() != Some(support.as_str()) {
                    map.insert("http.proxySupport".to_string(), Value::String(support));
                    changed = true;
                }
            } else {
                map.remove("http.proxySupport");
                changed = true;
            }
        }
        if changed && !write_cursor_settings(&map) {
            return;
        }
    }
    let _ = fs::remove_file(cursor_backup_path());
    if crate::settings::get_bool("grokBuildProxyApplied", false) {
        crate::settings::set("grokBuildProxyApplied", Value::Bool(false));
    }
}

fn sync_dev(reason: &str, mode: Option<bool>) {
    let proxy = dev_proxy_url().filter(|_| {
        crate::settings::get_bool("devToolsProxy", false) && mode.unwrap_or_else(crate::core::is_on)
    });
    let want = proxy.is_some();
    let applied = crate::settings::get_bool("devToolsProxyApplied", false);
    if want == applied {
        if let Some(proxy) = proxy {
            let current = get_var("NO_PROXY");
            let expected = expected_values(proxy, current.as_deref());
            let changed = get_var("HTTP_PROXY") != expected.get("HTTP_PROXY").cloned().flatten()
                || get_var("HTTPS_PROXY") != expected.get("HTTPS_PROXY").cloned().flatten()
                || !has_all_ours(current.as_deref());
            if changed {
                remember_added_no_proxy(&current_no_proxy_list());
                set_vars(&expected);
            }
        } else if !ORPHAN_CHECKED.swap(true, Ordering::SeqCst)
            && (is_our_proxy(get_var("HTTP_PROXY").as_deref())
                || is_our_proxy(get_var("HTTPS_PROXY").as_deref()))
        {
            if dev_backup_path().exists() {
                clear_dev_vars();
            } else {
                let mut vars = HashMap::new();
                if is_our_proxy(get_var("HTTP_PROXY").as_deref()) {
                    vars.insert("HTTP_PROXY".to_string(), None);
                }
                if is_our_proxy(get_var("HTTPS_PROXY").as_deref()) {
                    vars.insert("HTTPS_PROXY".to_string(), None);
                }
                let removable = removable_keys();
                let current_np = get_var("NO_PROXY");
                if split_no_proxy(current_np.as_deref().unwrap_or(""))
                    .iter()
                    .any(|e| removable.contains(&e.to_ascii_lowercase()))
                {
                    vars.insert(
                        "NO_PROXY".to_string(),
                        strip_no_proxy(current_np.as_deref(), None),
                    );
                }
                set_vars(&vars);
                crate::settings::remove_key("devToolsAddedNoProxy");
            }
        }
        return;
    }
    let success = if let Some(proxy) = proxy {
        apply_dev_vars(proxy)
    } else {
        clear_dev_vars()
    };
    if success {
        crate::settings::set("devToolsProxyApplied", Value::Bool(want));
    }
    let _ = reason;
}

fn sync_grok(reason: &str, mode: Option<bool>) {
    let want = mode.unwrap_or_else(crate::core::is_on);
    let grok_applied = crate::settings::get_bool("grokBotProxyApplied", false);
    let cursor_applied = crate::settings::get_bool("grokBuildProxyApplied", false);
    let orphan = !want && !GROK_ORPHAN_CHECKED.swap(true, Ordering::SeqCst);
    if want {
        apply_grok_env();
    } else if grok_applied || (orphan && is_our_grok_proxy(get_var(GROK_VAR).as_deref())) {
        restore_grok_env();
    }
    if want {
        apply_cursor();
    } else if cursor_applied
        || cursor_backup_path().exists()
        || (orphan && is_our_grok_proxy(read_cursor_proxy().as_deref()))
    {
        restore_cursor();
    }
    let _ = reason;
}

pub fn sync(reason: &str, mode: Option<bool>) -> Result<(), String> {
    let _guard = gate().lock().unwrap_or_else(|e| e.into_inner());
    sync_dev(reason, mode);
    sync_grok(reason, mode);
    Ok(())
}

pub fn restore_now() {
    let _guard = gate().lock().unwrap_or_else(|e| e.into_inner());
    let dev_backup = dev_backup_path().exists();
    let current_dev_ours = is_our_proxy(get_var("HTTP_PROXY").as_deref())
        || is_our_proxy(get_var("HTTPS_PROXY").as_deref());
    if crate::settings::get_bool("devToolsProxyApplied", false) || current_dev_ours {
        if dev_backup {
            clear_dev_vars();
        } else {
            let mut vars = HashMap::new();
            for name in ["HTTP_PROXY", "HTTPS_PROXY"] {
                if is_our_proxy(get_var(name).as_deref()) {
                    vars.insert(name.to_string(), None);
                }
            }
            let removable = removable_keys();
            let current_np = get_var("NO_PROXY");
            if split_no_proxy(current_np.as_deref().unwrap_or(""))
                .iter()
                .any(|e| removable.contains(&e.to_ascii_lowercase()))
            {
                vars.insert(
                    "NO_PROXY".to_string(),
                    strip_no_proxy(current_np.as_deref(), None),
                );
            }
            if !vars.is_empty() {
                set_vars(&vars);
            }
            crate::settings::remove_key("devToolsAddedNoProxy");
        }
        if !dev_backup_path().exists() && crate::settings::get_bool("devToolsProxyApplied", false) {
            crate::settings::set("devToolsProxyApplied", Value::Bool(false));
        }
    }
    if crate::settings::get_bool("grokBotProxyApplied", false)
        || is_our_grok_proxy(get_var(GROK_VAR).as_deref())
    {
        restore_grok_env();
    }
    if crate::settings::get_bool("grokBuildProxyApplied", false)
        || cursor_backup_path().exists()
        || is_our_grok_proxy(read_cursor_proxy().as_deref())
    {
        restore_cursor();
    }
}

pub fn devtools_applied() -> bool {
    crate::settings::get_bool("devToolsProxyApplied", false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_proxy_restores_overlapping_user_entries() {
        let original = format!("example.test,{}", BASE_NO_PROXY[0]);
        let merged = merge_no_proxy(Some(&original));
        let restored = strip_no_proxy(Some(&merged), Some(&original)).unwrap();
        let entries = split_no_proxy(&restored);
        assert_eq!(entries.len(), 2);
        assert!(entries.contains(&BASE_NO_PROXY[0].to_string()));
    }

    #[test]
    fn no_proxy_merging_keeps_user_entries() {
        let merged = merge_no_proxy(Some("example.test,github.com,localhost"));
        assert!(merged.contains("example.test"));
        assert!(merged.contains("github.com"));
        assert!(has_all_ours(Some(&merged)));
    }

    #[test]
    fn jsonc_parser_accepts_cursor_settings() {
        assert!(parse_jsonc("\u{feff}{}").is_some());
        let parsed =
            parse_jsonc("{\n // comment\n \"http.proxy\": \"http://example.test:8080\",\n}\n")
                .unwrap();
        assert_eq!(
            parsed.get("http.proxy").and_then(Value::as_str),
            Some("http://example.test:8080")
        );
    }
}
