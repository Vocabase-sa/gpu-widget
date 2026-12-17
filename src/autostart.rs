use std::env;
use windows::{
    core::*,
    Win32::{Foundation::ERROR_FILE_NOT_FOUND, System::Registry::*},
};

const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
fn expected_value() -> String {
    format!("\"{}\"", env::current_exe().unwrap_or_default().display())
}

pub fn enable() -> windows::core::Result<()> {
    unsafe {
        let mut key = HKEY::default();
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            0,
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut key,
            None,
        )
        .ok()?;
        let value: Vec<u16> = expected_value().encode_utf16().chain([0]).collect();
        RegSetValueExW(
            key,
            w!("GpuWidget"),
            0,
            REG_SZ,
            Some(std::slice::from_raw_parts(
                value.as_ptr() as *const u8,
                value.len() * 2,
            )),
        )
        .ok()?;
        RegCloseKey(key).ok()?;
        Ok(())
    }
}
pub fn disable() -> windows::core::Result<()> {
    unsafe {
        let mut key = HKEY::default();
        let open = RegOpenKeyExW(HKEY_CURRENT_USER, RUN_KEY, 0, KEY_SET_VALUE, &mut key);
        if open == ERROR_FILE_NOT_FOUND {
            return Ok(());
        }
        open.ok()?;
        let result = RegDeleteValueW(key, w!("GpuWidget"));
        RegCloseKey(key).ok()?;
        if result == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            result.ok()
        }
    }
}
pub fn is_enabled() -> bool {
    unsafe {
        let mut key = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, RUN_KEY, 0, KEY_QUERY_VALUE, &mut key).is_err() {
            return false;
        }
        let mut size = 0;
        if RegGetValueW(
            key,
            None,
            w!("GpuWidget"),
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut size),
        )
        .is_err()
        {
            let _ = RegCloseKey(key).ok();
            return false;
        }
        // REG_SZ = UTF-16 : tampon de u16 (taille rendue en octets).
        let mut value = vec![0u16; (size as usize).div_ceil(2)];
        let ok = RegGetValueW(
            key,
            None,
            w!("GpuWidget"),
            RRF_RT_REG_SZ,
            None,
            Some(value.as_mut_ptr() as *mut _),
            Some(&mut size),
        )
        .is_ok();
        let _ = RegCloseKey(key).ok();
        ok && String::from_utf16_lossy(&value)
            .trim_end_matches('\0')
            .eq_ignore_ascii_case(&expected_value())
    }
}
