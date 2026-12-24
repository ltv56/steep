# steep

A Windows tray app for learning English and Chinese from what you read every day: look a word up anywhere, keep it, review it with FSRS-5 and listening cards, then use it in your own sentences. No streaks, no exam-score chasing.

The interface and the explanations are in **Vietnamese**.

| Look a word up | Chinese, with tone colours |
|---|---|
| ![Popup with the Vietnamese meanings of "reluctant"](docs/images/lookup-en.png) | ![Popup with pinyin and the meaning of each word in a Chinese sentence](docs/images/lookup-zh.png) |

| Review it later | First run |
|---|---|
| ![Review card with the word, its sentence, the meaning and four ratings](docs/images/review.png) | ![Setup window offering offline dictionaries or an API key](docs/images/setup.png) |

## How it works

**1. Look up.** Select text in any Windows app and double-tap `CapsLock`. A small popup shows the meaning beside it without taking focus. It can read the word aloud, show examples, and show Chinese with tone-coloured pinyin.

**2. Understand.** With an API key, the meaning fits the sentence you are reading, and whole sentences can be translated. Where an app lets steep read its text, **Câu** shows the sentence around your word with its translation. Without a key, or in the tray's offline mode, offline dictionaries answer.

**3. Keep.** Press **+** to save. When an offline dictionary gives several meanings, each has its own **+**. Each meaning of a word gets its own cards, scheduled with FSRS-5:

- word → meaning, with the sentence you found it in
- fill the gap, when there is an example to use
- meaning → word, from the next day
- listen and guess, from two days later

At most 10 new cards and 60 reviews a day, so a break leaves no mountain to climb.

Tray → **Sổ từ…** opens the wordbook: search your words and meanings, filter by language, see each meaning with its sentence and how well you remember the word, hear it, fix a meaning or add a note, and delete a meaning or a whole word.

**4. Use.** Put the words to work from a terminal:

| Command | What it does |
|---|---|
| `steep --write` | Write a sentence with a saved word and get it corrected |
| `steep --journal` | A three-sentence daily journal |
| `steep --speak` | Answer a speaking prompt by typing, and get feedback |
| `steep --sub <file>` | Study a `.srt`, `.vtt` or `.ass` subtitle file |
| `steep --words` | Search your saved words |
| `steep --export anki <file>` | Export to Anki (or `csv`) |

`steep --help` lists everything. Writing, journal and speaking need an API key.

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

## In terminals

- A full-screen program that handles the mouse itself (many TUIs) draws its own selection, which the terminal cannot copy. Hold `Shift` while selecting, then double-tap `CapsLock`.
- In Windows Terminal a single `CapsLock` toggles about half a second late: steep waits to see whether it is a double tap, because the key would clear the selection.

## Your data and privacy

- Everything you save is in `%LOCALAPPDATA%\steep` on your PC. There is no account and no telemetry.
- The lookup history keeps the text you looked up, the sentence around it, and the name and window title of the app it came from.
- With an API key, the selected text and that one sentence are sent to the service you configured. Nothing else around the selection is sent. With writing or speaking practice, what you type is sent too. In offline mode nothing is sent.
- The API key is stored as plain text in `config.json`.

## Uninstall

Untick **Khởi động cùng Windows**, quit from the tray, then delete the program folder and `%LOCALAPPDATA%\steep` (this removes your saved words; export them first with `--export`).

## Build from source

Rust and Win32 (Direct2D, DirectWrite, SAPI voices), with SQLite.

```powershell
cargo build --release
.\target\release\steep.exe
```

See [docs/testing.md](docs/testing.md) for configuration, offline dictionaries and CLI usage.

## License

MIT — see [LICENSE](LICENSE).
