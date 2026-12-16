use crate::{AppError, Result};
#[cfg(unix)]
use rand::RngCore;
use sha2::{Digest, Sha256};
#[cfg(unix)]
use std::{ffi::CString, io::Write};
use std::{
    fs::{self, File},
    io::Read,
    path::{Component, Path, PathBuf},
};
#[cfg(windows)]
mod windows;

pub const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Clone)]
pub struct Workspace {
    root: PathBuf,
    #[cfg(any(unix, windows))]
    root_handle: std::sync::Arc<File>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fingerprint {
    pub sha256: String,
    pub len: u64,
    pub device: u64,
    pub inode: u64,
}

impl Workspace {
    pub fn new(root: impl AsRef<Path>) -> Result<Self> {
        let root = fs::canonicalize(root).map_err(|e| AppError::PathDenied(e.to_string()))?;
        let meta = fs::metadata(&root)?;
        if !meta.is_dir() {
            return Err(AppError::PathDenied("workspace must be a directory".into()));
        }
        #[cfg(unix)]
        let root_handle = std::sync::Arc::new(File::open(&root)?);
        #[cfg(windows)]
        let root_handle = std::sync::Arc::new(windows::open_root(&root)?);
        Ok(Self {
            root,
            #[cfg(any(unix, windows))]
            root_handle,
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub(crate) fn same_save_target(&self, left: &str, right: &str) -> Result<bool> {
        if left == right {
            return Ok(true);
        }
        #[cfg(windows)]
        {
            self.same_file_windows(left, right)
        }
        #[cfg(not(windows))]
        {
            Ok(false)
        }
    }

    pub fn validate_relative(&self, value: &str) -> Result<PathBuf> {
        if value.is_empty() || value.contains('\0') || value.contains('\\') || value.contains(':') {
            return Err(AppError::PathDenied(
                "expected a relative path using '/' separators".into(),
            ));
        }
        if value
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
        {
            return Err(AppError::PathDenied(
                "empty and traversal path components are forbidden".into(),
            ));
        }
        #[cfg(windows)]
        windows::validate_names(value)?;
        let path = Path::new(value);
        if path.is_absolute()
            || path
                .components()
                .any(|c| !matches!(c, Component::Normal(_)))
        {
            return Err(AppError::PathDenied(
                "absolute paths and traversal components are forbidden".into(),
            ));
        }
        Ok(path.to_path_buf())
    }

    pub fn read(&self, value: &str) -> Result<(Vec<u8>, Fingerprint)> {
        let path = self.validate_relative(value)?;
        #[cfg(unix)]
        let file = self.open_file_unix(&path)?;
        #[cfg(windows)]
        let file = self.open_file_windows(&path)?;
        #[cfg(not(any(unix, windows)))]
        let file: File = return Err(AppError::Unsupported(
            "secure workspace file handles are not implemented for this platform".into(),
        ));
        let meta = file.metadata()?;
        if !meta.is_file() {
            return Err(AppError::PathDenied(
                "only regular files are allowed".into(),
            ));
        }
        if meta.len() > MAX_FILE_BYTES {
            return Err(AppError::ResourceLimit(format!(
                "compressed file exceeds {MAX_FILE_BYTES} bytes"
            )));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if meta.nlink() != 1 {
                return Err(AppError::PathDenied(
                    "files with multiple hard links are refused".into(),
                ));
            }
        }
        let mut bytes = Vec::with_capacity(meta.len() as usize);
        (&file).take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_FILE_BYTES {
            return Err(AppError::ResourceLimit(
                "file grew beyond the configured limit while reading".into(),
            ));
        }
        let fingerprint = fingerprint(&bytes, &file, &meta)?;
        Ok((bytes, fingerprint))
    }

    pub fn exists(&self, value: &str) -> Result<bool> {
        let path = self.validate_relative(value)?;
        #[cfg(unix)]
        {
            use std::os::fd::{AsRawFd, FromRawFd};
            let (parent, name) = self.parent_unix(&path)?;
            let fd = unsafe {
                libc::openat(
                    parent.as_raw_fd(),
                    name.as_ptr(),
                    libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK,
                )
            };
            if fd >= 0 {
                let file = unsafe { File::from_raw_fd(fd) };
                if !file.metadata()?.is_file() {
                    return Err(AppError::PathDenied(
                        "only regular files are allowed".into(),
                    ));
                }
                Ok(true)
            } else {
                let error = std::io::Error::last_os_error();
                if error.kind() == std::io::ErrorKind::NotFound {
                    Ok(false)
                } else {
                    Err(AppError::PathDenied(error.to_string()))
                }
            }
        }
        #[cfg(windows)]
        {
            self.exists_windows(&path)
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = path;
            Err(AppError::Unsupported(
                "secure workspace file handles are not implemented for this platform".into(),
            ))
        }
    }

    pub fn atomic_write(
        &self,
        value: &str,
        bytes: &[u8],
        overwrite: bool,
        expected: Option<&Fingerprint>,
        backup: bool,
    ) -> Result<(Fingerprint, Option<String>)> {
        let path = self.validate_relative(value)?;
        if bytes.len() as u64 > MAX_FILE_BYTES {
            return Err(AppError::ResourceLimit(
                "saved DOCX exceeds the 64 MiB compressed size limit".into(),
            ));
        }
        #[cfg(unix)]
        {
            self.atomic_write_unix(&path, value, bytes, overwrite, expected, backup)
        }
        #[cfg(windows)]
        {
            self.atomic_write_windows(&path, value, bytes, overwrite, expected, backup)
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (path, value, bytes, overwrite, expected, backup);
            Err(AppError::Unsupported(
                "atomic workspace writes are not implemented for this platform".into(),
            ))
        }
    }

    #[cfg(unix)]
    fn parent_unix(&self, path: &Path) -> Result<(File, CString)> {
        use std::{
            os::fd::{AsRawFd, FromRawFd},
            os::unix::ffi::OsStrExt,
        };
        let components: Vec<_> = path.components().collect();
        let (last, parents) = components
            .split_last()
            .ok_or_else(|| AppError::PathDenied("empty path".into()))?;
        let name = CString::new(last.as_os_str().as_bytes())
            .map_err(|_| AppError::PathDenied("NUL byte in path".into()))?;
        let mut parent = self.root_handle.try_clone()?;
        for component in parents {
            let Component::Normal(part) = component else {
                return Err(AppError::PathDenied("invalid path component".into()));
            };
            let part = CString::new(part.as_bytes())
                .map_err(|_| AppError::PathDenied("NUL byte in path".into()))?;
            let fd = unsafe {
                libc::openat(
                    parent.as_raw_fd(),
                    part.as_ptr(),
                    libc::O_RDONLY | libc::O_CLOEXEC | libc::O_DIRECTORY | libc::O_NOFOLLOW,
                )
            };
            if fd < 0 {
                return Err(AppError::PathDenied(
                    std::io::Error::last_os_error().to_string(),
                ));
            }
            parent = unsafe { File::from_raw_fd(fd) };
        }
        Ok((parent, name))
    }

    #[cfg(unix)]
    fn open_file_unix(&self, path: &Path) -> Result<File> {
        use std::os::fd::{AsRawFd, FromRawFd};
        let (parent, name) = self.parent_unix(path)?;
        let fd = unsafe {
            libc::openat(
                parent.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK,
            )
        };
        if fd < 0 {
            return Err(AppError::PathDenied(
                std::io::Error::last_os_error().to_string(),
            ));
        }
        let file = unsafe { File::from_raw_fd(fd) };
        let meta = file.metadata()?;
        if !meta.is_file() {
            return Err(AppError::PathDenied(
                "only regular files are allowed".into(),
            ));
        }
        Ok(file)
    }

    #[cfg(unix)]
    fn atomic_write_unix(
        &self,
        path: &Path,
        display: &str,
        bytes: &[u8],
        overwrite: bool,
        expected: Option<&Fingerprint>,
        backup: bool,
    ) -> Result<(Fingerprint, Option<String>)> {
        use std::os::fd::{AsRawFd, FromRawFd};
        use std::os::unix::fs::MetadataExt;
        let (parent, name) = self.parent_unix(path)?;
        let target_fd = unsafe {
            libc::openat(
                parent.as_raw_fd(),
                name.as_ptr(),
                libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK,
            )
        };
        let actual = if target_fd >= 0 {
            let file = unsafe { File::from_raw_fd(target_fd) };
            let meta = file.metadata()?;
            if !meta.is_file() {
                return Err(AppError::PathDenied(
                    "save target is not a regular file".into(),
                ));
            }
            if meta.nlink() != 1 {
                return Err(AppError::PathDenied(
                    "save target has multiple hard links".into(),
                ));
            }
            let mut old = Vec::new();
            (&file).take(MAX_FILE_BYTES + 1).read_to_end(&mut old)?;
            if old.len() as u64 > MAX_FILE_BYTES {
                return Err(AppError::ResourceLimit(
                    "existing file exceeds configured size limit".into(),
                ));
            }
            Some(fingerprint(&old, &file, &meta)?)
        } else {
            let e = std::io::Error::last_os_error();
            if e.kind() != std::io::ErrorKind::NotFound {
                return Err(AppError::PathDenied(e.to_string()));
            }
            None
        };
        if let Some(expected) = expected {
            if actual.as_ref() != Some(expected) {
                return Err(AppError::FileChanged);
            }
        } else if actual.is_some() && !overwrite {
            return Err(AppError::PathDenied(
                "target already exists; overwrite was not enabled".into(),
            ));
        }
        let mut suffix = [0u8; 12];
        rand::rng().fill_bytes(&mut suffix);
        let tag = suffix
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        let tmp_name = CString::new(format!(".word-{tag}.tmp")).unwrap();
        let fd = unsafe {
            libc::openat(
                parent.as_raw_fd(),
                tmp_name.as_ptr(),
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_CLOEXEC | libc::O_NOFOLLOW,
                0o600,
            )
        };
        if fd < 0 {
            return Err(AppError::Save(std::io::Error::last_os_error().to_string()));
        }
        let mut temp = unsafe { File::from_raw_fd(fd) };
        let write_result = (|| -> std::io::Result<()> {
            temp.write_all(bytes)?;
            temp.sync_all()
        })();
        if let Err(error) = write_result {
            unsafe {
                libc::unlinkat(parent.as_raw_fd(), tmp_name.as_ptr(), 0);
            }
            return Err(AppError::Save(error.to_string()));
        }
        let mut backup_path = None;
        if backup && actual.is_some() {
            let backup_name = CString::new(format!("{}.bak-{tag}", name.to_string_lossy()))
                .map_err(|e| AppError::Save(e.to_string()))?;
            let source_fd = unsafe {
                libc::openat(
                    parent.as_raw_fd(),
                    name.as_ptr(),
                    libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
                )
            };
            if source_fd < 0 {
                unsafe {
                    libc::unlinkat(parent.as_raw_fd(), tmp_name.as_ptr(), 0);
                }
                return Err(AppError::FileChanged);
            }
            let mut source = unsafe { File::from_raw_fd(source_fd) };
            let backup_fd = unsafe {
                libc::openat(
                    parent.as_raw_fd(),
                    backup_name.as_ptr(),
                    libc::O_WRONLY
                        | libc::O_CREAT
                        | libc::O_EXCL
                        | libc::O_CLOEXEC
                        | libc::O_NOFOLLOW,
                    0o600,
                )
            };
            if backup_fd < 0 {
                unsafe {
                    libc::unlinkat(parent.as_raw_fd(), tmp_name.as_ptr(), 0);
                }
                return Err(AppError::Save(std::io::Error::last_os_error().to_string()));
            }
            let mut backup_file = unsafe { File::from_raw_fd(backup_fd) };
            if let Err(e) =
                std::io::copy(&mut source, &mut backup_file).and_then(|_| backup_file.sync_all())
            {
                unsafe {
                    libc::unlinkat(parent.as_raw_fd(), backup_name.as_ptr(), 0);
                    libc::unlinkat(parent.as_raw_fd(), tmp_name.as_ptr(), 0);
                }
                return Err(AppError::Save(e.to_string()));
            }
            backup_path = Some(format!("{display}.bak-{tag}"));
        }
        drop(temp);
        // A matching baseline is an explicit compare-before-replace authorization.
        // `overwrite=false` still protects unclaimed/new targets, but must not
        // force a no-replace rename when saving the unchanged file we opened.
        let replace_existing = overwrite || expected.is_some();
        let result = if replace_existing {
            unsafe {
                libc::renameat(
                    parent.as_raw_fd(),
                    tmp_name.as_ptr(),
                    parent.as_raw_fd(),
                    name.as_ptr(),
                )
            }
        } else {
            #[cfg(target_os = "linux")]
            {
                unsafe {
                    libc::renameat2(
                        parent.as_raw_fd(),
                        tmp_name.as_ptr(),
                        parent.as_raw_fd(),
                        name.as_ptr(),
                        libc::RENAME_NOREPLACE,
                    )
                }
            }
            #[cfg(target_os = "macos")]
            {
                unsafe {
                    libc::renameatx_np(
                        parent.as_raw_fd(),
                        tmp_name.as_ptr(),
                        parent.as_raw_fd(),
                        name.as_ptr(),
                        libc::RENAME_EXCL,
                    )
                }
            }
            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
            {
                -1
            }
        };
        if result != 0 {
            unsafe {
                libc::unlinkat(parent.as_raw_fd(), tmp_name.as_ptr(), 0);
            }
            return Err(AppError::Save(std::io::Error::last_os_error().to_string()));
        }
        parent.sync_all().map_err(|e| {
            AppError::Save(format!(
                "file committed but parent directory sync failed: {e}"
            ))
        })?;
        let file = self.open_file_unix(path)?;
        Ok((fingerprint(bytes, &file, &file.metadata()?)?, backup_path))
    }
}

fn fingerprint(bytes: &[u8], _file: &File, _meta: &fs::Metadata) -> Result<Fingerprint> {
    #[cfg(unix)]
    use std::os::unix::fs::MetadataExt;
    #[cfg(windows)]
    let info = windows::regular_file_info(_file)?;
    Ok(Fingerprint {
        sha256: format!("{:x}", Sha256::digest(bytes)),
        len: bytes.len() as u64,
        #[cfg(unix)]
        device: _meta.dev(),
        #[cfg(windows)]
        device: u64::from(info.dwVolumeSerialNumber),
        #[cfg(not(any(unix, windows)))]
        device: 0,
        #[cfg(unix)]
        inode: _meta.ino(),
        #[cfg(windows)]
        inode: (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
        #[cfg(not(any(unix, windows)))]
        inode: 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_unicode_nested_paths_with_backup_and_conflict_detection() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir(tmp.path().join("中文目录")).unwrap();
        let ws = Workspace::new(tmp.path()).unwrap();
        let name = "中文目录/文档 😀.docx";
        assert!(!ws.exists(name).unwrap());
        let (initial, backup) = ws
            .atomic_write(name, b"original", false, None, false)
            .unwrap();
        assert!(backup.is_none());
        assert!(ws.exists(name).unwrap());
        assert_eq!(
            ws.read(name).unwrap(),
            (b"original".to_vec(), initial.clone())
        );
        assert!(
            ws.atomic_write(name, b"clobber", false, None, false)
                .is_err()
        );
        let (saved, backup) = ws
            .atomic_write(name, b"edited", false, Some(&initial), true)
            .unwrap();
        assert_eq!(ws.read(name).unwrap(), (b"edited".to_vec(), saved));
        assert_eq!(ws.read(&backup.unwrap()).unwrap().0, b"original");
        assert!(matches!(
            ws.atomic_write(name, b"stale", true, Some(&initial), false),
            Err(AppError::FileChanged)
        ));
        fs::write(tmp.path().join(name), b"external").unwrap();
        assert_eq!(ws.read(name).unwrap().0, b"external");
        let (_, current) = ws.read(name).unwrap();
        let replacement = tmp.path().join("replacement.docx");
        fs::write(&replacement, b"external").unwrap();
        fs::remove_file(tmp.path().join(name)).unwrap();
        fs::rename(replacement, tmp.path().join(name)).unwrap();
        assert!(matches!(
            ws.atomic_write(name, b"wrong identity", true, Some(&current), false),
            Err(AppError::FileChanged)
        ));
    }

    #[test]
    fn rejects_unsafe_paths_directories_and_hard_links() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = Workspace::new(tmp.path()).unwrap();
        for name in [
            "",
            "../outside",
            "/absolute",
            "a/../b",
            "a/./b",
            "a//b",
            "a/",
            "C:/outside",
            "a\\b",
            "a:stream",
            "nul\0file",
        ] {
            assert!(ws.validate_relative(name).is_err(), "{name:?}");
        }
        fs::create_dir(tmp.path().join("directory.docx")).unwrap();
        fs::write(tmp.path().join("original.docx"), b"secret").unwrap();
        fs::hard_link(
            tmp.path().join("original.docx"),
            tmp.path().join("linked.docx"),
        )
        .unwrap();
        for name in ["directory.docx", "linked.docx"] {
            assert!(ws.read(name).is_err());
            assert!(ws.atomic_write(name, b"clobber", true, None, true).is_err());
        }
        assert_eq!(
            fs::read(tmp.path().join("original.docx")).unwrap(),
            b"secret"
        );
    }
    #[cfg(unix)]
    #[test]
    fn rejects_traversal_and_symlinks_and_detects_conflict() {
        let tmp = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("a.docx"), b"first").unwrap();
        std::os::unix::fs::symlink(outside.path().join("secret"), tmp.path().join("link.docx"))
            .unwrap();
        let ws = Workspace::new(tmp.path()).unwrap();
        assert!(ws.read("../secret").is_err());
        assert!(ws.read("link.docx").is_err());
        let (old, fp) = ws.read("a.docx").unwrap();
        assert_eq!(old, b"first");
        fs::write(tmp.path().join("a.docx"), b"external").unwrap();
        assert!(matches!(
            ws.atomic_write("a.docx", b"new", true, Some(&fp), false),
            Err(AppError::FileChanged)
        ));
        assert_eq!(fs::read(tmp.path().join("a.docx")).unwrap(), b"external");
    }
}
