use std::sync::{OnceLock, mpsc};
use std::thread;

use windows::Win32::Media::Speech::{
    ISpObjectToken, ISpObjectTokenCategory, ISpVoice, SPF_ASYNC, SPF_IS_NOT_XML,
    SPF_PURGEBEFORESPEAK, SpObjectTokenCategory, SpVoice,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize,
};
use windows::core::{PCWSTR, Result as WinResult, w};

use crate::chinese::contains_cjk;

const EN_US: u16 = 0x409;
const ZH_CN: u16 = 0x804;

// Voices added from Windows Settings can show up only under OneCore.
const VOICE_CATEGORIES: [PCWSTR; 2] = [
    w!("HKEY_LOCAL_MACHINE\\SOFTWARE\\Microsoft\\Speech\\Voices"),
    w!("HKEY_LOCAL_MACHINE\\SOFTWARE\\Microsoft\\Speech_OneCore\\Voices"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MissingVoice {
    English,
    Chinese,
}

static TTS_TX: OnceLock<mpsc::Sender<(String, u16)>> = OnceLock::new();

/// Returns the headword to read (parenthesized variants like `"学习 (學習)"` stripped)
/// and the language id of the voice it needs.
fn speakable(raw_headword: &str) -> Option<(&str, u16)> {
    let primary = raw_headword
        .split(" (")
        .next()
        .unwrap_or(raw_headword)
        .trim();
    if primary.is_empty() {
        return None;
    }
    let lang = if contains_cjk(primary) { ZH_CN } else { EN_US };
    Some((primary, lang))
}

/// A sentence as `speak_async` takes it: `" ("` ends the spoken part of a headword,
/// not of a sentence.
pub fn whole_sentence(sentence: &str) -> String {
    sentence.replace(" (", "\u{a0}(")
}

/// Lower is better. `attr` is SAPI's `Language` attribute, hex ids separated by `;`.
fn voice_rank(attr: &str, wanted: u16) -> Option<u8> {
    attr.split(';')
        .filter_map(|id| u16::from_str_radix(id.trim(), 16).ok())
        .filter_map(|id| match id {
            _ if id == wanted => Some(0),
            // Hong Kong and Macau voices are Cantonese.
            0x0c04 | 0x1404 => None,
            _ if id & 0x3ff == wanted & 0x3ff => Some(1),
            _ => None,
        })
        .min()
}

unsafe fn token_language(token: &ISpObjectToken) -> WinResult<String> {
    unsafe {
        let value = token
            .OpenKey(w!("Attributes"))?
            .GetStringValue(w!("Language"))?;
        let text = value.to_string().unwrap_or_default();
        CoTaskMemFree(Some(value.0 as *const _));
        Ok(text)
    }
}

unsafe fn category_tokens(id: PCWSTR) -> WinResult<Vec<ISpObjectToken>> {
    unsafe {
        let category: ISpObjectTokenCategory =
            CoCreateInstance(&SpObjectTokenCategory, None, CLSCTX_ALL)?;
        category.SetId(id, false)?;
        let list = category.EnumTokens(PCWSTR::null(), PCWSTR::null())?;
        let mut tokens = Vec::new();
        loop {
            let mut token = None;
            if list.Next(1, &mut token, None).is_err() {
                break;
            }
            let Some(token) = token else { break };
            tokens.push(token);
        }
        Ok(tokens)
    }
}

/// Best installed voice for `wanted`. The user's default voice wins a tie.
/// COM must be initialized on the calling thread.
unsafe fn find_voice(wanted: u16) -> Option<ISpObjectToken> {
    unsafe {
        let default = CoCreateInstance::<_, ISpVoice>(&SpVoice, None, CLSCTX_ALL)
            .and_then(|voice| voice.GetVoice())
            .ok();
        default
            .into_iter()
            .chain(
                VOICE_CATEGORIES
                    .into_iter()
                    .filter_map(|id| category_tokens(id).ok())
                    .flatten(),
            )
            .filter_map(|token| {
                let rank = voice_rank(&token_language(&token).ok()?, wanted)?;
                Some((rank, token))
            })
            .min_by_key(|(rank, _)| *rank)
            .map(|(_, token)| token)
    }
}

/// Speaks `text` asynchronously on a persistent Windows SAPI5 COM worker thread,
/// purging any in-progress utterance immediately if clicked again.
/// COM must be initialized on the calling thread.
pub fn speak_async(text: &str) -> Result<(), MissingVoice> {
    let Some((word, lang)) = speakable(text) else {
        return Ok(());
    };
    // Looked up on every click, so a voice added while running is picked up.
    if unsafe { find_voice(lang) }.is_none() {
        return Err(if lang == ZH_CN {
            MissingVoice::Chinese
        } else {
            MissingVoice::English
        });
    }
    let tx = TTS_TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<(String, u16)>();
        thread::spawn(move || unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            if let Ok(voice) = CoCreateInstance::<_, ISpVoice>(&SpVoice, None, CLSCTX_ALL) {
                let flags = (SPF_ASYNC.0 | SPF_PURGEBEFORESPEAK.0 | SPF_IS_NOT_XML.0) as u32;
                while let Ok((word, lang)) = rx.recv() {
                    let Some(token) = find_voice(lang) else {
                        continue;
                    };
                    if voice.SetVoice(&token).is_err() {
                        continue;
                    }
                    let wide: Vec<u16> = word.encode_utf16().chain(Some(0)).collect();
                    let _ = voice.Speak(PCWSTR(wide.as_ptr()), flags, None);
                }
            }
            CoUninitialize();
        });
        tx
    });
    let _ = tx.send((word.to_string(), lang));
    Ok(())
}

/// `speak_async` for a command that has not set up COM.
pub fn speak_from_console(text: &str) -> Result<(), MissingVoice> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    speak_async(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_language_and_strips_parenthesized_trad() {
        assert_eq!(speakable("ubiquitous"), Some(("ubiquitous", EN_US)));
        assert_eq!(speakable("学习 (學習)"), Some(("学习", ZH_CN)));
        assert_eq!(speakable("   "), None);
    }

    #[test]
    fn reads_a_sentence_past_its_parentheses() {
        let sentence = whole_sentence("Run it (again) today.");
        let spoken = speakable(&sentence).map(|(text, _)| text);
        assert_eq!(spoken, Some("Run it\u{a0}(again) today."));
    }

    #[test]
    fn ranks_voices_by_windows_language_id() {
        assert_eq!(voice_rank("409", 0x409), Some(0));
        assert_eq!(voice_rank("409;9", 0x409), Some(0));
        // en-GB and zh-TW still beat having no voice
        assert_eq!(voice_rank("809", 0x409), Some(1));
        assert_eq!(voice_rank("404", 0x804), Some(1));
        // Cantonese voices read Mandarin text wrong
        assert_eq!(voice_rank("C04", 0x804), None);
        assert_eq!(voice_rank("42A", 0x409), None);
        assert_eq!(voice_rank("", 0x409), None);
    }

    #[test]
    #[ignore = "needs the OneCore-only Vietnamese voice on this machine"]
    fn finds_voice_registered_only_under_onecore() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            assert!(find_voice(0x42a).is_some());
        }
    }
}
