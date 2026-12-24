use serde_json::{Map, Value};
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;
use windows_sys::Win32::Networking::WinInet::{
    InternetSetOptionW, INTERNET_OPTION_REFRESH, INTERNET_OPTION_SETTINGS_CHANGED,
};
use windows_sys::Win32::System::Registry::HKEY_CURRENT_USER;

const INTERNET_SETTINGS: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings";
static ADV_PROXY: OnceLock<bool> = OnceLock::new();

pub fn wininet() -> Option<String> {
    crate::winutil::reg_get_string(HKEY_CURRENT_USER, INTERNET_SETTINGS, "AutoConfigURL")
        .filter(|s| !s.trim().is_empty())
}

fn set_wininet(url: Option<&str>) -> Result<(), String> {
    if let Some(url) = url {
        crate::winutil::reg_set_string(HKEY_CURRENT_USER, INTERNET_SETTINGS, "AutoConfigURL", url)?;
    } else {
        crate::winutil::reg_delete_value(HKEY_CURRENT_USER, INTERNET_SETTINGS, "AutoConfigURL");
    }
    unsafe {
        InternetSetOptionW(
            std::ptr::null_mut(),
            INTERNET_OPTION_SETTINGS_CHANGED,
            std::ptr::null(),
            0,
        );
        InternetSetOptionW(
            std::ptr::null_mut(),
            INTERNET_OPTION_REFRESH,
            std::ptr::null(),
            0,
        );
    }
    Ok(())
}

pub fn has_adv_proxy() -> bool {
    *ADV_PROXY.get_or_init(|| {
        crate::winutil::netsh(&["winhttp", "show", "advproxy"], Duration::from_secs(15)).code == 0
    })
}

fn parse_autoconfig_url(output: &str) -> Option<String> {
    let lower = output.to_ascii_lowercase();
    let key = lower.find("autoconfigurl")?;
    let rest = &output[key + "autoconfigurl".len()..];
    let colon = rest.find(':')?;
    let rest = &rest[colon + 1..];
    let first = rest.find('"')?;
    let rest = &rest[first + 1..];
    let end = rest.find('"')?;
    let value = &rest[..end];
    if value.is_empty() {
        None
    } else {
        Some(value.to_string())
    }
}

fn winhttp(scope: &str) -> Result<String, String> {
    let result = crate::winutil::netsh(
        &[
            "winhttp",
            "show",
            "advproxy",
            &format!("setting-scope={scope}"),
        ],
        Duration::from_secs(15),
    );
    if result.code != 0 || !result.stdout.to_ascii_lowercase().contains("autoconfigurl") {
        return Err(format!("Не удалось прочитать настройки WinHTTP ({scope})."));
    }
    Ok(result.stdout)
}

fn legacy_is_direct(dump: &str) -> bool {
    let mut direct = false;
    for line in dump.lines().map(str::trim) {
        if line.eq_ignore_ascii_case("reset proxy") {
            direct = true;
        } else if line.to_ascii_lowercase().starts_with("set ") {
            return false;
        }
    }
    direct
}

fn winhttp_settings(output: &str, pac: &str) -> Map<String, Value> {
    let mut settings = Map::new();
    settings.insert("Proxy".to_string(), Value::String(String::new()));
    settings.insert("ProxyBypass".to_string(), Value::String(String::new()));
    settings.insert("AutoconfigUrl".to_string(), Value::String(pac.to_string()));
    settings.insert("AutoDetect".to_string(), Value::Bool(false));
    for line in output.lines() {
        let Some((key, raw)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim().trim_matches('"');
        let raw = raw.trim().trim_end_matches(',').trim_matches('"');
        if key.eq_ignore_ascii_case("AutoDetect") {
            settings.insert(
                "AutoDetect".into(),
                Value::Bool(raw.eq_ignore_ascii_case("true") || raw == "1"),
            );
        } else if let Some(name) = ["Proxy", "ProxyBypass"]
            .into_iter()
            .find(|k| k.eq_ignore_ascii_case(key))
        {
            settings.insert(name.into(), Value::String(raw.into()));
        }
    }
    settings
}

fn set_winhttp(scope: &str, pac: &str, output: &str) -> crate::winutil::CommandResult {
    let path: PathBuf = std::env::temp_dir().join(format!(
        "deradns-winhttp-{scope}-{}.json",
        std::process::id()
    ));
    let settings = winhttp_settings(output, pac);
    if let Err(stderr) = crate::settings::write_json(&path, &settings) {
        return crate::winutil::CommandResult {
            code: -1,
            stdout: String::new(),
            stderr,
        };
    }
    let setting = format!("settings-file={}", path.display());
    let result = crate::winutil::netsh(
        &[
            "winhttp",
            "set",
            "advproxy",
            &format!("setting-scope={scope}"),
            &setting,
        ],
        Duration::from_secs(30),
    );
    let _ = std::fs::remove_file(&path);
    result
}

fn short(text: &str) -> String {
    text.chars().take(300).collect()
}

fn is_applied(map: &Map<String, Value>, current: Option<&str>) -> bool {
    crate::nodes::is_our_pac_url(current)
        || current.is_some_and(|url| map.get("appliedPac").and_then(Value::as_str) == Some(url))
}

fn save_pac(map: &mut Map<String, Value>, key: &str, current: Option<&str>) {
    if !is_applied(map, current) {
        if let Some(url) = current {
            map.insert(key.to_string(), Value::String(url.to_string()));
        } else {
            map.remove(key);
        }
    }
}

pub fn apply(remote_pac: &str) -> Result<(), String> {
    let previous = crate::pac::set_current_url(remote_pac);
    let result = apply_proxy(remote_pac);
    if result.is_err() {
        crate::pac::set_current_url(&previous);
    }
    result
}

fn apply_proxy(remote_pac: &str) -> Result<(), String> {
    let started = crate::pac::start();
    let local = crate::pac::local_url();
    let local_ok = started && crate::pac::probe(&local).0;
    let target = if local_ok {
        local
    } else {
        let remote_probe = crate::pac::probe(remote_pac);
        if !remote_probe.0 {
            let why = remote_probe.1.unwrap_or_default();
            if crate::http::is_blocked_text(&why) {
                return Err("Windows не даёт DeraDNS подключиться к серверу: проверьте брандмауэр и антивирус, разрешите в них DeraDNS и повторите.".to_string());
            }
            return Err(
                "Файл настроек прокси недоступен. Проверьте интернет и повторите.".to_string(),
            );
        }
        remote_pac.to_string()
    };
    let has_adv = has_adv_proxy();
    let machine_before = if has_adv {
        winhttp("machine")?
    } else {
        String::new()
    };
    let user_before = if has_adv {
        winhttp("user")?
    } else {
        String::new()
    };
    let inet_before = wininet();
    crate::settings::try_patch(|map| {
        save_pac(map, "wininetPacBefore", inet_before.as_deref());
        if has_adv {
            save_pac(
                map,
                "machinePacBefore",
                parse_autoconfig_url(&machine_before).as_deref(),
            );
            save_pac(
                map,
                "userPacBefore",
                parse_autoconfig_url(&user_before).as_deref(),
            );
        }
        map.insert("appliedPac".into(), Value::String(target.clone()));
    })?;
    if !has_adv {
        set_wininet(Some(&target))?;
        let dump = crate::winutil::netsh(&["winhttp", "dump"], Duration::from_secs(15));
        if dump.code == 0 && legacy_is_direct(&dump.stdout) {
            let import = crate::winutil::netsh(
                &["winhttp", "import", "proxy", "source=ie"],
                Duration::from_secs(20),
            );
            if import.code == 0 {
                crate::settings::set("winhttpLegacyApplied", Value::Bool(true));
            }
        }
    } else {
        let result = set_winhttp("user", &target, &user_before);
        if result.code != 0 {
            return Err(format!(
                "Windows не приняла настройки прокси: {}",
                short(&result.text())
            ));
        }
        set_wininet(Some(&target))?;
    }
    if !wininet()
        .as_deref()
        .map(|value| value.eq_ignore_ascii_case(&target))
        .unwrap_or(false)
    {
        return Err("Настройки не подтверждены системой. Возможно, их блокирует политика или другая программа.".to_string());
    }
    if has_adv {
        let _ = set_winhttp("machine", remote_pac, &machine_before);
    }
    Ok(())
}

pub fn reset(_reason: &str) {
    let before = wininet();
    let settings = crate::settings::snapshot();
    let restore_machine = settings
        .get("machinePacBefore")
        .and_then(Value::as_str)
        .filter(|s| !crate::nodes::is_our_pac_url(Some(s)))
        .map(str::to_string);
    let restore_user = settings
        .get("userPacBefore")
        .and_then(Value::as_str)
        .filter(|s| !crate::nodes::is_our_pac_url(Some(s)))
        .map(str::to_string);
    let mut restored = true;
    if has_adv_proxy() {
        for (scope, saved) in [("machine", restore_machine), ("user", restore_user)] {
            let Ok(current) = winhttp(scope) else {
                restored = false;
                continue;
            };
            if is_applied(&settings, parse_autoconfig_url(&current).as_deref()) {
                restored &= set_winhttp(scope, saved.as_deref().unwrap_or(""), &current).code == 0;
            }
        }
    }
    if is_applied(&settings, before.as_deref()) {
        let restore = settings
            .get("wininetPacBefore")
            .and_then(Value::as_str)
            .filter(|url| !crate::nodes::is_our_pac_url(Some(url)));
        restored &= set_wininet(restore).is_ok() && wininet().as_deref() == restore;
    }
    if !has_adv_proxy() && crate::settings::get_bool("winhttpLegacyApplied", false) {
        let reset_result =
            crate::winutil::netsh(&["winhttp", "reset", "proxy"], Duration::from_secs(20));
        if reset_result.code == 0 {
            crate::settings::set("winhttpLegacyApplied", Value::Bool(false));
        }
    }
    if !restored {
        return;
    }
    crate::settings::patch(|map| {
        map.remove("wininetPacBefore");
        map.remove("appliedPac");
        map.remove("machinePacBefore");
        map.remove("userPacBefore");
        map.remove("policyBefore");
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_import_requires_direct_connection() {
        assert!(legacy_is_direct("pushd winhttp\r\nreset proxy\r\npopd"));
        assert!(!legacy_is_direct("reset proxy\nset proxy example.test:80"));
        assert!(!legacy_is_direct(""));
    }

    #[test]
    fn preserves_original_pac_across_switches() {
        let mut map = Map::new();
        let original = "https://example.test/user.pac";
        save_pac(&mut map, "before", Some(original));
        let local = "http://127.0.0.1:56001/proxy.pac";
        map.insert("appliedPac".into(), Value::String(local.into()));
        save_pac(&mut map, "before", Some(local));
        assert_eq!(map["before"], original);
        save_pac(&mut map, "before", Some(crate::nodes::all()[0].pac_url));
        assert_eq!(map["before"], original);
        save_pac(&mut map, "before", None);
        assert!(!map.contains_key("before"));
    }

    #[test]
    fn preserves_manual_winhttp_settings() {
        let output = "Proxy : \"example.test:8080\"\nProxyBypass : \"<local>\"\nAutoDetect : true";
        let settings = winhttp_settings(output, "https://example.test/config.pac");
        assert_eq!(settings["Proxy"], "example.test:8080");
        assert_eq!(settings["ProxyBypass"], "<local>");
        assert_eq!(settings["AutoDetect"], true);
    }

    #[test]
    fn parses_netsh_output() {
        let sample = "The following WinHTTP proxy settings are configured:\n    AutoconfigUrl : \"http://127.0.0.1:19823/proxy.pac\"\n";
        assert_eq!(
            parse_autoconfig_url(sample).as_deref(),
            Some("http://127.0.0.1:19823/proxy.pac")
        );
        assert_eq!(parse_autoconfig_url("AutoconfigUrl : \"\""), None);
    }
}
