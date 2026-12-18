use crate::make_tag;
use metaguard_core::{AppError, FileProbe, Tag, TagChange, WriteReport};
use quick_xml::events::{BytesEnd, BytesText, Event};
use quick_xml::{Reader, Writer};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Cursor, Read, Write as IoWrite};
use std::path::Path;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

pub fn read(probe: &FileProbe) -> Result<Vec<Tag>, AppError> {
    let file = File::open(&probe.path).map_err(|e| AppError::Io(e.to_string()))?;
    let mut zip = ZipArchive::new(file).map_err(|e| AppError::Parse(e.to_string()))?;
    let mut tags = Vec::new();

    if let Some(xml) = read_entry(&mut zip, "docProps/core.xml")? {
        for (k, v) in parse_flat_xml(&xml)? {
            let local = local_name(&k);
            let name = core_display_name(&local);
            tags.push(make_tag(
                "Office.Core",
                &name,
                v,
                is_core_writable(&local),
            ));
        }
        for (name, value) in core_type_attributes(&xml) {
            tags.push(make_tag("XMP-dcterms", &name, value, false));
        }
    }
    if let Some(xml) = read_entry(&mut zip, "docProps/app.xml")? {
        for (k, v) in parse_flat_xml(&xml)? {
            let local = local_name(&k);
            let name = app_display_name(&local);
            let value = app_display_value(&local, &v);
            let writable = is_app_writable(&local);
            tags.push(make_tag("Office.App", &name, value, writable));
        }
    }
    if let Some(xml) = read_entry(&mut zip, "docProps/custom.xml")? {
        for (k, v) in parse_custom_properties(&xml)? {
            let writable = true;
            tags.push(make_tag("Office.Custom", &k, v, writable));
        }
    }

    Ok(tags)
}

fn read_entry(zip: &mut ZipArchive<File>, name: &str) -> Result<Option<String>, AppError> {
    match zip.by_name(name) {
        Ok(mut entry) => {
            // Guard against absurd entries.
            if entry.size() > 10 * 1024 * 1024 {
                return Err(AppError::Parse(format!("OOXML entry too large: {name}")));
            }
            let mut buf = String::new();
            entry
                .read_to_string(&mut buf)
                .map_err(|e| AppError::Parse(e.to_string()))?;
            Ok(Some(buf))
        }
        Err(zip::result::ZipError::FileNotFound) => Ok(None),
        Err(e) => Err(AppError::Parse(e.to_string())),
    }
}

fn source_value(source: &Path, engine_ref: &str) -> Option<String> {
    let probe = FileProbe {
        path: source.to_path_buf(),
        size: 0,
        header: Vec::new(),
    };
    read(&probe)
        .ok()?
        .into_iter()
        .find(|t| t.engine_ref == engine_ref)
        .map(|t| t.value.display())
}

fn local_name(qname: &str) -> String {
    qname.rsplit(':').next().unwrap_or(qname).to_string()
}

fn core_type_attributes(xml: &str) -> Vec<(String, String)> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut buf = Vec::new();
    let mut out = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => {
                let local = local_name(e.name().as_ref());
                let type_name = match local.as_str() {
                    "created" => Some("CreatedType"),
                    "modified" => Some("ModifiedType"),
                    _ => None,
                };
                if let Some(type_name) = type_name {
                    for a in e.attributes().flatten() {
                        let key = a.key.as_ref();
                        if key == "xsi:type" || key.ends_with(":type") || key == "type" {
                            if let Ok(v) =
                                a.normalized_value(quick_xml::XmlVersion::Implicit1_0)
                            {
                                out.push((type_name.to_string(), v.to_string()));
                                break;
                            }
                        }
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    out
}

fn parse_flat_xml(xml: &str) -> Result<BTreeMap<String, String>, AppError> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut buf = Vec::new();
    let mut stack: Vec<(String, String)> = Vec::new();
    let mut out = BTreeMap::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                stack.push((e.name().as_ref().to_string(), String::new()));
            }
            Ok(Event::Text(e)) => {
                if let Some((_, text)) = stack.last_mut() {
                    text.push_str(e.as_ref());
                }
            }
            Ok(Event::End(_)) => {
                if let Some((k, text)) = stack.pop() {
                    let value = text.trim().to_string();
                    if stack.len() == 1 {
                        // Direct child of the root element; keep even empty
                        // values because they are real metadata fields.
                        out.insert(k, value);
                    } else if let Some((_, parent_text)) = stack.last_mut() {
                        parent_text.push_str(&value);
                    }
                }
            }
            Ok(Event::Empty(e)) => {
                if stack.len() == 1 {
                    out.insert(e.name().as_ref().to_string(), String::new());
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(AppError::Parse(e.to_string())),
            _ => {}
        }
        buf.clear();
    }
    Ok(out)
}

fn core_display_name(local: &str) -> String {
    match local {
        "title" => "Title",
        "subject" => "Subject",
        "creator" => "Creator",
        "keywords" => "Keywords",
        "description" => "Description",
        "lastModifiedBy" => "LastModifiedBy",
        "revision" => "RevisionNumber",
        "category" => "Category",
        "contentStatus" => "ContentStatus",
        "created" => "CreateDate",
        "modified" => "ModifyDate",
        other => other,
    }
    .to_string()
}

fn core_xml_name(name: &str) -> String {
    match name {
        "Title" | "title" => "title",
        "Subject" | "subject" => "subject",
        "Creator" | "creator" => "creator",
        "Keywords" | "keywords" => "keywords",
        "Description" | "description" => "description",
        "LastModifiedBy" | "lastModifiedBy" => "lastModifiedBy",
        "RevisionNumber" | "revision" => "revision",
        "Category" | "category" => "category",
        "ContentStatus" | "contentStatus" => "contentStatus",
        "CreateDate" | "created" => "created",
        "ModifyDate" | "modified" => "modified",
        other => other,
    }
    .to_string()
}

fn app_display_name(local: &str) -> String {
    match local {
        "TotalTime" => "TotalEditTime",
        other => other,
    }
    .to_string()
}

fn app_xml_name(name: &str) -> String {
    match name {
        "TotalEditTime" | "TotalTime" => "TotalTime",
        other => other,
    }
    .to_string()
}

fn app_display_value(local: &str, value: &str) -> String {
    match (local, value.trim()) {
        ("ScaleCrop" | "LinksUpToDate" | "SharedDoc" | "HyperlinksChanged", "false") => "No".into(),
        ("ScaleCrop" | "LinksUpToDate" | "SharedDoc" | "HyperlinksChanged", "true") => "Yes".into(),
        ("DocSecurity", "0") => "None".into(),
        (_, v) => v.to_string(),
    }
}

fn parse_custom_properties(xml: &str) -> Result<BTreeMap<String, String>, AppError> {
    // Minimal parser: <property name="X" ...><vt:lpwstr>V</vt:lpwstr></property>
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut buf = Vec::new();
    let mut prop_name: Option<String> = None;
    let mut in_value = false;
    let mut value = String::new();
    let mut out = BTreeMap::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let name = e.name().as_ref().to_string();
                if local_name(&name) == "property" {
                    prop_name = e
                        .attributes()
                        .flatten()
                        .find(|a| a.key.as_ref() == "name")
                        .and_then(|a| {
                            a.normalized_value(quick_xml::XmlVersion::Implicit1_0)
                                .ok()
                                .map(|v| v.to_string())
                        });
                    value.clear();
                } else if prop_name.is_some() {
                    // value element like vt:lpwstr, vt:i4, etc.
                    in_value = true;
                }
            }
            Ok(Event::Text(e)) => {
                if in_value {
                    value.push_str(e.as_ref());
                }
            }
            Ok(Event::End(e)) => {
                let name = e.name().as_ref().to_string();
                if local_name(&name) == "property" {
                    if let Some(n) = prop_name.take() {
                        let v = value.trim().to_string();
                        if !v.is_empty() {
                            out.insert(n, v);
                        }
                    }
                    value.clear();
                    in_value = false;
                } else {
                    in_value = false;
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(AppError::Parse(e.to_string())),
            _ => {}
        }
        buf.clear();
    }
    Ok(out)
}

fn is_core_writable(name: &str) -> bool {
    matches!(
        name,
        "title"
            | "subject"
            | "creator"
            | "keywords"
            | "description"
            | "lastModifiedBy"
            | "revision"
            | "category"
            | "contentStatus"
    )
}

fn is_app_writable(name: &str) -> bool {
    matches!(
        name,
        "Application" | "Company" | "Manager" | "HyperlinkBase"
    )
}

pub fn write(source: &Path, dest: &Path, changes: &[TagChange]) -> Result<WriteReport, AppError> {
    // Read source zip fully.
    let src_file = File::open(source).map_err(|e| AppError::Io(e.to_string()))?;
    let mut zip = ZipArchive::new(src_file).map_err(|e| AppError::Parse(e.to_string()))?;

    let mut core = read_entry(&mut zip, "docProps/core.xml")?;
    let mut app = read_entry(&mut zip, "docProps/app.xml")?;
    let mut custom = read_entry(&mut zip, "docProps/custom.xml")?;

    let mut applied = 0usize;
    let has_delete_all = changes
        .iter()
        .any(|c| matches!(c, TagChange::DeleteAll { .. }));

    if has_delete_all {
        let scope = changes
            .iter()
            .find_map(|c| match c {
                TagChange::DeleteAll { scope } => Some(scope.clone()),
                _ => None,
            })
            .unwrap_or_default();
        let core_preserve: Vec<String> = scope
            .preserve
            .iter()
            .map(|p| core_xml_name(p))
            .collect();
        let app_preserve: Vec<String> = scope
            .preserve
            .iter()
            .map(|p| app_xml_name(p))
            .collect();
        if let Some(ref mut x) = core {
            *x = clear_flat_xml(x, &core_preserve)?;
            applied += 1;
        }
        if let Some(ref mut x) = app {
            *x = clear_flat_xml(x, &app_preserve)?;
            applied += 1;
        }
        // Keep an empty custom.xml part so the package relationships stay valid.
        custom = Some(default_custom_xml());
    } else {
        for change in changes {
            match change {
                TagChange::Set { engine_ref, value } => {
                    if let Some(name) = engine_ref.strip_prefix("Office.Core:") {
                        let xml_name = core_xml_name(name);
                        let x = core.get_or_insert_with(default_core_xml);
                        *x = set_flat_xml(x, &xml_name, value, true)?;
                        applied += 1;
                    } else if let Some(name) = engine_ref.strip_prefix("Office.App:") {
                        let xml_name = app_xml_name(name);
                        let x = app.get_or_insert_with(default_app_xml);
                        *x = set_flat_xml(x, &xml_name, value, true)?;
                        applied += 1;
                    } else if let Some(name) = engine_ref.strip_prefix("Office.Custom:") {
                        let x = custom.get_or_insert_with(default_custom_xml);
                        *x = set_custom_property(x, name, value)?;
                        applied += 1;
                    }
                }
                TagChange::Delete { engine_ref } => {
                    if let Some(name) = engine_ref.strip_prefix("Office.Core:") {
                        let xml_name = core_xml_name(name);
                        if let Some(ref mut x) = core {
                            *x = delete_flat_xml(x, &xml_name)?;
                            applied += 1;
                        }
                    } else if let Some(name) = engine_ref.strip_prefix("Office.App:") {
                        let xml_name = app_xml_name(name);
                        if let Some(ref mut x) = app {
                            *x = delete_flat_xml(x, &xml_name)?;
                            applied += 1;
                        }
                    } else if let Some(name) = engine_ref.strip_prefix("Office.Custom:") {
                        if let Some(ref mut x) = custom {
                            *x = delete_custom_property(x, name)?;
                            applied += 1;
                        }
                    }
                }
                TagChange::SetCustom { group, name, value } => {
                    if group == "Office.Core" {
                        let xml_name = core_xml_name(name);
                        let x = core.get_or_insert_with(default_core_xml);
                        match set_flat_xml(x, &xml_name, value, is_core_writable(&xml_name)) {
                            Ok(updated) => *x = updated,
                            Err(_) => {
                                // Unknown core property: keep it as a custom property.
                                let x = custom.get_or_insert_with(default_custom_xml);
                                *x = set_custom_property(x, name, value)?;
                            }
                        }
                    } else if group == "Office.App" {
                        let xml_name = app_xml_name(name);
                        let x = app.get_or_insert_with(default_app_xml);
                        match set_flat_xml(x, &xml_name, value, is_app_writable(&xml_name)) {
                            Ok(updated) => *x = updated,
                            Err(_) => {
                                let x = custom.get_or_insert_with(default_custom_xml);
                                *x = set_custom_property(x, name, value)?;
                            }
                        }
                    } else {
                        let x = custom.get_or_insert_with(default_custom_xml);
                        *x = set_custom_property(x, name, value)?;
                    }
                    applied += 1;
                }
                TagChange::Rename {
                    engine_ref,
                    new_name,
                } => {
                    let value = source_value(source, engine_ref)
                        .ok_or_else(|| AppError::Parse(format!("field not found: {engine_ref}")))?;
                    if let Some(rest) = engine_ref.strip_prefix("Office.Core:") {
                        let old_xml = core_xml_name(rest);
                        let new_xml = core_xml_name(new_name);
                        if let Some(ref mut x) = core {
                            *x = delete_flat_xml(x, &old_xml)?;
                            if is_core_writable(&new_xml) {
                                *x = set_flat_xml(x, &new_xml, &value, true)?;
                            } else {
                                let c = custom.get_or_insert_with(default_custom_xml);
                                *c = set_custom_property(c, new_name, &value)?;
                            }
                        }
                    } else if let Some(rest) = engine_ref.strip_prefix("Office.App:") {
                        let old_xml = app_xml_name(rest);
                        let new_xml = app_xml_name(new_name);
                        if let Some(ref mut x) = app {
                            *x = delete_flat_xml(x, &old_xml)?;
                            if is_app_writable(&new_xml) {
                                *x = set_flat_xml(x, &new_xml, &value, true)?;
                            } else {
                                let c = custom.get_or_insert_with(default_custom_xml);
                                *c = set_custom_property(c, new_name, &value)?;
                            }
                        }
                    } else if let Some(rest) = engine_ref.strip_prefix("Office.Custom:") {
                        if let Some(ref mut x) = custom {
                            *x = delete_custom_property(x, rest)?;
                        }
                        let c = custom.get_or_insert_with(default_custom_xml);
                        *c = set_custom_property(c, new_name, &value)?;
                    }
                    applied += 1;
                }
                TagChange::DeleteAll { .. } => {}
            }
        }
    }

    // Rebuild zip to dest.
    // Need to re-open source for iteration (we consumed it above).
    let src_file2 = File::open(source).map_err(|e| AppError::Io(e.to_string()))?;
    let mut src_zip = ZipArchive::new(src_file2).map_err(|e| AppError::Parse(e.to_string()))?;
    let dest_file = File::create(dest).map_err(|e| AppError::Io(e.to_string()))?;
    let mut out = ZipWriter::new(dest_file);

    let mut written_core = false;
    let mut written_app = false;
    let mut written_custom = false;

    for i in 0..src_zip.len() {
        let mut entry = src_zip
            .by_index(i)
            .map_err(|e| AppError::Parse(e.to_string()))?;
        let name = entry
            .name()
            .map_err(|e| AppError::Parse(e.to_string()))?
            .to_string();
        if name == "docProps/core.xml" {
            if let Some(ref x) = core {
                write_zip_entry(&mut out, &name, x.as_bytes(), entry.compression())?;
            }
            written_core = true;
            continue;
        }
        if name == "docProps/app.xml" {
            if let Some(ref x) = app {
                write_zip_entry(&mut out, &name, x.as_bytes(), entry.compression())?;
            }
            written_app = true;
            continue;
        }
        if name == "docProps/custom.xml" {
            if let Some(ref x) = custom {
                write_zip_entry(&mut out, &name, x.as_bytes(), entry.compression())?;
            }
            written_custom = true;
            continue;
        }
        // Copy entry as-is.
        let mut data = Vec::new();
        entry
            .read_to_end(&mut data)
            .map_err(|e| AppError::Io(e.to_string()))?;
        let options = SimpleFileOptions::default().compression_method(entry.compression());
        out.start_file(name, options)
            .map_err(|e| AppError::Io(e.to_string()))?;
        out.write_all(&data)
            .map_err(|e| AppError::Io(e.to_string()))?;
    }

    if !written_core {
        if let Some(ref x) = core {
            write_zip_entry(
                &mut out,
                "docProps/core.xml",
                x.as_bytes(),
                CompressionMethod::Deflated,
            )?;
        }
    }
    if !written_app {
        if let Some(ref x) = app {
            write_zip_entry(
                &mut out,
                "docProps/app.xml",
                x.as_bytes(),
                CompressionMethod::Deflated,
            )?;
        }
    }
    if !written_custom {
        if let Some(ref x) = custom {
            write_zip_entry(
                &mut out,
                "docProps/custom.xml",
                x.as_bytes(),
                CompressionMethod::Deflated,
            )?;
        }
    }

    out.finish().map_err(|e| AppError::Io(e.to_string()))?;
    Ok(WriteReport {
        applied,
        warnings: Vec::new(),
    })
}

fn write_zip_entry(
    out: &mut ZipWriter<File>,
    name: &str,
    data: &[u8],
    method: CompressionMethod,
) -> Result<(), AppError> {
    let options = SimpleFileOptions::default().compression_method(method);
    out.start_file(name, options)
        .map_err(|e| AppError::Io(e.to_string()))?;
    out.write_all(data).map_err(|e| AppError::Io(e.to_string()))
}

fn set_flat_xml(
    xml: &str,
    target: &str,
    value: &str,
    allow_create: bool,
) -> Result<String, AppError> {
    // Rebuild XML: replace text of matching element, or insert before closing root.
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);
    let mut writer = Writer::new(Cursor::new(Vec::new()));
    let mut buf = Vec::new();
    let mut matched = false;
    let mut skip_text = false;
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let current_local = local_name(e.name().as_ref());
                let is_target = current_local == target;
                writer
                    .write_event(Event::Start(e.to_owned()))
                    .map_err(|e| AppError::Parse(e.to_string()))?;
                if is_target {
                    writer
                        .write_event(Event::Text(BytesText::new(value)))
                        .map_err(|e| AppError::Parse(e.to_string()))?;
                    matched = true;
                    skip_text = true;
                }
            }
            Ok(Event::Text(e)) => {
                if skip_text { /* replaced */
                } else {
                    writer
                        .write_event(Event::Text(e.to_owned()))
                        .map_err(|e| AppError::Parse(e.to_string()))?;
                }
            }
            Ok(Event::End(e)) => {
                let end_local = local_name(e.name().as_ref());
                if skip_text && end_local == target {
                    skip_text = false;
                }
                writer
                    .write_event(Event::End(e.to_owned()))
                    .map_err(|e| AppError::Parse(e.to_string()))?;
            }
            Ok(Event::Empty(e)) => {
                let current_local = local_name(e.name().as_ref());
                if current_local == target {
                    let name = e.name().as_ref().to_string();
                    writer
                        .write_event(Event::Start(e.to_owned()))
                        .map_err(|e| AppError::Parse(e.to_string()))?;
                    writer
                        .write_event(Event::Text(BytesText::new(value)))
                        .map_err(|e| AppError::Parse(e.to_string()))?;
                    writer
                        .write_event(Event::End(BytesEnd::new(name)))
                        .map_err(|e| AppError::Parse(e.to_string()))?;
                    matched = true;
                } else {
                    writer
                        .write_event(Event::Empty(e.to_owned()))
                        .map_err(|e| AppError::Parse(e.to_string()))?;
                }
            }
            Ok(Event::Eof) => break,
            Ok(e) => {
                writer
                    .write_event(e.to_owned())
                    .map_err(|e| AppError::Parse(e.to_string()))?;
            }
            Err(e) => return Err(AppError::Parse(e.to_string())),
        }
        buf.clear();
    }
    let mut out = String::from_utf8(writer.into_inner().into_inner())
        .map_err(|e| AppError::Parse(e.to_string()))?;
    if !matched {
        if !allow_create {
            return Err(AppError::Parse(format!(
                "OOXML property not found: {target}"
            )));
        }
        let prefix = match target {
            "title" | "subject" | "creator" | "description" => "dc:",
            "keywords" | "lastModifiedBy" | "revision" | "category" | "contentStatus" => "cp:",
            "created" | "modified" => "dcterms:",
            _ => "",
        };
        let elem = format!(
            "<{prefix}{target}>{}</{prefix}{target}>",
            xml_escape(value)
        );
        if let Some(pos) = out.rfind("</") {
            out.insert_str(pos, &elem);
        } else {
            return Err(AppError::Parse(format!(
                "OOXML property container not found: {target}"
            )));
        }
    }
    Ok(out)
}

fn delete_flat_xml(xml: &str, target: &str) -> Result<String, AppError> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);
    let mut writer = Writer::new(Cursor::new(Vec::new()));
    let mut buf = Vec::new();
    let mut skip_depth: usize = 0;
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let local = local_name(e.name().as_ref());
                if skip_depth > 0 {
                    skip_depth += 1;
                } else if local == target {
                    skip_depth = 1;
                } else {
                    writer
                        .write_event(Event::Start(e.to_owned()))
                        .map_err(|e| AppError::Parse(e.to_string()))?;
                }
            }
            Ok(Event::End(e)) => {
                if skip_depth > 0 {
                    skip_depth -= 1;
                } else {
                    writer
                        .write_event(Event::End(e.to_owned()))
                        .map_err(|e| AppError::Parse(e.to_string()))?;
                }
            }
            Ok(Event::Text(e)) => {
                if skip_depth == 0 {
                    writer
                        .write_event(Event::Text(e.to_owned()))
                        .map_err(|e| AppError::Parse(e.to_string()))?;
                }
            }
            Ok(Event::Empty(e)) => {
                let local = local_name(e.name().as_ref());
                if !(skip_depth == 0 && local == target) && skip_depth == 0 {
                    writer
                        .write_event(Event::Empty(e.to_owned()))
                        .map_err(|e| AppError::Parse(e.to_string()))?;
                }
            }
            Ok(Event::Eof) => break,
            Ok(e) => {
                if skip_depth == 0 {
                    writer
                        .write_event(e.to_owned())
                        .map_err(|e| AppError::Parse(e.to_string()))?;
                }
            }
            Err(e) => return Err(AppError::Parse(e.to_string())),
        }
        buf.clear();
    }
    let out = writer.into_inner().into_inner();
    String::from_utf8(out).map_err(|e| AppError::Parse(e.to_string()))
}

fn clear_flat_xml(xml: &str, preserve: &[String]) -> Result<String, AppError> {
    // Remove all direct child properties except explicitly preserved ones.
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);
    let mut writer = Writer::new(Cursor::new(Vec::new()));
    let mut buf = Vec::new();
    let mut depth: usize = 0;
    let mut skip_depth: usize = 0;
    let keep = |local: &str| preserve.iter().any(|p| p.eq_ignore_ascii_case(local));
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let local = local_name(e.name().as_ref());
                if skip_depth > 0 {
                    skip_depth += 1;
                } else if depth == 1 && !keep(&local) {
                    skip_depth = 1;
                } else {
                    writer
                        .write_event(Event::Start(e.to_owned()))
                        .map_err(|e| AppError::Parse(e.to_string()))?;
                }
                depth += 1;
            }
            Ok(Event::End(e)) => {
                depth = depth.saturating_sub(1);
                if skip_depth > 0 {
                    skip_depth -= 1;
                } else {
                    writer
                        .write_event(Event::End(e.to_owned()))
                        .map_err(|e| AppError::Parse(e.to_string()))?;
                }
            }
            Ok(Event::Text(e)) => {
                if skip_depth == 0 {
                    writer
                        .write_event(Event::Text(e.to_owned()))
                        .map_err(|e| AppError::Parse(e.to_string()))?;
                }
            }
            Ok(Event::Empty(e)) => {
                let local = local_name(e.name().as_ref());
                if skip_depth == 0 && !(depth == 1 && !keep(&local)) {
                    writer
                        .write_event(Event::Empty(e.to_owned()))
                        .map_err(|e| AppError::Parse(e.to_string()))?;
                }
            }
            Ok(Event::Eof) => break,
            Ok(e) => {
                if skip_depth == 0 {
                    writer
                        .write_event(e.to_owned())
                        .map_err(|e| AppError::Parse(e.to_string()))?;
                }
            }
            Err(e) => return Err(AppError::Parse(e.to_string())),
        }
        buf.clear();
    }
    let out = writer.into_inner().into_inner();
    String::from_utf8(out).map_err(|e| AppError::Parse(e.to_string()))
}

fn default_core_xml() -> String {
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:dcterms="http://purl.org/dc/terms/" xmlns:dcmitype="http://purl.org/dc/dcmitype/" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"></cp:coreProperties>"#.to_string()
}
fn default_app_xml() -> String {
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties" xmlns:vt="http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes"></Properties>"#.to_string()
}
fn default_custom_xml() -> String {
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/custom-properties" xmlns:vt="http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes"></Properties>"#.to_string()
}

fn next_custom_pid(xml: &str) -> u32 {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut buf = Vec::new();
    let mut max_pid = 1u32;
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => {
                if local_name(e.name().as_ref()) == "property" {
                    for a in e.attributes().flatten() {
                        if a.key.as_ref() == "pid" {
                            if let Ok(v) = a
                                .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                                .unwrap_or_default()
                                .trim()
                                .parse::<u32>()
                            {
                                max_pid = max_pid.max(v);
                            }
                        }
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    max_pid + 1
}

fn set_custom_property(xml: &str, name: &str, value: &str) -> Result<String, AppError> {
    // Simple approach: if exists delete then append.
    let without = delete_custom_property(xml, name)?;
    let pid = next_custom_pid(&without);
    // insert before </Properties>
    let prop = format!(
        r#"<property fmtid="{{D5CDD505-2E9C-101B-9397-08002B2CF9AE}}" pid="{}" name="{}"><vt:lpwstr>{}</vt:lpwstr></property>"#,
        pid,
        xml_escape(name),
        xml_escape(value)
    );
    if let Some(pos) = without.rfind("</Properties>") {
        let mut out = without.clone();
        out.insert_str(pos, &prop);
        Ok(out)
    } else {
        Ok(without)
    }
}

fn delete_custom_property(xml: &str, name: &str) -> Result<String, AppError> {
    // Remove <property ... name="NAME" ...>...</property>
    // Use a simple state machine over the raw string via quick-xml events is easier; but we can do a rough approach.
    // We'll rebuild using the parser, skipping matching property blocks.
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);
    let mut writer = Writer::new(Cursor::new(Vec::new()));
    let mut buf = Vec::new();
    let mut skip_depth: usize = 0;
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let local = local_name(e.name().as_ref());
                if skip_depth > 0 {
                    skip_depth += 1;
                } else if local == "property" {
                    let prop_name = e
                        .attributes()
                        .flatten()
                        .find(|a| a.key.as_ref() == "name")
                        .and_then(|a| {
                            a.normalized_value(quick_xml::XmlVersion::Implicit1_0)
                                .ok()
                                .map(|v| v.to_string())
                        });
                    if prop_name.as_deref() == Some(name) {
                        skip_depth = 1;
                    } else {
                        writer
                            .write_event(Event::Start(e.to_owned()))
                            .map_err(|e| AppError::Parse(e.to_string()))?;
                    }
                } else {
                    writer
                        .write_event(Event::Start(e.to_owned()))
                        .map_err(|e| AppError::Parse(e.to_string()))?;
                }
            }
            Ok(Event::End(e)) => {
                if skip_depth > 0 {
                    skip_depth -= 1;
                } else {
                    writer
                        .write_event(Event::End(e.to_owned()))
                        .map_err(|e| AppError::Parse(e.to_string()))?;
                }
            }
            Ok(Event::Empty(e)) => {
                let local = local_name(e.name().as_ref());
                if local == "property" {
                    let prop_name = e
                        .attributes()
                        .flatten()
                        .find(|a| a.key.as_ref() == "name")
                        .and_then(|a| {
                            a.normalized_value(quick_xml::XmlVersion::Implicit1_0)
                                .ok()
                                .map(|v| v.to_string())
                        });
                    if prop_name.as_deref() == Some(name) { /* skip */
                    } else {
                        writer
                            .write_event(Event::Empty(e.to_owned()))
                            .map_err(|e| AppError::Parse(e.to_string()))?;
                    }
                } else if skip_depth == 0 {
                    writer
                        .write_event(Event::Empty(e.to_owned()))
                        .map_err(|e| AppError::Parse(e.to_string()))?;
                }
            }
            Ok(Event::Text(e)) => {
                if skip_depth == 0 {
                    writer
                        .write_event(Event::Text(e.to_owned()))
                        .map_err(|e| AppError::Parse(e.to_string()))?;
                }
            }
            Ok(Event::Eof) => break,
            Ok(e) => {
                if skip_depth == 0 {
                    writer
                        .write_event(e.to_owned())
                        .map_err(|e| AppError::Parse(e.to_string()))?;
                }
            }
            Err(e) => return Err(AppError::Parse(e.to_string())),
        }
        buf.clear();
    }
    let out = writer.into_inner().into_inner();
    String::from_utf8(out).map_err(|e| AppError::Parse(e.to_string()))
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}
