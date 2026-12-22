//! "Start with Windows": a value under the user's Run key.

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
};
use windows::core::{HSTRING, PCWSTR};

pub const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

/// The command `key` starts for steep, if any.
pub fn registered(key: &str) -> Option<String> {
    let mut buffer = [0u16; 1024];
    let mut bytes = size_of_val(&buffer) as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &HSTRING::from(key),
            &HSTRING::from("steep"),
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    (status == ERROR_SUCCESS).then(|| {
        String::from_utf16_lossy(&buffer[..bytes as usize / 2])
            .trim_end_matches('\0')
            .to_string()
    })
}

/// Registers `command`, or removes the entry when `command` is `None`.
pub fn set(key: &str, command: Option<&str>) -> Result<(), String> {
    let key = HSTRING::from(key);
    let name = HSTRING::from("steep");
    let status = unsafe {
        match command {
            Some(command) => {
                let wide: Vec<u16> = command.encode_utf16().chain(Some(0)).collect();
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    &key,
                    &name,
                    REG_SZ.0,
                    Some(wide.as_ptr().cast()),
                    (wide.len() * 2) as u32,
                )
            }
            None => RegDeleteKeyValueW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), &name),
        }
    };
    if status == ERROR_SUCCESS || (command.is_none() && status == ERROR_FILE_NOT_FOUND) {
        Ok(())
    } else {
        Err(format!("registry error {}", status.0))
    }
}

/// The command that starts this exe.
pub fn own_command() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| format!("cannot find steep.exe: {e}"))?;
    Ok(format!("\"{}\"", exe.display()))
}

#[cfg(test)]
mod tests {
    use windows::Win32::System::Registry::RegDeleteKeyW;

    use super::*;

    #[test]
    fn registers_and_removes_the_start_command() {
        let key = format!(r"Software\steep-test-{}", std::process::id());
        assert_eq!(registered(&key), None);
        set(&key, None).unwrap();
        let command = r#""C:\Program Files\steep\steep.exe""#;
        set(&key, Some(command)).unwrap();
        assert_eq!(registered(&key).as_deref(), Some(command));
        set(&key, None).unwrap();
        assert_eq!(registered(&key), None);
        unsafe {
            let _ = RegDeleteKeyW(HKEY_CURRENT_USER, &HSTRING::from(key));
        }
    }
}
