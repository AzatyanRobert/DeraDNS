use std::ffi::OsStr;
use std::io::Read;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{ERROR_SUCCESS, HWND};
use windows_sys::Win32::Storage::FileSystem::{
    MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegGetValueW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_SET_VALUE, REG_SZ, RRF_NOEXPAND, RRF_RT_REG_DWORD, RRF_RT_REG_EXPAND_SZ,
    RRF_RT_REG_SZ,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetWindowLongPtrW, SendMessageTimeoutW, SetWindowLongPtrW, SetWindowPos, GWL_STYLE,
    HWND_BROADCAST, SMTO_ABORTIFHUNG, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, WM_SETTINGCHANGE, WS_BORDER, WS_CAPTION,
};

pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub fn wide(s: &str) -> Vec<u16> {
    OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

pub fn from_wide(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

pub fn replace_file(from: &Path, to: &Path) -> Result<(), String> {
    let from_w = wide(&from.to_string_lossy());
    let to_w = wide(&to.to_string_lossy());
    let ok = unsafe {
        MoveFileExW(
            from_w.as_ptr(),
            to_w.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if ok == 0 {
        Err(format!(
            "не удалось заменить {}: {}",
            to.display(),
            std::io::Error::last_os_error()
        ))
    } else {
        Ok(())
    }
}

fn open_key(root: HKEY, subkey: &str, write: bool) -> Option<HKEY> {
    let subkey_w = wide(subkey);
    let mut key: HKEY = std::ptr::null_mut();
    let access = if write {
        KEY_SET_VALUE | 0x0001
    } else {
        0x0001
    };
    let result = unsafe {
        RegCreateKeyExW(
            root,
            subkey_w.as_ptr(),
            0,
            std::ptr::null(),
            0,
            access,
            std::ptr::null(),
            &mut key,
            std::ptr::null_mut(),
        )
    };
    (result == ERROR_SUCCESS).then_some(key)
}

pub fn reg_get_string(root: HKEY, subkey: &str, name: &str) -> Option<String> {
    let subkey_w = wide(subkey);
    let name_w = wide(name);
    let mut buf = vec![0u16; 32_768];
    let mut size = (buf.len() * 2) as u32;
    let result = unsafe {
        RegGetValueW(
            root,
            subkey_w.as_ptr(),
            name_w.as_ptr(),
            RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND,
            std::ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if result == ERROR_SUCCESS && size >= 2 {
        Some(from_wide(&buf))
    } else {
        None
    }
}

pub fn reg_get_dword(root: HKEY, subkey: &str, name: &str) -> Option<u32> {
    let subkey_w = wide(subkey);
    let name_w = wide(name);
    let mut data: u32 = 0;
    let mut size = 4u32;
    let result = unsafe {
        RegGetValueW(
            root,
            subkey_w.as_ptr(),
            name_w.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&mut data as *mut u32).cast(),
            &mut size,
        )
    };
    (result == ERROR_SUCCESS).then_some(data)
}

pub fn reg_set_string(root: HKEY, subkey: &str, name: &str, value: &str) -> Result<(), String> {
    let Some(key) = open_key(root, subkey, true) else {
        return Err(format!("не удалось открыть раздел реестра {subkey}"));
    };
    let name_w = wide(name);
    let value_w = wide(value);
    let result = unsafe {
        RegSetValueExW(
            key,
            name_w.as_ptr(),
            0,
            REG_SZ,
            value_w.as_ptr().cast(),
            (value_w.len() * 2) as u32,
        )
    };
    unsafe { RegCloseKey(key) };
    if result == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(format!(
            "не удалось записать {name} в реестр (код {result})"
        ))
    }
}

pub fn reg_delete_value(root: HKEY, subkey: &str, name: &str) {
    let subkey_w = wide(subkey);
    let name_w = wide(name);
    let mut key: HKEY = std::ptr::null_mut();
    let result = unsafe {
        RegCreateKeyExW(
            root,
            subkey_w.as_ptr(),
            0,
            std::ptr::null(),
            0,
            KEY_SET_VALUE,
            std::ptr::null(),
            &mut key,
            std::ptr::null_mut(),
        )
    };
    if result == ERROR_SUCCESS {
        unsafe {
            RegDeleteValueW(key, name_w.as_ptr());
            RegCloseKey(key);
        }
    }
}

pub fn apps_use_light_theme() -> bool {
    const PERSONALIZE: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize";
    reg_get_dword(HKEY_CURRENT_USER, PERSONALIZE, "AppsUseLightTheme") != Some(0)
}

pub fn notify_environment_changed() {
    let name = wide("Environment");
    let mut result: usize = 0;
    unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST as HWND,
            WM_SETTINGCHANGE,
            0,
            name.as_ptr() as isize,
            SMTO_ABORTIFHUNG,
            5000,
            &mut result,
        );
    }
}

pub fn remove_native_caption(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    let window = hwnd as HWND;
    unsafe {
        let style = GetWindowLongPtrW(window, GWL_STYLE);
        let clean = style & !((WS_CAPTION | WS_BORDER) as isize);
        if clean != style {
            SetWindowLongPtrW(window, GWL_STYLE, clean);
        }
        SetWindowPos(
            window,
            std::ptr::null_mut(),
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

pub fn system32(exe: &str) -> String {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_string());
    format!("{root}\\System32\\{exe}")
}

#[derive(Debug, Clone)]
pub struct CommandResult {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl CommandResult {
    pub fn text(&self) -> String {
        let combined = format!("{} {}", self.stdout.trim(), self.stderr.trim());
        combined.trim().to_string()
    }
}

pub fn run_command(program: &str, args: &[&str], timeout: Duration) -> CommandResult {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW);
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(error) => {
            return CommandResult {
                code: -1,
                stdout: String::new(),
                stderr: error.to_string(),
            }
        }
    };
    let stdout = std::thread::spawn({
        let pipe = child.stdout.take().unwrap();
        move || read_pipe(pipe)
    });
    let stderr = std::thread::spawn({
        let pipe = child.stderr.take().unwrap();
        move || read_pipe(pipe)
    });
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < timeout => {
                std::thread::sleep(Duration::from_millis(25))
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return CommandResult {
                    code: -2,
                    stdout: String::new(),
                    stderr: "команда не завершилась вовремя".to_string(),
                };
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return CommandResult {
                    code: -1,
                    stdout: String::new(),
                    stderr: error.to_string(),
                };
            }
        }
    };
    match (stdout.join(), stderr.join()) {
        (Ok(Ok(stdout)), Ok(Ok(stderr))) => CommandResult {
            code: status.code().unwrap_or(-1),
            stdout,
            stderr,
        },
        _ => CommandResult {
            code: -1,
            stdout: String::new(),
            stderr: "Не удалось прочитать вывод команды".into(),
        },
    }
}

fn read_pipe(mut pipe: impl Read) -> std::io::Result<String> {
    let mut bytes = Vec::new();
    pipe.read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

pub fn powershell(script: &str, timeout: Duration) -> CommandResult {
    run_command(
        &system32(r"WindowsPowerShell\v1.0\powershell.exe"),
        &[
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            script,
        ],
        timeout,
    )
}

pub fn netsh(args: &[&str], timeout: Duration) -> CommandResult {
    run_command(&system32("netsh.exe"), args, timeout)
}

pub fn ps_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drains_both_pipes_while_command_runs() {
        let output = powershell(
            "[Console]::Out.Write(('a' * 65536)); [Console]::Error.Write(('b' * 65536))",
            Duration::from_secs(15),
        );
        assert_eq!(output.code, 0);
        assert_eq!(output.stdout.len(), 65536);
        assert_eq!(output.stderr.len(), 65536);
    }
}
