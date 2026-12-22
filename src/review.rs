use std::path::{Path, PathBuf};

use serde_json::json;

use crate::chinese::contains_cjk;
use crate::storage::{Card, DueSummary, unix_now};

pub const DEFAULT_DESIRED_RETENTION: f32 = 0.9;
pub const DEFAULT_MAX_NEW_PER_DAY: usize = 10;
pub const DEFAULT_MAX_REVIEW_PER_DAY: usize = 60;
pub const DEFAULT_SESSION_CARDS: usize = 10;

/// FSRS-5 published default weights (19 parameters).
const W: [f32; 19] = [
    0.40255, 1.18385, 3.173, 15.69105, 7.1949, 0.5345, 1.4604, 0.0046, 1.54575, 0.1192, 1.01925,
    1.9395, 0.11, 0.29605, 2.2698, 0.2315, 2.9898, 0.51655, 0.6621,
];
const FACTOR: f32 = 19.0 / 81.0;
const DECAY: f32 = -0.5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rating {
    Again = 1,
    Hard = 2,
    Good = 3,
    Easy = 4,
}

impl Rating {
    pub fn from_digit(d: u8) -> Option<Self> {
        match d {
            1 => Some(Self::Again),
            2 => Some(Self::Hard),
            3 => Some(Self::Good),
            4 => Some(Self::Easy),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ScheduledUpdate {
    pub stability: f32,
    pub difficulty: f32,
    pub scheduled_days: f32,
    pub next_due_at: i64,
    pub is_lapse: bool,
}

/// Builds a light disambiguating hint for `Meaning → Word` productive cards
/// (first letter + masked length per word for alphabetic scripts; character count for CJK).
pub fn word_hint(raw_headword: &str) -> String {
    let primary = raw_headword
        .split(" (")
        .next()
        .unwrap_or(raw_headword)
        .trim();
    if primary.is_empty() {
        return String::new();
    }
    if contains_cjk(primary) {
        return format!("({} chữ)", primary.chars().count());
    }
    let parts: Vec<String> = primary
        .split_whitespace()
        .map(|w| {
            let mut chars = w.chars();
            let Some(first) = chars.next() else {
                return String::new();
            };
            let rest: String = chars
                .map(|c| if c.is_alphanumeric() { '_' } else { c })
                .collect();
            format!("{first}{rest}")
        })
        .collect();
    if parts.len() == 1 {
        format!("{} ({})", parts[0], primary.chars().count())
    } else {
        parts.join(" ")
    }
}

/// Replaces the first case-insensitive occurrence of `target` in `sentence` with `____`.
pub fn make_cloze(sentence: &str, target: &str) -> Option<String> {
    let found = find_ignoring_case(sentence, target)?;
    let mut out = sentence.to_string();
    out.replace_range(found, "____");
    Some(out)
}

/// Byte range of the first match of `target` in `sentence`, ignoring case.
pub fn find_ignoring_case(sentence: &str, target: &str) -> Option<std::ops::Range<usize>> {
    let needle = target.trim();
    if needle.is_empty() {
        return None;
    }
    let needle_chars: Vec<String> = needle
        .chars()
        .map(|c| c.to_lowercase().to_string())
        .collect();
    let hay_chars: Vec<(usize, char)> = sentence.char_indices().collect();
    if needle_chars.len() > hay_chars.len() {
        return None;
    }

    for start in 0..=(hay_chars.len() - needle_chars.len()) {
        let mut matched = true;
        for (offset, expected) in needle_chars.iter().enumerate() {
            let actual = hay_chars[start + offset].1.to_lowercase().to_string();
            if actual != *expected {
                matched = false;
                break;
            }
        }
        if matched {
            let (last, c) = hay_chars[start + needle_chars.len() - 1];
            return Some(hay_chars[start].0..last + c.len_utf8());
        }
    }
    None
}

fn init_stability(g: u8) -> f32 {
    W[(g.clamp(1, 4) - 1) as usize].max(0.1)
}

fn init_difficulty(g: u8) -> f32 {
    let g_f = g.clamp(1, 4) as f32;
    (W[4] - (W[5] * (g_f - 1.0)).exp() + 1.0).clamp(1.0, 10.0)
}

fn next_difficulty(d: f32, g: u8) -> f32 {
    let g_f = g.clamp(1, 4) as f32;
    let delta = -W[6] * (g_f - 3.0);
    let damped = d + delta * (10.0 - d) / 9.0;
    let mean_rev = W[7] * init_difficulty(4) + (1.0 - W[7]) * damped;
    mean_rev.clamp(1.0, 10.0)
}

fn retrievability(elapsed_days: f32, stability: f32) -> f32 {
    if stability <= 0.0 {
        return 0.0;
    }
    (1.0 + FACTOR * elapsed_days.max(0.0) / stability).powf(DECAY)
}

fn next_interval(stability: f32, desired_retention: f32) -> f32 {
    let r = desired_retention.clamp(0.7, 0.99);
    ((stability / FACTOR) * (r.powf(1.0 / DECAY) - 1.0)).max(0.0)
}

pub fn schedule_review(card: &Card, rating: Rating, now: i64) -> Result<ScheduledUpdate, String> {
    let g = rating as u8;
    let (new_s, new_d) = match (card.stability, card.difficulty) {
        (Some(s), Some(d)) => {
            let elapsed_days = card
                .last_reviewed_at
                .map(|prev| (now - prev).max(0) as f32 / 86_400.0)
                .unwrap_or(0.0);
            let nd = next_difficulty(d, g);

            // FSRS-5 short-term stability update when reviewed again on the same day (< 1 day):
            // S'(S, G) = S * exp(w_17 * (G - 3 + w_18))
            let ns = if elapsed_days < 1.0 {
                let g_f = g.clamp(1, 4) as f32;
                (s * (W[17] * (g_f - 3.0 + W[18])).exp()).max(0.01)
            } else if rating == Rating::Again {
                let r = retrievability(elapsed_days, s);
                let sf = W[11]
                    * d.powf(-W[12])
                    * ((s + 1.0).powf(W[13]) - 1.0)
                    * (W[14] * (1.0 - r)).exp();
                sf.min(s).max(0.01)
            } else {
                let r = retrievability(elapsed_days, s);
                let hard_penalty = if rating == Rating::Hard { W[15] } else { 1.0 };
                let easy_bonus = if rating == Rating::Easy { W[16] } else { 1.0 };
                let factor = W[8].exp()
                    * (11.0 - d)
                    * s.powf(-W[9])
                    * ((W[10] * (1.0 - r)).exp() - 1.0)
                    * hard_penalty
                    * easy_bonus
                    + 1.0;
                (s * factor).max(0.1)
            };
            (ns, nd)
        }
        _ => (init_stability(g), init_difficulty(g)),
    };

    let interval = next_interval(new_s, DEFAULT_DESIRED_RETENTION);
    let next_due_at = if rating == Rating::Again && interval < 1.0 {
        now + 600 // 10 minutes
    } else {
        now + (interval.max(1.0) * 86_400.0).round() as i64
    };

    Ok(ScheduledUpdate {
        stability: new_s,
        difficulty: new_d,
        scheduled_days: interval,
        next_due_at,
        is_lapse: rating == Rating::Again,
    })
}

pub fn edgebar_status_path() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA")
        && !local.trim().is_empty()
    {
        return PathBuf::from(local)
            .join("edgebar")
            .join("status")
            .join("steep.json");
    }
    PathBuf::from(".steep").join("edgebar-status.json")
}

pub fn write_edgebar_status(summary: &DueSummary) -> Result<(), String> {
    write_edgebar_status_to(&edgebar_status_path(), summary)
}

pub fn write_edgebar_status_to(path: &Path, summary: &DueSummary) -> Result<(), String> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create edgebar status dir: {e}"))?;
    }
    let payload = json!({
        "due_new": summary.due_new,
        "due_review": summary.due_review,
        "total_due": summary.total_due,
        "updated_at": unix_now(),
    });
    let serialized = serde_json::to_string_pretty(&payload)
        .map_err(|e| format!("failed to serialize edgebar status: {e}"))?;

    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serialized)
        .map_err(|e| format!("failed to write temp status file: {e}"))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("failed to replace status file: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::{CardType, ContextSource};

    #[test]
    fn finds_the_word_in_a_sentence_ignoring_case() {
        let found = |s: &'static str, w| find_ignoring_case(s, w).map(|r| &s[r]);
        assert_eq!(found("Đã Run rồi run.", "run"), Some("Run"));
        assert_eq!(found("我学习中文", "学习"), Some("学习"));
        assert_eq!(found("He ran.", "run"), None);
        assert_eq!(found("abc", " "), None);
    }

    fn sample_new_card() -> Card {
        Card {
            id: 1,
            headword: "ubiquitous".into(),
            meaning: "có mặt ở khắp nơi".into(),
            ipa: Some("/juːˈbɪk.wɪ.təs/".into()),
            context: Some("Smartphones are ubiquitous today.".into()),
            context_source: ContextSource::Source,
            card_type: CardType::WordToMeaning,
            lang: "en".into(),
            stability: None,
            difficulty: None,
            reps: 0,
            lapses: 0,
            due_at: 1_000_000,
            last_reviewed_at: None,
            created_at: 1_000_000,
        }
    }

    #[test]
    fn creates_case_insensitive_cloze_and_returns_none_when_missing() {
        assert_eq!(
            make_cloze("Smartphones are Ubiquitous today.", "ubiquitous"),
            Some("Smartphones are ____ today.".into())
        );
        assert_eq!(make_cloze("Hello world.", "ubiquitous"), None);
        assert_eq!(make_cloze("Hello world.", "   "), None);
    }

    #[test]
    fn fsrs_schedules_easy_longer_than_good_longer_than_again() {
        let card = sample_new_card();
        let now = 1_700_000_000;

        let again = schedule_review(&card, Rating::Again, now).unwrap();
        let good = schedule_review(&card, Rating::Good, now).unwrap();
        let easy = schedule_review(&card, Rating::Easy, now).unwrap();

        assert!(again.is_lapse);
        assert!(!good.is_lapse);
        assert!(easy.scheduled_days > good.scheduled_days);
        assert!(good.scheduled_days > again.scheduled_days);
        assert!(good.next_due_at > now);
    }

    #[test]
    fn fsrs_grows_stability_on_subsequent_good_review_and_drops_on_lapse() {
        let mut card = sample_new_card();
        let t0 = 1_700_000_000;
        let first = schedule_review(&card, Rating::Good, t0).unwrap();
        card.stability = Some(first.stability);
        card.difficulty = Some(first.difficulty);
        card.reps = 1;
        card.last_reviewed_at = Some(t0);

        let t1 = t0 + 3 * 86_400;
        let second_good = schedule_review(&card, Rating::Good, t1).unwrap();
        let second_again = schedule_review(&card, Rating::Again, t1).unwrap();

        assert!(second_good.stability > first.stability);
        assert!(second_again.stability < first.stability);
    }

    #[test]
    fn fsrs_same_day_review_uses_short_term_w17_w18_formula() {
        let mut card = sample_new_card();
        let t0 = 1_700_000_000;
        let first = schedule_review(&card, Rating::Again, t0).unwrap();
        card.stability = Some(first.stability);
        card.difficulty = Some(first.difficulty);
        card.reps = 1;
        card.last_reviewed_at = Some(t0);

        // Reviewed 10 minutes later on the same day (< 1.0 elapsed_days):
        let t_10m = t0 + 600;
        let same_day_good = schedule_review(&card, Rating::Good, t_10m).unwrap();
        let same_day_again = schedule_review(&card, Rating::Again, t_10m).unwrap();

        assert!(same_day_good.stability > first.stability);
        assert!(same_day_again.stability < first.stability);
    }

    #[test]
    fn builds_word_hints_for_single_words_chunks_and_cjk() {
        assert_eq!(word_hint("ubiquitous"), "u_________ (10)");
        assert_eq!(word_hint("put up with"), "p__ u_ w___");
        assert_eq!(word_hint("学习 (學習)"), "(2 chữ)");
    }
}
