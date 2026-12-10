//! Test-only guard for the link workaround in `build.rs`: parses this
//! executable's import table and fails if some import thunks sit after a
//! descriptor's null terminator (they would never be bound by the loader).

/// Names of "orphan" imports in a PE32+ image (empty when the table is sound).
pub fn orphan_imports(image: &[u8]) -> Result<Vec<String>, String> {
    let u16_at = |o: usize| image.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]])).ok_or("truncated");
    let u32_at =
        |o: usize| image.get(o..o + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).ok_or("truncated");
    let u64_at = |o: usize| {
        image.get(o..o + 8).and_then(|b| <[u8; 8]>::try_from(b).ok()).map(u64::from_le_bytes).ok_or("truncated")
    };
    let pe = u32_at(0x3c)? as usize;
    let sections = u16_at(pe + 6)? as usize;
    let opt_size = u16_at(pe + 20)? as usize;
    let opt = pe + 24;
    if u16_at(opt)? != 0x20b {
        return Err("not a PE32+ image".into());
    }
    let import_rva = u32_at(opt + 112 + 8)?;
    let mut table = Vec::new();
    for i in 0..sections {
        let s = opt + opt_size + 40 * i;
        table.push((u32_at(s + 12)?, u32_at(s + 8)?.max(1), u32_at(s + 20)?));
    }
    let off = |rva: u32| -> Result<usize, String> {
        table
            .iter()
            .find(|(va, size, _)| rva >= *va && rva < va + size)
            .map(|(va, _, raw)| (rva - va + raw) as usize)
            .ok_or_else(|| format!("rva {rva:#x} outside sections"))
    };
    let name_at = |o: usize| -> String {
        let end = image[o.min(image.len())..].iter().position(|&c| c == 0).map_or(image.len(), |p| o + p);
        String::from_utf8_lossy(&image[o.min(end)..end]).into_owned()
    };
    let mut ilts = Vec::new();
    let mut d = off(import_rva)?;
    loop {
        let (ilt, name) = (u32_at(d)?, u32_at(d + 12)?);
        if ilt == 0 && name == 0 {
            break;
        }
        ilts.push(ilt);
        d += 20;
    }
    let mut sorted = ilts.clone();
    sorted.sort_unstable();
    let mut orphans = Vec::new();
    for ilt in ilts {
        let mut o = off(ilt)?;
        while u64_at(o)? != 0 {
            o += 8;
        }
        let Some(next) = sorted.iter().copied().find(|&s| s > ilt) else { continue };
        let end = off(next)?;
        let mut p = o + 8;
        while p < end {
            let v = u64_at(p)?;
            if v != 0 && v >> 63 == 0 {
                orphans.push(name_at(off(v as u32)? + 2));
            }
            p += 8;
        }
    }
    Ok(orphans)
}

#[cfg(test)]
mod tests {
    /// This test binary itself: a Windows executable only on Windows.
    #[test]
    #[cfg(windows)]
    fn no_orphan_imports() {
        let exe = std::env::current_exe().expect("current exe");
        let image = std::fs::read(exe).expect("read own executable");
        let orphans = super::orphan_imports(&image).expect("parse import table");
        assert!(
            orphans.is_empty(),
            "imports never bound by the loader (add them to KERNEL32 in build.rs): {orphans:?}"
        );
    }

    /// Checks another build, e.g. a release exe:
    /// `GENGFI_PECHECK_EXE=target/release/geng-fi.exe cargo test -p gengfi-daemon other_exe -- --ignored`
    #[test]
    #[ignore]
    fn other_exe_has_no_orphan_imports() {
        let path = std::env::var("GENGFI_PECHECK_EXE").expect("GENGFI_PECHECK_EXE");
        let image = std::fs::read(&path).expect("read exe");
        let orphans = super::orphan_imports(&image).expect("parse import table");
        assert!(orphans.is_empty(), "{path}: imports never bound by the loader: {orphans:?}");
    }

    #[test]
    fn rejects_garbage() {
        assert!(super::orphan_imports(&[0u8; 16]).is_err());
    }
}
