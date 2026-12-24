# Manual testing

## 1. Configure an LLM key

Right-click the tray icon, choose **Thiết lập (API key, từ điển)…**, open **Dùng API key**, pick the service, paste the key and press **Lưu key** (or edit the file with **Mở file cài đặt**). The next lookup uses it; no restart. The file is `%LOCALAPPDATA%\steep\config.json`:

```json
{
  "api_base": "https://api.deepseek.com/v1",
  "api_key": "your-key",
  "model": "deepseek-flash",
  "target_lang": "vi"
}
```

Any OpenAI-compatible endpoint works. For Gemini use `https://generativelanguage.googleapis.com/v1beta/openai` with `gemini-3.5-flash-lite`. An environment variable (`STEEP_API_KEY`, `GEMINI_API_KEY` or `OPENAI_API_KEY`) takes precedence over the file.

Without any key, steep still looks words up in the offline dictionaries (section 5); sentence translation and writing feedback need a key.

First run: with no key and no dictionary, the setup window opens (`steep --welcome` shows it any time).

## 2. Quick CLI test

```powershell
cargo run -- --lookup ubiquitous
cargo run -- --lookup 学习 --offline
cargo run -- --lookup-popup ubiquitous
cargo run -- --history 5
```

Run the same `--lookup ubiquitous` a second time to verify `[cache]` hits SQLite without calling the LLM.

## 3. Passive overlay test (CapsLock ×2)

```powershell
cargo run
```

Highlight any English word or sentence in Chrome, Neutrino, or Notepad and press `CapsLock` twice within 400ms:
- A dark monochrome pill appears just below the selected text without stealing focus, even when the pointer is elsewhere. Try a selection near the bottom of the screen and check that the pill opens above it. An app that provides no selection coordinates uses the pointer.
- Click **Ví dụ** to expand/collapse examples; click **+ Lưu** to save the word + cloze card to SQLite and update `%LOCALAPPDATA%\edgebar\status\steep.json`.
- Save a word, then look it up in a sentence where it means something else: the button reads **+ Nghĩa mới** and a line **Đã lưu: …** shows the saved meaning. Click it to save the new one (the button turns green), click again to remove only that meaning. A word never saved shows no line.
- A refused save: with the popup open, lock the database (with the sqlite3 command-line tool, `sqlite3 "$env:LOCALAPPDATA\steep\steep.db"`, then `BEGIN IMMEDIATE;`) and press `+`. After about 3 seconds the button goes back and the popup says **Chưa lưu được. Bấm lại để thử.** Type `ROLLBACK;` and press it again.
- Click **Nghe** on a word whose language has no installed voice (for Chinese, a PC without a Chinese voice): the popup shows a note and **Mở cài đặt giọng nói**, which opens Settings > Time & language > Speech. After adding the voice, **Nghe** should read the word without restarting steep.
- Click anywhere outside or press `Esc` to dismiss.

## 4. Passive FSRS review popup

```powershell
cargo run -- --review
```

- Opens a small review card near the right edge (next to `edgebar`).
- A speaker button sits next to the word and next to the sentence; `R` reads the word and `S` the sentence. Nothing is read on its own. A `Nghĩa → Từ` or cloze card has no button until the answer shows. Try an English and a Chinese card. Without a voice for the language, the card shows a note and **Mở cài đặt giọng nói**.
- Each saved meaning also gets a `Nghe → Nghĩa` card, due two days after saving (words saved earlier get one right away). It hides the word and reads it once when the popup has focus; `R` replays. Without a voice it shows the word instead.
- Press `Space` (or click) to reveal the answer, then press `1`–`4` (`Quên` / `Khó` / `Được` / `Dễ`).
- A `Từ → Nghĩa` card shows its saved sentence under the word, with the word highlighted, so two meanings of one word look different. A `Nghĩa → Từ` card shows the sentence only with the answer.
- If saving fails, the answer and rating buttons stay visible with a retry message. Rate again after storage becomes available.
- Switch to another window. The same card dims and shows `Bấm vào thẻ để tiếp tục ôn.`. Click the card to bring it back into focus, then continue with Space or `1`–`4`.
- Press `Esc` while the review popup is focused to close it. Use `--review-cli` for terminal review and `--status` to print due counts.
## 5. Offline dictionaries (CC-CEDICT / CVDICT / Kaikki Wiktionary / TSV)

Place any of the following in `%LOCALAPPDATA%\steep\dicts\`:
- `cedict_ts.u8` (CC-CEDICT or `ph0ngp/CVDICT`) for Chinese lookup, segmentation, and tone-colored pinyin.
- Any `*.jsonl` (Kaikki.org Wiktionary dump) or `*.tsv` (`word\tipa\tmeaning[\texample]`) for English/multilingual offline lookups.

Then run `cargo run -- --lookup 学习 --offline` or `cargo run -- --lookup steep --offline`.

For CVDICT, compare `学习` and `學習`, then look up `我学习中文！`. Check that the two spellings return the same first definition and pinyin, and that the sentence shows separate glosses for `我`, `学习`, and `中文`.

To save one meaning at a time, keep `steep --offline` running and use `steep --lookup-popup <word> --offline`:
- `address`: each meaning has its own `+`. Press the second one, then look the word up again: only that row shows the check mark. Press it to remove the meaning.
- `上级`: `cấp trên` and `cấp cao` are separate rows, with no `LT:` row.
- `send`: long meanings scroll with the mouse wheel, and the buttons move with them.
- `我学习中文`: a sentence keeps one `+` at the top.

## 6. Output practice (sentence writing & 3-sentence journal)

```powershell
cargo run -- --write ubiquitous
cargo run -- --journal en
cargo run -- --outputs 5
```

Without a `<word>` argument, `--write` automatically picks the next saved card that has been reviewed at least twice.

## 7. Topic decks & natural speaking practice

```powershell
cargo run -- --topics
cargo run -- --topics list
cargo run -- --topics enable education
cargo run -- --speak education short
```

Drop extra topic packs (such as an Academic Word List JSON) into `%LOCALAPPDATA%\steep\topics\*.json` to load them alongside the 35 built-in topics.

## 8. Subtitle sentence mining & Fluency sprint

```powershell
cargo run -- --sub path\to\video.srt
cargo run -- --fluency 10
```

## 9. Wordbook management & CSV / Anki export

Tray menu → **Sổ từ…** (or `steep --wordbook`). By hand:

- Choosing **Sổ từ…** again brings the open window to the front.
- Save a word with the popup while the wordbook is open, then click the wordbook: the word is there.
- Search with a Vietnamese input method: `đ` finds a meaning written with `Đ`. `Esc` clears the box, a second `Esc` closes the window.
- The mouse wheel scrolls the list and the detail separately.
- Click a meaning or the note and type: **Lưu** lights up. `Enter` or `Esc` leaves a meaning, `Esc` leaves the note. A meaning the word already has, or an empty one, is refused with a reason.
- Close with text not saved: the bar asks **Ở lại** / **Đóng, bỏ thay đổi**.
- **Xoá từ** (or the `Delete` key) and the **×** on a meaning ask first and say how many cards go.
- Delete a word while its review card is open: rating that card moves to the next one.
- The speaker button reads the word; without a voice for the language it offers the speech settings.
- Move the window between two screens with different scaling, also while typing in a field.

From a terminal:

```powershell
cargo run -- --words
cargo run -- --words --lang zh
cargo run -- --word-edit steep --note "also: steep tea"
# A word with several meanings: pick one by the number --words shows
cargo run -- --word-edit run --meaning "vận hành" --sense 2
cargo run -- --word-merge run running
cargo run -- --export csv .\steep-words.csv
cargo run -- --export anki .\steep-anki.txt
```

## 10. Selection kinds, terminals and clipboard

```powershell
cargo test --lib clipboard_snapshot -- --ignored   # uses a private clipboard
cargo run -- --lookup "They had to call off the meeting."
cargo run -- --lookup "https://example.com"        # nothing to look up
```

By hand, with steep running:

- In Windows Terminal, conhost, Git Bash and the VS Code terminal, run `ping -t 127.0.0.1` and double-tap CapsLock with nothing selected. The ping must keep running.
- In Windows Terminal, select a word and double-tap CapsLock: the selection stays and the popup shows the word. A single CapsLock there still toggles, about half a second late.
- Start VS Code fresh, run the ping in its terminal and double-tap CapsLock as the first lookup. The ping must keep running.
- Copy an image or a file, look up a word in a Chromium app, then paste: the image or file is still there.
- Select a long paragraph and scroll the translation with the mouse wheel.
- In Windows Terminal, tap CapsLock once and type at once: the letters come out in the new case, in order.

## 11. Install and first run

- With `%LOCALAPPDATA%\steep` renamed away, double-click `steep.exe`: no console window, a tray icon, and a dialog that says how to set it up.
- Start it a second time: a dialog says it is already running.
- Tray menu: **Mở file cài đặt** opens the config in Notepad; after saving a key, the next lookup works without a restart.
- Setup window: both tabs, each service fills its address and model, **Hiện** shows the key, saving writes the file, **Để sau**/Esc change nothing.
- Review card: **✕** closes it, also before the card has focus. **Thư mục từ điển** opens the folder.
- Tray menu: **Tải từ điển offline…** opens the setup window on the offline tab; **Tải từ điển** shows the file, size and a bar. **Huỷ** or closing the window cancels. After it finishes, an offline lookup works without a restart.
- A wrong model name or key: the popup says which to check (with no offline dictionary installed).
- Tick **Khởi động cùng Windows**, sign out and in: steep is in the tray. Untick it again.
- Save a word: the tray tooltip and the menu show the number of due cards within a minute.
- `steep --version` in a terminal prints the version.

