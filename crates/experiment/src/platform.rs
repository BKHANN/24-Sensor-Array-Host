//! Power events use process-lifetime observers. The experiment latches an epoch
//! at its own origin. Display sleep and UI occlusion never touch this counter.
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::{Mutex, OnceLock};

static SUSPENDED: AtomicBool = AtomicBool::new(false);
static EPOCH: AtomicU64 = AtomicU64::new(0);
static INSTALLED: OnceLock<Result<(), String>> = OnceLock::new();
// OS resume callbacks can arrive after both clocks already observed the
// wake, or be delivered more than once. Only latch each sleep once.
#[derive(Default)]
struct Power {
    sleep_at: Option<u64>,
    wake_at: Option<u64>,
    counter: Option<u64>,
}
impl Power {
    fn update(&mut self, sleeping: bool, millis: u64, counter: Option<u64>) -> bool {
        if sleeping {
            if self.sleep_at.is_none() || self.wake_at.is_some() {
                self.sleep_at = Some(millis);
                self.wake_at = None;
                self.counter = counter;
            }
            return false;
        }
        if self.wake_at.is_some() {
            if self
                .counter
                .zip(counter)
                .is_some_and(|(old, new)| new.saturating_sub(old) <= 250)
            {
                return false;
            }
            self.sleep_at = None;
        }
        self.wake_at = Some(millis);
        self.counter = counter;
        true
    }
}
static POWER: Mutex<Power> = Mutex::new(Power {
    sleep_at: None,
    wake_at: None,
    counter: None,
});
fn millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
fn transition(sleeping: bool) {
    let mut power = POWER.lock().unwrap_or_else(|e| e.into_inner());
    if power.update(sleeping, millis(), os::slept_ms()) {
        EPOCH.fetch_add(1, SeqCst);
    }
    SUSPENDED.store(sleeping, SeqCst);
}
pub fn install_power_events() -> Result<(), String> {
    INSTALLED.get_or_init(os::install).clone()
}
pub(crate) fn suspended() -> bool {
    if !SUSPENDED.load(SeqCst) {
        return false;
    }
    let mut power = POWER.lock().unwrap_or_else(|e| e.into_inner());
    // A confirmed gap in the system uptime clocks covers lost wake callbacks.
    // A delay of the GUI, serial worker, or wall clock change cannot clear it.
    let counter = os::slept_ms();
    if SUSPENDED.load(SeqCst)
        && power
            .counter
            .zip(counter)
            .is_some_and(|(before, now)| now.saturating_sub(before) > 250)
        && power.update(false, millis(), counter)
    {
        EPOCH.fetch_add(1, SeqCst);
        SUSPENDED.store(false, SeqCst);
    }
    SUSPENDED.load(SeqCst)
}
pub(crate) fn times() -> serde_json::Value {
    let power = POWER.lock().unwrap_or_else(|e| e.into_inner());
    serde_json::json!({"sleep_unix_ms":power.sleep_at,"wake_unix_ms":power.wake_at})
}
#[derive(Clone, Copy)]
pub(crate) struct Epoch(u64, Option<u64>);
impl Epoch {
    pub fn now() -> Self {
        Self(EPOCH.load(SeqCst), os::slept_ms())
    }
    pub fn interrupted(&self) -> bool {
        suspended()
            || EPOCH.load(SeqCst) != self.0
            || self
                .1
                .zip(os::slept_ms())
                .is_some_and(|(a, b)| b.saturating_sub(a) > 250)
    }
}
pub(crate) use os::Inhibitor;

#[cfg(target_os = "macos")]
mod os {
    use objc2::{
        rc::Retained,
        runtime::{NSObjectProtocol, ProtocolObject},
    };
    use objc2_app_kit::{
        NSWorkspace, NSWorkspaceDidWakeNotification, NSWorkspaceWillSleepNotification,
    };
    use objc2_foundation::{NSActivityOptions, NSProcessInfo, NSString};

    pub struct Inhibitor(Retained<ProtocolObject<dyn NSObjectProtocol>>);
    impl Inhibitor {
        pub fn acquire() -> Result<Self, String> {
            Ok(Self(
                NSProcessInfo::processInfo().beginActivityWithOptions_reason(
                    NSActivityOptions::IdleSystemSleepDisabled,
                    &NSString::from_str("Serial24 实验采集与保存"),
                ),
            ))
        }
    }
    impl Drop for Inhibitor {
        fn drop(&mut self) {
            // SAFETY: the token came from this process and is ended exactly once.
            unsafe { NSProcessInfo::processInfo().endActivity(&self.0) }
        }
    }
    pub fn install() -> Result<(), String> {
        let center = NSWorkspace::sharedWorkspace().notificationCenter();
        // SAFETY: Apple supplies both constant names. The notification center
        // retains each block until process exit. No thread-local UI is captured.
        unsafe {
            for (name, on) in [
                (NSWorkspaceWillSleepNotification, true),
                (NSWorkspaceDidWakeNotification, false),
            ] {
                let block = block2::RcBlock::new(
                    move |_: std::ptr::NonNull<objc2_foundation::NSNotification>| {
                        super::transition(on)
                    },
                );
                let _observer = center.addObserverForName_object_queue_usingBlock(
                    Some(name),
                    None,
                    None,
                    &block,
                );
            }
        }
        Ok(())
    }
    #[repr(C)]
    struct Timebase {
        numer: u32,
        denom: u32,
    }
    unsafe extern "C" {
        fn mach_absolute_time() -> u64;
        fn mach_continuous_time() -> u64;
        fn mach_timebase_info(info: *mut Timebase) -> i32;
    }
    pub fn slept_ms() -> Option<u64> {
        static BASE: std::sync::OnceLock<Timebase> = std::sync::OnceLock::new();
        // SAFETY: scalar clock reads and one valid out-parameter. Comparing two
        // clocks excludes wall clock adjustments, blocked tasks and screen off.
        unsafe {
            let base = BASE.get_or_init(|| {
                let mut b = Timebase { numer: 0, denom: 0 };
                mach_timebase_info(&mut b);
                b
            });
            if base.denom == 0 {
                return None;
            }
            let a = mach_absolute_time();
            let c = mach_continuous_time();
            let b = mach_absolute_time();
            let scale = |x: u64| {
                ((x as u128 * base.numer as u128) / (base.denom as u128 * 1_000_000)) as u64
            };
            (scale(b.saturating_sub(a)) < 20).then(|| scale(c.saturating_sub(b)))
        }
    }
}

#[cfg(windows)]
mod os {
    use std::{ffi::c_void, ptr::null_mut};
    use windows_sys::Win32::{
        System::{
            Power::*, SystemInformation::GetTickCount64,
            WindowsProgramming::QueryUnbiasedInterruptTime,
        },
        UI::WindowsAndMessaging::*,
    };
    pub struct Inhibitor;
    impl Inhibitor {
        pub fn acquire() -> Result<Self, String> {
            // SAFETY: thread-local execution state, restored by the same coordinator.
            if unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) } == 0 {
                Err(std::io::Error::last_os_error().to_string())
            } else {
                Ok(Self)
            }
        }
    }
    impl Drop for Inhibitor {
        fn drop(&mut self) {
            unsafe {
                SetThreadExecutionState(ES_CONTINUOUS);
            }
        }
    }
    unsafe extern "system" fn on_power(_: *const c_void, event: u32, _: *const c_void) -> u32 {
        match event {
            PBT_APMSUSPEND => super::transition(true),
            PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMECRITICAL => super::transition(false),
            _ => (),
        }
        0
    }
    pub fn install() -> Result<(), String> {
        let mut handle = null_mut();
        let callback = Box::new(DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS {
            Callback: Some(on_power),
            Context: null_mut(),
        });
        // SAFETY: single process-lifetime registration. No pointers to window
        // state or per-experiment memory are passed to the callback.
        let result = unsafe {
            PowerRegisterSuspendResumeNotification(
                DEVICE_NOTIFY_CALLBACK,
                std::ptr::from_ref(&*callback).cast_mut().cast(),
                &mut handle,
            )
        };
        if result == 0 {
            Box::leak(callback);
            Ok(())
        } else {
            Err(format!("电源事件注册失败 {result}"))
        }
    }
    pub fn slept_ms() -> Option<u64> {
        let mut awake = 0;
        unsafe {
            let a = GetTickCount64();
            if QueryUnbiasedInterruptTime(&mut awake) == 0
                || GetTickCount64().saturating_sub(a) > 32
            {
                return None;
            }
            Some(a.saturating_sub(awake / 10_000))
        }
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod os {
    pub struct Inhibitor;
    impl Inhibitor {
        pub fn acquire() -> Result<Self, String> {
            Err("平台不支持防休眠".into())
        }
    }
    pub fn install() -> Result<(), String> {
        Err("当前平台不支持电源事件".into())
    }
    pub fn slept_ms() -> Option<u64> {
        None
    }
}
pub(crate) fn install_result() -> Option<&'static Result<(), String>> {
    INSTALLED.get()
}

/// Best-effort notification. Desktop denial must not affect experiment I/O.
pub fn notify(message: String) {
    let _ = std::thread::Builder::new()
        .name("serial24-notice".into())
        .spawn(move || {
            #[cfg(target_os = "macos")]
            {
                // Pass the message as data, never as AppleScript source.
                let _ = std::process::Command::new("/usr/bin/osascript")
                    .args([
                        "-e",
                        "on run argv",
                        "-e",
                        "display notification (item 1 of argv) with title \"Serial24\"",
                        "-e",
                        "end run",
                        "--",
                        &message,
                    ])
                    .status();
            }
            #[cfg(windows)]
            tray(&message);
            #[cfg(not(any(target_os = "macos", windows)))]
            let _ = message;
        });
}

#[cfg(windows)]
fn tray(text: &str) {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::UI::{Shell::*, WindowsAndMessaging::*};
    fn copy(dst: &mut [u16], s: &str) {
        let n = dst.len() - 1;
        for (out, c) in dst[..n].iter_mut().zip(s.encode_utf16()) {
            *out = c
        }
    }
    // SAFETY: a private message-only window stays on the creating worker.
    // The shared warning icon is owned by Windows. No external window is used.
    unsafe {
        let hwnd = CreateWindowExW(
            0,
            windows_sys::core::w!("STATIC"),
            null(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            null_mut(),
            null_mut(),
            null(),
        );
        if hwnd.is_null() {
            return;
        }
        let mut d = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_TIP,
            hIcon: LoadIconW(null_mut(), IDI_WARNING),
            ..Default::default()
        };
        copy(&mut d.szTip, "Serial24");
        if Shell_NotifyIconW(NIM_ADD, &d) != 0 {
            d.uFlags = NIF_INFO;
            d.dwInfoFlags = NIIF_WARNING | NIIF_NOSOUND;
            copy(&mut d.szInfoTitle, "Serial24");
            copy(&mut d.szInfo, text);
            Shell_NotifyIconW(NIM_MODIFY, &d);
            let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while std::time::Instant::now() < until {
                let mut message = MSG::default();
                while PeekMessageW(&mut message, hwnd, 0, 0, PM_REMOVE) != 0 {
                    DispatchMessageW(&message);
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            Shell_NotifyIconW(NIM_DELETE, &d);
        }
        DestroyWindow(hwnd);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_resume_per_power_loss_with_or_without_a_prepare_event() {
        let mut state = Power::default();
        assert!(!state.update(true, 100, Some(600)));
        assert!(!state.update(true, 105, Some(600)));
        assert!(state.update(false, 4000, Some(4200)));
        assert!(!state.update(false, 4100, Some(4220)));
        assert_eq!(state.sleep_at, Some(100));
        assert_eq!(state.wake_at, Some(4000));
        assert!(state.update(false, 9000, Some(8000)));
        assert_eq!(state.sleep_at, None);
        assert!(!state.update(true, 9500, Some(8000)));
        assert!(state.update(false, 9600, Some(8090)));
        assert_eq!(state.sleep_at, Some(9500));
    }
}
