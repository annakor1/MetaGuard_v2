use crate::make_tag;
use little_exif::endian::Endian;
use little_exif::exif_tag::ExifTag;
use little_exif::exif_tag_format::ExifTagFormat;
use little_exif::ifd::ExifTagGroup;
use metaguard_core::{AppError, DeleteScope, FileProbe, Tag, TagChange, WriteReport};
use std::collections::HashMap;
use std::fs::File;
use std::io::BufReader;
use std::path::Path;
use std::sync::OnceLock;

type Catalog = HashMap<String, (u16, ExifTagGroup)>;

/// Catalog is derived from the library, not from a hand-written list of fields.
fn catalog() -> &'static Catalog {
    static CAT: OnceLock<Catalog> = OnceLock::new();
    CAT.get_or_init(|| {
        let mut map = Catalog::new();
        for group in [
            ExifTagGroup::GENERIC,
            ExifTagGroup::EXIF,
            ExifTagGroup::GPS,
            ExifTagGroup::INTEROP,
        ] {
            for hex in 0u16..=u16::MAX {
                if let Ok(tag) = ExifTag::from_u16(hex, &group) {
                    let name = format!("{tag:?}")
                        .split('(')
                        .next()
                        .unwrap_or("")
                        .to_string();
                    if !name.is_empty() {
                        map.entry(name).or_insert((hex, group));
                    }
                }
            }
        }
        map
    })
}

pub fn read(probe: &FileProbe) -> Result<Vec<Tag>, AppError> {
    let file = File::open(&probe.path).map_err(|e| AppError::Io(e.to_string()))?;
    let mut reader = BufReader::new(file);
    let exif = exif::Reader::new()
        .read_from_container(&mut reader)
        .map_err(|e| AppError::Parse(e.to_string()))?;
    let mut tags = Vec::new();
    for field in exif.fields() {
        let name = field.tag.to_string();
        let group = if name.starts_with("GPS") {
            "GPS"
        } else {
            "EXIF"
        };
        let mut value = field.display_value().with_unit(&exif).to_string();
        // kamadak-exif renders ASCII text values with surrounding quotes; strip them
        // so the tag value matches the original string and writes round-trip.
        if value.len() >= 2 && value.starts_with('"') && value.ends_with('"') {
            value = value[1..value.len() - 1].to_string();
        }
        tags.push(make_tag(group, &name, value, writable(&name)));
    }
    Ok(tags)
}

fn writable(name: &str) -> bool {
    catalog().contains_key(name)
}

fn tag_from_name(name: &str, value: &str) -> Option<ExifTag> {
    let (hex, group) = *catalog().get(name)?;
    let template = ExifTag::from_u16(hex, &group).ok()?;
    let format = template.format();
    let raw = encode_value(format, value)?;
    ExifTag::from_u16_with_data(hex, &format, &raw, &Endian::Little, &group).ok()
}

fn encode_value(format: ExifTagFormat, value: &str) -> Option<Vec<u8>> {
    let bytes = match format {
        ExifTagFormat::STRING => {
            let mut b = value.as_bytes().to_vec();
            b.push(0);
            b
        }
        ExifTagFormat::INT8U | ExifTagFormat::UNDEF => value.as_bytes().to_vec(),
        ExifTagFormat::INT16U => value.parse::<u16>().ok()?.to_le_bytes().to_vec(),
        ExifTagFormat::INT32U => value.parse::<u32>().ok()?.to_le_bytes().to_vec(),
        ExifTagFormat::INT8S => vec![value.parse::<i8>().ok()? as u8],
        ExifTagFormat::INT16S => value.parse::<i16>().ok()?.to_le_bytes().to_vec(),
        ExifTagFormat::INT32S => value.parse::<i32>().ok()?.to_le_bytes().to_vec(),
        ExifTagFormat::RATIONAL64U => {
            let (n, d) = parse_rational(value)?;
            let mut b = (n as u32).to_le_bytes().to_vec();
            b.extend_from_slice(&(d as u32).to_le_bytes());
            b
        }
        ExifTagFormat::RATIONAL64S => {
            let (n, d) = parse_rational(value)?;
            let mut b = (n as i32).to_le_bytes().to_vec();
            b.extend_from_slice(&(d as i32).to_le_bytes());
            b
        }
        ExifTagFormat::FLOAT => value.parse::<f32>().ok()?.to_le_bytes().to_vec(),
        ExifTagFormat::DOUBLE => value.parse::<f64>().ok()?.to_le_bytes().to_vec(),
    };
    Some(bytes)
}

fn parse_rational(value: &str) -> Option<(i64, i64)> {
    let (n, d) = value.split_once('/')?;
    Some((n.trim().parse().ok()?, d.trim().parse().ok()?))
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

pub fn write(source: &Path, dest: &Path, changes: &[TagChange]) -> Result<WriteReport, AppError> {
    use little_exif::metadata::Metadata;

    // Always work on a full copy at dest.
    std::fs::copy(source, dest).map_err(|e| AppError::Io(e.to_string()))?;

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

        if scope.groups.is_empty()
            && scope.preserve.is_empty()
            && !scope.preserve_orientation
            && !scope.preserve_color_profile
        {
            Metadata::file_clear_metadata(dest).map_err(|e| AppError::Io(e.to_string()))?;
            return Ok(WriteReport {
                applied: 1,
                warnings: Vec::new(),
            });
        }

        // Selective delete: remove matching tags but keep preserved ones.
        let mut metadata =
            Metadata::new_from_path(dest).map_err(|e| AppError::Parse(e.to_string()))?;
        remove_except(&mut metadata, &scope);
        metadata
            .write_to_file(dest)
            .map_err(|e| AppError::Io(e.to_string()))?;
        return Ok(WriteReport {
            applied: 1,
            warnings: Vec::new(),
        });
    }

    let mut metadata = Metadata::new_from_path(dest).map_err(|e| AppError::Parse(e.to_string()))?;
    let mut applied = 0usize;
    for change in changes {
        match change {
            TagChange::Set { engine_ref, value } => {
                let name = tag_name(engine_ref);
                let tag = tag_from_name(name, value).ok_or(AppError::ReadOnlyFormat)?;
                metadata.set_tag(tag);
                applied += 1;
            }
            TagChange::Delete { engine_ref } => {
                let name = tag_name(engine_ref);
                let tag = tag_from_name(name, "").ok_or(AppError::ReadOnlyFormat)?;
                metadata.remove_tag(tag);
                applied += 1;
            }
            TagChange::SetCustom { name, value, .. } => {
                let tag = tag_from_name(name, value)
                    .ok_or_else(|| AppError::Parse(format!("unsupported EXIF field: {name}")))?;
                metadata.set_tag(tag);
                applied += 1;
            }
            TagChange::Rename {
                engine_ref,
                new_name,
            } => {
                let old_name = tag_name(engine_ref);
                let value = source_value(source, engine_ref)
                    .ok_or_else(|| AppError::Parse(format!("field not found: {engine_ref}")))?;
                let new_tag = tag_from_name(new_name, &value).ok_or_else(|| {
                    AppError::Parse(format!("unsupported target EXIF field: {new_name}"))
                })?;
                let old_tag =
                    tag_from_name(old_name, "").ok_or(AppError::ReadOnlyFormat)?;
                metadata.set_tag(new_tag);
                metadata.remove_tag(old_tag);
                applied += 1;
            }
            TagChange::DeleteAll { .. } => {}
        }
    }
    metadata
        .write_to_file(dest)
        .map_err(|e| AppError::Io(e.to_string()))?;
    Ok(WriteReport {
        applied,
        warnings: Vec::new(),
    })
}

fn tag_name(engine_ref: &str) -> &str {
    engine_ref
        .split_once(':')
        .map(|(_, n)| n)
        .unwrap_or(engine_ref)
}

fn remove_except(metadata: &mut little_exif::metadata::Metadata, scope: &DeleteScope) {
    let keep = |name: &str| {
        scope.preserve.iter().any(|p| p.eq_ignore_ascii_case(name))
            || (scope.preserve_orientation && name.eq_ignore_ascii_case("Orientation"))
            || (scope.preserve_color_profile && name.to_ascii_lowercase().contains("color"))
    };
    let mut remove = Vec::new();
    for ifd in metadata.get_ifds() {
        for tag in ifd.get_tags() {
            let name = format!("{:?}", tag);
            let name = name.split('(').next().unwrap_or("");
            if !keep(name) {
                remove.push(tag.clone());
            }
        }
    }
    for tag in remove {
        metadata.remove_tag(tag);
    }
}
