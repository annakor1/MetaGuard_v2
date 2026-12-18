use metaguard_core::TagChange;

#[test]
fn tag_changes_deserialize_from_frontend_camel_case() {
    let set: TagChange = serde_json::from_str(
        r#"{"op":"set","engineRef":"EXIF:Artist","value":"New Artist"}"#,
    )
    .unwrap();
    match set {
        TagChange::Set { engine_ref, value } => {
            assert_eq!(engine_ref, "EXIF:Artist");
            assert_eq!(value, "New Artist");
        }
        other => panic!("unexpected change: {other:?}"),
    }

    let del: TagChange =
        serde_json::from_str(r#"{"op":"delete","engineRef":"EXIF:Artist"}"#).unwrap();
    assert!(matches!(del, TagChange::Delete { engine_ref } if engine_ref == "EXIF:Artist"));

    let ren: TagChange = serde_json::from_str(
        r#"{"op":"rename","engineRef":"EXIF:Artist","newName":"Author"}"#,
    )
    .unwrap();
    assert!(matches!(
        ren,
        TagChange::Rename { engine_ref, new_name }
            if engine_ref == "EXIF:Artist" && new_name == "Author"
    ));

    let all: TagChange = serde_json::from_str(
        r#"{"op":"deleteAll","scope":{"groups":[],"preserve":[],"preserveColorProfile":false,"preserveOrientation":false}}"#,
    )
    .unwrap();
    assert!(matches!(all, TagChange::DeleteAll { .. }));
}
