use crate::make_tag;
use lopdf::{Document, Object, ObjectId};
use metaguard_core::{AppError, FileProbe, Tag, TagChange, WriteReport};
use std::collections::BTreeMap;
use std::path::Path;

pub fn read(probe: &FileProbe) -> Result<Vec<Tag>, AppError> {
    let doc = Document::load(&probe.path).map_err(|e| AppError::Parse(e.to_string()))?;
    let mut tags = Vec::new();

    if let Ok(info) = info_dict(&doc) {
        for (key, value) in info {
            let name = pdf_key_name(&key);
            let text = object_to_string(&value);
            tags.push(make_tag(
                "PDF.Info",
                &name,
                text,
                is_writable_info_key(&name),
            ));
        }
    }

    // Basic structural signals useful to the user.
    tags.push(make_tag("PDF", "Version", doc.version.clone(), false));
    tags.push(make_tag(
        "PDF",
        "PageCount",
        doc.get_pages().len().to_string(),
        false,
    ));
    tags.push(make_tag(
        "PDF",
        "Encrypted",
        if doc.is_encrypted() { "Yes" } else { "No" }.to_string(),
        false,
    ));

    // XMP metadata (if present)
    if let Some((xmp, truncated)) = read_xmp_metadata(&doc) {
        let mut val = xmp;
        if truncated { val.push_str("\n… [truncated]"); }
        tags.push(make_tag("XMP", "Packet", val, false));
    }

    Ok(tags)
}

fn info_dict(doc: &Document) -> Result<BTreeMap<Vec<u8>, Object>, AppError> {
    let info_id = match &doc.trailer.get(b"Info") {
        Ok(Object::Reference(id)) => *id,
        Ok(_) => return Ok(BTreeMap::new()),
        Err(_) => return Ok(BTreeMap::new()),
    };
    match doc.get_object(info_id) {
        Ok(Object::Dictionary(dict)) => {
            Ok(dict.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
        }
        Ok(_) => Ok(BTreeMap::new()),
        Err(e) => Err(AppError::Parse(e.to_string())),
    }
}

fn pdf_key_name(key: &[u8]) -> String {
    String::from_utf8_lossy(key).to_string()
}

fn is_writable_info_key(name: &str) -> bool {
    // All Info dictionary keys are user metadata; no hard-coded whitelist.
    !name.trim().is_empty()
}

fn object_to_string(obj: &Object) -> String {
    match obj {
        Object::String(bytes, _) => decode_pdf_text(bytes),
        Object::Name(bytes) => String::from_utf8_lossy(bytes).to_string(),
        Object::Integer(i) => i.to_string(),
        Object::Real(f) => f.to_string(),
        Object::Boolean(b) => b.to_string(),
        _ => format!("{obj:?}"),
    }
}

fn decode_pdf_text(bytes: &[u8]) -> String {
    // PDF text strings may be UTF-16BE with BOM or PDFDocEncoding/UTF-8-ish bytes.
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let units: Vec<u16> = bytes[2..]
            .chunks(2)
            .filter(|c| c.len() == 2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    // Strip common parentheses artifacts are not present here (lopdf gives raw bytes).
    String::from_utf8_lossy(bytes).trim().to_string()
}

fn encode_pdf_text(value: &str) -> Object {
    // Use UTF-16BE BOM for predictable Unicode round-trip.
    let mut bytes = vec![0xFE, 0xFF];
    for unit in value.encode_utf16() {
        bytes.extend_from_slice(&unit.to_be_bytes());
    }
    Object::String(bytes, lopdf::StringFormat::Literal)
}

pub fn write(source: &Path, dest: &Path, changes: &[TagChange]) -> Result<WriteReport, AppError> {
    std::fs::copy(source, dest).map_err(|e| AppError::Io(e.to_string()))?;
    let mut doc = Document::load(dest).map_err(|e| AppError::Parse(e.to_string()))?;

    let has_delete_all = changes
        .iter()
        .any(|c| matches!(c, TagChange::DeleteAll { .. }));
    if has_delete_all {
        remove_info_keys(&mut doc, &[])?;
        remove_xmp_metadata(&mut doc);
        doc.save(dest).map_err(|e| AppError::Io(e.to_string()))?;
        return Ok(WriteReport {
            applied: 1,
            warnings: vec![
                "PDF metadata was updated incrementally; previous revisions may still exist in the file.".into(),
            ],
        });
    }

    let mut applied = 0usize;
    for change in changes {
        match change {
            TagChange::Set { engine_ref, value } => {
                let name = engine_ref.strip_prefix("PDF.Info:").unwrap_or(engine_ref);
                if !is_writable_info_key(name) {
                    return Err(AppError::ReadOnlyFormat);
                }
                set_info_key(&mut doc, name, value)?;
                applied += 1;
            }
            TagChange::Delete { engine_ref } => {
                let name = engine_ref.strip_prefix("PDF.Info:").unwrap_or(engine_ref);
                if !is_writable_info_key(name) {
                    return Err(AppError::ReadOnlyFormat);
                }
                delete_info_key(&mut doc, name)?;
                applied += 1;
            }
            TagChange::SetCustom { name, value, .. } => {
                set_info_key(&mut doc, &pdf_key(name), value)?;
                applied += 1;
            }
            TagChange::Rename {
                engine_ref,
                new_name,
            } => {
                let old = engine_ref.rsplit(':').next().unwrap_or(engine_ref);
                let old_key = pdf_key(old);
                let value = source_info_value(source, &old_key)
                    .ok_or_else(|| AppError::Parse(format!("field not found: {engine_ref}")))?;
                delete_info_key(&mut doc, &old_key)?;
                set_info_key(&mut doc, &pdf_key(new_name), &value)?;
                applied += 1;
            }
            TagChange::DeleteAll { .. } => {}
        }
    }

    doc.save(dest).map_err(|e| AppError::Io(e.to_string()))?;
    Ok(WriteReport {
        applied,
        warnings: vec![
            "PDF metadata was updated incrementally; previous revisions may still exist in the file.".into(),
        ],
    })
}

fn pdf_key(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ' ') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn source_info_value(source: &Path, key: &str) -> Option<String> {
    let doc = Document::load(source).ok()?;
    let info = info_dict(&doc).ok()?;
    info.get(key.as_bytes()).map(object_to_string)
}

fn ensure_info_id(doc: &mut Document) -> Result<ObjectId, AppError> {
    if let Ok(Object::Reference(id)) = doc.trailer.get(b"Info") {
        return Ok(*id);
    }
    let id = doc.new_object_id();
    let dict = lopdf::Dictionary::new();
    doc.objects.insert(id, Object::Dictionary(dict));
    doc.trailer.set("Info", Object::Reference(id));
    Ok(id)
}

fn set_info_key(doc: &mut Document, name: &str, value: &str) -> Result<(), AppError> {
    let info_id = ensure_info_id(doc)?;
    let obj = doc
        .get_object_mut(info_id)
        .map_err(|e| AppError::Parse(e.to_string()))?;
    let dict = obj
        .as_dict_mut()
        .map_err(|e| AppError::Parse(e.to_string()))?;
    dict.set(name.as_bytes(), encode_pdf_text(value));
    Ok(())
}

fn delete_info_key(doc: &mut Document, name: &str) -> Result<(), AppError> {
    let info_id = match doc.trailer.get(b"Info") {
        Ok(Object::Reference(id)) => *id,
        _ => return Ok(()),
    };
    let obj = doc
        .get_object_mut(info_id)
        .map_err(|e| AppError::Parse(e.to_string()))?;
    let dict = obj
        .as_dict_mut()
        .map_err(|e| AppError::Parse(e.to_string()))?;
    dict.remove(name.as_bytes());
    Ok(())
}

fn remove_info_keys(doc: &mut Document, preserve: &[String]) -> Result<(), AppError> {
    let info_id = match doc.trailer.get(b"Info") {
        Ok(Object::Reference(id)) => *id,
        _ => return Ok(()),
    };
    let obj = doc
        .get_object_mut(info_id)
        .map_err(|e| AppError::Parse(e.to_string()))?;
    let dict = obj
        .as_dict_mut()
        .map_err(|e| AppError::Parse(e.to_string()))?;
    let keys: Vec<Vec<u8>> = dict.iter().map(|(k, _)| k.clone()).collect();
    for k in keys {
        let name = String::from_utf8_lossy(&k).to_string();
        if !preserve.iter().any(|p| p.eq_ignore_ascii_case(&name)) {
            dict.remove(&k);
        }
    }
    Ok(())
}

fn read_xmp_metadata(doc: &Document) -> Option<(String, bool)> {
    // Catalog -> /Metadata reference -> stream
    let catalog_id = match doc.trailer.get(b"Root") {
        Ok(Object::Reference(id)) => *id,
        _ => return None,
    };
    let catalog = match doc.get_object(catalog_id) {
        Ok(Object::Dictionary(d)) => d,
        _ => return None,
    };
    let meta_obj = match catalog.get(b"Metadata") {
        Ok(Object::Reference(id)) => doc.get_object(*id).ok()?,
        Ok(obj) => obj,
        _ => return None,
    };
    let stream = match meta_obj {
        Object::Stream(s) => s,
        _ => return None,
    };
    // XMP packets are commonly FlateDecode-compressed. Decode filters with a
    // generous bound before showing the XML text.
    let bytes = stream
        .decompressed_content_with_limit(1024 * 1024)
        .unwrap_or_else(|_| stream.content.clone());
    // Try to decode as UTF-8/UTF-16-ish text; XMP is usually XML text.
    let text = if bytes.starts_with(&[0xFE, 0xFF]) {
        let units: Vec<u16> = bytes[2..]
            .chunks(2)
            .filter(|c| c.len() == 2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8(bytes.clone())
            .unwrap_or_else(|_| String::from_utf8_lossy(&bytes).to_string())
    };
    let trimmed = text.trim().trim_end_matches('\0').trim().to_string();
    if trimmed.is_empty() { return None; }
    let max_chars = 8000;
    if trimmed.chars().count() > max_chars {
        let s: String = trimmed.chars().take(max_chars).collect();
        return Some((s, true));
    }
    Some((trimmed, false))
}

fn remove_xmp_metadata(doc: &mut Document) {
    // Remove /Metadata reference from catalog; leave object orphaned (incremental-safe).
    let catalog_id = match doc.trailer.get(b"Root") {
        Ok(Object::Reference(id)) => *id,
        _ => return,
    };
    if let Ok(Object::Dictionary(dict)) = doc.get_object_mut(catalog_id) {
        dict.remove(b"Metadata");
    }
}
