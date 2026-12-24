//! The wordbook window: every saved word and what steep knows about it.

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, HDC, InvalidateRect, PAINTSTRUCT, ScreenToClient, UpdateWindow,
};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetDoubleClickTime, GetFocus, SetFocus, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME,
    VK_NEXT, VK_PRIOR, VK_RETURN, VK_UP,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    DefWindowProcW, DestroyWindow, DispatchMessageW, EN_CHANGE, EN_KILLFOCUS, FindWindowW,
    GetClientRect, GetCursorPos, GetMessageW, HTCLIENT, IDC_ARROW, IDC_HAND, IsChild, IsIconic,
    IsWindowVisible, LoadCursorW, MINMAXINFO, MSG, PostQuitMessage, SW_RESTORE, SW_SHOWNORMAL,
    SWP_NOACTIVATE, SWP_NOZORDER, SetCursor, SetForegroundWindow, SetWindowPos, ShowWindow,
    TranslateMessage, WA_INACTIVE, WM_ACTIVATE, WM_CLOSE, WM_COMMAND, WM_CTLCOLOREDIT, WM_DESTROY,
    WM_DPICHANGED, WM_ERASEBKGND, WM_GETMINMAXINFO, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEWHEEL,
    WM_PAINT, WM_SETCURSOR, WM_SIZE,
};
use windows::core::{PCWSTR, w};

use crate::dialog::Dialog;
use crate::overlay::RectF;
use crate::review::{DEFAULT_MAX_NEW_PER_DAY, DEFAULT_MAX_REVIEW_PER_DAY, write_edgebar_status};
use crate::storage::{EditError, Store, unix_now};
use crate::tts::speak_async;
use crate::welcome::{dark_title_bar, text_of};
use crate::wordbook_controls::Controls;
use crate::wordbook_paint::Painter;
use crate::wordbook_view::{
    Confirm, Editor, FieldId, Status, View, clamp_scroll, scroll_to_show, step,
};

const CLASS: PCWSTR = w!("SteepWordbook");

pub(crate) const LIST_WIDTH: f32 = 284.0;
/// The search box, the language filter and the gaps around them take the space above the list.
pub(crate) const LIST_TOP: f32 = 88.0;
pub(crate) const SEARCH_BOX: [f32; 4] = [12.0, 12.0, LIST_WIDTH - 24.0, 32.0];
/// A row and the gap under it.
pub(crate) const ROW_STEP: f32 = 52.0;
pub(crate) const FOOT_HEIGHT: f32 = 45.0;
/// The bar of buttons under the detail; a question that needs two lines makes it taller.
pub(crate) const ACTIONS_HEIGHT: f32 = 53.0;
pub(crate) const FILTER_BOX: [f32; 4] = [12.0, 52.0, LIST_WIDTH - 24.0, 28.0];
/// The language filter's choices and their names.
pub(crate) const LANGS: [(Option<&str>, &str); 3] =
    [(None, "Tất cả"), (Some("en"), "Anh"), (Some("zh"), "Trung")];
/// One notch of the mouse wheel.
const WHEEL_STEP: f32 = 60.0;

/// What a click on a drawn button does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Action {
    Lang(Option<&'static str>),
    Edit(FieldId),
    Save,
    Speak,
    VoiceSettings,
    DeleteWord,
    DeleteSense(i64),
    /// The answers to a question in the action bar.
    Keep,
    Confirm,
}

/// The buttons drawn last and where they are.
pub(crate) type Hits = Vec<(RectF, Action)>;

struct State {
    store: Store,
    view: View,
    painter: Painter,
    hits: Hits,
    /// Where the text of the field being edited goes, as last drawn.
    field_area: Option<RectF>,
    /// The database's `data_version` when the words were read.
    version: i64,
    /// When the last question about deleting appeared.
    asked: Instant,
    /// The list and its scroll as still on screen, when the words have been read again
    /// and not drawn yet.
    undrawn: Option<(Vec<(String, String)>, f32)>,
}

impl State {
    fn act(&mut self, action: Action) {
        match action {
            Action::Lang(lang) => self.view.filter_lang(lang),
            // Opening a text box cannot happen while the state is borrowed: `open_field`.
            Action::Edit(_) => {}
            // Both call out of the process, also outside the borrow: `on_click`.
            Action::Speak | Action::VoiceSettings => {}
            Action::Save => self.save(),
            Action::DeleteWord => self.ask(Confirm::Word),
            Action::DeleteSense(sense) => self.ask(Confirm::Sense(sense)),
            Action::Keep => self.view.confirm = None,
            // "Xoá n thẻ" appears where "Xoá từ" was: the second click of a double
            // click has not read the question.
            Action::Confirm if self.asked.elapsed() < double_click() => {}
            Action::Confirm => match self.view.confirmed(&self.store) {
                Ok(true) => self.publish_due(),
                Ok(false) => {}
                Err(e) => {
                    eprintln!("steep: wordbook delete: {e}");
                    self.view.error = Some("Chưa xoá được, database đang bận. Thử lại.".into());
                }
            },
        }
    }

    fn ask(&mut self, question: Confirm) {
        self.view.confirm = Some(question);
        self.asked = Instant::now();
    }

    fn save(&mut self) {
        let why = match self.view.save(&self.store) {
            Ok(written) => {
                if written {
                    self.view.status = Some(Status::Saved);
                }
                return;
            }
            Err(EditError::Empty) => "Nghĩa không được để trống.".into(),
            Err(EditError::Duplicate(meaning)) => format!("Từ này đã có nghĩa “{meaning}”."),
            Err(EditError::Changed) => {
                // Shows what is saved now; typed text that no longer applies is dropped.
                if let Err(e) = self.view.reload(&self.store) {
                    eprintln!("steep: wordbook reload: {e}");
                }
                "Từ này vừa được sửa ở nơi khác. Chưa lưu gì.".into()
            }
            Err(EditError::Db(e)) => {
                eprintln!("steep: wordbook save: {e}");
                "Chưa lưu được, database đang bận. Chữ bạn gõ còn nguyên, bấm Lưu lại.".into()
            }
        };
        self.view.status = Some(Status::Failed(why));
    }

    /// Tells edgebar how many cards are due now that some are gone.
    fn publish_due(&self) {
        let counted = self.store.due_counts(
            unix_now(),
            DEFAULT_MAX_NEW_PER_DAY,
            DEFAULT_MAX_REVIEW_PER_DAY,
        );
        if let Err(e) = counted.and_then(|summary| write_edgebar_status(&summary)) {
            eprintln!("steep: {e}");
        }
    }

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
                let drawn = (self.view.shown_keys(), self.view.list_scroll);
                self.undrawn.get_or_insert(drawn);
                self.view.reload(&self.store)?;
                self.version = version;
            }
            Ok(())
        });
        if let Err(e) = caught {
            self.view.error = Some(e);
        }
    }

    /// The row of the word seen \`below\` the top of the list.
    fn row_at(&self, below: f32) -> Option<usize> {
        let row = |scroll: f32| ((below + scroll) / ROW_STEP) as usize;
        match &self.undrawn {
            // A click that brings the window back arrives before the new list is drawn.
            Some((keys, scroll)) => self.view.row_of(keys.get(row(*scroll))?),
            None => Some(row(self.view.list_scroll)).filter(|&r| r < self.view.shown.len()),
        }
    }

    /// The button at a point, at 96 dpi.
    fn hit(&self, x: f32, y: f32) -> Option<Action> {
        hit_at(&self.hits, self.view.detail_room, x, y)
    }

    /// Scrolls the detail so that a field about to be edited is in sight.
    fn show_field(&mut self, field: FieldId, height: f32) {
        let area = self
            .hits
            .iter()
            .find(|(_, action)| *action == Action::Edit(field));
        let room = self.view.detail_room.min(height);
        if let Some((area, _)) = area {
            let below = (area.bottom - room).max(0.0);
            // A field higher than the room shows its start.
            self.view.detail_scroll += below.min(area.top);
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
        view.detail_scroll = clamp_scroll(view.detail_scroll, view.detail_height, view.detail_room);
    }
}

/// The detail's areas are whole even where they run under the action bar, which starts at
/// `detail_room`; only what is above it takes a click.
fn hit_at(hits: &[(RectF, Action)], detail_room: f32, x: f32, y: f32) -> Option<Action> {
    let hidden = |action: Action| {
        y >= detail_room
            && matches!(
                action,
                Action::Edit(_) | Action::Speak | Action::VoiceSettings | Action::DeleteSense(_)
            )
    };
    let mut hits = hits.iter();
    hits.find(|&&(area, action)| area.contains(x, y) && !hidden(action))
        .map(|&(_, action)| action)
}

fn double_click() -> Duration {
    Duration::from_millis(u64::from(unsafe { GetDoubleClickTime() }))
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
        raise(window);
    }
}

fn raise(window: HWND) {
    unsafe {
        if IsIconic(window).as_bool() {
            let _ = ShowWindow(window, SW_RESTORE);
        }
        let _ = SetForegroundWindow(window);
    }
}

/// Shows the wordbook until it is closed. Blocks.
pub fn run_wordbook(db_path: &Path) -> Result<(), String> {
    let store = Store::open(db_path)?;
    // Read before the words, so a save in between is picked up later.
    let version = store.data_version()?;
    let view = View::load(&store)?;
    let fail = |e: windows::core::Error| format!("wordbook window: {e}");
    // For the speech engine.
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };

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
        field_area: None,
        version,
        asked: Instant::now(),
        undrawn: None,
    }));
    sync_controls();
    let _ = unsafe { SetForegroundWindow(window) };
    redraw(window);

    let mut msg = MSG::default();
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
        if key_in_search(window, &msg) || key_in_field(window, &msg) {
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

/// Escape leaves the text box, keeping what was typed; left to a multi-line box, it would
/// close the window. Enter leaves a meaning, which is one line.
fn key_in_field(window: HWND, msg: &MSG) -> bool {
    let in_field = CONTROLS.get().is_some_and(|c| msg.hwnd == c.field);
    if !in_field || msg.message != WM_KEYDOWN {
        return false;
    }
    let key = msg.wParam.0 as u16;
    let meaning = STATE.with_borrow(|state| {
        let editor = state.as_ref().and_then(|s| s.view.editor);
        editor.is_some_and(|e| matches!(e.field, FieldId::Meaning(_)))
    });
    if key != VK_ESCAPE.0 && !(key == VK_RETURN.0 && meaning) {
        return false;
    }
    let _ = unsafe { SetFocus(Some(window)) };
    true
}

/// Closes the window, unless typed text is unsaved; then it asks in the action bar.
fn close(window: HWND) {
    let unsaved =
        STATE.with_borrow(|s| s.as_ref().is_some_and(|s| s.view.unsaved_word().is_some()));
    // A question in a minimized window would not be seen, and the list has no height to
    // scroll in until the window is back.
    if unsaved {
        raise(window);
    }
    let mut asking = false;
    let mut searching = true;
    update(window, |state, _| {
        asking = state.view.ask_to_close(&state.store);
        searching = !state.view.query.is_empty();
    });
    if !asking {
        let _ = unsafe { DestroyWindow(window) };
        return;
    }
    // Asking may have dropped the search to list the word, so its box follows. This comes
    // before the scroll, which emptying the box would undo.
    if !searching && let Some(controls) = CONTROLS.get() {
        controls.clear_search();
    }
    update(window, |state, height| {
        if let Some(row) = state.view.selected_row() {
            state.select_row(row, State::list_room(height));
        }
    });
}

/// Reads the selected word aloud.
fn speak(window: HWND) {
    let word = STATE.with_borrow(|s| {
        let current = s.as_ref().and_then(|s| s.view.current());
        current.map(|w| w.headword.clone())
    });
    let Some(word) = word else {
        return;
    };
    let missing = speak_async(&word).err();
    update(window, |state, _| state.view.missing_voice = missing);
}

fn open_voice_settings() {
    unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            w!("ms-settings:speech"),
            None,
            None,
            SW_SHOWNORMAL,
        );
    }
}

/// Puts the text box over a field.
fn open_field(window: HWND, field: FieldId) {
    let Some(controls) = CONTROLS.get() else {
        return;
    };
    let height = client_size(window).1;
    let text = STATE.with_borrow_mut(|state| {
        let state = state.as_mut()?;
        state.show_field(field, height);
        state.view.editor = Some(Editor { field, height: 0.0 });
        Some(state.view.value(field).to_string())
    });
    let Some(text) = text else {
        return;
    };
    controls.fill_field(&text, matches!(field, FieldId::Meaning(_)));
    redraw(window);
    // Draws now, which places the box over the field.
    let _ = unsafe { UpdateWindow(window) };
    controls.focus_field();
    fit_field(window);
}

/// Gives the field as much room as its text box needs.
fn fit_field(window: HWND) {
    let Some(controls) = CONTROLS.get() else {
        return;
    };
    let large = STATE.with_borrow(|state| {
        let editor = state.as_ref().and_then(|s| s.view.editor);
        editor.is_some_and(|e| matches!(e.field, FieldId::Meaning(_)))
    });
    let height = controls.field_height(scale(window), large);
    update(window, |state, _| {
        if let Some(editor) = &mut state.view.editor {
            editor.height = height;
        }
    });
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
            Ok(drawn) => {
                state.view.detail_height = drawn.detail_height;
                state.view.detail_room = drawn.detail_room;
                state.hits = drawn.hits;
                state.field_area = drawn.field_area;
                state.undrawn = None;
            }
            Err(e) => eprintln!("steep: draw wordbook: {e}"),
        }
    });
    let _ = unsafe { EndPaint(window, &ps) };
    sync_controls();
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
    let wanted = STATE.with_borrow(|state| {
        let state = state.as_ref()?;
        let field = state.view.editor.and(state.field_area);
        Some((!state.view.words.is_empty(), field))
    });
    if let (Some((words, field)), Some(controls)) = (wanted, CONTROLS.get()) {
        controls.show_search(words);
        controls.show_field(field);
    }
}

fn on_key(window: HWND, key: u16) {
    if key == VK_ESCAPE.0 {
        let asking = STATE.with_borrow(|s| s.as_ref().is_some_and(|s| s.view.confirm.is_some()));
        // Escape only backs out of things. It never closes the window.
        if asking {
            update(window, |state, _| state.act(Action::Keep));
        }
        return;
    }
    if key == VK_DELETE.0 {
        update(window, |state, _| {
            if state.view.current().is_some() {
                state.act(Action::DeleteWord);
            }
        });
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
    // Leaves the text boxes, so the keys act on the list again.
    let _ = unsafe { SetFocus(Some(window)) };
    // The drawn search box is larger than the text box in it.
    let [left, top, width, height] = SEARCH_BOX;
    if (left..left + width).contains(&x)
        && (top..top + height).contains(&y)
        && let Some(controls) = CONTROLS.get()
        && unsafe { IsWindowVisible(controls.search) }.as_bool()
    {
        let _ = unsafe { SetFocus(Some(controls.search)) };
        return;
    }
    let hit = STATE.with_borrow(|s| s.as_ref().and_then(|s| s.hit(x, y)));
    if let Some(Action::Edit(field)) = hit {
        open_field(window, field);
        return;
    }
    let closing = STATE.with_borrow(|s| {
        s.as_ref()
            .is_some_and(|s| s.view.confirm == Some(Confirm::Close))
    });
    if closing && hit == Some(Action::Confirm) {
        let _ = unsafe { DestroyWindow(window) };
        return;
    }
    match hit {
        Some(Action::Speak) => return speak(window),
        Some(Action::VoiceSettings) => return open_voice_settings(),
        _ => {}
    }
    update(window, |state, height| {
        if let Some(action) = state.hit(x, y) {
            state.act(action);
            return;
        }
        let room = State::list_room(height);
        if x >= LIST_WIDTH || y < LIST_TOP || y >= LIST_TOP + room {
            return;
        }
        if let Some(row) = state.row_at(y - LIST_TOP) {
            state.select_row(row, room);
        }
    });
}

/// \`notches\` is positive when the wheel turns away from the user.
fn on_wheel(window: HWND, x: f32, notches: f32) {
    // The text box does not scroll with the detail under it.
    if x >= LIST_WIDTH
        && CONTROLS
            .get()
            .is_some_and(|c| unsafe { GetFocus() } == c.field)
    {
        let _ = unsafe { SetFocus(Some(window)) };
    }
    update(window, |state, _| {
        let scroll = if x < LIST_WIDTH {
            &mut state.view.list_scroll
        } else {
            // Also a box that is waiting for the window to be active again.
            state.view.editor = None;
            &mut state.view.detail_scroll
        };
        *scroll -= notches * WHEEL_STEP;
    });
}

/// What a text box reports.
fn on_notice(window: HWND, from: HWND, notice: u32) {
    let Some(controls) = CONTROLS.get() else {
        return;
    };
    if from == controls.search && notice == EN_CHANGE {
        let typed = text_of(controls.search);
        update(window, |state, _| state.view.search(&typed));
    } else if from == controls.field && notice == EN_CHANGE {
        // The box ends its lines with two characters.
        let typed = text_of(controls.field).replace("\r\n", "\n");
        update(window, |state, _| {
            if let Some(editor) = state.view.editor {
                state.view.type_in(editor.field, &typed);
            }
        });
        fit_field(window);
    } else if from == controls.field
        && notice == EN_KILLFOCUS
        // With no focus at all the whole window was left, and the box waits for it.
        && !unsafe { GetFocus() }.is_invalid()
    {
        update(window, |state, _| state.view.editor = None);
    }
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
        WM_SETCURSOR if (lparam.0 & 0xFFFF) as u32 == HTCLIENT && wparam.0 == hwnd.0 as usize => {
            let mut at = POINT::default();
            let _ =
                unsafe { GetCursorPos(&mut at).and_then(|()| ScreenToClient(hwnd, &mut at).ok()) };
            let (x, y) = (at.x as f32 / scale(hwnd), at.y as f32 / scale(hwnd));
            let over = STATE.with_borrow(|s| s.as_ref().is_some_and(|s| s.hit(x, y).is_some()));
            let shape = if over { IDC_HAND } else { IDC_ARROW };
            unsafe { SetCursor(LoadCursorW(None, shape).ok()) };
            return LRESULT(1);
        }
        WM_SIZE => {
            redraw(hwnd);
            let editing =
                STATE.with_borrow(|s| s.as_ref().is_some_and(|s| s.view.editor.is_some()));
            // A new width wraps the text in the box differently.
            if editing {
                let _ = unsafe { UpdateWindow(hwnd) };
                fit_field(hwnd);
            }
        }
        WM_LBUTTONDOWN => on_click(hwnd, low as f32 / scale(hwnd), high as f32 / scale(hwnd)),
        WM_MOUSEWHEEL => {
            // The position of a wheel message is on the screen.
            let mut at = POINT { x: low, y: high };
            let _ = unsafe { ScreenToClient(hwnd, &mut at) };
            let notches = ((wparam.0 >> 16) & 0xFFFF) as i16 as f32 / 120.0;
            on_wheel(hwnd, at.x as f32 / scale(hwnd), notches);
        }
        WM_KEYDOWN => on_key(hwnd, wparam.0 as u16),
        WM_COMMAND => on_notice(
            hwnd,
            HWND(lparam.0 as *mut _),
            ((wparam.0 >> 16) & 0xFFFF) as u32,
        ),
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
                // The box may have been closed since.
                if let Some(focus) = FOCUSED
                    .get()
                    .filter(|&f| unsafe { IsWindowVisible(f) }.as_bool())
                {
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
            // The box's font is about to be replaced, so the box closes.
            if CONTROLS
                .get()
                .is_some_and(|c| unsafe { GetFocus() } == c.field)
            {
                let _ = unsafe { SetFocus(Some(hwnd)) };
            }
            let dpi = (wparam.0 & 0xFFFF) as f32;
            STATE.with_borrow_mut(|state| {
                if let Some(state) = state {
                    state.painter.set_dpi(dpi);
                    state.view.editor = None;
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
        WM_CLOSE => close(hwnd),
        WM_DESTROY => unsafe { PostQuitMessage(0) },
        _ => return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
    LRESULT(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_part_of_the_detail_under_the_action_bar_takes_no_click() {
        let area = |top, bottom| RectF {
            left: 300.0,
            top,
            right: 600.0,
            bottom,
        };
        // The bar starts at 500. The note runs under it, and a meaning is all under it.
        let hits = [
            (area(520.0, 550.0), Action::DeleteWord),
            (area(480.0, 560.0), Action::Edit(FieldId::Note)),
            (area(530.0, 560.0), Action::DeleteSense(1)),
        ];
        let at = |y| hit_at(&hits, 500.0, 400.0, y);
        assert_eq!(at(490.0), Some(Action::Edit(FieldId::Note)));
        assert_eq!(at(510.0), None);
        assert_eq!(at(555.0), None);
        // The bar's own buttons are there.
        assert_eq!(at(540.0), Some(Action::DeleteWord));
    }
}
