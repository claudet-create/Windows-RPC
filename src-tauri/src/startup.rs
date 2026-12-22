//! Starting with Windows, through the current user's Run key.
use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegDeleteKeyValueW, RegSetKeyValueW};
use windows::core::{HSTRING, Result, w};

/// Tells a start with Windows from one by hand.
pub const ARG: &str = "--startup";

pub fn set(name: &str, on: bool) -> Result<()> {
    let (key, name) = (w!(r"Software\Microsoft\Windows\CurrentVersion\Run"), HSTRING::from(name));
    unsafe {
        if on {
            let command = HSTRING::from(format!("\"{}\" {ARG}", std::env::current_exe()?.display()));
            RegSetKeyValueW(HKEY_CURRENT_USER, key, &name, REG_SZ.0, Some(command.as_ptr() as _), (command.len() as u32 + 1) * 2).ok()
        } else {
            let gone = RegDeleteKeyValueW(HKEY_CURRENT_USER, key, &name);
            if gone == ERROR_FILE_NOT_FOUND { Ok(()) } else { gone.ok() }
        }
    }
}
