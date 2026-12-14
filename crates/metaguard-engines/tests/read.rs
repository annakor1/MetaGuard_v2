use metaguard_core::ReadService;
use metaguard_engines::LibraryEngine;
use metaguard_platform::probe_file;

#[test]
fn reads_jpeg_artist_and_capabilities() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/fixtures/sample.jpg"
    );
    let (probe, fp) = probe_file(path).expect("probe");
    let engine = LibraryEngine::new();
    let snap = ReadService::build_snapshot(&probe, fp, &engine).expect("snapshot");
    assert_eq!(snap.document.format.id, "jpeg");
    assert!(snap.document.capabilities.can_read);
    assert!(snap.document.capabilities.can_write_tags);
    assert!(snap
        .tags
        .iter()
        .any(|t| t.key.name == "Artist" && t.value.display() == "Test Artist"));
}
