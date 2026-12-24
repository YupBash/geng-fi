//! What the media server refuses today, and whether the other resolvers make
//! up for it (see `docs/research/FINDINGS.md`, "Addresses refused halfway").
//! `cargo test -p gengfi-daemon --test live_refused -- --ignored --nocapture`

use gengfi_model::paths::AppPaths;
use gengfi_model::service::StreamResolver;
use gengfi_model::{AudioCodec, ErrorKind, StreamPreferences, VideoId};
use gengfi_ytm::{FileSecretStore, YtDlpMode, YtMusic, YtmConfig};
use std::time::Duration;

// See `live_offline.rs`.
#[cfg(all(windows, target_env = "gnu"))]
#[link(name = "kernel32")]
#[link(name = "ole32")]
#[link(name = "user32")]
#[link(name = "advapi32")]
#[link(name = "shell32")]
#[link(name = "oleaut32")]
unsafe extern "system" {}

/// Downloads `song` whole as the app does: a refusal is told to the resolver,
/// and the next address is asked for. Gives the tries, the last one being good.
fn download(who: usize, codecs: &[AudioCodec], songs: &[&str]) -> Vec<String> {
    let root = std::env::temp_dir().join(format!("gengfi-refused-live-{}-{who}", std::process::id()));
    let paths = AppPaths::portable(root.clone());
    let store = FileSecretStore::new(paths.credentials_file());
    let config = YtmConfig {
        language: "en".into(),
        max_requests_per_second: 1.0,
        use_ytdlp: YtDlpMode::Never,
        ..Default::default()
    };
    let ytm = YtMusic::new(config, &paths, Box::new(store)).expect("backend");
    let resolver = ytm.stream_resolver();
    let loader = gengfi_audio::LoaderContext::new(&gengfi_audio::AudioConfig::default());
    let prefs = StreamPreferences { codecs: codecs.to_vec(), max_bitrate: None };
    let mut failed = Vec::new();
    for song in songs {
        let mut tries = Vec::new();
        // The player asks for two more addresses at most.
        let good = (0..3).any(|_| match resolver.resolve(&VideoId::new(*song), &prefs) {
            Err(e) => {
                tries.push(format!("no address: {e}"));
                false
            }
            Ok(s) => {
                let what = format!("{} {:?} {:?}", s.resolver, s.itag, s.codec);
                match loader.download_to(&s, &root.join("song"), Duration::from_secs(60)) {
                    Ok(bytes) => {
                        tries.push(format!("{what}: whole ({bytes} bytes)"));
                        true
                    }
                    Err(e) => {
                        tries.push(format!("{what}: {e}"));
                        if e.kind == ErrorKind::StreamExpired {
                            resolver.refused(&s);
                        }
                        false
                    }
                }
            }
        });
        println!("[{who}] {song}: {}", tries.join(" -> "));
        if !good {
            failed.push(format!("[{who}] {song}: {}", tries.join(" -> ")));
        }
    }
    let _ = std::fs::remove_dir_all(&root);
    failed
}

#[test]
#[ignore = "network"]
fn live_refused_songs_come_from_another_resolver() {
    // Four newcomers, half of them preferring Opus.
    let runs: Vec<_> = (0..4)
        .map(|who| {
            std::thread::spawn(move || {
                let codecs = if who % 2 == 0 {
                    [AudioCodec::Aac, AudioCodec::Opus]
                } else {
                    [AudioCodec::Opus, AudioCodec::Aac]
                };
                download(who, &codecs, &["4D7u5KF7SP8", "dQw4w9WgXcQ"])
            })
        })
        .collect();
    let failed: Vec<String> = runs.into_iter().flat_map(|r| r.join().expect("a run")).collect();
    assert!(failed.is_empty(), "{failed:#?}");
}
