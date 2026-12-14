use metaguard_core::detect::detect;
use metaguard_core::FormatFamily;
use std::path::Path;

#[test]
fn detects_jpeg() {
    let f = detect(Path::new("x.jpg"), &[0xFF, 0xD8, 0xFF, 0xE0]).unwrap();
    assert_eq!(f.id, "jpeg");
    assert_eq!(f.family, FormatFamily::Image);
}

#[test]
fn detects_png() {
    let f = detect(Path::new("x.png"), b"\x89PNG\r\n\x1a\n").unwrap();
    assert_eq!(f.id, "png");
}

#[test]
fn detects_pdf() {
    let f = detect(Path::new("x.pdf"), b"%PDF-1.7").unwrap();
    assert_eq!(f.id, "pdf");
}

#[test]
fn detects_mp3() {
    let f = detect(Path::new("x.mp3"), b"ID3\x04").unwrap();
    assert_eq!(f.id, "mp3");
}

#[test]
fn detects_ole_office() {
    let f = detect(
        Path::new("x.doc"),
        &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1],
    )
    .unwrap();
    assert_eq!(f.family, FormatFamily::OleOffice);
}

#[test]
fn detects_ooxml_by_zip_and_extension() {
    let f = detect(Path::new("x.docx"), b"PK\x03\x04").unwrap();
    assert_eq!(f.id, "docx");
    assert_eq!(f.family, FormatFamily::Ooxml);
}
