# Offline dictionaries

Recommended set for a Vietnamese learner. steep reads them from `%LOCALAPPDATA%\steep\dicts\`. The tray item **Tải từ điển offline…** (or `steep.exe --download-dicts`) fetches both and loads them right away. A file you copy there by hand (tray: **Thư mục từ điển**) is loaded at the next start. Restart steep after editing one too.

| Language | Dictionary | Size | Licence |
|---|---|---|---|
| Chinese → Vietnamese | [CVDICT](https://github.com/ph0ngp/CVDICT) | 10 MB | CC BY-SA 4.0 |
| English → Vietnamese | [Vietnamese Wiktionary](https://kaikki.org/viwiktionary/), English entries, about 119,000 words | 23 MB | CC BY-SA 4.0, GFDL |

## Install

Users take the `-with-dictionaries` zip from the releases page: its `dicts` folder sits beside `steep.exe` and needs no setup. steep reads the folder in `%LOCALAPPDATA%` first and the shipped one after it.

To add them by hand from the source code:

```powershell
$dicts = "$env:LOCALAPPDATA\steep\dicts"
New-Item -ItemType Directory -Force $dicts | Out-Null
Invoke-WebRequest https://raw.githubusercontent.com/ph0ngp/CVDICT/master/CVDICT.u8 -OutFile "$dicts\cedict_ts.u8"
python tools/make-en-vi.py    # needs Python 3; run from the repository
```

Quit steep from the tray before you replace a dictionary by hand: it reads the files while it runs.

## What offline lookup does and does not do

- With an API key, the answer comes from the model; the dictionaries answer only when the request fails or in offline mode.
- English: up to two meanings for each part of speech, six in all, each with its own **+**. The sentence around the word does not pick one.
- Phrasal verbs and idioms are mostly missing (`call off`, `give up`). Inflected forms may only say which word they come from (`went`: past of `go`).
- Chinese: a sentence is split into words and each word gets its first meaning. CVDICT is largely machine-translated, so expect some errors.
- Sentence translation needs an API key.

## Memory

steep keeps only the words and where their lines are; an entry is read from the file when you look it up. Measured on 2026-12-23, Windows 11, release build, private bytes: no dictionary 4 MB, CVDICT 9 MB (14 MB after 400 lookups), CVDICT and English 12 MB (18 MB after 400 lookups).
