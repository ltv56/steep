use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::llm::LlmConfig;
use crate::storage::{NewOutput, OutputKind, Store};

const EMBEDDED_IELTS_JSON: &str = include_str!("../data/ielts.json");

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Collocation {
    pub collocation: String,
    pub kind: String,
    pub meaning: String,
    pub example: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SpeakingPrompt {
    pub prompt: String,
    pub sample: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct IeltsTopic {
    pub id: usize,
    pub slug: String,
    pub label: String,
    pub collocations: Vec<Collocation>,
    pub part1: Vec<SpeakingPrompt>,
    pub part2: Vec<SpeakingPrompt>,
    pub part3: Vec<SpeakingPrompt>,
}

impl IeltsTopic {
    pub fn question_count(&self) -> usize {
        self.part1.len() + self.part2.len() + self.part3.len()
    }
}

#[derive(Debug, Clone)]
pub struct IeltsBank {
    pub topics: Vec<IeltsTopic>,
}

impl IeltsBank {
    pub fn load() -> Result<Self, String> {
        let topics: Vec<IeltsTopic> = serde_json::from_str(EMBEDDED_IELTS_JSON)
            .map_err(|e| format!("failed to parse embedded ielts.json: {e}"))?;
        Ok(Self { topics })
    }

    pub fn find_topic(&self, query: &str) -> Option<&IeltsTopic> {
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

    /// Deterministically picks "today's topic" based on UTC day number.
    pub fn daily_topic(&self, unix_ts: i64) -> Option<&IeltsTopic> {
        if self.topics.is_empty() {
            return None;
        }
        let day = unix_ts.div_euclid(86_400) as usize;
        Some(&self.topics[day % self.topics.len()])
    }
}

/// Imports all collocations of `topic` into SQLite `cards` (creating WordToMeaning +
/// Cloze cards idempotently) so they enter the FSRS schedule.
pub fn enable_topic_deck(store: &Store, topic: &IeltsTopic, now: i64) -> Result<usize, String> {
    let mut count = 0usize;
    for c in &topic.collocations {
        let meaning = format!("[{}] {}", c.kind, c.meaning);
        count += store.save_cards_for_word(
            &c.collocation,
            &meaning,
            None,
            Some(&c.example),
            "en",
            now,
        )?;
    }
    Ok(count)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpeakingFeedback {
    pub fluency: String,
    pub lexical: String,
    pub grammar: String,
    pub pronunciation_note: String,
    #[serde(default)]
    pub suggested_collocations: Vec<String>,
    pub natural_rewrite: String,
    #[serde(default)]
    pub estimated_band: Option<String>,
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
        .map_err(|e| format!("invalid IELTS feedback JSON: {e}"))?;
    if parsed.natural_rewrite.trim().is_empty() {
        return Err("LLM returned empty natural_rewrite".into());
    }
    Ok(parsed)
}

pub trait SpeakingGrader {
    fn grade_speaking(
        &self,
        topic: &IeltsTopic,
        part: &str,
        question: &str,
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
        topic: &IeltsTopic,
        part: &str,
        question: &str,
        answer: &str,
        native_lang: &str,
    ) -> Result<SpeakingFeedback, String> {
        let url = format!(
            "{}/chat/completions",
            self.config.api_base.trim_end_matches('/')
        );
        let collocs: Vec<&str> = topic
            .collocations
            .iter()
            .take(12)
            .map(|c| c.collocation.as_str())
            .collect();

        let system = format!(
            "You are a concise IELTS Speaking examiner. Give feedback in '{native_lang}' across 4 criteria \
             (Fluency & Coherence, Lexical Resource, Grammatical Range & Accuracy, Pronunciation note from transcript). \
             Return ONLY valid JSON with keys: fluency, lexical, grammar, pronunciation_note, \
             suggested_collocations (array of 2-3 useful collocations from the topic list), \
             natural_rewrite (improved Band 7.5+ version in English keeping the learner's ideas), \
             estimated_band (string like '6.5')."
        );
        let user = format!(
            "Topic: {} ({part})\nQuestion: {question}\nUseful topic collocations: {}\nLearner answer:\n{answer}",
            topic.label,
            collocs.join(", ")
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
            .map_err(|e| format!("failed to serialize IELTS request: {e}"))?;

        let mut resp = self
            .agent
            .post(&url)
            .header("Authorization", &format!("Bearer {}", self.config.api_key))
            .header("Content-Type", "application/json")
            .send(payload)
            .map_err(|e| format!("IELTS grading request failed: {e}"))?;

        let raw_text = resp
            .body_mut()
            .read_to_string()
            .map_err(|e| format!("failed to read IELTS response: {e}"))?;
        let raw: serde_json::Value = serde_json::from_str(&raw_text)
            .map_err(|e| format!("failed to parse IELTS HTTP response: {e}"))?;
        let content = raw["choices"][0]["message"]["content"]
            .as_str()
            .ok_or_else(|| "IELTS response missing choices[0].message.content".to_string())?;

        parse_speaking_feedback_json(content)
    }
}

pub fn submit_speaking_answer<G: SpeakingGrader>(
    store: &Store,
    grader: &G,
    topic: &IeltsTopic,
    part: &str,
    question: &str,
    answer: &str,
    native_lang: &str,
) -> Result<SpeakingFeedback, String> {
    let trimmed = answer.trim();
    if trimmed.is_empty() {
        return Err("answer must not be empty".into());
    }
    let fb = grader.grade_speaking(topic, part, question, trimmed, native_lang)?;
    let summary = format!(
        "Band: {} | Fluency: {} | Lexical: {} | Grammar: {} | Pron: {}",
        fb.estimated_band.as_deref().unwrap_or("-"),
        fb.fluency,
        fb.lexical,
        fb.grammar,
        fb.pronunciation_note
    );
    store.record_output(&NewOutput {
        kind: OutputKind::IeltsSpeaking,
        card_id: None,
        target_word: Some(format!("IELTS {} ({part})", topic.label)),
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
    fn loads_embedded_ielts_bank_with_35_topics() {
        let bank = IeltsBank::load().expect("load embedded ielts.json");
        assert_eq!(bank.topics.len(), 35);

        let edu = bank.find_topic("education").expect("find education");
        assert!(!edu.collocations.is_empty());
        assert!(!edu.part1.is_empty());
        assert!(!edu.part2.is_empty());
        assert!(!edu.part3.is_empty());

        let by_id = bank.find_topic("1").expect("find by id");
        assert_eq!(by_id.slug, edu.slug);
    }

    #[test]
    fn enables_topic_collocations_into_fsrs_cards() {
        let bank = IeltsBank::load().unwrap();
        let edu = bank.find_topic("education").unwrap();
        let store = Store::open_in_memory().unwrap();
        let now = 1_700_000_000;

        let created = enable_topic_deck(&store, edu, now).unwrap();
        assert!(created >= edu.collocations.len());

        let due = store.due_cards(now, 10, 60, 10).unwrap();
        assert_eq!(due.len(), 10);
    }

    #[test]
    fn parses_speaking_feedback_and_persists_output() {
        struct FakeSpeakingGrader;
        impl SpeakingGrader for FakeSpeakingGrader {
            fn grade_speaking(
                &self,
                _topic: &IeltsTopic,
                _part: &str,
                _question: &str,
                _answer: &str,
                _native_lang: &str,
            ) -> Result<SpeakingFeedback, String> {
                Ok(SpeakingFeedback {
                    fluency: "Mạch lạc, nối ý ổn.".into(),
                    lexical: "Có thể thêm collocation học thuật.".into(),
                    grammar: "Đúng thì quá khứ.".into(),
                    pronunciation_note: "Chú ý nối âm cuối.".into(),
                    suggested_collocations: vec!["lifelong learning".into()],
                    natural_rewrite: "I genuinely enjoyed school because it encouraged lifelong learning.".into(),
                    estimated_band: Some("7.0".into()),
                })
            }
        }

        let bank = IeltsBank::load().unwrap();
        let edu = bank.find_topic("education").unwrap();
        let store = Store::open_in_memory().unwrap();

        let fb = submit_speaking_answer(
            &store,
            &FakeSpeakingGrader,
            edu,
            "Part 1",
            &edu.part1[0].prompt,
            "Yes, I liked school a lot.",
            "vi",
        )
        .unwrap();
        assert_eq!(fb.estimated_band.as_deref(), Some("7.0"));

        let saved = store.recent_outputs(5).unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].kind, OutputKind::IeltsSpeaking);
    }
}
