use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::llm::LlmConfig;
use crate::storage::{
    NewOutput, OutputKind, Store, default_data_dir, local_day_number, local_utc_offset_secs,
};

const EMBEDDED_TOPICS_JSON: &str = include_str!("../data/topics.json");

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Phrase {
    #[serde(alias = "collocation")]
    pub phrase: String,
    #[serde(default)]
    pub kind: String,
    pub meaning: String,
    #[serde(default)]
    pub example: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SpeakingPrompt {
    pub prompt: String,
    #[serde(default)]
    pub sample: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Topic {
    #[serde(default)]
    pub id: usize,
    pub slug: String,
    pub label: String,
    #[serde(alias = "collocations", default)]
    pub phrases: Vec<Phrase>,
    #[serde(alias = "part1", default)]
    pub short_prompts: Vec<SpeakingPrompt>,
    #[serde(alias = "part2", default)]
    pub long_prompts: Vec<SpeakingPrompt>,
    #[serde(alias = "part3", default)]
    pub discussion_prompts: Vec<SpeakingPrompt>,
}

impl Topic {
    pub fn prompt_count(&self) -> usize {
        self.short_prompts.len() + self.long_prompts.len() + self.discussion_prompts.len()
    }
}

#[derive(Debug, Clone)]
pub struct TopicBank {
    pub topics: Vec<Topic>,
}

pub fn default_topics_dir() -> PathBuf {
    default_data_dir().join("topics")
}

impl TopicBank {
    /// Loads built-in topics plus any extra `*.json` packs placed in
    /// `%LOCALAPPDATA%\steep\topics\` (e.g. AWL or custom topic decks).
    pub fn load() -> Result<Self, String> {
        let mut bank = Self::load_embedded()?;
        let dir = default_topics_dir();
        if dir.is_dir() {
            bank.load_extra_dir(&dir);
        }
        Ok(bank)
    }

    pub fn load_embedded() -> Result<Self, String> {
        let topics: Vec<Topic> = serde_json::from_str(EMBEDDED_TOPICS_JSON)
            .map_err(|e| format!("failed to parse embedded topics.json: {e}"))?;
        Ok(Self { topics })
    }

    /// Loads additional topic JSON files (each file may contain a single `Topic`
    /// or a JSON array of `Topic`s) and appends them with sequential IDs.
    pub fn load_extra_dir(&mut self, dir: &Path) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let mut paths: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("json"))
            .collect();
        paths.sort();

        for path in paths {
            let Ok(raw) = std::fs::read_to_string(&path) else {
                continue;
            };
            let parsed: Vec<Topic> = if let Ok(list) = serde_json::from_str::<Vec<Topic>>(&raw) {
                list
            } else if let Ok(single) = serde_json::from_str::<Topic>(&raw) {
                vec![single]
            } else {
                continue;
            };

            for mut topic in parsed {
                if self.topics.iter().any(|t| t.slug == topic.slug) {
                    continue;
                }
                topic.id = self.topics.len() + 1;
                self.topics.push(topic);
            }
        }
    }

    pub fn find_topic(&self, query: &str) -> Option<&Topic> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return None;
        }
        if let Ok(num) = q.parse::<usize>()
            && let Some(t) = self.topics.iter().find(|t| t.id == num)
        {
            return Some(t);
        }
        if let Some(t) = self.topics.iter().find(|t| t.slug == q) {
            return Some(t);
        }
        self.topics
            .iter()
            .find(|t| t.label.to_lowercase().contains(&q) || t.slug.contains(&q))
    }

    /// Deterministically picks "today's topic" based on local day number.
    pub fn daily_topic(&self, unix_ts: i64) -> Option<&Topic> {
        if self.topics.is_empty() {
            return None;
        }
        let day = local_day_number(unix_ts, local_utc_offset_secs())
            .rem_euclid(self.topics.len() as i64) as usize;
        Some(&self.topics[day])
    }
}

/// Imports all phrases of `topic` into SQLite `cards` (creating WordToMeaning +
/// Cloze cards idempotently) so they enter the FSRS schedule.
pub fn enable_topic_deck(store: &Store, topic: &Topic, now: i64) -> Result<usize, String> {
    let mut count = 0usize;
    for p in &topic.phrases {
        let meaning = if p.kind.trim().is_empty() {
            p.meaning.clone()
        } else {
            format!("[{}] {}", p.kind, p.meaning)
        };
        let ctx = if p.example.trim().is_empty() {
            None
        } else {
            Some(p.example.as_str())
        };
        count += store.save_cards_for_word(&p.phrase, &meaning, None, ctx, "en", now)?;
    }
    Ok(count)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpeakingFeedback {
    pub clarity: String,
    pub word_choice: String,
    pub grammar: String,
    #[serde(default)]
    pub suggested_phrases: Vec<String>,
    pub natural_rewrite: String,
}

pub fn parse_speaking_feedback_json(raw: &str) -> Result<SpeakingFeedback, String> {
    let trimmed = raw.trim();
    let unwrapped = if let Some(rest) = trimmed.strip_prefix("```") {
        let body = rest.split_once('\n').map(|(_, b)| b).unwrap_or(rest);
        body.trim().strip_suffix("```").unwrap_or(body).trim()
    } else {
        trimmed
    };
    let parsed: SpeakingFeedback = serde_json::from_str(unwrapped)
        .map_err(|e| format!("invalid speaking feedback JSON: {e}"))?;
    if parsed.natural_rewrite.trim().is_empty() {
        return Err("LLM returned empty natural_rewrite".into());
    }
    Ok(parsed)
}

pub trait SpeakingGrader {
    fn grade_speaking(
        &self,
        topic: &Topic,
        prompt: &str,
        answer: &str,
        native_lang: &str,
    ) -> Result<SpeakingFeedback, String>;
}

pub struct OpenAiCompatSpeakingGrader {
    config: LlmConfig,
    agent: ureq::Agent,
}

impl OpenAiCompatSpeakingGrader {
    pub fn new(config: LlmConfig) -> Self {
        let timeout = Duration::from_secs(config.timeout_secs.max(5));
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(timeout))
            .build()
            .into();
        Self { config, agent }
    }
}

impl SpeakingGrader for OpenAiCompatSpeakingGrader {
    fn grade_speaking(
        &self,
        topic: &Topic,
        prompt: &str,
        answer: &str,
        native_lang: &str,
    ) -> Result<SpeakingFeedback, String> {
        let url = format!(
            "{}/chat/completions",
            self.config.api_base.trim_end_matches('/')
        );
        let phrases: Vec<&str> = topic
            .phrases
            .iter()
            .take(12)
            .map(|p| p.phrase.as_str())
            .collect();

        let system = format!(
            "You are a concise, practical English speaking coach focused on real-world communication \
             (no exam scores or test jargon). Give brief feedback in '{native_lang}'. \
             Return ONLY valid JSON with keys: \
             clarity (is the idea clear and natural to follow?), \
             word_choice (how natural the vocabulary sounds), \
             grammar (key fixes, if any), \
             suggested_phrases (array of 2-3 natural expressions useful here), \
             natural_rewrite (how a native speaker would say the same idea naturally in English)."
        );
        let user = format!(
            "Topic: {}\nPrompt: {prompt}\nUseful phrases: {}\nLearner response:\n{answer}",
            topic.label,
            phrases.join(", ")
        );

        let body = json!({
            "model": self.config.model,
            "temperature": 0.2,
            "response_format": { "type": "json_object" },
            "messages": [
                { "role": "system", "content": system },
                { "role": "user", "content": user }
            ]
        });
        let payload = serde_json::to_string(&body)
            .map_err(|e| format!("failed to serialize speaking request: {e}"))?;

        let mut resp = self
            .agent
            .post(&url)
            .header("Authorization", &format!("Bearer {}", self.config.api_key))
            .header("Content-Type", "application/json")
            .send(payload)
            .map_err(|e| format!("speaking grading request failed: {e}"))?;

        let raw_text = resp
            .body_mut()
            .read_to_string()
            .map_err(|e| format!("failed to read speaking response: {e}"))?;
        let raw: serde_json::Value = serde_json::from_str(&raw_text)
            .map_err(|e| format!("failed to parse speaking HTTP response: {e}"))?;
        let content = raw["choices"][0]["message"]["content"]
            .as_str()
            .ok_or_else(|| "speaking response missing choices[0].message.content".to_string())?;

        parse_speaking_feedback_json(content)
    }
}

pub fn submit_speaking_answer<G: SpeakingGrader>(
    store: &Store,
    grader: &G,
    topic: &Topic,
    prompt: &str,
    answer: &str,
    native_lang: &str,
) -> Result<SpeakingFeedback, String> {
    let trimmed = answer.trim();
    if trimmed.is_empty() {
        return Err("answer must not be empty".into());
    }
    let fb = grader.grade_speaking(topic, prompt, trimmed, native_lang)?;
    let summary = format!(
        "Clarity: {} | Words: {} | Grammar: {}",
        fb.clarity, fb.word_choice, fb.grammar
    );
    store.record_output(&NewOutput {
        kind: OutputKind::Speaking,
        card_id: None,
        target_word: Some(topic.label.clone()),
        lang: "en".into(),
        user_text: trimmed.to_string(),
        is_correct: true,
        corrected_text: fb.natural_rewrite.clone(),
        feedback: summary,
    })?;
    Ok(fb)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_embedded_topic_bank_with_35_topics() {
        let bank = TopicBank::load_embedded().expect("load embedded topics.json");
        assert_eq!(bank.topics.len(), 35);

        let edu = bank.find_topic("education").expect("find education");
        assert!(!edu.phrases.is_empty());
        assert!(!edu.short_prompts.is_empty());
        assert!(!edu.long_prompts.is_empty());
        assert!(!edu.discussion_prompts.is_empty());

        let by_id = bank.find_topic("1").expect("find by id");
        assert_eq!(by_id.slug, edu.slug);
    }

    #[test]
    fn enables_topic_phrases_into_fsrs_cards() {
        let bank = TopicBank::load_embedded().unwrap();
        let edu = bank.find_topic("education").unwrap();
        let store = Store::open_in_memory().unwrap();
        let now = 1_700_000_000;

        let created = enable_topic_deck(&store, edu, now).unwrap();
        assert!(created >= edu.phrases.len());

        let due = store.due_cards(now, 10, 60, 10).unwrap();
        assert_eq!(due.len(), 10);
    }

    #[test]
    fn loads_extra_local_topic_pack_like_awl() {
        let mut bank = TopicBank::load_embedded().unwrap();
        let dir = std::env::temp_dir().join("steep_test_topics_awl");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let awl_json = r#"{
            "slug": "awl-1",
            "label": "Academic Word List (Sublist 1)",
            "phrases": [
                {"phrase": "constitute", "kind": "verb", "meaning": "to be or form part of something", "example": "These papers constitute the core reading."}
            ]
        }"#;
        std::fs::write(dir.join("awl.json"), awl_json).unwrap();

        bank.load_extra_dir(&dir);
        let awl = bank.find_topic("awl-1").expect("find extra AWL pack");
        assert_eq!(awl.id, 36);
        assert_eq!(awl.phrases.len(), 1);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn grades_natural_speaking_and_persists_output() {
        struct FakeSpeakingGrader;
        impl SpeakingGrader for FakeSpeakingGrader {
            fn grade_speaking(
                &self,
                _topic: &Topic,
                _prompt: &str,
                _answer: &str,
                _native_lang: &str,
            ) -> Result<SpeakingFeedback, String> {
                Ok(SpeakingFeedback {
                    clarity: "Rõ ý và tự nhiên.".into(),
                    word_choice: "Có thể dùng 'lifelong learning' cho tự nhiên hơn.".into(),
                    grammar: "Đúng thì quá khứ.".into(),
                    suggested_phrases: vec!["lifelong learning".into()],
                    natural_rewrite:
                        "I really enjoyed school because it sparked my love of lifelong learning."
                            .into(),
                })
            }
        }

        let bank = TopicBank::load_embedded().unwrap();
        let edu = bank.find_topic("education").unwrap();
        let store = Store::open_in_memory().unwrap();

        let fb = submit_speaking_answer(
            &store,
            &FakeSpeakingGrader,
            edu,
            &edu.short_prompts[0].prompt,
            "Yes, I liked school a lot.",
            "vi",
        )
        .unwrap();
        assert!(!fb.natural_rewrite.is_empty());

        let saved = store.recent_outputs(5).unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].kind, OutputKind::Speaking);
    }
}
