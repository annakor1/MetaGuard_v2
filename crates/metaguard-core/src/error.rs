use thiserror::Error;

#[derive(Debug, Error)]
pub enum AppError {
    #[error("file not found: {0}")]
    FileNotFound(String),
    #[error("permission denied: {0}")]
    PermissionDenied(String),
    #[error("not a regular file: {0}")]
    NotAFile(String),
    #[error("unsupported format")]
    UnsupportedFormat,
    #[error("read-only format")]
    ReadOnlyFormat,
    #[error("file changed")]
    FileChanged,
    #[error("parse error: {0}")]
    Parse(String),
    #[error("engine error: {0}")]
    Engine(String),
    #[error("io error: {0}")]
    Io(String),
    #[error("internal error: {0}")]
    Internal(String),
}

impl AppError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::FileNotFound(_) => "E_FILE_NOT_FOUND",
            Self::PermissionDenied(_) => "E_PERMISSION_DENIED",
            Self::NotAFile(_) => "E_NOT_A_FILE",
            Self::UnsupportedFormat => "E_UNSUPPORTED_FORMAT",
            Self::ReadOnlyFormat => "E_READ_ONLY_FORMAT",
            Self::FileChanged => "E_FILE_CHANGED",
            Self::Parse(_) => "E_PARSE",
            Self::Engine(_) => "E_ENGINE",
            Self::Io(_) => "E_IO",
            Self::Internal(_) => "E_INTERNAL",
        }
    }

    pub fn retryable(&self) -> bool {
        matches!(self, Self::FileChanged | Self::Engine(_) | Self::Io(_))
    }
}
