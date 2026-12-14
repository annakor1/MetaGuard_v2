use crate::make_tag;
use metaguard_core::{AppError, FileProbe, Tag};

/// Legacy Office (OLE/CFB: DOC/XLS/PPT) read-only support.
/// We intentionally do not write these formats. Metadata extraction is limited
/// to basic container info without external tools.
pub fn read(probe: &FileProbe) -> Result<Vec<Tag>, AppError> {
    let mut tags = Vec::new();
    let name = probe
        .path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("");
    tags.push(make_tag("File", "FileName", name.to_string(), false));
    tags.push(make_tag("File", "FileSize", probe.size.to_string(), false));
    tags.push(make_tag(
        "File",
        "Container",
        "OLE Compound File (legacy Office)".to_string(),
        false,
    ));
    // Confirm OLE signature
    let is_ole = probe
        .header
        .starts_with(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]);
    tags.push(make_tag(
        "File",
        "OleSignatureValid",
        if is_ole { "Yes" } else { "No" }.to_string(),
        false,
    ));
    Ok(tags)
}
