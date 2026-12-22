//! How steep behaves as a Windows program: one copy at a time and no stray console.

use std::os::windows::io::{FromRawHandle, OwnedHandle};

use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
use windows::Win32::System::Console::{FreeConsole, GetConsoleProcessList};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{MB_ICONINFORMATION, MB_OK, MessageBoxW};
use windows::core::{HSTRING, w};

/// Held for as long as this is the running copy.
pub struct Instance(#[allow(dead_code)] OwnedHandle);

/// `None` when another process of this session already holds `name`.
pub fn single_instance(name: &str) -> Result<Option<Instance>, String> {
    unsafe {
        let handle = CreateMutexW(None, false, &HSTRING::from(name))
            .map_err(|e| format!("single instance check: {e}"))?;
        let taken = GetLastError() == ERROR_ALREADY_EXISTS;
        let handle = OwnedHandle::from_raw_handle(handle.0);
        Ok((!taken).then(|| Instance(handle)))
    }
}

fn console_processes() -> u32 {
    let mut ids = [0u32; 2];
    unsafe { GetConsoleProcessList(&mut ids) }
}

/// A double-click on Windows before 11 24H2 opens a console only for steep. Close it.
pub fn drop_own_console() {
    if console_processes() == 1 {
        let _ = unsafe { FreeConsole() };
    }
}

/// Says `message` where the user can see it: the console if there is one, else a dialog.
pub fn tell(message: &str) {
    if console_processes() > 0 {
        eprintln!("steep: {message}");
        return;
    }
    unsafe {
        MessageBoxW(
            None,
            &HSTRING::from(message),
            w!("steep"),
            MB_OK | MB_ICONINFORMATION,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_holder_of_a_name_at_a_time() {
        let name = format!("Local\\steep-test-{}", std::process::id());
        let first = single_instance(&name).unwrap();
        assert!(first.is_some());
        assert!(single_instance(&name).unwrap().is_none());
        drop(first);
        assert!(single_instance(&name).unwrap().is_some());
    }
}
