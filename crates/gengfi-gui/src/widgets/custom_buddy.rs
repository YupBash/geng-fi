//! A companion the user imports: a Shimeji (the shime1.png, shime2.png…
//! images of a desktop mascot, found online) or any single image. Geng-fi
//! ships no such character: people bring their own.

use egui::{Color32, Context, Id, Painter, Pos2, Rect, TextureHandle, TextureOptions, pos2};
use std::path::{Path, PathBuf};

/// Height on the seek bar, in points.
const HEIGHT: f32 = 34.0;
/// Biggest image side accepted, in pixels.
const MAX_SIDE: u32 = 1024;

/// Where the imported frames are kept.
pub fn dir() -> Option<PathBuf> {
    crate::prefs::GuiPrefs::default_path().and_then(|p| p.parent().map(|d| d.join("companion")))
}

/// True once a companion was imported.
pub fn exists() -> bool {
    dir().is_some_and(|d| d.join("frame0.png").is_file())
}

/// Imports `picked`. A Shimeji frame (shimeN.png) brings its standing and
/// walking frames from the same folder (shime1, shime2, shime3); any other
/// image walks as it is. Returns the number of frames.
pub fn import(picked: &Path) -> Result<usize, String> {
    let dir = dir().ok_or_else(|| crate::i18n::tr("No settings folder to keep the image in.").to_owned())?;
    import_into(picked, &dir)
}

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

/// The frames as textures, reloaded after a new import.
fn frames(ctx: &Context) -> Vec<TextureHandle> {
    let Some(dir) = dir() else { return Vec::new() };
    let stamp = std::fs::metadata(dir.join("frame0.png")).and_then(|m| m.modified()).ok();
    let id = Id::unique("custom-buddy-frames");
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
            ctx.load_texture(format!("custom-buddy-{i}"), color, TextureOptions::LINEAR)
        })
        .collect();
    ctx.data_mut(|d| d.insert_temp(id, Loaded { stamp, frames: frames.clone() }));
    frames
}

/// Paints the imported companion standing on `foot`, walking while the music
/// plays (stand, step, stand, other step).
pub fn paint(painter: &Painter, foot: Pos2, walking: bool, time: f64) {
    let frames = frames(painter.ctx());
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
}
