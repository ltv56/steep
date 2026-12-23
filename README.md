# steep

A Windows tray app for learning English and Chinese from what you read every day: look a word up anywhere, keep it, review it with FSRS-5 and listening cards, then use it in your own sentences. No streaks, no exam-score chasing.

The interface and the explanations are in **Vietnamese**.

| Look a word up | Chinese, with tone colours |
|---|---|
| ![Popup with the Vietnamese meanings of "reluctant"](docs/images/lookup-en.png) | ![Popup with pinyin and the meaning of each word in a Chinese sentence](docs/images/lookup-zh.png) |

| Review it later | First run |
|---|---|
| ![Review card with the word, its sentence, the meaning and four ratings](docs/images/review.png) | ![Setup window offering offline dictionaries or an API key](docs/images/setup.png) |

Built in pure Rust + Win32 Direct2D/DirectWrite + SQLite (`rusqlite`) + Windows SAPI5 TTS for low overhead in passive mode.

## Core loop: Encounter → Understand → Keep → Use

- **Instant passive lookup (`CapsLock ×2`)**: highlight text in any Windows app (UI Automation first, copy shortcut + clipboard restore fallback; `Ctrl+Insert` in terminals so a running program is not interrupted) → non-focus-stealing monochrome overlay with contextual meaning, multi-word chunk detection, IPA / tone-colored pinyin, native **Nghe** (SAPI5 TTS), optional **Ví dụ**, and **+ Lưu** (nudges `+ Lưu (×N)` after 3+ repeat lookups).
- **Context sentence**: where the app exposes its text through UI Automation, a lookup also reads the one sentence around the selection. That sentence is sent to the LLM with the selection, kept in the local history and saved on the card. **Câu** shows it with its translation. Nothing else around the selection is sent.
- **FSRS-5 spaced repetition**: zero-dependency 19-parameter FSRS-5 (both short-term same-day `w_17`/`w_18` and long-term), local-midnight daily caps (10 new / 60 review, no backlog mountain), card interleaving to prevent semantic interference, rotating Cloze contexts (`source` vs `AI Example`), `+1d` productive `Meaning → Word` cards, `+2d` listening cards, and read-aloud buttons on every card.
- **Chinese & offline dictionaries**: CC-CEDICT / `ph0ngp/CVDICT` offline lookup, Forward Maximum Matching segmentation, tone-colored pinyin (1–5), plus Kaikki.org Wiktionary `.jsonl` and `.tsv` offline dictionaries in `%LOCALAPPDATA%\steep\dicts\`. Strict `--offline` / `offline_only` mode guarantees zero network calls.
- **Active output & topics** (command line): sentence writing with immediate modified-output retry (`--write`), 3-sentence daily journal (`--journal`), 35 built-in everyday topics + local `%LOCALAPPDATA%\steep\topics\*.json` packs (e.g. AWL), feedback on a typed answer to a speaking prompt (`--speak`), subtitle mining (`.srt`/`.vtt`/`.ass` via `--sub`), and read-aloud fluency sprints (`--fluency`).
- **Wordbook & export**: search, edit, merge inflected forms, delete, and export to RFC-4180 CSV or Anki TSV (`--words`, `--word-edit`, `--word-merge`, `--export`).
- **System tray & Edgebar IPC**: tray icon with quick review & live offline toggle, atomic `%LOCALAPPDATA%\edgebar\status\steep.json`, and `--lookup-popup <text>` via `WM_COPYDATA` (`SendMessageTimeoutW`).

## In terminals

- A full-screen program that handles the mouse itself (many TUIs) draws its own selection, which the terminal cannot copy. Hold `Shift` while selecting, then double-tap `CapsLock`.
- In Windows Terminal a single `CapsLock` toggles about half a second late: steep waits to see whether it is a double tap, because the key would clear the selection.

## Install

Needs 64-bit Windows 10 or 11. Tested on Windows 11 only.

1. From the [releases page](https://github.com/ltv56/steep/releases), download one zip and unzip it into a folder you will keep:
   - `steep-<version>-windows-x64-with-dictionaries.zip` if you have no API key: offline English and Chinese work right away. About 12–20 MB of memory.
   - `steep-<version>-windows-x64.zip` if you have an API key: the program only. About 4–12 MB of memory.
2. Run `steep.exe`. It is not code-signed, so SmartScreen may warn: **More info** > **Run anyway**.
3. steep sits in the tray, next to the clock:
   - A setup window opens on the first run (later: tray → **Thiết lập**). Download the offline dictionaries there (about 45 MB), or paste an API key for DeepSeek, OpenAI, Gemini or Claude.
   - Another OpenAI-compatible service: open **Địa chỉ API và model** and type its address and model.
   - The model box takes any model name; the link under it opens the service's list. When a service retires a model, type a newer one there.
   - **Thư mục từ điển**: copy your own offline dictionaries there, then restart steep.

Without a key, words are looked up in the offline dictionaries only; see [docs/dictionaries.md](docs/dictionaries.md) for the recommended Chinese and English ones.

Reading aloud uses the Windows voices. If a language has none, the popup offers to open the speech settings.

## Your data and privacy

- Everything you save is in `%LOCALAPPDATA%\steep` on your PC. There is no account and no telemetry.
- The lookup history keeps the text you looked up, the sentence around it, and the name and window title of the app it came from.
- With an API key, the selected text and that one sentence are sent to the service you configured. With writing or speaking practice, what you type is sent too. In offline mode nothing is sent.
- The API key is stored as plain text in `config.json`.

## Uninstall

Untick **Khởi động cùng Windows**, quit from the tray, then delete the program folder and `%LOCALAPPDATA%\steep` (this removes your saved words; export them first with `--export`).

## Build from source

```powershell
cargo build --release
.\target\release\steep.exe
```

See [docs/testing.md](docs/testing.md) for configuration, offline dictionaries and CLI usage.

## License

MIT — see [LICENSE](LICENSE).
