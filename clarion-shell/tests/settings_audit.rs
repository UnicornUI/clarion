//! Audit that every persisted Shell preference is either consumed by the Shell
//! or explicitly listed as locked in the settings UI.

use std::path::{Path, PathBuf};

fn collect_rs(dir: &Path, out: &mut String) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect_rs(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            let name = path.file_name().and_then(|name| name.to_str()).unwrap_or("");
            if name.ends_with("_tests.rs") || name == "ui_tests.rs" {
                continue;
            }
            out.push_str(&std::fs::read_to_string(&path).unwrap());
            out.push('\n');
        }
    }
}

#[test]
fn every_preference_is_consumed_by_the_shell_or_marked_locked() {
    let fields: Vec<String> = serde_json::to_value(clarion_preferences::Preferences::default())
        .unwrap()
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut shell_source = String::new();
    collect_rs(&root.join("src"), &mut shell_source);
    let locked = clarion_preferences::LOCKED_PREFERENCE_FIELDS;
    let missing: Vec<&String> = fields
        .iter()
        .filter(|field| !locked.contains(&field.as_str()))
        .filter(|field| !shell_source.contains(field.as_str()))
        .collect();
    assert!(
        missing.is_empty(),
        "preferences neither read by the Shell nor listed as locked: {missing:?}"
    );
    let settings = std::fs::read_to_string(root.join("../clarion-settings/src/app.rs")).unwrap();
    let widgets = std::fs::read_to_string(root.join("../clarion-settings/src/widgets.rs")).unwrap();
    assert!(widgets.contains("pub fn locked_row"));
    for id in ["dock-downloads", "bar-autohide"] {
        assert!(settings.contains(id), "missing locked settings row {id}");
    }
    assert!(
        settings.contains("当前版本尚未实现"),
        "locked rows must explain why the setting is unavailable"
    );
}
