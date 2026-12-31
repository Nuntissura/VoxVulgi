use std::fs::{File, OpenOptions};
use std::path::Path;

use super::is_path_link;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct FileIdentity {
    pub(super) bytes: u64,
    pub(super) stamp: String,
}

pub(super) fn probe(path: &Path) -> Result<FileIdentity, String> {
    identify(&open(path, false)?)
}

pub(super) fn identify(file: &File) -> Result<FileIdentity, String> {
    let metadata = file.metadata().map_err(|error| error.to_string())?;
    if !metadata.is_file() || is_path_link(&metadata) {
        return Err("The confirmed path no longer holds a regular file.".into());
    }
    Ok(FileIdentity {
        bytes: metadata.len(),
        stamp: native_stamp(file, &metadata)?,
    })
}

#[cfg(windows)]
pub(super) fn open(path: &Path, permanent: bool) -> Result<File, String> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{
        DELETE, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE,
        FILE_SHARE_READ, FILE_SHARE_WRITE,
    };

    let mut access = FILE_READ_ATTRIBUTES;
    let mut share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
    if permanent {
        access |= DELETE;
        share &= !FILE_SHARE_DELETE;
    }
    OpenOptions::new()
        .access_mode(access)
        .share_mode(share)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(|error| error.to_string())
}

#[cfg(not(windows))]
pub(super) fn open(path: &Path, _permanent: bool) -> Result<File, String> {
    OpenOptions::new()
        .read(true)
        .open(path)
        .map_err(|error| error.to_string())
}

#[cfg(windows)]
fn native_stamp(file: &File, _metadata: &std::fs::Metadata) -> Result<String, String> {
    use std::mem::{size_of, MaybeUninit};
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FileBasicInfo, FileIdInfo, GetFileInformationByHandleEx, FILE_BASIC_INFO, FILE_ID_INFO,
    };

    let handle = file.as_raw_handle();
    let mut id = MaybeUninit::<FILE_ID_INFO>::uninit();
    let mut basic = MaybeUninit::<FILE_BASIC_INFO>::uninit();
    let read = unsafe {
        GetFileInformationByHandleEx(
            handle,
            FileIdInfo,
            id.as_mut_ptr().cast(),
            size_of::<FILE_ID_INFO>() as u32,
        ) != 0
            && GetFileInformationByHandleEx(
                handle,
                FileBasicInfo,
                basic.as_mut_ptr().cast(),
                size_of::<FILE_BASIC_INFO>() as u32,
            ) != 0
    };
    if !read {
        return Err(format!(
            "Storage did not provide a file identity: {}",
            std::io::Error::last_os_error()
        ));
    }
    let (id, basic) = unsafe { (id.assume_init(), basic.assume_init()) };
    if id.FileId.Identifier == [0; 16] {
        return Err("Storage did not provide a usable file identifier.".into());
    }
    Ok(format!(
        "windows:{:016x}:{}:{:016x}",
        id.VolumeSerialNumber,
        hex::encode(id.FileId.Identifier),
        basic.ChangeTime
    ))
}

#[cfg(unix)]
fn native_stamp(_file: &File, metadata: &std::fs::Metadata) -> Result<String, String> {
    use std::os::unix::fs::MetadataExt;
    Ok(format!(
        "unix:{}:{}:{}.{}",
        metadata.dev(),
        metadata.ino(),
        metadata.ctime(),
        metadata.ctime_nsec()
    ))
}

#[cfg(not(any(windows, unix)))]
fn native_stamp(_file: &File, _metadata: &std::fs::Metadata) -> Result<String, String> {
    Err("Storage does not provide a supported file identifier.".into())
}

#[cfg(windows)]
pub(super) fn permanently_remove(file: File, _path: &Path) -> Result<(), String> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FileDispositionInfo, SetFileInformationByHandle, FILE_DISPOSITION_INFO,
    };

    let disposition = FILE_DISPOSITION_INFO { DeleteFile: 1 };
    let removed = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            (&disposition as *const FILE_DISPOSITION_INFO).cast(),
            std::mem::size_of_val(&disposition) as u32,
        )
    };
    if removed == 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    drop(file);
    Ok(())
}

#[cfg(not(windows))]
pub(super) fn permanently_remove(_file: File, path: &Path) -> Result<(), String> {
    std::fs::remove_file(path).map_err(|error| error.to_string())
}
