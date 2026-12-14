use crate::make_tag;
use metaguard_core::{AppError, DeleteScope, FileProbe, Tag, TagChange, WriteReport};
use std::fs::File;
use std::io::BufReader;
use std::path::Path;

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
    tag_from_name(name, "").is_some()
}

fn tag_from_name(name: &str, value: &str) -> Option<little_exif::exif_tag::ExifTag> {
    use little_exif::exif_tag::ExifTag as T;
    let v = value.to_string();
    Some(match name {
        "Artist" => T::Artist(v),
        "ImageDescription" => T::ImageDescription(v),
        "Copyright" => T::Copyright(v),
        "Software" => T::Software(v),
        "Make" => T::Make(v),
        "Model" => T::Model(v),
        "DateTime" | "ModifyDate" => T::ModifyDate(v),
        "DateTimeOriginal" => T::DateTimeOriginal(v),
        "CreateDate" => T::CreateDate(v),
        "SpectralSensitivity" => T::SpectralSensitivity(v),
        "OffsetTime" => T::OffsetTime(v),
        "OffsetTimeOriginal" => T::OffsetTimeOriginal(v),
        "OffsetTimeDigitized" => T::OffsetTimeDigitized(v),
        "SubSecTime" => T::SubSecTime(v),
        "SubSecTimeOriginal" => T::SubSecTimeOriginal(v),
        "SubSecTimeDigitized" => T::SubSecTimeDigitized(v),
        "RelatedSoundFile" => T::RelatedSoundFile(v),
        "ImageUniqueID" => T::ImageUniqueID(v),
        "OwnerName" => T::OwnerName(v),
        "SerialNumber" => T::SerialNumber(v),
        "LensMake" => T::LensMake(v),
        "LensModel" => T::LensModel(v),
        "LensSerialNumber" => T::LensSerialNumber(v),
        "GPSLatitudeRef" => T::GPSLatitudeRef(v),
        "GPSLongitudeRef" => T::GPSLongitudeRef(v),
        "GPSSatellites" => T::GPSSatellites(v),
        "GPSStatus" => T::GPSStatus(v),
        "GPSMeasureMode" => T::GPSMeasureMode(v),
        "GPSSpeedRef" => T::GPSSpeedRef(v),
        "GPSTrackRef" => T::GPSTrackRef(v),
        "GPSImgDirectionRef" => T::GPSImgDirectionRef(v),
        "GPSMapDatum" => T::GPSMapDatum(v),
        "GPSDestLatitudeRef" => T::GPSDestLatitudeRef(v),
        "GPSDestLongitudeRef" => T::GPSDestLongitudeRef(v),
        "GPSDestBearingRef" => T::GPSDestBearingRef(v),
        "GPSDestDistanceRef" => T::GPSDestDistanceRef(v),
        "GPSDateStamp" => T::GPSDateStamp(v),
        "UserComment" => T::UserComment(v.into_bytes()),
        _ => return None,
    })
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
                let old_tag = tag_from_name(old_name, "")
                    .ok_or_else(|| AppError::ReadOnlyFormat)?;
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
