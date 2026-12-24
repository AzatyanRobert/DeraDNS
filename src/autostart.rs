use serde_json::Value;
use std::fs;
use std::path::PathBuf;
use std::time::Duration;
use windows_sys::Win32::System::Registry::HKEY_CURRENT_USER;

pub const TASK_NAME: &str = "DeraDNS";

fn exe_path() -> String {
    let path = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("DeraDNS.exe"));
    let text = path.to_string_lossy().to_string();
    text.strip_prefix(r"\\?\").unwrap_or(&text).to_string()
}

fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn schtasks(args: &[&str], timeout_secs: u64) -> crate::winutil::CommandResult {
    crate::winutil::run_command(
        &crate::winutil::system32("schtasks.exe"),
        args,
        Duration::from_secs(timeout_secs),
    )
}

pub fn exists() -> bool {
    schtasks(&["/Query", "/TN", TASK_NAME], 15).code == 0
}

pub fn is_current() -> bool {
    let result = schtasks(&["/Query", "/TN", TASK_NAME, "/XML"], 15);
    result.code == 0
        && result
            .stdout
            .to_ascii_lowercase()
            .contains(&xml_escape(&exe_path()).to_ascii_lowercase())
}

fn current_user() -> String {
    let result = crate::winutil::run_command(
        &crate::winutil::system32("whoami.exe"),
        &[],
        Duration::from_secs(5),
    );
    if result.code == 0 && !result.stdout.trim().is_empty() {
        result.stdout.trim().to_string()
    } else {
        format!(
            "{}\\{}",
            std::env::var("USERDOMAIN").unwrap_or_default(),
            std::env::var("USERNAME").unwrap_or_default()
        )
    }
}

pub fn install() -> bool {
    let user = xml_escape(&current_user());
    let exe = xml_escape(&exe_path());
    let xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-16\"?>\n\
<Task version=\"1.2\" xmlns=\"http://schemas.microsoft.com/windows/2004/02/mit/task\">\n\
  <RegistrationInfo>\n\
    <Author>DeraDNS</Author>\n\
    <Description>DeraDNS: доступ к ИИ-сервисам после входа в Windows</Description>\n\
  </RegistrationInfo>\n\
  <Triggers>\n\
    <LogonTrigger>\n\
      <Enabled>true</Enabled>\n\
      <UserId>{user}</UserId>\n\
      <Delay>PT5S</Delay>\n\
    </LogonTrigger>\n\
  </Triggers>\n\
  <Principals>\n\
    <Principal id=\"Author\">\n\
      <UserId>{user}</UserId>\n\
      <LogonType>InteractiveToken</LogonType>\n\
      <RunLevel>HighestAvailable</RunLevel>\n\
    </Principal>\n\
  </Principals>\n\
  <Settings>\n\
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>\n\
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>\n\
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>\n\
    <AllowHardTerminate>true</AllowHardTerminate>\n\
    <StartWhenAvailable>false</StartWhenAvailable>\n\
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>\n\
    <IdleSettings><StopOnIdleEnd>false</StopOnIdleEnd><RestartOnIdle>false</RestartOnIdle></IdleSettings>\n\
    <AllowStartOnDemand>true</AllowStartOnDemand>\n\
    <Enabled>true</Enabled>\n\
    <Hidden>false</Hidden>\n\
    <RunOnlyIfIdle>false</RunOnlyIfIdle>\n\
    <WakeToRun>false</WakeToRun>\n\
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>\n\
    <Priority>7</Priority>\n\
  </Settings>\n\
  <Actions Context=\"Author\">\n\
    <Exec>\n\
      <Command>{exe}</Command>\n\
      <Arguments>--background</Arguments>\n\
    </Exec>\n\
  </Actions>\n\
</Task>"
    );
    let path = std::env::temp_dir().join(format!("deradns-task-{}.xml", std::process::id()));
    let mut bytes = vec![0xFF, 0xFE];
    for unit in xml.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    if fs::write(&path, bytes).is_err() {
        return false;
    }
    let path_text = path.to_string_lossy().to_string();
    let result = schtasks(&["/Create", "/TN", TASK_NAME, "/XML", &path_text, "/F"], 20);
    let _ = fs::remove_file(&path);
    result.code == 0
}

pub fn remove() {
    if exists() {
        let _ = schtasks(&["/Delete", "/TN", TASK_NAME, "/F"], 20);
    }
}

pub fn apply(on: bool) -> bool {
    crate::settings::set("autoStart2", Value::Bool(on));
    if cfg!(debug_assertions) {
        return true;
    }
    if on {
        is_current() || install()
    } else {
        remove();
        !exists()
    }
}

pub fn cleanup_old_autostart() {
    let mut touched = false;
    for name in ["COMSS_AI_AutoStart", "COMSS AI"] {
        if schtasks(&["/Query", "/TN", name], 10).code == 0 {
            let _ = schtasks(&["/Delete", "/TN", name, "/F"], 10);
            touched = true;
        }
    }
    const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
    if crate::winutil::reg_get_string(HKEY_CURRENT_USER, RUN_KEY, "COMSS_AI").is_some() {
        crate::winutil::reg_delete_value(HKEY_CURRENT_USER, RUN_KEY, "COMSS_AI");
        touched = true;
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        let link = PathBuf::from(appdata)
            .join("Microsoft\\Windows\\Start Menu\\Programs\\Startup\\DeraDNS.lnk");
        if link.exists() && fs::remove_file(&link).is_ok() {
            touched = true;
        }
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let old = PathBuf::from(local).join("COMSS\\AI\\launcher");
        if old.is_dir() && fs::remove_dir_all(&old).is_ok() {
            touched = true;
        }
    }
    if touched {
        crate::settings::set("autoStart2", Value::Bool(true));
    }
}
