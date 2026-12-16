//! Available space for the account writing the download directory.

use std::io;
use std::path::Path;

/// Checks an existing directory on a known platform. The value is advisory because
/// free space can change, and it describes only the download volume.
pub fn available_bytes(directory: &Path) -> io::Result<Option<u64>> {
    #[cfg(unix)]
    {
        use std::{ffi::CString, mem::MaybeUninit, os::unix::ffi::OsStrExt};

        let directory = CString::new(directory.as_os_str().as_bytes())?;
        let mut info = MaybeUninit::<libc::statvfs>::uninit();
        // statvfs fills the output struct on success.
        if unsafe { libc::statvfs(directory.as_ptr(), info.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let info = unsafe { info.assume_init() };
        let bytes = u128::from(info.f_bavail) * u128::from(info.f_frsize);
        Ok(Some(u64::try_from(bytes).unwrap_or(u64::MAX)))
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows::{core::PCWSTR, Win32::Storage::FileSystem::GetDiskFreeSpaceExW};

        let directory: Vec<_> = directory.as_os_str().encode_wide().chain([0]).collect();
        let mut bytes = 0;
        // The UTF-16 input lives through the call, and only the caller's quota is requested.
        unsafe { GetDiskFreeSpaceExW(PCWSTR(directory.as_ptr()), Some(&mut bytes), None, None) }
            .map_err(io::Error::other)?;
        Ok(Some(bytes))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = directory;
        Ok(None)
    }
}
