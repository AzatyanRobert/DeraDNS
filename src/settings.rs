use serde_json::{Map, Value};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

pub const APP_NAME: &str = "DeraDNS";
pub const VERSION: &str = "2.1.0";

static SETTINGS_GATE: OnceLock<Mutex<()>> = OnceLock::new();

fn gate() -> &'static Mutex<()> {
    SETTINGS_GATE.get_or_init(|| Mutex::new(()))
}

pub fn appdata_dir() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join(APP_NAME)
}

pub fn data_path(name: &str) -> PathBuf {
    appdata_dir().join(name)
}

pub fn now_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn read_map(path: &PathBuf) -> Map<String, Value> {
    fs::read_to_string(path)
        .ok()
        .and_then(|text| {
            let clean = text.strip_prefix('\u{feff}').unwrap_or(&text);
            serde_json::from_str::<Value>(clean).ok()
        })
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default()
}

pub fn read_json(path: &PathBuf) -> Map<String, Value> {
    read_map(path)
}

pub fn write_json(path: &Path, map: &Map<String, Value>) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("не удалось создать папку данных: {e}"))?;
    }
    let text = serde_json::to_string_pretty(&Value::Object(map.clone()))
        .map_err(|e| format!("не удалось сохранить JSON: {e}"))?;
    let tmp = path.with_file_name(format!(
        ".{}.{}.tmp",
        path.file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("data.json"),
        std::process::id()
    ));
    fs::write(&tmp, text).map_err(|e| format!("не удалось записать {}: {e}", tmp.display()))?;
    if let Err(error) = crate::winutil::replace_file(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(error);
    }
    Ok(())
}

pub fn snapshot() -> Map<String, Value> {
    let _guard = gate().lock().unwrap_or_else(|e| e.into_inner());
    read_map(&data_path("settings.json"))
}

pub fn get_bool(key: &str, default: bool) -> bool {
    snapshot()
        .get(key)
        .and_then(Value::as_bool)
        .unwrap_or(default)
}

pub fn get_str(key: &str, default: &str) -> String {
    snapshot()
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or(default)
        .to_string()
}

pub fn set(key: &str, value: Value) {
    let _guard = gate().lock().unwrap_or_else(|e| e.into_inner());
    let path = data_path("settings.json");
    let mut map = read_map(&path);
    map.insert(key.to_string(), value);
    if let Err(error) = write_json(&path, &map) {
        // A silent failure is preferable to a crash in UI callbacks. No log files.
        eprintln!("{error}");
    }
}

pub fn patch<F: FnOnce(&mut Map<String, Value>)>(change: F) {
    if let Err(error) = try_patch(change) {
        eprintln!("{error}");
    }
}

pub fn try_patch<F: FnOnce(&mut Map<String, Value>)>(change: F) -> Result<(), String> {
    let _guard = gate().lock().unwrap_or_else(|e| e.into_inner());
    let path = data_path("settings.json");
    let mut map = read_map(&path);
    change(&mut map);
    write_json(&path, &map)
}

pub fn remove_key(key: &str) {
    patch(|map| {
        map.remove(key);
    });
}

pub fn cleanup_legacy_logs() {
    for name in ["log.txt", "log.1.txt"] {
        let _ = fs::remove_file(data_path(name));
    }
}

pub fn default_comss_dns() -> bool {
    get_bool("comssDns", true)
}

pub fn default_devtools() -> bool {
    get_bool("devToolsProxy", false)
}

pub fn default_autostart() -> bool {
    get_bool("autoStart2", true)
}

pub fn last_mode() -> String {
    get_str("lastMode", "off")
}
