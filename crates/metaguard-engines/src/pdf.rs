use crate::make_tag;
use lopdf::{Document, Object, ObjectId};
use metaguard_core::{AppError, FileProbe, Tag, TagChange, WriteReport};
use std::collections::BTreeMap;
use std::path::Path;
use quick_xml::events::Event;
use quick_xml::Reader;

pub fn read(probe: &FileProbe) -> Result<Vec<Tag>, AppError> {
    let doc = Document::load(&probe.path).map_err(|e| AppError::Parse(e.to_string()))?;
    let mut tags = Vec::new();

    if let Ok(info) = info_dict(&doc) {
        for (key, value) in info {
            let raw_name = pdf_key_name(&key);
            let name = pdf_display_name(&raw_name);
            let raw_text = object_to_string(&value);
            let text = pdf_display_value(&name, &raw_text);
            let mut tag = make_tag("PDF", &name, text, is_writable_info_key(&raw_name));
            tag.engine_ref = format!("PDF.Info:{name}");
            tags.push(tag);
        }
    }

    // Basic structural signals useful to the user.
    tags.push(make_tag("PDF", "PDFVersion", doc.version.clone(), false));
    tags.push(make_tag(
        "PDF",
        "PageCount",
        doc.get_pages().len().to_string(),
        false,
    ));
    let linearized = std::fs::read(&probe.path)
        .ok()
        .map(|data| {
            let head = &data[..data.len().min(4096)];
            head.windows(11).any(|w| w == b"/Linearized")
        })
        .unwrap_or(false);
    tags.push(make_tag(
        "PDF",
        "Linearized",
        if linearized { "Yes" } else { "No" }.to_string(),
        false,
    ));
    if let Some(lang) = catalog_language(&doc) {
        tags.push(make_tag("PDF", "Language", lang, false));
    }
    if let Some(tagged) = catalog_tagged_pdf(&doc) {
        tags.push(make_tag(
            "PDF",
            "TaggedPDF",
            if tagged { "Yes" } else { "No" }.to_string(),
            false,
        ));
    }
    tags.push(make_tag(
        "PDF",
        "Encrypted",
        if doc.is_encrypted() { "Yes" } else { "No" }.to_string(),
        false,
    ));

    // XMP metadata (if present): expose concrete fields dynamically instead
    // of only the opaque packet blob.
    if let Some((xmp, truncated)) = read_xmp_metadata(&doc) {
        let mut parsed = parse_xmp_fields(&xmp);
        if truncated {
            parsed.push(("XMP".into(), "Packet".into(), xmp));
        }
        for (group, name, value) in parsed {
            tags.push(make_tag(&group, &name, value, true));
        }
    }

    Ok(tags)
}

fn pdf_display_name(raw: &str) -> String {
    match raw {
        "CreationDate" => "CreateDate",
        "ModDate" => "ModifyDate",
        "PDFVersion" => "PDFVersion",
        other => other,
    }
    .to_string()
}

fn pdf_raw_key(display: &str) -> String {
    match display {
        "CreateDate" => "CreationDate",
        "ModifyDate" => "ModDate",
        other => other,
    }
    .to_string()
}

fn pdf_display_value(name: &str, raw: &str) -> String {
    let t = raw.trim();
    if matches!(name, "CreateDate" | "ModifyDate") && t.starts_with("D:") {
        return format_pdf_date(t);
    }
    t.to_string()
}

fn format_pdf_date(v: &str) -> String {
    // D:YYYYMMDDHHmmSS+HH'mm' -> YYYY:MM:DD HH:MM:SS+HH:MM
    let s = v.trim_start_matches("D:");
    if s.len() >= 14 && s[..14].chars().all(|c| c.is_ascii_digit()) {
        let mut out = format!(
            "{}:{}:{} {}:{}:{}",
            &s[0..4], &s[4..6], &s[6..8], &s[8..10], &s[10..12], &s[12..14]
        );
        if s.len() > 14 {
            let tz = &s[14..];
            if tz.len() >= 5 && (tz.starts_with('+') || tz.starts_with('-')) {
                let sign = &tz[0..1];
                let hh = &tz[1..3];
                let mm = tz.get(4..6).unwrap_or("00").trim_end_matches('\'');
                out.push_str(sign);
                out.push_str(hh);
                out.push(':');
                out.push_str(mm);
            }
        }
        out
    } else {
        v.to_string()
    }
}

fn catalog_language(doc: &Document) -> Option<String> {
    let catalog_id = match doc.trailer.get(b"Root") {
        Ok(Object::Reference(id)) => *id,
        _ => return None,
    };
    let catalog = match doc.get_object(catalog_id) {
        Ok(Object::Dictionary(d)) => d,
        _ => return None,
    };
    let lang = match catalog.get(b"Lang") {
        Ok(Object::String(bytes, _)) => decode_pdf_text(bytes),
        Ok(Object::Reference(id)) => match doc.get_object(*id) {
            Ok(Object::String(bytes, _)) => decode_pdf_text(bytes),
            _ => return None,
        },
        _ => return None,
    };
    if lang.trim().is_empty() { None } else { Some(lang) }
}

fn read_xmp_attrs<F>(
    e: &quick_xml::events::BytesStart<'_>,
    out: &mut Vec<(String, String, String)>,
    push_unique: &mut F,
) where
    F: FnMut(&mut Vec<(String, String, String)>, String, String, String),
{
    for a in e.attributes().flatten() {
        let key = a.key.as_ref().to_string();
        if key.starts_with("xmlns") || key == "rdf:about" || key == "rdf:parseType" {
            continue;
        }
        if let Ok(v) = a.normalized_value(quick_xml::XmlVersion::Implicit1_0) {
            let v = v.to_string();
            if key == "x:xmptk" {
                push_unique(out, "XMP-x".into(), "XMPToolkit".into(), v);
            } else if let Some((prefix, local)) = key.split_once(':') {
                if prefix != "rdf" {
                    push_unique(out, format!("XMP-{prefix}"), local.to_string(), v);
                }
            }
        }
    }
}

fn catalog_tagged_pdf(doc: &Document) -> Option<bool> {
    let catalog_id = match doc.trailer.get(b"Root") {
        Ok(Object::Reference(id)) => *id,
        _ => return None,
    };
    let catalog = match doc.get_object(catalog_id) {
        Ok(Object::Dictionary(d)) => d,
        _ => return None,
    };
    let mark = match catalog.get(b"MarkInfo") {
        Ok(Object::Reference(id)) => doc.get_object(*id).ok()?,
        Ok(obj) => obj,
        _ => return None,
    };
    let dict = mark.as_dict().ok()?;
    match dict.get(b"Marked") {
        Ok(Object::Boolean(b)) => Some(*b),
        Ok(Object::Name(n)) => Some(n == b"true"),
        _ => Some(false),
    }
}

fn xmp_stream_mut(doc: &mut Document) -> Option<&mut lopdf::Stream> {
    let catalog_id = match doc.trailer.get(b"Root") {
        Ok(Object::Reference(id)) => *id,
        _ => return None,
    };
    let meta_id = {
        let catalog = doc.get_object(catalog_id).ok()?.as_dict().ok()?;
        match catalog.get(b"Metadata") {
            Ok(Object::Reference(id)) => *id,
            _ => return None,
        }
    };
    match doc.get_object_mut(meta_id).ok()? {
        Object::Stream(s) => Some(s),
        _ => None,
    }
}

fn xml_escape_pdf(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

pub(crate) fn xmp_change_xml(xml: &str, prefix: &str, display: &str, value: Option<&str>) -> String {
    // 1) Attribute form (common in compact XMP packets).
    if let Some(updated) = xmp_change_attr(xml, prefix, display, value) {
        return updated;
    }
    // 2) Element form (<prefix:Local>...</prefix:Local>).
    let mut out = xml.to_string();
    let needle = format!("{prefix}:");
    let mut search_from = 0usize;
    loop {
        let Some(rel) = out[search_from..].find(&needle) else {
            break;
        };
        let start = search_from + rel;
        // Ensure we are inside an opening tag name.
        let prev = out[..start].chars().rev().find(|c| !c.is_whitespace());
        if prev != Some('<') {
            search_from = start + needle.len();
            continue;
        }
        let after = start + needle.len();
        let local_end = out[after..]
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
            .map(|x| after + x)
            .unwrap_or(out.len());
        let local = &out[after..local_end];
        if !local.eq_ignore_ascii_case(display) {
            search_from = local_end;
            continue;
        }
        let Some(gt_rel) = out[local_end..].find('>') else {
            break;
        };
        let open_end = local_end + gt_rel;
        let qname = out[start..local_end].to_string();
        if out[..open_end].ends_with('/') {
            search_from = open_end + 1;
            continue;
        }
        let close = format!("</{qname}>");
        let Some(close_rel) = out[open_end..].find(&close) else {
            break;
        };
        let content_start = open_end + 1;
        let content_end = open_end + close_rel;
        let elem_end = content_end + close.len();
        match value {
            None => {
                out.replace_range(start - 1..elem_end, "");
                search_from = start - 1;
            }
            Some(v) => {
                let inner = &out[content_start..content_end];
                if let Some(li_open_rel) = inner.find("<rdf:li") {
                    let li_open = content_start + li_open_rel;
                    let li_gt = inner[li_open_rel..].find('>').map(|x| li_open + x);
                    let li_close = inner.find("</rdf:li>").map(|x| content_start + x);
                    if let (Some(li_gt), Some(li_close)) = (li_gt, li_close) {
                        if li_gt + 1 <= li_close {
                            out.replace_range(li_gt + 1..li_close, &xml_escape_pdf(v));
                            search_from = li_gt + 1 + xml_escape_pdf(v).len();
                            continue;
                        }
                    }
                }
                out.replace_range(content_start..content_end, &xml_escape_pdf(v));
                search_from = content_start + xml_escape_pdf(v).len();
            }
        }
    }
    out
}

fn xmp_change_attr(
    xml: &str,
    prefix: &str,
    display: &str,
    value: Option<&str>,
) -> Option<String> {
    let needle = format!("{prefix}:");
    let mut out = xml.to_string();
    let mut pos = 0usize;
    loop {
        let rel = out[pos..].find(&needle)?;
        let start = pos + rel;
        let after = start + needle.len();
        let local_end = out[after..]
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
            .map(|x| after + x)
            .unwrap_or(out.len());
        let local = &out[after..local_end];
        if !local.eq_ignore_ascii_case(display) {
            pos = local_end;
            continue;
        }
        let rest = out[local_end..].trim_start();
        if !rest.starts_with('=') {
            pos = local_end;
            continue;
        }
        let eq_pos = out[local_end..].find('=')? + local_end;
        let mut qpos = eq_pos + 1;
        while qpos < out.len() && out.as_bytes()[qpos].is_ascii_whitespace() {
            qpos += 1;
        }
        let quote = *out.as_bytes().get(qpos)?;
        if quote != b'"' && quote != b'\'' {
            pos = local_end;
            continue;
        }
        let val_start = qpos + 1;
        let val_end = out[val_start..].find(quote as char)? + val_start;
        match value {
            None => {
                let attr_start = out[..start]
                    .rfind(char::is_whitespace)
                    .map(|x| x + 1)
                    .unwrap_or(start);
                out.replace_range(attr_start..val_end + 1, "");
            }
            Some(v) => {
                out.replace_range(val_start..val_end, &xml_escape_pdf(v));
            }
        }
        return Some(out);
    }
}

fn update_xmp(doc: &mut Document, engine_ref: &str, value: Option<&str>) -> Result<(), AppError> {
    let (group, name) = match engine_ref.rsplit_once(':') {
        Some((g, n)) => (g, n),
        None => return Err(AppError::Parse(format!("bad XMP ref: {engine_ref}"))),
    };
    let prefix = group.strip_prefix("XMP-").unwrap_or(group);
    let stream = xmp_stream_mut(doc).ok_or_else(|| AppError::Parse("XMP stream not found".into()))?;
    let bytes = stream
        .decompressed_content_with_limit(4 * 1024 * 1024)
        .unwrap_or_else(|_| stream.content.clone());
    let xml = String::from_utf8_lossy(&bytes).to_string();
    let updated = xmp_change_xml(&xml, prefix, name, value);
    stream.set_plain_content(updated.into_bytes());
    let _ = stream.compress();
    Ok(())
}

pub(crate) fn parse_xmp_fields(xml: &str) -> Vec<(String, String, String)> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut buf = Vec::new();
    let mut stack: Vec<(String, String)> = Vec::new();
    let mut out: Vec<(String, String, String)> = Vec::new();
    let mut push_unique = |out: &mut Vec<(String, String, String)>, group: String, name: String, value: String| {
        if name.is_empty() || value.trim().is_empty() {
            return;
        }
        if !out.iter().any(|(g, n, v)| g == &group && n == &name && v == &value) {
            out.push((group, name, value));
        }
    };
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let qname = e.name().as_ref().to_string();
                read_xmp_attrs(&e, &mut out, &mut push_unique);
                if qname != "rdf:Description" && !qname.starts_with("?") {
                    stack.push((qname, String::new()));
                }
            }
            Ok(Event::Empty(e)) => {
                read_xmp_attrs(&e, &mut out, &mut push_unique);
            }
            Ok(Event::Text(e)) => {
                if let Some((_, text)) = stack.last_mut() {
                    text.push_str(e.as_ref());
                }
            }
            Ok(Event::End(_)) => {
                if let Some((qname, text)) = stack.pop() {
                    if let Some((_, parent_text)) = stack.last_mut() {
                        parent_text.push_str(&text);
                    }
                    if let Some((prefix, local)) = qname.split_once(':') {
                        if prefix != "rdf" && prefix != "x" && !local.is_empty() {
                            let value = if local.ends_with("Date") {
                                xmp_date_value(text.trim())
                            } else {
                                text.trim().to_string()
                            };
                            if !value.is_empty() {
                                let mut chars = local.chars();
                                let display_local = match chars.next() {
                                    Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
                                    None => String::new(),
                                };
                                push_unique(
                                    &mut out,
                                    format!("XMP-{prefix}"),
                                    display_local,
                                    value,
                                );
                            }
                        }
                    }
                }
            }
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    out
}

fn xmp_date_value(v: &str) -> String {
    let t = v.trim();
    if t.len() >= 19 && t.as_bytes().get(4) == Some(&b'-') && t.as_bytes().get(10) == Some(&b'T') {
        let mut out = t.to_string();
        out.replace_range(4..5, ":");
        out.replace_range(7..8, ":");
        out.replace_range(10..11, " ");
        return out;
    }
    t.to_string()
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
        let preserve: Vec<String> = changes
            .iter()
            .find_map(|c| match c {
                TagChange::DeleteAll { scope } => Some(
                    scope
                        .preserve
                        .iter()
                        .map(|p| pdf_raw_key(p))
                        .collect::<Vec<_>>(),
                ),
                _ => None,
            })
            .unwrap_or_default();
        remove_info_keys(&mut doc, &preserve)?;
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
                if engine_ref.starts_with("XMP-") {
                    update_xmp(&mut doc, engine_ref, Some(value))?;
                    applied += 1;
                    continue;
                }
                let name = engine_ref.strip_prefix("PDF.Info:").unwrap_or(engine_ref);
                let raw_key = pdf_key(&pdf_raw_key(name));
                if !is_writable_info_key(&raw_key) {
                    return Err(AppError::ReadOnlyFormat);
                }
                set_info_key(&mut doc, &raw_key, value)?;
                applied += 1;
            }
            TagChange::Delete { engine_ref } => {
                if engine_ref.starts_with("XMP-") {
                    update_xmp(&mut doc, engine_ref, None)?;
                    applied += 1;
                    continue;
                }
                let name = engine_ref.strip_prefix("PDF.Info:").unwrap_or(engine_ref);
                let raw_key = pdf_key(&pdf_raw_key(name));
                if !is_writable_info_key(&raw_key) {
                    return Err(AppError::ReadOnlyFormat);
                }
                delete_info_key(&mut doc, &raw_key)?;
                applied += 1;
            }
            TagChange::SetCustom { group, name, value } => {
                if group.starts_with("XMP-") {
                    let engine_ref = format!("{group}:{name}");
                    update_xmp(&mut doc, &engine_ref, Some(value))?;
                } else {
                    set_info_key(&mut doc, &pdf_key(&pdf_raw_key(name)), value)?;
                }
                applied += 1;
            }
            TagChange::Rename {
                engine_ref,
                new_name,
            } => {
                let old = engine_ref.rsplit(':').next().unwrap_or(engine_ref);
                let old_key = pdf_key(&pdf_raw_key(old));
                let value = source_info_value(source, &old_key)
                    .ok_or_else(|| AppError::Parse(format!("field not found: {engine_ref}")))?;
                delete_info_key(&mut doc, &old_key)?;
                set_info_key(&mut doc, &pdf_key(&pdf_raw_key(new_name)), &value)?;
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
    let max_chars = 1_000_000;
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
