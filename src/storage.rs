use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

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
}

impl CardType {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::WordToMeaning => "word_to_meaning",
            Self::Cloze => "cloze",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "cloze" => Self::Cloze,
            _ => Self::WordToMeaning,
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
            CREATE INDEX IF NOT EXISTS idx_cards_due ON cards (due_at ASC);
            CREATE TABLE IF NOT EXISTS reviews (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                card_id INTEGER NOT NULL,
                rating INTEGER NOT NULL,
                was_new INTEGER NOT NULL DEFAULT 0,
                scheduled_days REAL NOT NULL,
                reviewed_at INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_reviews_at ON reviews (reviewed_at DESC);",
        )
        .map_err(|e| format!("failed to initialize schema: {e}"))?;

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

    /// Saves a `word_to_meaning` card (and an additional `cloze` card if `context`
    /// contains `headword`). Idempotent via UNIQUE(headword, card_type, lang).
    pub fn save_cards_for_word(
        &self,
        headword: &str,
        meaning: &str,
        ipa: Option<&str>,
        context: Option<&str>,
        lang: &str,
        now: i64,
    ) -> Result<usize, String> {
        let hw = headword.trim();
        let m = meaning.trim();
        if hw.is_empty() || m.is_empty() {
            return Err("headword and meaning must not be empty".into());
        }

        let mut types = vec![CardType::WordToMeaning];
        if let Some(ctx) = context
            && ctx.to_lowercase().contains(&hw.to_lowercase())
        {
            types.push(CardType::Cloze);
        }

        let mut inserted = 0usize;
        for ct in types {
            let changed = self
                .conn
                .execute(
                    "INSERT INTO cards (
                        headword, meaning, ipa, context, card_type, lang, due_at, created_at
                    ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)
                    ON CONFLICT(headword, card_type, lang) DO UPDATE SET
                        meaning = excluded.meaning,
                        ipa = COALESCE(excluded.ipa, cards.ipa),
                        context = COALESCE(excluded.context, cards.context)",
                    params![hw, m, ipa, context, ct.as_str(), lang.trim(), now],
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
    /// days never create a backlog mountain.
    pub fn due_cards(
        &self,
        now: i64,
        max_new: usize,
        max_review: usize,
        session_limit: usize,
    ) -> Result<Vec<Card>, String> {
        if session_limit == 0 {
            return Ok(Vec::new());
        }
        let day_start = now - (now.rem_euclid(86_400));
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
        Ok(out)
    }

    pub fn due_counts(
        &self,
        now: i64,
        max_new: usize,
        max_review: usize,
    ) -> Result<DueSummary, String> {
        let day_start = now - (now.rem_euclid(86_400));
        let (done_new, done_review) = self.reviews_done_since(day_start)?;
        let rem_new = max_new.saturating_sub(done_new);
        let rem_review = max_review.saturating_sub(done_review);

        let avail_review: usize = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM cards WHERE reps > 0 AND due_at <= ?1",
                params![now],
                |r| r.get::<_, i64>(0),
            )
            .map_err(|e| format!("failed to count due reviews: {e}"))? as usize;

        let avail_new: usize = self
            .conn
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
            "SELECT id, headword, meaning, ipa, context, card_type, lang,
                    stability, difficulty, reps, lapses, due_at, last_reviewed_at, created_at
             FROM cards WHERE {clause}"
        );
        let mut stmt = self
            .conn
            .prepare(&sql)
            .map_err(|e| format!("failed to prepare card query: {e}"))?;
        let rows = stmt
            .query_map(params![now, limit as i64], |row| {
                let ct_raw: String = row.get(5)?;
                let stab: Option<f64> = row.get(7)?;
                let diff: Option<f64> = row.get(8)?;
                Ok(Card {
                    id: row.get(0)?,
                    headword: row.get(1)?,
                    meaning: row.get(2)?,
                    ipa: row.get(3)?,
                    context: row.get(4)?,
                    card_type: CardType::parse(&ct_raw),
                    lang: row.get(6)?,
                    stability: stab.map(|v| v as f32),
                    difficulty: diff.map(|v| v as f32),
                    reps: row.get(9)?,
                    lapses: row.get(10)?,
                    due_at: row.get(11)?,
                    last_reviewed_at: row.get(12)?,
                    created_at: row.get(13)?,
                })
            })
            .map_err(|e| format!("failed to query cards: {e}"))?;

        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| format!("failed to decode card: {e}"))?);
        }
        Ok(out)
    }
}

pub fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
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
            .record_review(due[0].id, true, 3, 2.5, 5.0, 3.0, now + 3 * 86_400, false, now)
            .unwrap();

        let counts = store.due_counts(now, 2, 60).unwrap();
        assert_eq!(counts.due_new, 1);
        assert_eq!(counts.total_due, 1);
    }
}
