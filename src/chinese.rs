use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use crate::dict::{bare_gloss, dict_dirs, distinct_senses, first_file, join_glosses};
use crate::line_index::{LineIndex, Text};
use crate::llm::LookupResult;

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
    index: LineIndex,
    max_word_chars: usize,
}

const CEDICT_FILE: &str = "cedict_ts.u8";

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
    pub fn is_empty(&self) -> bool {
        self.index.is_empty()
    }

    pub fn load_from_path(path: &Path) -> Result<Self, String> {
        let fail = |e: String| format!("failed to read CC-CEDICT {}: {e}", path.display());
        let file = File::open(path).map_err(|e| fail(e.to_string()))?;
        let reader = file.try_clone().map_err(|e| fail(e.to_string()))?;
        let mut dict = Self::default();
        dict.add(Text::File(file), BufReader::new(reader))
            .map_err(fail)?;
        Ok(dict)
    }

    pub fn load_default() -> Option<Self> {
        let path = first_file(&dict_dirs(), CEDICT_FILE)?;
        Self::load_from_path(&path).ok()
    }

    pub fn parse(content: &str) -> Self {
        let mut dict = Self::default();
        let text = Text::Memory(content.as_bytes().to_vec());
        dict.add(text, content.as_bytes())
            .expect("a string is valid UTF-8");
        dict
    }

    fn add(&mut self, text: Text, reader: impl std::io::BufRead) -> Result<(), String> {
        let mut max_word_chars = 0;
        self.index.add(text, reader, |line| {
            let Some(line) = CedictLine::parse(line) else {
                return Vec::new();
            };
            max_word_chars = max_word_chars.max(line.simplified.chars().count());
            let mut keys = vec![line.simplified.to_owned()];
            if line.traditional != line.simplified {
                keys.push(line.traditional.to_owned());
            }
            keys
        })?;
        self.max_word_chars = max_word_chars;
        self.index.sort();
        Ok(())
    }

    fn entries<'a>(&'a self, word: &'a str) -> impl Iterator<Item = CedictEntry> + 'a {
        self.index.lines(word).filter_map(move |(_, text)| {
            let line = CedictLine::parse(&text)?;
            // The file may have changed since it was indexed.
            (line.simplified == word || line.traditional == word).then(|| line.to_entry())
        })
    }

    fn first_entry(&self, word: &str) -> Option<CedictEntry> {
        self.entries(word).next()
    }

    pub fn lookup(&self, word: &str) -> Option<Vec<CedictEntry>> {
        let entries: Vec<_> = self.entries(word.trim()).collect();
        (!entries.is_empty()).then_some(entries)
    }

    /// Forward Maximum Matching (FMM) word segmentation for Chinese sentences.
    pub fn segment(&self, sentence: &str) -> Vec<Segment> {
        let chars: Vec<_> = sentence.char_indices().collect();
        let byte_at = |index| {
            chars
                .get(index)
                .map_or(sentence.len(), |&(offset, _)| offset)
        };
        let mut out = Vec::new();
        let mut i = 0usize;
        let max_len = self.max_word_chars.max(1);

        while i < chars.len() {
            if !is_cjk_char(chars[i].1) {
                let start = i;
                while i < chars.len() && !is_cjk_char(chars[i].1) {
                    i += 1;
                }
                let span = &sentence[byte_at(start)..byte_at(i)];
                if !span.trim().is_empty() {
                    out.push(Segment {
                        text: span.to_owned(),
                        entry: None,
                    });
                }
                continue;
            }

            let mut matched = None;
            let limit = (chars.len() - i).min(max_len);
            for len in (1..=limit).rev() {
                let cand = &sentence[byte_at(i)..byte_at(i + len)];
                if let Some(entry) = self.first_entry(cand) {
                    matched = Some((len, cand, entry));
                    break;
                }
            }

            if let Some((len, text, entry)) = matched {
                out.push(Segment {
                    text: text.to_owned(),
                    entry: Some(entry),
                });
                i += len;
            } else {
                out.push(Segment {
                    text: chars[i].1.to_string(),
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

        if let Some(first) = self.first_entry(trimmed) {
            let headword = if first.traditional != first.simplified {
                format!("{} ({})", first.simplified, first.traditional)
            } else {
                first.simplified
            };
            let shown = first.definitions.iter().take(3).map(String::as_str);
            let meaning = join_glosses(shown.clone());
            // `LT:` lists classifiers. It is not a meaning to save.
            let senses = distinct_senses(shown.filter(|d| !d.starts_with("LT:")));
            return Some(LookupResult {
                headword,
                meaning,
                ipa: Some(first.pinyin_marked),
                examples: Vec::new(),
                sentence_translation: None,
                kind: None,
                source_sentence: None,
                context_sentence: None,
                senses,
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
                    let def = e.definitions.first().map_or("", |d| bare_gloss(d));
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
            kind: None,
            source_sentence: None,
            context_sentence: None,
            senses: Vec::new(),
        })
    }
}

struct CedictLine<'a> {
    traditional: &'a str,
    simplified: &'a str,
    pinyin: &'a str,
    gloss: &'a str,
}

impl<'a> CedictLine<'a> {
    fn parse(line: &'a str) -> Option<Self> {
        let line = line.trim();
        if line.starts_with('#') {
            return None;
        }
        let (head, tail) = line.split_once('[')?;
        let (pinyin, gloss) = tail.split_once(']')?;
        let mut head_parts = head.split_whitespace();
        let line = Self {
            traditional: head_parts.next()?,
            simplified: head_parts.next()?,
            pinyin: pinyin.trim(),
            gloss,
        };
        line.definitions().next()?;
        Some(line)
    }

    fn definitions(&self) -> impl Iterator<Item = &'a str> {
        self.gloss
            .split('/')
            .map(str::trim)
            .filter(|s| !s.is_empty())
    }

    fn to_entry(&self) -> CedictEntry {
        let pinyin_marked = numbered_to_marked_pinyin(self.pinyin)
            .into_iter()
            .map(|s| s.text)
            .collect::<Vec<_>>()
            .join(" ");
        CedictEntry {
            traditional: self.traditional.to_owned(),
            simplified: self.simplified.to_owned(),
            pinyin_numbered: self.pinyin.to_owned(),
            pinyin_marked,
            definitions: self.definitions().map(str::to_owned).collect(),
        }
    }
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
    fn preserves_order_for_shared_keys_and_ignores_malformed_lines() {
        let dict = Cedict::parse(concat!(
            "  學\t 学 [xue2] /to learn/ to study /\r\n",
            "学 学 [xue1] /second/\r\n",
            "学 学 [xue4] / /\r\n",
            "学 学 [xue2 /missing bracket/\r\n",
            "學　学[xue2] /last/",
        ));
        let simplified = dict.lookup(" 学 ").unwrap();
        assert_eq!(simplified.len(), 3);
        assert_eq!(simplified[0].definitions, ["to learn", "to study"]);
        assert_eq!(simplified[1].pinyin_marked, "xuē");
        assert_eq!(simplified[2].definitions, ["last"]);
        assert_eq!(dict.lookup("學").unwrap().len(), 2);

        let segments = dict.segment("🙂 学龘 A");
        assert_eq!(segments[0].text, "🙂 ");
        assert_eq!(segments[1].entry.as_ref(), Some(&simplified[0]));
        assert_eq!(segments[2].text, "龘");
        assert!(segments[2].entry.is_none());
        assert_eq!(segments[3].text, " A");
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
    fn a_word_gives_its_meanings_one_by_one_without_classifier_notes() {
        let dict = Cedict::parse(
            "上級 上级 [shang4 ji2] /cấp trên./cấp cao/LT:個|个[ge4]/\n\
             學 学 [xue2] /học/\n",
        );
        let word = dict.lookup_offline("上级").unwrap();
        assert_eq!(word.senses, ["cấp trên", "cấp cao"]);
        // A segmented sentence has no single word to pick a meaning of.
        assert!(dict.lookup_offline("学上级").unwrap().senses.is_empty());
    }

    #[test]
    fn offline_meanings_drop_their_end_punctuation() {
        let dict = Cedict::parse("陡 陡 [dou3] /dốc./đột ngột./");
        assert_eq!(dict.lookup_offline("陡").unwrap().meaning, "dốc; đột ngột");
        assert_eq!(
            dict.lookup_offline("陡陡").unwrap().meaning,
            "陡: dốc | 陡: dốc"
        );
    }

    #[test]
    fn entries_are_read_from_the_file_when_looked_up() {
        let path = std::env::temp_dir().join(format!("steep-cedict-{}", std::process::id()));
        std::fs::write(&path, "陡 陡 [dou3] /dốc/\n").unwrap();
        let dict = Cedict::load_from_path(&path).unwrap();
        // Edited by hand while loaded: no entry is better than another word's.
        std::fs::write(&path, "山 山 [shan1] /núi/\n").unwrap();
        assert_eq!(dict.lookup_offline("陡"), None);
        drop(dict);
        std::fs::remove_file(&path).unwrap();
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
