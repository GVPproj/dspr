//! Check both saved documentation plots and fresh native runs against the same report fields.
use serde_json::Value;

pub fn check(case: &Value, svg: &str) {
    let plot = roxmltree::Document::parse(svg).unwrap();
    for (ch, name) in ["left", "right"].iter().enumerate() {
        let panel = plot
            .descendants()
            .find(|n| n.attribute("data-channel") == Some(name))
            .unwrap();
        for (i, p) in case["points"].as_array().unwrap().iter().enumerate() {
            let obs = p.get("observation").unwrap_or(p);
            let (x, gain) = if case["curve"] == "response" {
                (
                    &obs["probe"]["frequency_hz"],
                    &p["fundamental"][ch]["fundamental_gain_db"],
                )
            } else {
                (
                    &obs["probe"]["level_dbfs_peak"],
                    &obs["channels"][ch]["gain_db"],
                )
            };
            let index = (i + 1).to_string();
            let node = panel
                .descendants()
                .find(|n| n.attribute("data-point-index") == Some(&index));
            if gain.is_null() {
                assert!(node.is_none());
                continue;
            }
            let node = node.unwrap();
            for (attr, expected) in [("data-x", x), ("data-gain-db", gain)] {
                let from_svg: Value = serde_json::from_str(node.attribute(attr).unwrap()).unwrap();
                assert_eq!(from_svg.as_f64(), expected.as_f64());
            }
        }
    }
}
