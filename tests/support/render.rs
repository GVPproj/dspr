use crate::contract;
use assert_cmd::Command;
use serde_json::Value;
use std::sync::LazyLock;
use std::time::Duration;

pub static SCHEMA: LazyLock<jsonschema::Validator> =
    LazyLock::new(|| contract::validator(include_str!("../../docs/src/render-v1.schema.json")));

pub fn report(cmd: &mut Command, exit: i32) -> Value {
    let result = cmd
        .arg("--json")
        .timeout(Duration::from_secs(15))
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(exit), "{cmd:?}: {result:?}");
    let doc: Value = serde_json::from_slice(&result.stdout).unwrap();
    SCHEMA.validate(&doc).unwrap();
    assert_eq!(doc["version"], 1);
    assert_eq!(doc.get("output").is_some(), exit == 0);
    assert_eq!(doc.get("error").is_some(), exit != 0);
    doc
}
