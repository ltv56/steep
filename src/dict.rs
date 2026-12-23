use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::llm::LookupResult;
use crate::storage::default_data_dir;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DictEntry {
    pub headword: String,
    pub ipa: Option<String>,
    pub meanings: Vec<String>,
    pub examples: Vec<String>,
}

#[derive(Debug, Default)]
pub struct LocalDict {
    entries: HashMap<String, DictEntry>,
}

pub fn default_dicts_dir() -> PathBuf {
    default_data_dir().join("dicts")
}

/// Where dictionaries are read from: the user's folder, then the `dicts` folder
/// shipped beside `steep.exe`.
pub fn dict_dirs() -> Vec<PathBuf> {
    let shipped = std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.join("dicts")));
    std::iter::once(default_dicts_dir())
        .chain(shipped)
        .collect()
}

/// The first of `dirs` that has a file called `name`.
pub fn first_file(dirs: &[PathBuf], name: &str) -> Option<PathBuf> {
    dirs.iter().map(|dir| dir.join(name)).find(|p| p.is_file())
}

#[derive(Deserialize)]
struct KaikkiLine {
    word: Option<String>,
    #[serde(default)]
    sounds: Vec<KaikkiSound>,
    #[serde(default)]
    senses: Vec<KaikkiSense>,
}

#[derive(Deserialize)]
struct KaikkiSound {
    ipa: Option<String>,
}

#[derive(Deserialize)]
struct KaikkiSense {
    #[serde(default)]
    glosses: Vec<String>,
    #[serde(default)]
    examples: Vec<KaikkiExample>,
}

#[derive(Deserialize)]
struct KaikkiExample {
    text: Option<String>,
}

impl LocalDict {
    /// Loads all `*.tsv` and `*.jsonl` dictionaries from `dict_dirs`.
    /// Returns `None` if no entries were found.
    /// Whether a downloaded dictionary is already in `dir`.
    pub fn has_downloads(dir: &Path) -> bool {
        ["en-vi.jsonl", "cedict_ts.u8"]
            .iter()
            .any(|name| dir.join(name).is_file())
    }

    pub fn load_default() -> Option<Self> {
        Self::load_dirs(&dict_dirs())
    }

    /// The meanings of an earlier folder come first.
    fn load_dirs(dirs: &[PathBuf]) -> Option<Self> {
        let mut dict = Self::default();
        for dir in dirs {
            dict.load_dir(dir);
        }
        if dict.entries.is_empty() {
            None
        } else {
            Some(dict)
        }
    }

    pub fn load_dir(&mut self, dir: &Path) {
        let Ok(read_dir) = std::fs::read_dir(dir) else {
            return;
        };
        let mut paths: Vec<PathBuf> = read_dir.flatten().map(|e| e.path()).collect();
        paths.sort();

        for path in paths {
            let ext = path
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            match ext.as_str() {
                "tsv" => {
                    if let Ok(file) = File::open(&path) {
                        self.load_tsv_reader(BufReader::new(file));
                    }
                }
                "jsonl" => {
                    if let Ok(file) = File::open(&path) {
                        self.load_kaikki_reader(BufReader::new(file));
                    }
                }
                _ => {}
            }
        }
    }

    pub fn parse_tsv(content: &str) -> Self {
        let mut dict = Self::default();
        dict.load_tsv_reader(content.as_bytes());
        dict
    }

    pub fn parse_kaikki_jsonl(content: &str) -> Self {
        let mut dict = Self::default();
        dict.load_kaikki_reader(content.as_bytes());
        dict
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Looks up `query` case-insensitively, falling back to basic English inflections
    /// (`-s`, `-es`, `-ed`, `-ing`) when an exact match is absent.
    pub fn lookup(&self, query: &str) -> Option<LookupResult> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return None;
        }
        if let Some(entry) = self.entries.get(&q) {
            return Some(entry_to_result(entry));
        }
        for stem in english_stem_candidates(&q) {
            if let Some(entry) = self.entries.get(&stem) {
                return Some(entry_to_result(entry));
            }
        }
        None
    }

    fn load_tsv_reader<R: BufRead>(&mut self, reader: R) {
        for line in reader.lines().map_while(Result::ok) {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let cols: Vec<&str> = trimmed.split('\t').collect();
            let (headword, ipa, meaning, example) = match cols.as_slice() {
                [w, m] => (w.trim(), None, m.trim(), None),
                [w, ipa, m] => (w.trim(), non_empty(ipa), m.trim(), None),
                [w, ipa, m, ex, ..] => (w.trim(), non_empty(ipa), m.trim(), non_empty(ex)),
                _ => continue,
            };
            if headword.is_empty() || meaning.is_empty() {
                continue;
            }
            self.insert_entry(
                headword,
                ipa,
                vec![meaning.to_string()],
                example.into_iter().collect(),
            );
        }
    }

    fn load_kaikki_reader<R: BufRead>(&mut self, reader: R) {
        for line in reader.lines().map_while(Result::ok) {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(parsed) = serde_json::from_str::<KaikkiLine>(trimmed) else {
                continue;
            };
            let Some(word) = parsed
                .word
                .as_deref()
                .map(str::trim)
                .filter(|w| !w.is_empty())
            else {
                continue;
            };
            let ipa = parsed
                .sounds
                .into_iter()
                .find_map(|s| s.ipa.filter(|v| !v.trim().is_empty()));

            let mut meanings = Vec::new();
            let mut examples = Vec::new();
            for sense in parsed.senses {
                for g in sense.glosses {
                    let t = g.trim();
                    if !t.is_empty() && meanings.len() < 3 && !meanings.iter().any(|m| m == t) {
                        meanings.push(t.to_string());
                    }
                }
                for ex in sense.examples {
                    if let Some(txt) = ex.text
                        && !txt.trim().is_empty()
                        && examples.len() < 2
                    {
                        examples.push(txt.trim().to_string());
                    }
                }
            }
            if meanings.is_empty() {
                continue;
            }
            self.insert_entry(word, ipa, meanings, examples);
        }
    }

    fn insert_entry(
        &mut self,
        headword: &str,
        ipa: Option<String>,
        meanings: Vec<String>,
        examples: Vec<String>,
    ) {
        let key = headword.to_lowercase();
        let slot = self.entries.entry(key).or_insert_with(|| DictEntry {
            headword: headword.to_string(),
            ipa: ipa.clone(),
            meanings: Vec::new(),
            examples: Vec::new(),
        });
        if slot.ipa.is_none() {
            slot.ipa = ipa;
        }
        for m in meanings {
            if slot.meanings.len() < 3 && !slot.meanings.contains(&m) {
                slot.meanings.push(m);
            }
        }
        for ex in examples {
            if slot.examples.len() < 2 && !slot.examples.contains(&ex) {
                slot.examples.push(ex);
            }
        }
    }
}

fn non_empty(s: &str) -> Option<String> {
    let t = s.trim();
    if t.is_empty() {
        None
    } else {
        Some(t.to_string())
    }
}

/// A gloss without its closing `.`, `;` or `,`. `...` and `v.v.` stay.
pub(crate) fn bare_gloss(gloss: &str) -> &str {
    let mut g = gloss.trim();
    while !g.ends_with("...") && !g.ends_with("v.v.") {
        let Some(rest) = g.strip_suffix(['.', ';', ',']) else {
            break;
        };
        g = rest.trim_end();
    }
    g
}

pub(crate) fn join_glosses<'a>(glosses: impl Iterator<Item = &'a str>) -> String {
    glosses
        .map(bare_gloss)
        .filter(|g| !g.is_empty())
        .collect::<Vec<_>>()
        .join("; ")
}

fn entry_to_result(e: &DictEntry) -> LookupResult {
    LookupResult {
        headword: e.headword.clone(),
        meaning: join_glosses(e.meanings.iter().map(String::as_str)),
        ipa: e.ipa.clone(),
        examples: e.examples.clone(),
        sentence_translation: None,
        kind: None,
        source_sentence: None,
        context_sentence: None,
    }
}

fn english_stem_candidates(word: &str) -> Vec<String> {
    let mut out = Vec::new();
    if word.contains(' ') || !word.is_ascii() || word.len() <= 3 {
        return out;
    }
    if let Some(s) = word.strip_suffix("ies")
        && s.len() >= 2
    {
        out.push(format!("{s}y"));
    }
    if let Some(s) = word.strip_suffix("es")
        && s.len() >= 2
    {
        out.push(s.to_string());
    }
    if let Some(s) = word.strip_suffix('s')
        && s.len() >= 2
    {
        out.push(s.to_string());
    }
    if let Some(s) = word.strip_suffix("ed")
        && s.len() >= 2
    {
        out.push(s.to_string());
        out.push(format!("{s}e"));
    }
    if let Some(s) = word.strip_suffix("ing")
        && s.len() >= 3
    {
        out.push(s.to_string());
        out.push(format!("{s}e"));
        // e.g. "running" -> "runn" -> "run"
        let bytes = s.as_bytes();
        if bytes.len() >= 2 && bytes[bytes.len() - 1] == bytes[bytes.len() - 2] {
            out.push(s[..s.len() - 1].to_string());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_tsv_dictionary_and_resolves_inflections() {
        let tsv = "\
# comment
steep\t/stiːp/\tngâm cho ngấm\tLet the tea steep.
run\t/rʌn/\tchạy
";
        let dict = LocalDict::parse_tsv(tsv);
        assert_eq!(dict.len(), 2);

        let r1 = dict.lookup("Steep").expect("exact lookup");
        assert_eq!(r1.ipa.as_deref(), Some("/stiːp/"));
        assert_eq!(r1.meaning, "ngâm cho ngấm");
        assert_eq!(r1.examples, vec!["Let the tea steep."]);

        let r2 = dict.lookup("running").expect("inflected lookup");
        assert_eq!(r2.headword, "run");
    }

    #[test]
    fn the_shipped_dictionaries_fill_in_after_the_users_own() {
        let root = std::env::temp_dir().join(format!("steep-dirs-{}", std::process::id()));
        let (own, shipped) = (root.join("own"), root.join("shipped"));
        std::fs::create_dir_all(&own).unwrap();
        std::fs::create_dir_all(&shipped).unwrap();
        std::fs::write(own.join("mine.tsv"), "steep\tngâm trà\n").unwrap();
        std::fs::write(shipped.join("a.tsv"), "steep\tdốc\nrun\tchạy\n").unwrap();
        std::fs::write(shipped.join("cedict_ts.u8"), "").unwrap();

        let dict = LocalDict::load_dirs(&[own.clone(), shipped.clone()]).unwrap();
        assert_eq!(dict.lookup("steep").unwrap().meaning, "ngâm trà; dốc");
        assert_eq!(dict.lookup("run").unwrap().meaning, "chạy");

        let dirs = [own.clone(), shipped.clone()];
        let found = first_file(&dirs, "cedict_ts.u8");
        assert_eq!(found, Some(shipped.join("cedict_ts.u8")));
        std::fs::write(own.join("cedict_ts.u8"), "").unwrap();
        assert_eq!(
            first_file(&dirs, "cedict_ts.u8"),
            Some(own.join("cedict_ts.u8"))
        );
        assert_eq!(first_file(&dirs, "absent"), None);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn parses_kaikki_wiktionary_jsonl() {
        let jsonl = r#"{"word":"ubiquitous","sounds":[{"ipa":"/juːˈbɪk.wɪ.təs/"}],"senses":[{"glosses":["Being everywhere at once."],"examples":[{"text":"Smartphones are ubiquitous."}]}]}"#;
        let dict = LocalDict::parse_kaikki_jsonl(jsonl);
        let res = dict.lookup("ubiquitous").expect("kaikki hit");
        assert_eq!(res.ipa.as_deref(), Some("/juːˈbɪk.wɪ.təs/"));
        assert_eq!(res.meaning, "Being everywhere at once");
        assert_eq!(res.examples, vec!["Smartphones are ubiquitous."]);
    }

    #[test]
    fn joined_meanings_drop_their_end_punctuation() {
        let jsonl = r#"{"word":"steep","senses":[{"glosses":["Dốc."]},{"glosses":["Ngâm, v.v."]},{"glosses":["Ngấm dần..."]}]}"#;
        let meaning = |jsonl| {
            LocalDict::parse_kaikki_jsonl(jsonl)
                .lookup("steep")
                .unwrap()
                .meaning
        };
        assert_eq!(meaning(jsonl), "Dốc; Ngâm, v.v.; Ngấm dần...");

        let jsonl =
            r#"{"word":"steep","senses":[{"glosses":["Hay nhặng xị;"]},{"glosses":["Bao đầy,"]}]}"#;
        assert_eq!(meaning(jsonl), "Hay nhặng xị; Bao đầy");
    }
}
