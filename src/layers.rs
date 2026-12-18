//! The folder rule (Feature-Sliced Design), checked over the source:
//!
//! app → widgets → features → entities → shared
//!
//! Code may use only layers below its own. Within `features` and `widgets`
//! one slice does not use another (what two need goes down a layer). The
//! entities (drawing, session) may use each other; `shared` uses nothing
//! above it.

use std::path::Path;

const LAYERS: [&str; 5] = ["shared", "entities", "features", "widgets", "app"];

fn rank(layer: &str) -> Option<usize> {
    LAYERS.iter().position(|l| *l == layer)
}

fn rs_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            rs_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// Every `crate::layer::slice` a file names, as (layer, slice).
fn uses(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find("crate::") {
        rest = &rest[i + 7..];
        let word = |s: &str| s.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect::<String>();
        let layer = word(rest);
        let after = &rest[layer.len()..];
        let slice = after.strip_prefix("::").map(word).unwrap_or_default();
        out.push((layer, slice));
    }
    out
}

#[test]
fn layers_only_use_what_is_below_them() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rs_files(&src, &mut files);
    let mut wrong = Vec::new();
    for f in &files {
        let rel = f.strip_prefix(&src).unwrap();
        let parts: Vec<String> = rel.iter().map(|p| p.to_string_lossy().trim_end_matches(".rs").to_string()).collect();
        let Some(me) = rank(&parts[0]) else { continue };
        let my_slice = parts.get(1).cloned().unwrap_or_default();
        let text = std::fs::read_to_string(f).unwrap();
        for (layer, slice) in uses(&text) {
            let Some(them) = rank(&layer) else { continue };
            let sliced = matches!(LAYERS[me], "features" | "widgets");
            if them > me || (them == me && sliced && slice != my_slice) {
                wrong.push(format!("{}: crate::{layer}::{slice}", rel.display()));
            }
        }
    }
    assert!(wrong.is_empty(), "레이어 규칙 위반 (아래 레이어만 쓸 수 있음):\n{}", wrong.join("\n"));
}

#[test]
fn the_check_sees_a_wrong_use() {
    assert_eq!(uses("use crate::features::hanja::lib;"), vec![("features".to_string(), "hanja".to_string())]);
    assert_eq!(uses("x crate::app::App"), vec![("app".to_string(), "App".to_string())]);
}
