# steep

Local-first desktop app for learning languages from daily life — instant lookup anywhere, FSRS-5 review, and real speaking & writing practice. No streaks, no exam-score chasing.

Built in pure Rust + Win32 Direct2D/DirectWrite + SQLite (`rusqlite`) + Windows SAPI5 TTS for low overhead in passive mode.

## Core loop: Encounter → Understand → Keep → Use

- **Instant passive lookup (`CapsLock ×2`)**: highlight text in any Windows app (UI Automation first, copy shortcut + clipboard restore fallback; `Ctrl+Insert` in terminals so a running program is not interrupted) → non-focus-stealing monochrome overlay with contextual meaning, multi-word chunk detection, IPA / tone-colored pinyin, native **Nghe** (SAPI5 TTS), optional **Ví dụ**, and **+ Lưu** (nudges `+ Lưu (×N)` after 3+ repeat lookups).
- **Context sentence**: where the app exposes its text through UI Automation, a lookup also reads the one sentence around the selection. That sentence is sent to the LLM with the selection, kept in the local history and saved on the card. **Câu** shows it with its translation. Nothing else around the selection is sent.
- **FSRS-5 spaced repetition**: zero-dependency 19-parameter FSRS-5 (both short-term same-day `w_17`/`w_18` and long-term), local-midnight daily caps (10 new / 60 review, no backlog mountain), card interleaving to prevent semantic interference, rotating Cloze contexts (`source` vs `AI Example`), `+1d` productive `Meaning → Word` cards, `+2d` listening cards, and read-aloud buttons on every card.
- **Chinese & offline dictionaries**: CC-CEDICT / `ph0ngp/CVDICT` offline lookup, Forward Maximum Matching segmentation, tone-colored pinyin (1–5), plus Kaikki.org Wiktionary `.jsonl` and `.tsv` offline dictionaries in `%LOCALAPPDATA%\steep\dicts\`. Strict `--offline` / `offline_only` mode guarantees zero network calls.
- **Active output & topics**: sentence writing with immediate modified-output retry (`--write`), 3-sentence daily journal (`--journal`), 35 built-in everyday topics + local `%LOCALAPPDATA%\steep\topics\*.json` packs (e.g. AWL), natural speaking feedback (`--speak`), subtitle mining (`.srt`/`.vtt`/`.ass` via `--sub`), and read-aloud fluency sprints (`--fluency`).
- **Wordbook & export**: search, edit, merge inflected forms, delete, and export to RFC-4180 CSV or Anki TSV (`--words`, `--word-edit`, `--word-merge`, `--export`).
- **System tray & Edgebar IPC**: tray icon with quick review & live offline toggle, atomic `%LOCALAPPDATA%\edgebar\status\steep.json`, and `--lookup-popup <text>` via `WM_COPYDATA` (`SendMessageTimeoutW`).

## In terminals

- A full-screen program that handles the mouse itself (many TUIs) draws its own selection, which the terminal cannot copy. Hold `Shift` while selecting, then double-tap `CapsLock`.
- In Windows Terminal a single `CapsLock` toggles about half a second late: steep waits to see whether it is a double tap, because the key would clear the selection.

## Quick start

```powershell
cargo build --release
.\target\release\steep.exe
```

See [docs/testing.md](docs/testing.md) for LLM API key configuration, offline dictionary setup, and CLI usage.

## License

MIT — see [LICENSE](LICENSE).
