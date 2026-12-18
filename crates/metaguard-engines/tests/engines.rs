use metaguard_core::{ApplyOptions, DeleteScope, ReadService, TagChange, WriteService};
use metaguard_engines::LibraryEngine;
use metaguard_platform::{probe_file, PlatformFs};
use std::fs;
use std::path::{Path, PathBuf};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures")
        .join(name)
}

fn temp_copy(name: &str) -> PathBuf {
    let src = fixture(name);
    let p = Path::new(name);
    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("file");
    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("");
    let filename = if ext.is_empty() {
        format!(
            "metaguard-test-{}-{}-{}",
            std::process::id(),
            stem,
            uuid::Uuid::new_v4()
        )
    } else {
        format!(
            "metaguard-test-{}-{}-{}.{}",
            std::process::id(),
            stem,
            uuid::Uuid::new_v4(),
            ext
        )
    };
    let dst = std::env::temp_dir().join(filename);
    fs::copy(src, &dst).unwrap();
    dst
}

fn snapshot(path: &Path) -> metaguard_core::MetadataSnapshot {
    let (probe, fp) = probe_file(&path.to_string_lossy()).unwrap();
    ReadService::build_snapshot(&probe, fp, &LibraryEngine::new()).unwrap()
}

fn apply(path: &Path, changes: Vec<TagChange>) -> metaguard_core::ApplyResult {
    let snap = snapshot(path);
    WriteService::apply(
        &snap,
        &changes,
        &LibraryEngine::new(),
        &LibraryEngine::new(),
        &PlatformFs,
        &ApplyOptions { backup: false },
    )
    .unwrap()
}

#[test]
fn jpeg_set_and_delete_artist() {
    let path = temp_copy("sample.jpg");
    apply(
        &path,
        vec![TagChange::Set {
            engine_ref: "EXIF:Artist".into(),
            value: "New Artist".into(),
        }],
    );
    let snap = snapshot(&path);
    assert!(snap
        .tags
        .iter()
        .any(|t| t.key.name == "Artist" && t.value.display() == "New Artist"));
    apply(
        &path,
        vec![TagChange::Delete {
            engine_ref: "EXIF:Artist".into(),
        }],
    );
    let snap = snapshot(&path);
    assert!(!snap.tags.iter().any(|t| t.key.name == "Artist"));
    fs::remove_file(path).unwrap();
}

#[test]
fn jpeg_edit_numeric_field_and_invalid_value_error() {
    let path = temp_copy("sample.jpg");
    apply(
        &path,
        vec![TagChange::Set {
            engine_ref: "EXIF:XResolution".into(),
            value: "300".into(),
        }],
    );
    let snap = snapshot(&path);
    let xres = snap
        .tags
        .iter()
        .find(|t| t.key.name == "XResolution")
        .unwrap();
    assert!(xres.value.display().starts_with("300"));

    let snap = snapshot(&path);
    let err = WriteService::apply(
        &snap,
        &[TagChange::Set {
            engine_ref: "EXIF:XResolution".into(),
            value: "not-a-number".into(),
        }],
        &LibraryEngine::new(),
        &LibraryEngine::new(),
        &PlatformFs,
        &ApplyOptions { backup: false },
    )
    .unwrap_err();
    assert_eq!(err.code(), "E_PARSE");
    fs::remove_file(path).unwrap();
}

#[test]
fn ooxml_delete_all_keeps_valid_zip() {
    let path = temp_copy("sample.docx");
    apply(
        &path,
        vec![TagChange::DeleteAll {
            scope: DeleteScope::default(),
        }],
    );
    let snap = snapshot(&path);
    assert!(!snap.tags.iter().any(|t| t.writable));
    let file = fs::File::open(&path).unwrap();
    let mut zip = zip::ZipArchive::new(file).unwrap();
    assert!(zip.by_name("docProps/custom.xml").is_ok());
    fs::remove_file(path).unwrap();
}

#[test]
fn ooxml_rename_core_field_stays_in_core() {
    let path = temp_copy("sample.docx");
    apply(
        &path,
        vec![TagChange::Rename {
            engine_ref: "Office.Core:title".into(),
            new_name: "subject".into(),
        }],
    );
    let snap = snapshot(&path);
    assert!(snap
        .tags
        .iter()
        .any(|t| t.key.group.as_str() == "Office.Core"
            && t.key.name == "subject"
            && t.value.display() == "Old Title"));
    assert!(!snap.tags.iter().any(|t| t.key.name == "title"));
    fs::remove_file(path).unwrap();
}

#[test]
fn ooxml_set_core_property_and_custom() {
    let path = temp_copy("sample.docx");
    apply(
        &path,
        vec![
            TagChange::Set {
                engine_ref: "Office.Core:title".into(),
                value: "Fresh Title".into(),
            },
            TagChange::Set {
                engine_ref: "Office.Custom:Project".into(),
                value: "Beta".into(),
            },
        ],
    );
    let snap = snapshot(&path);
    assert!(snap
        .tags
        .iter()
        .any(|t| t.key.name == "title" && t.value.display() == "Fresh Title"));
    assert!(snap
        .tags
        .iter()
        .any(|t| t.key.name == "Project" && t.value.display() == "Beta"));
    fs::remove_file(path).unwrap();
}

#[test]
fn ooxml_delete_all_clears_core() {
    let path = temp_copy("sample.docx");
    apply(
        &path,
        vec![TagChange::DeleteAll {
            scope: DeleteScope::default(),
        }],
    );
    let snap = snapshot(&path);
    assert!(!snap.tags.iter().any(|t| t.key.name == "title"));
    assert!(!snap.tags.iter().any(|t| t.key.name == "creator"));
    fs::remove_file(path).unwrap();
}

#[test]
fn pdf_set_info_title() {
    let path = temp_copy("sample.pdf");
    apply(
        &path,
        vec![TagChange::Set {
            engine_ref: "PDF.Info:Title".into(),
            value: "Fresh PDF".into(),
        }],
    );
    let snap = snapshot(&path);
    assert!(snap
        .tags
        .iter()
        .any(|t| t.key.name == "Title" && t.value.display() == "Fresh PDF"));
    fs::remove_file(path).unwrap();
}

#[test]
fn backup_is_created_and_original_preserved() {
    let path = temp_copy("sample.jpg");
    let original = fs::read(&path).unwrap();
    let snap = snapshot(&path);
    let result = WriteService::apply(
        &snap,
        &[TagChange::Set {
            engine_ref: "EXIF:Artist".into(),
            value: "Backup Artist".into(),
        }],
        &LibraryEngine::new(),
        &LibraryEngine::new(),
        &PlatformFs,
        &ApplyOptions { backup: true },
    )
    .unwrap();
    let backup = PathBuf::from(result.backup_path.unwrap());
    assert_eq!(fs::read(&backup).unwrap(), original);
    assert_ne!(fs::read(&path).unwrap(), original);
    fs::remove_file(backup).unwrap();
    fs::remove_file(path).unwrap();
}

#[test]
fn audio_set_track_title() {
    let path = temp_copy("sample.mp3");
    apply(
        &path,
        vec![TagChange::Set {
            engine_ref: "AUDIO:TrackTitle".into(),
            value: "New Song".into(),
        }],
    );
    let snap = snapshot(&path);
    assert!(snap
        .tags
        .iter()
        .any(|t| t.key.name == "TrackTitle" && t.value.display() == "New Song"));
    fs::remove_file(path).unwrap();
}

#[test]
fn audio_delete_all_removes_tags() {
    let path = temp_copy("sample.mp3");
    apply(
        &path,
        vec![TagChange::DeleteAll {
            scope: DeleteScope::default(),
        }],
    );
    let snap = snapshot(&path);
    assert!(!snap.tags.iter().any(|t| t.writable));
    fs::remove_file(path).unwrap();
}

#[test]
fn ooxml_custom_field_add_and_rename() {
    let path = temp_copy("sample.docx");
    apply(
        &path,
        vec![TagChange::SetCustom {
            group: "Office.Custom".into(),
            name: "Reviewer".into(),
            value: "Alice".into(),
        }],
    );
    let snap = snapshot(&path);
    assert!(snap
        .tags
        .iter()
        .any(|t| t.key.name == "Reviewer" && t.value.display() == "Alice"));

    apply(
        &path,
        vec![TagChange::Rename {
            engine_ref: "Office.Custom:Reviewer".into(),
            new_name: "CheckedBy".into(),
        }],
    );
    let snap = snapshot(&path);
    assert!(!snap.tags.iter().any(|t| t.key.name == "Reviewer"));
    assert!(snap
        .tags
        .iter()
        .any(|t| t.key.name == "CheckedBy" && t.value.display() == "Alice"));
    fs::remove_file(path).unwrap();
}

#[test]
fn pdf_custom_field_add_and_rename() {
    let path = temp_copy("sample.pdf");
    apply(
        &path,
        vec![TagChange::SetCustom {
            group: "PDF.Info".into(),
            name: "CustomOne".into(),
            value: "First".into(),
        }],
    );
    let snap = snapshot(&path);
    assert!(snap
        .tags
        .iter()
        .any(|t| t.key.name == "CustomOne" && t.value.display() == "First"));

    apply(
        &path,
        vec![TagChange::Rename {
            engine_ref: "PDF.Info:CustomOne".into(),
            new_name: "CustomTwo".into(),
        }],
    );
    let snap = snapshot(&path);
    assert!(!snap.tags.iter().any(|t| t.key.name == "CustomOne"));
    assert!(snap
        .tags
        .iter()
        .any(|t| t.key.name == "CustomTwo" && t.value.display() == "First"));
    fs::remove_file(path).unwrap();
}
