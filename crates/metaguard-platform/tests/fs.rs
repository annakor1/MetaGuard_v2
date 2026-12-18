use metaguard_core::FileOperator;
use metaguard_platform::{probe_file, validate_user_path, PlatformFs};
use std::fs;
use std::path::{Path, PathBuf};

fn fixture() -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures");
    for name in ["sample.jpg", "IMG_20260119_093034.jpg", "IMG_20260102_155227.jpg"] {
        let p = dir.join(name);
        if p.exists() {
            return p;
        }
    }
    dir.join("sample.jpg")
}

fn tmpdir(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!(
        "metaguard-platform-{}-{}-{}",
        std::process::id(),
        name,
        uuid::Uuid::new_v4()
    ));
    fs::create_dir_all(&p).unwrap();
    p
}

#[test]
fn validate_rejects_bad_paths_and_accepts_file() {
    assert!(validate_user_path("").is_err());
    assert!(validate_user_path("file\u{0}name").is_err());
    assert!(validate_user_path("/definitely/missing/mg-file.jpg").is_err());
    let dir = tmpdir("dir");
    assert!(validate_user_path(&dir.to_string_lossy()).is_err());
    let f = fixture();
    let ok = validate_user_path(&f.to_string_lossy()).unwrap();
    assert!(ok.is_file());
    fs::remove_dir(dir).unwrap();
}

#[test]
fn probe_fingerprint_is_stable_and_detects_change() {
    let dir = tmpdir("fingerprint");
    let f = dir.join("photo.jpg");
    fs::copy(fixture(), &f).unwrap();
    let (_, a) = probe_file(&f.to_string_lossy()).unwrap();
    let (_, b) = probe_file(&f.to_string_lossy()).unwrap();
    assert_eq!(a.quick_hash, b.quick_hash);
    assert_eq!(a.size, b.size);
    assert!(a.modified_ns > 0);

    let mut data = fs::read(&f).unwrap();
    if let Some(last) = data.last_mut() {
        *last ^= 0xFF;
    }
    fs::write(&f, &data).unwrap();
    let (_, c) = probe_file(&f.to_string_lossy()).unwrap();
    assert_ne!(
        a.quick_hash, c.quick_hash,
        "change in the tail must alter the quick hash"
    );

    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn copy_file_atomic_copies_and_refuses_overwriting_source() {
    let dir = tmpdir("copy");
    let src = dir.join("photo.jpg");
    let dst = dir.join("copy.jpg");
    fs::copy(fixture(), &src).unwrap();
    let original = fs::read(&src).unwrap();

    metaguard_platform::copy_file_atomic(&src, &dst).unwrap();
    assert_eq!(fs::read(&dst).unwrap(), original);
    assert_eq!(fs::read(&src).unwrap(), original);

    // Overwriting through an already existing destination is allowed.
    fs::write(&dst, b"old").unwrap();
    metaguard_platform::copy_file_atomic(&src, &dst).unwrap();
    assert_eq!(fs::read(&dst).unwrap(), original);

    // Copying onto itself must never truncate the source.
    assert!(metaguard_platform::copy_file_atomic(&src, &src).is_err());
    assert_eq!(fs::read(&src).unwrap(), original);

    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn platform_fs_copy_replace_remove_roundtrip() {
    let dir = tmpdir("ops");
    let src = dir.join("src.jpg");
    let dst = dir.join("dst.jpg");
    fs::copy(fixture(), &src).unwrap();

    let fs_ops = PlatformFs;
    let temp = fs_ops.temp_path(&dst).unwrap();
    assert_eq!(temp.parent(), Some(dir.as_path()));
    assert!(temp.to_string_lossy().contains("metaguard-tmp"));

    fs_ops.copy(&src, &temp).unwrap();
    assert_eq!(fs_ops.size(&temp).unwrap(), fs_ops.size(&src).unwrap());
    assert!(!fs_ops.read_header(&temp, 8).unwrap().is_empty());

    fs_ops.replace(&temp, &dst).unwrap();
    assert!(dst.exists());
    assert!(!temp.exists());
    assert_eq!(fs::read(&src).unwrap(), fs::read(&dst).unwrap());

    fs_ops.remove(&dst).unwrap();
    assert!(!dst.exists());
    fs::remove_dir_all(dir).unwrap();
}
