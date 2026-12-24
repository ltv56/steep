use std::path::Path;

use crate::storage::WordSummary;

/// Formats wordbook entries as RFC-4180 CSV.
pub fn to_csv(words: &[WordSummary]) -> String {
    let mut out = String::from("headword,lang,meaning,ipa,context,note,reps,stability\n");
    for w in words {
        let cols = [
            csv_cell(&w.headword),
            csv_cell(&w.lang),
            csv_cell(&w.meaning),
            csv_cell(w.ipa.as_deref().unwrap_or("")),
            csv_cell(w.context.as_deref().unwrap_or("")),
            csv_cell(w.note.as_deref().unwrap_or("")),
            w.reps.to_string(),
            format!("{:.2}", w.stability),
        ];
        out.push_str(&cols.join(","));
        out.push('\n');
    }
    out
}

/// Formats wordbook entries as an Anki-ready UTF-8 tab-separated import file.
/// Columns: Front (headword), Back (meaning), Pronunciation (IPA/pinyin), Context+Note, Tags.
pub fn to_anki_tsv(words: &[WordSummary]) -> String {
    let mut out = String::from("#separator:tab\n#html:false\n#tags column:5\n");
    for w in words {
        let extra = match (&w.context, &w.note) {
            (Some(c), Some(n)) if !c.is_empty() && !n.is_empty() => format!("{c} | {n}"),
            (Some(c), _) if !c.is_empty() => c.clone(),
            (_, Some(n)) if !n.is_empty() => n.clone(),
            _ => String::new(),
        };
        let tag = format!("steep steep::{}", w.lang.trim().to_lowercase());
        let cols = [
            tsv_cell(&w.headword),
            tsv_cell(&w.meaning),
            tsv_cell(w.ipa.as_deref().unwrap_or("")),
            tsv_cell(&extra),
            tsv_cell(&tag),
        ];
        out.push_str(&cols.join("\t"));
        out.push('\n');
    }
    out
}

pub fn write_export(path: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create export directory: {e}"))?;
    }
    std::fs::write(path, content)
        .map_err(|e| format!("failed to write export file {}: {e}", path.display()))
}

fn csv_cell(raw: &str) -> String {
    if raw.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", raw.replace('"', "\"\""))
    } else {
        raw.to_string()
    }
}

fn tsv_cell(raw: &str) -> String {
    raw.replace(['\t', '\r', '\n'], " ").trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_words() -> Vec<WordSummary> {
        vec![
            WordSummary {
                headword: "steep".into(),
                lang: "en".into(),
                meaning: "ngâm, hãm \"trà\"".into(),
                meanings: vec!["ngâm, hãm \"trà\"".into()],
                ipa: Some("/stiːp/".into()),
                context: Some("Let ideas steep naturally.".into()),
                note: Some("forms: steeped".into()),
                card_count: 3,
                reps: 4,
                stability: 14.5,
                due_at: 1_700_000_000,
            },
            WordSummary {
                headword: "学习".into(),
                lang: "zh".into(),
                meaning: "học tập".into(),
                meanings: vec!["học tập".into()],
                ipa: Some("xué xí".into()),
                context: None,
                note: None,
                card_count: 2,
                reps: 1,
                stability: 3.17,
                due_at: 1_700_000_000,
            },
        ]
    }

    #[test]
    fn exports_rfc4180_csv_with_proper_quoting() {
        let csv = to_csv(&sample_words());
        let lines: Vec<&str> = csv.lines().collect();
        assert_eq!(lines.len(), 3);
        assert!(lines[1].contains("\"ngâm, hãm \"\"trà\"\"\""));
        assert!(lines[2].starts_with("学习,zh,học tập,xué xí,"));
    }

    #[test]
    fn exports_anki_tsv_with_headers_and_language_tags() {
        let tsv = to_anki_tsv(&sample_words());
        assert!(tsv.starts_with("#separator:tab\n#html:false\n#tags column:5\n"));
        assert!(tsv.contains("steep\tngâm, hãm \"trà\"\t/stiːp/\tLet ideas steep naturally. | forms: steeped\tsteep steep::en"));
        assert!(tsv.contains("学习\thọc tập\txué xí\t\tsteep steep::zh"));
    }
}
