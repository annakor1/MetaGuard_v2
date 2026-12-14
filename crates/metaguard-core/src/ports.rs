use crate::domain::{Tag, TagId};
use crate::error::AppError;
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct FileProbe {
    pub path: PathBuf,
    pub size: u64,
    pub header: Vec<u8>,
}

#[derive(Debug, Clone, Default)]
pub struct ReadOptions {
    pub include_binary: bool,
}

#[derive(Debug, Clone, Default)]
pub struct ReadCapabilities {
    pub supported: bool,
    pub writable: bool,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct EngineSnapshot {
    pub tags: Vec<Tag>,
    pub warnings: Vec<String>,
    pub engine_version: String,
}

pub trait ReadEngine: Send + Sync {
    fn id(&self) -> &'static str;
    fn version(&self) -> String;
    fn probe(&self, probe: &FileProbe) -> Result<ReadCapabilities, AppError>;
    fn read(&self, probe: &FileProbe, opts: &ReadOptions) -> Result<EngineSnapshot, AppError>;
}

pub trait TagIndex {
    fn tags(&self) -> &[Tag];
    fn find(&self, id: TagId) -> Option<&Tag>;
}

use crate::domain::TagChange;
use std::path::Path;

#[derive(Debug, Clone, Default)]
pub struct WriteReport {
    pub applied: usize,
    pub warnings: Vec<String>,
}

pub trait WriteEngine: Send + Sync {
    fn id(&self) -> &'static str;
    fn write(
        &self,
        source: &Path,
        dest: &Path,
        changes: &[TagChange],
    ) -> Result<WriteReport, AppError>;
}

pub trait FileOperator: Send + Sync {
    fn temp_path(&self, target: &Path) -> Result<std::path::PathBuf, AppError>;
    fn copy(&self, from: &Path, to: &Path) -> Result<(), AppError>;
    fn replace(&self, from: &Path, to: &Path) -> Result<(), AppError>;
    fn remove(&self, path: &Path) -> Result<(), AppError>;
    fn read_header(&self, path: &Path, len: usize) -> Result<Vec<u8>, AppError>;
    fn size(&self, path: &Path) -> Result<u64, AppError>;
}
