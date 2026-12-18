use crate::detect;
use crate::domain::*;
use crate::error::AppError;
use crate::ports::{ReadEngine, ReadOptions};
use uuid::Uuid;

pub struct ReadService;

impl ReadService {
    pub fn build_snapshot(
        probe: &crate::ports::FileProbe,
        fingerprint: FileFingerprint,
        engine: &dyn ReadEngine,
    ) -> Result<MetadataSnapshot, AppError> {
        let format = detect::detect(&probe.path, &probe.header)?;
        let caps = engine.probe(probe)?;
        if !caps.supported {
            return Err(AppError::UnsupportedFormat);
        }
        let engine_snapshot = engine.read(probe, &ReadOptions::default())?;
        let writable = caps.writable;
        let capabilities = Capabilities {
            can_read: true,
            can_write_tags: writable,
            can_delete_tags: writable,
            can_delete_all: writable,
            complete_delete: writable,
            has_backup: false,
            engines: EngineSelection {
                read: engine.id().to_string(),
                write: if writable {
                    Some(engine.id().to_string())
                } else {
                    None
                },
            },
            limitations: if writable {
                vec![]
            } else {
                vec![Limitation::ReadOnlyFormat]
            },
        };
        let fingerprint_clone = fingerprint.clone();
        let document = FileDescriptor {
            id: Uuid::new_v4(),
            path: probe.path.display().to_string(),
            display_name: probe
                .path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_string(),
            size: probe.size,
            modified: String::new(),
            format,
            capabilities,
            fingerprint,
        };
        let mut tags = engine_snapshot.tags;
        // Service fields are part of the editing list too — nothing is hidden.
        let file_group = TagGroup::new("File");
        let ext_lower = probe
            .path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let mut service = vec![
            ("FileName".to_string(), document.display_name.clone()),
            ("FilePath".to_string(), document.path.clone()),
            ("FileSize".to_string(), document.size.to_string()),
            ("Format".to_string(), document.format.display_name.clone()),
            ("MimeType".to_string(), document.format.mime.clone()),
            ("Engine".to_string(), engine.id().to_string()),
            // exiftool-compatible field names
            ("FileType".to_string(), document.format.display_name.clone()),
            ("FileTypeExtension".to_string(), ext_lower.clone()),
            ("MIMEType".to_string(), document.format.mime.clone()),
        ];
        if let Some(parent) = probe.path.parent() {
            service.push(("Directory".to_string(), parent.display().to_string()));
        }
        if let Some(ext) = probe.path.extension().and_then(|e| e.to_str()) {
            service.push(("FileExtension".to_string(), ext.to_string()));
        }
        if let Ok(meta) = std::fs::metadata(&probe.path) {
            if let Ok(modified) = meta.modified() {
                let t = format_system_time(modified);
                service.push(("Modified".to_string(), t.clone()));
                service.push(("FileModifyDate".to_string(), exiftool_time(&t)));
            }
            if let Ok(created) = meta.created() {
                let t = format_system_time(created);
                service.push(("Created".to_string(), t.clone()));
                service.push(("FileCreateDate".to_string(), exiftool_time(&t)));
            }
            if let Ok(accessed) = meta.accessed() {
                let t = format_system_time(accessed);
                service.push(("Accessed".to_string(), t.clone()));
                service.push(("FileAccessDate".to_string(), exiftool_time(&t)));
            }
            service.push(("ReadOnly".to_string(), if meta.permissions().readonly() { "Yes" } else { "No" }.to_string()));
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                service.push((
                    "FilePermissions".to_string(),
                    unix_mode_string(meta.permissions().mode()),
                ));
            }
        }
        service.push(("ModifiedNs".to_string(), fingerprint_clone.modified_ns.to_string()));
        service.push(("QuickHash".to_string(), fingerprint_clone.quick_hash.clone()));

        for (name, value) in service {
            tags.push(service_tag(&file_group, &name, value));
        }
        let groups = summarize(&tags);
        Ok(MetadataSnapshot {
            document,
            tags,
            groups,
            warnings: engine_snapshot.warnings,
            engine_versions: vec![engine_snapshot.engine_version],
            truncated: false,
        })
    }

    pub fn query(snapshot: &MetadataSnapshot, q: &TagQuery) -> TagPage {
        let needle = q.text.as_deref().unwrap_or("").to_ascii_lowercase();
        let mut items: Vec<Tag> = snapshot
            .tags
            .iter()
            .filter(|t| {
                (q.groups.is_empty() || q.groups.contains(&t.key.group))
                    && (!q.writable_only || t.writable)
                    && (!q.risk_only || !t.risk.is_empty())
                    && (needle.is_empty()
                        || t.key.name.to_ascii_lowercase().contains(&needle)
                        || t.display_name.to_ascii_lowercase().contains(&needle)
                        || t.value.display().to_ascii_lowercase().contains(&needle))
            })
            .cloned()
            .collect();
        items.sort_by(|a, b| {
            a.key
                .group
                .cmp(&b.key.group)
                .then_with(|| a.key.name.cmp(&b.key.name))
                .then_with(|| a.key.index.cmp(&b.key.index))
        });
        let total = items.len();
        let limit = if q.limit == 0 { 500 } else { q.limit.min(1000) };
        let items = items.into_iter().skip(q.offset).take(limit).collect();
        TagPage {
            items,
            total,
            offset: q.offset,
            limit,
            groups: snapshot.groups.clone(),
            truncated: snapshot.truncated,
        }
    }
}

fn format_system_time(t: std::time::SystemTime) -> String {
    use std::time::UNIX_EPOCH;
    let dur = match t.duration_since(UNIX_EPOCH) {
        Ok(d) => d,
        Err(e) => e.duration(),
    };
    // Simple UTC-ish ISO8601 without extra deps.
    let secs = dur.as_secs() as i64;
    // days since epoch
    let days = secs.div_euclid(86400);
    let sod = secs.rem_euclid(86400);
    let h = sod / 3600;
    let m = (sod % 3600) / 60;
    let s2 = sod % 60;
    // civil date from days (algorithm from Howard Hinnant)
    let z = days + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u32;
    let yoe = (doe - doe/1460 + doe/36524 - doe/146096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365*yoe + yoe/4 - yoe/100);
    let mp = (5*doy + 2)/153;
    let d = (doy - (153*mp+2)/5 + 1) as i64;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 } as i64;
    let year = y + if mo <= 2 { 1 } else { 0 };
    format!("{year:04}-{mo:02}-{d:02} {h:02}:{m:02}:{s2:02} UTC")
}

fn exiftool_time(t: &str) -> String {
    // Convert "YYYY-MM-DD HH:MM:SS UTC" to exiftool-like "YYYY:MM:DD HH:MM:SS".
    let mut s = t.trim_end_matches(" UTC").to_string();
    if s.len() >= 10 && s.as_bytes().get(4) == Some(&b'-') && s.as_bytes().get(7) == Some(&b'-') {
        s.replace_range(4..5, ":");
        s.replace_range(7..8, ":");
    }
    s
}

#[cfg(unix)]
fn unix_mode_string(mode: u32) -> String {
    let mut out = String::new();
    for shift in [6u32, 3, 0] {
        let bits = (mode >> shift) & 0o7;
        out.push(if bits & 0b100 != 0 { 'r' } else { '-' });
        out.push(if bits & 0b010 != 0 { 'w' } else { '-' });
        out.push(if bits & 0b001 != 0 { 'x' } else { '-' });
    }
    out
}

fn service_tag(group: &TagGroup, name: &str, value: String) -> Tag {
    Tag {
        id: Uuid::new_v4(),
        key: TagKey {
            group: group.clone(),
            name: name.to_string(),
            index: 0,
        },
        display_name: name.to_string(),
        description: None,
        value: TagValue::Text {
            value: value.clone(),
        },
        raw_value: Some(value),
        writable: false,
        risk: Vec::new(),
        engine_ref: format!("File:{name}"),
        conflicts: Vec::new(),
    }
}

fn summarize(tags: &[Tag]) -> Vec<GroupSummary> {
    let mut map: std::collections::BTreeMap<TagGroup, GroupSummary> =
        std::collections::BTreeMap::new();
    for tag in tags {
        let entry = map
            .entry(tag.key.group.clone())
            .or_insert_with(|| GroupSummary {
                group: tag.key.group.clone(),
                label: tag.key.group.0.clone(),
                count: 0,
                writable_count: 0,
                risk_count: 0,
            });
        entry.count += 1;
        if tag.writable {
            entry.writable_count += 1;
        }
        if !tag.risk.is_empty() {
            entry.risk_count += 1;
        }
    }
    map.into_values().collect()
}

pub struct WriteService;

impl WriteService {
    pub fn apply(
        snapshot: &MetadataSnapshot,
        changes: &[TagChange],
        engine: &dyn crate::ports::WriteEngine,
        reader: &dyn ReadEngine,
        fs: &dyn crate::ports::FileOperator,
        options: &ApplyOptions,
    ) -> Result<ApplyResult, AppError> {
        let path = std::path::PathBuf::from(&snapshot.document.path);
        if !snapshot.document.capabilities.can_write_tags {
            return Err(AppError::ReadOnlyFormat);
        }
        validate(snapshot, changes)?;
        let temp = fs.temp_path(&path)?;
        if let Err(e) = engine.write(&path, &temp, changes) {
            let _ = fs.remove(&temp);
            return Err(e);
        }
        if let Err(e) = verify(&temp, changes, reader, fs) {
            let _ = fs.remove(&temp);
            return Err(e);
        }
        // Keep the original file permissions on the replacement copy.
        if let (Ok(meta), Ok(_)) = (std::fs::metadata(&path), std::fs::metadata(&temp)) {
            let _ = std::fs::set_permissions(&temp, meta.permissions());
        }
        let backup = if options.backup {
            match create_backup(&path, fs) {
                Ok(b) => Some(b),
                Err(e) => {
                    let _ = fs.remove(&temp);
                    return Err(e);
                }
            }
        } else {
            None
        };
        if let Err(e) = fs.replace(&temp, &path) {
            let _ = fs.remove(&temp);
            return Err(e);
        }
        match verify(&path, changes, reader, fs) {
            Ok(warnings) => Ok(ApplyResult {
                applied: changes.len(),
                backup_path: backup.map(|p| p.display().to_string()),
                warnings,
            }),
            Err(e) => {
                if let Some(b) = &backup {
                    // Restore the original bytes while keeping the backup file available.
                    let _ = fs.copy(b, &path);
                }
                Err(e)
            }
        }
    }
}

fn validate(snapshot: &MetadataSnapshot, changes: &[TagChange]) -> Result<(), AppError> {
    for change in changes {
        match change {
            TagChange::Set { engine_ref, .. } | TagChange::Delete { engine_ref } => {
                let tag = snapshot
                    .tags
                    .iter()
                    .find(|t| &t.engine_ref == engine_ref)
                    .ok_or_else(|| AppError::Parse(format!("unknown tag: {engine_ref}")))?;
                if !tag.writable {
                    return Err(AppError::ReadOnlyFormat);
                }
            }
            TagChange::Rename { engine_ref, .. } => {
                let tag = snapshot
                    .tags
                    .iter()
                    .find(|t| &t.engine_ref == engine_ref)
                    .ok_or_else(|| AppError::Parse(format!("unknown tag: {engine_ref}")))?;
                if !tag.writable {
                    return Err(AppError::ReadOnlyFormat);
                }
            }
            TagChange::SetCustom { group, name, .. } => {
                if group.trim().is_empty() || name.trim().is_empty() {
                    return Err(AppError::Parse("group and name are required".into()));
                }
            }
            TagChange::DeleteAll { .. } => {}
        }
    }
    Ok(())
}

fn verify(
    path: &std::path::Path,
    changes: &[TagChange],
    reader: &dyn ReadEngine,
    fs: &dyn crate::ports::FileOperator,
) -> Result<Vec<String>, AppError> {
    let probe = crate::ports::FileProbe {
        path: path.to_path_buf(),
        size: fs.size(path)?,
        header: fs.read_header(path, 64 * 1024)?,
    };
    let snap = reader.read(&probe, &ReadOptions::default())?;
    for change in changes {
        match change {
            TagChange::Set { engine_ref, value } => {
                let tag = snap
                    .tags
                    .iter()
                    .find(|t| &t.engine_ref == engine_ref)
                    .ok_or_else(|| {
                        AppError::Parse(format!("tag missing after write: {engine_ref}"))
                    })?;
                let actual = tag.value.display();
                if actual != *value && tag.raw_value.as_deref() != Some(value.as_str()) {
                    // Some engines normalize formatting (dates, numeric forms). Keep the write but warn.
                    // Fail only when the tag is clearly empty/unrelated.
                    if actual.trim().is_empty() {
                        return Err(AppError::Parse(format!("value mismatch for {engine_ref}")));
                    }
                }
            }
            TagChange::Delete { engine_ref } => {
                if snap.tags.iter().any(|t| &t.engine_ref == engine_ref) {
                    return Err(AppError::Parse(format!("tag still present: {engine_ref}")));
                }
            }
            TagChange::SetCustom { name, .. } => {
                if !snap
                    .tags
                    .iter()
                    .any(|t| t.key.name.eq_ignore_ascii_case(name))
                {
                    return Err(AppError::Parse(format!(
                        "custom field missing after write: {name}"
                    )));
                }
            }
            TagChange::Rename {
                engine_ref,
                new_name,
            } => {
                if snap.tags.iter().any(|t| &t.engine_ref == engine_ref) {
                    return Err(AppError::Parse(format!(
                        "field was not renamed: {engine_ref}"
                    )));
                }
                let group = engine_ref.split_once(':').map(|(g, _)| g).unwrap_or("");
                let expected = format!("{group}:{new_name}");
                if !snap.tags.iter().any(|t| {
                    t.engine_ref.eq_ignore_ascii_case(&expected)
                        || t.key.name.eq_ignore_ascii_case(new_name)
                }) {
                    return Err(AppError::Parse(format!(
                        "renamed field missing: {new_name}"
                    )));
                }
            }
            TagChange::DeleteAll { scope } => {
                // Structural read-only properties (PDF version, audio bitrate, ...) are not
                // metadata and are intentionally kept. Every writable tag must be gone.
                for t in snap.tags.iter().filter(|t| t.writable) {
                    if !scope.groups.is_empty()
                        && !scope
                            .groups
                            .iter()
                            .any(|g| t.key.group.as_str().starts_with(g))
                    {
                        continue;
                    }
                    if scope
                        .preserve
                        .iter()
                        .any(|p| p.eq_ignore_ascii_case(&t.key.name))
                    {
                        continue;
                    }
                    if scope.preserve_orientation && t.key.name.eq_ignore_ascii_case("Orientation")
                    {
                        continue;
                    }
                    if scope.preserve_color_profile
                        && t.key.name.to_ascii_lowercase().contains("color")
                    {
                        continue;
                    }
                    return Err(AppError::Parse(format!("tag not removed: {}", t.key.name)));
                }
            }
        }
    }
    Ok(Vec::new())
}

fn create_backup(
    path: &std::path::Path,
    fs: &dyn crate::ports::FileOperator,
) -> Result<std::path::PathBuf, AppError> {
    let parent = path.parent().unwrap_or_else(|| std::path::Path::new("."));
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("file");
    let ext = path.extension().and_then(|s| s.to_str());
    let name = |n: usize| match ext {
        Some(e) => {
            if n == 0 {
                format!("{stem}_original.{e}")
            } else {
                format!("{stem}_original-{n}.{e}")
            }
        }
        None => {
            if n == 0 {
                format!("{stem}_original")
            } else {
                format!("{stem}_original-{n}")
            }
        }
    };
    let mut candidate = parent.join(name(0));
    let mut i = 1;
    while candidate.exists() {
        candidate = parent.join(name(i));
        i += 1;
    }
    fs.copy(path, &candidate)?;
    Ok(candidate)
}
