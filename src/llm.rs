use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::capture::{CaptureSource, clean_selection, is_sentence, not_lookup};
use crate::chinese::{Cedict, contains_cjk};
use crate::dict::LocalDict;
use crate::storage::{NewLookup, Store, default_data_dir};
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LookupResult {
    /// For a sentence this is the one phrase worth learning, or empty.
    #[serde(default)]
    pub headword: String,
    #[serde(default)]
    pub meaning: String,
    #[serde(default)]
    pub ipa: Option<String>,
    #[serde(default)]
    pub examples: Vec<String>,
    #[serde(default)]
    pub sentence_translation: Option<String>,
    /// `word`, `sentence` or `none`, as the model judged the input.
    #[serde(default)]
    pub kind: Option<String>,
    /// The selected sentence, kept so a saved phrase gets it as context.
    #[serde(skip)]
    pub source_sentence: Option<String>,
    /// The sentence around a selected word or phrase.
    #[serde(skip)]
    pub context_sentence: Option<String>,
    /// The dictionary's meanings one by one, so one of them can be saved. Never from a model.
    #[serde(skip)]
    pub senses: Vec<String>,
}

impl LookupResult {
    pub fn is_sentence_result(&self) -> bool {
        self.kind.as_deref() == Some("sentence")
    }

    /// The meanings the popup saves one at a time. A single one is saved as `meaning`.
    pub fn pickable_senses(&self) -> &[String] {
        if self.senses.len() < 2 {
            return &[];
        }
        &self.senses
    }

    /// What to save for the `row`th of `pickable_senses`. Without any, the result itself.
    pub fn picked(&self, row: usize) -> LookupResult {
        let Some(sense) = self.pickable_senses().get(row) else {
            return self.clone();
        };
        LookupResult {
            meaning: sense.clone(),
            // A dictionary example may belong to another sense.
            examples: Vec::new(),
            senses: Vec::new(),
            ..self.clone()
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct LlmConfig {
    #[serde(default)]
    pub api_base: String,
    #[serde(default)]
    pub api_key: String,
    #[serde(default)]
    pub model: String,
    #[serde(default = "default_target_lang")]
    pub target_lang: String,
    #[serde(default = "default_timeout_secs")]
    pub timeout_secs: u64,
    #[serde(default)]
    pub offline_only: bool,
}

fn default_target_lang() -> String {
    "vi".into()
}

fn default_timeout_secs() -> u64 {
    15
}

pub fn default_config_path() -> PathBuf {
    default_data_dir().join("config.json")
}

/// What "Cài đặt" opens when there is no config yet.
pub const CONFIG_TEMPLATE: &str = r#"{
  "api_base": "https://api.deepseek.com/v1",
  "api_key": "",
  "model": "deepseek-flash",
  "target_lang": "vi"
}
"#;

impl LlmConfig {
    /// Loads LLM config from environment variables first, falling back to
    /// `%LOCALAPPDATA%\steep\config.json`.
    pub fn load() -> Result<Self, String> {
        if let Some(cfg) = Self::from_env() {
            return Ok(cfg);
        }
        let path = default_config_path();
        Self::load_file(&path)?.ok_or_else(|| {
            format!(
                "No LLM API key configured. Set STEEP_API_KEY (or GEMINI_API_KEY / OPENAI_API_KEY) or put api_key in {}",
                path.display()
            )
        })
    }

    /// Like `load`, but having no key yet is not an error. A broken file still is.
    pub fn load_optional() -> Result<Option<Self>, String> {
        match Self::from_env() {
            Some(cfg) => Ok(Some(cfg)),
            None => Self::load_file(&default_config_path()),
        }
    }

    fn load_file(path: &std::path::Path) -> Result<Option<Self>, String> {
        if !path.exists() {
            return Ok(None);
        }
        let raw = std::fs::read_to_string(path)
            .map_err(|e| format!("failed to read {}: {e}", path.display()))?;
        // Notepad may save with a byte order mark.
        let cfg: LlmConfig = serde_json::from_str(raw.trim_start_matches('\u{feff}'))
            .map_err(|e| format!("invalid {}: {e}", path.display()))?;
        let usable = cfg.offline_only || !cfg.api_key.trim().is_empty();
        Ok(usable.then_some(cfg))
    }

    fn from_env() -> Option<Self> {
        let target_lang =
            std::env::var("STEEP_TARGET_LANG").unwrap_or_else(|_| default_target_lang());
        let offline_only = std::env::var("STEEP_OFFLINE")
            .ok()
            .is_some_and(|v| matches!(v.trim(), "1" | "true" | "TRUE"));

        if offline_only {
            return Some(Self {
                api_base: String::new(),
                api_key: String::new(),
                model: String::new(),
                target_lang,
                timeout_secs: default_timeout_secs(),
                offline_only: true,
            });
        }

        if let Ok(key) = non_empty_env("STEEP_API_KEY") {
            let api_base = non_empty_env("STEEP_API_BASE")
                .unwrap_or_else(|_| "https://api.openai.com/v1".into());
            let model = non_empty_env("STEEP_MODEL").unwrap_or_else(|_| "gpt-6-luna".into());
            return Some(Self {
                api_base,
                api_key: key,
                model,
                target_lang,
                timeout_secs: default_timeout_secs(),
                offline_only: false,
            });
        }

        if let Ok(key) = non_empty_env("GEMINI_API_KEY") {
            let api_base = non_empty_env("STEEP_API_BASE").unwrap_or_else(|_| {
                "https://generativelanguage.googleapis.com/v1beta/openai".into()
            });
            let model =
                non_empty_env("STEEP_MODEL").unwrap_or_else(|_| "gemini-3.5-flash-lite".into());
            return Some(Self {
                api_base,
                api_key: key,
                model,
                target_lang,
                timeout_secs: default_timeout_secs(),
                offline_only: false,
            });
        }

        if let Ok(key) = non_empty_env("OPENAI_API_KEY") {
            let api_base = non_empty_env("STEEP_API_BASE")
                .unwrap_or_else(|_| "https://api.openai.com/v1".into());
            let model = non_empty_env("STEEP_MODEL").unwrap_or_else(|_| "gpt-6-luna".into());
            return Some(Self {
                api_base,
                api_key: key,
                model,
                target_lang,
                timeout_secs: default_timeout_secs(),
                offline_only: false,
            });
        }

        None
    }
}

fn non_empty_env(name: &str) -> Result<String, ()> {
    std::env::var(name)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or(())
}

pub trait LookupBackend {
    fn lookup(
        &self,
        text: &str,
        context: Option<&str>,
        target_lang: &str,
    ) -> Result<LookupResult, String>;
}

pub(crate) fn http_agent(timeout: Duration) -> ureq::Agent {
    // ureq never picks native-tls unless it is named here.
    let tls = TlsConfig::builder()
        .provider(TlsProvider::NativeTls)
        .root_certs(RootCerts::PlatformVerifier)
        .build();
    ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .tls_config(tls)
        .build()
        .into()
}

/// Posts a chat request and returns the answer's text. Some services refuse the optional
/// settings (Claude takes neither), so a 400 is tried once more without them.
pub fn chat_content(
    agent: &ureq::Agent,
    api_base: &str,
    api_key: &str,
    mut body: serde_json::Value,
) -> Result<String, String> {
    let url = format!("{}/chat/completions", api_base.trim_end_matches('/'));
    let send = |body: &serde_json::Value| {
        agent
            .post(&url)
            .header("Authorization", &format!("Bearer {api_key}"))
            .header("Content-Type", "application/json")
            .send(body.to_string())
    };
    let mut response = match send(&body) {
        Err(ureq::Error::StatusCode(400)) => {
            if let Some(fields) = body.as_object_mut() {
                fields.remove("temperature");
                fields.remove("response_format");
            }
            send(&body)
        }
        first => first,
    }
    .map_err(|e| request_error(e, body["model"].as_str().unwrap_or_default()))?;

    let text = response
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("failed to read LLM HTTP response: {e}"))?;
    let raw: serde_json::Value = serde_json::from_str(&text)
        .map_err(|e| format!("failed to parse LLM HTTP response: {e}"))?;
    raw["choices"][0]["message"]["content"]
        .as_str()
        .map(str::to_string)
        .ok_or_else(|| "LLM response missing choices[0].message.content".to_string())
}

/// A plain `http://` address on this machine, such as a local model server.
fn is_local(api_base: &str) -> bool {
    api_base.strip_prefix("http://").is_some_and(|rest| {
        let host = rest.split(['/', ':']).next().unwrap_or_default();
        host == "localhost" || host == "127.0.0.1"
    })
}

/// Says what to check when the service turns a request down.
fn request_error(error: ureq::Error, model: &str) -> String {
    match error {
        ureq::Error::StatusCode(code @ (401 | 403)) => {
            format!(
                "Dịch vụ không nhận API key (HTTP {code}). Kiểm tra key trong Thiết lập ở khay."
            )
        }
        // Gemini says 400 for a wrong key too.
        ureq::Error::StatusCode(400) => format!(
            "Dịch vụ từ chối (HTTP 400). Kiểm tra API key và model \"{model}\" trong Thiết lập ở khay."
        ),
        ureq::Error::StatusCode(404) => format!(
            "Dịch vụ từ chối (HTTP 404). Có thể model \"{model}\" không còn dùng được: \
             đổi tên model trong Thiết lập ở khay."
        ),
        other => format!("LLM request failed: {other}"),
    }
}

/// Writes the key with the service it belongs to, so it is never sent to another one.
/// Other settings in the file stay.
pub fn save_key(
    path: &std::path::Path,
    api_base: &str,
    api_key: &str,
    model: &str,
) -> Result<(), String> {
    let (api_base, api_key, model) = (api_base.trim(), api_key.trim(), model.trim());
    if api_key.is_empty() || api_key.contains(char::is_whitespace) {
        return Err("API key trống hoặc có khoảng trắng.".into());
    }
    if !api_base.starts_with("https://") && !is_local(api_base) {
        return Err("Địa chỉ API phải bắt đầu bằng https://".into());
    }
    if model.is_empty() {
        return Err("Chưa có tên model.".into());
    }
    let text = if path.exists() {
        std::fs::read_to_string(path)
            .map_err(|e| format!("không đọc được {}: {e}", path.display()))?
    } else {
        CONFIG_TEMPLATE.to_string()
    };
    let mut config: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(text.trim_start_matches('\u{feff}'))
            .map_err(|e| format!("{} đang bị lỗi, hãy sửa file: {e}", path.display()))?;
    config.insert("api_base".into(), api_base.into());
    config.insert("api_key".into(), api_key.into());
    config.insert("model".into(), model.into());
    let text = serde_json::to_string_pretty(&config).map_err(|e| e.to_string())?;
    path.parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| {
            let part = path.with_extension("json.part");
            std::fs::write(&part, text)?;
            std::fs::rename(&part, path)
        })
        .map_err(|e| format!("không ghi được {}: {e}", path.display()))
}

pub struct OpenAiCompatClient {
    config: LlmConfig,
    agent: ureq::Agent,
}

impl OpenAiCompatClient {
    pub fn new(config: LlmConfig) -> Self {
        let timeout = Duration::from_secs(config.timeout_secs.max(3));
        let agent = http_agent(timeout);
        Self { config, agent }
    }
}

impl LookupBackend for OpenAiCompatClient {
    fn lookup(
        &self,
        text: &str,
        context: Option<&str>,
        target_lang: &str,
    ) -> Result<LookupResult, String> {
        let translate_whole = is_sentence(text) || context.is_some();

        let system_prompt = format!(
            "You are a concise dictionary assistant for a learner whose native language is '{target_lang}'. \
             First set `kind`: 'sentence' if the selected text is a sentence, clause or passage; \
             'word' if it is a word, phrase, idiom or short fragment; 'none' if it is not natural language to learn. \
             For 'sentence', translate the whole text in `sentence_translation`, and set `headword` to the one \
             phrasal verb, idiom, collocation or harder word in it most worth learning (base form), \
             with its `meaning` and `ipa`; leave `headword` and `meaning` empty if nothing stands out. \
             If the selected word is part of a phrasal verb, idiom, or fixed multi-word collocation in the context sentence \
             (e.g. 'put' inside 'put up with', or 'call' inside 'call it a day'), set `headword` to that full canonical multi-word chunk \
             in base/lemma form rather than the isolated word. \
             Return ONLY valid JSON with keys: \
             kind (string), headword (string), meaning (short natural meaning in '{target_lang}' matching context), \
             ipa (string or null; IPA for English, tone-marked pinyin like 'xué xí' for Chinese), \
             examples (array of 1-2 short natural example sentences in the source language), \
             sentence_translation (string or null; fill if input is a sentence or context sentence is given)."
        );

        let user_prompt = match context {
            Some(ctx) => format!(
                "Text: {text}\nContext sentence: {ctx}\nTranslate sentence: {translate_whole}"
            ),
            None => format!("Text: {text}\nTranslate sentence: {translate_whole}"),
        };

        let body = json!({
            "model": self.config.model,
            "temperature": 0.1,
            "response_format": { "type": "json_object" },
            "messages": [
                { "role": "system", "content": system_prompt },
                { "role": "user", "content": user_prompt }
            ]
        });

        let content = chat_content(
            &self.agent,
            &self.config.api_base,
            &self.config.api_key,
            body,
        )?;
        parse_llm_json(&content)
    }
}

pub fn cache_key(text: &str, context: Option<&str>, target_lang: &str) -> String {
    // Case is kept: "Polish" and "polish" need different answers.
    let norm = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let t = norm(text);
    let c = context.map(norm).unwrap_or_default();
    let lang = target_lang.trim().to_lowercase();
    // The version drops answers cached under an older prompt.
    format!("v2|{lang}|{t}|{c}")
}

pub fn parse_llm_json(raw: &str) -> Result<LookupResult, String> {
    let trimmed = raw.trim();
    let unwrapped = if let Some(rest) = trimmed.strip_prefix("```") {
        let without_lang = rest.split_once('\n').map(|(_, body)| body).unwrap_or(rest);
        without_lang
            .trim()
            .strip_suffix("```")
            .unwrap_or(without_lang)
            .trim()
    } else {
        trimmed
    };

    let mut parsed: LookupResult =
        serde_json::from_str(unwrapped).map_err(|e| format!("invalid lookup JSON: {e}"))?;
    match parsed.kind.as_deref() {
        Some("none") => {}
        Some("sentence") => {
            if parsed
                .sentence_translation
                .as_deref()
                .is_none_or(|t| t.trim().is_empty())
            {
                return Err("LLM returned no translation".into());
            }
            if parsed.headword.trim().is_empty() || parsed.meaning.trim().is_empty() {
                parsed.headword.clear();
                parsed.meaning.clear();
                parsed.ipa = None;
            }
        }
        _ if parsed.meaning.trim().is_empty() => return Err("LLM returned empty meaning".into()),
        _ if parsed.headword.trim().is_empty() => return Err("LLM returned empty headword".into()),
        _ => {}
    }
    Ok(parsed)
}

fn finish_result(mut result: LookupResult, text: &str) -> Result<LookupResult, String> {
    if result.kind.as_deref() == Some("none") {
        return Err("Đây không phải từ hay câu, không có gì để tra.".into());
    }
    if result.kind.is_none() && is_sentence(text) && result.sentence_translation.is_some() {
        result.kind = Some("sentence".into());
    }
    if result.is_sentence_result() {
        result.source_sentence = Some(text.to_string());
    }
    Ok(result)
}

/// What history keeps as the meaning of a lookup.
fn history_meaning(result: &LookupResult) -> String {
    match &result.sentence_translation {
        Some(translation) if result.is_sentence_result() => translation.clone(),
        _ => result.meaning.clone(),
    }
}

pub struct LookupService<'a, B: LookupBackend> {
    store: &'a Store,
    backend: &'a B,
    target_lang: String,
}

impl<'a, B: LookupBackend> LookupService<'a, B> {
    pub fn new(store: &'a Store, backend: &'a B, target_lang: impl Into<String>) -> Self {
        Self {
            store,
            backend,
            target_lang: target_lang.into(),
        }
    }

    pub fn lookup(
        &self,
        text: &str,
        context: Option<&str>,
        source: &CaptureSource,
    ) -> Result<(LookupResult, bool), String> {
        let cleaned = clean_selection(text).ok_or_else(|| "selection is empty".to_string())?;
        let cleaned_ctx = context.and_then(clean_selection);
        if let Some(reason) = not_lookup(&cleaned, &self.target_lang) {
            return Err(reason.into());
        }
        let key = cache_key(&cleaned, cleaned_ctx.as_deref(), &self.target_lang);

        let cached = self
            .store
            .get_cached(&key)?
            .and_then(|json| parse_llm_json(&json).ok());
        let from_cache = cached.is_some();
        let result = match cached {
            Some(parsed) => parsed,
            None => {
                let fresh =
                    self.backend
                        .lookup(&cleaned, cleaned_ctx.as_deref(), &self.target_lang)?;
                // A wrong `none` must not stick to a real word.
                if fresh.kind.as_deref() != Some("none")
                    && let Ok(serialized) = serde_json::to_string(&fresh)
                {
                    let _ = self.store.put_cached(&key, &serialized);
                }
                fresh
            }
        };

        let result = finish_result(result, &cleaned)?;
        let lang = if contains_cjk(&cleaned) { "zh" } else { "en" };
        self.store.record_lookup(&NewLookup {
            query: cleaned,
            context: cleaned_ctx,
            lang: lang.into(),
            app_name: source.app_name.clone(),
            window_title: source.window_title.clone(),
            source_url: source.source_url.clone(),
            meaning: history_meaning(&result),
            ipa: result.ipa.clone(),
            examples: result.examples.clone(),
            sentence_translation: result.sentence_translation.clone(),
        })?;

        Ok((result, from_cache))
    }
}

const NOT_SET_UP: &str = "Chưa tra được: chưa có API key, và từ điển trên máy chưa có từ này.\n\
    Bấm chuột phải biểu tượng steep ở khay: \"Thiết lập (API key, từ điển)\".";

/// Executes a lookup under strict offline policy: when `offline_only` is true,
/// `backend` is never called (only local dictionaries or SQLite cache are used).
#[allow(clippy::too_many_arguments)]
pub fn lookup_with_policy<B: LookupBackend>(
    store: &Store,
    backend: Option<&B>,
    cedict: Option<&Cedict>,
    local_dict: Option<&LocalDict>,
    offline_only: bool,
    text: &str,
    context: Option<&str>,
    source: &CaptureSource,
    target_lang: &str,
) -> Result<(LookupResult, bool), String> {
    let cleaned = clean_selection(text).ok_or_else(|| "selection is empty".to_string())?;

    if let Some(reason) = not_lookup(&cleaned, target_lang) {
        return Err(reason.into());
    }

    // The context is checked like the selection: it is sent and saved too.
    let context = context
        .and_then(clean_selection)
        .filter(|c| *c != cleaned && not_lookup(c, target_lang).is_none());

    let (mut result, from_cache) = find_answer(
        store,
        backend,
        cedict,
        local_dict,
        offline_only,
        &cleaned,
        context.as_deref(),
        source,
        target_lang,
    )?;
    if !result.is_sentence_result() {
        result.context_sentence = context;
    }
    Ok((result, from_cache))
}

/// Asks the model, the dictionaries and the cache in the order the mode allows.
#[allow(clippy::too_many_arguments)]
fn find_answer<B: LookupBackend>(
    store: &Store,
    backend: Option<&B>,
    cedict: Option<&Cedict>,
    local_dict: Option<&LocalDict>,
    offline_only: bool,
    cleaned: &str,
    context: Option<&str>,
    source: &CaptureSource,
    target_lang: &str,
) -> Result<(LookupResult, bool), String> {
    let lookup_local = |q: &str| -> Option<LookupResult> {
        if let Some(dict) = cedict
            && let Some(off) = dict.lookup_offline(q)
        {
            return Some(off);
        }
        if let Some(ld) = local_dict
            && let Some(off) = ld.lookup(q)
        {
            return Some(off);
        }
        None
    };

    if offline_only {
        if let Some(off) = lookup_local(cleaned) {
            record_offline_entry(store, cleaned, context, source, &off)?;
            return Ok((off, true));
        }
        let cleaned_ctx = context.and_then(clean_selection);
        let key = cache_key(cleaned, cleaned_ctx.as_deref(), target_lang);
        if let Some(cached_json) = store.get_cached(&key)?
            && let Ok(parsed) = parse_llm_json(&cached_json)
        {
            let parsed = finish_result(parsed, cleaned)?;
            record_offline_entry(store, cleaned, context, source, &parsed)?;
            return Ok((parsed, true));
        }
        if is_sentence(cleaned) {
            return Err(
                "Dịch cả câu cần bật mạng.\nTắt \"Chế độ offline\" trong menu khay rồi tra lại."
                    .into(),
            );
        }
        return Err(format!(
            "Đang offline và từ điển trên máy chưa có '{cleaned}'."
        ));
    }

    if let Some(b) = backend {
        let svc = LookupService::new(store, b, target_lang);
        match svc.lookup(cleaned, context, source) {
            Ok(ok) => return Ok(ok),
            Err(llm_err) => {
                if let Some(off) = lookup_local(cleaned) {
                    let _ = record_offline_entry(store, cleaned, context, source, &off);
                    return Ok((off, true));
                }
                return Err(llm_err);
            }
        }
    }

    if let Some(off) = lookup_local(cleaned) {
        record_offline_entry(store, cleaned, context, source, &off)?;
        return Ok((off, true));
    }

    if is_sentence(cleaned) {
        return Err(
            "Dịch cả câu cần API key.\nBạn vẫn tra được từng từ bằng từ điển offline.".into(),
        );
    }
    Err(NOT_SET_UP.into())
}

fn record_offline_entry(
    store: &Store,
    cleaned_query: &str,
    context: Option<&str>,
    source: &CaptureSource,
    res: &LookupResult,
) -> Result<i64, String> {
    store.record_lookup(&NewLookup {
        query: cleaned_query.to_string(),
        context: context.and_then(clean_selection),
        lang: if contains_cjk(cleaned_query) {
            "zh"
        } else {
            "en"
        }
        .into(),
        app_name: source.app_name.clone(),
        window_title: source.window_title.clone(),
        source_url: source.source_url.clone(),
        meaning: history_meaning(res),
        ipa: res.ipa.clone(),
        examples: res.examples.clone(),
        sentence_translation: res.sentence_translation.clone(),
    })
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    struct FakeBackend {
        calls: Cell<usize>,
    }

    impl LookupBackend for FakeBackend {
        fn lookup(
            &self,
            text: &str,
            context: Option<&str>,
            _target_lang: &str,
        ) -> Result<LookupResult, String> {
            self.calls.set(self.calls.get() + 1);
            Ok(LookupResult {
                headword: text.to_lowercase(),
                meaning: "nghĩa mẫu".into(),
                ipa: Some("/ˈsæm.pəl/".into()),
                examples: vec!["This is a sample.".into()],
                sentence_translation: context.map(|_| "Dịch câu mẫu.".into()),
                kind: None,
                source_sentence: None,
                context_sentence: None,
                senses: Vec::new(),
            })
        }
    }

    fn with_senses(senses: &[&str]) -> LookupResult {
        LookupResult {
            headword: "run".into(),
            meaning: senses.join("; "),
            ipa: None,
            examples: vec!["at a run".into()],
            sentence_translation: None,
            kind: None,
            source_sentence: None,
            context_sentence: Some("They run a shop.".into()),
            senses: senses.iter().map(|s| s.to_string()).collect(),
        }
    }

    #[test]
    fn a_picked_sense_is_saved_without_the_dictionary_example() {
        let result = with_senses(&["chạy", "điều hành"]);
        assert_eq!(result.pickable_senses(), ["chạy", "điều hành"]);

        let picked = result.picked(1);
        assert_eq!(picked.meaning, "điều hành");
        // The example may belong to another sense.
        assert!(picked.examples.is_empty());
        assert_eq!(picked.context_sentence.as_deref(), Some("They run a shop."));
    }

    #[test]
    fn a_single_sense_or_a_model_answer_is_saved_whole() {
        let single = with_senses(&["chạy"]);
        assert!(single.pickable_senses().is_empty());
        assert_eq!(single.picked(0), single);

        let json = r#"{"headword":"run","meaning":"chạy","senses":["a","b"]}"#;
        let model: LookupResult = serde_json::from_str(json).unwrap();
        assert!(model.senses.is_empty());
    }

    #[test]
    fn a_config_without_a_key_is_not_an_error_but_a_broken_one_is() {
        let dir = std::env::temp_dir().join(format!("steep-config-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        let load = |text: &str| {
            std::fs::write(&path, text).unwrap();
            LlmConfig::load_file(&path)
        };
        assert!(
            LlmConfig::load_file(&dir.join("absent.json"))
                .unwrap()
                .is_none()
        );
        assert!(load(CONFIG_TEMPLATE).unwrap().is_none());
        let filled = CONFIG_TEMPLATE.replace("\"api_key\": \"\"", "\"api_key\": \"k\"");
        let cfg = load(&format!("\u{feff}{filled}")).unwrap().unwrap();
        assert_eq!(cfg.api_key, "k");
        assert!(load("{ not json").is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Answers each request on a local port with the next status, and keeps the bodies.
    fn fake_server(statuses: &'static [u16]) -> (String, std::thread::JoinHandle<Vec<String>>) {
        use std::io::{BufRead, BufReader, Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/v1", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            statuses
                .iter()
                .map(|status| {
                    let (stream, _) = listener.accept().unwrap();
                    let mut reader = BufReader::new(stream);
                    let mut length = 0;
                    loop {
                        let mut line = String::new();
                        reader.read_line(&mut line).unwrap();
                        if line == "\r\n" {
                            break;
                        }
                        if let Some((name, value)) = line.split_once(':')
                            && name.eq_ignore_ascii_case("content-length")
                        {
                            length = value.trim().parse().unwrap();
                        }
                    }
                    let mut body = vec![0; length];
                    reader.read_exact(&mut body).unwrap();
                    let reply = r#"{"choices":[{"message":{"content":"ok"}}]}"#;
                    write!(
                        reader.into_inner(),
                        "HTTP/1.1 {status} x\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                        reply.len()
                    )
                    .unwrap();
                    String::from_utf8(body).unwrap()
                })
                .collect()
        });
        (base, server)
    }

    #[test]
    fn a_service_that_refuses_the_extras_gets_a_plain_request() {
        let body = json!({"model": "m", "temperature": 0.1, "response_format": {}});
        let agent = http_agent(Duration::from_secs(5));

        let (base, server) = fake_server(&[400, 200]);
        assert_eq!(
            chat_content(&agent, &base, "k", body.clone()).unwrap(),
            "ok"
        );
        let sent = server.join().unwrap();
        assert!(sent[0].contains("temperature") && sent[0].contains("response_format"));
        assert!(!sent[1].contains("temperature") && !sent[1].contains("response_format"));

        // A wrong key is not retried, and the message says what to check.
        let (base, server) = fake_server(&[401]);
        let error = chat_content(&agent, &base, "k", body.clone()).unwrap_err();
        assert!(
            error.contains("401") && error.contains("API key"),
            "{error}"
        );
        server.join().unwrap();

        // Gemini answers a wrong key with 400, so that message has to name both.
        let (base, server) = fake_server(&[400, 400]);
        let error = chat_content(&agent, &base, "k", body.clone()).unwrap_err();
        assert!(
            error.contains("API key") && error.contains("model \"m\""),
            "{error}"
        );
        server.join().unwrap();

        // A retired model is refused twice; the message names it.
        let (base, server) = fake_server(&[404]);
        let error = chat_content(&agent, &base, "k", body).unwrap_err();
        assert!(
            error.contains("404") && error.contains("model \"m\""),
            "{error}"
        );
        server.join().unwrap();
    }

    #[test]
    fn saving_a_key_points_at_its_own_service_and_keeps_the_rest() {
        let dir = std::env::temp_dir().join(format!("steep-save-key-{}", std::process::id()));
        let path = dir.join("config.json");
        let _ = std::fs::remove_dir_all(&dir);
        let load = || LlmConfig::load_file(&path).unwrap().unwrap();

        save_key(&path, "https://a.example/v1", " key-a ", "model-a").unwrap();
        let cfg = load();
        assert_eq!(
            (cfg.api_base.as_str(), cfg.api_key.as_str()),
            ("https://a.example/v1", "key-a")
        );
        assert_eq!(cfg.model, "model-a");

        std::fs::write(
            &path,
            r#"{"api_key":"old","target_lang":"en","timeout_secs":40}"#,
        )
        .unwrap();
        save_key(&path, "https://b.example/v1", "key-b", "model-b").unwrap();
        let cfg = load();
        assert_eq!(
            (cfg.api_key.as_str(), cfg.model.as_str()),
            ("key-b", "model-b")
        );
        assert_eq!((cfg.target_lang.as_str(), cfg.timeout_secs), ("en", 40));

        assert!(save_key(&path, "https://b.example/v1", "  ", "m").is_err());
        assert!(save_key(&path, "https://b.example/v1", "two words", "m").is_err());
        assert!(save_key(&path, "b.example", "k", "m").is_err());
        assert!(save_key(&path, "https://b.example/v1", "k", " ").is_err());
        // In the clear only to this machine.
        assert!(save_key(&path, "http://b.example/v1", "k", "m").is_err());
        assert!(save_key(&path, "http://localhost.b.example/v1", "k", "m").is_err());
        save_key(&path, "http://localhost:11434/v1", "k", "m").unwrap();
        save_key(&path, "http://127.0.0.1:1234/v1", "k", "m").unwrap();
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::write(&path, "{ broken").unwrap();
        assert!(save_key(&path, "https://b.example/v1", "k", "m").is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{ broken");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_word_keeps_the_sentence_it_was_read_in() {
        let store = Store::open_in_memory().unwrap();
        let backend = FakeBackend {
            calls: Cell::new(0),
        };
        let look = |text: &str, context: &str| {
            let (res, _) = lookup_with_policy(
                &store,
                Some(&backend),
                None,
                None,
                false,
                text,
                Some(context),
                &CaptureSource::default(),
                "vi",
            )
            .unwrap();
            res.context_sentence
        };
        let sentence = "She will run the firm.";
        // Fresh and cached answers both carry it.
        assert_eq!(look("run", sentence).as_deref(), Some(sentence));
        assert_eq!(look("run", sentence).as_deref(), Some(sentence));
        // A sentence that must not leave the machine is dropped, not sent.
        assert_eq!(look("run", r"C:\Users\a\run.txt"), None);
        assert_eq!(look("firm", "firm"), None);
        let history = store.recent_lookups(10).unwrap();
        assert_eq!(history[0].context, None);
        assert_eq!(history[2].context.as_deref(), Some(sentence));
    }

    #[test]
    fn https_request_returns_an_error_instead_of_panicking() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("https://{}", server.local_addr().unwrap());
        // accept, then hang up in the middle of the TLS handshake
        std::thread::spawn(move || drop(server.accept()));
        assert!(http_agent(Duration::from_secs(5)).get(&url).call().is_err());
    }

    #[test]
    fn parses_plain_and_fenced_json() {
        let fenced = "```json\n{\"headword\":\"steep\",\"meaning\":\"hãm trà; ngấm\",\"ipa\":\"/stiːp/\",\"examples\":[\"Steep the tea.\"]}\n```";
        let res = parse_llm_json(fenced).expect("parse fenced json");
        assert_eq!(res.headword, "steep");
        assert_eq!(res.meaning, "hãm trà; ngấm");
        assert_eq!(res.ipa.as_deref(), Some("/stiːp/"));
        assert_eq!(res.examples, vec!["Steep the tea."]);
    }

    #[test]
    fn rejects_empty_meaning_in_llm_json() {
        let err = parse_llm_json(r#"{"headword":"steep","meaning":"   "}"#);
        assert!(err.is_err());
    }

    #[test]
    fn cache_key_normalizes_whitespace_but_keeps_case() {
        let k1 = cache_key("  Polish ", Some("Polish   it."), "vi");
        assert_eq!(k1, cache_key("Polish", Some("Polish it."), "VI"));
        assert_ne!(k1, cache_key("polish", Some("polish it."), "vi"));
        assert!(k1.starts_with("v2|"));
    }

    struct JsonBackend(&'static str);

    impl LookupBackend for JsonBackend {
        fn lookup(&self, _: &str, _: Option<&str>, _: &str) -> Result<LookupResult, String> {
            parse_llm_json(self.0)
        }
    }

    fn ask(store: &Store, json: &'static str, text: &str) -> Result<LookupResult, String> {
        let backend = JsonBackend(json);
        let src = CaptureSource::default();
        lookup_with_policy(
            store,
            Some(&backend),
            None,
            None,
            false,
            text,
            None,
            &src,
            "vi",
        )
        .map(|(result, _)| result)
    }

    #[test]
    fn a_sentence_is_translated_with_an_optional_phrase() {
        let store = Store::open_in_memory().unwrap();
        let text = "They had to call off the meeting.";
        let with = ask(
            &store,
            r#"{"kind":"sentence","headword":"call off","meaning":"hủy","sentence_translation":"Họ phải hủy họp."}"#,
            text,
        )
        .unwrap();
        assert!(with.is_sentence_result());
        assert_eq!(with.source_sentence.as_deref(), Some(text));
        assert_eq!(
            store.recent_lookups(1).unwrap()[0].meaning,
            "Họ phải hủy họp."
        );

        let without = parse_llm_json(
            r#"{"kind":"sentence","headword":"meeting","meaning":"","sentence_translation":"Dịch."}"#,
        )
        .unwrap();
        assert_eq!(without.headword, "");
        assert!(parse_llm_json(r#"{"kind":"sentence","headword":"a","meaning":"b"}"#).is_err());
    }

    #[test]
    fn a_word_without_a_headword_is_rejected() {
        assert!(parse_llm_json(r#"{"kind":"word","meaning":"hủy"}"#).is_err());
    }

    #[test]
    fn a_none_answer_is_asked_again() {
        let store = Store::open_in_memory().unwrap();
        ask(&store, r#"{"kind":"none"}"#, "rizz").unwrap_err();
        let res = ask(
            &store,
            r#"{"kind":"word","headword":"rizz","meaning":"sức hút"}"#,
            "rizz",
        );
        assert_eq!(res.unwrap().meaning, "sức hút");
    }

    #[test]
    fn the_service_refuses_what_is_not_worth_sending() {
        let store = Store::open_in_memory().unwrap();
        let backend = FakeBackend {
            calls: Cell::new(0),
        };
        let svc = LookupService::new(&store, &backend, "vi");
        let res = svc.lookup("an.nguyen@mail.com", None, &CaptureSource::default());
        assert!(res.is_err());
        assert_eq!(backend.calls.get(), 0);
    }

    #[test]
    fn non_language_input_is_neither_sent_nor_recorded() {
        let store = Store::open_in_memory().unwrap();
        let err = ask(&store, "unused", "https://example.com/a").unwrap_err();
        assert!(err.contains("đường link"), "{err}");

        let err = ask(&store, r#"{"kind":"none"}"#, "asdfgh").unwrap_err();
        assert!(err.contains("không có gì để tra"), "{err}");
        assert!(store.recent_lookups(1).unwrap().is_empty());
    }

    #[test]
    fn a_sentence_without_a_dictionary_match_says_what_is_missing() {
        let store = Store::open_in_memory().unwrap();
        let src = CaptureSource::default();
        let miss = |offline| {
            lookup_with_policy::<JsonBackend>(
                &store,
                None,
                None,
                None,
                offline,
                "They had to call off the meeting.",
                None,
                &src,
                "vi",
            )
            .unwrap_err()
        };
        assert!(miss(false).contains("cần API key"));
        assert!(miss(true).contains("cần bật mạng"));
    }

    #[test]
    fn caches_llm_result_and_still_records_each_lookup() {
        let store = Store::open_in_memory().unwrap();
        let backend = FakeBackend {
            calls: Cell::new(0),
        };
        let svc = LookupService::new(&store, &backend, "vi");
        let src = CaptureSource {
            app_name: Some("chrome.exe".into()),
            window_title: Some("Docs".into()),
            source_url: None,
        };

        let (r1, hit1) = svc.lookup("Ubiquitous", None, &src).unwrap();
        assert!(!hit1);
        assert_eq!(r1.meaning, "nghĩa mẫu");
        assert_eq!(backend.calls.get(), 1);

        let (r2, hit2) = svc.lookup("  Ubiquitous ", None, &src).unwrap();
        assert!(hit2);
        assert_eq!(r2, r1);
        assert_eq!(backend.calls.get(), 1);

        let history = store.recent_lookups(10).unwrap();
        assert_eq!(history.len(), 2);
    }

    #[test]
    fn offline_policy_never_calls_llm_backend_and_uses_local_dict() {
        struct PanicBackend;
        impl LookupBackend for PanicBackend {
            fn lookup(
                &self,
                _text: &str,
                _context: Option<&str>,
                _target_lang: &str,
            ) -> Result<LookupResult, String> {
                panic!("LLM backend must never be called in offline_only mode");
            }
        }

        let store = Store::open_in_memory().unwrap();
        let dict = Cedict::parse("學習 学习 [xue2 xi2] /to learn/to study/\n");
        let en_dict = LocalDict::parse_tsv("steep\t/stiːp/\tngâm cho ngấm\n");
        let src = CaptureSource::default();

        let (res, from_local) = lookup_with_policy(
            &store,
            Some(&PanicBackend),
            Some(&dict),
            Some(&en_dict),
            true,
            "学习",
            None,
            &src,
            "vi",
        )
        .expect("offline zh dict hit");
        assert!(from_local);
        assert_eq!(res.ipa.as_deref(), Some("xué xí"));

        let (en_res, _) = lookup_with_policy(
            &store,
            Some(&PanicBackend),
            Some(&dict),
            Some(&en_dict),
            true,
            "steep",
            None,
            &src,
            "vi",
        )
        .expect("offline en dict hit");
        assert_eq!(en_res.meaning, "ngâm cho ngấm");

        let miss = lookup_with_policy(
            &store,
            Some(&PanicBackend),
            Some(&dict),
            Some(&en_dict),
            true,
            "ubiquitous",
            None,
            &src,
            "vi",
        );
        assert!(miss.is_err());
        assert!(miss.unwrap_err().contains("Đang offline"));
    }
}
