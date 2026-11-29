//! dlltool wrapper for x86_64-pc-windows-gnu + LLVM dlltool.
//!
//! LLVM's dlltool names the import descriptor `__IMPORT_DESCRIPTOR_<stem>` and
//! the thunk terminator `<stem>_NULL_THUNK_DATA`. When two crates (e.g.
//! windows-core and windows-result) both declare raw-dylib imports from the same
//! DLL, GNU ld keeps one descriptor and the second crate's thunks land after the
//! first crate's terminator: they are never bound and calling them crashes with
//! STATUS_ACCESS_VIOLATION at startup.
//!
//! Fix: give every (crate build, DLL) pair a distinct letter-case variant of the
//! DLL name (Windows resolves DLL names case-insensitively), so each import
//! library gets its own descriptor and terminator. Variants are allocated in a
//! registry file next to this executable.
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

const LLVM_DLLTOOL: &str = "C:/Users/morti/.cargo/llvm-dlltool/dlltool.exe";

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let exe_dir = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_default();
    let get = |flag: &str, args: &[String]| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1).cloned());
    if let (Some(dll), Some(lib), Some(def)) = (get("-D", &args), get("-l", &args), get("-d", &args)) {
        let key = crate_key(&lib);
        let index = allocate(&exe_dir, &dll.to_ascii_lowercase(), &key);
        let variant = case_variant(&dll, index);
        if variant != dll {
            if let Ok(text) = fs::read_to_string(&def) {
                let new_def = format!("{def}.variant.def");
                let rewritten: String = text
                    .lines()
                    .map(|l| if l.trim_start().starts_with("LIBRARY") { format!("LIBRARY {variant}") } else { l.to_string() })
                    .collect::<Vec<_>>()
                    .join("\n");
                if fs::write(&new_def, rewritten + "\n").is_ok() {
                    for i in 0..args.len() {
                        if args[i] == "-d" { args[i + 1] = new_def.clone(); }
                        if args[i] == "-D" { args[i + 1] = variant.clone(); }
                    }
                }
            }
        }
    }
    let status = Command::new(LLVM_DLLTOOL).args(&args).status();
    std::process::exit(match status { Ok(s) => s.code().unwrap_or(1), Err(_) => 1 });
}

/// `<crate>/<hash>` from `.../build/<crate>/<hash>/out/rustcXXXX/<lib>`.
fn crate_key(lib: &str) -> String {
    let p = PathBuf::from(lib.replace('\\', "/"));
    let comps: Vec<String> = p.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    match comps.iter().rposition(|c| c == "out") {
        Some(i) if i >= 2 => format!("{}/{}", comps[i - 2], comps[i - 1]),
        _ => lib.to_string(),
    }
}

/// Index of `key` for `dll` in the registry (allocating the smallest free one).
fn allocate(dir: &Path, dll: &str, key: &str) -> usize {
    let reg = dir.join("registry.txt");
    let lock = dir.join("registry.lock");
    let mut locked = false;
    for _ in 0..3000 {
        if fs::OpenOptions::new().write(true).create_new(true).open(&lock).is_ok() { locked = true; break; }
        std::thread::sleep(Duration::from_millis(10));
    }
    let text = fs::read_to_string(&reg).unwrap_or_default();
    let mut used = Vec::new();
    let mut found = None;
    for line in text.lines() {
        let mut it = line.splitn(3, '\t');
        let (Some(d), Some(i), Some(k)) = (it.next(), it.next(), it.next()) else { continue };
        if d != dll { continue; }
        let Ok(i) = i.parse::<usize>() else { continue };
        if k == key { found = Some(i); }
        used.push(i);
    }
    let index = found.unwrap_or_else(|| {
        let i = (0..).find(|i| !used.contains(i)).unwrap_or(0);
        if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(&reg) {
            let _ = writeln!(f, "{dll}\t{i}\t{key}");
        }
        i
    });
    if locked { let _ = fs::remove_file(&lock); }
    index
}

/// Case variant `index` of the DLL stem (bit n of `index` uppercases the n-th letter).
fn case_variant(dll: &str, index: usize) -> String {
    let (stem, ext) = match dll.rfind('.') { Some(i) => (&dll[..i], &dll[i..]), None => (dll, "") };
    let letters = stem.chars().filter(|c| c.is_ascii_alphabetic()).count();
    let max = 1usize.checked_shl(letters as u32).unwrap_or(usize::MAX);
    let index = if max == 0 { 0 } else { index % max };
    let mut n = 0;
    let s: String = stem.chars().map(|c| {
        if c.is_ascii_alphabetic() {
            let up = index & (1 << n) != 0;
            n += 1;
            if up { c.to_ascii_uppercase() } else { c.to_ascii_lowercase() }
        } else { c }
    }).collect();
    format!("{s}{ext}")
}
