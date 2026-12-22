//! Fetches the recommended offline dictionaries, for a copy that did not ship with them.

use std::fs::File;
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::time::Duration;

use flate2::read::GzDecoder;
use serde_json::{Value, json};

use crate::chinese::Cedict;
use crate::dict::default_dicts_dir;
use crate::llm::http_agent;

const CVDICT_URL: &str = "https://raw.githubusercontent.com/ph0ngp/CVDICT/master/CVDICT.u8";
const WIKTIONARY_URL: &str = "https://kaikki.org/viwiktionary/raw-wiktextract-data.jsonl.gz";
const TIMEOUT: Duration = Duration::from_secs(15 * 60);
/// Far above the real files; stops a wrong server from filling the disk.
const MAX_BYTES: u64 = 500 * 1024 * 1024;

const NOTICE: &str = "cedict_ts.u8: CVDICT by Phong Phan, https://github.com/ph0ngp/CVDICT, from CC-CEDICT. \
CC BY-SA 4.0.\r\n\
en-vi.jsonl: English entries of the Vietnamese Wiktionary, extracted by https://kaikki.org/viwiktionary/ \
and trimmed by steep. CC BY-SA 4.0 and GFDL.\r\n";

/// Shared with whoever shows the download.
#[derive(Default)]
pub struct Progress {
    /// Which file, from 1. 0 before the first.
    pub step: AtomicU8,
    /// Bytes of the current file, and its size if the server said.
    pub done: AtomicU64,
    pub total: AtomicU64,
    pub cancelled: AtomicBool,
}

impl Progress {
    pub fn percent(&self) -> u32 {
        let done = self.done.load(Ordering::Relaxed);
        let total = self.total.load(Ordering::Relaxed);
        (done.min(total) * 100).checked_div(total).unwrap_or(0) as u32
    }

    fn start(&self, step: u8) {
        self.done.store(0, Ordering::Relaxed);
        self.total.store(0, Ordering::Relaxed);
        self.step.store(step, Ordering::Relaxed);
    }
}

struct Counted<'a, R> {
    inner: R,
    progress: &'a Progress,
}

impl<R: Read> Read for Counted<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.progress.cancelled.load(Ordering::Relaxed) {
            return Err(std::io::Error::other("đã huỷ"));
        }
        let n = self.inner.read(buf)?;
        self.progress.done.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }
}

static RUNNING: AtomicBool = AtomicBool::new(false);

pub fn is_downloading() -> bool {
    RUNNING.load(Ordering::Relaxed)
}

/// Downloads both dictionaries into the user's folder. Returns what was installed.
pub fn download_dictionaries(progress: &Progress) -> Result<String, String> {
    if RUNNING.swap(true, Ordering::SeqCst) {
        return Err("đang tải rồi".into());
    }
    let installed = install(progress);
    RUNNING.store(false, Ordering::SeqCst);
    installed
}

fn install(progress: &Progress) -> Result<String, String> {
    let dir = default_dicts_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("không tạo được {}: {e}", dir.display()))?;

    let chinese = dir.join("cedict_ts.u8");
    replace_file(&chinese, |file| {
        let mut text = Vec::new();
        progress.start(1);
        fetch(CVDICT_URL, progress)?
            .read_to_end(&mut text)
            .map_err(|e| format!("tải CVDICT bị ngắt: {e}"))?;
        // A page served in place of the file parses to nothing.
        let parsed = std::str::from_utf8(&text).map(Cedict::parse);
        if parsed.map_or(true, |dict| dict.is_empty()) {
            return Err("file CVDICT tải về không đúng định dạng".into());
        }
        file.write_all(&text).map_err(|e| e.to_string())
    })?;

    let mut words = 0;
    replace_file(&dir.join("en-vi.jsonl"), |file| {
        progress.start(2);
        let lines = BufReader::new(GzDecoder::new(fetch(WIKTIONARY_URL, progress)?));
        words = filter_english(lines, file)?;
        if words == 0 {
            return Err("không thấy từ tiếng Anh nào trong file tải về".into());
        }
        Ok(())
    })?;

    let _ = std::fs::write(dir.join("DICTIONARIES.txt"), NOTICE);
    Ok(format!("CVDICT (Trung - Việt) và {words} mục Anh - Việt"))
}

fn fetch<'a>(url: &str, progress: &'a Progress) -> Result<impl Read + use<'a>, String> {
    let response = http_agent(TIMEOUT)
        .get(url)
        // Compressed in transit, the size would be unknown.
        .header("Accept-Encoding", "identity")
        .call()
        .map_err(|e| format!("không tải được {url}: {e}"))?;
    let length = response
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok()?.parse().ok());
    progress.total.store(length.unwrap_or(0), Ordering::Relaxed);
    Ok(Counted {
        inner: response.into_body().into_reader().take(MAX_BYTES),
        progress,
    })
}

/// Writes beside `path` and renames on success, so a failure leaves the old file.
fn replace_file(
    path: &Path,
    write: impl FnOnce(&mut BufWriter<File>) -> Result<(), String>,
) -> Result<(), String> {
    let mut part = path.as_os_str().to_owned();
    part.push(".part");
    let part = std::path::PathBuf::from(part);
    let fail = |e: std::io::Error| format!("không ghi được {}: {e}", path.display());
    let done = File::create(&part).map_err(fail).and_then(|file| {
        let mut writer = BufWriter::new(file);
        write(&mut writer)?;
        writer.flush().map_err(fail)
    });
    let done = done.and_then(|()| std::fs::rename(&part, path).map_err(fail));
    if done.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    done
}

/// Keeps the English entries of a Wiktextract file that mixes every language, with the
/// fields `LocalDict` reads. Returns how many were written.
fn filter_english(lines: impl BufRead, out: &mut impl Write) -> Result<usize, String> {
    let mut count = 0;
    for line in lines.lines() {
        let line = line.map_err(|e| format!("tải từ điển bị ngắt: {e}"))?;
        let entry: Value = serde_json::from_str(&line)
            .map_err(|e| format!("file từ điển không đúng định dạng: {e}"))?;
        if entry["lang_code"] != "en" || entry["word"].as_str().is_none_or(str::is_empty) {
            continue;
        }
        let list = |value: &Value| value.as_array().cloned().unwrap_or_default();
        let senses: Vec<Value> = list(&entry["senses"])
            .iter()
            .filter(|sense| !list(&sense["glosses"]).is_empty())
            .take(3)
            .map(|sense| {
                let examples: Vec<Value> = list(&sense["examples"])
                    .iter()
                    .take(1)
                    .map(|example| json!({ "text": example["text"] }))
                    .collect();
                json!({ "glosses": sense["glosses"], "examples": examples })
            })
            .collect();
        if senses.is_empty() {
            continue;
        }
        let sounds: Vec<Value> = list(&entry["sounds"])
            .into_iter()
            .filter(|sound| sound["ipa"].is_string())
            .take(1)
            .collect();
        let record = json!({ "word": entry["word"], "sounds": sounds, "senses": senses });
        writeln!(out, "{record}").map_err(|e| format!("không ghi được từ điển: {e}"))?;
        count += 1;
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dict::LocalDict;

    const LINES: &str = concat!(
        r#"{"word":"run","lang_code":"en","sounds":[{"audio":"a.ogg"},{"ipa":"/rʌn/"}],"senses":[{"glosses":["Chạy."],"examples":[{"text":"I run."},{"text":"Run!"}]},{"tags":["x"]}]}"#,
        "\n",
        r#"{"word":"chat","lang_code":"fr","senses":[{"glosses":["Con mèo."]}]}"#,
        "\n",
        r#"{"word":"empty","lang_code":"en","senses":[{"tags":["x"]}]}"#,
        "\n",
    );

    #[test]
    fn keeps_only_english_entries_with_a_meaning() {
        let mut out = Vec::new();
        assert_eq!(filter_english(LINES.as_bytes(), &mut out).unwrap(), 1);
        let dict = LocalDict::parse_kaikki_jsonl(std::str::from_utf8(&out).unwrap());
        assert_eq!(dict.len(), 1);
        let run = dict.lookup("run").unwrap();
        assert_eq!(run.meaning, "Chạy.");
        assert_eq!(run.ipa.as_deref(), Some("/rʌn/"));
        assert_eq!(run.examples, vec!["I run."]);
        assert!(filter_english("not json\n".as_bytes(), &mut Vec::new()).is_err());
    }

    #[test]
    fn counts_bytes_and_stops_when_cancelled() {
        let progress = Progress::default();
        let mut reader = Counted {
            inner: &[0u8; 10][..],
            progress: &progress,
        };
        let mut four = [0u8; 4];
        reader.read_exact(&mut four).unwrap();
        assert_eq!(progress.done.load(Ordering::Relaxed), 4);
        progress.total.store(8, Ordering::Relaxed);
        assert_eq!(progress.percent(), 50);
        // A wrong or missing length never goes past the ends of the bar.
        progress.total.store(2, Ordering::Relaxed);
        assert_eq!(progress.percent(), 100);
        progress.total.store(0, Ordering::Relaxed);
        assert_eq!(progress.percent(), 0);

        progress.cancelled.store(true, Ordering::Relaxed);
        assert!(reader.read(&mut four).is_err());
    }

    #[test]
    fn a_failed_download_keeps_the_old_file() {
        let dir = std::env::temp_dir().join(format!("steep-download-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("d.txt");
        std::fs::write(&path, "old").unwrap();

        let failed = replace_file(&path, |file| {
            file.write_all(b"half").unwrap();
            Err("connection lost".into())
        });
        assert!(failed.is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "old");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);

        replace_file(&path, |file| {
            file.write_all(b"new").map_err(|e| e.to_string())
        })
        .unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
