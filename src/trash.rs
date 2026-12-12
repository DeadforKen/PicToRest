//! Move files to the Recycle Bin.
//!
//! On Windows this asks the shell to delete with undo support, so the file can
//! be restored. Read-only files are handled by the shell. Elsewhere the file is
//! removed directly, because there is no standard recycle bin.

use std::path::Path;

use crate::error::{AppError, Result};

/// Delete one file. On Windows it goes to the Recycle Bin, never a hard delete.
#[cfg(windows)]
pub fn delete(path: &Path) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::{
        FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, SHFILEOPSTRUCTW,
        SHFileOperationW,
    };

    if !path.exists() {
        return Err(AppError::io(
            path,
            std::io::Error::new(std::io::ErrorKind::NotFound, "el archivo ya no existe"),
        ));
    }

    // The shell wants a list of paths, each separated by a null and ended with
    // an extra null.
    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    wide.push(0);
    wide.push(0);

    let mut operation: SHFILEOPSTRUCTW = unsafe { std::mem::zeroed() };
    operation.wFunc = FO_DELETE;
    operation.pFrom = wide.as_ptr();
    operation.fFlags = (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT) as u16;

    let code = unsafe { SHFileOperationW(&mut operation) };
    if code != 0 {
        return Err(AppError::Other(format!(
            "Windows no pudo mover el archivo a la papelera (codigo {code})"
        )));
    }
    if operation.fAnyOperationsAborted != 0 {
        return Err(AppError::Other(
            "la operacion hacia la papelera se cancelo".to_owned(),
        ));
    }
    Ok(())
}

/// Delete one file on platforms without a standard Recycle Bin.
#[cfg(not(windows))]
pub fn delete(path: &Path) -> Result<()> {
    std::fs::remove_file(path).map_err(|error| AppError::io(path, error))
}
