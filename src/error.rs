use thiserror::Error;

pub type Result<T> = std::result::Result<T, AppError>;

#[derive(Debug, Error)]
pub enum AppError {
    #[error("invalid parameters: {0}")]
    InvalidParams(String),
    #[error("document not found: {0}")]
    NotFound(String),
    #[error("unsupported operation: {0}")]
    Unsupported(String),
    #[error("stale locator: {0}")]
    StaleLocator(String),
    #[error("revision conflict: expected {expected}, current {current}")]
    RevisionConflict { expected: u64, current: u64 },
    #[error("file changed outside this session")]
    FileChanged,
    #[error("workspace path denied: {0}")]
    PathDenied(String),
    #[error("document is not a valid supported DOCX: {0}")]
    InvalidDocx(String),
    #[error("document resource limit exceeded: {0}")]
    ResourceLimit(String),
    #[error("save failed: {0}")]
    Save(String),
    #[error("internal error: {0}")]
    Internal(String),
}

impl AppError {
    pub fn code(&self) -> i32 {
        match self {
            Self::InvalidParams(_) => -32602,
            Self::NotFound(_) => 404,
            Self::Unsupported(_) => 422,
            Self::StaleLocator(_) => 40901,
            Self::RevisionConflict { .. } => 40902,
            Self::FileChanged => 40903,
            Self::PathDenied(_) => 403,
            Self::InvalidDocx(_) => 42201,
            Self::ResourceLimit(_) => 413,
            Self::Save(_) => 50001,
            Self::Internal(_) => -32603,
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            Self::InvalidParams(_) => "INVALID_PARAMS",
            Self::NotFound(_) => "NOT_FOUND",
            Self::Unsupported(_) => "UNSUPPORTED_FEATURE",
            Self::StaleLocator(_) => "LOCATOR_STALE",
            Self::RevisionConflict { .. } => "REVISION_CONFLICT",
            Self::FileChanged => "FILE_CHANGED",
            Self::PathDenied(_) => "PATH_DENIED",
            Self::InvalidDocx(_) => "INVALID_DOCX",
            Self::ResourceLimit(_) => "RESOURCE_LIMIT",
            Self::Save(_) => "SAVE_FAILED",
            Self::Internal(_) => "INTERNAL",
        }
    }
}

impl From<std::io::Error> for AppError {
    fn from(value: std::io::Error) -> Self {
        Self::Internal(value.to_string())
    }
}
