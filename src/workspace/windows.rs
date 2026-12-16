use super::{Fingerprint, MAX_FILE_BYTES, Workspace, fingerprint};
use crate::{AppError, Result};
use rand::RngCore;
use std::{
    ffi::OsStr,
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    mem::{offset_of, size_of},
    os::windows::{
        ffi::OsStrExt,
        fs::OpenOptionsExt,
        io::{AsRawHandle, FromRawHandle},
    },
    path::Path,
    ptr,
};
use windows_sys::{
    Wdk::{
        Foundation::OBJECT_ATTRIBUTES,
        Storage::FileSystem::{
            FILE_CREATE, FILE_DIRECTORY_FILE, FILE_NON_DIRECTORY_FILE, FILE_OPEN,
            FILE_OPEN_REPARSE_POINT, FILE_RENAME_INFORMATION, FILE_SYNCHRONOUS_IO_NONALERT,
            FileRenameInformation, NtCreateFile, NtSetInformationFile,
        },
    },
    Win32::{
        Foundation::{
            OBJ_CASE_INSENSITIVE, OBJ_DONT_REPARSE, RtlNtStatusToDosError, UNICODE_STRING,
        },
        Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, DELETE, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL,
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_INFO, FILE_FLAG_BACKUP_SEMANTICS,
            FILE_FLAG_OPEN_REPARSE_POINT, FILE_GENERIC_READ, FILE_GENERIC_WRITE,
            FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
            FILE_TRAVERSE, FILE_TYPE_DISK, FileDispositionInfo, GetFileInformationByHandle,
            GetFileType, SYNCHRONIZE, SetFileInformationByHandle,
        },
        System::IO::IO_STATUS_BLOCK,
    },
};

pub(super) fn validate_names(value: &str) -> Result<()> {
    for name in value.split('/') {
        let stem = name.split('.').next().unwrap_or("").to_uppercase();
        let device = matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        ) || ["COM", "LPT"].iter().any(|prefix| {
            stem.strip_prefix(prefix).is_some_and(|suffix| {
                matches!(
                    suffix,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
        });
        if name.ends_with(['.', ' '])
            || name.chars().any(|c| c < ' ' || "<>\"|?*".contains(c))
            || device
        {
            return Err(AppError::PathDenied(
                "ambiguous or reserved Windows filename".into(),
            ));
        }
    }
    Ok(())
}

pub(super) fn open_root(path: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .access_mode(FILE_TRAVERSE | FILE_READ_ATTRIBUTES | SYNCHRONIZE)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
        .map_err(path_error)?;
    check_directory(&file)?;
    Ok(file)
}

fn path_error(error: io::Error) -> AppError {
    AppError::PathDenied(error.to_string())
}

fn info(file: &File) -> Result<BY_HANDLE_FILE_INFORMATION> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // The handle is owned by File and the output buffer has the API's exact layout.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(path_error(io::Error::last_os_error()));
    }
    Ok(info)
}

fn check_directory(file: &File) -> Result<()> {
    let attributes = info(file)?.dwFileAttributes;
    if attributes & FILE_ATTRIBUTE_DIRECTORY == 0 || attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
    {
        return Err(AppError::PathDenied(
            "directories must not be reparse points".into(),
        ));
    }
    Ok(())
}

pub(super) fn regular_file_info(file: &File) -> Result<BY_HANDLE_FILE_INFORMATION> {
    let info = info(file)?;
    if info.dwFileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT) != 0
        || unsafe { GetFileType(file.as_raw_handle()) } != FILE_TYPE_DISK
        || info.nNumberOfLinks != 1
    {
        return Err(AppError::PathDenied(
            "only regular files with one hard link and no reparse point are allowed".into(),
        ));
    }
    Ok(info)
}

// Resolve exactly one component against a directory handle. No path is reopened
// by its absolute name, so swapping a checked directory cannot redirect an I/O.
fn open_relative(
    parent: &File,
    name: &OsStr,
    access: u32,
    create: bool,
    directory: bool,
) -> io::Result<File> {
    let mut wide: Vec<u16> = name.encode_wide().collect();
    let length = u16::try_from(wide.len() * 2)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "filename too long"))?;
    let name = UNICODE_STRING {
        Length: length,
        MaximumLength: length,
        Buffer: wide.as_mut_ptr(),
    };
    let attributes = OBJECT_ATTRIBUTES {
        Length: size_of::<OBJECT_ATTRIBUTES>() as u32,
        RootDirectory: parent.as_raw_handle(),
        ObjectName: &name,
        Attributes: OBJ_CASE_INSENSITIVE | OBJ_DONT_REPARSE,
        ..Default::default()
    };
    let mut handle = ptr::null_mut();
    let mut status_block = IO_STATUS_BLOCK::default();
    let options = FILE_OPEN_REPARSE_POINT
        | FILE_SYNCHRONOUS_IO_NONALERT
        | if directory {
            FILE_DIRECTORY_FILE
        } else {
            FILE_NON_DIRECTORY_FILE
        };
    // All pointers are live for this synchronous call; on success File takes ownership.
    let status = unsafe {
        NtCreateFile(
            &mut handle,
            access | SYNCHRONIZE,
            &attributes,
            &mut status_block,
            ptr::null(),
            FILE_ATTRIBUTE_NORMAL,
            if create {
                FILE_SHARE_READ
            } else if directory {
                FILE_SHARE_READ | FILE_SHARE_WRITE
            } else {
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE
            },
            if create { FILE_CREATE } else { FILE_OPEN },
            options,
            ptr::null(),
            0,
        )
    };
    if status < 0 {
        return Err(io::Error::from_raw_os_error(
            unsafe { RtlNtStatusToDosError(status) } as i32,
        ));
    }
    Ok(unsafe { File::from_raw_handle(handle) })
}

// An uncommitted file is removed by handle, including when write/sync/rename fails.
struct PendingFile(File, bool);

impl Drop for PendingFile {
    fn drop(&mut self) {
        if !self.1 {
            let disposition = FILE_DISPOSITION_INFO { DeleteFile: true };
            unsafe {
                SetFileInformationByHandle(
                    self.0.as_raw_handle(),
                    FileDispositionInfo,
                    &disposition as *const _ as _,
                    size_of::<FILE_DISPOSITION_INFO>() as u32,
                );
            }
        }
    }
}

fn create_file(parent: &File, name: &OsStr, bytes: &[u8]) -> Result<PendingFile> {
    let mut pending = PendingFile(
        open_relative(
            parent,
            name,
            FILE_GENERIC_READ | FILE_GENERIC_WRITE | DELETE,
            true,
            false,
        )
        .map_err(|e| AppError::Save(e.to_string()))?,
        false,
    );
    pending
        .0
        .write_all(bytes)
        .and_then(|_| pending.0.sync_all())
        .map_err(|e| AppError::Save(e.to_string()))?;
    Ok(pending)
}

fn rename(file: &File, parent: &File, name: &OsStr, replace: bool) -> Result<()> {
    let wide: Vec<u16> = name.encode_wide().collect();
    let bytes = size_of::<FILE_RENAME_INFORMATION>() + wide.len() * 2;
    // Vec<u64> provides alignment for the Windows struct and its variable tail.
    let mut buffer = vec![0u64; bytes.div_ceil(size_of::<u64>())];
    let rename = buffer.as_mut_ptr().cast::<FILE_RENAME_INFORMATION>();
    unsafe {
        (*rename).Anonymous.ReplaceIfExists = replace;
        (*rename).RootDirectory = parent.as_raw_handle();
        (*rename).FileNameLength = (wide.len() * 2) as u32;
        ptr::copy_nonoverlapping(
            wide.as_ptr(),
            buffer
                .as_mut_ptr()
                .cast::<u8>()
                .add(offset_of!(FILE_RENAME_INFORMATION, FileName))
                .cast::<u16>(),
            wide.len(),
        );
        let mut status_block = IO_STATUS_BLOCK::default();
        let status = NtSetInformationFile(
            file.as_raw_handle(),
            &mut status_block,
            rename.cast(),
            bytes as u32,
            FileRenameInformation,
        );
        if status < 0 {
            return Err(AppError::Save(
                io::Error::from_raw_os_error(RtlNtStatusToDosError(status) as i32).to_string(),
            ));
        }
    }
    Ok(())
}

impl Workspace {
    pub(super) fn same_file_windows(&self, left: &str, right: &str) -> Result<bool> {
        let identity = |value: &str| -> Result<Option<(u32, u32, u32)>> {
            let path = self.validate_relative(value)?;
            let (parents, name) = self.parent_windows(&path)?;
            match open_relative(
                parents.last().unwrap(),
                &name,
                FILE_GENERIC_READ,
                false,
                false,
            ) {
                Ok(file) => {
                    let info = regular_file_info(&file)?;
                    Ok(Some((
                        info.dwVolumeSerialNumber,
                        info.nFileIndexHigh,
                        info.nFileIndexLow,
                    )))
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
                Err(error) => Err(path_error(error)),
            }
        };
        // Compare handles so case aliases and 8.3 names retain the original baseline.
        Ok(matches!((identity(left)?, identity(right)?), (Some(a), Some(b)) if a == b))
    }

    fn parent_windows(&self, path: &Path) -> Result<(Vec<File>, std::ffi::OsString)> {
        let mut directories = vec![self.root_handle.try_clone()?];
        let mut parts = path.components().peekable();
        while let Some(part) = parts.next() {
            if parts.peek().is_none() {
                return Ok((directories, part.as_os_str().to_owned()));
            }
            let directory = open_relative(
                directories.last().unwrap(),
                part.as_os_str(),
                FILE_TRAVERSE | FILE_READ_ATTRIBUTES,
                false,
                true,
            )
            .map_err(path_error)?;
            check_directory(&directory)?;
            directories.push(directory);
        }
        Err(AppError::PathDenied("empty path".into()))
    }

    pub(super) fn open_file_windows(&self, path: &Path) -> Result<File> {
        let (parents, name) = self.parent_windows(path)?;
        let file = open_relative(
            parents.last().unwrap(),
            &name,
            FILE_GENERIC_READ,
            false,
            false,
        )
        .map_err(path_error)?;
        regular_file_info(&file)?;
        Ok(file)
    }

    pub(super) fn exists_windows(&self, path: &Path) -> Result<bool> {
        let (parents, name) = self.parent_windows(path)?;
        match open_relative(
            parents.last().unwrap(),
            &name,
            FILE_GENERIC_READ,
            false,
            false,
        ) {
            Ok(file) => {
                regular_file_info(&file)?;
                Ok(true)
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(path_error(error)),
        }
    }

    pub(super) fn atomic_write_windows(
        &self,
        path: &Path,
        display: &str,
        bytes: &[u8],
        overwrite: bool,
        expected: Option<&Fingerprint>,
        backup: bool,
    ) -> Result<(Fingerprint, Option<String>)> {
        let (parents, name) = self.parent_windows(path)?;
        let parent = parents.last().unwrap();
        let actual = match open_relative(parent, &name, FILE_GENERIC_READ, false, false) {
            Ok(file) => {
                regular_file_info(&file)?;
                let meta = file.metadata()?;
                if meta.len() > MAX_FILE_BYTES {
                    return Err(AppError::ResourceLimit(
                        "existing file exceeds configured size limit".into(),
                    ));
                }
                let mut old = Vec::new();
                (&file).take(MAX_FILE_BYTES + 1).read_to_end(&mut old)?;
                if old.len() as u64 > MAX_FILE_BYTES {
                    return Err(AppError::ResourceLimit(
                        "existing file exceeds configured size limit".into(),
                    ));
                }
                Some((fingerprint(&old, &file, &meta)?, old))
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(path_error(error)),
        };
        if let Some(expected) = expected {
            if actual.as_ref().map(|(fp, _)| fp) != Some(expected) {
                return Err(AppError::FileChanged);
            }
        } else if actual.is_some() && !overwrite {
            return Err(AppError::PathDenied(
                "target already exists; overwrite was not enabled".into(),
            ));
        }
        let mut suffix = [0u8; 12];
        rand::rng().fill_bytes(&mut suffix);
        let tag: String = suffix.iter().map(|b| format!("{b:02x}")).collect();
        let mut temporary = create_file(parent, OsStr::new(&format!(".word-{tag}.tmp")), bytes)?;
        let mut backup_path = None;
        if let Some((_, old)) = actual.as_ref().filter(|_| backup) {
            let backup_name = format!("{}.bak-{tag}", name.to_string_lossy());
            let mut backup_file = create_file(parent, OsStr::new(&backup_name), old)?;
            backup_file.1 = true;
            backup_path = Some(format!("{display}.bak-{tag}"));
        }
        let fp = fingerprint(bytes, &temporary.0, &temporary.0.metadata()?)?;
        rename(&temporary.0, parent, &name, overwrite || expected.is_some())?;
        temporary.1 = true;
        Ok((fp, backup_path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, process::Command};

    #[test]
    fn rejects_windows_aliases_streams_and_reserved_names() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::new(tmp.path()).unwrap();
        for name in [
            "NUL.docx",
            "con",
            "COM1.txt",
            "lpt².docx",
            "CONOUT$",
            "trailing.docx.",
            "trailing.docx ",
            "bad?.docx",
            "bad|file",
            "bad\u{1}file",
            "file.docx:secret",
            "//server/share/docx",
            "\\\\?\\C:\\a.docx",
        ] {
            assert!(ws.read(name).is_err(), "{name}");
            assert!(
                ws.atomic_write(name, b"bad", true, None, false).is_err(),
                "{name}"
            );
        }
    }

    #[test]
    fn refuses_junctions_and_file_symlinks_without_touching_outside_files() {
        let tmp = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let secret = outside.path().join("secret.docx");
        fs::write(&secret, b"secret").unwrap();
        let junction = tmp.path().join("junction");
        assert!(
            Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&junction)
                .arg(outside.path())
                .output()
                .unwrap()
                .status
                .success()
        );
        let ws = Workspace::new(tmp.path()).unwrap();
        assert!(ws.read("junction/secret.docx").is_err());
        assert!(ws.exists("junction/secret.docx").is_err());
        assert!(
            ws.atomic_write("junction/secret.docx", b"clobber", true, None, false)
                .is_err()
        );
        assert!(
            ws.atomic_write("junction/new.docx", b"escape", false, None, false)
                .is_err()
        );
        fs::remove_dir(&junction).unwrap();
        let link = tmp.path().join("symlink.docx");
        std::os::windows::fs::symlink_file(&secret, &link)
            .expect("security test requires Windows symlink privilege or Developer Mode");
        assert!(ws.read("symlink.docx").is_err());
        assert!(ws.exists("symlink.docx").is_err());
        assert!(
            ws.atomic_write("symlink.docx", b"clobber", true, None, false)
                .is_err()
        );
        assert_eq!(fs::read(secret).unwrap(), b"secret");
        assert!(!outside.path().join("new.docx").exists());
    }

    #[test]
    fn locked_target_preserves_original_and_cleans_temporary_file() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("locked.docx");
        fs::write(&target, b"original").unwrap();
        let ws = Workspace::new(tmp.path()).unwrap();
        let lock = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&target)
            .unwrap();
        assert!(
            ws.atomic_write("locked.docx", b"new", true, None, false)
                .is_err()
        );
        assert_eq!(fs::read(&target).unwrap(), b"original");
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
        drop(lock);
        let mut permissions = fs::metadata(&target).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&target, permissions.clone()).unwrap();
        assert!(
            ws.atomic_write("locked.docx", b"new", true, None, false)
                .is_err()
        );
        assert_eq!(fs::read(&target).unwrap(), b"original");
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
        permissions.set_readonly(false);
        fs::set_permissions(&target, permissions).unwrap();
        ws.atomic_write("locked.docx", b"new", true, None, false)
            .unwrap();
    }

    #[test]
    fn no_replace_commit_does_not_overwrite_a_late_target() {
        let tmp = tempfile::tempdir().unwrap();
        let parent = open_root(tmp.path()).unwrap();
        let temporary = create_file(&parent, OsStr::new(".word-test.tmp"), b"ours").unwrap();
        fs::write(tmp.path().join("late.docx"), b"external").unwrap();
        assert!(rename(&temporary.0, &parent, OsStr::new("late.docx"), false).is_err());
        drop(temporary);
        assert_eq!(fs::read(tmp.path().join("late.docx")).unwrap(), b"external");
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
    }
}
