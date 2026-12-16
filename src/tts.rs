use std::sync::{OnceLock, mpsc};
use std::thread;

use windows::Win32::Media::Speech::{
    ISpVoice, SPF_ASYNC, SPF_IS_XML, SPF_PURGEBEFORESPEAK, SpVoice,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::core::PCWSTR;

use crate::chinese::contains_cjk;

static TTS_TX: OnceLock<mpsc::Sender<String>> = OnceLock::new();

/// Extracts the primary speakable headword (stripping parenthesized variants like `"学习 (學習)"`)
/// and wraps it in a SAPI5 `<lang>` XML tag (`804` for Chinese, `409` for English).
pub fn build_sapi_xml(raw_headword: &str) -> Option<String> {
    let primary = raw_headword
        .split(" (")
        .next()
        .unwrap_or(raw_headword)
        .trim();
    if primary.is_empty() {
        return None;
    }
    let lang_id = if contains_cjk(primary) { "804" } else { "409" };
    let escaped = primary
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;");
    Some(format!("<lang langid=\"{lang_id}\">{escaped}</lang>"))
}

/// Speaks `text` asynchronously on a persistent Windows SAPI5 COM worker thread,
/// purging any in-progress utterance immediately if clicked again.
pub fn speak_async(text: &str) {
    let Some(xml) = build_sapi_xml(text) else {
        return;
    };
    let tx = TTS_TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<String>();
        thread::spawn(move || unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            if let Ok(voice) = CoCreateInstance::<_, ISpVoice>(&SpVoice, None, CLSCTX_ALL) {
                let flags = (SPF_ASYNC.0 | SPF_PURGEBEFORESPEAK.0 | SPF_IS_XML.0) as u32;
                while let Ok(utterance) = rx.recv() {
                    let mut wide: Vec<u16> = utterance.encode_utf16().collect();
                    wide.push(0);
                    let _ = voice.Speak(PCWSTR(wide.as_ptr()), flags, None);
                }
            }
            CoUninitialize();
        });
        tx
    });
    let _ = tx.send(xml);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_sapi_xml_for_english_and_chinese_and_strips_parenthesized_trad() {
        assert_eq!(
            build_sapi_xml("ubiquitous"),
            Some("<lang langid=\"409\">ubiquitous</lang>".into())
        );
        assert_eq!(
            build_sapi_xml("学习 (學習)"),
            Some("<lang langid=\"804\">学习</lang>".into())
        );
        assert_eq!(build_sapi_xml("   "), None);
    }
}
