use metaguard_core::{AppError, FileFingerprint, FileOperator, FileProbe};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

pub const HEADER_LEN: usize = 64 * 1024;

pub fn validate_user_path(input: &str) -> Result<PathBuf, AppError> {
    if input.is_empty() || input.contains('\0') {
        return Err(AppError::NotAFile(input.to_string()));
    }
    let path = Path::new(input);
    let canonical = fs::canonicalize(path).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => AppError::FileNotFound(input.to_string()),
        std::io::ErrorKind::PermissionDenied => AppError::PermissionDenied(input.to_string()),
        _ => AppError::Io(e.to_string()),
    })?;
    let meta = fs::metadata(&canonical).map_err(|e| AppError::Io(e.to_string()))?;
    if !meta.is_file() {
        return Err(AppError::NotAFile(canonical.display().to_string()));
    }
    Ok(canonical)
}

pub fn probe_file(input: &str) -> Result<(FileProbe, FileFingerprint), AppError> {
    let path = validate_user_path(input)?;
    let meta = fs::metadata(&path).map_err(|e| AppError::Io(e.to_string()))?;
    let size = meta.len();
    let modified_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as i128)
        .unwrap_or(0);

    let mut file = File::open(&path).map_err(|e| AppError::Io(e.to_string()))?;
    let mut header = vec![0u8; HEADER_LEN.min(size as usize)];
    file.read_exact(&mut header)
        .map_err(|e| AppError::Io(e.to_string()))?;

    let mut last = vec![0u8; HEADER_LEN.min(size as usize)];
    if size > 0 {
        let start = size.saturating_sub(last.len() as u64);
        file.seek(SeekFrom::Start(start))
            .map_err(|e| AppError::Io(e.to_string()))?;
        file.read_exact(&mut last)
            .map_err(|e| AppError::Io(e.to_string()))?;
    }

    let mut hasher = blake3::Hasher::new();
    hasher.update(&header);
    hasher.update(&last);
    let quick_hash = hasher.finalize().to_hex().to_string();

    let fingerprint = FileFingerprint {
        size,
        modified_ns,
        quick_hash,
    };
    let probe = FileProbe { path, size, header };
    Ok((probe, fingerprint))
}

/// Returns true when both paths point to the same regular file (including
/// symlinks and hard links). The destination may not exist yet.
pub fn is_same_file(a: &Path, b: &Path) -> bool {
    if let (Ok(ca), Ok(cb)) = (fs::canonicalize(a), fs::canonicalize(b)) {
        if ca == cb {
            return true;
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let (Ok(ma), Ok(mb)) = (fs::metadata(a), fs::metadata(b)) {
            return ma.dev() == mb.dev() && ma.ino() == mb.ino();
        }
    }
    false
}

/// Copy `source` to a user-chosen destination without ever modifying the
/// source and without leaving a half-written destination on failure.
pub fn copy_file_atomic(source: &Path, dest: &Path) -> Result<(), AppError> {
    let meta = fs::metadata(source).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => AppError::FileNotFound(source.display().to_string()),
        std::io::ErrorKind::PermissionDenied => {
            AppError::PermissionDenied(source.display().to_string())
        }
        _ => AppError::Io(e.to_string()),
    })?;
    if !meta.is_file() {
        return Err(AppError::NotAFile(source.display().to_string()));
    }
    if dest.exists() && !dest.is_file() {
        return Err(AppError::NotAFile(dest.display().to_string()));
    }
    if dest.as_os_str().is_empty() {
        return Err(AppError::NotAFile(dest.display().to_string()));
    }
    if is_same_file(source, dest) {
        return Err(AppError::Parse(
            "Нельзя сохранить копию поверх исходного файла".to_string(),
        ));
    }
    let fs_ops = PlatformFs;
    let temp = fs_ops.temp_path(dest)?;
    if let Err(e) = fs_ops.copy(source, &temp) {
        let _ = fs_ops.remove(&temp);
        return Err(e);
    }
    if let Err(e) = fs_ops.replace(&temp, dest) {
        let _ = fs_ops.remove(&temp);
        return Err(e);
    }
    Ok(())
}

pub struct PlatformFs;

impl metaguard_core::FileOperator for PlatformFs {
    fn temp_path(&self, target: &Path) -> Result<PathBuf, AppError> {
        let dir = target.parent().unwrap_or_else(|| Path::new("."));
        let nanos = std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let ext = target
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| format!(".{e}"))
            .unwrap_or_default();
        Ok(dir.join(format!(
            ".metaguard-tmp-{}-{}{}",
            std::process::id(),
            nanos,
            ext
        )))
    }
    fn copy(&self, from: &Path, to: &Path) -> Result<(), AppError> {
        fs::copy(from, to)
            .map(|_| ())
            .map_err(|e| AppError::Io(e.to_string()))
    }
    fn replace(&self, from: &Path, to: &Path) -> Result<(), AppError> {
        #[cfg(unix)]
        {
            fs::rename(from, to).map_err(|e| AppError::Io(e.to_string()))
        }
        #[cfg(not(unix))]
        {
            fs::remove_file(to).ok();
            fs::rename(from, to).map_err(|e| AppError::Io(e.to_string()))
        }
    }
    fn remove(&self, path: &Path) -> Result<(), AppError> {
        fs::remove_file(path).map_err(|e| AppError::Io(e.to_string()))
    }
    fn read_header(&self, path: &Path, len: usize) -> Result<Vec<u8>, AppError> {
        let mut f = File::open(path).map_err(|e| AppError::Io(e.to_string()))?;
        let mut buf = vec![0u8; len];
        let n = f.read(&mut buf).map_err(|e| AppError::Io(e.to_string()))?;
        buf.truncate(n);
        Ok(buf)
    }
    fn size(&self, path: &Path) -> Result<u64, AppError> {
        fs::metadata(path)
            .map(|m| m.len())
            .map_err(|e| AppError::Io(e.to_string()))
    }
}
