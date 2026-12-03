use std::env;
use std::fs;
use std::path::{Path, PathBuf};

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let guide_dir = manifest_dir.join("../../../docs/guide");
    println!("cargo:rerun-if-changed={}", guide_dir.display());

    let mut entries: Vec<(String, PathBuf)> = Vec::new();
    if let Ok(rd) = fs::read_dir(&guide_dir) {
        for entry in rd.flatten() {
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) == Some("md") {
                if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                    println!("cargo:rerun-if-changed={}", path.display());
                    entries.push((stem.to_string(), path));
                }
            }
        }
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let dest = out_dir.join("guide_pages.rs");

    let mut code = String::from("pub static GUIDE_PAGES: &[(&str, &str)] = &[\n");
    for (slug, path) in &entries {
        let abs = fs::canonicalize(path).unwrap_or_else(|_| path.clone());
        let escaped_path = escape_path(&abs);
        code.push_str(&format!(
            "    ({slug:?}, include_str!({escaped_path:?})),\n"
        ));
    }
    code.push_str("];\n");

    fs::write(&dest, code).expect("write guide_pages.rs");
}

fn escape_path(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}
