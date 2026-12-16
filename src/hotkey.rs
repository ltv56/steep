use std::cell::RefCell;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, KBDLLHOOKSTRUCT, MSG, SetWindowsHookExW,
    TranslateMessage, UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN,
    WM_SYSKEYUP,
};

pub const DEFAULT_DOUBLE_TAP_MS: u64 = 400;
pub const VK_CAPITAL_CODE: u32 = 0x14;
const LLKHF_INJECTED_FLAG: u32 = 0x0000_0010;

#[derive(Debug)]
pub struct DoubleTapDetector {
    threshold: Duration,
    last_tap: Option<Instant>,
    is_pressed: bool,
}

impl DoubleTapDetector {
    pub fn new(threshold: Duration) -> Self {
        Self {
            threshold,
            last_tap: None,
            is_pressed: false,
        }
    }

    pub fn on_key_down_at(&mut self, now: Instant) -> bool {
        if self.is_pressed {
            return false;
        }
        self.is_pressed = true;

        if let Some(prev) = self.last_tap
            && now.saturating_duration_since(prev) <= self.threshold
        {
            self.last_tap = None;
            return true;
        }
        self.last_tap = Some(now);
        false
    }

    pub fn on_key_up(&mut self) {
        self.is_pressed = false;
    }
}

struct HookState {
    vk_code: u32,
    detector: DoubleTapDetector,
    tx: mpsc::Sender<()>,
}

thread_local! {
    static HOOK_STATE: RefCell<Option<HookState>> = const { RefCell::new(None) };
}

unsafe extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let msg = wparam.0 as u32;
        let kb = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };

        // Ignore synthetic keys (e.g. our own Ctrl+C or remappers).
        if (kb.flags.0 & LLKHF_INJECTED_FLAG) == 0 {
            HOOK_STATE.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut()
                    && kb.vkCode == state.vk_code
                {
                    match msg {
                        WM_KEYDOWN | WM_SYSKEYDOWN => {
                            if state.detector.on_key_down_at(Instant::now()) {
                                let _ = state.tx.send(());
                            }
                        }
                        WM_KEYUP | WM_SYSKEYUP => {
                            state.detector.on_key_up();
                        }
                        _ => {}
                    }
                }
            });
        }
    }
    unsafe { CallNextHookEx(None, code, wparam, lparam) }
}

/// Blocks the current thread with a Win32 message loop, invoking `on_trigger`
/// on a worker thread whenever `vk_code` is double-tapped within `threshold`.
pub fn watch_double_tap<F>(
    vk_code: u32,
    threshold: Duration,
    mut on_trigger: F,
) -> Result<(), String>
where
    F: FnMut() + Send + 'static,
{
    let (tx, rx) = mpsc::channel::<()>();

    thread::spawn(move || {
        while rx.recv().is_ok() {
            on_trigger();
        }
    });

    HOOK_STATE.with(|cell| {
        *cell.borrow_mut() = Some(HookState {
            vk_code,
            detector: DoubleTapDetector::new(threshold),
            tx,
        });
    });

    let hook = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), None, 0) }
        .map_err(|e| format!("SetWindowsHookExW failed: {e}"))?;

    let mut msg = MSG::default();
    loop {
        let res = unsafe { GetMessageW(&mut msg, None, 0, 0) };
        if res.0 <= 0 {
            break;
        }
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    let _ = unsafe { UnhookWindowsHookEx(hook) };
    HOOK_STATE.with(|cell| {
        *cell.borrow_mut() = None;
    });

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn triggers_on_two_taps_within_threshold_and_resets() {
        let mut d = DoubleTapDetector::new(Duration::from_millis(400));
        let t0 = Instant::now();

        assert!(!d.on_key_down_at(t0));
        d.on_key_up();

        assert!(d.on_key_down_at(t0 + Duration::from_millis(250)));
        d.on_key_up();

        // Third tap immediately after must NOT trigger again.
        assert!(!d.on_key_down_at(t0 + Duration::from_millis(350)));
    }

    #[test]
    fn ignores_key_repeat_while_held_down() {
        let mut d = DoubleTapDetector::new(Duration::from_millis(400));
        let t0 = Instant::now();

        assert!(!d.on_key_down_at(t0));
        assert!(!d.on_key_down_at(t0 + Duration::from_millis(50)));
        assert!(!d.on_key_down_at(t0 + Duration::from_millis(100)));
        d.on_key_up();

        assert!(d.on_key_down_at(t0 + Duration::from_millis(200)));
    }

    #[test]
    fn does_not_trigger_when_gap_exceeds_threshold() {
        let mut d = DoubleTapDetector::new(Duration::from_millis(400));
        let t0 = Instant::now();

        assert!(!d.on_key_down_at(t0));
        d.on_key_up();

        assert!(!d.on_key_down_at(t0 + Duration::from_millis(450)));
        d.on_key_up();

        assert!(d.on_key_down_at(t0 + Duration::from_millis(700)));
    }
}
