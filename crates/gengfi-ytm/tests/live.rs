//! Live checks against YouTube (network). Ignored by default; run explicitly with
//! `cargo test -p gengfi-ytm --test live -- --ignored --test-threads=1 --nocapture`.
//!
//! Budget: about 5 requests in total (the session state is shared between the two
//! tests through a common data directory, requests are spaced by the rate limiter).

use gengfi_model::paths::AppPaths;
use gengfi_model::service::{Catalog, StreamResolver};
use gengfi_model::{MediaItem, SearchFilter, StreamPreferences, Track};
use gengfi_ytm::{FileSecretStore, YtDlpMode, YtMusic, YtmConfig};
use std::sync::Arc;
use std::time::Duration;

fn backend() -> Arc<YtMusic> {
    // Keep the global spacing between live requests >= 1 s, also across tests.
    std::thread::sleep(Duration::from_secs(1));
    let root = std::env::temp_dir().join("gengfi-ytm-live");
    let paths = AppPaths::portable(root);
    let store = FileSecretStore::new(paths.credentials_file());
    let config = YtmConfig {
        language: "en".into(),
        max_requests_per_second: 1.0,
        use_ytdlp: YtDlpMode::Never,
        ..Default::default()
    };
    YtMusic::new(config, &paths, Box::new(store)).expect("backend")
}

fn first_song(ytm: &YtMusic) -> Track {
    let results = ytm.search("daft punk", SearchFilter::Songs, None).expect("search");
    results
        .sections
        .iter()
        .flat_map(|s| s.items.iter())
        .find_map(|i| match i {
            MediaItem::Track(t) => Some(t.clone()),
            _ => None,
        })
        .expect("at least one song")
}

#[test]
#[ignore = "network"]
fn live_search() {
    let ytm = backend();
    let t = first_song(&ytm);
    println!("first song: {} [{}] {:?}", t.display_line(), t.video_id, t.duration_ms);
    assert!(t.video_id.looks_valid());
    assert!(!t.title.is_empty());
    println!("stats: {:?}", ytm.network_stats());
}

#[test]
#[ignore = "network"]
fn live_resolve_and_range() {
    let ytm = backend();
    let t = first_song(&ytm);
    let resolver = ytm.stream_resolver();
    let s = resolver.resolve(&t.video_id, &StreamPreferences::default()).expect("resolve");
    println!(
        "resolved {} via {}: itag {:?} {:?} {} bytes={:?} dur={:?} sr={:?} loud={:?} expires={:?}",
        t.video_id,
        s.resolver,
        s.itag,
        s.codec,
        s.mime_type,
        s.content_length,
        s.duration_ms,
        s.sample_rate,
        s.loudness_db,
        s.expires_at
    );
    assert_eq!(s.itag, Some(140));
    let mut headers = s.headers.clone();
    headers.push(("Range".to_owned(), "bytes=0-65535".to_owned()));
    let resp = ytm.transport().get(&s.url, &headers, 128 * 1024).expect("range GET");
    println!(
        "range GET: HTTP {} {} bytes, head {:02x?}",
        resp.status,
        resp.body.len(),
        &resp.body[..resp.body.len().min(12)]
    );
    assert_eq!(resp.status, 206);
    assert_eq!(resp.body.len(), 65_536);
    assert_eq!(&resp.body[4..8], b"ftyp");
    println!("stats: {:?}", ytm.network_stats());
}

/// A burned visitor is replaced at once, and the new one plays.
#[test]
#[ignore = "network"]
fn live_burned_visitor_is_replaced() {
    let ytm = backend();
    let (old, _) = ytm.transport().visitor_data().expect("visitor");
    ytm.transport().burn_visitor_data(&old);
    // Refused from a Windows PC on 2026-12-25, not from a Mac.
    let song = gengfi_model::VideoId::new("tfvG0TIE5js");
    let s = ytm.stream_resolver().resolve(&song, &StreamPreferences::default()).expect("resolve");
    let (now, new) = ytm.transport().visitor_data().expect("visitor");
    println!("{} via {}, visitor of {} characters", song, s.resolver, now.len());
    assert!(now != old && !new);
}
