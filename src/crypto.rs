use std::ffi::c_void;
use std::ptr;

use anyhow::{Result, anyhow};
use base64::Engine;

const PREFIX: &str = "dpapi:";

#[repr(C)]
#[derive(Default)]
struct DataBlob {
    cb_data: u32,
    pb_data: *mut u8,
}

unsafe extern "system" {
    #[link_name = "CryptProtectData"]
    fn crypt_protect_data(
        data_in: *const DataBlob,
        description: *const u16,
        optional_entropy: *const DataBlob,
        reserved: *mut c_void,
        prompt_struct: *mut c_void,
        flags: u32,
        data_out: *mut DataBlob,
    ) -> i32;

    #[link_name = "CryptUnprotectData"]
    fn crypt_unprotect_data(
        data_in: *const DataBlob,
        description_out: *mut *mut u16,
        optional_entropy: *const DataBlob,
        reserved: *mut c_void,
        prompt_struct: *mut c_void,
        flags: u32,
        data_out: *mut DataBlob,
    ) -> i32;

    #[link_name = "LocalFree"]
    fn local_free(memory: *mut c_void) -> *mut c_void;
}

#[link(name = "Crypt32")]
unsafe extern "system" {}

#[link(name = "Kernel32")]
unsafe extern "system" {}

pub fn encrypt(text: &str) -> Result<String> {
    if text.is_empty() {
        return Ok(String::new());
    }
    let mut input = text.as_bytes().to_vec();
    let input_blob = DataBlob {
        cb_data: input.len() as u32,
        pb_data: input.as_mut_ptr(),
    };
    let mut output = DataBlob::default();
    let ok = unsafe {
        crypt_protect_data(
            &input_blob,
            ptr::null(),
            ptr::null(),
            ptr::null_mut(),
            ptr::null_mut(),
            0,
            &mut output,
        )
    };
    if ok == 0 {
        return Err(anyhow!(
            "Windows DPAPI-kon konden de waarde niet versleutelen"
        ));
    }
    let bytes =
        unsafe { std::slice::from_raw_parts(output.pb_data, output.cb_data as usize) }.to_vec();
    unsafe {
        local_free(output.pb_data.cast());
    }
    Ok(format!(
        "{PREFIX}{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    ))
}

pub fn decrypt(stored: &str) -> String {
    if !stored.starts_with(PREFIX) {
        return stored.to_owned();
    }
    let Some(raw) = base64::engine::general_purpose::STANDARD
        .decode(&stored[PREFIX.len()..])
        .ok()
    else {
        return String::new();
    };
    let mut raw = raw;
    let input_blob = DataBlob {
        cb_data: raw.len() as u32,
        pb_data: raw.as_mut_ptr(),
    };
    let mut output = DataBlob::default();
    let ok = unsafe {
        crypt_unprotect_data(
            &input_blob,
            ptr::null_mut(),
            ptr::null(),
            ptr::null_mut(),
            ptr::null_mut(),
            0,
            &mut output,
        )
    };
    if ok == 0 {
        return String::new();
    }
    let bytes = unsafe { std::slice::from_raw_parts(output.pb_data, output.cb_data as usize) };
    let text = String::from_utf8_lossy(bytes).into_owned();
    unsafe {
        local_free(output.pb_data.cast());
    }
    text
}
