//! Finds a dictionary's lines by word. Only the words and where their lines are stay in
//! memory; a line is read when looked up.

use std::fs::File;
use std::io::BufRead;
use std::os::windows::fs::FileExt;

#[derive(Debug)]
pub(crate) enum Text {
    File(File),
    Memory(Vec<u8>),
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

#[derive(Debug)]
struct Line {
    key: u32,
    key_len: u16,
    source: u16,
    offset: u32,
    len: u32,
}

/// Add every source, then `sort`, then look up.
#[derive(Debug, Default)]
pub(crate) struct LineIndex {
    sources: Vec<Text>,
    /// Every line's keys, end to end.
    keys: String,
    /// Sorted by key; lines of one key keep the order they were added in.
    lines: Vec<Line>,
}

impl LineIndex {
    /// Indexes the next source under the keys `keys_of` gives each line. `reader` reads the
    /// same bytes as `text`. On an error, the lines before it stay indexed.
    pub fn add<K>(
        &mut self,
        text: Text,
        mut reader: impl BufRead,
        mut keys_of: impl FnMut(&str) -> K,
    ) -> Result<(), String>
    where
        K: IntoIterator<Item = String>,
    {
        let source = self.sources.len() as u16;
        self.sources.push(text);
        let mut offset = 0usize;
        let mut bytes = Vec::new();
        while reader
            .read_until(b'\n', &mut bytes)
            .map_err(|e| e.to_string())?
            > 0
        {
            let line = std::str::from_utf8(&bytes).map_err(|e| e.to_string())?;
            // Offsets are `u32`, which covers 4 GiB.
            let (Ok(at), Ok(len)) = (u32::try_from(offset), u32::try_from(bytes.len())) else {
                return Err("file is over 4 GiB".into());
            };
            for key in keys_of(line) {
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
        Ok(())
    }

    pub fn sort(&mut self) {
        let keys = &self.keys;
        self.lines
            .sort_by(|a, b| key_of(keys, a).cmp(key_of(keys, b)));
        self.lines.shrink_to_fit();
        self.keys.shrink_to_fit();
    }

    /// The number of different keys.
    pub fn len(&self) -> usize {
        self.lines
            .chunk_by(|a, b| key_of(&self.keys, a) == key_of(&self.keys, b))
            .count()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// The lines under `key`, each with the number of its source. A line that can no longer
    /// be read is skipped; the caller checks that it still holds `key`.
    pub fn lines<'a>(&'a self, key: &'a str) -> impl Iterator<Item = (usize, String)> + 'a {
        let first = self
            .lines
            .partition_point(|line| key_of(&self.keys, line) < key);
        self.lines[first..]
            .iter()
            .take_while(move |line| key_of(&self.keys, line) == key)
            .filter_map(|line| {
                let source = usize::from(line.source);
                Some((source, self.sources[source].read(line.offset, line.len)?))
            })
    }
}

fn key_of<'a>(keys: &'a str, line: &Line) -> &'a str {
    &keys[line.key as usize..][..usize::from(line.key_len)]
}
