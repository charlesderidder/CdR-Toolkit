use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::ptr;

use anyhow::Result;
use winreg::RegKey;
use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ};

pub fn is_admin() -> bool {
    unsafe { IsUserAnAdmin() != 0 }
}

pub fn relaunch_as_admin() -> Result<bool> {
    let exe = std::env::current_exe()?;
    let arguments = std::env::args().skip(1).collect::<Vec<_>>().join(" ");
    let operation = wide("runas");
    let file = wide_os(exe.as_os_str());
    let args = wide(&arguments);
    let result = unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            operation.as_ptr(),
            file.as_ptr(),
            args.as_ptr(),
            ptr::null(),
            1,
        )
    };
    Ok(result as isize > 32)
}

pub fn reboot_pending() -> bool {
    [
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\Component Based Servicing\RebootPending",
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\WindowsUpdate\Auto Update\RebootRequired",
    ]
    .iter()
    .any(|path| RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(path).is_ok())
        || RegKey::predef(HKEY_LOCAL_MACHINE)
            .open_subkey_with_flags(
                r"SYSTEM\CurrentControlSet\Control\Session Manager",
                KEY_READ,
            )
            .ok()
            .and_then(|key| key.get_raw_value("PendingFileRenameOperations").ok())
            .is_some()
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn wide_os(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain(std::iter::once(0)).collect()
}

unsafe extern "system" {
    #[link_name = "IsUserAnAdmin"]
    fn IsUserAnAdmin() -> i32;

    #[link_name = "ShellExecuteW"]
    fn ShellExecuteW(
        hwnd: *mut std::ffi::c_void,
        operation: *const u16,
        file: *const u16,
        parameters: *const u16,
        directory: *const u16,
        show: i32,
    ) -> *mut std::ffi::c_void;
}

#[link(name = "Shell32")]
unsafe extern "system" {}
