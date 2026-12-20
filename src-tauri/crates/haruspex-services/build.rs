//! Compiles in the skills Haruspex ships.

fn main() {
    shipped_skills();
}

/// Compile in the skills under `src-tauri/resources/skills/`, which `skills::shipped`
/// copies into the user's skills folder. Embedded rather than bundled as
/// resources, so dev and every installer find them the same way.
///
/// Writes `$OUT_DIR/shipped_skills.rs`: `SHIPPED`, each file's path relative
/// to `resources/skills/` and its bytes, sorted by path.
fn shipped_skills() {
    use std::path::{Path, PathBuf};
    let root = Path::new("../../resources/skills");
    println!("cargo:rerun-if-changed={}", root.display());
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out);
            } else {
                out.push(path);
            }
        }
    }
    let mut files = Vec::new();
    walk(root, &mut files);
    files.sort();
    // Name each file through `env!("CARGO_MANIFEST_DIR")`, never an absolute
    // path. Checkouts that share one target folder get the same `OUT_DIR`, and
    // this script reruns only when the skills change, so a path written by one
    // checkout would send the others to files that may no longer exist.
    let mut code = String::from("pub const SHIPPED: &[(&str, &[u8])] = &[\n");
    for file in &files {
        let rel = file
            .strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let include = format!("/../../resources/skills/{rel}");
        code.push_str(&format!(
            "    ({rel:?}, include_bytes!(concat!(env!(\"CARGO_MANIFEST_DIR\"), {include:?}))),\n"
        ));
    }
    code.push_str("];\n");
    let out = Path::new(&std::env::var("OUT_DIR").unwrap()).join("shipped_skills.rs");
    std::fs::write(out, code).unwrap();
}
