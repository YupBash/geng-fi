//! A companion the user imports: a Shimeji (the shime1.png, shime2.png…
//! images of a desktop mascot, found online) or any single image. Geng-fi
//! ships no such character: people bring their own.

use egui::{Color32, Context, Id, Painter, Pos2, Rect, TextureHandle, TextureOptions, pos2};
use std::path::{Path, PathBuf};

/// Height on the seek bar, in points.
const HEIGHT: f32 = 34.0;
/// Biggest image side accepted, in pixels.
const MAX_SIDE: u32 = 1024;

/// Longest name kept for a companion.
const MAX_NAME: usize = 40;

/// Where the imported companions are kept: one folder each.
pub fn dir() -> Option<PathBuf> {
    crate::prefs::GuiPrefs::default_path().and_then(|p| p.parent().map(|d| d.join("companion")))
}

/// An imported companion: its folder (`slot`) and the name shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Companion {
    pub slot: String,
    pub name: String,
}

/// The imported companions, oldest first (read again after each change).
pub fn list() -> Vec<Companion> {
    let Some(root) = dir() else { return Vec::new() };
    let mut cached = LIST.lock();
    if let Some(list) = cached.as_ref() {
        return list.clone();
    }
    let list = list_in(&root);
    *cached = Some(list.clone());
    list
}

static LIST: parking_lot::Mutex<Option<Vec<Companion>>> = parking_lot::Mutex::new(None);

fn changed() {
    *LIST.lock() = None;
}

fn list_in(root: &Path) -> Vec<Companion> {
    migrate(root);
    let Ok(entries) = std::fs::read_dir(root) else { return Vec::new() };
    let mut slots: Vec<String> = entries
        .flatten()
        .filter(|e| e.path().join("frame0.png").is_file())
        .filter_map(|e| e.file_name().to_str().map(str::to_owned))
        .collect();
    // Slots are numbers: in import order.
    slots.sort_by_key(|s| (s.len(), s.clone()));
    slots
        .into_iter()
        .map(|slot| {
            let name = std::fs::read_to_string(root.join(&slot).join("name.txt"))
                .ok()
                .map(|n| n.trim().to_owned())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| crate::i18n::tr("Imported").to_owned());
            Companion { slot, name }
        })
        .collect()
}

/// Before several companions: the one companion's frames sat in the folder
/// itself. They move to a folder of their own.
fn migrate(root: &Path) {
    if !root.join("frame0.png").is_file() {
        return;
    }
    let to = root.join("1");
    if std::fs::create_dir_all(&to).is_err() {
        return;
    }
    for i in 0..3 {
        let name = format!("frame{i}.png");
        let _ = std::fs::rename(root.join(&name), to.join(&name));
    }
}

/// The companion to draw: `slot` if it still exists, else the first one.
pub fn resolve(slot: Option<&str>) -> Option<String> {
    let all = list();
    slot.and_then(|s| all.iter().find(|c| c.slot == s)).or_else(|| all.first()).map(|c| c.slot.clone())
}

/// Imports `picked` as a new companion. A Shimeji frame (shimeN.png) brings
/// its standing and walking frames from the same folder (shime1, shime2,
/// shime3); any other image walks as it is. Returns the new companion.
pub fn import(picked: &Path) -> Result<Companion, String> {
    let root = dir().ok_or_else(|| crate::i18n::tr("No settings folder to keep the image in.").to_owned())?;
    let result = import_new(picked, &root);
    changed();
    result
}

fn import_new(picked: &Path, root: &Path) -> Result<Companion, String> {
    migrate(root);
    let next = list_in(root).iter().filter_map(|c| c.slot.parse::<u64>().ok()).max().unwrap_or(0) + 1;
    let slot = next.to_string();
    let folder = root.join(&slot);
    import_into(picked, &folder)?;
    let name = default_name(picked);
    let _ = std::fs::write(folder.join("name.txt"), &name);
    Ok(Companion { slot, name })
}

/// A name from what was picked: the character's folder, or the image's name.
fn default_name(picked: &Path) -> String {
    let generic = |s: &str| {
        let s = s.to_ascii_lowercase();
        s.is_empty() || s == "img" || s == "image" || s == "images" || s.starts_with("shime")
    };
    let mut candidates: Vec<String> = Vec::new();
    if picked.is_dir() {
        candidates.extend(picked.file_name().and_then(|n| n.to_str()).map(str::to_owned));
    } else {
        candidates.extend(picked.file_stem().and_then(|n| n.to_str()).map(str::to_owned));
    }
    let mut up = picked.parent();
    for _ in 0..2 {
        if let Some(d) = up {
            candidates.extend(d.file_name().and_then(|n| n.to_str()).map(str::to_owned));
            up = d.parent();
        }
    }
    candidates
        .into_iter()
        .find(|c| !generic(c))
        .map(|c| clean_name(&c))
        .filter(|c| !c.is_empty())
        .unwrap_or_else(|| "Shimeji".to_owned())
}

fn clean_name(name: &str) -> String {
    name.trim().chars().filter(|c| !c.is_control()).take(MAX_NAME).collect()
}

/// Renames companion `slot` (an empty name is ignored).
pub fn rename(slot: &str, name: &str) -> Result<(), String> {
    let name = clean_name(name);
    if name.is_empty() {
        return Ok(());
    }
    let folder = slot_dir(slot).ok_or_else(|| crate::i18n::tr("This companion is gone.").to_owned())?;
    let result = std::fs::write(folder.join("name.txt"), name).map_err(|e| e.to_string());
    changed();
    result
}

/// Deletes companion `slot` and its images.
pub fn remove(slot: &str) -> Result<(), String> {
    let folder = slot_dir(slot).ok_or_else(|| crate::i18n::tr("This companion is gone.").to_owned())?;
    let result = std::fs::remove_dir_all(folder).map_err(|e| e.to_string());
    changed();
    result
}

/// The folder of `slot`, if it is one of ours (a plain number).
fn slot_dir(slot: &str) -> Option<PathBuf> {
    if slot.is_empty() || !slot.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let folder = dir()?.join(slot);
    folder.join("frame0.png").is_file().then_some(folder)
}

/// Reads the frames of `picked` into `dir` (replacing what was there).
fn import_into(picked: &Path, dir: &Path) -> Result<usize, String> {
    use crate::i18n::tr;
    // A dropped folder: its shime1.png, or the one in its img folder.
    let found;
    let picked = if picked.is_dir() {
        found = find_shime(picked).ok_or_else(|| tr("No shime1.png in this folder.").to_owned())?;
        found.as_path()
    } else {
        picked
    };
    let name = picked.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_ascii_lowercase();
    let folder = picked.parent().unwrap_or(Path::new("."));
    let shime = |n: u32| folder.join(format!("shime{n}.png"));
    let sources: Vec<PathBuf> = if name.starts_with("shime") && shime(1).is_file() {
        (1..=3).map(shime).filter(|p| p.is_file()).collect()
    } else {
        vec![picked.to_path_buf()]
    };
    let mut frames = Vec::new();
    for source in &sources {
        let image = image::open(source).map_err(|_| tr("Pick a PNG or WebP image.").to_owned())?;
        if image.width().max(image.height()) > MAX_SIDE {
            return Err(tr("This image is too big (1024 pixels at most).").to_owned());
        }
        frames.push(image.to_rgba8());
    }
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    for (i, frame) in frames.iter().enumerate() {
        frame.save(dir.join(format!("frame{i}.png"))).map_err(|e| e.to_string())?;
    }
    Ok(frames.len())
}

/// shime1.png in `dir` or up to two folders down (img/, a character folder…).
fn find_shime(dir: &Path) -> Option<PathBuf> {
    let direct = dir.join("shime1.png");
    if direct.is_file() {
        return Some(direct);
    }
    let mut subdirs: Vec<PathBuf> =
        std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    subdirs.sort();
    subdirs.iter().find_map(|d| {
        let one = d.join("shime1.png");
        if one.is_file() {
            return Some(one);
        }
        let mut deeper: Vec<PathBuf> =
            std::fs::read_dir(d).ok()?.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        deeper.sort();
        deeper.into_iter().map(|x| x.join("shime1.png")).find(|p| p.is_file())
    })
}

#[derive(Clone)]
struct Loaded {
    stamp: Option<std::time::SystemTime>,
    frames: Vec<TextureHandle>,
}

/// The frames of `slot` as textures, reloaded after a new import.
fn frames(ctx: &Context, slot: &str) -> Vec<TextureHandle> {
    let Some(dir) = slot_dir(slot) else { return Vec::new() };
    let stamp = std::fs::metadata(dir.join("frame0.png")).and_then(|m| m.modified()).ok();
    let id = Id::unique("custom-buddy-frames").with(slot);
    if let Some(loaded) = ctx.data(|d| d.get_temp::<Loaded>(id))
        && loaded.stamp == stamp
    {
        return loaded.frames;
    }
    let frames: Vec<TextureHandle> = (0..3)
        .map_while(|i| image::open(dir.join(format!("frame{i}.png"))).ok())
        .enumerate()
        .map(|(i, img)| {
            let img = img.to_rgba8();
            let size = [img.width() as usize, img.height() as usize];
            let color = egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw());
            ctx.load_texture(format!("custom-buddy-{slot}-{i}"), color, TextureOptions::LINEAR)
        })
        .collect();
    ctx.data_mut(|d| d.insert_temp(id, Loaded { stamp, frames: frames.clone() }));
    frames
}

/// Paints companion `slot` standing on `foot`, walking while the music
/// plays (stand, step, stand, other step).
pub fn paint(painter: &Painter, slot: &str, foot: Pos2, walking: bool, time: f64) {
    let frames = frames(painter.ctx(), slot);
    let Some(first) = frames.first() else { return };
    let frame = if walking && frames.len() >= 3 { &frames[[0, 1, 0, 2][(time * 6.0) as usize % 4]] } else { first };
    // A single image hops instead of stepping.
    let hop = if walking && frames.len() < 3 { -((time * 8.0).sin().abs() as f32) * 3.0 } else { 0.0 };
    let size = frame.size_vec2();
    let width = HEIGHT * size.x / size.y.max(1.0);
    let rect =
        Rect::from_min_max(pos2(foot.x - width / 2.0, foot.y - HEIGHT + hop), pos2(foot.x + width / 2.0, foot.y + hop));
    // Shimeji face left and the song moves right: mirrored.
    let uv = Rect::from_min_max(pos2(1.0, 0.0), pos2(0.0, 1.0));
    painter.image(frame.id(), rect, uv, Color32::WHITE);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(path: &Path, shade: u8) {
        image::RgbaImage::from_pixel(32, 32, image::Rgba([shade, 0, 0, 255])).save(path).unwrap();
    }

    #[test]
    fn imports_a_shimeji_folder_and_a_single_image() {
        let root = std::env::temp_dir().join(format!("gengfi-shimeji-{}", std::process::id()));
        let img = root.join("Mascot").join("img");
        std::fs::create_dir_all(&img).unwrap();
        for n in 1..=5 {
            frame(&img.join(format!("shime{n}.png")), n as u8);
        }
        let out = root.join("out");
        // The whole download folder: finds img/shime1.png, keeps 3 frames.
        assert_eq!(import_into(&root.join("Mascot"), &out), Ok(3));
        assert!(out.join("frame2.png").is_file());
        // Any image alone.
        let single = root.join("me.png");
        frame(&single, 9);
        assert_eq!(import_into(&single, &out), Ok(1));
        assert!(!out.join("frame1.png").exists());
        // A folder without a Shimeji.
        assert!(import_into(&out.join("nothing"), &out).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn keeps_several_companions_and_moves_the_old_one() {
        let root = std::env::temp_dir().join(format!("gengfi-companions-{}", std::process::id()));
        let store = root.join("companion");
        std::fs::create_dir_all(&store).unwrap();
        // The one companion of an older version, straight in the folder.
        frame(&store.join("frame0.png"), 1);
        let img = root.join("Downloads").join("Neko").join("img");
        std::fs::create_dir_all(&img).unwrap();
        for n in 1..=3 {
            frame(&img.join(format!("shime{n}.png")), n as u8);
        }
        let single = root.join("my cat.png");
        frame(&single, 9);
        let neko = import_new(&root.join("Downloads").join("Neko"), &store).unwrap();
        assert_eq!(neko, Companion { slot: "2".into(), name: "Neko".into() }, "named after its folder");
        let cat = import_new(&single, &store).unwrap();
        assert_eq!((cat.slot.as_str(), cat.name.as_str()), ("3", "my cat"));
        let all = list_in(&store);
        assert_eq!(all.iter().map(|c| c.slot.as_str()).collect::<Vec<_>>(), ["1", "2", "3"]);
        assert!(store.join("1").join("frame0.png").is_file() && !store.join("frame0.png").exists());
        // From the shime1.png itself: its character folder gives the name.
        assert_eq!(default_name(&img.join("shime1.png")), "Neko");
        let _ = std::fs::remove_dir_all(&root);
    }
}
