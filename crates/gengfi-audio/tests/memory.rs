//! Manual measurement of the engine's steady-state memory and thread usage:
//! `GENGFI_TEST_M4A=<file.m4a> cargo test -p gengfi-audio --test memory -- --ignored --nocapture`
//! (falls back to a generated WAV when the variable is unset).

mod common;

use common::*;
use gengfi_audio::AudioEngine;
use gengfi_model::service::{AudioBackend, AudioEvent, AudioState};
use gengfi_model::{AudioSource, Container, LoadRequest};
use std::time::Duration;

#[cfg(windows)]
fn process_stats() -> (usize, usize, u32) {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
    };
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    // SAFETY: plain Win32 queries on the current process with correctly sized out-structs.
    unsafe {
        let mut pmc =
            PROCESS_MEMORY_COUNTERS_EX { cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32, ..Default::default() };
        K32GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut pmc).cast::<PROCESS_MEMORY_COUNTERS>(), pmc.cb);
        let pid = std::process::id();
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        let mut te = THREADENTRY32 { dwSize: size_of::<THREADENTRY32>() as u32, ..Default::default() };
        let mut threads = 0;
        if Thread32First(snap, &mut te) != 0 {
            loop {
                if te.th32OwnerProcessID == pid {
                    threads += 1;
                }
                if Thread32Next(snap, &mut te) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
        (pmc.WorkingSetSize, pmc.PrivateUsage, threads)
    }
}

#[cfg(not(windows))]
fn process_stats() -> (usize, usize, u32) {
    (0, 0, 0)
}

fn report(label: &str, base: (usize, usize, u32)) -> (usize, usize, u32) {
    let s = process_stats();
    println!(
        "memory {label:<28} working_set={:>7} KiB private={:>7} KiB (delta {:>+6} KiB) threads={} (delta {:+})",
        s.0 / 1024,
        s.1 / 1024,
        (s.1 as i64 - base.1 as i64) / 1024,
        s.2,
        s.2 as i64 - i64::from(base.2)
    );
    s
}

#[test]
#[ignore = "manual measurement"]
fn steady_state_memory() {
    let (data, container) = match std::env::var("GENGFI_TEST_M4A") {
        Ok(p) => (std::fs::read(p).expect("read file"), Container::Mp4),
        Err(_) => (wav_sine(44_100, 2, 20.0, 440.0), Container::Wav),
    };
    let len = data.len() as u64;
    let server = TestServer::start(data, ServerOptions::default());
    let info = stream_info("memtest", server.url("m"), container, Some(len));
    std::thread::sleep(Duration::from_millis(100));
    let base = report("baseline (test server)", (0, 0, 0));
    let mut engine = AudioEngine::new(null_config(false, None)).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    report("engine idle", base);
    let rx = engine.events();
    engine
        .load(LoadRequest {
            key: 1,
            source: AudioSource::Stream(info),
            start_ms: 30_000,
            autoplay: true,
            gain_db: 0.0,
            auto_gain: false,
        })
        .unwrap();
    while !matches!(
        rx.recv_timeout(Duration::from_secs(10)).expect("event"),
        AudioEvent::StateChanged { state: AudioState::Playing, .. }
    ) {}
    std::thread::sleep(Duration::from_millis(500));
    report("playing (+0.5 s)", base);
    std::thread::sleep(Duration::from_secs(3));
    report("playing (+3.5 s, steady)", base);
    let d = engine.diagnostics();
    println!(
        "diag: device={:?} {} Hz/{} ch, source={:?} Hz {:?}, ring {}/{} ms, underruns={}, downloaded {}/{:?}, resampling={}",
        d.device,
        d.device_sample_rate,
        d.device_channels,
        d.source_sample_rate,
        d.codec,
        d.buffer_ms,
        d.buffer_capacity_ms,
        d.underruns,
        d.stream_downloaded_bytes,
        d.stream_total_bytes,
        d.resampling
    );
    engine.pause();
    std::thread::sleep(Duration::from_millis(1_600));
    report("paused, device closed", base);
    drop(engine);
    std::thread::sleep(Duration::from_millis(200));
    report("engine dropped", base);
}
