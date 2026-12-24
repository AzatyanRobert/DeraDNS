use std::cell::RefCell;
use std::mem::size_of;
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE,
    NIM_MODIFY, NIM_SETVERSION, NIN_SELECT, NOTIFYICONDATAW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon, DestroyMenu,
    DestroyWindow, GetCursorPos, GetSystemMetrics, IsIconic, LoadIconW, LoadImageW, PostMessageW,
    RegisterClassExW, RegisterWindowMessageW, SetForegroundWindow, ShowWindow, TrackPopupMenuEx,
    UnregisterClassW, HICON, HMENU, MF_DEFAULT, MF_SEPARATOR, MF_STRING, MSG, SM_CXSMICON,
    SM_CYSMICON, SW_HIDE, SW_RESTORE, SW_SHOW, TPM_BOTTOMALIGN, TPM_NONOTIFY, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, WM_APP, WM_CONTEXTMENU, WM_DESTROY, WM_ENDSESSION, WM_LBUTTONUP, WM_NULL,
    WM_POWERBROADCAST, WM_QUERYENDSESSION, WNDCLASSEXW,
};

const TRAY_ID: u32 = 1;
const WM_TRAY: u32 = WM_APP + 1;
const PBT_APMRESUMEAUTOMATIC: usize = 18;
const NIN_KEYSELECT: u32 = 1025;

pub enum TrayEvent {
    Show,
    Exit,
}

struct Handles {
    hwnd: HWND,
    icon: HICON,
    big_icon: HICON,
    class_name: Vec<u16>,
}

unsafe impl Send for Handles {}

static HANDLES: OnceLock<Mutex<Option<Handles>>> = OnceLock::new();
static EVENTS: OnceLock<Mutex<Vec<TrayEvent>>> = OnceLock::new();
static CONTEXT: OnceLock<eframe::egui::Context> = OnceLock::new();
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);
static MAIN_HWND: AtomicIsize = AtomicIsize::new(0);

fn handles() -> &'static Mutex<Option<Handles>> {
    HANDLES.get_or_init(|| Mutex::new(None))
}

fn events() -> &'static Mutex<Vec<TrayEvent>> {
    EVENTS.get_or_init(|| Mutex::new(Vec::new()))
}

pub fn set_context(ctx: &eframe::egui::Context) {
    let _ = CONTEXT.set(ctx.clone());
}

pub fn set_main_window(hwnd: isize) {
    MAIN_HWND.store(hwnd, Ordering::SeqCst);
}

pub fn show_main_window() {
    let handle = MAIN_HWND.load(Ordering::SeqCst);
    if handle == 0 {
        return;
    }
    unsafe {
        if IsIconic(handle as HWND) != 0 {
            ShowWindow(handle as HWND, SW_RESTORE);
        } else {
            ShowWindow(handle as HWND, SW_SHOW);
        }
        SetForegroundWindow(handle as HWND);
    }
}

pub fn hide_main_window() {
    let handle = MAIN_HWND.load(Ordering::SeqCst);
    if handle != 0 {
        unsafe {
            ShowWindow(handle as HWND, SW_HIDE);
        }
    }
}

fn request_repaint() {
    if let Some(ctx) = CONTEXT.get() {
        ctx.request_repaint();
    }
}

fn push_event(event: TrayEvent) {
    events()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(event);
    request_repaint();
}

pub fn take_events() -> Vec<TrayEvent> {
    std::mem::take(&mut *events().lock().unwrap_or_else(|e| e.into_inner()))
}

fn wide_array<const N: usize>(text: &str) -> [u16; N] {
    let mut out = [0u16; N];
    for (index, unit) in text.encode_utf16().take(N - 1).enumerate() {
        out[index] = unit;
    }
    out
}

fn data(flags: u32) -> NOTIFYICONDATAW {
    let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    data.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    data.uID = TRAY_ID;
    data.uFlags = flags;
    data.uCallbackMessage = WM_TRAY;
    if let Some(handles) = handles().lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        data.hWnd = handles.hwnd;
        data.hIcon = handles.icon;
    }
    data.szTip = wide_array("DeraDNS");
    data
}

fn add_icon() {
    let item = data(NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP);
    unsafe {
        Shell_NotifyIconW(NIM_ADD, &item);
    }
    let mut version = data(0);
    version.Anonymous.uVersion = 4;
    unsafe {
        Shell_NotifyIconW(NIM_SETVERSION, &version);
    }
}

pub fn set_tip(on: bool) {
    let mut item = data(NIF_TIP);
    item.szTip = wide_array(if on {
        "DeraDNS – режим включён"
    } else {
        "DeraDNS – режим выключен"
    });
    unsafe {
        Shell_NotifyIconW(NIM_MODIFY, &item);
    }
}

fn show_menu(hwnd: HWND) {
    unsafe {
        let menu: HMENU = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        let open = crate::winutil::wide("Открыть DeraDNS");
        let toggle_text = crate::winutil::wide(if crate::core::is_on() {
            "Выключить режим DeraDNS"
        } else {
            "Включить режим DeraDNS"
        });
        let exit = crate::winutil::wide("Выход");
        AppendMenuW(menu, MF_STRING | MF_DEFAULT, 1, open.as_ptr());
        AppendMenuW(menu, MF_STRING, 2, toggle_text.as_ptr());
        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
        AppendMenuW(menu, MF_STRING, 6, exit.as_ptr());
        let mut point = POINT { x: 0, y: 0 };
        GetCursorPos(&mut point);
        SetForegroundWindow(hwnd);
        let command = TrackPopupMenuEx(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN,
            point.x,
            point.y,
            hwnd,
            std::ptr::null(),
        );
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(menu);
        match command {
            1 => {
                show_main_window();
                push_event(TrayEvent::Show);
            }
            2 => {
                crate::core::toggle_async();
                request_repaint();
            }
            6 => exit_app(),
            _ => {}
        }
    }
}

fn exit_app() {
    crate::core::exit_cleanup("выход из приложения");
    destroy();
    crate::single::shutdown();
    std::process::exit(0);
}

unsafe extern "system" fn window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_TRAY {
        match (lparam as u32) & 0xFFFF {
            WM_LBUTTONUP | NIN_SELECT | NIN_KEYSELECT => {
                show_main_window();
                push_event(TrayEvent::Show);
            }
            WM_CONTEXTMENU => show_menu(hwnd),
            _ => {}
        }
        return 0;
    }
    let taskbar_created = TASKBAR_CREATED.load(Ordering::Relaxed);
    if taskbar_created != 0 && msg == taskbar_created {
        add_icon();
        return 0;
    }
    if msg == WM_QUERYENDSESSION {
        return 1;
    }
    if msg == WM_ENDSESSION {
        if wparam != 0 {
            crate::core::exit_cleanup("завершение сеанса Windows");
            push_event(TrayEvent::Exit);
        }
        return 0;
    }
    if msg == WM_POWERBROADCAST && wparam == PBT_APMRESUMEAUTOMATIC {
        crate::pass::on_resume();
        return 1;
    }
    if msg == WM_DESTROY {
        return 0;
    }
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

pub fn init() -> bool {
    let mut slot = handles().lock().unwrap_or_else(|e| e.into_inner());
    if slot.is_some() {
        return true;
    }
    unsafe {
        let instance = GetModuleHandleW(std::ptr::null());
        if instance.is_null() {
            return false;
        }
        let class_text = format!("DeraDNS_Tray_{}", std::process::id());
        let class_name = crate::winutil::wide(&class_text);
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfnWndProc: Some(window_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: instance,
            hIcon: std::ptr::null_mut(),
            hCursor: std::ptr::null_mut(),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class_name.as_ptr(),
            hIconSm: std::ptr::null_mut(),
        };
        RegisterClassExW(&wc);
        let title = crate::winutil::wide("DeraDNS tray");
        let hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            title.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            instance,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            UnregisterClassW(class_name.as_ptr(), instance);
            return false;
        }
        let taskbar = RegisterWindowMessageW(crate::winutil::wide("TaskbarCreated").as_ptr());
        TASKBAR_CREATED.store(taskbar, Ordering::Relaxed);
        let resource_id = std::ptr::without_provenance::<u16>(1);
        let mut icon = LoadImageW(
            instance,
            resource_id,
            1,
            GetSystemMetrics(SM_CXSMICON),
            GetSystemMetrics(SM_CYSMICON),
            0,
        ) as HICON;
        if icon.is_null() {
            icon = LoadIconW(instance, resource_id);
        }
        let mut big = LoadImageW(instance, resource_id, 1, 64, 64, 0) as HICON;
        if big.is_null() {
            big = icon;
        }
        *slot = Some(Handles {
            hwnd,
            icon,
            big_icon: big,
            class_name,
        });
        drop(slot);
        add_icon();
        true
    }
}

pub fn destroy() {
    let mut slot = handles().lock().unwrap_or_else(|e| e.into_inner());
    let Some(handles) = slot.take() else {
        return;
    };
    let mut item = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        ..unsafe { std::mem::zeroed() }
    };
    item.hWnd = handles.hwnd;
    item.uID = TRAY_ID;
    unsafe {
        Shell_NotifyIconW(NIM_DELETE, &item);
        DestroyWindow(handles.hwnd);
        let instance = GetModuleHandleW(std::ptr::null());
        UnregisterClassW(handles.class_name.as_ptr(), instance);
        if !handles.icon.is_null() {
            DestroyIcon(handles.icon);
        }
        if !handles.big_icon.is_null() && handles.big_icon != handles.icon {
            DestroyIcon(handles.big_icon);
        }
    }
}

pub fn _unused(_: &RefCell<()>, _: MSG) {}
