//! Manual test with a real YouTube itag-140 file:
//! `GENGFI_TEST_M4A=<file.m4a> cargo test -p gengfi-audio --test real_m4a -- --ignored --nocapture`

mod common;

use common::*;
use gengfi_audio::decode::Decoder;
use gengfi_audio::{AudioEngine, StreamLoader};
use gengfi_model::service::{AudioBackend, AudioEvent};
use gengfi_model::{AudioSource, Container, LoadRequest};
use std::time::{Duration, Instant};

#[test]
#[ignore = "needs GENGFI_TEST_M4A pointing at a real itag-140 file"]
fn real_m4a() {
    let Ok(path) = std::env::var("GENGFI_TEST_M4A") else {
        eprintln!("GENGFI_TEST_M4A not set, skipping");
        return;
    };
    let data = std::fs::read(&path).expect("read test file");
    let len = data.len() as u64;
    let server = TestServer::start(data, ServerOptions::default());
    let info = stream_info("realm4a", server.url("x.m4a"), Container::Mp4, Some(len));
    let cfg = null_config(true, None);

    // Full decode through loader + decoder.
    let t0 = Instant::now();
    let loader = StreamLoader::open(&info, &cfg).unwrap();
    let mut dec = Decoder::open(Box::new(loader.reader().unwrap()), Some("m4a")).unwrap();
    let open_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let (rate, channels) = (dec.sample_rate(), dec.channels());
    let mut frames = 0u64;
    let mut peak = 0f32;
    let mut chunks = 0u64;
    while let Some(chunk) = dec.next_chunk().unwrap() {
        frames += (chunk.samples.len() / chunk.channels) as u64;
        chunks += 1;
        peak = chunk.samples.iter().fold(peak, |m, s| m.max(s.abs()));
    }
    let wall = t0.elapsed();
    let secs = frames as f64 / f64::from(rate);
    println!(
        "real_m4a: bytes={len} open={open_ms:.1}ms codec={} rate={rate} channels={channels} chunks={chunks} frames={frames} \
         audio={secs:.3}s duration_ms={:?} errors={} peak={peak:.3} wall={:.0}ms ({:.0}x realtime) requests={}",
        dec.codec(),
        dec.duration_ms(),
        dec.errors(),
        wall.as_secs_f64() * 1000.0,
        secs / wall.as_secs_f64(),
        server.requests.load(std::sync::atomic::Ordering::Relaxed),
    );
    assert_eq!(rate, 44_100);
    assert_eq!(dec.errors(), 0);
    assert!((secs - 201.6).abs() < 0.5, "audio length {secs}");

    // Seek to 60 s on a fresh loader (sparse download: jumps ahead).
    let server2 = TestServer::start(
        std::fs::read(&path).unwrap(),
        ServerOptions { slow: Some(Duration::from_millis(2)), ..Default::default() },
    );
    let info2 = stream_info("realm4a2", server2.url("x.m4a"), Container::Mp4, Some(len));
    let loader2 = StreamLoader::open(&info2, &cfg).unwrap();
    let mut dec2 = Decoder::open(Box::new(loader2.reader().unwrap()), Some("m4a")).unwrap();
    let t1 = Instant::now();
    let reached = dec2.seek(60_000).unwrap();
    let seek_ms = t1.elapsed().as_secs_f64() * 1000.0;
    let mut after = 0u64;
    while after < 5 * 44_100 {
        let Some(chunk) = dec2.next_chunk().unwrap() else { break };
        after += (chunk.samples.len() / chunk.channels) as u64;
    }
    println!(
        "real_m4a seek: reached={reached}ms in {seek_ms:.1}ms, decoded 5 s after it, position={}ms, downloaded={} of {len} bytes",
        dec2.position_ms(),
        loader2.downloaded_bytes()
    );
    assert!((59_900..=60_100).contains(&reached), "seek reached {reached}");
    assert_eq!(dec2.errors(), 0);

    // Through the engine (fast null output).
    let mut engine = AudioEngine::new(cfg).unwrap();
    let rx = engine.events();
    let t2 = Instant::now();
    engine
        .load(LoadRequest {
            key: 1,
            source: AudioSource::Stream(info),
            start_ms: 0,
            autoplay: true,
            gain_db: -3.0,
            auto_gain: false,
        })
        .unwrap();
    let mut loaded_after = None;
    loop {
        match rx.recv_timeout(Duration::from_secs(60)).expect("engine event") {
            AudioEvent::Loaded { duration_ms, .. } => {
                loaded_after = Some(t2.elapsed());
                println!("real_m4a engine: Loaded duration_ms={duration_ms:?} after {:?}", t2.elapsed());
            }
            AudioEvent::EndOfTrack { .. } => break,
            AudioEvent::Error { error, .. } => panic!("engine error {error}"),
            _ => {}
        }
    }
    let d = engine.diagnostics();
    println!(
        "real_m4a engine: EndOfTrack after {:?} (loaded after {loaded_after:?}); diag device={:?} {}Hz/{}ch source={:?} codec={:?} \
         buffer={}/{}ms resampling={} downloaded={}/{:?}",
        t2.elapsed(),
        d.device,
        d.device_sample_rate,
        d.device_channels,
        d.source_sample_rate,
        d.codec,
        d.buffer_ms,
        d.buffer_capacity_ms,
        d.resampling,
        d.stream_downloaded_bytes,
        d.stream_total_bytes
    );
}
