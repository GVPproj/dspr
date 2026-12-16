//! Resolve sibling schema references as the published site does, without network access.
use jsonschema::{Registry, Validator};

pub fn validator(source: &str) -> Validator {
    let mut registry = Registry::new();
    for (name, text) in [
        (
            "measure",
            include_str!("../../docs/site/public/measure-v1.schema.json"),
        ),
        (
            "curve",
            include_str!("../../docs/site/public/curve-v1.schema.json"),
        ),
        (
            "suite",
            include_str!("../../docs/site/public/suite-v1.schema.json"),
        ),
    ] {
        let schema = serde_json::from_str::<serde_json::Value>(text).unwrap();
        registry = registry
            .add(format!("https://dspr.test/{name}-v1.schema.json"), schema)
            .unwrap();
    }
    let registry = registry.prepare().unwrap();
    jsonschema::options()
        .with_registry(&registry)
        .with_base_uri("https://dspr.test/")
        .offline()
        .build(&serde_json::from_str(source).unwrap())
        .unwrap()
}
