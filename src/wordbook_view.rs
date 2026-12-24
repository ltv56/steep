//! What the wordbook window shows, and what can be done to it without a window.

use std::collections::HashMap;

use crate::storage::{
    EditError, MeaningEdit, SenseDetail, Store, WordSummary, local_day_number,
    local_utc_offset_secs, matches_search,
};
use crate::tts::MissingVoice;

/// What makes two entries the same word: the list groups them ignoring ASCII case.
pub(crate) fn key_of(word: &WordSummary) -> (String, String) {
    (
        word.headword.to_ascii_lowercase(),
        word.lang.to_ascii_lowercase(),
    )
}

/// What the action bar is asking before it does something that cannot be undone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Confirm {
    Word,
    /// One meaning, by its `SenseDetail::sense`.
    Sense(i64),
    /// Closing the window with typed text that is not saved.
    Close,
}

/// A part of the selected word that can be typed in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum FieldId {
    Note,
    /// A meaning, by its `SenseDetail::sense`.
    Meaning(i64),
}

/// Text typed into a field and not saved yet.
struct Draft {
    /// The field as saved when the typing began.
    original: String,
    text: String,
}

/// The field with the text box over it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Editor {
    pub(crate) field: FieldId,
    /// How high the box's text is, at 96 dpi.
    pub(crate) height: f32,
}

/// What became of the last save.
pub(crate) enum Status {
    Saved,
    Failed(String),
}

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
    pub(crate) confirm: Option<Confirm>,
    pub(crate) editor: Option<Editor>,
    pub(crate) status: Option<Status>,
    /// Set when the selected word could not be read aloud.
    pub(crate) missing_voice: Option<MissingVoice>,
    /// Typed and not saved, by word and field. Kept while the window is open.
    drafts: HashMap<((String, String), FieldId), Draft>,
    pub(crate) list_scroll: f32,
    pub(crate) detail_scroll: f32,
    /// Height of the detail text and of the space it scrolls in, as last drawn.
    pub(crate) detail_height: f32,
    pub(crate) detail_room: f32,
    /// When a word is due counts from here.
    pub(crate) now: i64,
    pub(crate) utc_offset_secs: i64,
}

impl View {
    pub(crate) fn load(store: &Store) -> Result<Self, String> {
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
    pub(crate) fn reload(&mut self, store: &Store) -> Result<(), String> {
        let words = store.list_words(None, None, 100_000)?;
        let row = self.selected_row();
        let selected = self.selected.and_then(|i| self.words.get(i)).map(key_of);
        let scroll = self.detail_scroll;
        let open = self.editor.map(|e| (e, self.value(e.field).to_string()));
        self.words = words;
        self.refilter();
        let keys: Vec<_> = self.words.iter().map(key_of).collect();
        self.drafts.retain(|(word, _), _| keys.contains(word));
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
        // The text box stays over its field while what it holds is still what is there.
        if let Some((editor, text)) = open
            && same.is_some()
            && self.has_field(editor.field)
            && self.value(editor.field) == text
        {
            self.editor = Some(editor);
        }
        Ok(())
    }

    pub(crate) fn refilter(&mut self) {
        self.shown = (0..self.words.len())
            .filter(|&i| self.of_lang(&self.words[i], self.lang))
            .filter(|&i| matches_search(&self.words[i], &self.query))
            .collect();
    }

    pub(crate) fn of_lang(&self, word: &WordSummary, lang: Option<&str>) -> bool {
        lang.is_none_or(|lang| word.lang.eq_ignore_ascii_case(lang))
    }

    /// How many words the filter's choice `lang` holds, whatever is searched.
    pub(crate) fn count(&self, lang: Option<&str>) -> usize {
        let words = self.words.iter();
        words.filter(|w| self.of_lang(w, lang)).count()
    }

    pub(crate) fn filter_lang(&mut self, lang: Option<&'static str>) {
        self.lang = lang;
        self.list_scroll = 0.0;
        self.refilter();
    }

    pub(crate) fn search(&mut self, typed: &str) {
        self.query = typed.trim().to_lowercase();
        self.list_scroll = 0.0;
        self.refilter();
    }

    /// Where the selected word is in the list, if it is listed.
    pub(crate) fn selected_row(&self) -> Option<usize> {
        let selected = self.selected?;
        self.shown.iter().position(|&i| i == selected)
    }

    /// The words listed, as \`row_of\` finds them after a reload.
    pub(crate) fn shown_keys(&self) -> Vec<(String, String)> {
        self.shown.iter().map(|&i| key_of(&self.words[i])).collect()
    }

    /// Where a word is in the list now.
    pub(crate) fn row_of(&self, key: &(String, String)) -> Option<usize> {
        self.shown
            .iter()
            .position(|&i| key_of(&self.words[i]) == *key)
    }

    /// The word whose detail is shown.
    pub(crate) fn current(&self) -> Option<&WordSummary> {
        self.selected_row()?;
        self.words.get(self.selected?)
    }

    pub(crate) fn select(&mut self, store: &Store, index: Option<usize>) {
        if self.selected == index {
            return;
        }
        self.selected = index;
        self.detail_scroll = 0.0;
        self.error = None;
        self.confirm = None;
        self.editor = None;
        self.status = None;
        self.missing_voice = None;
        self.senses = Vec::new();
        let Some(word) = index.and_then(|i| self.words.get(i)) else {
            return;
        };
        let key = key_of(word);
        match store.word_senses(&word.headword, &word.lang) {
            Ok(senses) => {
                self.senses = senses;
                self.drop_stale_drafts(&key);
            }
            Err(e) => self.error = Some(e),
        }
    }

    /// Typed text for a meaning or note that was changed or removed elsewhere would
    /// overwrite something its writer never saw.
    fn drop_stale_drafts(&mut self, word: &(String, String)) {
        let before = self.drafts.len();
        let senses = &self.senses;
        let selected = self.selected.and_then(|i| self.words.get(i));
        let note = selected.and_then(|w| w.note.as_deref()).unwrap_or_default();
        self.drafts.retain(|(of, field), draft| match field {
            FieldId::Meaning(id) if of == word => senses
                .iter()
                .any(|s| s.sense == *id && s.meaning == draft.original),
            FieldId::Note if of == word => draft.original == note,
            _ => true,
        });
        if self.drafts.len() < before {
            self.status = Some(Status::Failed(
                "Chỗ này vừa được sửa ở nơi khác, chữ đang gõ đã bỏ.".into(),
            ));
        }
    }

    /// Does what was asked about. Returns whether cards were deleted.
    pub(crate) fn confirmed(&mut self, store: &Store) -> Result<bool, String> {
        let (Some(confirm), Some(word)) = (self.confirm.take(), self.current()) else {
            return Ok(false);
        };
        match confirm {
            // The window closes itself.
            Confirm::Close => return Ok(false),
            Confirm::Word => store.delete_cards_for_word(&word.headword, &word.lang)?,
            Confirm::Sense(id) => {
                let Some(sense) = self.senses.iter().find(|s| s.sense == id) else {
                    return Ok(false);
                };
                let removed = store.delete_sense(&word.headword, &sense.meaning, &word.lang)?;
                self.drafts.remove(&(key_of(word), FieldId::Meaning(id)));
                removed
            }
        };
        self.reload(store)?;
        Ok(true)
    }

    fn has_field(&self, field: FieldId) -> bool {
        match field {
            FieldId::Note => true,
            FieldId::Meaning(id) => self.senses.iter().any(|s| s.sense == id),
        }
    }

    /// The field as the database has it.
    fn saved(&self, field: FieldId) -> &str {
        match field {
            FieldId::Note => self.current().and_then(|w| w.note.as_deref()),
            FieldId::Meaning(id) => {
                let sense = self.senses.iter().find(|s| s.sense == id);
                sense.map(|s| s.meaning.as_str())
            }
        }
        .unwrap_or_default()
    }

    /// The field as it is on screen: what was typed, else what is saved.
    pub(crate) fn value(&self, field: FieldId) -> &str {
        let typed = self
            .current()
            .and_then(|word| self.drafts.get(&(key_of(word), field)));
        match typed {
            Some(draft) => &draft.text,
            None => self.saved(field),
        }
    }

    pub(crate) fn type_in(&mut self, field: FieldId, text: &str) {
        let Some(word) = self.current() else {
            return;
        };
        let key = (key_of(word), field);
        let text = match field {
            FieldId::Meaning(_) => text.replace('\n', " "),
            FieldId::Note => text.to_string(),
        };
        self.status = None;
        let saved = self.saved(field).to_string();
        if text.trim() == saved.trim() {
            self.drafts.remove(&key);
        } else {
            let draft = self.drafts.entry(key).or_insert_with(|| Draft {
                original: saved,
                text: String::new(),
            });
            draft.text = text;
        }
    }

    /// Whether the selected word has typed text that is not saved.
    pub(crate) fn dirty(&self) -> bool {
        self.current().is_some_and(|word| {
            let key = key_of(word);
            self.drafts.keys().any(|(of, _)| *of == key)
        })
    }

    /// The first word with typed text that is not saved, the selected one before others.
    pub(crate) fn unsaved_word(&self) -> Option<usize> {
        let unsaved = |i: &usize| {
            let key = key_of(&self.words[*i]);
            self.drafts.keys().any(|(of, _)| *of == key)
        };
        self.selected
            .filter(unsaved)
            .or_else(|| (0..self.words.len()).find(unsaved))
    }

    /// Before closing: brings up a word with unsaved text and asks about it. Returns false
    /// if there is nothing to ask.
    pub(crate) fn ask_to_close(&mut self, store: &Store) -> bool {
        while let Some(index) = self.unsaved_word() {
            // The question is about a word, so the word has to be in the list.
            if !self.shown.contains(&index) {
                self.query.clear();
                self.lang = None;
                self.refilter();
            }
            // Selecting drops text that no longer applies.
            self.select(store, Some(index));
            if self.dirty() {
                self.confirm = Some(Confirm::Close);
                return true;
            }
        }
        false
    }

    /// Writes what was typed for the selected word. Returns whether anything was written;
    /// on an error the typed text stays.
    pub(crate) fn save(&mut self, store: &Store) -> Result<bool, EditError> {
        let Some(word) = self.current() else {
            return Ok(false);
        };
        let key = key_of(word);
        let mut meanings = Vec::new();
        let mut note = None;
        for ((of, field), draft) in &self.drafts {
            match field {
                _ if *of != key => {}
                FieldId::Note => note = Some((draft.original.as_str(), draft.text.as_str())),
                FieldId::Meaning(sense) => meanings.push(MeaningEdit {
                    sense: *sense,
                    from: &draft.original,
                    to: &draft.text,
                }),
            }
        }
        if meanings.is_empty() && note.is_none() {
            return Ok(false);
        }
        store.save_word_edits(&word.headword, &word.lang, &meanings, note)?;
        self.drafts.retain(|(of, _), _| *of != key);
        self.reload(store).map_err(EditError::Db)?;
        Ok(true)
    }

    pub(crate) fn due_today(&self, word: &WordSummary) -> bool {
        local_day_number(word.due_at, self.utc_offset_secs)
            <= local_day_number(self.now, self.utc_offset_secs)
    }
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
    fn a_word_is_deleted_only_after_the_question() {
        let (store, mut view) = book(&[("run", "chạy"), ("walk", "đi bộ"), ("jump", "nhảy")]);
        view.select(&store, Some(1));
        // Nothing was asked, so nothing is deleted.
        view.confirmed(&store).unwrap();
        assert_eq!(listed(&view), ["run", "walk", "jump"]);

        view.confirm = Some(Confirm::Word);
        view.confirmed(&store).unwrap();
        assert_eq!(listed(&view), ["run", "jump"]);
        assert_eq!(view.current().unwrap().headword, "jump");
        assert_eq!(view.confirm, None);
        // The last row has no word after it, so the one before is selected.
        view.confirm = Some(Confirm::Word);
        view.confirmed(&store).unwrap();
        assert_eq!(view.current().unwrap().headword, "run");
    }

    fn second_meaning(store: &Store, word: &str, meaning: &str) {
        store
            .save_cards_for_word_with_sources(word, meaning, None, None, None, "en", 1)
            .unwrap();
    }

    #[test]
    fn deleting_one_meaning_keeps_the_word_and_its_other_meaning() {
        let (store, mut view) = book(&[("run", "chạy"), ("walk", "đi bộ")]);
        second_meaning(&store, "run", "điều hành");
        view.reload(&store).unwrap();
        assert_eq!(view.current().unwrap().headword, "run");
        view.confirm = Some(Confirm::Sense(view.senses[0].sense));
        assert!(view.confirmed(&store).unwrap());
        assert_eq!(view.current().unwrap().headword, "run");
        let left: Vec<&str> = view.senses.iter().map(|s| s.meaning.as_str()).collect();
        assert_eq!(left, ["điều hành"]);
        // A meaning that is already gone deletes nothing.
        view.confirm = Some(Confirm::Sense(-1));
        assert!(!view.confirmed(&store).unwrap());
        assert_eq!(view.senses.len(), 1);
    }

    #[test]
    fn selecting_another_word_drops_the_question() {
        let (store, mut view) = book(&[("run", "chạy"), ("walk", "đi bộ")]);
        view.confirm = Some(Confirm::Word);
        view.select(&store, Some(1));
        assert_eq!(view.confirm, None);
    }

    #[test]
    fn a_note_is_written_only_on_save_and_a_refused_write_keeps_it() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("steep-note-{}-{nanos}", std::process::id()));
        let path = dir.join("wordbook.db");
        let store = Store::open(&path).unwrap();
        for (word, at) in [("walk", 1), ("run", 2)] {
            store
                .save_cards_for_word(word, "nghĩa", None, None, "en", at)
                .unwrap();
        }
        let note = || {
            store.list_words(None, Some("run"), 1).unwrap()[0]
                .note
                .clone()
        };
        let mut view = View::load(&store).unwrap();
        view.type_in(FieldId::Note, "hay gặp");
        assert!(view.dirty());
        assert_eq!(note(), None);

        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute_batch(
            "CREATE TRIGGER refuse BEFORE UPDATE ON cards
             BEGIN SELECT RAISE(ABORT, 'test write failure'); END;",
        )
        .unwrap();
        assert!(view.save(&store).is_err());
        assert_eq!(view.value(FieldId::Note), "hay gặp");
        // Looking at another word and back keeps the text.
        view.select(&store, Some(1));
        assert!(!view.dirty());
        assert_eq!(view.value(FieldId::Note), "");
        view.select(&store, Some(0));
        assert_eq!(view.value(FieldId::Note), "hay gặp");

        db.execute_batch("DROP TRIGGER refuse;").unwrap();
        assert!(view.save(&store).unwrap());
        assert!(!view.dirty());
        assert_eq!(note().as_deref(), Some("hay gặp"));
        // Spaces around the saved text are not a change.
        view.type_in(FieldId::Note, "hay gặp ");
        assert!(!view.dirty());
        assert!(!view.save(&store).unwrap());

        drop((store, db));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_typed_meaning_is_saved_or_dropped_if_it_changed_elsewhere() {
        let (store, mut view) = book(&[("run", "chạy"), ("walk", "đi bộ")]);
        second_meaning(&store, "run", "điều hành");
        view.reload(&store).unwrap();
        let first = FieldId::Meaning(view.senses[0].sense);
        let second = FieldId::Meaning(view.senses[1].sense);
        view.type_in(first, "chạy\nbộ");
        assert!(view.save(&store).unwrap());
        // A meaning is one line.
        assert_eq!(view.senses[0].meaning, "chạy bộ");
        assert_eq!(view.current().unwrap().meaning, "1. chạy bộ; 2. điều hành");

        view.type_in(second, "vận hành");
        store
            .update_word("run", None, Some("quản lý"), None, Some(2))
            .unwrap();
        view.reload(&store).unwrap();
        assert!(!view.dirty());
        assert_eq!(view.value(second), "quản lý");
        assert!(matches!(view.status, Some(Status::Failed(_))));

        // Deleting a meaning with typed text is not a change from elsewhere.
        view.type_in(second, "vận hành");
        view.confirm = Some(Confirm::Sense(view.senses[1].sense));
        view.confirmed(&store).unwrap();
        assert!(view.status.is_none() && !view.dirty());
    }

    #[test]
    fn a_typed_note_does_not_overwrite_one_written_elsewhere() {
        let (store, mut view) = book(&[("run", "chạy"), ("walk", "đi bộ")]);
        view.type_in(FieldId::Note, "hay gặp");
        store
            .update_word("run", None, None, Some("ở nơi khác"), None)
            .unwrap();
        // Saved before the window has read the change.
        assert_eq!(view.save(&store), Err(EditError::Changed));
        view.reload(&store).unwrap();
        assert_eq!(view.value(FieldId::Note), "ở nơi khác");
        assert!(!view.dirty());
        assert!(matches!(view.status, Some(Status::Failed(_))));
    }

    #[test]
    fn a_reload_keeps_the_text_box_unless_its_text_changed() {
        let (store, mut view) = book(&[("run", "chạy"), ("walk", "đi bộ")]);
        view.editor = Some(Editor {
            field: FieldId::Note,
            height: 0.0,
        });
        view.type_in(FieldId::Note, "ghi");
        store
            .save_cards_for_word("jump", "nhảy", None, None, "en", 5)
            .unwrap();
        view.reload(&store).unwrap();
        assert!(view.editor.is_some_and(|e| e.field == FieldId::Note));
        store
            .update_word("run", None, None, Some("ở nơi khác"), None)
            .unwrap();
        view.reload(&store).unwrap();
        assert!(view.editor.is_none());
    }

    #[test]
    fn a_word_on_screen_is_found_again_after_a_reload() {
        let (store, mut view) = book(&[("run", "chạy"), ("walk", "đi bộ")]);
        let drawn = view.shown_keys();
        store
            .save_cards_for_word("jump", "nhảy", None, None, "en", 5)
            .unwrap();
        view.reload(&store).unwrap();
        assert_eq!(view.row_of(&drawn[1]), Some(2));
        store.delete_cards_for_word("walk", "en").unwrap();
        view.reload(&store).unwrap();
        assert_eq!(view.row_of(&drawn[1]), None);
    }

    #[test]
    fn closing_asks_first_when_typed_text_is_not_saved() {
        let (store, mut view) = book(&[("run", "chạy"), ("walk", "đi bộ")]);
        assert!(!view.ask_to_close(&store));
        view.select(&store, Some(1));
        view.type_in(FieldId::Note, "ghi chú");
        view.select(&store, Some(0));
        // The word with the text is brought up with the question.
        assert!(view.ask_to_close(&store));
        assert_eq!(view.current().unwrap().headword, "walk");
        assert_eq!(view.confirm, Some(Confirm::Close));
        // Deleting that word leaves nothing to ask about.
        view.confirm = Some(Confirm::Word);
        view.confirmed(&store).unwrap();
        assert!(!view.ask_to_close(&store));
    }

    #[test]
    fn closing_does_not_ask_about_text_that_no_longer_applies() {
        let (store, mut view) = book(&[("run", "chạy"), ("walk", "đi bộ")]);
        view.select(&store, Some(1));
        view.type_in(FieldId::Meaning(view.senses[0].sense), "tản bộ");
        view.select(&store, Some(0));
        store
            .update_word("walk", None, Some("dạo"), None, None)
            .unwrap();
        view.reload(&store).unwrap();
        assert!(!view.ask_to_close(&store));
    }

    #[test]
    fn closing_brings_up_unsaved_text_that_the_search_hides() {
        let (store, mut view) = book(&[("run", "chạy"), ("walk", "đi bộ"), ("jump", "nhảy")]);
        view.select(&store, Some(1));
        view.type_in(FieldId::Meaning(view.senses[0].sense), "tản bộ");
        view.select(&store, Some(2));
        view.type_in(FieldId::Note, "ghi chú");
        view.select(&store, Some(0));
        // The first text no longer applies, and the search hides the word with the other.
        store
            .update_word("walk", None, Some("dạo"), None, None)
            .unwrap();
        view.reload(&store).unwrap();
        view.search("walk");
        assert!(view.ask_to_close(&store));
        assert_eq!(view.current().unwrap().headword, "jump");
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
