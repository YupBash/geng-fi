//! Offscreen rendering of the overlay card (memory DC + DIB, no window). The
//! rendered images are written as PNG to the cargo target tmp dir for review.

// Link workaround (see build.rs): make the MinGW import libraries native
// libraries of this test crate itself, so the linker searches them before any
// dependency rlib that embeds a raw-dylib import library for the same DLLs
// (otherwise the binary crashes with STATUS_ACCESS_VIOLATION before main).
#[cfg(all(windows, target_env = "gnu"))]
#[link(name = "kernel32")]
#[link(name = "ole32")]
#[link(name = "oleaut32")]
unsafe extern "system" {}

use gengfi_win::overlay::{Artwork, OverlayModel, render_overlay};
use std::sync::Arc;

fn save_png(name: &str, rgba: &[u8], w: u32, h: u32) {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"));
    let path = dir.join(name);
    let img = image::RgbaImage::from_raw(w, h, rgba.to_vec()).expect("buffer size");
    img.save(&path).expect("save png");
    eprintln!("overlay preview: {}", path.display());
}

fn alpha(rgba: &[u8], w: u32, x: u32, y: u32) -> u8 {
    rgba[((y * w + x) * 4 + 3) as usize]
}

fn gradient_artwork() -> Arc<Artwork> {
    let (w, h) = (64u32, 64u32);
    let mut px = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            px.extend_from_slice(&[(x * 4) as u8, (y * 4) as u8, 200, 255]);
        }
    }
    Arc::new(Artwork::from_rgba(w, h, px).unwrap())
}

fn playing_model() -> OverlayModel {
    OverlayModel {
        title: "One More Time".into(),
        artists: "Daft Punk".into(),
        position_ms: 83_000,
        duration_ms: Some(320_000),
        playing: true,
        liked: true,
        artwork: Some(gradient_artwork()),
        track_key: "FGBhQbmPwH8".into(),
        ..Default::default()
    }
}

#[test]
fn renders_card_with_transparent_corners() {
    let (w, h) = (360u32, 100u32);
    let rgba = render_overlay(&playing_model(), w, h, 1.0);
    assert_eq!(rgba.len(), (w * h * 4) as usize);
    save_png("overlay-playing-1x.png", &rgba, w, h);

    // Rounded corners stay fully transparent (layered window shows the game).
    for (x, y) in [(0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1)] {
        assert_eq!(alpha(&rgba, w, x, y), 0, "corner ({x},{y})");
    }
    // The card body is mostly opaque dark.
    let mid = alpha(&rgba, w, 200, 52);
    assert!(mid >= 200, "card alpha {mid}");
    // Artwork pixels are drawn opaque with the gradient's blue channel.
    let i = ((50 * w + 50) * 4) as usize;
    assert_eq!(rgba[i + 3], 255);
    assert!(rgba[i + 2] > 150, "artwork blue {}", rgba[i + 2]);
    // Non-trivial content: many distinct colors.
    let distinct: std::collections::HashSet<&[u8]> = rgba.chunks(4).collect();
    assert!(distinct.len() > 100, "only {} colors", distinct.len());
}

#[cfg(windows)]
#[test]
fn title_text_is_rasterised() {
    let (w, h) = (360u32, 100u32);
    let with_text = render_overlay(&playing_model(), w, h, 1.0);
    let no_text = render_overlay(&OverlayModel { title: " ".into(), ..playing_model() }, w, h, 1.0);
    // Some pixels in the title band must be brighter than the card.
    let bright = (12..32)
        .flat_map(|y| (100..300).map(move |x| (x, y)))
        .filter(|&(x, y)| {
            let i = ((y * w + x) * 4) as usize;
            with_text[i] > 150 && with_text[i] != no_text[i]
        })
        .count();
    assert!(bright > 50, "only {bright} bright text pixels");
}

#[test]
fn renders_empty_and_interactive_states_at_high_dpi() {
    let (w, h) = (540u32, 150u32);
    let idle = render_overlay(&OverlayModel::default(), w, h, 1.5);
    save_png("overlay-idle-1.5x.png", &idle, w, h);
    assert_eq!(alpha(&idle, w, 0, 0), 0);
    assert!(alpha(&idle, w, w / 2, h / 2) > 150);

    let interactive = OverlayModel { interactive: true, playing: false, liked: false, ..playing_model() };
    let px = render_overlay(&interactive, w, h, 1.5);
    save_png("overlay-interactive-1.5x.png", &px, w, h);
    assert_ne!(px, idle);
}

#[test]
fn degenerate_sizes_do_not_panic() {
    for (w, h) in [(0, 0), (1, 1), (10, 300), (4000, 20)] {
        let px = render_overlay(&playing_model(), w, h, 1.0);
        assert_eq!(px.len(), (w.clamp(1, 4096) * h.clamp(1, 4096) * 4) as usize);
    }
    let _ = render_overlay(&playing_model(), 100, 100, f32::NAN);
}
