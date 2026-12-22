//! Live check of the Opus path (network, ignored by default):
//! `cargo test -p gengfi-daemon --test live_opus -- --ignored --nocapture`.
//!
//! Resolves a public song with Opus preferred (WebM, itag 251), downloads the
//! stream anonymously and decodes all of it with the engine's decoder
//! (symphonia mkv + the pure-Rust Opus decoder). Lives in the daemon crate,
//! whose build script carries the Windows link workaround for this graph.

use gengfi_model::paths::AppPaths;
use gengfi_model::service::{Catalog, StreamResolver};
use gengfi_model::{AudioCodec, MediaItem, SearchFilter, StreamPreferences};
use gengfi_ytm::{FileSecretStore, YtDlpMode, YtMusic, YtmConfig};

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
fn live_opus_stream_decodes() {
    let paths = AppPaths::portable(std::env::temp_dir().join("gengfi-opus-live"));
    let store = FileSecretStore::new(paths.credentials_file());
    let config = YtmConfig {
        language: "en".into(),
        max_requests_per_second: 1.0,
        use_ytdlp: YtDlpMode::Never,
        ..Default::default()
    };
    let ytm = YtMusic::new(config, &paths, Box::new(store)).expect("backend");
    let results = ytm.search("daft punk", SearchFilter::Songs, None).expect("search");
    let t = results
        .sections
        .iter()
        .flat_map(|s| s.items.iter())
        .find_map(|i| match i {
            MediaItem::Track(t) => Some(t.clone()),
            _ => None,
        })
        .expect("a song");
    let prefs = StreamPreferences { codecs: vec![AudioCodec::Opus, AudioCodec::Aac], max_bitrate: None };
    let s = ytm.stream_resolver().resolve(&t.video_id, &prefs).expect("resolve");
    println!(
        "{} via {}: itag {:?} {:?} {} bytes={:?}",
        t.video_id, s.resolver, s.itag, s.codec, s.mime_type, s.content_length
    );
    assert_eq!(s.codec, AudioCodec::Opus, "an Opus format is offered");
    let total = s.content_length.expect("content length");
    assert!(total < 32 * 1024 * 1024, "unexpectedly large stream: {total}");
    let mut data = Vec::with_capacity(total as usize);
    while (data.len() as u64) < total {
        let start = data.len() as u64;
        let end = (start + 1024 * 1024).min(total) - 1;
        let mut headers = s.headers.clone();
        headers.push(("Range".to_owned(), format!("bytes={start}-{end}")));
        let resp = ytm.transport().get(&s.url, &headers, 2 * 1024 * 1024).expect("range GET");
        assert_eq!(resp.status, 206, "range {start}-{end}");
        assert!(!resp.body.is_empty());
        data.extend_from_slice(&resp.body);
    }
    // Seeking (the player seeks on resume, on user seeks and after skipping intros).
    let mut seeker = gengfi_audio::decode::Decoder::open(Box::new(std::io::Cursor::new(data.clone())), Some("webm"))
        .expect("open webm");
    let landed = seeker.seek(60_000).expect("seek");
    let chunk = seeker.next_chunk().expect("decode after seek").expect("audio after seek");
    assert!(!chunk.samples.is_empty());
    println!("seek 60000 ms -> {landed} ms, position {} ms", seeker.position_ms());
    assert!((59_000..=61_000).contains(&landed), "seek landed at {landed}");
    let cursor = std::io::Cursor::new(data);
    let mut decoder = gengfi_audio::decode::Decoder::open(Box::new(cursor), Some("webm")).expect("open webm");
    println!(
        "codec {} rate {} ch {} duration {:?}",
        decoder.codec(),
        decoder.sample_rate(),
        decoder.channels(),
        decoder.duration_ms()
    );
    assert_eq!(decoder.codec(), "opus");
    let (mut frames, mut peak, mut rate) = (0u64, 0f32, 0u32);
    let started = std::time::Instant::now();
    while let Some(chunk) = decoder.next_chunk().expect("decode") {
        rate = chunk.rate;
        frames += (chunk.samples.len() / chunk.channels.max(1)) as u64;
        peak = chunk.samples.iter().fold(peak, |m, v| m.max(v.abs()));
    }
    let secs = frames as f64 / f64::from(rate.max(1));
    println!(
        "decoded {secs:.1} s at {rate} Hz in {:?}, peak {peak:.3}, decode errors {}",
        started.elapsed(),
        decoder.errors()
    );
    assert_eq!(rate, 48_000);
    assert!(peak > 0.05 && peak <= 1.5, "audible, sane samples: {peak}");
    if let Some(d) = t.duration_ms {
        assert!((secs * 1000.0 - d as f64).abs() < 3_000.0, "decoded {secs} s, track is {d} ms");
    }
    assert_eq!(decoder.errors(), 0);
}
