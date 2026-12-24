use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use windows::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};

use crate::dict::join_glosses;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LookupEntry {
    pub id: i64,
    pub query: String,
    pub context: Option<String>,
    pub lang: String,
    pub app_name: Option<String>,
    pub window_title: Option<String>,
    pub source_url: Option<String>,
    pub meaning: String,
    pub ipa: Option<String>,
    pub examples: Vec<String>,
    pub sentence_translation: Option<String>,
    pub created_at: i64,
}

#[derive(Debug, Clone)]
pub struct NewLookup {
    pub query: String,
    pub context: Option<String>,
    pub lang: String,
    pub app_name: Option<String>,
    pub window_title: Option<String>,
    pub source_url: Option<String>,
    pub meaning: String,
    pub ipa: Option<String>,
    pub examples: Vec<String>,
    pub sentence_translation: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CardType {
    WordToMeaning,
    Cloze,
    MeaningToWord,
    /// Hear the word, say what it means.
    Listening,
}

impl CardType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::WordToMeaning => "word_to_meaning",
            Self::Cloze => "cloze",
            Self::MeaningToWord => "meaning_to_word",
            Self::Listening => "listening",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "cloze" => Self::Cloze,
            "meaning_to_word" => Self::MeaningToWord,
            "listening" => Self::Listening,
            _ => Self::WordToMeaning,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ContextSource {
    Source,
    AiExample,
    Unknown,
}

impl ContextSource {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Source => "source",
            Self::AiExample => "ai_example",
            Self::Unknown => "unknown",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "source" => Self::Source,
            "ai_example" => Self::AiExample,
            _ => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Card {
    pub id: i64,
    pub headword: String,
    pub meaning: String,
    pub ipa: Option<String>,
    pub context: Option<String>,
    pub context_source: ContextSource,
    pub card_type: CardType,
    pub lang: String,
    pub stability: Option<f32>,
    pub difficulty: Option<f32>,
    pub reps: i64,
    pub lapses: i64,
    pub due_at: i64,
    pub last_reviewed_at: Option<i64>,
    pub created_at: i64,
}

impl Card {
    /// The sentence that tells which meaning is asked. Other cards would give the answer away.
    pub fn front_sentence(&self) -> Option<&str> {
        if self.card_type != CardType::WordToMeaning {
            return None;
        }
        self.context.as_deref().filter(|c| !c.trim().is_empty())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DueSummary {
    pub due_new: usize,
    pub due_review: usize,
    pub total_due: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompetenceStats {
    pub steeped_words: usize,
    pub active_outputs: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WordSummary {
    pub headword: String,
    pub lang: String,
    /// Every meaning in one line, numbered when there are several.
    pub meaning: String,
    /// The meanings one by one, as searched.
    pub meanings: Vec<String>,
    pub ipa: Option<String>,
    pub context: Option<String>,
    pub note: Option<String>,
    pub card_count: usize,
    pub reps: i64,
    pub stability: f32,
    pub due_at: i64,
}

/// A meaning changed in the wordbook: what it was when read, and what it becomes.
pub struct MeaningEdit<'a> {
    pub sense: i64,
    pub from: &'a str,
    pub to: &'a str,
}

/// Why `save_word_edits` wrote nothing.
#[derive(Debug, PartialEq, Eq)]
pub enum EditError {
    Empty,
    /// The word would have this meaning twice.
    Duplicate(String),
    /// The word or one of the meanings is no longer as it was read.
    Changed,
    Db(String),
}

/// Whether the headword, a meaning or the note has `needle`, which is already lowercased.
/// `to_lowercase` in Rust because SQLite's `LOWER` only handles ASCII.
pub fn matches_search(word: &WordSummary, needle: &str) -> bool {
    [word.headword.as_str()]
        .into_iter()
        .chain(word.meanings.iter().map(String::as_str))
        .chain(word.note.as_deref())
        .any(|text| text.to_lowercase().contains(needle))
}

/// One saved meaning of a word, as the wordbook shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SenseDetail {
    /// Tells the word's meanings apart. A deleted meaning's number can be used again.
    pub sense: i64,
    pub meaning: String,
    pub sentence: Option<String>,
    pub source: ContextSource,
    pub cards: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OutputKind {
    Sentence,
    Journal,
    Speaking,
}

impl OutputKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Sentence => "sentence",
            Self::Journal => "journal",
            Self::Speaking => "speaking",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "journal" => Self::Journal,
            "speaking" | "ielts_speaking" => Self::Speaking,
            _ => Self::Sentence,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputEntry {
    pub id: i64,
    pub kind: OutputKind,
    pub card_id: Option<i64>,
    pub target_word: Option<String>,
    pub lang: String,
    pub user_text: String,
    pub is_correct: bool,
    pub corrected_text: String,
    pub feedback: String,
    pub created_at: i64,
}

#[derive(Debug, Clone)]
pub struct NewOutput {
    pub kind: OutputKind,
    pub card_id: Option<i64>,
    pub target_word: Option<String>,
    pub lang: String,
    pub user_text: String,
    pub is_correct: bool,
    pub corrected_text: String,
    pub feedback: String,
}

pub struct Store {
    conn: Connection,
}

/// One saved meaning of a word. All its cards share `sense`.
struct Sense {
    sense: i64,
    lang: String,
    headword: String,
    meaning: String,
}

/// `to_lowercase` in Rust because SQLite's `LOWER` only handles ASCII.
/// End punctuation is ignored: cards saved by 0.2.0 kept the dictionary's periods.
fn same_meaning(a: &str, b: &str) -> bool {
    let key = |m: &str| join_glosses(m.split("; ")).to_lowercase();
    key(a) == key(b)
}

fn cards_table(name: &str) -> String {
    format!(
        "CREATE TABLE IF NOT EXISTS {name} (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            headword TEXT NOT NULL,
            meaning TEXT NOT NULL,
            ipa TEXT,
            context TEXT,
            context_source TEXT NOT NULL DEFAULT 'unknown',
            card_type TEXT NOT NULL,
            lang TEXT NOT NULL DEFAULT 'en',
            stability REAL,
            difficulty REAL,
            reps INTEGER NOT NULL DEFAULT 0,
            lapses INTEGER NOT NULL DEFAULT 0,
            due_at INTEGER NOT NULL,
            last_reviewed_at INTEGER,
            created_at INTEGER NOT NULL,
            note TEXT,
            sense INTEGER NOT NULL DEFAULT 0,
            UNIQUE(headword, card_type, lang, sense)
        );"
    )
}

/// Words saved before listening cards existed get one, due now. Runs once per database.
fn add_listening_cards(conn: &Connection) -> Result<(), String> {
    let fail = |e: rusqlite::Error| format!("failed to add listening cards: {e}");
    let version =
        |conn: &Connection| conn.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0));
    if version(conn).map_err(fail)? >= 1 {
        return Ok(());
    }
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate).map_err(fail)?;
    if version(&tx).map_err(fail)? >= 1 {
        return Ok(());
    }
    let now = unix_now();
    tx.execute(
        "INSERT OR IGNORE INTO cards (
            headword, meaning, ipa, context, context_source, card_type, lang, due_at,
            created_at, note, sense
        )
        SELECT headword, meaning, ipa, context, context_source, 'listening', lang, ?1,
               ?1, note, sense
        FROM cards WHERE card_type = 'word_to_meaning' ORDER BY id",
        params![now],
    )
    .map_err(fail)?;
    tx.execute_batch("PRAGMA user_version = 1;").map_err(fail)?;
    tx.commit().map_err(fail)
}

/// SQLite cannot change a UNIQUE constraint, so the table is rebuilt. Card ids stay,
/// and so does the id counter: reviews and outputs may point at deleted cards.
fn add_sense_column(conn: &Connection) -> Result<(), String> {
    if has_column(conn, "cards", "sense")? {
        return Ok(());
    }
    let fail = |e: rusqlite::Error| format!("failed to migrate cards: {e}");
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate).map_err(fail)?;
    // Another process may have migrated while this one waited for the lock.
    if has_column(&tx, "cards", "sense")? {
        return Ok(());
    }
    let columns = "id, headword, meaning, ipa, context, context_source, card_type, lang, \
                   stability, difficulty, reps, lapses, due_at, last_reviewed_at, created_at, note";
    tx.execute_batch(&format!(
        "{}
        INSERT INTO cards_new ({columns}) SELECT {columns} FROM cards;
        INSERT INTO sqlite_sequence (name, seq)
            SELECT 'cards_new', 0
            WHERE NOT EXISTS (SELECT 1 FROM sqlite_sequence WHERE name = 'cards_new');
        UPDATE sqlite_sequence
            SET seq = MAX(seq, COALESCE((SELECT seq FROM sqlite_sequence WHERE name = 'cards'), 0))
            WHERE name = 'cards_new';
        DROP TABLE cards;
        ALTER TABLE cards_new RENAME TO cards;",
        cards_table("cards_new")
    ))
    .map_err(fail)?;
    tx.commit().map_err(fail)
}

pub fn default_data_dir() -> PathBuf {
    if let Ok(local_app_data) = std::env::var("LOCALAPPDATA")
        && !local_app_data.trim().is_empty()
    {
        return PathBuf::from(local_app_data).join("steep");
    }
    PathBuf::from(".steep")
}

pub fn default_db_path() -> PathBuf {
    default_data_dir().join("steep.db")
}

impl Store {
    pub fn open(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create db directory: {e}"))?;
        }
        let conn = Connection::open(path).map_err(|e| format!("failed to open db: {e}"))?;
        conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA busy_timeout = 3000;")
            .map_err(|e| format!("failed to configure sqlite pragmas: {e}"))?;
        Self::init(conn)
    }

    pub fn open_in_memory() -> Result<Self, String> {
        let conn = Connection::open_in_memory()
            .map_err(|e| format!("failed to open in-memory db: {e}"))?;
        Self::init(conn)
    }

    fn init(conn: Connection) -> Result<Self, String> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS lookups (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                query TEXT NOT NULL,
                context TEXT,
                lang TEXT NOT NULL,
                app_name TEXT,
                window_title TEXT,
                source_url TEXT,
                meaning TEXT NOT NULL,
                ipa TEXT,
                examples_json TEXT NOT NULL DEFAULT '[]',
                sentence_translation TEXT,
                created_at INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_lookups_created_id
                ON lookups (created_at DESC, id DESC);
            CREATE TABLE IF NOT EXISTS lookup_cache (
                cache_key TEXT PRIMARY KEY,
                response_json TEXT NOT NULL,
                created_at INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS reviews (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                card_id INTEGER NOT NULL,
                rating INTEGER NOT NULL,
                was_new INTEGER NOT NULL DEFAULT 0,
                scheduled_days REAL NOT NULL,
                reviewed_at INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_reviews_at ON reviews (reviewed_at DESC);
            CREATE TABLE IF NOT EXISTS outputs (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                kind TEXT NOT NULL,
                card_id INTEGER,
                target_word TEXT,
                lang TEXT NOT NULL,
                user_text TEXT NOT NULL,
                is_correct INTEGER NOT NULL,
                corrected_text TEXT NOT NULL,
                feedback TEXT NOT NULL,
                created_at INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_outputs_created ON outputs (created_at DESC, id DESC);",
        )
        .map_err(|e| format!("failed to initialize schema: {e}"))?;

        conn.execute_batch(&cards_table("cards"))
            .map_err(|e| format!("failed to initialize cards: {e}"))?;

        // Backward-compatible migrations for existing DBs.
        ensure_column(&conn, "cards", "note", "TEXT")?;
        ensure_column(
            &conn,
            "cards",
            "context_source",
            "TEXT NOT NULL DEFAULT 'unknown'",
        )?;
        add_sense_column(&conn)?;
        conn.execute_batch(
            "CREATE INDEX IF NOT EXISTS idx_cards_due ON cards (due_at ASC);
             CREATE INDEX IF NOT EXISTS idx_cards_word ON cards (LOWER(headword), LOWER(lang));",
        )
        .map_err(|e| format!("failed to index cards: {e}"))?;
        add_listening_cards(&conn)?;

        Ok(Self { conn })
    }

    pub fn record_lookup(&self, entry: &NewLookup) -> Result<i64, String> {
        let query = entry.query.trim();
        if query.is_empty() {
            return Err("query must not be empty".into());
        }
        let examples_json = serde_json::to_string(&entry.examples)
            .map_err(|e| format!("failed to serialize examples: {e}"))?;
        let now = unix_now();

        self.conn
            .execute(
                "INSERT INTO lookups (
                    query, context, lang, app_name, window_title, source_url,
                    meaning, ipa, examples_json, sentence_translation, created_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    query,
                    entry.context.as_deref(),
                    entry.lang.trim(),
                    entry.app_name.as_deref(),
                    entry.window_title.as_deref(),
                    entry.source_url.as_deref(),
                    entry.meaning.trim(),
                    entry.ipa.as_deref(),
                    examples_json,
                    entry.sentence_translation.as_deref(),
                    now,
                ],
            )
            .map_err(|e| format!("failed to insert lookup: {e}"))?;

        Ok(self.conn.last_insert_rowid())
    }

    pub fn recent_lookups(&self, limit: usize) -> Result<Vec<LookupEntry>, String> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, query, context, lang, app_name, window_title, source_url,
                        meaning, ipa, examples_json, sentence_translation, created_at
                 FROM lookups
                 ORDER BY id DESC
                 LIMIT ?1",
            )
            .map_err(|e| format!("failed to prepare query: {e}"))?;

        let rows = stmt
            .query_map(params![limit as i64], |row| {
                let examples_raw: String = row.get(9)?;
                let examples: Vec<String> = serde_json::from_str(&examples_raw).unwrap_or_default();
                Ok(LookupEntry {
                    id: row.get(0)?,
                    query: row.get(1)?,
                    context: row.get(2)?,
                    lang: row.get(3)?,
                    app_name: row.get(4)?,
                    window_title: row.get(5)?,
                    source_url: row.get(6)?,
                    meaning: row.get(7)?,
                    ipa: row.get(8)?,
                    examples,
                    sentence_translation: row.get(10)?,
                    created_at: row.get(11)?,
                })
            })
            .map_err(|e| format!("failed to query lookups: {e}"))?;

        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| format!("failed to read lookup row: {e}"))?);
        }
        Ok(out)
    }

    pub fn get_cached(&self, key: &str) -> Result<Option<String>, String> {
        self.conn
            .query_row(
                "SELECT response_json FROM lookup_cache WHERE cache_key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| format!("failed to read cache: {e}"))
    }

    pub fn put_cached(&self, key: &str, value: &str) -> Result<(), String> {
        let now = unix_now();
        self.conn
            .execute(
                "INSERT INTO lookup_cache (cache_key, response_json, created_at)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(cache_key) DO UPDATE SET
                    response_json = excluded.response_json,
                    created_at = excluded.created_at",
                params![key, value, now],
            )
            .map_err(|e| format!("failed to write cache: {e}"))?;
        Ok(())
    }

    /// Saves cards for a word from a subtitle or topic deck. A word already saved with
    /// another meaning is left alone and 0 is returned.
    pub fn save_cards_for_word(
        &self,
        headword: &str,
        meaning: &str,
        ipa: Option<&str>,
        context: Option<&str>,
        lang: &str,
        now: i64,
    ) -> Result<usize, String> {
        self.save_sense(headword, meaning, ipa, context, None, lang, now, false)
    }

    /// The popup's save: a meaning not saved yet gets its own cards.
    /// Keeps strict separation between real `source_context` and
    /// LLM-generated `ai_example`:
    /// Cloze takes the first of `source_context`, `ai_example` that contains `headword`,
    /// and is skipped if neither does. The other cards keep `source_context` when there is one.
    #[allow(clippy::too_many_arguments)]
    pub fn save_cards_for_word_with_sources(
        &self,
        headword: &str,
        meaning: &str,
        ipa: Option<&str>,
        source_context: Option<&str>,
        ai_example: Option<&str>,
        lang: &str,
        now: i64,
    ) -> Result<usize, String> {
        self.save_sense(
            headword,
            meaning,
            ipa,
            source_context,
            ai_example,
            lang,
            now,
            true,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn save_sense(
        &self,
        headword: &str,
        meaning: &str,
        ipa: Option<&str>,
        source_context: Option<&str>,
        ai_example: Option<&str>,
        lang: &str,
        now: i64,
        may_add: bool,
    ) -> Result<usize, String> {
        let hw = headword.trim();
        let m = meaning.trim();
        if hw.is_empty() || m.is_empty() {
            return Err("headword and meaning must not be empty".into());
        }
        let hw_lower = hw.to_lowercase();

        let src_clean = source_context.map(str::trim).filter(|s| !s.is_empty());
        let ai_clean = ai_example.map(str::trim).filter(|s| !s.is_empty());

        let has_hw = |s: &&str| s.to_lowercase().contains(&hw_lower);
        // The sentence with the headword blanked out. The user's own comes first.
        let cloze = src_clean
            .filter(has_hw)
            .map(|s| (s, ContextSource::Source))
            .or_else(|| {
                ai_clean
                    .filter(has_hw)
                    .map(|a| (a, ContextSource::AiExample))
            });
        // The other cards keep the user's sentence even if it only has an inflected form.
        let context = src_clean
            .map(|s| (s, ContextSource::Source))
            .or(cloze)
            .or_else(|| ai_clean.map(|a| (a, ContextSource::AiExample)));

        let mut specs = vec![(CardType::WordToMeaning, now, context)];
        if cloze.is_some() {
            specs.push((CardType::Cloze, now, cloze));
        }
        // Productive Meaning -> Word card is scheduled +1 day after receptive exposure.
        specs.push((CardType::MeaningToWord, now + 86_400, context));
        specs.push((CardType::Listening, now + 2 * 86_400, context));

        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)
            .map_err(|e| format!("failed to begin save: {e}"))?;
        let senses = self.senses(hw, Some(lang.trim()))?;
        let saved = senses.iter().find(|s| same_meaning(&s.meaning, m));
        let sense = match (saved, senses.last()) {
            (Some(s), _) => s.sense,
            (None, None) => 0,
            (None, Some(last)) if may_add => last.sense + 1,
            (None, Some(_)) => return Ok(0),
        };
        // The stored spelling, so "Run" joins "run".
        let hw = saved.or(senses.first()).map_or(hw, |s| &s.headword);

        let mut inserted = 0usize;
        for (ct, due_at, context) in specs {
            let chosen_ctx = context.map(|(text, _)| text);
            let ctx_src = context.map_or(ContextSource::Unknown, |(_, from)| from);
            let changed = self
                .conn
                .execute(
                    "INSERT INTO cards (
                        headword, meaning, ipa, context, context_source, card_type, lang, due_at,
                        created_at, sense
                    ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                    ON CONFLICT(headword, card_type, lang, sense) DO UPDATE SET
                        meaning = excluded.meaning,
                        ipa = COALESCE(excluded.ipa, cards.ipa),
                        context = CASE
                            WHEN excluded.context_source = 'source' THEN excluded.context
                            ELSE COALESCE(cards.context, excluded.context)
                        END,
                        context_source = CASE
                            WHEN excluded.context_source = 'source' THEN 'source'
                            WHEN cards.context IS NULL THEN excluded.context_source
                            ELSE cards.context_source
                        END",
                    params![
                        hw,
                        m,
                        ipa,
                        chosen_ctx,
                        ctx_src.as_str(),
                        ct.as_str(),
                        lang.trim(),
                        due_at,
                        now,
                        sense
                    ],
                )
                .map_err(|e| format!("failed to save card: {e}"))?;
            inserted += changed;
        }
        tx.commit()
            .map_err(|e| format!("failed to commit save: {e}"))?;
        Ok(inserted)
    }

    /// The word's meanings in the order `--words` numbers them.
    fn senses(&self, headword: &str, lang: Option<&str>) -> Result<Vec<Sense>, String> {
        let fail = |e: rusqlite::Error| format!("failed to read meanings: {e}");
        let mut stmt = self
            .conn
            .prepare_cached(
                "SELECT sense, lang, headword, meaning FROM cards
                 WHERE LOWER(headword) = LOWER(?1) AND (?2 IS NULL OR LOWER(lang) = LOWER(?2))
                 ORDER BY LOWER(lang), sense, card_type != 'word_to_meaning', id",
            )
            .map_err(fail)?;
        let rows = stmt
            .query_map(params![headword.trim(), lang], |r| {
                Ok(Sense {
                    sense: r.get(0)?,
                    lang: r.get(1)?,
                    headword: r.get(2)?,
                    meaning: r.get(3)?,
                })
            })
            .map_err(fail)?;
        let mut out = rows.collect::<Result<Vec<_>, _>>().map_err(fail)?;
        out.dedup_by(|next, first| next.sense == first.sense && next.lang == first.lang);
        Ok(out)
    }

    pub fn has_saved_sense(
        &self,
        headword: &str,
        meaning: &str,
        lang: &str,
    ) -> Result<bool, String> {
        let senses = self.senses(headword, Some(lang.trim()))?;
        Ok(senses.iter().any(|s| same_meaning(&s.meaning, meaning)))
    }

    /// The word's saved meanings other than the ones in `shown`.
    pub fn other_meanings(
        &self,
        headword: &str,
        shown: &[String],
        lang: &str,
    ) -> Result<Vec<String>, String> {
        let senses = self.senses(headword, Some(lang.trim()))?;
        Ok(senses
            .into_iter()
            .filter(|s| !shown.iter().any(|m| same_meaning(&s.meaning, m)))
            .map(|s| s.meaning)
            .collect())
    }

    /// Removes the cards of one meaning and keeps the word's other meanings.
    pub fn delete_sense(&self, headword: &str, meaning: &str, lang: &str) -> Result<usize, String> {
        let senses = self.senses(headword, Some(lang.trim()))?;
        let mut removed = 0;
        for s in senses.iter().filter(|s| same_meaning(&s.meaning, meaning)) {
            removed += self
                .conn
                .execute(
                    "DELETE FROM cards
                     WHERE LOWER(headword) = LOWER(?1) AND LOWER(lang) = LOWER(?2) AND sense = ?3",
                    params![headword.trim(), s.lang, s.sense],
                )
                .map_err(|e| format!("failed to delete cards: {e}"))?;
        }
        Ok(removed)
    }

    pub fn delete_cards_for_word(&self, headword: &str, lang: &str) -> Result<usize, String> {
        self.conn
            .execute(
                "DELETE FROM cards
                 WHERE LOWER(headword) = LOWER(?1) AND LOWER(lang) = LOWER(?2)",
                params![headword.trim(), lang.trim()],
            )
            .map_err(|e| format!("failed to delete cards: {e}"))
    }

    /// Returns today's due cards respecting daily caps (`max_new`, `max_review`) so missed
    /// days never create a backlog mountain. Uses local midnight as the day boundary.
    pub fn due_cards(
        &self,
        now: i64,
        max_new: usize,
        max_review: usize,
        session_limit: usize,
    ) -> Result<Vec<Card>, String> {
        self.due_cards_with_offset(
            now,
            local_utc_offset_secs(),
            max_new,
            max_review,
            session_limit,
        )
    }

    pub fn due_cards_with_offset(
        &self,
        now: i64,
        utc_offset_secs: i64,
        max_new: usize,
        max_review: usize,
        session_limit: usize,
    ) -> Result<Vec<Card>, String> {
        if session_limit == 0 {
            return Ok(Vec::new());
        }
        let day_start = local_day_start(now, utc_offset_secs);
        let (done_new, done_review) = self.reviews_done_since(day_start)?;
        let rem_new = max_new.saturating_sub(done_new);
        let rem_review = max_review.saturating_sub(done_review);

        let mut out = self.query_cards_where(
            "reps > 0 AND due_at <= ?1 ORDER BY due_at ASC LIMIT ?2",
            now,
            rem_review.min(session_limit),
        )?;

        let left = session_limit.saturating_sub(out.len());
        if left > 0 && rem_new > 0 {
            let new_cards = self.query_cards_where(
                "reps = 0 AND due_at <= ?1 ORDER BY created_at ASC, id ASC LIMIT ?2",
                now,
                rem_new.min(left),
            )?;
            out.extend(new_cards);
        }
        Ok(interleave_cards(out))
    }

    pub fn lookup_count_for_word(&self, query: &str) -> Result<usize, String> {
        let q = query.trim();
        if q.is_empty() {
            return Ok(0);
        }
        let count: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM lookups WHERE LOWER(query) = LOWER(?1)",
                params![q],
                |r| r.get(0),
            )
            .map_err(|e| format!("failed to count lookups: {e}"))?;
        Ok(count as usize)
    }

    /// Returns distinct real-world context sentences recorded for `headword` (newest first)
    /// to support contextual diversity when rotating Cloze review cards.
    pub fn contexts_for_word(&self, headword: &str, limit: usize) -> Result<Vec<String>, String> {
        // Lookups are not tied to a meaning, so with two meanings the sentence may be the wrong one.
        if limit == 0 || self.senses(headword, None)?.len() > 1 {
            return Ok(Vec::new());
        }
        let mut stmt = self
            .conn
            .prepare(
                "SELECT DISTINCT context FROM lookups
                 WHERE LOWER(query) = LOWER(?1)
                   AND context IS NOT NULL
                   AND TRIM(context) != ''
                 ORDER BY id DESC
                 LIMIT ?2",
            )
            .map_err(|e| format!("failed to prepare contexts query: {e}"))?;
        let rows = stmt
            .query_map(params![headword.trim(), limit as i64], |r| {
                r.get::<_, String>(0)
            })
            .map_err(|e| format!("failed to query contexts: {e}"))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| format!("failed to read context: {e}"))?);
        }
        Ok(out)
    }

    /// Competence metrics (SDT) replacing streaks:
    /// - `steeped_words`: distinct words with long-term FSRS stability >= 30 days
    /// - `active_outputs`: passing sentence/journal/speaking outputs recorded
    pub fn competence_stats(&self) -> Result<CompetenceStats, String> {
        let steeped: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(DISTINCT LOWER(headword)) FROM cards WHERE stability >= 30.0",
                [],
                |r| r.get(0),
            )
            .map_err(|e| format!("failed to count steeped words: {e}"))?;
        let outputs: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM outputs WHERE is_correct = 1",
                [],
                |r| r.get(0),
            )
            .map_err(|e| format!("failed to count active outputs: {e}"))?;
        Ok(CompetenceStats {
            steeped_words: steeped as usize,
            active_outputs: outputs as usize,
        })
    }

    /// Returns familiar context sentences from reviewed cards (`reps >= 1`)
    /// for Paul Nation's 4th strand (Fluency Development — practicing known material smoothly).
    pub fn fluency_sentences(&self, limit: usize) -> Result<Vec<(String, String)>, String> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let mut stmt = self
            .conn
            .prepare(
                "SELECT headword, context FROM cards
                 WHERE reps >= 1
                   AND context IS NOT NULL
                   AND TRIM(context) != ''
                 GROUP BY LOWER(context)
                 ORDER BY stability DESC, reps DESC
                 LIMIT ?1",
            )
            .map_err(|e| format!("failed to prepare fluency query: {e}"))?;
        let rows = stmt
            .query_map(params![limit as i64], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(|e| format!("failed to query fluency sentences: {e}"))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| format!("failed to read fluency row: {e}"))?);
        }
        Ok(out)
    }

    /// Lists distinct saved words (grouped by headword + lang) with optional language
    /// and substring search filters.
    pub fn list_words(
        &self,
        lang: Option<&str>,
        search: Option<&str>,
        limit: usize,
    ) -> Result<Vec<WordSummary>, String> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let lang_filter = lang
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty());
        let needle = search
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty());
        // With a search the limit counts matches, so SQLite must not cut the rows first.
        let row_limit = if needle.is_some() { -1 } else { limit as i64 };

        let mut stmt = self
            .conn
            .prepare(
                "SELECT headword,
                        lang,
                        '' AS meaning,
                        MAX(ipa) AS ipa,
                        MAX(context) AS context,
                        MAX(note) AS note,
                        COUNT(*) AS card_count,
                        MAX(reps) AS reps,
                        COALESCE(MAX(stability), 0.0) AS stability,
                        MIN(due_at) AS due_at
                 FROM cards
                 WHERE ?1 IS NULL OR LOWER(lang) = ?1
                 GROUP BY LOWER(headword), LOWER(lang)
                 ORDER BY MAX(created_at) DESC, headword ASC
                 LIMIT ?2",
            )
            .map_err(|e| format!("failed to prepare wordbook query: {e}"))?;

        let rows = stmt
            .query_map(params![lang_filter, row_limit], |r| {
                let card_count: i64 = r.get(6)?;
                let stability: f64 = r.get(8)?;
                Ok(WordSummary {
                    headword: r.get(0)?,
                    lang: r.get(1)?,
                    meaning: r.get(2)?,
                    meanings: Vec::new(),
                    ipa: r.get(3)?,
                    context: r.get(4)?,
                    note: r.get(5)?,
                    card_count: card_count as usize,
                    reps: r.get(7)?,
                    stability: stability as f32,
                    due_at: r.get(9)?,
                })
            })
            .map_err(|e| format!("failed to query wordbook: {e}"))?;

        let mut out = Vec::new();
        for row in rows {
            let mut word = row.map_err(|e| format!("failed to decode word summary: {e}"))?;
            let senses = self.senses(&word.headword, Some(&word.lang))?;
            word.meaning = match senses.as_slice() {
                [only] => only.meaning.clone(),
                many => numbered(many),
            };
            word.meanings = senses.into_iter().map(|s| s.meaning).collect();
            if needle.as_deref().is_none_or(|n| matches_search(&word, n)) {
                out.push(word);
                if out.len() == limit {
                    break;
                }
            }
        }
        Ok(out)
    }

    pub fn has_card(&self, card_id: i64) -> Result<bool, String> {
        self.conn
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM cards WHERE id = ?1)",
                [card_id],
                |r| r.get(0),
            )
            .map_err(|e| format!("failed to look for card {card_id}: {e}"))
    }

    /// A number that changes when another connection has written to the database.
    pub fn data_version(&self) -> Result<i64, String> {
        self.conn
            .query_row("PRAGMA data_version", [], |r| r.get(0))
            .map_err(|e| format!("failed to read the data version: {e}"))
    }

    /// The word's meanings in the order of `--words`, each with the sentence of its first card.
    pub fn word_senses(&self, headword: &str, lang: &str) -> Result<Vec<SenseDetail>, String> {
        let fail = |e: rusqlite::Error| format!("failed to read meanings: {e}");
        let mut stmt = self
            .conn
            .prepare_cached(
                "SELECT sense, meaning, context, context_source FROM cards
                 WHERE LOWER(headword) = LOWER(?1) AND LOWER(lang) = LOWER(?2)
                 ORDER BY sense, card_type != 'word_to_meaning', id",
            )
            .map_err(fail)?;
        let mut rows = stmt
            .query(params![headword.trim(), lang.trim()])
            .map_err(fail)?;
        let mut out: Vec<SenseDetail> = Vec::new();
        let mut last = None;
        while let Some(row) = rows.next().map_err(fail)? {
            let sense: i64 = row.get(0).map_err(fail)?;
            if last != Some(sense) {
                last = Some(sense);
                out.push(SenseDetail {
                    sense,
                    meaning: row.get(1).map_err(fail)?,
                    sentence: None,
                    source: ContextSource::Unknown,
                    cards: 0,
                });
            }
            let Some(detail) = out.last_mut() else {
                continue;
            };
            detail.cards += 1;
            let sentence: Option<String> = row.get(2).map_err(fail)?;
            if detail.sentence.is_none()
                && let Some(sentence) = sentence.filter(|s| !s.trim().is_empty())
            {
                let source: String = row.get(3).map_err(fail)?;
                detail.sentence = Some(sentence);
                detail.source = ContextSource::parse(&source);
            }
        }
        Ok(out)
    }

    /// The wordbook's save: the changed meanings and the note in one transaction. `note` is
    /// the note as read, then what it becomes.
    pub fn save_word_edits(
        &self,
        headword: &str,
        lang: &str,
        meanings: &[MeaningEdit],
        note: Option<(&str, &str)>,
    ) -> Result<(), EditError> {
        let fail = |e: rusqlite::Error| EditError::Db(format!("failed to save the word: {e}"));
        let tx =
            Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate).map_err(fail)?;
        let saved = self.senses(headword, Some(lang)).map_err(EditError::Db)?;
        if saved.is_empty() {
            return Err(EditError::Changed);
        }
        let mut after: Vec<(i64, &str)> = saved
            .iter()
            .map(|s| (s.sense, s.meaning.as_str()))
            .collect();
        for edit in meanings {
            let to = edit.to.trim();
            if to.is_empty() {
                return Err(EditError::Empty);
            }
            let sense = after
                .iter_mut()
                .find(|(sense, meaning)| *sense == edit.sense && *meaning == edit.from)
                .ok_or(EditError::Changed)?;
            sense.1 = to;
        }
        for edit in meanings {
            let to = edit.to.trim();
            if after
                .iter()
                .any(|&(sense, meaning)| sense != edit.sense && same_meaning(meaning, to))
            {
                return Err(EditError::Duplicate(to.to_string()));
            }
            tx.execute(
                "UPDATE cards SET meaning = ?1
                 WHERE LOWER(headword) = LOWER(?2) AND LOWER(lang) = LOWER(?3) AND sense = ?4",
                params![to, headword.trim(), lang, edit.sense],
            )
            .map_err(fail)?;
        }
        if let Some((from, note)) = note {
            // As `list_words` reads it.
            let saved: String = tx
                .query_row(
                    "SELECT COALESCE(MAX(note), '') FROM cards
                     WHERE LOWER(headword) = LOWER(?1) AND LOWER(lang) = LOWER(?2)",
                    params![headword.trim(), lang],
                    |r| r.get(0),
                )
                .map_err(fail)?;
            if saved != from {
                return Err(EditError::Changed);
            }
            tx.execute(
                "UPDATE cards SET note = ?1
                 WHERE LOWER(headword) = LOWER(?2) AND LOWER(lang) = LOWER(?3)",
                params![note.trim(), headword.trim(), lang],
            )
            .map_err(fail)?;
        }
        tx.commit().map_err(fail)
    }

    /// `note` goes on the whole word. `meaning` needs `sense`, the number shown by
    /// `--words`, when the word has more than one.
    pub fn update_word(
        &self,
        headword: &str,
        lang: Option<&str>,
        meaning: Option<&str>,
        note: Option<&str>,
        sense: Option<usize>,
    ) -> Result<usize, String> {
        let hw = headword.trim();
        if hw.is_empty() {
            return Err("headword must not be empty".into());
        }
        if meaning.is_none() && note.is_none() {
            return Err("provide at least --meaning or --note".into());
        }
        if meaning.is_some_and(|m| m.trim().is_empty()) {
            return Err("meaning must not be empty".into());
        }
        let lang_filter = lang
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty());
        let fail = |e: rusqlite::Error| format!("failed to update word: {e}");
        let tx =
            Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate).map_err(fail)?;
        let mut updated = 0;
        if let Some(meaning) = meaning.map(str::trim) {
            let senses = self.senses(hw, lang_filter.as_deref())?;
            if senses.is_empty() {
                return Ok(0);
            }
            let target = match sense {
                None if senses.len() == 1 => &senses[0],
                None => {
                    return Err(format!(
                        "'{hw}' has several meanings, add --sense N: {}",
                        numbered(&senses)
                    ));
                }
                Some(n) => n
                    .checked_sub(1)
                    .and_then(|i| senses.get(i))
                    .ok_or_else(|| format!("'{hw}' has no sense {n}: {}", numbered(&senses)))?,
            };
            if senses.iter().any(|s| {
                s.lang == target.lang
                    && s.sense != target.sense
                    && same_meaning(&s.meaning, meaning)
            }) {
                return Err(format!("'{hw}' already has the meaning '{meaning}'"));
            }
            updated = tx
                .execute(
                    "UPDATE cards SET meaning = ?1
                     WHERE LOWER(headword) = LOWER(?2) AND lang = ?3 AND sense = ?4",
                    params![meaning, hw, target.lang, target.sense],
                )
                .map_err(fail)?;
        }
        if let Some(note) = note.map(str::trim) {
            updated = tx
                .execute(
                    "UPDATE cards SET note = ?1
                     WHERE LOWER(headword) = LOWER(?2) AND (?3 IS NULL OR LOWER(lang) = ?3)",
                    params![note, hw, lang_filter],
                )
                .map_err(fail)?;
        }
        tx.commit().map_err(fail)?;
        Ok(updated)
    }

    /// Merges an inflected form `alias` (e.g. "running") into `canonical` (e.g. "run"):
    /// preserves `alias` in `canonical`'s note and removes duplicate alias cards atomically.
    pub fn merge_word_forms(
        &mut self,
        canonical: &str,
        alias: &str,
        lang: &str,
    ) -> Result<usize, String> {
        let canon = canonical.trim();
        let al = alias.trim();
        if canon.is_empty() || al.is_empty() {
            return Err("canonical and alias must not be empty".into());
        }
        if canon.eq_ignore_ascii_case(al) {
            return Err("canonical and alias must differ".into());
        }

        let tx = self
            .conn
            .transaction()
            .map_err(|e| format!("failed to start merge transaction: {e}"))?;

        let existing_canon: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM cards WHERE LOWER(headword) = LOWER(?1) AND LOWER(lang) = LOWER(?2)",
                params![canon, lang],
                |r| r.get(0),
            )
            .map_err(|e| format!("failed to check canonical word: {e}"))?;
        if existing_canon == 0 {
            return Err(format!("canonical word '{canon}' not found in wordbook"));
        }

        let existing_note: Option<String> = tx
            .query_row(
                "SELECT MAX(note) FROM cards WHERE LOWER(headword) = LOWER(?1) AND LOWER(lang) = LOWER(?2)",
                params![canon, lang],
                |r| r.get(0),
            )
            .map_err(|e| format!("failed to read canonical note: {e}"))?;

        let merged_note = match existing_note {
            Some(n) if !n.trim().is_empty() => {
                if n.to_lowercase().contains(&al.to_lowercase()) {
                    n
                } else {
                    format!("{}; forms: {}", n.trim(), al)
                }
            }
            _ => format!("forms: {al}"),
        };

        tx.execute(
            "UPDATE cards SET note = ?1 WHERE LOWER(headword) = LOWER(?2) AND LOWER(lang) = LOWER(?3)",
            params![merged_note, canon, lang],
        )
        .map_err(|e| format!("failed to update canonical note: {e}"))?;

        let removed = tx
            .execute(
                "DELETE FROM cards WHERE LOWER(headword) = LOWER(?1) AND LOWER(lang) = LOWER(?2)",
                params![al, lang],
            )
            .map_err(|e| format!("failed to remove merged alias cards: {e}"))?;

        tx.commit()
            .map_err(|e| format!("failed to commit word merge: {e}"))?;
        Ok(removed)
    }

    pub fn due_counts(
        &self,
        now: i64,
        max_new: usize,
        max_review: usize,
    ) -> Result<DueSummary, String> {
        self.due_counts_with_offset(now, local_utc_offset_secs(), max_new, max_review)
    }

    pub fn due_counts_with_offset(
        &self,
        now: i64,
        utc_offset_secs: i64,
        max_new: usize,
        max_review: usize,
    ) -> Result<DueSummary, String> {
        let day_start = local_day_start(now, utc_offset_secs);
        let (done_new, done_review) = self.reviews_done_since(day_start)?;
        let rem_new = max_new.saturating_sub(done_new);
        let rem_review = max_review.saturating_sub(done_review);

        let avail_review: usize =
            self.conn
                .query_row(
                    "SELECT COUNT(*) FROM cards WHERE reps > 0 AND due_at <= ?1",
                    params![now],
                    |r| r.get::<_, i64>(0),
                )
                .map_err(|e| format!("failed to count due reviews: {e}"))? as usize;

        let avail_new: usize =
            self.conn
                .query_row(
                    "SELECT COUNT(*) FROM cards WHERE reps = 0 AND due_at <= ?1",
                    params![now],
                    |r| r.get::<_, i64>(0),
                )
                .map_err(|e| format!("failed to count due new cards: {e}"))? as usize;

        let due_new = avail_new.min(rem_new);
        let due_review = avail_review.min(rem_review);
        Ok(DueSummary {
            due_new,
            due_review,
            total_due: due_new + due_review,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_review(
        &mut self,
        card_id: i64,
        was_new: bool,
        rating: u8,
        stability: f32,
        difficulty: f32,
        scheduled_days: f32,
        next_due_at: i64,
        is_lapse: bool,
        now: i64,
    ) -> Result<(), String> {
        let tx = self
            .conn
            .transaction()
            .map_err(|e| format!("failed to begin review transaction: {e}"))?;

        let updated = tx
            .execute(
                "UPDATE cards
                 SET stability = ?1,
                     difficulty = ?2,
                     reps = reps + 1,
                     lapses = lapses + ?3,
                     due_at = ?4,
                     last_reviewed_at = ?5
                 WHERE id = ?6",
                params![
                    stability as f64,
                    difficulty as f64,
                    if is_lapse { 1i64 } else { 0i64 },
                    next_due_at,
                    now,
                    card_id,
                ],
            )
            .map_err(|e| format!("failed to update card: {e}"))?;

        if updated == 0 {
            return Err(format!("card {card_id} not found"));
        }

        tx.execute(
            "INSERT INTO reviews (card_id, rating, was_new, scheduled_days, reviewed_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                card_id,
                rating as i64,
                if was_new { 1i64 } else { 0i64 },
                scheduled_days as f64,
                now,
            ],
        )
        .map_err(|e| format!("failed to log review: {e}"))?;

        tx.commit()
            .map_err(|e| format!("failed to commit review: {e}"))
    }

    pub fn record_output(&self, entry: &NewOutput) -> Result<i64, String> {
        let user_text = entry.user_text.trim();
        if user_text.is_empty() {
            return Err("user_text must not be empty".into());
        }
        let now = unix_now();
        self.conn
            .execute(
                "INSERT INTO outputs (
                    kind, card_id, target_word, lang, user_text,
                    is_correct, corrected_text, feedback, created_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    entry.kind.as_str(),
                    entry.card_id,
                    entry.target_word.as_deref(),
                    entry.lang.trim(),
                    user_text,
                    if entry.is_correct { 1i64 } else { 0i64 },
                    entry.corrected_text.trim(),
                    entry.feedback.trim(),
                    now,
                ],
            )
            .map_err(|e| format!("failed to insert output: {e}"))?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn recent_outputs(&self, limit: usize) -> Result<Vec<OutputEntry>, String> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, kind, card_id, target_word, lang, user_text,
                        is_correct, corrected_text, feedback, created_at
                 FROM outputs
                 ORDER BY id DESC
                 LIMIT ?1",
            )
            .map_err(|e| format!("failed to prepare outputs query: {e}"))?;

        let rows = stmt
            .query_map(params![limit as i64], |row| {
                let kind_raw: String = row.get(1)?;
                let ok_int: i64 = row.get(6)?;
                Ok(OutputEntry {
                    id: row.get(0)?,
                    kind: OutputKind::parse(&kind_raw),
                    card_id: row.get(2)?,
                    target_word: row.get(3)?,
                    lang: row.get(4)?,
                    user_text: row.get(5)?,
                    is_correct: ok_int != 0,
                    corrected_text: row.get(7)?,
                    feedback: row.get(8)?,
                    created_at: row.get(9)?,
                })
            })
            .map_err(|e| format!("failed to query outputs: {e}"))?;

        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| format!("failed to decode output: {e}"))?);
        }
        Ok(out)
    }

    /// Returns cards reviewed at least `min_reps` times that have not yet passed a sentence output.
    pub fn output_ready_cards(&self, min_reps: i64, limit: usize) -> Result<Vec<Card>, String> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let mut stmt = self
            .conn
            .prepare(
                "SELECT c.id, c.headword, c.meaning, c.ipa, c.context, c.context_source, c.card_type, c.lang,
                        c.stability, c.difficulty, c.reps, c.lapses, c.due_at,
                        c.last_reviewed_at, c.created_at
                 FROM cards c
                 WHERE c.reps >= ?1
                   AND c.card_type = 'word_to_meaning'
                   AND NOT EXISTS (
                       SELECT 1 FROM outputs o
                       WHERE o.card_id = c.id AND o.kind = 'sentence' AND o.is_correct = 1
                   )
                 ORDER BY c.reps DESC, c.last_reviewed_at ASC
                 LIMIT ?2",
            )
            .map_err(|e| format!("failed to prepare output-ready query: {e}"))?;

        let rows = stmt
            .query_map(params![min_reps, limit as i64], decode_card_row)
            .map_err(|e| format!("failed to query output-ready cards: {e}"))?;

        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| format!("failed to decode card: {e}"))?);
        }
        Ok(out)
    }

    fn reviews_done_since(&self, since: i64) -> Result<(usize, usize), String> {
        let done_new: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM reviews WHERE reviewed_at >= ?1 AND was_new = 1",
                params![since],
                |r| r.get(0),
            )
            .map_err(|e| format!("failed to count daily new reviews: {e}"))?;
        let done_review: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM reviews WHERE reviewed_at >= ?1 AND was_new = 0",
                params![since],
                |r| r.get(0),
            )
            .map_err(|e| format!("failed to count daily reviews: {e}"))?;
        Ok((done_new as usize, done_review as usize))
    }

    fn query_cards_where(&self, clause: &str, now: i64, limit: usize) -> Result<Vec<Card>, String> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let sql = format!(
            "SELECT id, headword, meaning, ipa, context, context_source, card_type, lang,
                    stability, difficulty, reps, lapses, due_at, last_reviewed_at, created_at
             FROM cards WHERE {clause}"
        );
        let mut stmt = self
            .conn
            .prepare(&sql)
            .map_err(|e| format!("failed to prepare card query: {e}"))?;
        let rows = stmt
            .query_map(params![now, limit as i64], decode_card_row)
            .map_err(|e| format!("failed to query cards: {e}"))?;

        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| format!("failed to decode card: {e}"))?);
        }
        Ok(out)
    }
}

/// "1. chạy; 2. điều hành"
fn numbered(senses: &[Sense]) -> String {
    let items: Vec<String> = senses
        .iter()
        .enumerate()
        .map(|(i, s)| format!("{}. {}", i + 1, s.meaning))
        .collect();
    items.join("; ")
}

fn decode_card_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Card> {
    let cs_raw: String = row.get(5)?;
    let ct_raw: String = row.get(6)?;
    let stab: Option<f64> = row.get(8)?;
    let diff: Option<f64> = row.get(9)?;
    Ok(Card {
        id: row.get(0)?,
        headword: row.get(1)?,
        meaning: row.get(2)?,
        ipa: row.get(3)?,
        context: row.get(4)?,
        context_source: ContextSource::parse(&cs_raw),
        card_type: CardType::parse(&ct_raw),
        lang: row.get(7)?,
        stability: stab.map(|v| v as f32),
        difficulty: diff.map(|v| v as f32),
        reps: row.get(10)?,
        lapses: row.get(11)?,
        due_at: row.get(12)?,
        last_reviewed_at: row.get(13)?,
        created_at: row.get(14)?,
    })
}

fn has_column(conn: &Connection, table: &str, col: &str) -> Result<bool, String> {
    let pragma = format!("PRAGMA table_info({table})");
    let mut stmt = conn
        .prepare(&pragma)
        .map_err(|e| format!("failed to inspect {table} schema: {e}"))?;
    let cols = stmt
        .query_map([], |r| r.get::<_, String>(1))
        .map_err(|e| format!("failed to read {table} columns: {e}"))?;
    for existing in cols {
        if existing.map_err(|e| format!("column read error: {e}"))? == col {
            return Ok(true);
        }
    }
    Ok(false)
}

fn ensure_column(conn: &Connection, table: &str, col: &str, col_type: &str) -> Result<(), String> {
    if has_column(conn, table, col)? {
        return Ok(());
    }
    let alter = format!("ALTER TABLE {table} ADD COLUMN {col} {col_type}");
    conn.execute(&alter, [])
        .map_err(|e| format!("failed to add {table}.{col}: {e}"))?;
    Ok(())
}

pub fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Returns the local timezone's current offset from UTC in seconds (e.g. +25200 for UTC+7).
pub fn local_utc_offset_secs() -> i64 {
    let mut tzi = TIME_ZONE_INFORMATION::default();
    let kind = unsafe { GetTimeZoneInformation(&mut tzi) };
    // TIME_ZONE_ID_STANDARD = 1, TIME_ZONE_ID_DAYLIGHT = 2.
    let bias_mins = match kind {
        1 => tzi.Bias + tzi.StandardBias,
        2 => tzi.Bias + tzi.DaylightBias,
        _ => tzi.Bias,
    };
    -(bias_mins as i64) * 60
}

/// Computes the Unix timestamp of local midnight for `now` given `utc_offset_secs`.
pub fn local_day_start(now: i64, utc_offset_secs: i64) -> i64 {
    let local = now + utc_offset_secs;
    let local_midnight = local - local.rem_euclid(86_400);
    local_midnight - utc_offset_secs
}

/// Computes the local day index (days since epoch in local time) for `now`.
pub fn local_day_number(now: i64, utc_offset_secs: i64) -> i64 {
    (now + utc_offset_secs).div_euclid(86_400)
}

/// Reorders cards to reduce semantic interference: avoids placing two cards for
/// the same headword (e.g. WordToMeaning + Cloze) back-to-back in one session.
pub fn interleave_cards(mut cards: Vec<Card>) -> Vec<Card> {
    if cards.len() <= 2 {
        return cards;
    }
    let mut result: Vec<Card> = Vec::with_capacity(cards.len());
    while !cards.is_empty() {
        let last_hw = result.last().map(|c| c.headword.to_lowercase());
        let pick_idx = match last_hw {
            Some(ref prev) => cards
                .iter()
                .position(|c| c.headword.to_lowercase() != *prev)
                .unwrap_or(0),
            None => 0,
        };
        result.push(cards.remove(pick_idx));
    }
    result
}

/// Picks a context sentence for Cloze rotation using `reps`, combining the card's
/// saved context with any additional real-world lookup contexts.
pub fn pick_rotating_context(card: &Card, extra_contexts: &[String]) -> Option<String> {
    let mut pool: Vec<String> = Vec::new();
    if let Some(c) = &card.context
        && !c.trim().is_empty()
    {
        pool.push(c.clone());
    }
    for ctx in extra_contexts {
        if !ctx.trim().is_empty() && !pool.iter().any(|existing| existing == ctx) {
            pool.push(ctx.clone());
        }
    }
    if pool.is_empty() {
        return None;
    }
    let idx = (card.reps.max(0) as usize) % pool.len();
    Some(pool[idx].clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_word_card_shows_its_sentence_up_front() {
        let store = Store::open_in_memory().unwrap();
        store
            .save_cards_for_word("run", "chạy", None, Some("I run a shop."), "en", 1)
            .unwrap();
        let mut card = store.due_cards(1_000_000, 10, 10, 10).unwrap().remove(0);
        for (card_type, front) in [
            (CardType::WordToMeaning, Some("I run a shop.")),
            (CardType::MeaningToWord, None),
            (CardType::Cloze, None),
        ] {
            card.card_type = card_type;
            assert_eq!(card.front_sentence(), front, "{card_type:?}");
        }
        card.card_type = CardType::WordToMeaning;
        card.context = Some("  ".into());
        assert_eq!(card.front_sentence(), None);
    }

    #[test]
    fn a_meaning_that_differs_only_in_end_punctuation_is_the_same_sense() {
        let store = Store::open_in_memory().unwrap();
        for meaning in ["Dốc.; Quá quắt.", "Dốc; Quá quắt"] {
            store
                .save_cards_for_word_with_sources("steep", meaning, None, None, None, "en", 1)
                .unwrap();
        }
        assert_eq!(store.senses("steep", Some("en")).unwrap().len(), 1);
    }

    #[test]
    fn records_and_lists_recent_lookups_newest_first() {
        let store = Store::open_in_memory().expect("open in-memory store");

        let id1 = store
            .record_lookup(&NewLookup {
                query: "ubiquitous".into(),
                context: Some("Smartphones are ubiquitous today.".into()),
                lang: "en".into(),
                app_name: Some("chrome.exe".into()),
                window_title: Some("Article - Chrome".into()),
                source_url: None,
                meaning: "có mặt ở khắp nơi".into(),
                ipa: Some("/juːˈbɪk.wɪ.təs/".into()),
                examples: vec!["Coffee shops are ubiquitous here.".into()],
                sentence_translation: Some(
                    "Điện thoại thông minh có mặt ở khắp nơi ngày nay.".into(),
                ),
            })
            .expect("insert first");

        let id2 = store
            .record_lookup(&NewLookup {
                query: "pragmatic".into(),
                context: None,
                lang: "en".into(),
                app_name: Some("neutrino.exe".into()),
                window_title: Some("paper.pdf".into()),
                source_url: None,
                meaning: "thực dụng, thực tế".into(),
                ipa: Some("/præɡˈmæt.ɪk/".into()),
                examples: vec![],
                sentence_translation: None,
            })
            .expect("insert second");

        assert!(id2 > id1);

        let rows = store.recent_lookups(10).expect("list recent");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].query, "pragmatic");
        assert_eq!(rows[1].query, "ubiquitous");
        assert_eq!(rows[1].examples, vec!["Coffee shops are ubiquitous here."]);
        assert_eq!(rows[1].app_name.as_deref(), Some("chrome.exe"));
    }

    #[test]
    fn rejects_empty_query() {
        let store = Store::open_in_memory().expect("open in-memory store");
        let err = store.record_lookup(&NewLookup {
            query: "   ".into(),
            context: None,
            lang: "en".into(),
            app_name: None,
            window_title: None,
            source_url: None,
            meaning: "x".into(),
            ipa: None,
            examples: vec![],
            sentence_translation: None,
        });
        assert!(err.is_err());
    }

    #[test]
    fn caches_and_overwrites_lookup_json() {
        let store = Store::open_in_memory().expect("open in-memory store");
        assert_eq!(store.get_cached("k1").unwrap(), None);

        store.put_cached("k1", r#"{"meaning":"a"}"#).unwrap();
        assert_eq!(
            store.get_cached("k1").unwrap().as_deref(),
            Some(r#"{"meaning":"a"}"#)
        );

        store.put_cached("k1", r#"{"meaning":"b"}"#).unwrap();
        assert_eq!(
            store.get_cached("k1").unwrap().as_deref(),
            Some(r#"{"meaning":"b"}"#)
        );
    }

    #[test]
    fn saves_word_and_cloze_cards_and_respects_daily_cap() {
        let mut store = Store::open_in_memory().unwrap();
        let now = 1_700_000_000;

        // With matching context -> creates 2 cards (WordToMeaning + Cloze)
        store
            .save_cards_for_word(
                "ubiquitous",
                "có mặt ở khắp nơi",
                Some("/juːˈbɪk.wɪ.təs/"),
                Some("Smartphones are ubiquitous today."),
                "en",
                now,
            )
            .unwrap();

        // Without context -> creates 1 card
        store
            .save_cards_for_word("pragmatic", "thực tế", None, None, "en", now)
            .unwrap();

        // Daily cap of 2 new cards -> only 2 returned even though 3 exist
        let due = store.due_cards(now, 2, 60, 10).unwrap();
        assert_eq!(due.len(), 2);

        // Review 1 new card -> remaining daily new cap drops to 1
        store
            .record_review(
                due[0].id,
                true,
                3,
                2.5,
                5.0,
                3.0,
                now + 3 * 86_400,
                false,
                now,
            )
            .unwrap();

        let counts = store.due_counts(now, 2, 60).unwrap();
        assert_eq!(counts.due_new, 1);
        assert_eq!(counts.total_due, 1);
    }

    #[test]
    fn promotes_reviewed_cards_to_output_ready_and_graduates_after_pass() {
        let mut store = Store::open_in_memory().unwrap();
        let now = 1_700_000_000;

        store
            .save_cards_for_word("steep", "ngâm cho ngấm", None, None, "en", now)
            .unwrap();
        let card = store.due_cards(now, 10, 60, 10).unwrap().remove(0);

        // 0 reps -> not ready yet
        assert!(store.output_ready_cards(2, 5).unwrap().is_empty());

        // 2 reviews -> becomes output-ready
        store
            .record_review(card.id, true, 3, 2.0, 5.0, 2.0, now + 100, false, now)
            .unwrap();
        store
            .record_review(
                card.id,
                false,
                3,
                5.0,
                5.0,
                5.0,
                now + 200,
                false,
                now + 100,
            )
            .unwrap();

        let ready = store.output_ready_cards(2, 5).unwrap();
        assert_eq!(ready.len(), 1);
        assert_eq!(ready[0].headword, "steep");

        // Record a passing sentence output -> graduated from output_ready
        store
            .record_output(&NewOutput {
                kind: OutputKind::Sentence,
                card_id: Some(card.id),
                target_word: Some("steep".into()),
                lang: "en".into(),
                user_text: "Let the tea steep for three minutes.".into(),
                is_correct: true,
                corrected_text: "Let the tea steep for three minutes.".into(),
                feedback: "Tự nhiên và đúng nghĩa.".into(),
            })
            .unwrap();

        assert!(store.output_ready_cards(2, 5).unwrap().is_empty());
        assert_eq!(store.recent_outputs(5).unwrap().len(), 1);
    }

    #[test]
    fn interleaves_sibling_cards_and_rotates_contexts_and_tracks_competence() {
        let mut store = Store::open_in_memory().unwrap();
        let now = 1_700_000_000;

        // Two words with contexts -> 4 cards total (2 pairs of WordToMeaning + Cloze)
        store
            .save_cards_for_word(
                "steep",
                "ngấm dần",
                None,
                Some("Let ideas steep naturally."),
                "en",
                now,
            )
            .unwrap();
        store
            .save_cards_for_word(
                "pragmatic",
                "thực tế",
                None,
                Some("Take a pragmatic approach."),
                "en",
                now,
            )
            .unwrap();

        let due = store.due_cards(now, 10, 60, 10).unwrap();
        assert_eq!(due.len(), 4);
        // No two adjacent cards should share the same headword.
        for pair in due.windows(2) {
            assert_ne!(pair[0].headword, pair[1].headword);
        }

        // Extra lookup contexts rotate across reps
        let extras = vec!["Steep the green tea for 3 minutes.".to_string()];
        let mut c = due[0].clone();
        c.reps = 0;
        let first_ctx = pick_rotating_context(&c, &extras);
        c.reps = 1;
        let second_ctx = pick_rotating_context(&c, &extras);
        assert_ne!(first_ctx, second_ctx);

        // Competence stats track stability >= 30d
        store
            .record_review(
                due[0].id,
                true,
                4,
                35.0,
                4.0,
                35.0,
                now + 35 * 86_400,
                false,
                now,
            )
            .unwrap();
        let stats = store.competence_stats().unwrap();
        assert_eq!(stats.steeped_words, 1);
        assert_eq!(stats.active_outputs, 0);
    }

    #[test]
    fn lists_edits_and_merges_wordbook_entries() {
        let mut store = Store::open_in_memory().unwrap();
        let now = 1_700_000_000;

        store
            .save_cards_for_word("run", "chạy", None, None, "en", now)
            .unwrap();
        store
            .save_cards_for_word("running", "đang chạy", None, None, "en", now + 1)
            .unwrap();
        store
            .save_cards_for_word("学习", "học tập", Some("xué xí"), None, "zh", now + 2)
            .unwrap();

        let zh = store.list_words(Some("zh"), None, 20).unwrap();
        assert_eq!(zh.len(), 1);
        assert_eq!(zh[0].headword, "学习");

        store
            .update_word(
                "run",
                Some("en"),
                Some("chạy; vận hành"),
                Some("verb"),
                None,
            )
            .unwrap();
        let removed = store.merge_word_forms("run", "running", "en").unwrap();
        assert!(removed >= 1);

        let en = store.list_words(Some("en"), Some("run"), 20).unwrap();
        assert_eq!(en.len(), 1);
        assert_eq!(en[0].meaning, "chạy; vận hành");
        assert!(en[0].note.as_deref().unwrap_or("").contains("running"));
    }

    #[test]
    fn resets_daily_cap_at_local_midnight_not_utc_midnight() {
        let mut store = Store::open_in_memory().unwrap();
        let vn_offset = 7 * 3600; // UTC+7

        // Base UTC midnight: 2026-12-16 00:00:00 UTC = 2026-12-16 07:00:00+07:00
        let utc_midnight = 1_797_379_200_i64;
        let vn_0630 = utc_midnight - 1800; // 06:30 VN (still Dec 16 VN)
        let vn_0730 = utc_midnight + 1800; // 07:30 VN (still Dec 16 VN, crossed UTC midnight)
        let vn_next_0005 = utc_midnight + 17 * 3600 + 300; // 00:05 VN Dec 17 (crossed VN midnight)

        store
            .save_cards_for_word("steep", "ngấm", None, None, "en", vn_0630 - 3600)
            .unwrap();
        store
            .save_cards_for_word("pragmatic", "thực tế", None, None, "en", vn_0630 - 3600)
            .unwrap();

        // Cap = 1 new card per day. Review 1 card at 06:30 VN.
        let due_0630 = store
            .due_cards_with_offset(vn_0630, vn_offset, 1, 60, 10)
            .unwrap();
        assert_eq!(due_0630.len(), 1);
        store
            .record_review(
                due_0630[0].id,
                true,
                3,
                3.0,
                5.0,
                3.0,
                vn_0630 + 3 * 86_400,
                false,
                vn_0630,
            )
            .unwrap();

        // At 07:30 VN (after 00:00 UTC), daily cap must NOT have reset yet.
        assert_eq!(
            store
                .due_counts_with_offset(vn_0730, vn_offset, 1, 60)
                .unwrap()
                .due_new,
            0
        );
        assert!(
            store
                .due_cards_with_offset(vn_0730, vn_offset, 1, 60, 10)
                .unwrap()
                .is_empty()
        );

        // At 00:05 VN next day, daily cap resets cleanly and the second new card becomes due.
        assert_eq!(
            store
                .due_counts_with_offset(vn_next_0005, vn_offset, 1, 60)
                .unwrap()
                .due_new,
            1
        );
        assert_eq!(
            store
                .due_cards_with_offset(vn_next_0005, vn_offset, 1, 60, 10)
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn prioritizes_source_context_then_ai_example_fallback_and_marks_legacy_unknown() {
        let store = Store::open_in_memory().unwrap();
        let now = 1_700_000_000;

        // 1. Real source context wins over AI example
        store
            .save_cards_for_word_with_sources(
                "steep",
                "ngấm dần",
                None,
                Some("Real article: let ideas steep."),
                Some("AI: steep the tea."),
                "en",
                now,
            )
            .unwrap();
        // 2. No source context -> falls back to AI example for Cloze, tagged AiExample
        store
            .save_cards_for_word_with_sources(
                "pragmatic",
                "thực tế",
                None,
                None,
                Some("A pragmatic approach works best."),
                "en",
                now,
            )
            .unwrap();
        // 3. Neither contains headword -> WordToMeaning + MeaningToWord only (no Cloze)
        store
            .save_cards_for_word_with_sources("ephemeral", "ngắn ngủi", None, None, None, "en", now)
            .unwrap();

        let due = store.due_cards(now, 20, 60, 20).unwrap();
        let steep_cloze = due
            .iter()
            .find(|c| c.headword == "steep" && c.card_type == CardType::Cloze)
            .expect("steep cloze");
        assert_eq!(steep_cloze.context_source, ContextSource::Source);
        assert_eq!(
            steep_cloze.context.as_deref(),
            Some("Real article: let ideas steep.")
        );

        let prag_cloze = due
            .iter()
            .find(|c| c.headword == "pragmatic" && c.card_type == CardType::Cloze)
            .expect("pragmatic ai fallback cloze");
        assert_eq!(prag_cloze.context_source, ContextSource::AiExample);

        assert!(
            !due.iter()
                .any(|c| c.headword == "ephemeral" && c.card_type == CardType::Cloze)
        );
    }

    #[test]
    fn keeps_the_own_sentence_when_the_headword_is_inflected_in_it() {
        let store = Store::open_in_memory().unwrap();
        let now = 1_700_000_000;
        let own = "They called off the meeting.";
        store
            .save_cards_for_word_with_sources(
                "call off",
                "hủy",
                None,
                Some(own),
                Some("Let's call off the trip."),
                "en",
                now,
            )
            .unwrap();

        let due = store.due_cards(now, 20, 60, 20).unwrap();
        let card = |kind| due.iter().find(|c| c.card_type == kind).expect("card");
        let word = card(CardType::WordToMeaning);
        assert_eq!(word.context.as_deref(), Some(own));
        assert_eq!(word.context_source, ContextSource::Source);
        let cloze = card(CardType::Cloze);
        assert_eq!(cloze.context_source, ContextSource::AiExample);
    }

    fn save_popup(store: &Store, word: &str, meaning: &str, now: i64) -> usize {
        store
            .save_cards_for_word_with_sources(word, meaning, None, None, None, "en", now)
            .unwrap()
    }

    fn meanings(store: &Store) -> Vec<String> {
        let mut stmt = store
            .conn
            .prepare("SELECT meaning FROM cards WHERE card_type = 'word_to_meaning' ORDER BY id")
            .unwrap();
        let rows = stmt.query_map([], |r| r.get(0)).unwrap();
        rows.map(Result::unwrap).collect()
    }

    fn listening_cards(store: &Store) -> Vec<(String, i64, i64)> {
        let mut stmt = store
            .conn
            .prepare(
                "SELECT meaning, due_at, reps FROM cards WHERE card_type = 'listening' ORDER BY id",
            )
            .unwrap();
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap();
        rows.map(Result::unwrap).collect()
    }

    #[test]
    fn lists_each_meaning_of_a_word_with_its_sentence_and_card_count() {
        let store = Store::open_in_memory().unwrap();
        let save = |meaning, sentence, ai| {
            store
                .save_cards_for_word_with_sources("run", meaning, None, sentence, ai, "en", 1_000)
                .unwrap()
        };
        save("chạy", Some("I run every day."), None);
        save("điều hành", None, Some("They run a bakery."));
        save_popup(&store, "jog", "chạy bộ", 1_000);

        let senses = store.word_senses("Run", "en").unwrap();

        assert_eq!(
            senses,
            vec![
                SenseDetail {
                    sense: 0,
                    meaning: "chạy".into(),
                    sentence: Some("I run every day.".into()),
                    source: ContextSource::Source,
                    cards: 4,
                },
                SenseDetail {
                    sense: 1,
                    meaning: "điều hành".into(),
                    sentence: Some("They run a bakery.".into()),
                    source: ContextSource::AiExample,
                    cards: 4,
                },
            ]
        );
        assert_eq!(store.word_senses("jog", "en").unwrap()[0].cards, 3);
        assert!(store.word_senses("run", "zh").unwrap().is_empty());
    }

    #[test]
    fn saving_a_word_adds_a_listening_card_two_days_later() {
        let store = Store::open_in_memory().unwrap();
        save_popup(&store, "run", "chạy", 1_000);
        assert_eq!(
            listening_cards(&store),
            vec![("chạy".to_string(), 1_000 + 2 * 86_400, 0)]
        );
    }

    #[test]
    fn words_saved_earlier_get_one_listening_card_once() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(&cards_table("cards")).unwrap();
        conn.execute_batch(
            "INSERT INTO cards (headword, meaning, card_type, sense, due_at, created_at, reps)
             VALUES ('run', 'chạy', 'word_to_meaning', 0, 5, 1, 3),
                    ('run', 'chạy', 'meaning_to_word', 0, 6, 1, 0),
                    ('run', 'điều hành', 'word_to_meaning', 1, 7, 2, 0);",
        )
        .unwrap();
        let store = Store::init(conn).unwrap();
        let added = listening_cards(&store);
        let meanings: Vec<&str> = added.iter().map(|c| c.0.as_str()).collect();
        assert_eq!(meanings, vec!["chạy", "điều hành"]);
        assert!(added.iter().all(|c| c.2 == 0 && c.1 <= unix_now()));

        store
            .conn
            .execute("DELETE FROM cards WHERE card_type = 'listening'", [])
            .unwrap();
        let store = Store::init(store.conn).unwrap();
        assert_eq!(listening_cards(&store), vec![], "backfill ran twice");
    }

    #[test]
    fn migrates_old_cards_without_reusing_ids() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE cards (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                headword TEXT NOT NULL,
                meaning TEXT NOT NULL,
                ipa TEXT,
                context TEXT,
                card_type TEXT NOT NULL,
                lang TEXT NOT NULL DEFAULT 'en',
                stability REAL,
                difficulty REAL,
                reps INTEGER NOT NULL DEFAULT 0,
                lapses INTEGER NOT NULL DEFAULT 0,
                due_at INTEGER NOT NULL,
                last_reviewed_at INTEGER,
                created_at INTEGER NOT NULL,
                UNIQUE(headword, card_type, lang)
            );
            INSERT INTO cards (id, headword, meaning, card_type, stability, reps, due_at, created_at)
                VALUES (3, 'run', 'chạy', 'word_to_meaning', 12.5, 4, 500, 100);
            INSERT INTO cards (id, headword, meaning, card_type, due_at, created_at)
                VALUES (9, 'gone', 'mất', 'word_to_meaning', 500, 100);
            DELETE FROM cards WHERE id = 9;",
        )
        .unwrap();

        let store = Store::init(conn).unwrap();
        let kept: (i64, f64, i64, i64, i64) = store
            .conn
            .query_row(
                "SELECT id, stability, reps, due_at, sense FROM cards",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap();
        assert_eq!(kept, (3, 12.5, 4, 500, 0));

        // Running it again changes nothing.
        let store = Store::init(store.conn).unwrap();
        save_popup(&store, "walk", "đi bộ", 200);
        let id: i64 = store
            .conn
            .query_row(
                "SELECT MIN(id) FROM cards WHERE headword = 'walk'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(id > 9, "id {id} was used before");
    }

    #[test]
    fn popup_save_keeps_each_meaning() {
        let store = Store::open_in_memory().unwrap();
        save_popup(&store, "run", "chạy", 1);
        save_popup(&store, "Run", "Điều hành", 2);
        save_popup(&store, "run", " điều hành ", 3);
        assert_eq!(meanings(&store), ["chạy", "điều hành"]);
    }

    #[test]
    fn bulk_save_leaves_another_meaning_alone() {
        let store = Store::open_in_memory().unwrap();
        save_popup(&store, "run", "chạy", 1);
        let changed = store
            .save_cards_for_word("run", "điều hành", None, Some("I run a shop."), "en", 2)
            .unwrap();
        assert_eq!(changed, 0);
        assert_eq!(meanings(&store), ["chạy"]);
    }

    #[test]
    fn unsaving_removes_one_meaning() {
        let store = Store::open_in_memory().unwrap();
        save_popup(&store, "run", "chạy", 1);
        save_popup(&store, "run", "điều hành", 2);
        assert!(store.has_saved_sense("run", "ĐIỀU HÀNH", "en").unwrap());
        store.delete_sense("Run", "Điều hành", "en").unwrap();
        assert_eq!(meanings(&store), ["chạy"]);
        assert!(!store.has_saved_sense("run", "điều hành", "en").unwrap());
    }

    #[test]
    fn other_meanings_leave_out_the_current_one() {
        let store = Store::open_in_memory().unwrap();
        save_popup(&store, "run", "chạy", 1);
        save_popup(&store, "run", "điều hành", 2);
        store
            .save_cards_for_word_with_sources("run", "跑", None, None, None, "zh", 3)
            .unwrap();
        let others = |meaning: &str| {
            store
                .other_meanings("Run", &[meaning.to_string()], "en")
                .unwrap()
        };
        assert_eq!(others(" Điều hành "), ["chạy"]);
        assert_eq!(others("vận hành"), ["chạy", "điều hành"]);
        let none = store.other_meanings("walk", &["đi".to_string()], "en");
        assert!(none.unwrap().is_empty());
    }

    #[test]
    fn other_meanings_leave_out_every_meaning_on_screen() {
        let store = Store::open_in_memory().unwrap();
        save_popup(&store, "run", "chạy", 1);
        save_popup(&store, "run", "điều hành", 2);
        save_popup(&store, "run", "chạy; vận hành", 3);
        let shown = ["Chạy".to_string(), "điều hành".to_string()];
        assert_eq!(
            store.other_meanings("run", &shown, "en").unwrap(),
            ["chạy; vận hành"]
        );
    }

    #[test]
    fn wordbook_lists_every_meaning_of_a_match() {
        let store = Store::open_in_memory().unwrap();
        save_popup(&store, "run", "chạy", 1);
        save_popup(&store, "run", "điều hành", 2);
        let words = store.list_words(None, Some("điều"), 10).unwrap();
        assert_eq!(words.len(), 1);
        assert_eq!(words[0].meaning, "1. chạy; 2. điều hành");
    }

    #[test]
    fn search_does_not_match_the_numbers_put_before_meanings() {
        let store = Store::open_in_memory().unwrap();
        save_popup(&store, "run", "chạy", 1);
        save_popup(&store, "run", "điều hành 24/7", 2);
        let found = |query| store.list_words(None, Some(query), 10).unwrap().len();
        assert_eq!(found("1."), 0);
        assert_eq!(found("chạy; 2"), 0);
        // A number that a meaning has is found.
        assert_eq!(found("24/7"), 1);
    }

    #[test]
    fn deleting_a_word_ignores_case_as_the_list_does() {
        let store = Store::open_in_memory().unwrap();
        save_popup(&store, "Run", "chạy", 1);
        assert_eq!(store.delete_cards_for_word("run", "EN").unwrap(), 3);
        assert!(store.list_words(None, None, 10).unwrap().is_empty());
    }

    #[test]
    fn search_folds_vietnamese_capitals_and_reads_wildcards_as_text() {
        let store = Store::open_in_memory().unwrap();
        save_popup(&store, "go", "Đi", 1);
        save_popup(&store, "sale", "giảm 50%", 2);
        save_popup(&store, "snake_case", "kiểu đặt tên", 3);
        let found = |query, limit| -> Vec<String> {
            let words = store.list_words(None, Some(query), limit).unwrap();
            words.into_iter().map(|w| w.headword).collect()
        };
        // The limit counts matches, not the words looked at.
        assert_eq!(found("đi", 1), ["go"]);
        assert_eq!(found("%", 10), ["sale"]);
        assert_eq!(found("_", 10), ["snake_case"]);
        assert_eq!(found("ĐẶT", 10), ["snake_case"]);
    }

    #[test]
    fn wordbook_edits_are_written_together_or_not_at_all() {
        let store = Store::open_in_memory().unwrap();
        save_popup(&store, "run", "chạy", 1);
        save_popup(&store, "run", "điều hành", 2);
        let edit = |edits: &[(i64, &str, &str)], note: Option<&str>| {
            let meanings: Vec<MeaningEdit> = edits
                .iter()
                .map(|&(sense, from, to)| MeaningEdit { sense, from, to })
                .collect();
            store.save_word_edits("run", "en", &meanings, note.map(|n| ("", n)))
        };
        let note = || store.list_words(None, None, 1).unwrap()[0].note.clone();
        let good = (0, "chạy", "chạy bộ");
        // Each refusal leaves the good edit beside it unwritten too.
        for (bad, error) in [
            ((1, "điều hành", "  "), EditError::Empty),
            (
                (1, "điều hành", "Chạy bộ"),
                EditError::Duplicate("chạy bộ".into()),
            ),
            ((1, "quản lý", "vận hành"), EditError::Changed),
            ((7, "điều hành", "vận hành"), EditError::Changed),
        ] {
            assert_eq!(edit(&[good, bad], Some("ghi chú")), Err(error));
            assert_eq!(meanings(&store), ["chạy", "điều hành"]);
            assert_eq!(note(), None);
        }
        // Two meanings may trade places.
        let swap = [(0, "chạy", "điều hành"), (1, "điều hành", "chạy")];
        assert_eq!(edit(&swap, Some(" ghi chú ")), Ok(()));
        assert_eq!(meanings(&store), ["điều hành", "chạy"]);
        assert_eq!(note().as_deref(), Some("ghi chú"));
        // The note is no longer the empty one that was read.
        assert_eq!(edit(&[], Some("khác")), Err(EditError::Changed));
        assert_eq!(note().as_deref(), Some("ghi chú"));
        assert_eq!(
            store.save_word_edits("walk", "en", &[], Some(("", "x"))),
            Err(EditError::Changed)
        );
    }

    #[test]
    fn a_meaning_cannot_be_edited_to_nothing() {
        let store = Store::open_in_memory().unwrap();
        save_popup(&store, "run", "chạy", 1);
        assert!(
            store
                .update_word("run", None, Some("  "), None, None)
                .is_err()
        );
        assert_eq!(meanings(&store), ["chạy"]);
        // A note may be cleared.
        assert!(
            store
                .update_word("run", None, None, Some(""), None)
                .unwrap()
                > 0
        );
    }

    #[test]
    fn editing_a_meaning_needs_the_sense_number() {
        let store = Store::open_in_memory().unwrap();
        save_popup(&store, "run", "chạy", 1);
        save_popup(&store, "run", "điều hành", 2);
        let edit = |meaning, sense| store.update_word("run", None, Some(meaning), None, sense);
        assert!(edit("vận hành", None).is_err());
        assert!(edit("Chạy", Some(2)).is_err());
        assert!(edit("vận hành", Some(3)).is_err());
        edit("vận hành", Some(2)).unwrap();
        assert_eq!(meanings(&store), ["chạy", "vận hành"]);
    }

    #[test]
    fn no_context_rotation_for_a_word_with_two_meanings() {
        let store = Store::open_in_memory().unwrap();
        store
            .record_lookup(&NewLookup {
                query: "run".into(),
                context: Some("I run a shop.".into()),
                lang: "en".into(),
                app_name: None,
                window_title: None,
                source_url: None,
                meaning: "điều hành".into(),
                ipa: None,
                examples: Vec::new(),
                sentence_translation: None,
            })
            .unwrap();
        save_popup(&store, "run", "chạy", 1);
        assert_eq!(store.contexts_for_word("run", 6).unwrap().len(), 1);
        save_popup(&store, "run", "điều hành", 2);
        assert!(store.contexts_for_word("run", 6).unwrap().is_empty());
    }
}
