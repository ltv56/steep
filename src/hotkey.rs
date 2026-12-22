use std::cell::RefCell;
use std::mem::size_of;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetClassNameW, GetForegroundWindow, GetMessageW,
    KBDLLHOOKSTRUCT, KillTimer, MSG, SetTimer, SetWindowsHookExW, TranslateMessage,
    UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
    WM_TIMER,
};

pub const DEFAULT_DOUBLE_TAP_MS: u64 = 400;
pub const VK_CAPITAL_CODE: u32 = 0x14;
const LLKHF_EXTENDED_FLAG: u32 = 0x0000_0001;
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

/// What to do with one press of the trigger key.
#[derive(Debug, Default, PartialEq, Eq)]
struct Press {
    swallow: bool,
    triggered: bool,
    /// An older swallowed tap turned out to be single: send it now.
    replay: bool,
}

/// Holds the trigger key back from apps where pressing it drops the selection.
struct TapGate {
    detector: DoubleTapDetector,
    /// A swallowed tap that may still become a double tap.
    pending: bool,
    swallowing: bool,
}

impl TapGate {
    fn new(detector: DoubleTapDetector) -> Self {
        Self {
            detector,
            pending: false,
            swallowing: false,
        }
    }

    fn key_down(&mut self, now: Instant, drops_selection: bool) -> Press {
        if self.detector.is_pressed {
            return Press {
                swallow: self.swallowing,
                ..Press::default()
            };
        }
        let triggered = self.detector.on_key_down_at(now);
        let replay = !triggered && self.pending;
        // The second tap follows the first, so the toggle state stays balanced.
        self.swallowing = if triggered {
            self.pending
        } else {
            drops_selection
        };
        self.pending = !triggered && drops_selection;
        Press {
            swallow: self.swallowing,
            triggered,
            replay,
        }
    }

    /// Returns whether to swallow the release.
    fn key_up(&mut self) -> bool {
        self.detector.on_key_up();
        std::mem::take(&mut self.swallowing)
    }

    /// Another key went down. Returns whether to send the held tap before it.
    fn other_key(&mut self) -> bool {
        self.expire()
    }

    /// The double tap window closed. Returns whether to send the held tap.
    fn expire(&mut self) -> bool {
        if !std::mem::take(&mut self.pending) {
            return false;
        }
        self.detector.last_tap = None;
        true
    }
}

struct HookState {
    vk_code: u32,
    gate: TapGate,
    window: Duration,
    timer: Option<usize>,
    tx: mpsc::Sender<()>,
}

thread_local! {
    static HOOK_STATE: RefCell<Option<HookState>> = const { RefCell::new(None) };
}

/// Windows Terminal clears the selection on any key but Ctrl, Alt, Shift and Win.
fn key_drops_selection() -> bool {
    let mut buf = [0u16; 64];
    let len = unsafe { GetClassNameW(GetForegroundWindow(), &mut buf) };
    String::from_utf16_lossy(&buf[..len.max(0) as usize]) == "CASCADIA_HOSTING_WINDOW_CLASS"
}

/// Presses the held key for the app. The hook ignores it, being injected.
fn send_tap(vk_code: u32) {
    send_keys(&tap(vk_code));
}

fn tap(vk_code: u32) -> [INPUT; 2] {
    let vk = vk_code as u16;
    [
        key_input(vk, 0, KEYBD_EVENT_FLAGS::default()),
        key_input(vk, 0, KEYEVENTF_KEYUP),
    ]
}

fn key_input(vk: u16, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                wScan: scan,
                dwFlags: flags,
                ..Default::default()
            },
        },
    }
}

fn send_keys(inputs: &[INPUT]) {
    unsafe { SendInput(inputs, size_of::<INPUT>() as i32) };
}

/// Shift, Ctrl, Alt and Win leave the selection alone and type nothing.
fn is_modifier(vk_code: u32) -> bool {
    matches!(vk_code, 0x10..=0x12 | 0x5B | 0x5C | 0xA0..=0xA5)
}

impl HookState {
    fn stop_timer(&mut self) {
        if let Some(id) = self.timer.take() {
            let _ = unsafe { KillTimer(None, id) };
        }
    }

    /// Returns whether to keep the event from the focused app.
    fn on_key(&mut self, message: u32) -> bool {
        match message {
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                let press = self.gate.key_down(Instant::now(), key_drops_selection());
                if press.replay {
                    send_tap(self.vk_code);
                }
                if press.triggered {
                    self.stop_timer();
                    let _ = self.tx.send(());
                } else if press.swallow && self.gate.pending {
                    if press.replay {
                        self.stop_timer();
                    }
                    if self.timer.is_some() {
                        return true;
                    }
                    let ms = self.window.as_millis() as u32;
                    self.timer = Some(unsafe { SetTimer(None, 0, ms, None) });
                }
                press.swallow
            }
            WM_KEYUP | WM_SYSKEYUP => self.gate.key_up(),
            _ => false,
        }
    }

    /// Keeps typing in order: the held tap goes first, then this key again.
    /// Returns whether to drop the original.
    fn on_other_key(&mut self, message: u32, kb: &KBDLLHOOKSTRUCT) -> bool {
        if !matches!(message, WM_KEYDOWN | WM_SYSKEYDOWN)
            || is_modifier(kb.vkCode)
            || !self.gate.other_key()
        {
            return false;
        }
        self.stop_timer();
        let flags = if kb.flags.0 & LLKHF_EXTENDED_FLAG != 0 {
            KEYEVENTF_EXTENDEDKEY
        } else {
            KEYBD_EVENT_FLAGS::default()
        };
        let [down, up] = tap(self.vk_code);
        let key = key_input(kb.vkCode as u16, kb.scanCode as u16, flags);
        send_keys(&[down, up, key]);
        true
    }

    fn on_timer(&mut self, id: usize) {
        if self.timer == Some(id) {
            self.stop_timer();
            if self.gate.expire() {
                send_tap(self.vk_code);
            }
        }
    }
}

unsafe extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let msg = wparam.0 as u32;
        let kb = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };

        // Ignore synthetic keys (e.g. our own Ctrl+C or remappers).
        if (kb.flags.0 & LLKHF_INJECTED_FLAG) == 0 {
            let swallow = HOOK_STATE.with(|cell| {
                // send_tap runs the hook again while the state is borrowed.
                cell.try_borrow_mut().ok().is_some_and(|mut state| {
                    state.as_mut().is_some_and(|s| {
                        if kb.vkCode == s.vk_code {
                            s.on_key(msg)
                        } else {
                            s.on_other_key(msg, kb)
                        }
                    })
                })
            });
            if swallow {
                return LRESULT(1);
            }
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
            gate: TapGate::new(DoubleTapDetector::new(threshold)),
            window: threshold,
            timer: None,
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
        if msg.message == WM_TIMER && msg.hwnd.0.is_null() {
            HOOK_STATE.with(|cell| {
                if let Some(state) = cell.borrow_mut().as_mut() {
                    state.on_timer(msg.wParam.0);
                }
            });
            continue;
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

    fn gate() -> TapGate {
        TapGate::new(DoubleTapDetector::new(Duration::from_millis(400)))
    }

    #[test]
    fn swallows_a_double_tap_where_the_key_drops_the_selection() {
        let mut g = gate();
        let t0 = Instant::now();

        let first = g.key_down(t0, true);
        assert!(first.swallow && !first.triggered);
        assert!(g.key_up());
        let second = g.key_down(t0 + Duration::from_millis(200), true);
        assert!(second.swallow && second.triggered && !second.replay);
        assert!(g.key_up());
        assert!(!g.expire(), "a double tap must not toggle CapsLock");
    }

    #[test]
    fn sends_a_single_swallowed_tap_once_the_window_closes() {
        let mut g = gate();
        let t0 = Instant::now();

        g.key_down(t0, true);
        g.key_up();
        assert!(g.expire());
        assert!(!g.expire());
        let next = g.key_down(t0 + Duration::from_millis(300), true);
        assert!(!next.triggered, "a sent tap cannot start a double tap");
    }

    #[test]
    fn sends_the_old_tap_when_a_new_one_beats_the_timer() {
        let mut g = gate();
        let t0 = Instant::now();

        g.key_down(t0, true);
        g.key_up();
        let late = g.key_down(t0 + Duration::from_millis(450), true);
        assert!(late.swallow && late.replay && !late.triggered);
    }

    #[test]
    fn passes_the_key_elsewhere_and_follows_the_first_tap() {
        let mut g = gate();
        let t0 = Instant::now();

        assert!(!g.key_down(t0, false).swallow);
        assert!(!g.key_up());
        // Focus moved to a terminal between the taps: keep the pair balanced.
        let second = g.key_down(t0 + Duration::from_millis(100), true);
        assert!(!second.swallow && second.triggered);
        assert!(!g.key_up());
    }

    #[test]
    fn another_key_sends_the_held_tap_first() {
        let mut g = gate();
        let t0 = Instant::now();

        g.key_down(t0, true);
        g.key_up();
        assert!(g.other_key());
        assert!(!g.other_key());
        assert!(!g.expire(), "the tap was already sent");
        let next = g.key_down(t0 + Duration::from_millis(100), true);
        assert!(!next.triggered, "typing in between breaks the double tap");
    }

    #[test]
    fn key_repeat_is_swallowed_like_the_press() {
        let mut g = gate();
        let t0 = Instant::now();

        g.key_down(t0, true);
        let repeat = g.key_down(t0 + Duration::from_millis(30), true);
        assert!(repeat.swallow && !repeat.triggered && !repeat.replay);
    }
}
