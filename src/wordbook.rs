//! The wordbook window: every saved word and what steep knows about it.

use std::cell::{Cell, RefCell};
use std::path::Path;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, HDC, InvalidateRect, PAINTSTRUCT, ScreenToClient,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetFocus, SetFocus, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_NEXT, VK_PRIOR, VK_RETURN, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, DestroyWindow, DispatchMessageW, EN_CHANGE, FindWindowW, GetClientRect,
    GetMessageW, IsChild, IsIconic, MINMAXINFO, MSG, PostQuitMessage, SW_RESTORE, SWP_NOACTIVATE,
    SWP_NOZORDER, SetForegroundWindow, SetWindowPos, ShowWindow, TranslateMessage, WA_INACTIVE,
    WM_ACTIVATE, WM_CLOSE, WM_COMMAND, WM_CTLCOLOREDIT, WM_DESTROY, WM_DPICHANGED, WM_ERASEBKGND,
    WM_GETMINMAXINFO, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEWHEEL, WM_PAINT, WM_SIZE,
};
use windows::core::{PCWSTR, w};

use crate::dialog::Dialog;
use crate::overlay::RectF;
use crate::storage::{
    SenseDetail, Store, WordSummary, local_day_number, local_utc_offset_secs, matches_search,
    unix_now,
};
use crate::welcome::{dark_title_bar, text_of};
use crate::wordbook_controls::Controls;
use crate::wordbook_paint::Painter;

const CLASS: PCWSTR = w!("SteepWordbook");

pub(crate) const LIST_WIDTH: f32 = 284.0;
/// The search box, the language filter and the gaps around them take the space above the list.
pub(crate) const LIST_TOP: f32 = 88.0;
pub(crate) const SEARCH_BOX: [f32; 4] = [12.0, 12.0, LIST_WIDTH - 24.0, 32.0];
/// A row and the gap under it.
pub(crate) const ROW_STEP: f32 = 52.0;
pub(crate) const FOOT_HEIGHT: f32 = 45.0;
pub(crate) const FILTER_BOX: [f32; 4] = [12.0, 52.0, LIST_WIDTH - 24.0, 28.0];
/// The language filter's choices and their names.
pub(crate) const LANGS: [(Option<&str>, &str); 3] =
    [(None, "Tất cả"), (Some("en"), "Anh"), (Some("zh"), "Trung")];
/// One notch of the mouse wheel.
const WHEEL_STEP: f32 = 60.0;

/// What makes two entries the same word: the list groups them ignoring ASCII case.
pub(crate) fn key_of(word: &WordSummary) -> (String, String) {
    (
        word.headword.to_ascii_lowercase(),
        word.lang.to_ascii_lowercase(),
    )
}

/// What a click on a drawn button does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    Lang(Option<&'static str>),
}

/// The buttons drawn last and where they are.
pub(crate) type Hits = Vec<(RectF, Action)>;

/// What the window shows.
#[derive(Default)]
pub(crate) struct View {
    /// Every saved word.
    pub(crate) words: Vec<WordSummary>,
    /// The words listed, as places in `words`.
    pub(crate) shown: Vec<usize>,
    /// What is typed in the search box, lowercased.
    pub(crate) query: String,
    /// The language to list, or all of them.
    pub(crate) lang: Option<&'static str>,
    /// A place in `words`. The word may be one the search leaves out.
    pub(crate) selected: Option<usize>,
    /// Meanings of the selected word.
    pub(crate) senses: Vec<SenseDetail>,
    pub(crate) error: Option<String>,
    pub(crate) list_scroll: f32,
    pub(crate) detail_scroll: f32,
    /// Height of the detail text, as last drawn.
    pub(crate) detail_height: f32,
    /// When a word is due counts from here.
    pub(crate) now: i64,
    pub(crate) utc_offset_secs: i64,
}

impl View {
    fn load(store: &Store) -> Result<Self, String> {
        let mut view = View {
            utc_offset_secs: local_utc_offset_secs(),
            ..View::default()
        };
        view.reload(store)?;
        view.select(store, view.shown.first().copied());
        Ok(view)
    }

    /// Reads the words again. The selected word stays selected; if it is gone, the word now
    /// at its row is.
    fn reload(&mut self, store: &Store) -> Result<(), String> {
        let words = store.list_words(None, None, 100_000)?;
        let row = self.selected_row();
        let selected = self.selected.and_then(|i| self.words.get(i)).map(key_of);
        let scroll = self.detail_scroll;
        self.words = words;
        self.refilter();
        // The old places mean nothing in the new list.
        self.selected = None;
        self.senses = Vec::new();
        let same = selected
            .as_ref()
            .and_then(|key| self.words.iter().position(|w| key_of(w) == *key));
        match same {
            Some(index) => {
                self.select(store, Some(index));
                self.detail_scroll = scroll;
            }
            None => {
                let neighbour = row.and_then(|row| {
                    let last = self.shown.len().checked_sub(1)?;
                    self.shown.get(row.min(last)).copied()
                });
                self.select(store, neighbour);
            }
        }
        Ok(())
    }

    fn refilter(&mut self) {
        self.shown = (0..self.words.len())
            .filter(|&i| self.of_lang(&self.words[i], self.lang))
            .filter(|&i| matches_search(&self.words[i], &self.query))
            .collect();
    }

    fn of_lang(&self, word: &WordSummary, lang: Option<&str>) -> bool {
        lang.is_none_or(|lang| word.lang.eq_ignore_ascii_case(lang))
    }

    /// How many words the filter's choice `lang` holds, whatever is searched.
    pub(crate) fn count(&self, lang: Option<&str>) -> usize {
        let words = self.words.iter();
        words.filter(|w| self.of_lang(w, lang)).count()
    }

    fn filter_lang(&mut self, lang: Option<&'static str>) {
        self.lang = lang;
        self.list_scroll = 0.0;
        self.refilter();
    }

    fn search(&mut self, typed: &str) {
        self.query = typed.trim().to_lowercase();
        self.list_scroll = 0.0;
        self.refilter();
    }

    /// Where the selected word is in the list, if it is listed.
    pub(crate) fn selected_row(&self) -> Option<usize> {
        let selected = self.selected?;
        self.shown.iter().position(|&i| i == selected)
    }

    /// The word whose detail is shown.
    pub(crate) fn current(&self) -> Option<&WordSummary> {
        self.selected_row()?;
        self.words.get(self.selected?)
    }

    fn select(&mut self, store: &Store, index: Option<usize>) {
        if self.selected == index {
            return;
        }
        self.selected = index;
        self.detail_scroll = 0.0;
        self.error = None;
        self.senses = Vec::new();
        let Some(word) = index.and_then(|i| self.words.get(i)) else {
            return;
        };
        match store.word_senses(&word.headword, &word.lang) {
            Ok(senses) => self.senses = senses,
            Err(e) => self.error = Some(e),
        }
    }

    pub(crate) fn due_today(&self, word: &WordSummary) -> bool {
        local_day_number(word.due_at, self.utc_offset_secs)
            <= local_day_number(self.now, self.utc_offset_secs)
    }
}

struct State {
    store: Store,
    view: View,
    painter: Painter,
    hits: Hits,
    /// The database's `data_version` when the words were read.
    version: i64,
}

impl State {
    /// Selects a row of the list and scrolls it into view.
    fn select_row(&mut self, row: usize, visible: f32) {
        let index = self.view.shown.get(row).copied();
        self.view.select(&self.store, index);
        self.view.list_scroll = scroll_to_show(self.view.list_scroll, row, ROW_STEP, visible);
    }

    /// Reads the words again if something else, like the popup, has saved since.
    fn catch_up(&mut self) {
        let caught = self.store.data_version().and_then(|version| {
            if version != self.version {
                self.view.reload(&self.store)?;
                self.version = version;
            }
            Ok(())
        });
        if let Err(e) = caught {
            self.view.error = Some(e);
        }
    }

    /// Height of the part of the list that scrolls, for a window \`height\` high.
    fn list_room(height: f32) -> f32 {
        (height - FOOT_HEIGHT - LIST_TOP).max(0.0)
    }

    fn clamp(&mut self, height: f32) {
        let view = &mut self.view;
        let rows = view.shown.len() as f32 * ROW_STEP;
        view.list_scroll = clamp_scroll(view.list_scroll, rows, Self::list_room(height));
        view.detail_scroll = clamp_scroll(view.detail_scroll, view.detail_height, height);
    }
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
    // Outside `STATE`: a call on a control comes back to `wnd_proc` at once.
    static CONTROLS: Cell<Option<Controls>> = const { Cell::new(None) };
    /// The control that had the keyboard when the window was left.
    static FOCUSED: Cell<Option<HWND>> = const { Cell::new(None) };
}

/// Brings an open wordbook to the front.
pub fn bring_forward() {
    if let Ok(window) = unsafe { FindWindowW(CLASS, None) } {
        unsafe {
            if IsIconic(window).as_bool() {
                let _ = ShowWindow(window, SW_RESTORE);
            }
            let _ = SetForegroundWindow(window);
        }
    }
}

/// Shows the wordbook until it is closed. Blocks.
pub fn run_wordbook(db_path: &Path) -> Result<(), String> {
    let store = Store::open(db_path)?;
    // Read before the words, so a save in between is picked up later.
    let version = store.data_version()?;
    let view = View::load(&store)?;
    let fail = |e: windows::core::Error| format!("wordbook window: {e}");

    let dialog =
        Dialog::open_resizable(CLASS, "Sổ từ · steep", 860, 580, Some(wnd_proc)).map_err(fail)?;
    let window = dialog.window;
    dark_title_bar(window);
    let painter = Painter::new(unsafe { GetDpiForWindow(window) } as f32).map_err(fail)?;
    let mut controls = Controls::create(window).map_err(fail)?;
    controls.place(scale(window));
    CONTROLS.set(Some(controls));
    STATE.set(Some(State {
        store,
        view,
        painter,
        hits: Hits::new(),
        version,
    }));
    sync_controls();
    let _ = unsafe { SetForegroundWindow(window) };
    redraw(window);

    let mut msg = MSG::default();
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
        if key_in_search(window, &msg) {
            continue;
        }
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    STATE.set(None);
    CONTROLS.set(None);
    Ok(())
}

/// Keys typed in the search box that act on the list or the window.
fn key_in_search(window: HWND, msg: &MSG) -> bool {
    let Some(controls) = CONTROLS.get() else {
        return false;
    };
    if msg.message != WM_KEYDOWN || msg.hwnd != controls.search {
        return false;
    }
    let key = msg.wParam.0 as u16;
    if [VK_UP, VK_DOWN, VK_PRIOR, VK_NEXT]
        .iter()
        .any(|k| k.0 == key)
    {
        on_key(window, key);
    } else if key == VK_ESCAPE.0 {
        if text_of(controls.search).is_empty() {
            on_key(window, key);
        } else {
            controls.clear_search();
        }
    } else {
        // Enter would only make the box beep.
        return key == VK_RETURN.0;
    }
    true
}

/// Client area at 96 dpi.
fn client_size(window: HWND) -> (f32, f32) {
    let mut rect = RECT::default();
    let _ = unsafe { GetClientRect(window, &mut rect) };
    let scale = scale(window);
    (rect.right as f32 / scale, rect.bottom as f32 / scale)
}

fn scale(window: HWND) -> f32 {
    unsafe { GetDpiForWindow(window) }.max(96) as f32 / 96.0
}

fn redraw(window: HWND) {
    let _ = unsafe { InvalidateRect(Some(window), None, false) };
}

fn paint(window: HWND) {
    let mut ps = PAINTSTRUCT::default();
    let hdc = unsafe { BeginPaint(window, &mut ps) };
    let mut client = RECT::default();
    let _ = unsafe { GetClientRect(window, &mut client) };
    let size = client_size(window);
    STATE.with_borrow_mut(|state| {
        let Some(state) = state else { return };
        state.view.now = unix_now();
        state.clamp(size.1);
        match state.painter.paint(hdc, &client, size, &state.view) {
            Ok((detail_height, hits)) => {
                state.view.detail_height = detail_height;
                state.hits = hits;
            }
            Err(e) => eprintln!("steep: draw wordbook: {e}"),
        }
    });
    let _ = unsafe { EndPaint(window, &ps) };
}

/// Runs \`change\` on the state and draws the result.
fn update(window: HWND, change: impl FnOnce(&mut State, f32)) {
    let height = client_size(window).1;
    STATE.with_borrow_mut(|state| {
        if let Some(state) = state {
            change(state, height);
            state.clamp(height);
        }
    });
    sync_controls();
    redraw(window);
}

/// Shows the controls the state now calls for.
fn sync_controls() {
    let words = STATE.with_borrow(|state| state.as_ref().map(|s| !s.view.words.is_empty()));
    if let (Some(words), Some(controls)) = (words, CONTROLS.get()) {
        controls.show_search(words);
    }
}

fn on_key(window: HWND, key: u16) {
    if key == VK_ESCAPE.0 {
        let _ = unsafe { DestroyWindow(window) };
        return;
    }
    update(window, |state, height| {
        let room = State::list_room(height);
        let page = (room / ROW_STEP).max(1.0) as isize;
        let len = state.view.shown.len();
        let delta = match key {
            k if k == VK_UP.0 => -1,
            k if k == VK_DOWN.0 => 1,
            k if k == VK_PRIOR.0 => -page,
            k if k == VK_NEXT.0 => page,
            k if k == VK_HOME.0 => -(len as isize),
            k if k == VK_END.0 => len as isize,
            _ => return,
        };
        if let Some(row) = step(state.view.selected_row(), delta, len) {
            state.select_row(row, room);
        }
    });
}

fn on_click(window: HWND, x: f32, y: f32) {
    // Leaves the search box, so the keys act on the list again.
    let _ = unsafe { SetFocus(Some(window)) };
    update(window, |state, height| {
        let hit = state.hits.iter().find(|(area, _)| area.contains(x, y));
        if let Some(&(_, action)) = hit {
            match action {
                Action::Lang(lang) => state.view.filter_lang(lang),
            }
            return;
        }
        let room = State::list_room(height);
        if x >= LIST_WIDTH || y < LIST_TOP || y >= LIST_TOP + room {
            return;
        }
        let row = ((y - LIST_TOP + state.view.list_scroll) / ROW_STEP) as usize;
        if row < state.view.shown.len() {
            state.select_row(row, room);
        }
    });
}

/// \`notches\` is positive when the wheel turns away from the user.
fn on_wheel(window: HWND, x: f32, notches: f32) {
    update(window, |state, _| {
        let scroll = if x < LIST_WIDTH {
            &mut state.view.list_scroll
        } else {
            &mut state.view.detail_scroll
        };
        *scroll -= notches * WHEEL_STEP;
    });
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let low = (lparam.0 & 0xFFFF) as i16 as i32;
    let high = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
    match msg {
        WM_PAINT => paint(hwnd),
        WM_ERASEBKGND => return LRESULT(1),
        WM_SIZE => redraw(hwnd),
        WM_LBUTTONDOWN => on_click(hwnd, low as f32 / scale(hwnd), high as f32 / scale(hwnd)),
        WM_MOUSEWHEEL => {
            // The position of a wheel message is on the screen.
            let mut at = POINT { x: low, y: high };
            let _ = unsafe { ScreenToClient(hwnd, &mut at) };
            let notches = ((wparam.0 >> 16) & 0xFFFF) as i16 as f32 / 120.0;
            on_wheel(hwnd, at.x as f32 / scale(hwnd), notches);
        }
        WM_KEYDOWN => on_key(hwnd, wparam.0 as u16),
        WM_COMMAND => {
            let notice = ((wparam.0 >> 16) & 0xFFFF) as u32;
            if let Some(controls) = CONTROLS.get()
                && lparam.0 == controls.search.0 as isize
                && notice == EN_CHANGE
            {
                let typed = text_of(controls.search);
                update(hwnd, |state, _| state.view.search(&typed));
            }
        }
        WM_CTLCOLOREDIT => {
            if let Some(controls) = CONTROLS.get() {
                return controls.color(HDC(wparam.0 as *mut _));
            }
            return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
        }
        WM_ACTIVATE => {
            // Left alone, Windows gives the keyboard back to the window, not to the box.
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                let focus = unsafe { GetFocus() };
                FOCUSED.set(unsafe { IsChild(hwnd, focus) }.as_bool().then_some(focus));
            } else {
                update(hwnd, |state, _| state.catch_up());
                if let Some(focus) = FOCUSED.get() {
                    let _ = unsafe { SetFocus(Some(focus)) };
                    return LRESULT(0);
                }
            }
            return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
        }
        WM_GETMINMAXINFO => {
            let limits = lparam.0 as *mut MINMAXINFO;
            if let Some(limits) = unsafe { limits.as_mut() } {
                limits.ptMinTrackSize.x = (660.0 * scale(hwnd)) as i32;
                limits.ptMinTrackSize.y = (420.0 * scale(hwnd)) as i32;
            }
        }
        WM_DPICHANGED => {
            let dpi = (wparam.0 & 0xFFFF) as f32;
            STATE.with_borrow_mut(|state| {
                if let Some(state) = state {
                    state.painter.set_dpi(dpi);
                }
            });
            if let Some(mut controls) = CONTROLS.get() {
                controls.place(dpi / 96.0);
                CONTROLS.set(Some(controls));
            }
            // Windows suggests where the window goes on the new screen.
            if let Some(to) = unsafe { (lparam.0 as *const RECT).as_ref() } {
                let _ = unsafe {
                    SetWindowPos(
                        hwnd,
                        None,
                        to.left,
                        to.top,
                        to.right - to.left,
                        to.bottom - to.top,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    )
                };
            }
            redraw(hwnd);
        }
        WM_CLOSE => {
            let _ = unsafe { DestroyWindow(hwnd) };
        }
        WM_DESTROY => unsafe { PostQuitMessage(0) },
        _ => return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
    LRESULT(0)
}

/// When the word next comes up, in words.
pub(crate) fn due_label(due_at: i64, now: i64, utc_offset_secs: i64) -> String {
    let days = local_day_number(due_at, utc_offset_secs) - local_day_number(now, utc_offset_secs);
    match days {
        ..=0 => "hôm nay".into(),
        1 => "ngày mai".into(),
        n => format!("{n} ngày nữa"),
    }
}

/// How well the word is remembered: 0 to 4 bars and their name.
pub(crate) fn memory_level(stability_days: f32) -> (usize, &'static str) {
    match stability_days {
        // From 30 days a word counts as learned, as in \`--status\`.
        d if d >= 30.0 => (4, "Đã ngấm"),
        d if d >= 7.0 => (3, "Nhớ khá"),
        d if d >= 2.0 => (2, "Đang nhớ"),
        d if d > 0.0 => (1, "Mới nhớ"),
        _ => (0, "Mới lưu"),
    }
}

/// Keeps a scrolled area from going past either end.
pub(crate) fn clamp_scroll(scroll: f32, content: f32, visible: f32) -> f32 {
    scroll.clamp(0.0, (content - visible).max(0.0))
}

/// The smallest change of \`scroll\` that shows all of the row.
pub(crate) fn scroll_to_show(scroll: f32, row: usize, row_height: f32, visible: f32) -> f32 {
    let top = row as f32 * row_height;
    scroll.max(top + row_height - visible).min(top)
}

/// The row \`delta\` steps from the selected one, stopping at the ends.
pub(crate) fn step(selected: Option<usize>, delta: isize, len: usize) -> Option<usize> {
    let last = len.checked_sub(1)?;
    Some(match selected {
        Some(at) => at.saturating_add_signed(delta).min(last),
        None => 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn book(words: &[(&str, &str)]) -> (Store, View) {
        let store = Store::open_in_memory().unwrap();
        // The last one saved is listed first.
        for (at, (word, meaning)) in words.iter().enumerate().rev() {
            store
                .save_cards_for_word(word, meaning, None, None, "en", -(at as i64))
                .unwrap();
        }
        let view = View::load(&store).unwrap();
        (store, view)
    }

    fn listed(view: &View) -> Vec<&str> {
        let word = |i: &usize| view.words[*i].headword.as_str();
        view.shown.iter().map(word).collect()
    }

    #[test]
    fn search_narrows_the_list_and_keeps_the_selection() {
        let (_store, mut view) = book(&[("run", "chạy"), ("walk", "đi bộ")]);
        assert_eq!(listed(&view), ["run", "walk"]);
        view.search("ĐI BỘ");
        assert_eq!(listed(&view), ["walk"]);
        // The selected word does not match, so no detail is shown.
        assert!(view.current().is_none());
        view.search("");
        assert_eq!(view.current().unwrap().headword, "run");
    }

    #[test]
    fn the_language_filter_works_together_with_the_search() {
        let (store, mut view) = book(&[("run", "chạy"), ("walk", "đi bộ")]);
        store
            .save_cards_for_word("走", "đi bộ", None, None, "zh", -5)
            .unwrap();
        view.words = store.list_words(None, None, 10).unwrap();
        view.filter_lang(Some("zh"));
        assert_eq!(listed(&view), ["走"]);
        view.filter_lang(None);
        view.search("đi");
        assert_eq!(listed(&view), ["walk", "走"]);
        view.filter_lang(Some("en"));
        assert_eq!(listed(&view), ["walk"]);
    }

    #[test]
    fn a_reload_picks_up_other_writes_and_keeps_the_selection() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("steep-wb-{}-{nanos}", std::process::id()));
        let path = dir.join("wordbook.db");
        let store = Store::open(&path).unwrap();
        let other = Store::open(&path).unwrap();
        for (word, at) in [("walk", 1), ("run", 2)] {
            other
                .save_cards_for_word(word, "nghĩa", None, None, "en", at)
                .unwrap();
        }
        let mut view = View::load(&store).unwrap();
        view.select(&store, Some(1));
        let version = store.data_version().unwrap();
        assert_eq!(store.data_version().unwrap(), version);

        other
            .save_cards_for_word("jump", "nhảy", None, None, "en", 3)
            .unwrap();
        assert_ne!(store.data_version().unwrap(), version);
        view.reload(&store).unwrap();
        assert_eq!(listed(&view), ["jump", "run", "walk"]);
        assert_eq!(view.current().unwrap().headword, "walk");

        // The selected word is gone: the row that took its place is selected.
        view.select(&store, Some(1));
        other.delete_cards_for_word("run", "en").unwrap();
        view.reload(&store).unwrap();
        assert_eq!(view.current().unwrap().headword, "walk");
        assert_eq!(view.senses.len(), 1);

        drop((store, other));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_due_label_counts_local_days() {
        let noon = 10 * 86_400 + 43_200;
        assert_eq!(due_label(noon - 5 * 86_400, noon, 0), "hôm nay");
        assert_eq!(due_label(noon + 3_600, noon, 0), "hôm nay");
        assert_eq!(due_label(noon + 86_400, noon, 0), "ngày mai");
        assert_eq!(due_label(noon + 3 * 86_400, noon, 0), "3 ngày nữa");
        // 20:00 UTC is already the next day at UTC+7.
        assert_eq!(due_label(noon + 8 * 3_600, noon, 7 * 3_600), "ngày mai");
    }

    #[test]
    fn memory_bars_fill_as_stability_grows() {
        let bars = |days| memory_level(days).0;
        assert_eq!(
            [0.0, 0.4, 2.0, 7.0, 29.9, 30.0, 400.0].map(bars),
            [0, 1, 2, 3, 3, 4, 4]
        );
        assert_eq!(memory_level(30.0).1, "Đã ngấm");
    }

    #[test]
    fn scrolling_stops_at_both_ends() {
        assert_eq!(clamp_scroll(-20.0, 500.0, 200.0), 0.0);
        assert_eq!(clamp_scroll(900.0, 500.0, 200.0), 300.0);
        assert_eq!(clamp_scroll(50.0, 100.0, 200.0), 0.0);
    }

    #[test]
    fn a_selected_row_is_scrolled_into_view() {
        // Rows of 50 in a list 200 high.
        assert_eq!(scroll_to_show(0.0, 2, 50.0, 200.0), 0.0);
        assert_eq!(scroll_to_show(0.0, 4, 50.0, 200.0), 50.0);
        assert_eq!(scroll_to_show(300.0, 1, 50.0, 200.0), 50.0);
    }

    #[test]
    fn arrows_stop_at_the_first_and_last_word() {
        assert_eq!(step(Some(0), -1, 3), Some(0));
        assert_eq!(step(Some(1), 1, 3), Some(2));
        assert_eq!(step(Some(2), 10, 3), Some(2));
        assert_eq!(step(None, 1, 3), Some(0));
        assert_eq!(step(None, 1, 0), None);
    }
}
