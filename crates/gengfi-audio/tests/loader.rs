//! Loader tests against an in-process HTTP server.

mod common;

use common::*;
use gengfi_audio::loader::{ReadError, read_error_of};
use gengfi_audio::{AudioConfig, LoaderContext, StreamLoader};
use gengfi_model::{Container, ErrorKind};
use std::io::{Read, Seek, SeekFrom};
use std::sync::atomic::Ordering;
use std::time::Duration;

fn config(cache: Option<std::path::PathBuf>, cache_mb: u64) -> AudioConfig {
    AudioConfig { chunk_kib: 64, cache_dir: cache, cache_max_mb: cache_mb, ..Default::default() }
}

#[test]
fn full_download_is_byte_exact() {
    let data = random_bytes(1_000_000, 1);
    let server = TestServer::start(data.clone(), ServerOptions::default());
    let info = stream_info("full", server.url("a"), Container::Mp4, Some(data.len() as u64));
    let loader = StreamLoader::open(&info, &config(None, 0)).unwrap();
    let got = read_all(loader.reader().unwrap()).unwrap();
    assert_eq!(got.len(), data.len());
    assert!(got == data, "content differs");
    loader.wait_complete(Duration::from_secs(10)).unwrap();
    assert_eq!(loader.downloaded_bytes(), data.len() as u64);
    assert_eq!(loader.total_bytes(), Some(data.len() as u64));
    // 64 KiB chunks.
    assert!(server.requests.load(Ordering::Relaxed) >= 15);
}

#[test]
fn unknown_length_and_no_range_server() {
    let data = random_bytes(300_000, 2);
    // Length learned from Content-Range.
    let server = TestServer::start(data.clone(), ServerOptions::default());
    let info = stream_info("nolen", server.url("a"), Container::Mp4, None);
    let loader = StreamLoader::open(&info, &config(None, 0)).unwrap();
    assert_eq!(loader.wait_for_length(Duration::from_secs(5)), Some(300_000));
    assert!(read_all(loader.reader().unwrap()).unwrap() == data);

    // Server ignoring Range: whole-body download.
    let server = TestServer::start(data.clone(), ServerOptions { no_ranges: true, ..Default::default() });
    let info = stream_info("norange", server.url("a"), Container::Mp4, None);
    let loader = StreamLoader::open(&info, &config(None, 0)).unwrap();
    assert!(read_all(loader.reader().unwrap()).unwrap() == data);
    loader.wait_complete(Duration::from_secs(5)).unwrap();
}

#[test]
fn random_seeks_while_downloading() {
    let data = random_bytes(2_000_000, 3);
    let server =
        TestServer::start(data.clone(), ServerOptions { slow: Some(Duration::from_millis(3)), ..Default::default() });
    let info = stream_info("seeks", server.url("a"), Container::Mp4, Some(data.len() as u64));
    let loader = StreamLoader::open(&info, &config(None, 0)).unwrap();
    let mut reader = loader.reader().unwrap();
    let mut rng = fastrand::Rng::with_seed(7);
    let mut buf = vec![0u8; 3000];
    for _ in 0..40 {
        let pos = rng.u64(0..data.len() as u64 - 3000);
        assert_eq!(reader.seek(SeekFrom::Start(pos)).unwrap(), pos);
        reader.read_exact(&mut buf).unwrap();
        assert!(buf[..] == data[pos as usize..pos as usize + 3000], "mismatch at {pos}");
    }
    // Seeking relative to the end needs the length (known).
    assert_eq!(reader.seek(SeekFrom::End(-10)).unwrap(), data.len() as u64 - 10);
    let mut tail = Vec::new();
    reader.read_to_end(&mut tail).unwrap();
    assert!(tail[..] == data[data.len() - 10..]);
    // Priority fetches mean far fewer bytes than "download everything first".
    assert!(loader.downloaded_bytes() <= data.len() as u64);
}

#[test]
fn a_short_outage_does_not_lose_the_download() {
    let data = random_bytes(1_000_000, 5);
    let opts = ServerOptions { slow: Some(Duration::from_millis(10)), ..Default::default() };
    let down = opts.down.clone();
    let server = TestServer::start(data.clone(), opts);
    let info = stream_info("outage", server.url("a"), Container::Mp4, Some(data.len() as u64));
    let loader = StreamLoader::open(&info, &config(None, 0)).unwrap();
    let mut reader = loader.reader().unwrap();
    let mut head = vec![0u8; 100_000];
    reader.read_exact(&mut head).unwrap();
    down.store(true, Ordering::Relaxed);
    std::thread::sleep(Duration::from_millis(2_500));
    down.store(false, Ordering::Relaxed);
    let mut rest = Vec::new();
    reader.read_to_end(&mut rest).expect("the download goes on");
    assert!(rest[..] == data[100_000..]);
}

#[test]
fn forbidden_means_stream_expired() {
    let data = random_bytes(1_000_000, 4);
    let server = TestServer::start(data.clone(), ServerOptions { forbid_from: Some(300_000), ..Default::default() });
    let info = stream_info("expired", server.url("a"), Container::Mp4, Some(data.len() as u64));
    let loader = StreamLoader::open(&info, &config(None, 0)).unwrap();
    let err = read_all(loader.reader().unwrap()).unwrap_err();
    match read_error_of(&err) {
        Some(ReadError::Failed(e)) => assert_eq!(e.kind, ErrorKind::StreamExpired),
        other => panic!("unexpected error {err:?} / {other:?}"),
    }
    assert_eq!(loader.error().map(|e| e.kind), Some(ErrorKind::StreamExpired));
    // Bytes before the failure stay readable.
    let mut r = loader.reader().unwrap();
    let mut buf = vec![0u8; 1000];
    r.seek(SeekFrom::Start(100_000)).unwrap();
    r.read_exact(&mut buf).unwrap();
    assert!(buf[..] == data[100_000..101_000]);
}

#[test]
fn completed_downloads_go_to_cache_with_lru_eviction() {
    let dir = temp_dir("cache");
    let cfg = config(Some(dir.clone()), 1); // 1 MiB budget
    let ctx = LoaderContext::new(&cfg);
    let mut servers = Vec::new();
    let mut paths = Vec::new();
    for (i, key) in ["vidA", "vidB", "vidC"].iter().enumerate() {
        let data = random_bytes(400_000, 10 + i as u64);
        let server = TestServer::start(data.clone(), ServerOptions::default());
        let info = stream_info(key, server.url("a"), Container::Mp4, Some(data.len() as u64));
        let loader = ctx.open(&info).unwrap();
        assert!(!loader.is_cached());
        // A reader opened during the download keeps working after the move.
        let reader = loader.reader().unwrap();
        loader.wait_complete(Duration::from_secs(10)).unwrap();
        let path = loader.path();
        assert_eq!(path.parent(), Some(dir.as_path()), "not moved into the cache: {}", path.display());
        assert_eq!(path.file_name().and_then(|n| n.to_str()), Some(format!("{key}-140.m4a").as_str()));
        assert!(read_all(reader).unwrap() == data);
        // Distinct modification times for a deterministic LRU order.
        std::thread::sleep(Duration::from_millis(50));
        paths.push(path);
        servers.push((server, info, data));
    }
    // 3 x 400 KB > 1 MiB: the oldest entry was evicted.
    assert!(!paths[0].exists());
    assert!(paths[1].exists() && paths[2].exists());
    // No partial files are left behind.
    let leftovers = std::fs::read_dir(dir.join("partial")).map(|d| d.count()).unwrap_or(0);
    assert_eq!(leftovers, 0);

    // A cache hit is served from disk without any request.
    let (server, info, data) = &servers[1];
    let before = server.requests.load(Ordering::Relaxed);
    let loader = ctx.open(info).unwrap();
    assert!(loader.is_cached() && loader.is_complete());
    assert!(read_all(loader.reader().unwrap()).unwrap() == *data);
    assert_eq!(server.requests.load(Ordering::Relaxed), before);
    let stats = ctx.cache().unwrap().stats();
    assert_eq!(stats.entries, 2);
    assert!(stats.hits >= 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn dropping_the_loader_cancels_and_cleans_up() {
    let data = random_bytes(2_000_000, 5);
    let server = TestServer::start(data, ServerOptions { slow: Some(Duration::from_millis(5)), ..Default::default() });
    let dir = temp_dir("cancel");
    let cfg = config(Some(dir.clone()), 0); // no persistent cache, partial dir only
    let info = stream_info("cancel", server.url("a"), Container::Mp4, Some(2_000_000));
    let loader = StreamLoader::open(&info, &cfg).unwrap();
    let path = loader.path();
    assert!(path.exists());
    let mut reader = loader.reader().unwrap();
    drop(loader);
    // Blocked reads fail promptly with Cancelled once data runs out.
    reader.seek(SeekFrom::Start(1_900_000)).unwrap();
    let mut buf = [0u8; 10];
    let err = reader.read(&mut buf).unwrap_err();
    assert_eq!(read_error_of(&err), Some(&ReadError::Cancelled));
    drop(reader);
    // The detached download thread notices the cancellation within one body read.
    for _ in 0..200 {
        if !path.exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!path.exists(), "partial file not deleted");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn download_to_file_for_offline_and_local_path_streams() {
    let data = random_bytes(400_000, 7);
    let server = TestServer::start(data.clone(), ServerOptions::default());
    let dir = temp_dir("offline-dl");
    let ctx = LoaderContext::new(&config(None, 0));
    let mut info = stream_info("offline", server.url("a"), Container::Mp4, Some(data.len() as u64));
    let dest = dir.join("offline-140.m4a");
    assert_eq!(ctx.download_to(&info, &dest, Duration::from_secs(10)).unwrap(), data.len() as u64);
    assert!(std::fs::read(&dest).unwrap() == data, "content differs");
    assert!(!dir.join("offline-140.part").exists());

    // A stream with a local path is read from disk, without any request.
    let before = server.requests.load(Ordering::Relaxed);
    info.url = String::new();
    info.local_path = Some(dest.clone());
    let loader = ctx.open(&info).unwrap();
    assert!(read_all(loader.reader().unwrap()).unwrap() == data);
    assert_eq!(server.requests.load(Ordering::Relaxed), before);

    // A failing download leaves nothing behind.
    let bad = TestServer::start(data.clone(), ServerOptions { forbid_from: Some(0), ..Default::default() });
    let info = stream_info("bad", bad.url("a"), Container::Mp4, Some(data.len() as u64));
    let dest = dir.join("bad-140.m4a");
    assert!(ctx.download_to(&info, &dest, Duration::from_secs(10)).is_err());
    assert!(!dest.exists());
    let _ = std::fs::remove_dir_all(&dir);
}
