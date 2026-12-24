//! Live check of offline downloads (network, ignored by default):
//! `cargo test -p gengfi-daemon --test live_offline -- --ignored --nocapture`.
//!
//! Resolves a public song, downloads it completely the way the `offline`
//! extension does (`LoaderContext::download_to`), then serves it back through
//! the offline index and `OfflineResolver` and decodes it from disk.

use gengfi_core::OfflineResolver;
use gengfi_model::offline::{OfflineFile, OfflineIndex, file_name_for};
use gengfi_model::paths::AppPaths;
use gengfi_model::service::{Catalog, StreamResolver};
use gengfi_model::{ErrorKind, MediaItem, SearchFilter, StreamPreferences};
use gengfi_ytm::{FileSecretStore, YtDlpMode, YtMusic, YtmConfig};
use std::time::Duration;

// The import libraries of `link_imports.rs`, linked right after this
// target's own objects (a build script's `rustc-link-lib` only reaches the
// library target of this package, which comes too late in the link order).
#[cfg(all(windows, target_env = "gnu"))]
#[link(name = "kernel32")]
#[link(name = "ole32")]
#[link(name = "user32")]
#[link(name = "advapi32")]
#[link(name = "shell32")]
#[link(name = "oleaut32")]
unsafe extern "system" {}

#[test]
#[ignore = "network"]
fn live_offline_download_plays_from_disk() {
    let root = std::env::temp_dir().join("gengfi-offline-live");
    let paths = AppPaths::portable(root.clone());
    let store = FileSecretStore::new(paths.credentials_file());
    let config = YtmConfig {
        language: "en".into(),
        max_requests_per_second: 1.0,
        use_ytdlp: YtDlpMode::Never,
        ..Default::default()
    };
    let ytm = YtMusic::new(config, &paths, Box::new(store)).expect("backend");
    let results = ytm.search("stromae papaoutai", SearchFilter::Songs, None).expect("search");
    let t = results
        .sections
        .iter()
        .flat_map(|s| s.items.iter())
        .find_map(|i| match i {
            MediaItem::Track(t) => Some(t.clone()),
            _ => None,
        })
        .expect("a song");
    let network = ytm.stream_resolver();
    let mut s = network.resolve(&t.video_id, &StreamPreferences::default()).expect("resolve");
    let dir = paths.offline_dir();
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut name = file_name_for(&s);
    let started = std::time::Instant::now();
    let loader = gengfi_audio::LoaderContext::new(&gengfi_audio::AudioConfig::default());
    let mut download = loader.download_to(&s, &dir.join(&name), Duration::from_secs(300));
    if download.as_ref().is_err_and(|e| e.kind == ErrorKind::StreamExpired) {
        // As the app does (see `live_refused.rs`).
        println!("{} refused, asking another resolver", s.resolver);
        network.refused(&s);
        s = network.resolve(&t.video_id, &StreamPreferences::default()).expect("resolve again");
        name = file_name_for(&s);
        download = loader.download_to(&s, &dir.join(&name), Duration::from_secs(300));
    }
    let bytes = download.expect("download");
    println!("{} ({name}): {bytes} bytes in {:?}", t.display_line(), started.elapsed());
    assert_eq!(Some(bytes), s.content_length);

    let mut index = OfflineIndex::default();
    index
        .files
        .insert(t.video_id.as_str().to_owned(), OfflineFile { file: name, bytes, stream: s.clone(), downloaded_ms: 0 });
    index.save(&dir).unwrap();
    let offline = OfflineResolver::new(network, dir.clone());
    let local = offline.resolve(&t.video_id, &StreamPreferences::default()).expect("local");
    let path = local.local_path.clone().expect("served from disk");
    let file = std::fs::File::open(&path).unwrap();
    let mut decoder =
        gengfi_audio::decode::Decoder::open(Box::new(file), local.container.extension()).expect("open local file");
    let mut frames = 0u64;
    while let Some(chunk) = decoder.next_chunk().expect("decode") {
        frames += (chunk.samples.len() / chunk.channels.max(1)) as u64;
    }
    let secs = frames as f64 / f64::from(decoder.sample_rate().max(1));
    println!("decoded {secs:.1} s of {} from {}", decoder.codec(), path.display());
    assert!(secs > 60.0, "decoded only {secs:.1} s");
    let _ = std::fs::remove_dir_all(&root);
}
