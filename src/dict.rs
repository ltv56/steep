use std::fs::File;
use std::io::{BufRead, BufReader};
use std::os::windows::fs::FileExt;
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

/// Holds only the words and where their lines are. An entry is read when looked up.
#[derive(Debug, Default)]
pub struct LocalDict {
    sources: Vec<(Format, Text)>,
    /// Every line's lowercase headword, end to end.
    keys: String,
    /// Sorted by key; lines of one key keep the order they were loaded in.
    lines: Vec<Line>,
    words: usize,
}

#[derive(Debug, Clone, Copy)]
enum Format {
    Tsv,
    Kaikki,
}

#[derive(Debug)]
enum Text {
    File(File),
    Memory(Vec<u8>),
}

#[derive(Debug)]
struct Line {
    key: u32,
    key_len: u16,
    source: u16,
    offset: u32,
    len: u32,
}

impl Text {
    fn read(&self, offset: u32, len: u32) -> Option<String> {
        let start = offset as usize;
        let bytes = match self {
            Text::Memory(text) => text.get(start..start + len as usize)?.to_vec(),
            Text::File(file) => {
                let mut bytes = vec![0; len as usize];
                let mut done = 0;
                while done < bytes.len() {
                    let at = u64::from(offset) + done as u64;
                    match file.seek_read(&mut bytes[done..], at).ok()? {
                        0 => return None,
                        n => done += n,
                    }
                }
                bytes
            }
        };
        String::from_utf8(bytes).ok()
    }
}

/// One line's part of an entry.
struct Parsed {
    headword: String,
    ipa: Option<String>,
    meanings: Vec<String>,
    examples: Vec<String>,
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
            dict.index_dir(dir);
        }
        dict.sort();
        (!dict.is_empty()).then_some(dict)
    }

    fn index_dir(&mut self, dir: &Path) {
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
            let format = match ext.as_str() {
                "tsv" => Format::Tsv,
                "jsonl" => Format::Kaikki,
                _ => continue,
            };
            if let Ok(file) = File::open(&path) {
                self.index(format, BufReader::new(&file));
                self.sources.push((format, Text::File(file)));
            }
        }
    }

    pub fn parse_tsv(content: &str) -> Self {
        Self::parse(Format::Tsv, content)
    }

    pub fn parse_kaikki_jsonl(content: &str) -> Self {
        Self::parse(Format::Kaikki, content)
    }

    fn parse(format: Format, content: &str) -> Self {
        let mut dict = Self::default();
        dict.index(format, content.as_bytes());
        dict.sources
            .push((format, Text::Memory(content.as_bytes().to_vec())));
        dict.sort();
        dict
    }

    /// Records where each usable line of the next source is.
    fn index(&mut self, format: Format, mut reader: impl BufRead) {
        let source = self.sources.len() as u16;
        let mut offset = 0usize;
        let mut bytes = Vec::new();
        while reader.read_until(b'\n', &mut bytes).is_ok_and(|n| n > 0) {
            let Ok(line) = std::str::from_utf8(&bytes) else {
                break;
            };
            // Offsets are `u32`: the rest of a file over 4 GiB is left out.
            let (Ok(at), Ok(len)) = (u32::try_from(offset), u32::try_from(bytes.len())) else {
                break;
            };
            if let Some(parsed) = format.parse_line(line) {
                let key = parsed.headword.to_lowercase();
                if let Ok(key_len) = u16::try_from(key.len()) {
                    self.lines.push(Line {
                        key: self.keys.len() as u32,
                        key_len,
                        source,
                        offset: at,
                        len,
                    });
                    self.keys.push_str(&key);
                }
            }
            offset += bytes.len();
            bytes.clear();
        }
    }

    fn sort(&mut self) {
        let keys = &self.keys;
        self.lines
            .sort_by(|a, b| key_of(keys, a).cmp(key_of(keys, b)));
        self.words = self
            .lines
            .chunk_by(|a, b| key_of(keys, a) == key_of(keys, b))
            .count();
        self.lines.shrink_to_fit();
        self.keys.shrink_to_fit();
    }

    pub fn len(&self) -> usize {
        self.words
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// Looks up `query` case-insensitively, falling back to basic English inflections
    /// (`-s`, `-es`, `-ed`, `-ing`) when an exact match is absent.
    pub fn lookup(&self, query: &str) -> Option<LookupResult> {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return None;
        }
        if let Some(entry) = self.entry(&q) {
            return Some(entry_to_result(&entry));
        }
        for stem in english_stem_candidates(&q) {
            if let Some(entry) = self.entry(&stem) {
                return Some(entry_to_result(&entry));
            }
        }
        None
    }

    /// Reads and merges the lines of `key`.
    fn entry(&self, key: &str) -> Option<DictEntry> {
        let first = self
            .lines
            .partition_point(|line| key_of(&self.keys, line) < key);
        let mut found = None;
        for line in self.lines[first..]
            .iter()
            .take_while(|line| key_of(&self.keys, line) == key)
        {
            let (format, text) = &self.sources[usize::from(line.source)];
            let Some(parsed) = text
                .read(line.offset, line.len)
                .and_then(|line| format.parse_line(&line))
            else {
                continue;
            };
            // The file may have changed since it was indexed.
            if parsed.headword.to_lowercase() == key {
                merge(&mut found, parsed);
            }
        }
        found
    }
}

impl Format {
    fn parse_line(self, line: &str) -> Option<Parsed> {
        match self {
            Format::Tsv => parse_tsv_line(line),
            Format::Kaikki => parse_kaikki_line(line),
        }
    }
}

fn key_of<'a>(keys: &'a str, line: &Line) -> &'a str {
    &keys[line.key as usize..][..usize::from(line.key_len)]
}

fn parse_tsv_line(line: &str) -> Option<Parsed> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    let cols: Vec<&str> = trimmed.split('\t').collect();
    let (headword, ipa, meaning, example) = match cols.as_slice() {
        [w, m] => (w.trim(), None, m.trim(), None),
        [w, ipa, m] => (w.trim(), non_empty(ipa), m.trim(), None),
        [w, ipa, m, ex, ..] => (w.trim(), non_empty(ipa), m.trim(), non_empty(ex)),
        _ => return None,
    };
    if headword.is_empty() || meaning.is_empty() {
        return None;
    }
    Some(Parsed {
        headword: headword.to_string(),
        ipa,
        meanings: vec![meaning.to_string()],
        examples: example.into_iter().collect(),
    })
}

fn parse_kaikki_line(line: &str) -> Option<Parsed> {
    let parsed = serde_json::from_str::<KaikkiLine>(line.trim()).ok()?;
    let word = parsed
        .word
        .as_deref()
        .map(str::trim)
        .filter(|w| !w.is_empty())?;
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
    (!meanings.is_empty()).then(|| Parsed {
        headword: word.to_string(),
        ipa,
        meanings,
        examples,
    })
}

/// The first line gives the headword; later ones fill up to three meanings and two examples.
fn merge(entry: &mut Option<DictEntry>, line: Parsed) {
    let slot = entry.get_or_insert_with(|| DictEntry {
        headword: line.headword,
        ipa: None,
        meanings: Vec::new(),
        examples: Vec::new(),
    });
    if slot.ipa.is_none() {
        slot.ipa = line.ipa;
    }
    for m in line.meanings {
        if slot.meanings.len() < 3 && !slot.meanings.contains(&m) {
            slot.meanings.push(m);
        }
    }
    for ex in line.examples {
        if slot.examples.len() < 2 && !slot.examples.contains(&ex) {
            slot.examples.push(ex);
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

    /// A folder of its own for one test, holding one dictionary.
    fn folder_with(test: &str, name: &str, content: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("steep-{test}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(name), content).unwrap();
        dir
    }

    #[test]
    fn entries_are_read_from_the_file_when_looked_up() {
        let dir = folder_with("on-disk", "a.tsv", "steep\tdốc\n");
        let dict = LocalDict::load_dirs(std::slice::from_ref(&dir)).unwrap();
        // Edited by hand while loaded: no entry is better than another word's.
        std::fs::write(dir.join("a.tsv"), "other\tkhác\n").unwrap();
        assert_eq!(dict.lookup("steep"), None);
        drop(dict);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_loaded_dictionary_can_be_replaced_by_a_download() {
        let dir = folder_with("replace", "a.tsv", "steep\tdốc\n");
        let dict = LocalDict::load_dirs(std::slice::from_ref(&dir)).unwrap();
        std::fs::write(dir.join("a.tsv.part"), "run\tchạy\nsteep\tngâm\n").unwrap();
        std::fs::rename(dir.join("a.tsv.part"), dir.join("a.tsv")).unwrap();
        assert_eq!(dict.lookup("steep").unwrap().meaning, "dốc");
        drop(dict);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn lines_of_one_word_merge_from_a_file_with_crlf_and_no_last_newline() {
        let dir = folder_with(
            "crlf",
            "a.tsv",
            "Steep\tdốc\r\nrun\tchạy\r\nsteep\t/stiːp/\tngâm",
        );
        let dict = LocalDict::load_dirs(std::slice::from_ref(&dir)).unwrap();
        let found = dict.lookup("steep").unwrap();
        assert_eq!(found.headword, "Steep");
        assert_eq!(found.meaning, "dốc; ngâm");
        assert_eq!(found.ipa.as_deref(), Some("/stiːp/"));
        assert_eq!(dict.len(), 2);
        drop(dict);
        std::fs::remove_dir_all(&dir).unwrap();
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
