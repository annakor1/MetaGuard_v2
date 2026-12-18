use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub type DocumentId = Uuid;
pub type TagId = Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase")]
pub enum FormatFamily {
    Image,
    RawImage,
    Audio,
    Video,
    Pdf,
    Ooxml,
    OleOffice,
    Other,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FileFormat {
    pub id: String,
    pub family: FormatFamily,
    pub display_name: String,
    pub mime: String,
    pub extensions: Vec<String>,
}

impl FileFormat {
    pub fn new(
        id: &str,
        family: FormatFamily,
        display_name: &str,
        mime: &str,
        extensions: &[&str],
    ) -> Self {
        Self {
            id: id.to_string(),
            family,
            display_name: display_name.to_string(),
            mime: mime.to_string(),
            extensions: extensions.iter().map(|e| e.to_string()).collect(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Limitation {
    ReadOnlyFormat,
    PdfIncrementalUpdate,
    SignedDocument,
    EncryptedDocument,
    ExtensionMismatch,
    NetworkPath,
    HugeFile,
    ExperimentalWrite,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EngineSelection {
    pub read: String,
    pub write: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    pub can_read: bool,
    pub can_write_tags: bool,
    pub can_delete_tags: bool,
    pub can_delete_all: bool,
    pub complete_delete: bool,
    pub has_backup: bool,
    pub engines: EngineSelection,
    pub limitations: Vec<Limitation>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FileFingerprint {
    pub size: u64,
    pub modified_ns: i128,
    pub quick_hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileDescriptor {
    pub id: DocumentId,
    pub path: String,
    pub display_name: String,
    pub size: u64,
    pub modified: String,
    pub format: FileFormat,
    pub capabilities: Capabilities,
    pub fingerprint: FileFingerprint,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, Default)]
pub struct TagGroup(pub String);

impl TagGroup {
    pub fn new(group: impl Into<String>) -> Self {
        Self(group.into())
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TagKey {
    pub group: TagGroup,
    pub name: String,
    pub index: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TagValue {
    Text { value: String },
    Integer { value: i64 },
    Float { value: f64 },
    Bool { value: bool },
    DateTime { value: String },
    List { items: Vec<TagValue> },
    Binary { len: u64, mime: Option<String> },
    Unknown { value: String },
}

impl TagValue {
    pub fn display(&self) -> String {
        match self {
            Self::Text { value } => value.clone(),
            Self::Integer { value } => value.to_string(),
            Self::Float { value } => value.to_string(),
            Self::Bool { value } => value.to_string(),
            Self::DateTime { value } => value.clone(),
            Self::List { items } => items
                .iter()
                .map(TagValue::display)
                .collect::<Vec<_>>()
                .join(", "),
            Self::Binary { len, .. } => format!("<binary: {len} bytes>"),
            Self::Unknown { value } => value.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tag {
    pub id: TagId,
    pub key: TagKey,
    pub display_name: String,
    pub description: Option<String>,
    pub value: TagValue,
    pub raw_value: Option<String>,
    pub writable: bool,
    pub risk: Vec<String>,
    pub engine_ref: String,
    pub conflicts: Vec<TagId>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupSummary {
    pub group: TagGroup,
    pub label: String,
    pub count: usize,
    pub writable_count: usize,
    pub risk_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetadataSnapshot {
    pub document: FileDescriptor,
    pub tags: Vec<Tag>,
    pub groups: Vec<GroupSummary>,
    pub warnings: Vec<String>,
    pub engine_versions: Vec<String>,
    pub truncated: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TagQuery {
    pub text: Option<String>,
    pub groups: Vec<TagGroup>,
    pub writable_only: bool,
    pub risk_only: bool,
    pub offset: usize,
    pub limit: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TagPage {
    pub items: Vec<Tag>,
    pub total: usize,
    pub offset: usize,
    pub limit: usize,
    pub groups: Vec<GroupSummary>,
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeSet {
    pub changes: Vec<TagChange>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum TagChange {
    Set {
        engine_ref: String,
        value: String,
    },
    Delete {
        engine_ref: String,
    },
    DeleteAll {
        scope: DeleteScope,
    },
    /// Create or replace an arbitrary field, including a user-defined one.
    SetCustom {
        group: String,
        name: String,
        value: String,
    },
    /// Rename a field. Engines implement this as copy-value + delete-original
    /// where the underlying format has no native rename operation.
    Rename {
        engine_ref: String,
        new_name: String,
    },
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteScope {
    pub groups: Vec<String>,
    pub preserve: Vec<String>,
    pub preserve_color_profile: bool,
    pub preserve_orientation: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplyOptions {
    pub backup: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplyResult {
    pub applied: usize,
    pub backup_path: Option<String>,
    pub warnings: Vec<String>,
}
