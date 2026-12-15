mod audio;
mod image;
mod legacy;
mod ooxml;
mod pdf;

use metaguard_core::{
    AppError, EngineSnapshot, FileProbe, FormatFamily, ReadCapabilities, ReadEngine, ReadOptions,
    Tag, TagChange, TagGroup, TagKey, TagValue, WriteEngine, WriteReport,
};
use std::path::Path;
use uuid::Uuid;

pub struct LibraryEngine;

impl LibraryEngine {
    pub fn new() -> Self {
        Self
    }
}

impl Default for LibraryEngine {
    fn default() -> Self {
        Self::new()
    }
}

fn format_of(probe: &FileProbe) -> Result<metaguard_core::FileFormat, AppError> {
    metaguard_core::detect::detect(&probe.path, &probe.header)
}

impl ReadEngine for LibraryEngine {
    fn id(&self) -> &'static str {
        "libraries"
    }
    fn version(&self) -> String {
        format!("MetaGuard libraries {}", env!("CARGO_PKG_VERSION"))
    }

    fn probe(&self, probe: &FileProbe) -> Result<ReadCapabilities, AppError> {
        let f = format_of(probe)?;
        let family_supported = matches!(
            f.family,
            FormatFamily::Image
                | FormatFamily::RawImage
                | FormatFamily::Audio
                | FormatFamily::Video
                | FormatFamily::Pdf
                | FormatFamily::Ooxml
                | FormatFamily::OleOffice
        );
        // Only formats for which our Rust engines implement a safe write path.
        let writable = matches!(
            f.id.as_str(),
            "jpeg"
                | "png"
                | "tiff"
                | "webp"
                | "mp3"
                | "flac"
                | "ogg"
                | "wav"
                | "mp4"
                | "pdf"
                | "docx"
                | "xlsx"
                | "pptx"
        );
        Ok(ReadCapabilities {
            supported: family_supported,
            writable,
            notes: vec![f.display_name],
        })
    }

    fn read(&self, probe: &FileProbe, _opts: &ReadOptions) -> Result<EngineSnapshot, AppError> {
        let f = format_of(probe)?;
        let tags = match f.family {
            FormatFamily::Image | FormatFamily::RawImage => image::read(probe)?,
            FormatFamily::Audio => audio::read(probe)?,
            FormatFamily::Pdf => pdf::read(probe)?,
            FormatFamily::Ooxml => ooxml::read(probe)?,
            FormatFamily::OleOffice => legacy::read(probe)?,
            _ => return Err(AppError::UnsupportedFormat),
        };
        Ok(EngineSnapshot {
            tags,
            warnings: Vec::new(),
            engine_version: self.version(),
        })
    }
}

impl WriteEngine for LibraryEngine {
    fn id(&self) -> &'static str {
        "libraries"
    }
    fn write(
        &self,
        source: &Path,
        dest: &Path,
        changes: &[TagChange],
    ) -> Result<WriteReport, AppError> {
        let header = std::fs::read(source).map_err(|e| AppError::Io(e.to_string()))?;
        let mut head = header.clone();
        head.truncate(64 * 1024);
        let probe = FileProbe {
            path: source.to_path_buf(),
            size: header.len() as u64,
            header: head,
        };
        let f = format_of(&probe)?;
        match f.family {
            FormatFamily::Image | FormatFamily::RawImage => image::write(source, dest, changes),
            FormatFamily::Audio => audio::write(source, dest, changes),
            FormatFamily::Pdf => pdf::write(source, dest, changes),
            FormatFamily::Ooxml => ooxml::write(source, dest, changes),
            _ => Err(AppError::ReadOnlyFormat),
        }
    }
}

pub(crate) fn make_tag(group: &str, name: &str, value: impl Into<String>, writable: bool) -> Tag {
    let value = value.into();
    Tag {
        id: Uuid::new_v4(),
        key: TagKey {
            group: TagGroup::new(group),
            name: name.into(),
            index: 0,
        },
        display_name: name.into(),
        description: None,
        value: TagValue::Text {
            value: value.clone(),
        },
        raw_value: Some(value),
        writable,
        risk: risk_flags(group, name),
        engine_ref: format!("{group}:{name}"),
        conflicts: Vec::new(),
    }
}

fn risk_flags(group: &str, name: &str) -> Vec<String> {
    let n = name.to_ascii_lowercase();
    let mut r = Vec::new();
    if group.eq_ignore_ascii_case("GPS") {
        r.push("location".into());
    }
    if [
        "serial",
        "owner",
        "artist",
        "author",
        "creator",
        "copyright",
        "lastmodifiedby",
    ]
    .iter()
    .any(|s| n.contains(s))
    {
        r.push("personal".into());
    }
    if n.contains("date") || n.contains("time") {
        r.push("timeline".into());
    }
    r
}
