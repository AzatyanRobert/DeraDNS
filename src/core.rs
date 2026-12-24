use serde_json::Value;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeLevel {
    Info,
    Success,
    Error,
}

#[derive(Debug, Clone)]
pub struct Notice {
    pub text: String,
    pub level: NoticeLevel,
}

static MODE_ON: AtomicBool = AtomicBool::new(false);
static BUSY: AtomicBool = AtomicBool::new(false);
static FAILING_OVER: AtomicBool = AtomicBool::new(false);
static EXIT_DONE: AtomicBool = AtomicBool::new(false);
static NOTICE_SEQ: AtomicU64 = AtomicU64::new(0);
static GATE: OnceLock<Mutex<()>> = OnceLock::new();
static LAST_NOTICE: OnceLock<Mutex<Option<Notice>>> = OnceLock::new();
static LAST_FAILOVER: OnceLock<Mutex<i64>> = OnceLock::new();

fn gate() -> &'static Mutex<()> {
    GATE.get_or_init(|| Mutex::new(()))
}

fn last_notice_slot() -> &'static Mutex<Option<Notice>> {
    LAST_NOTICE.get_or_init(|| Mutex::new(None))
}

fn last_failover() -> &'static Mutex<i64> {
    LAST_FAILOVER.get_or_init(|| Mutex::new(0))
}

pub fn is_on() -> bool {
    MODE_ON.load(Ordering::SeqCst)
}

pub fn is_busy() -> bool {
    BUSY.load(Ordering::SeqCst)
}

pub fn notice_seq() -> u64 {
    NOTICE_SEQ.load(Ordering::SeqCst)
}

pub fn latest_notice() -> Option<Notice> {
    last_notice_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

fn set_notice(text: &str, level: NoticeLevel) -> u64 {
    let notice = Notice {
        text: text.to_string(),
        level,
    };
    *last_notice_slot().lock().unwrap_or_else(|e| e.into_inner()) = Some(notice);
    NOTICE_SEQ.fetch_add(1, Ordering::SeqCst) + 1
}

struct BusyGuard;
impl Drop for BusyGuard {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::SeqCst);
    }
}

struct FailoverGuard;
impl Drop for FailoverGuard {
    fn drop(&mut self) {
        FAILING_OVER.store(false, Ordering::SeqCst);
    }
}

fn try_busy() -> Option<BusyGuard> {
    if BUSY
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_ok()
    {
        Some(BusyGuard)
    } else {
        None
    }
}

fn announce(mode_on: bool, reason: &str) {
    MODE_ON.store(mode_on, Ordering::SeqCst);
    let _ = crate::envtools::sync(reason, Some(mode_on));
    crate::dns::sync(reason, Some(mode_on));
}

fn activate_inner(reason: &str) -> Result<(), String> {
    let _guard = gate().lock().unwrap_or_else(|e| e.into_inner());
    if EXIT_DONE.load(Ordering::SeqCst) {
        return Err("Приложение завершает работу.".into());
    }
    let mut node = crate::nodes::choose(reason);
    crate::pass::ensure(reason);
    if crate::pass::node_state(node.id)
        .map(|s| s.ok)
        .unwrap_or(false)
    {
        let (reachable, refused, _error) = crate::pass::probe_8889(node, 4000);
        if reachable {
            crate::pass::reset_proxy_fail_run(node.id);
        } else if !refused {
            crate::pass::note_proxy_fail(node.id);
            for other in crate::nodes::all().iter().filter(|n| n.id != node.id) {
                let ok = crate::pass::node_state(other.id)
                    .map(|s| s.ok)
                    .unwrap_or(false);
                if ok && crate::pass::probe_8889(other, 4000).0 {
                    crate::nodes::pin(other.id);
                    crate::pass::reset_proxy_fail_run(other.id);
                    node = other;
                    break;
                }
            }
        }
    }
    match crate::proxy::apply(node.pac_url) {
        Ok(()) => {
            crate::settings::set("lastMode", Value::String("paid".to_string()));
            announce(true, reason);
            Ok(())
        }
        Err(error) => {
            crate::proxy::reset(reason);
            crate::pac::stop();
            announce(false, reason);
            Err(error)
        }
    }
}

fn disable_inner(reason: &str) {
    let _guard = gate().lock().unwrap_or_else(|e| e.into_inner());
    crate::settings::set("lastMode", Value::String("off".to_string()));
    crate::proxy::reset(reason);
    crate::pac::stop();
    announce(false, reason);
}

pub fn toggle_async() {
    let Some(busy) = try_busy() else {
        return;
    };
    std::thread::spawn(move || {
        let _busy = busy;
        if is_on() {
            disable_inner("кнопка в окне");
            set_notice("Режим выключен.", NoticeLevel::Info);
        } else {
            match activate_inner("включение режима") {
                Ok(()) => {
                    let hint = if crate::settings::default_comss_dns() {
                        " Если ChatGPT был открыт – закройте его полностью и откройте снова."
                    } else {
                        ""
                    };
                    set_notice(
                        &format!("Режим DeraDNS включён.{hint}"),
                        NoticeLevel::Success,
                    );
                }
                Err(error) => {
                    set_notice(&error, NoticeLevel::Error);
                }
            }
        }
    });
}

pub fn start_startup_async() {
    let Some(busy) = try_busy() else {
        return;
    };
    std::thread::spawn(move || {
        let _busy = busy;
        startup();
    });
}

fn startup() {
    let last = crate::settings::last_mode();
    if last == "free" {
        crate::settings::set("lastMode", Value::String("off".to_string()));
        crate::proxy::reset("бесплатный режим 1.x");
    }
    if last == "paid" && !is_on() {
        if let Err(error) = activate_inner("запуск приложения") {
            set_notice(&error, NoticeLevel::Error);
        }
    } else if !is_on() {
        crate::proxy::reset("запуск: режим выключен");
        let _ = crate::envtools::sync("запуск приложения", Some(false));
        crate::dns::sync("запуск приложения", Some(false));
    }
    crate::pass::start_loop();
}

pub fn exit_cleanup(reason: &str) {
    let _guard = gate().lock().unwrap_or_else(|e| e.into_inner());
    if EXIT_DONE.swap(true, Ordering::SeqCst) {
        return;
    }
    MODE_ON.store(false, Ordering::SeqCst);
    crate::proxy::reset(reason);
    crate::dns::remove_now(reason);
    crate::envtools::restore_now();
    crate::pac::stop();
}

pub fn uninstall_cleanup() {
    exit_cleanup("удаление программы");
    crate::autostart::remove();
}

fn mark_failover(now: i64) -> bool {
    let mut last = last_failover().lock().unwrap_or_else(|e| e.into_inner());
    if now - *last < 600_000 {
        return false;
    }
    *last = now;
    true
}

pub fn failover_if_needed() {
    if !is_on()
        || FAILING_OVER
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
    {
        return;
    }
    let _flag = FailoverGuard;
    let current = crate::nodes::current();
    let run = crate::pass::fail_run(current.id);
    let now = crate::settings::now_unix_ms();
    if run < 3 {
        return;
    }
    let Some(other) = crate::nodes::all().iter().find(|node| {
        node.id != current.id
            && crate::pass::fail_run(node.id) == 0
            && crate::pass::node_state(node.id)
                .map(|state| state.ok && now - state.at < 300_000)
                .unwrap_or(false)
    }) else {
        return;
    };
    let Ok(_gate) = gate().try_lock() else {
        return;
    };
    if !is_on() || crate::nodes::current().id != current.id {
        return;
    }
    if !mark_failover(now) {
        return;
    }
    if let Err(error) = crate::proxy::apply(other.pac_url) {
        set_notice(&error, NoticeLevel::Error);
        return;
    }
    crate::nodes::pin(other.id);
    let _ = crate::envtools::sync("переключение на запасной узел", None);
    crate::dns::sync("переключение на запасной узел", None);
}

pub fn failover_proxy_if_needed() {
    if !is_on()
        || FAILING_OVER
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
    {
        return;
    }
    let _flag = FailoverGuard;
    let current = crate::nodes::current();
    let run = crate::pass::proxy_fail_run(current.id);
    let now = crate::settings::now_unix_ms();
    if run < 2 {
        return;
    }
    let mut target: Option<&'static crate::nodes::AppNode> = None;
    for candidate in crate::nodes::all().iter().filter(|n| n.id != current.id) {
        if crate::pass::node_state(candidate.id)
            .map(|state| state.ok && now - state.at < 300_000)
            .unwrap_or(false)
            && crate::pass::probe_8889(candidate, 4000).0
        {
            target = Some(candidate);
            break;
        }
    }
    let Some(target) = target else {
        return;
    };
    let Ok(_gate) = gate().try_lock() else {
        return;
    };
    if !is_on() || crate::nodes::current().id != current.id {
        return;
    }
    if !mark_failover(now) {
        return;
    }
    if let Err(error) = crate::proxy::apply(target.pac_url) {
        set_notice(&error, NoticeLevel::Error);
        return;
    }
    crate::nodes::pin(target.id);
    crate::pass::reset_proxy_fail_run(target.id);
    let _ = crate::envtools::sync("переключение на запасной узел (:8889)", None);
    crate::dns::sync("переключение на запасной узел (:8889)", None);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notice_sequence_increments() {
        let before = notice_seq();
        set_notice("first", NoticeLevel::Info);
        set_notice("second", NoticeLevel::Success);
        assert_eq!(notice_seq(), before + 2);
        assert_eq!(latest_notice().unwrap().text, "second");
    }
}
