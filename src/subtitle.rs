use std::collections::HashSet;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtitleCue {
    pub index: usize,
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CueBand {
    /// All words are known — ideal for Fluency (Nation's 4th strand).
    Fluency,
    /// 1–2 unfamiliar words — ideal for comprehensible input / sentence mining (i+1).
    Mineable,
    /// 3+ unfamiliar words — dense/challenging.
    Dense,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CueAnalysis {
    pub band: CueBand,
    pub unfamiliar_words: Vec<String>,
}

pub fn load_subtitles(path: &Path) -> Result<Vec<SubtitleCue>, String> {
    let raw = std::fs::read_to_string(path)
        .map_err(|e| format!("failed to read subtitle {}: {e}", path.display()))?;
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let cues = match ext.as_str() {
        "ass" | "ssa" => parse_ass(&raw),
        "vtt" => parse_vtt(&raw),
        _ => parse_srt(&raw),
    };
    Ok(cues)
}

pub fn parse_srt(content: &str) -> Vec<SubtitleCue> {
    parse_srt_or_vtt(content, false)
}

pub fn parse_vtt(content: &str) -> Vec<SubtitleCue> {
    parse_srt_or_vtt(content, true)
}

fn parse_srt_or_vtt(content: &str, is_vtt: bool) -> Vec<SubtitleCue> {
    let normalized = content.replace("\r\n", "\n").replace('\r', "\n");
    let mut cues = Vec::new();
    let mut idx = 1usize;

    for block in normalized.split("\n\n") {
        let lines: Vec<&str> = block
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect();
        if lines.is_empty() {
            continue;
        }
        if is_vtt && (lines[0].starts_with("WEBVTT") || lines[0].starts_with("NOTE")) {
            continue;
        }
        let Some(time_pos) = lines.iter().position(|l| l.contains("-->")) else {
            continue;
        };
        let Some((start_ms, end_ms)) = parse_arrow_times(lines[time_pos]) else {
            continue;
        };
        let body = lines[time_pos + 1..].join(" ");
        let cleaned = strip_html_tags(&body);
        if cleaned.is_empty() {
            continue;
        }
        cues.push(SubtitleCue {
            index: idx,
            start_ms,
            end_ms,
            text: cleaned,
        });
        idx += 1;
    }

    cues
}

pub fn parse_ass(content: &str) -> Vec<SubtitleCue> {
    let mut cues = Vec::new();
    let mut idx = 1usize;

    for line in content.lines() {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix("Dialogue:") else {
            continue;
        };
        // Standard ASS Dialogue has 9 comma-separated fields before Text (field 10).
        let mut parts = rest.splitn(10, ',');
        let _layer = parts.next();
        let Some(start_s) = parts.next() else {
            continue;
        };
        let Some(end_s) = parts.next() else {
            continue;
        };
        // Skip Style, Name, MarginL, MarginR, MarginV, Effect (6 fields)
        for _ in 0..6 {
            if parts.next().is_none() {
                continue;
            }
        }
        let Some(text_raw) = parts.next() else {
            continue;
        };
        let (Some(start_ms), Some(end_ms)) = (
            parse_timestamp_ms(start_s.trim()),
            parse_timestamp_ms(end_s.trim()),
        ) else {
            continue;
        };
        let text = clean_ass_text(text_raw);
        if text.is_empty() {
            continue;
        }
        cues.push(SubtitleCue {
            index: idx,
            start_ms,
            end_ms,
            text,
        });
        idx += 1;
    }

    cues
}

pub fn format_timestamp(ms: u64) -> String {
    let total_secs = ms / 1000;
    let hours = total_secs / 3600;
    let mins = (total_secs % 3600) / 60;
    let secs = total_secs % 60;
    if hours > 0 {
        format!("{hours:02}:{mins:02}:{secs:02}")
    } else {
        format!("{mins:02}:{secs:02}")
    }
}

/// Baseline core high-frequency English function & everyday words so `analyze_cue`
/// reflects 95%–98% lexical coverage (Hu, Nation & Laufer) instead of flagging basic words.
const CORE_EN_WORDS: &[&str] = &[
    "the",
    "and",
    "that",
    "have",
    "for",
    "not",
    "with",
    "you",
    "this",
    "but",
    "his",
    "from",
    "they",
    "say",
    "her",
    "she",
    "will",
    "one",
    "all",
    "would",
    "there",
    "their",
    "what",
    "out",
    "about",
    "who",
    "get",
    "which",
    "when",
    "make",
    "can",
    "like",
    "time",
    "just",
    "him",
    "know",
    "take",
    "people",
    "into",
    "year",
    "your",
    "good",
    "some",
    "could",
    "them",
    "see",
    "other",
    "than",
    "then",
    "now",
    "look",
    "only",
    "come",
    "its",
    "over",
    "think",
    "also",
    "back",
    "after",
    "use",
    "two",
    "how",
    "our",
    "work",
    "first",
    "well",
    "way",
    "even",
    "new",
    "want",
    "because",
    "any",
    "these",
    "give",
    "day",
    "most",
    "are",
    "was",
    "were",
    "been",
    "has",
    "had",
    "did",
    "does",
    "doing",
    "done",
    "very",
    "more",
    "much",
    "many",
    "such",
    "where",
    "why",
    "while",
    "before",
    "through",
    "between",
    "under",
    "again",
    "never",
    "always",
    "still",
    "should",
    "must",
    "might",
    "every",
    "something",
    "nothing",
    "everything",
    "anything",
    "someone",
    "everyone",
    "today",
    "world",
    "life",
    "hand",
    "part",
    "child",
    "eye",
    "woman",
    "place",
    "week",
    "case",
    "point",
    "thing",
    "number",
    "group",
    "problem",
    "fact",
    "need",
    "feel",
    "try",
    "leave",
    "call",
    "keep",
    "let",
    "begin",
    "seem",
    "help",
    "talk",
    "turn",
    "start",
    "show",
    "hear",
    "play",
    "run",
    "move",
    "live",
    "believe",
    "hold",
    "bring",
    "happen",
    "write",
    "provide",
    "sit",
    "stand",
    "lose",
    "pay",
    "meet",
    "include",
    "continue",
    "set",
    "learn",
    "change",
    "lead",
    "understand",
    "watch",
    "follow",
    "stop",
    "create",
    "speak",
    "read",
    "allow",
    "add",
    "spend",
    "grow",
    "open",
    "walk",
    "win",
    "offer",
    "remember",
    "love",
    "consider",
    "appear",
    "buy",
    "wait",
    "serve",
    "die",
    "send",
    "expect",
    "build",
    "stay",
    "fall",
    "cut",
    "reach",
    "kill",
    "remain",
    "really",
    "actually",
    "right",
    "great",
    "little",
    "own",
    "old",
    "big",
    "high",
    "different",
    "small",
    "large",
    "next",
    "early",
    "young",
    "important",
    "few",
    "public",
    "bad",
    "same",
    "able",
    "don't",
    "can't",
    "it's",
    "i'm",
    "that's",
    "we're",
    "you're",
    "they're",
    "didn't",
    "doesn't",
    "isn't",
    "aren't",
    "wasn't",
    "weren't",
    "won't",
    "wouldn't",
];

fn is_core_english_word(word: &str) -> bool {
    CORE_EN_WORDS.contains(&word)
}

/// Classifies a subtitle line relative to `known_words` + baseline core English words.
pub fn analyze_cue(text: &str, known_words: &HashSet<String>) -> CueAnalysis {
    let mut unfamiliar = Vec::new();
    let mut seen = HashSet::new();

    for raw in text.split(|c: char| !c.is_alphabetic() && c != '\'') {
        let word = raw.trim_matches('\'').to_lowercase();
        if word.len() <= 2 || is_core_english_word(&word) {
            continue;
        }
        if !known_words.contains(&word) && seen.insert(word.clone()) {
            unfamiliar.push(word);
        }
    }

    let band = match unfamiliar.len() {
        0 => CueBand::Fluency,
        1..=2 => CueBand::Mineable,
        _ => CueBand::Dense,
    };

    CueAnalysis {
        band,
        unfamiliar_words: unfamiliar,
    }
}

fn parse_arrow_times(line: &str) -> Option<(u64, u64)> {
    let (lhs, rhs) = line.split_once("-->")?;
    let start = parse_timestamp_ms(lhs.trim())?;
    let end_tok = rhs.split_whitespace().next()?;
    let end = parse_timestamp_ms(end_tok)?;
    Some((start, end))
}

fn parse_timestamp_ms(s: &str) -> Option<u64> {
    // Supports HH:MM:SS,mmm | HH:MM:SS.mmm | MM:SS.mmm | H:MM:SS.cc (ASS centiseconds)
    let normalized = s.replace(',', ".");
    let (hms, frac_s) = match normalized.split_once('.') {
        Some((a, b)) => (a, b),
        None => (normalized.as_str(), "0"),
    };
    let nums: Vec<u64> = hms
        .split(':')
        .filter_map(|p| p.parse::<u64>().ok())
        .collect();
    let secs = match nums.as_slice() {
        [h, m, s] => h * 3600 + m * 60 + s,
        [m, s] => m * 60 + s,
        _ => return None,
    };
    let ms = match frac_s.len() {
        0 => 0,
        1 => frac_s.parse::<u64>().ok()? * 100,
        2 => frac_s.parse::<u64>().ok()? * 10,
        _ => frac_s[..3].parse::<u64>().ok()?,
    };
    Some(secs * 1000 + ms)
}

fn strip_html_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_tag = false;
    for c in input.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn clean_ass_text(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_brace = false;
    for c in input.chars() {
        match c {
            '{' => in_brace = true,
            '}' => in_brace = false,
            _ if !in_brace => out.push(c),
            _ => {}
        }
    }
    out.replace("\\N", " ")
        .replace("\\n", " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_srt_and_strips_html_tags() {
        let srt = "\
1
00:00:01,500 --> 00:00:04,200
<i>Smartphones</i> are ubiquitous today.

2
00:00:05,000 --> 00:00:08,100
Let ideas steep
naturally over time.
";
        let cues = parse_srt(srt);
        assert_eq!(cues.len(), 2);
        assert_eq!(cues[0].start_ms, 1500);
        assert_eq!(cues[0].end_ms, 4200);
        assert_eq!(cues[0].text, "Smartphones are ubiquitous today.");
        assert_eq!(cues[1].text, "Let ideas steep naturally over time.");
    }

    #[test]
    fn parses_vtt_with_header_and_cue_settings() {
        let vtt = "\
WEBVTT

00:12.500 --> 00:15.000 align:start
Take a pragmatic approach.
";
        let cues = parse_vtt(vtt);
        assert_eq!(cues.len(), 1);
        assert_eq!(cues[0].start_ms, 12_500);
        assert_eq!(cues[0].text, "Take a pragmatic approach.");
    }

    #[test]
    fn parses_ass_dialogue_and_strips_override_tags() {
        let ass = "\
[Events]
Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text
Dialogue: 0,0:01:02.35,0:01:05.80,Default,,0,0,0,,{\\an8}Hello\\Nworld, welcome!
";
        let cues = parse_ass(ass);
        assert_eq!(cues.len(), 1);
        assert_eq!(cues[0].start_ms, 62_350);
        assert_eq!(cues[0].end_ms, 65_800);
        assert_eq!(cues[0].text, "Hello world, welcome!");
    }

    #[test]
    fn classifies_fluency_vs_mineable_i_plus_1_cues() {
        let known: HashSet<String> = ["smartphones", "are", "today", "very"]
            .into_iter()
            .map(String::from)
            .collect();

        let fluency = analyze_cue("Smartphones are very today.", &known);
        assert_eq!(fluency.band, CueBand::Fluency);

        let mineable = analyze_cue("Smartphones are ubiquitous today.", &known);
        assert_eq!(mineable.band, CueBand::Mineable);
        assert_eq!(mineable.unfamiliar_words, vec!["ubiquitous"]);

        // Core high-frequency words ("people", "think", "about", "because") are not flagged as unknown.
        let empty_known = HashSet::new();
        let everyday = analyze_cue(
            "People think about this because it's ubiquitous.",
            &empty_known,
        );
        assert_eq!(everyday.band, CueBand::Mineable);
        assert_eq!(everyday.unfamiliar_words, vec!["ubiquitous"]);
    }
}
