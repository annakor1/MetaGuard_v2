use metaguard_core::ReadService;
use metaguard_engines::LibraryEngine;
use metaguard_platform::probe_file;

#[test]
fn reads_jpeg_fields_and_capabilities() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures");
    let path = ["sample.jpg", "IMG_20260102_155227.jpg", "IMG_20260119_093034.jpg"]
        .iter()
        .map(|n| dir.join(n))
        .find(|p| p.exists())
        .expect("jpeg fixture");
    let (probe, fp) = probe_file(&path.to_string_lossy()).expect("probe");
    let engine = LibraryEngine::new();
    let snap = ReadService::build_snapshot(&probe, fp, &engine).expect("snapshot");
    assert_eq!(snap.document.format.id, "jpeg");
    assert!(snap.document.capabilities.can_read);
    assert!(snap.document.capabilities.can_write_tags);
    assert!(snap.tags.iter().any(|t| t.key.name == "Make"));
    assert!(snap.tags.iter().any(|t| t.key.name == "Model"));
    assert!(snap.tags.iter().any(|t| t.key.name == "FileType"));
    assert!(snap.tags.iter().any(|t| t.key.name == "ImageSize"));
}
