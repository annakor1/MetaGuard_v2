use crate::make_tag;
use lofty::config::WriteOptions;
use lofty::file::{AudioFile, TaggedFileExt};
use lofty::prelude::{ItemKey, TagExt};
use lofty::tag::{Tag, TagType};
use metaguard_core::{AppError, FileProbe, Tag as MgTag, TagChange, WriteReport};
use std::path::Path;

pub fn read(probe: &FileProbe) -> Result<Vec<MgTag>, AppError> {
    let tagged = lofty::read_from_path(&probe.path).map_err(|e| AppError::Parse(e.to_string()))?;
    let mut tags = Vec::new();

    // The primary tag container is the one our writer edits, so its items keep
    // the canonical `AUDIO:<name>` reference. Secondary containers are exposed
    // read-only so that viewing shows them without creating ambiguous,
    // unwritable duplicates of the same tag name.
    let mut seen = std::collections::HashSet::new();
    let primary_type = tagged.primary_tag_type();
    if let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag()) {
        for item in tag.items() {
            let name = format!("{:?}", item.key());
            let value = item
                .value()
                .text()
                .map(str::to_string)
                .unwrap_or_else(|| format!("{:?}", item.value()));
            if seen.insert(name.clone()) {
                tags.push(make_tag("AUDIO", &name, value, key_for(&name).is_some()));
            }
        }
    }
    for tag in tagged.tags() {
        if tag.tag_type() == primary_type {
            continue;
        }
        let tag_name = format!("{:?}", tag.tag_type());
        let group = format!("AUDIO.{tag_name}");
        for item in tag.items() {
            let name = format!("{:?}", item.key());
            if !seen.insert(name.clone()) {
                continue;
            }
            let value = item
                .value()
                .text()
                .map(str::to_string)
                .unwrap_or_else(|| format!("{:?}", item.value()));
            tags.push(make_tag(&group, &name, value, false));
        }
    }

    // Basic file-level info
    let props = tagged.properties();
    tags.push(make_tag(
        "AUDIO",
        "DurationSeconds",
        format!(
            "{:.2}",
            (props.duration().as_secs_f64() * 100.0).round() / 100.0
        ),
        false,
    ));
    if let Some(br) = props.audio_bitrate() {
        tags.push(make_tag("AUDIO", "BitrateKbps", br.to_string(), false));
    }
    if let Some(sr) = props.sample_rate() {
        tags.push(make_tag("AUDIO", "SampleRateHz", sr.to_string(), false));
    }
    if let Some(ch) = props.channels() {
        tags.push(make_tag("AUDIO", "Channels", ch.to_string(), false));
    }
    Ok(tags)
}

fn key_for(name: &str) -> Option<ItemKey> {
    ItemKey::VARIANTS
        .iter()
        .copied()
        .find(|k| format!("{k:?}").eq_ignore_ascii_case(name))
        .or_else(|| ItemKey::from_key(TagType::Id3v2, name))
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
    std::fs::copy(source, dest).map_err(|e| AppError::Io(e.to_string()))?;
    let mut tagged = lofty::read_from_path(dest).map_err(|e| AppError::Parse(e.to_string()))?;

    if changes
        .iter()
        .any(|c| matches!(c, TagChange::DeleteAll { .. }))
    {
        // Clear items instead of removing the containers: with no tag types left,
        // lofty has nothing to serialize and the original tags survive in the copy.
        let types: Vec<TagType> = tagged.tags().iter().map(|t| t.tag_type()).collect();
        for t in types {
            if let Some(tag) = tagged.tag_mut(t) {
                tag.clear();
            }
        }
        tagged
            .save_to_path(dest, WriteOptions::default())
            .map_err(|e| AppError::Engine(e.to_string()))?;
        return Ok(WriteReport {
            applied: 1,
            warnings: Vec::new(),
        });
    }

    let tag_type = tagged.primary_tag_type();
    if tagged.primary_tag().is_none() {
        tagged.insert_tag(Tag::new(tag_type));
    }
    let tag = tagged
        .primary_tag_mut()
        .ok_or_else(|| AppError::Parse("no tag container in file".into()))?;
    let mut applied = 0usize;
    for change in changes {
        match change {
            TagChange::Set { engine_ref, value } => {
                let name = tag_name(engine_ref);
                let key = key_for(name).ok_or(AppError::ReadOnlyFormat)?;
                tag.insert_text(key, value.clone());
                applied += 1;
            }
            TagChange::Delete { engine_ref } => {
                let name = tag_name(engine_ref);
                let key = key_for(name).ok_or(AppError::ReadOnlyFormat)?;
                tag.remove_key(key);
                applied += 1;
            }
            TagChange::SetCustom { name, value, .. } => {
                let key = key_for(name)
                    .ok_or_else(|| AppError::Parse(format!("unsupported audio field: {name}")))?;
                tag.insert_text(key, value.clone());
                applied += 1;
            }
            TagChange::Rename {
                engine_ref,
                new_name,
            } => {
                let old_name = tag_name(engine_ref);
                let value = source_value(source, engine_ref)
                    .ok_or_else(|| AppError::Parse(format!("field not found: {engine_ref}")))?;
                let old_key = key_for(old_name).ok_or(AppError::ReadOnlyFormat)?;
                let new_key = key_for(new_name).ok_or_else(|| {
                    AppError::Parse(format!("unsupported target audio field: {new_name}"))
                })?;
                tag.remove_key(old_key);
                tag.insert_text(new_key, value);
                applied += 1;
            }
            TagChange::DeleteAll { .. } => {}
        }
    }
    tagged
        .save_to_path(dest, WriteOptions::default())
        .map_err(|e| AppError::Engine(e.to_string()))?;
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
