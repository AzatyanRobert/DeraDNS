use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use windows_sys::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::System::Threading::{
    CreateEventW, CreateMutexW, OpenEventW, SetEvent, WaitForMultipleObjects,
};

const MUTEX_NAME: &str = "Local\\DeraDNS.Single";
const SHOW_EVENT_NAME: &str = "Local\\DeraDNS.Show";
const EXIT_EVENT_NAME: &str = "Local\\DeraDNS.Exit";

static MUTEX_HANDLE: AtomicIsize = AtomicIsize::new(0);
static SHOW_EVENT: AtomicIsize = AtomicIsize::new(0);
static EXIT_EVENT: AtomicIsize = AtomicIsize::new(0);
static SHOW_REQUESTED: AtomicBool = AtomicBool::new(false);
static STOP: AtomicBool = AtomicBool::new(false);

pub fn try_acquire(background: bool, quit_requested: bool) -> bool {
    unsafe {
        let name = crate::winutil::wide(MUTEX_NAME);
        let mutex = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        if mutex.is_null() {
            return true;
        }
        if GetLastError() == ERROR_ALREADY_EXISTS {
            CloseHandle(mutex);
            if quit_requested {
                signal_exit();
            } else if !background {
                signal_existing();
            }
            return false;
        }
        MUTEX_HANDLE.store(mutex as isize, Ordering::SeqCst);
        let event_name = crate::winutil::wide(SHOW_EVENT_NAME);
        let event = CreateEventW(std::ptr::null(), 0, 0, event_name.as_ptr());
        if !event.is_null() {
            SHOW_EVENT.store(event as isize, Ordering::SeqCst);
        }
        let exit_name = crate::winutil::wide(EXIT_EVENT_NAME);
        let exit_event = CreateEventW(std::ptr::null(), 0, 0, exit_name.as_ptr());
        if !exit_event.is_null() {
            EXIT_EVENT.store(exit_event as isize, Ordering::SeqCst);
        }
        true
    }
}

fn signal_existing() {
    unsafe {
        let name = crate::winutil::wide(SHOW_EVENT_NAME);
        let event = OpenEventW(0x0002, 0, name.as_ptr());
        if !event.is_null() {
            SetEvent(event);
            CloseHandle(event);
        }
    }
}

fn signal_exit() {
    unsafe {
        let name = crate::winutil::wide(EXIT_EVENT_NAME);
        let event = OpenEventW(0x0002, 0, name.as_ptr());
        if !event.is_null() {
            SetEvent(event);
            CloseHandle(event);
        }
    }
}

pub fn start_listener(ctx: eframe::egui::Context) {
    std::thread::spawn(move || {
        while !STOP.load(Ordering::SeqCst) {
            let show = SHOW_EVENT.load(Ordering::SeqCst) as HANDLE;
            let exit = EXIT_EVENT.load(Ordering::SeqCst) as HANDLE;
            if show.is_null() || exit.is_null() {
                std::thread::sleep(std::time::Duration::from_millis(250));
                continue;
            }
            let handles = [show, exit];
            let result = unsafe { WaitForMultipleObjects(2, handles.as_ptr(), 0, 500) };
            if result == WAIT_OBJECT_0 {
                SHOW_REQUESTED.store(true, Ordering::SeqCst);
                crate::tray::show_main_window();
                ctx.request_repaint();
            } else if result == WAIT_OBJECT_0 + 1 {
                crate::core::exit_cleanup("запрос завершения");
                std::process::exit(0);
            } else if result != WAIT_TIMEOUT {
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
        }
    });
}

pub fn take_show_request() -> bool {
    SHOW_REQUESTED.swap(false, Ordering::SeqCst)
}

pub fn shutdown() {
    STOP.store(true, Ordering::SeqCst);
    unsafe {
        let event = SHOW_EVENT.swap(0, Ordering::SeqCst) as HANDLE;
        if !event.is_null() {
            CloseHandle(event);
        }
        let exit_event = EXIT_EVENT.swap(0, Ordering::SeqCst) as HANDLE;
        if !exit_event.is_null() {
            CloseHandle(exit_event);
        }
        let mutex = MUTEX_HANDLE.swap(0, Ordering::SeqCst) as HANDLE;
        if !mutex.is_null() {
            CloseHandle(mutex);
        }
    }
}
