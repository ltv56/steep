//! How steep behaves as a Windows program: one copy at a time and no stray console.

use std::os::windows::io::{FromRawHandle, OwnedHandle};

use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
use windows::Win32::System::Console::{
    CONSOLE_MODE, FreeConsole, GetConsoleMode, GetConsoleProcessList, GetStdHandle,
    STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle,
};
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
    if console_processes() != 1 {
        return;
    }
    // Left alone, the handles to it dangle. Windows gives their values to the next things
    // opened, and a later print then fails and panics.
    let on_console = [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE].map(|id| unsafe {
        let mut mode = CONSOLE_MODE::default();
        GetStdHandle(id)
            .is_ok_and(|handle| GetConsoleMode(handle, &mut mode).is_ok())
            .then_some(id)
    });
    let _ = unsafe { FreeConsole() };
    for id in on_console.into_iter().flatten() {
        let _ = unsafe { SetStdHandle(id, HANDLE::default()) };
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
    use std::os::windows::io::IntoRawHandle;
    use std::os::windows::process::CommandExt;
    use std::process::Command;
    use windows::Win32::System::Threading::CREATE_NO_WINDOW;

    #[test]
    fn only_one_holder_of_a_name_at_a_time() {
        let name = format!("Local\\steep-test-{}", std::process::id());
        let first = single_instance(&name).unwrap();
        assert!(first.is_some());
        assert!(single_instance(&name).unwrap().is_none());
        drop(first);
        assert!(single_instance(&name).unwrap().is_some());
    }

    /// Runs in a process of its own, with a console nobody else is on.
    #[test]
    fn a_dropped_console_leaves_no_dangling_handles() {
        const CHILD: &str = "STEEP_TEST_OWN_CONSOLE";
        if std::env::var_os(CHILD).is_none() {
            let status = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "app::tests::a_dropped_console_leaves_no_dangling_handles",
                ])
                .env(CHILD, "1")
                .creation_flags(CREATE_NO_WINDOW.0)
                .status()
                .unwrap();
            assert!(status.success(), "{status}");
            return;
        }
        let open = |path: &str| {
            std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(path)
                .unwrap()
                .into_raw_handle()
        };
        let console = HANDLE(open("CONOUT$"));
        // A redirected stream is not the console's, so it has to survive.
        let redirected = HANDLE(open("NUL"));
        unsafe {
            SetStdHandle(STD_OUTPUT_HANDLE, console).unwrap();
            SetStdHandle(STD_ERROR_HANDLE, redirected).unwrap();
        }
        assert_eq!(console_processes(), 1);

        drop_own_console();

        let handle = |id| unsafe { GetStdHandle(id) }.unwrap_or_default();
        assert_eq!(handle(STD_OUTPUT_HANDLE), HANDLE::default());
        assert_eq!(handle(STD_ERROR_HANDLE), redirected);
    }
}
