use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::llm::LookupResult;
use crate::storage::default_data_dir;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinyinSyllable {
    pub text: String,
    pub tone: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CedictEntry {
    pub traditional: String,
    pub simplified: String,
    pub pinyin_numbered: String,
    pub pinyin_marked: String,
    pub definitions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    pub text: String,
    pub entry: Option<CedictEntry>,
}

#[derive(Debug, Default)]
pub struct Cedict {
    by_word: HashMap<String, Vec<CedictEntry>>,
    max_word_chars: usize,
}

pub fn default_cedict_path() -> PathBuf {
    default_data_dir().join("dicts").join("cedict_ts.u8")
}

pub fn is_cjk_char(c: char) -> bool {
    matches!(c as u32, 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF)
}

pub fn contains_cjk(text: &str) -> bool {
    text.chars().any(is_cjk_char)
}

/// Converts CC-CEDICT numbered pinyin (e.g. `"xue2 xi2"`, `"lu:4"`, `"nv3"`) into
/// tone-marked syllables paired with tone numbers `1..=5`.
pub fn numbered_to_marked_pinyin(numbered: &str) -> Vec<PinyinSyllable> {
    numbered
        .split_whitespace()
        .map(convert_single_syllable)
        .collect()
}

fn convert_single_syllable(raw: &str) -> PinyinSyllable {
    let normalized = raw
        .replace("u:", "ü")
        .replace("U:", "Ü")
        .replace('v', "ü")
        .replace('V', "Ü");

    let mut chars: Vec<char> = normalized.chars().collect();
    let tone = match chars.last().copied() {
        Some(d @ '1'..='5') => {
            chars.pop();
            (d as u8) - b'0'
        }
        _ => 5,
    };

    if tone == 5 || chars.is_empty() {
        return PinyinSyllable {
            text: chars.into_iter().collect(),
            tone: 5,
        };
    }

    let target_idx = pick_tone_vowel_index(&chars);
    if let Some(idx) = target_idx {
        chars[idx] = apply_tone_mark(chars[idx], tone);
    }

    PinyinSyllable {
        text: chars.into_iter().collect(),
        tone,
    }
}

fn pick_tone_vowel_index(chars: &[char]) -> Option<usize> {
    // Standard pinyin rules:
    // 1. 'a' or 'e' always takes the tone mark.
    for (i, &c) in chars.iter().enumerate() {
        if matches!(c, 'a' | 'A' | 'e' | 'E') {
            return Some(i);
        }
    }
    // 2. In 'ou', 'o' takes the mark.
    for i in 0..chars.len().saturating_sub(1) {
        if matches!(chars[i], 'o' | 'O') && matches!(chars[i + 1], 'u' | 'U') {
            return Some(i);
        }
    }
    // 3. Otherwise the last vowel takes the mark (e.g. liú, guì, lǜ).
    chars.iter().rposition(|&c| {
        matches!(
            c,
            'a' | 'A' | 'e' | 'E' | 'i' | 'I' | 'o' | 'O' | 'u' | 'U' | 'ü' | 'Ü'
        )
    })
}

fn apply_tone_mark(ch: char, tone: u8) -> char {
    let idx = (tone.clamp(1, 4) - 1) as usize;
    match ch {
        'a' => ['ā', 'á', 'ǎ', 'à'][idx],
        'A' => ['Ā', 'Á', 'Ǎ', 'À'][idx],
        'e' => ['ē', 'é', 'ě', 'è'][idx],
        'E' => ['Ē', 'É', 'Ě', 'È'][idx],
        'i' => ['ī', 'í', 'ǐ', 'ì'][idx],
        'I' => ['Ī', 'Í', 'Ǐ', 'Ì'][idx],
        'o' => ['ō', 'ó', 'ǒ', 'ò'][idx],
        'O' => ['Ō', 'Ó', 'Ǒ', 'Ò'][idx],
        'u' => ['ū', 'ú', 'ǔ', 'ù'][idx],
        'U' => ['Ū', 'Ú', 'Ǔ', 'Ù'][idx],
        'ü' => ['ǖ', 'ǘ', 'ǚ', 'ǜ'][idx],
        'Ü' => ['Ǖ', 'Ǘ', 'Ǚ', 'Ǜ'][idx],
        other => other,
    }
}

pub fn detect_tone_from_marked(syllable: &str) -> u8 {
    for c in syllable.chars() {
        match c {
            'ā' | 'Ā' | 'ē' | 'Ē' | 'ī' | 'Ī' | 'ō' | 'Ō' | 'ū' | 'Ū' | 'ǖ' | 'Ǖ' => {
                return 1;
            }
            'á' | 'Á' | 'é' | 'É' | 'í' | 'Í' | 'ó' | 'Ó' | 'ú' | 'Ú' | 'ǘ' | 'Ǘ' => {
                return 2;
            }
            'ǎ' | 'Ǎ' | 'ě' | 'Ě' | 'ǐ' | 'Ǐ' | 'ǒ' | 'Ǒ' | 'ǔ' | 'Ǔ' | 'ǚ' | 'Ǚ' => {
                return 3;
            }
            'à' | 'À' | 'è' | 'È' | 'ì' | 'Ì' | 'ò' | 'Ò' | 'ù' | 'Ù' | 'ǜ' | 'Ǜ' => {
                return 4;
            }
            _ => {}
        }
    }
    5
}

pub fn split_marked_pinyin_tones(marked: &str) -> Vec<PinyinSyllable> {
    marked
        .split_whitespace()
        .map(|tok| PinyinSyllable {
            text: tok.to_string(),
            tone: detect_tone_from_marked(tok),
        })
        .collect()
}

/// Calm, low-distraction tone colors for dark charcoal background (RGB 0..255).
pub fn tone_rgb(tone: u8) -> (u8, u8, u8) {
    match tone {
        1 => (224, 142, 121), // soft coral
        2 => (212, 178, 106), // warm amber
        3 => (143, 185, 150), // calm sage
        4 => (154, 168, 199), // muted slate-lavender
        _ => (139, 138, 134), // neutral gray (tone 5)
    }
}

impl Cedict {
    pub fn load_from_path(path: &Path) -> Result<Self, String> {
        let raw = std::fs::read_to_string(path)
            .map_err(|e| format!("failed to read CC-CEDICT {}: {e}", path.display()))?;
        Ok(Self::parse(&raw))
    }

    pub fn load_default() -> Option<Self> {
        let path = default_cedict_path();
        if path.exists() {
            Self::load_from_path(&path).ok()
        } else {
            None
        }
    }

    pub fn parse(content: &str) -> Self {
        let mut by_word: HashMap<String, Vec<CedictEntry>> = HashMap::new();
        let mut max_word_chars = 0usize;

        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            if let Some(entry) = parse_cedict_line(trimmed) {
                let len = entry.simplified.chars().count();
                if len > max_word_chars {
                    max_word_chars = len;
                }
                let trad = entry.traditional.clone();
                let simp = entry.simplified.clone();
                by_word.entry(simp.clone()).or_default().push(entry.clone());
                if trad != simp {
                    by_word.entry(trad).or_default().push(entry);
                }
            }
        }

        Self {
            by_word,
            max_word_chars,
        }
    }

    pub fn lookup(&self, word: &str) -> Option<&[CedictEntry]> {
        self.by_word.get(word.trim()).map(|v| v.as_slice())
    }

    /// Forward Maximum Matching (FMM) word segmentation for Chinese sentences.
    pub fn segment(&self, sentence: &str) -> Vec<Segment> {
        let chars: Vec<char> = sentence.chars().collect();
        let mut out = Vec::new();
        let mut i = 0usize;
        let max_len = self.max_word_chars.max(1);

        while i < chars.len() {
            if !is_cjk_char(chars[i]) {
                let start = i;
                while i < chars.len() && !is_cjk_char(chars[i]) {
                    i += 1;
                }
                let span: String = chars[start..i].iter().collect();
                if !span.trim().is_empty() {
                    out.push(Segment {
                        text: span,
                        entry: None,
                    });
                }
                continue;
            }

            let mut matched = None;
            let limit = (chars.len() - i).min(max_len);
            for len in (1..=limit).rev() {
                let cand: String = chars[i..i + len].iter().collect();
                if let Some(entries) = self.by_word.get(&cand) {
                    matched = Some((len, cand, entries[0].clone()));
                    break;
                }
            }

            if let Some((len, text, entry)) = matched {
                out.push(Segment {
                    text,
                    entry: Some(entry),
                });
                i += len;
            } else {
                out.push(Segment {
                    text: chars[i].to_string(),
                    entry: None,
                });
                i += 1;
            }
        }

        out
    }

    /// Performs an offline lookup for a Chinese word or short sentence using CC-CEDICT.
    pub fn lookup_offline(&self, text: &str) -> Option<LookupResult> {
        let trimmed = text.trim();
        if trimmed.is_empty() || !contains_cjk(trimmed) {
            return None;
        }

        if let Some(entries) = self.lookup(trimmed) {
            let first = &entries[0];
            let headword = if first.traditional != first.simplified {
                format!("{} ({})", first.simplified, first.traditional)
            } else {
                first.simplified.clone()
            };
            let meaning = first
                .definitions
                .iter()
                .take(3)
                .cloned()
                .collect::<Vec<_>>()
                .join("; ");
            return Some(LookupResult {
                headword,
                meaning,
                ipa: Some(first.pinyin_marked.clone()),
                examples: Vec::new(),
                sentence_translation: None,
            });
        }

        // Fallback: segment sentence into known words.
        let segs = self.segment(trimmed);
        let matched_count = segs.iter().filter(|s| s.entry.is_some()).count();
        if matched_count == 0 {
            return None;
        }

        let pinyin = segs
            .iter()
            .filter_map(|s| s.entry.as_ref().map(|e| e.pinyin_marked.as_str()))
            .collect::<Vec<_>>()
            .join(" · ");
        let gloss = segs
            .iter()
            .filter_map(|s| {
                s.entry.as_ref().map(|e| {
                    let def = e.definitions.first().map(|d| d.as_str()).unwrap_or("");
                    format!("{}: {def}", s.text)
                })
            })
            .collect::<Vec<_>>()
            .join(" | ");

        Some(LookupResult {
            headword: trimmed.to_string(),
            meaning: gloss,
            ipa: if pinyin.is_empty() {
                None
            } else {
                Some(pinyin)
            },
            examples: Vec::new(),
            sentence_translation: None,
        })
    }
}

fn parse_cedict_line(line: &str) -> Option<CedictEntry> {
    let bracket_start = line.find('[')?;
    let bracket_end = line[bracket_start + 1..].find(']')? + bracket_start + 1;

    let head = line[..bracket_start].trim();
    let mut head_parts = head.split_whitespace();
    let traditional = head_parts.next()?.to_string();
    let simplified = head_parts.next()?.to_string();

    let pinyin_numbered = line[bracket_start + 1..bracket_end].trim().to_string();
    let pinyin_marked = numbered_to_marked_pinyin(&pinyin_numbered)
        .into_iter()
        .map(|s| s.text)
        .collect::<Vec<_>>()
        .join(" ");

    let defs_raw = line[bracket_end + 1..].trim();
    let definitions: Vec<String> = defs_raw
        .split('/')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    if definitions.is_empty() {
        return None;
    }

    Some(CedictEntry {
        traditional,
        simplified,
        pinyin_numbered,
        pinyin_marked,
        definitions,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_CEDICT: &str = "\
# CC-CEDICT sample
我 我 [wo3] /I/me/my/
學 学 [xue2] /to learn/to study/
學習 学习 [xue2 xi2] /to learn/to study/
中文 中文 [Zhong1 wen2] /Chinese language/
綠茶 绿茶 [lu:4 cha2] /green tea/
嗎 吗 [ma5] /question particle/
";

    #[test]
    fn detects_cjk_characters() {
        assert!(contains_cjk("学习"));
        assert!(contains_cjk("Hello 世界"));
        assert!(!contains_cjk("ubiquitous"));
        assert!(!contains_cjk("tiếng Việt"));
    }

    #[test]
    fn converts_numbered_pinyin_with_correct_tone_marks_and_u_umlaut() {
        let s = numbered_to_marked_pinyin("xue2 xi2");
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].text, "xué");
        assert_eq!(s[0].tone, 2);
        assert_eq!(s[1].text, "xí");
        assert_eq!(s[1].tone, 2);

        let u = numbered_to_marked_pinyin("lu:4 nv3 liu2 gui4 ma5");
        let texts: Vec<&str> = u.iter().map(|x| x.text.as_str()).collect();
        let tones: Vec<u8> = u.iter().map(|x| x.tone).collect();
        assert_eq!(texts, vec!["lǜ", "nǚ", "liú", "guì", "ma"]);
        assert_eq!(tones, vec![4, 3, 2, 4, 5]);
    }

    #[test]
    fn detects_tones_from_already_marked_pinyin() {
        let s = split_marked_pinyin_tones("Zhōng wén xué xí ma");
        let tones: Vec<u8> = s.iter().map(|x| x.tone).collect();
        assert_eq!(tones, vec![1, 2, 2, 2, 5]);
    }

    #[test]
    fn parses_cedict_and_looks_up_both_simplified_and_traditional() {
        let dict = Cedict::parse(SAMPLE_CEDICT);

        let simp = dict.lookup("学习").expect("simplified lookup");
        assert_eq!(simp[0].traditional, "學習");
        assert_eq!(simp[0].pinyin_marked, "xué xí");
        assert_eq!(simp[0].definitions[0], "to learn");

        let trad = dict.lookup("學習").expect("traditional lookup");
        assert_eq!(trad[0].simplified, "学习");
    }

    #[test]
    fn segments_chinese_sentence_using_forward_max_matching() {
        let dict = Cedict::parse(SAMPLE_CEDICT);
        let segs = dict.segment("我学习中文!");
        let words: Vec<&str> = segs.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(words, vec!["我", "学习", "中文", "!"]);
        assert!(segs[1].entry.is_some());
        assert_eq!(segs[1].entry.as_ref().unwrap().pinyin_marked, "xué xí");
    }

    #[test]
    fn offline_lookup_handles_exact_word_and_sentence_segmentation() {
        let dict = Cedict::parse(SAMPLE_CEDICT);

        let word = dict.lookup_offline("学习").expect("word offline");
        assert_eq!(word.headword, "学习 (學習)");
        assert_eq!(word.ipa.as_deref(), Some("xué xí"));
        assert!(word.meaning.contains("to learn"));

        let sent = dict.lookup_offline("我学习中文").expect("sentence offline");
        assert_eq!(sent.ipa.as_deref(), Some("wǒ · xué xí · Zhōng wén"));
        assert!(sent.meaning.contains("学习: to learn"));
    }
}
