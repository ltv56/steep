use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::llm::LlmConfig;
use crate::storage::{NewOutput, OutputKind, Store};

pub const DEFAULT_OUTPUT_MIN_REPS: i64 = 2;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputFeedback {
    pub is_correct: bool,
    pub natural_version: String,
    pub explanation: String,
}

pub trait OutputGrader {
    fn grade_sentence(
        &self,
        target_word: &str,
        meaning: Option<&str>,
        user_sentence: &str,
        lang: &str,
        native_lang: &str,
    ) -> Result<OutputFeedback, String>;

    fn grade_journal(
        &self,
        entry: &str,
        lang: &str,
        native_lang: &str,
    ) -> Result<OutputFeedback, String>;
}

pub struct OpenAiCompatGrader {
    config: LlmConfig,
    agent: ureq::Agent,
}

impl OpenAiCompatGrader {
    pub fn new(config: LlmConfig) -> Self {
        let timeout = Duration::from_secs(config.timeout_secs.max(3));
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(timeout))
            .build()
            .into();
        Self { config, agent }
    }

    fn call(&self, system_prompt: &str, user_prompt: &str) -> Result<OutputFeedback, String> {
        let url = format!(
            "{}/chat/completions",
            self.config.api_base.trim_end_matches('/')
        );
        let body = json!({
            "model": self.config.model,
            "temperature": 0.2,
            "response_format": { "type": "json_object" },
            "messages": [
                { "role": "system", "content": system_prompt },
                { "role": "user", "content": user_prompt }
            ]
        });
        let payload = serde_json::to_string(&body)
            .map_err(|e| format!("failed to serialize grader request: {e}"))?;

        let mut resp = self
            .agent
            .post(&url)
            .header("Authorization", &format!("Bearer {}", self.config.api_key))
            .header("Content-Type", "application/json")
            .send(payload)
            .map_err(|e| format!("LLM grading request failed: {e}"))?;

        let raw_text = resp
            .body_mut()
            .read_to_string()
            .map_err(|e| format!("failed to read grader response: {e}"))?;
        let raw: serde_json::Value = serde_json::from_str(&raw_text)
            .map_err(|e| format!("failed to parse grader HTTP response: {e}"))?;
        let content = raw["choices"][0]["message"]["content"]
            .as_str()
            .ok_or_else(|| "grader response missing choices[0].message.content".to_string())?;

        parse_feedback_json(content)
    }
}

impl OutputGrader for OpenAiCompatGrader {
    fn grade_sentence(
        &self,
        target_word: &str,
        meaning: Option<&str>,
        user_sentence: &str,
        lang: &str,
        native_lang: &str,
    ) -> Result<OutputFeedback, String> {
        let system = format!(
            "You are a concise language coach grading a learner's sentence in '{lang}'. \
             Explain in '{native_lang}'. Return ONLY valid JSON with keys: \
             is_correct (boolean: true if the target word is used with the right meaning and grammar is acceptable), \
             natural_version (string: a natural, idiomatic version of the learner's sentence in '{lang}'), \
             explanation (string: 1-2 short sentences in '{native_lang}' explaining what is good or what to fix)."
        );
        let meaning_hint = meaning.unwrap_or("(no gloss provided)");
        let user = format!(
            "Target word: {target_word}\nExpected meaning: {meaning_hint}\nLearner sentence: {user_sentence}"
        );
        self.call(&system, &user)
    }

    fn grade_journal(
        &self,
        entry: &str,
        lang: &str,
        native_lang: &str,
    ) -> Result<OutputFeedback, String> {
        let system = format!(
            "You are a concise language coach reviewing a short 3-sentence daily journal written in '{lang}'. \
             Explain in '{native_lang}'. Return ONLY valid JSON with keys: \
             is_correct (boolean: true if clear and mostly grammatical), \
             natural_version (string: a natural, lightly edited version in '{lang}' keeping the learner's voice), \
             explanation (string: 1-3 short bullet points or sentences in '{native_lang}' highlighting key fixes)."
        );
        let user = format!("Journal entry:\n{entry}");
        self.call(&system, &user)
    }
}

pub fn parse_feedback_json(raw: &str) -> Result<OutputFeedback, String> {
    let trimmed = raw.trim();
    let unwrapped = if let Some(rest) = trimmed.strip_prefix("```") {
        let body = rest.split_once('\n').map(|(_, b)| b).unwrap_or(rest);
        body.trim().strip_suffix("```").unwrap_or(body).trim()
    } else {
        trimmed
    };
    let parsed: OutputFeedback =
        serde_json::from_str(unwrapped).map_err(|e| format!("invalid feedback JSON: {e}"))?;
    if parsed.natural_version.trim().is_empty() {
        return Err("LLM returned empty natural_version".into());
    }
    Ok(parsed)
}

pub struct OutputService<'a, G: OutputGrader> {
    store: &'a Store,
    grader: &'a G,
    native_lang: String,
}

impl<'a, G: OutputGrader> OutputService<'a, G> {
    pub fn new(store: &'a Store, grader: &'a G, native_lang: impl Into<String>) -> Self {
        Self {
            store,
            grader,
            native_lang: native_lang.into(),
        }
    }

    pub fn submit_sentence(
        &self,
        card_id: Option<i64>,
        target_word: &str,
        meaning: Option<&str>,
        user_sentence: &str,
        lang: &str,
    ) -> Result<OutputFeedback, String> {
        let trimmed = user_sentence.trim();
        if trimmed.is_empty() {
            return Err("sentence must not be empty".into());
        }
        let fb =
            self.grader
                .grade_sentence(target_word, meaning, trimmed, lang, &self.native_lang)?;
        self.store.record_output(&NewOutput {
            kind: OutputKind::Sentence,
            card_id,
            target_word: Some(target_word.trim().to_string()),
            lang: lang.to_string(),
            user_text: trimmed.to_string(),
            is_correct: fb.is_correct,
            corrected_text: fb.natural_version.clone(),
            feedback: fb.explanation.clone(),
        })?;
        Ok(fb)
    }

    pub fn submit_journal(&self, entry: &str, lang: &str) -> Result<OutputFeedback, String> {
        let trimmed = entry.trim();
        if trimmed.is_empty() {
            return Err("journal entry must not be empty".into());
        }
        let fb = self
            .grader
            .grade_journal(trimmed, lang, &self.native_lang)?;
        self.store.record_output(&NewOutput {
            kind: OutputKind::Journal,
            card_id: None,
            target_word: None,
            lang: lang.to_string(),
            user_text: trimmed.to_string(),
            is_correct: fb.is_correct,
            corrected_text: fb.natural_version.clone(),
            feedback: fb.explanation.clone(),
        })?;
        Ok(fb)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeGrader;

    impl OutputGrader for FakeGrader {
        fn grade_sentence(
            &self,
            _target_word: &str,
            _meaning: Option<&str>,
            _user_sentence: &str,
            _lang: &str,
            _native_lang: &str,
        ) -> Result<OutputFeedback, String> {
            Ok(OutputFeedback {
                is_correct: true,
                natural_version: "Smartphones are ubiquitous nowadays.".into(),
                explanation: "Dùng đúng nghĩa, thay 'today' bằng 'nowadays' nghe tự nhiên hơn."
                    .into(),
            })
        }

        fn grade_journal(
            &self,
            _entry: &str,
            _lang: &str,
            _native_lang: &str,
        ) -> Result<OutputFeedback, String> {
            Ok(OutputFeedback {
                is_correct: true,
                natural_version: "Today I built a lightweight app. It felt calm. Now I am resting."
                    .into(),
                explanation: "Rõ ý, đúng thì quá khứ.".into(),
            })
        }
    }

    #[test]
    fn parses_fenced_feedback_json_and_rejects_empty_rewrite() {
        let raw = "```json\n{\"is_correct\":true,\"natural_version\":\"Good sentence.\",\"explanation\":\"Ổn.\"}\n```";
        let fb = parse_feedback_json(raw).unwrap();
        assert!(fb.is_correct);
        assert_eq!(fb.natural_version, "Good sentence.");

        assert!(
            parse_feedback_json(r#"{"is_correct":false,"natural_version":" ","explanation":"x"}"#)
                .is_err()
        );
    }

    #[test]
    fn grades_and_persists_sentence_and_journal_outputs() {
        let store = Store::open_in_memory().unwrap();
        let svc = OutputService::new(&store, &FakeGrader, "vi");

        let fb1 = svc
            .submit_sentence(
                None,
                "ubiquitous",
                Some("có mặt ở khắp nơi"),
                "Smartphones are ubiquitous today.",
                "en",
            )
            .unwrap();
        assert!(fb1.is_correct);

        let fb2 = svc
            .submit_journal("Today I build app. It calm. Now rest.", "en")
            .unwrap();
        assert!(fb2.is_correct);

        let rows = store.recent_outputs(10).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].kind, OutputKind::Journal);
        assert_eq!(rows[1].kind, OutputKind::Sentence);
        assert_eq!(rows[1].target_word.as_deref(), Some("ubiquitous"));
    }
}
