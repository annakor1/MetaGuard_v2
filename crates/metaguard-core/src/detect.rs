use crate::domain::{FileFormat, FormatFamily};
use crate::error::AppError;
use std::path::Path;

pub fn detect(path: &Path, header: &[u8]) -> Result<FileFormat, AppError> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    let fmt = if header.starts_with(&[0xFF, 0xD8, 0xFF]) {
        FileFormat::new(
            "jpeg",
            FormatFamily::Image,
            "JPEG",
            "image/jpeg",
            &["jpg", "jpeg"],
        )
    } else if header.starts_with(b"\x89PNG\r\n\x1a\n") {
        FileFormat::new("png", FormatFamily::Image, "PNG", "image/png", &["png"])
    } else if header.starts_with(b"GIF8") {
        FileFormat::new("gif", FormatFamily::Image, "GIF", "image/gif", &["gif"])
    } else if header.starts_with(b"II*\0") || header.starts_with(b"MM\0*") {
        FileFormat::new(
            "tiff",
            FormatFamily::Image,
            "TIFF",
            "image/tiff",
            &["tif", "tiff"],
        )
    } else if header.len() >= 12 && &header[0..4] == b"RIFF" && &header[8..12] == b"WEBP" {
        FileFormat::new("webp", FormatFamily::Image, "WebP", "image/webp", &["webp"])
    } else if header.starts_with(b"8BPS") {
        FileFormat::new(
            "psd",
            FormatFamily::Image,
            "Photoshop",
            "image/vnd.adobe.photoshop",
            &["psd"],
        )
    } else if header.starts_with(b"%PDF-") {
        FileFormat::new("pdf", FormatFamily::Pdf, "PDF", "application/pdf", &["pdf"])
    } else if header.starts_with(b"ID3")
        || (header.len() > 1 && header[0] == 0xFF && (header[1] & 0xE0) == 0xE0)
    {
        FileFormat::new("mp3", FormatFamily::Audio, "MP3", "audio/mpeg", &["mp3"])
    } else if header.starts_with(b"fLaC") {
        FileFormat::new("flac", FormatFamily::Audio, "FLAC", "audio/flac", &["flac"])
    } else if header.starts_with(b"OggS") {
        FileFormat::new(
            "ogg",
            FormatFamily::Audio,
            "Ogg",
            "audio/ogg",
            &["ogg", "opus"],
        )
    } else if header.len() >= 12 && &header[0..4] == b"RIFF" && &header[8..12] == b"WAVE" {
        FileFormat::new("wav", FormatFamily::Audio, "WAV", "audio/wav", &["wav"])
    } else if header.len() >= 12 && &header[4..8] == b"ftyp" {
        FileFormat::new(
            "mp4",
            FormatFamily::Video,
            "MP4/MOV",
            "video/mp4",
            &["mp4", "mov", "m4v"],
        )
    } else if header.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        FileFormat::new(
            "mkv",
            FormatFamily::Video,
            "Matroska",
            "video/x-matroska",
            &["mkv", "webm"],
        )
    } else if header.len() >= 12 && &header[0..4] == b"RIFF" && &header[8..12] == b"AVI " {
        FileFormat::new(
            "avi",
            FormatFamily::Video,
            "AVI",
            "video/x-msvideo",
            &["avi"],
        )
    } else if header.starts_with(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]) {
        match ext.as_str() {
            "doc" => FileFormat::new(
                "doc",
                FormatFamily::OleOffice,
                "DOC",
                "application/msword",
                &["doc"],
            ),
            "xls" => FileFormat::new(
                "xls",
                FormatFamily::OleOffice,
                "XLS",
                "application/vnd.ms-excel",
                &["xls"],
            ),
            "ppt" => FileFormat::new(
                "ppt",
                FormatFamily::OleOffice,
                "PPT",
                "application/vnd.ms-powerpoint",
                &["ppt"],
            ),
            _ => FileFormat::new(
                "ole",
                FormatFamily::OleOffice,
                "Office 97-2003",
                "application/x-ole-storage",
                &["doc", "xls", "ppt"],
            ),
        }
    } else if header.starts_with(b"PK\x03\x04") {
        let (id, name, mime) = match ext.as_str() {
            "docx" | "docm" => (
                "docx",
                "DOCX",
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            ),
            "xlsx" | "xlsm" => (
                "xlsx",
                "XLSX",
                "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            ),
            "pptx" | "pptm" => (
                "pptx",
                "PPTX",
                "application/vnd.openxmlformats-officedocument.presentationml.presentation",
            ),
            _ => ("zip", "ZIP", "application/zip"),
        };
        FileFormat::new(id, FormatFamily::Ooxml, name, mime, &[ext.as_str()])
    } else {
        FileFormat::new(
            "unknown",
            FormatFamily::Other,
            "Unknown",
            "application/octet-stream",
            &[],
        )
    };

    Ok(fmt)
}
