//! Bundles the release notes (`release-notes/vX.Y.Z.md` at the repository root)
//! into the crate, so the apps' "What's new" window has them without asking
//! GitHub (whose API refuses unauthenticated callers past 60 calls an hour
//! per address).

use std::path::Path;

fn main() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../release-notes");
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut notes: Vec<(String, String)> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            let name = path.file_name()?.to_str()?;
            let version = name.strip_prefix('v')?.strip_suffix(".md")?.to_owned();
            println!("cargo:rerun-if-changed={}", path.display());
            Some((version, std::fs::read_to_string(&path).ok()?))
        })
        .collect();
    notes.sort();
    let mut out = String::from("&[\n");
    for (version, body) in notes {
        out.push_str(&format!("    ({version:?}, {body:?}),\n"));
    }
    out.push(']');
    let dest = Path::new(&std::env::var("OUT_DIR").unwrap()).join("release_notes.rs");
    std::fs::write(dest, out).unwrap();
}
