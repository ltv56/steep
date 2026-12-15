# Manual testing

## 1. Configure an LLM key

Either set an environment variable (any one of these):

```powershell
$env:GEMINI_API_KEY = "your-key"
# or
$env:OPENAI_API_KEY = "your-key"
```

Or create `%LOCALAPPDATA%\steep\config.json`:

```json
{
  "api_base": "https://generativelanguage.googleapis.com/v1beta/openai",
  "api_key": "your-key",
  "model": "gemini-2.5-flash-lite",
  "target_lang": "vi"
}
```

## 2. Quick CLI test

```powershell
cargo run -- --lookup ubiquitous
cargo run -- --history 5
```

Run the same `--lookup ubiquitous` a second time to verify `[cache]` hits SQLite without calling the LLM.

## 3. Passive overlay test (CapsLock ×2)

```powershell
cargo run
```

Highlight any English word or sentence in Chrome, Neutrino, or Notepad and press `CapsLock` twice within 400ms:
- A dark monochrome pill appears near the cursor without stealing focus.
- Click **Ví dụ** to expand/collapse examples; click **+ Lưu** to toggle saved state.
- Click anywhere outside or press `Esc` to dismiss.
