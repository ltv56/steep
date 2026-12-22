use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use windows::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};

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
}

impl CardType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::WordToMeaning => "word_to_meaning",
            Self::Cloze => "cloze",
            Self::MeaningToWord => "meaning_to_word",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "cloze" => Self::Cloze,
            "meaning_to_word" => Self::MeaningToWord,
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
    pub meaning: String,
    pub ipa: Option<String>,
    pub context: Option<String>,
    pub note: Option<String>,
    pub card_count: usize,
    pub reps: i64,
    pub stability: f32,
    pub due_at: i64,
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
            CREATE TABLE IF NOT EXISTS cards (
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
                UNIQUE(headword, card_type, lang)
            );
            CREATE INDEX IF NOT EXISTS idx_cards_due ON cards (due_at ASC);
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

        // Backward-compatible migrations for existing DBs.
        ensure_column(&conn, "cards", "note", "TEXT")?;
        ensure_column(
            &conn,
            "cards",
            "context_source",
            "TEXT NOT NULL DEFAULT 'unknown'",
        )?;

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

    /// Saves cards for a word using a real source context (document, subtitle, or topic deck).
    pub fn save_cards_for_word(
        &self,
        headword: &str,
        meaning: &str,
        ipa: Option<&str>,
        context: Option<&str>,
        lang: &str,
        now: i64,
    ) -> Result<usize, String> {
        self.save_cards_for_word_with_sources(headword, meaning, ipa, context, None, lang, now)
    }

    /// Saves cards for a word with strict separation between real `source_context` and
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

        let mut inserted = 0usize;
        for (ct, due_at, context) in specs {
            let chosen_ctx = context.map(|(text, _)| text);
            let ctx_src = context.map_or(ContextSource::Unknown, |(_, from)| from);
            let changed = self
                .conn
                .execute(
                    "INSERT INTO cards (
                        headword, meaning, ipa, context, context_source, card_type, lang, due_at, created_at
                    ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                    ON CONFLICT(headword, card_type, lang) DO UPDATE SET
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
                        now
                    ],
                )
                .map_err(|e| format!("failed to save card: {e}"))?;
            inserted += changed;
        }
        Ok(inserted)
    }

    pub fn delete_cards_for_word(&self, headword: &str, lang: &str) -> Result<usize, String> {
        self.conn
            .execute(
                "DELETE FROM cards WHERE headword = ?1 AND lang = ?2",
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

    pub fn has_saved_word(&self, headword: &str) -> Result<bool, String> {
        let hw = headword.trim();
        if hw.is_empty() {
            return Ok(false);
        }
        let count: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM cards WHERE LOWER(headword) = LOWER(?1)",
                params![hw],
                |r| r.get(0),
            )
            .map_err(|e| format!("failed to check saved card: {e}"))?;
        Ok(count > 0)
    }

    /// Returns distinct real-world context sentences recorded for `headword` (newest first)
    /// to support contextual diversity when rotating Cloze review cards.
    pub fn contexts_for_word(&self, headword: &str, limit: usize) -> Result<Vec<String>, String> {
        if limit == 0 {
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
        let search_pat = search
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty())
            .map(|s| format!("%{s}%"));

        let mut stmt = self
            .conn
            .prepare(
                "SELECT headword,
                        lang,
                        MAX(meaning) AS meaning,
                        MAX(ipa) AS ipa,
                        MAX(context) AS context,
                        MAX(note) AS note,
                        COUNT(*) AS card_count,
                        MAX(reps) AS reps,
                        COALESCE(MAX(stability), 0.0) AS stability,
                        MIN(due_at) AS due_at
                 FROM cards
                 WHERE (?1 IS NULL OR LOWER(lang) = ?1)
                   AND (?2 IS NULL
                        OR LOWER(headword) LIKE ?2
                        OR LOWER(meaning) LIKE ?2
                        OR LOWER(COALESCE(note, '')) LIKE ?2)
                 GROUP BY LOWER(headword), LOWER(lang)
                 ORDER BY MAX(created_at) DESC, headword ASC
                 LIMIT ?3",
            )
            .map_err(|e| format!("failed to prepare wordbook query: {e}"))?;

        let rows = stmt
            .query_map(params![lang_filter, search_pat, limit as i64], |r| {
                let card_count: i64 = r.get(6)?;
                let stability: f64 = r.get(8)?;
                Ok(WordSummary {
                    headword: r.get(0)?,
                    lang: r.get(1)?,
                    meaning: r.get(2)?,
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
            out.push(row.map_err(|e| format!("failed to decode word summary: {e}"))?);
        }
        Ok(out)
    }

    pub fn update_word(
        &self,
        headword: &str,
        lang: Option<&str>,
        meaning: Option<&str>,
        note: Option<&str>,
    ) -> Result<usize, String> {
        let hw = headword.trim();
        if hw.is_empty() {
            return Err("headword must not be empty".into());
        }
        if meaning.is_none() && note.is_none() {
            return Err("provide at least --meaning or --note".into());
        }
        let lang_filter = lang
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty());
        let updated = self
            .conn
            .execute(
                "UPDATE cards
                 SET meaning = COALESCE(?1, meaning),
                     note = COALESCE(?2, note)
                 WHERE LOWER(headword) = LOWER(?3)
                   AND (?4 IS NULL OR LOWER(lang) = ?4)",
                params![meaning.map(str::trim), note.map(str::trim), hw, lang_filter,],
            )
            .map_err(|e| format!("failed to update word: {e}"))?;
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

fn ensure_column(conn: &Connection, table: &str, col: &str, col_type: &str) -> Result<(), String> {
    let pragma = format!("PRAGMA table_info({table})");
    let mut stmt = conn
        .prepare(&pragma)
        .map_err(|e| format!("failed to inspect {table} schema: {e}"))?;
    let cols = stmt
        .query_map([], |r| r.get::<_, String>(1))
        .map_err(|e| format!("failed to read {table} columns: {e}"))?;
    for existing in cols {
        if existing.map_err(|e| format!("column read error: {e}"))? == col {
            return Ok(());
        }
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
            .update_word("run", Some("en"), Some("chạy; vận hành"), Some("verb"))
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
}
