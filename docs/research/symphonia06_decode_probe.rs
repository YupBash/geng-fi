//! Decode probe for YouTube DASH m4a (itag 140) files with symphonia 0.6.
//! No audio output: decodes to PCM in memory, counts frames and traces I/O.
//!
//! Usage:
//!   decode-probe full  <file.m4a>
//!   decode-probe trace <file.m4a> seekable|sequential [--seek <secs>] [--all]

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use symphonia::core::codecs::CodecParameters;
use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions};
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo, TrackType};
use symphonia::core::io::{MediaSource, MediaSourceStream, MediaSourceStreamOptions};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::units::{Time, TimeBase, Timestamp};

#[derive(Debug, Clone)]
enum Kind {
    Read { off: u64, req: usize, got: usize },
    Seek { arg: SeekFrom, from: u64, to: u64 },
    SeekRefused { arg: SeekFrom, from: u64 },
}

#[derive(Debug, Clone)]
struct Event {
    phase: String,
    kind: Kind,
}

#[derive(Default)]
struct Trace {
    phase: String,
    events: Vec<Event>,
}

/// Read+Seek wrapper that records every read/seek symphonia performs on the underlying source.
struct LoggedSource {
    inner: File,
    pos: u64,
    len: u64,
    seekable: bool,
    trace: Arc<Mutex<Trace>>,
}

impl Read for LoggedSource {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let off = self.pos;
        let got = self.inner.read(buf)?;
        self.pos += got as u64;
        let mut t = self.trace.lock().unwrap();
        let phase = t.phase.clone();
        t.events.push(Event { phase, kind: Kind::Read { off, req: buf.len(), got } });
        Ok(got)
    }
}

impl Seek for LoggedSource {
    fn seek(&mut self, arg: SeekFrom) -> io::Result<u64> {
        let from = self.pos;
        if !self.seekable {
            let mut t = self.trace.lock().unwrap();
            let phase = t.phase.clone();
            t.events.push(Event { phase, kind: Kind::SeekRefused { arg, from } });
            return Err(io::Error::new(io::ErrorKind::Unsupported, "source is not seekable"));
        }
        let to = self.inner.seek(arg)?;
        self.pos = to;
        let mut t = self.trace.lock().unwrap();
        let phase = t.phase.clone();
        t.events.push(Event { phase, kind: Kind::Seek { arg, from, to } });
        Ok(to)
    }
}

impl MediaSource for LoggedSource {
    fn is_seekable(&self) -> bool {
        self.seekable
    }
    fn byte_len(&self) -> Option<u64> {
        if self.seekable { Some(self.len) } else { None }
    }
}

fn set_phase(trace: &Arc<Mutex<Trace>>, p: &str) {
    trace.lock().unwrap().phase = p.to_string();
}

fn ts_secs(tb: TimeBase, ts: Timestamp) -> f64 {
    ts.get() as f64 * tb.numer.get() as f64 / tb.denom.get() as f64
}

fn open(mss: MediaSourceStream<'static>) -> Box<dyn FormatReader> {
    let mut hint = Hint::new();
    hint.with_extension("m4a");
    symphonia::default::get_probe()
        .probe(&hint, mss, FormatOptions::default(), MetadataOptions::default())
        .expect("probe failed")
}

struct Stream {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track_id: u32,
    tb: TimeBase,
}

fn prepare(format: Box<dyn FormatReader>, verbose: bool) -> Stream {
    let track = format.first_track_known_codec(TrackType::Audio).expect("no audio track").clone();
    let params = match &track.codec_params {
        Some(CodecParameters::Audio(p)) => p.clone(),
        _ => panic!("not an audio track"),
    };
    if verbose {
        println!(
            "track: id={} codec={:?} profile={:?} rate={:?} channels={:?} max_frames_per_packet={:?} time_base={:?} num_frames={:?} duration={:?} delay={:?} padding={:?}",
            track.id,
            params.codec,
            params.profile,
            params.sample_rate,
            params.channels.as_ref().map(|c| c.count()),
            params.max_frames_per_packet,
            track.time_base,
            track.num_frames,
            track.duration,
            track.delay,
            track.padding
        );
    }
    let decoder = symphonia::default::get_codecs()
        .make_audio_decoder(&params, &AudioDecoderOptions::default())
        .expect("no decoder");
    let tb = track.time_base.expect("time base");
    Stream { format, decoder, track_id: track.id, tb }
}

#[derive(Default, Debug)]
struct DecodeStats {
    packets: u64,
    frames: u64,
    rate: u32,
    channels: usize,
    peak: f32,
    sum_sq: f64,
    samples: u64,
    first_pts_s: Option<f64>,
    last_pts_s: f64,
    errors: u64,
}

/// Decode packets until `until_secs` (pts) is reached or end of stream.
fn decode(s: &mut Stream, until_secs: Option<f64>, measure: bool) -> DecodeStats {
    let mut st = DecodeStats::default();
    let mut pcm: Vec<f32> = Vec::new();
    loop {
        let pkt = match s.format.next_packet() {
            Ok(Some(p)) => p,
            Ok(None) => break,
            Err(e) => {
                println!("next_packet error: {e}");
                st.errors += 1;
                break;
            }
        };
        if pkt.track_id != s.track_id {
            continue;
        }
        let pts_s = ts_secs(s.tb, pkt.pts);
        if st.first_pts_s.is_none() {
            st.first_pts_s = Some(pts_s);
        }
        st.last_pts_s = pts_s;
        match s.decoder.decode(&pkt) {
            Ok(buf) => {
                st.packets += 1;
                st.frames += buf.frames() as u64;
                st.rate = buf.spec().rate();
                st.channels = buf.spec().channels().count();
                if measure {
                    let n = buf.samples_interleaved();
                    if pcm.len() < n {
                        pcm.resize(n, 0.0);
                    }
                    buf.copy_to_slice_interleaved::<f32, _>(&mut pcm[..n]);
                    for &x in &pcm[..n] {
                        let a = x.abs();
                        if a > st.peak {
                            st.peak = a;
                        }
                        st.sum_sq += (x as f64) * (x as f64);
                    }
                    st.samples += n as u64;
                }
            }
            Err(e) => {
                println!("decode error at pts {pts_s:.3}s: {e}");
                st.errors += 1;
            }
        }
        if let Some(u) = until_secs {
            if pts_s >= u {
                break;
            }
        }
    }
    st
}

fn print_stats(label: &str, st: &DecodeStats, wall_ms: f64) {
    let audio_s = if st.rate > 0 { st.frames as f64 / st.rate as f64 } else { 0.0 };
    let rms = if st.samples > 0 { (st.sum_sq / st.samples as f64).sqrt() } else { 0.0 };
    println!(
        "[{label}] packets={} frames={} rate={} channels={} audio={:.3}s pts {:.3}..{:.3}s errors={} wall={:.1}ms realtime_x={:.0} peak={:.4} rms={:.4}",
        st.packets,
        st.frames,
        st.rate,
        st.channels,
        audio_s,
        st.first_pts_s.unwrap_or(0.0),
        st.last_pts_s,
        st.errors,
        wall_ms,
        if wall_ms > 0.0 { audio_s * 1000.0 / wall_ms } else { 0.0 },
        st.peak,
        rms
    );
}

fn summarize(trace: &Arc<Mutex<Trace>>, phase: &str, print_events: usize) {
    let t = trace.lock().unwrap();
    let evs: Vec<&Event> = t.events.iter().filter(|e| e.phase == phase).collect();
    let mut reads = 0usize;
    let mut bytes = 0u64;
    let mut seeks = 0usize;
    let mut refused = 0usize;
    // Contiguous byte regions actually read (each discontinuity ~ one HTTP range request).
    let mut regions: Vec<(u64, u64)> = Vec::new();
    for e in &evs {
        match &e.kind {
            Kind::Read { off, got, .. } => {
                reads += 1;
                bytes += *got as u64;
                if *got == 0 {
                    continue;
                }
                match regions.last_mut() {
                    Some((_, end)) if *end == *off => *end += *got as u64,
                    _ => regions.push((*off, *off + *got as u64)),
                }
            }
            Kind::Seek { .. } => seeks += 1,
            Kind::SeekRefused { .. } => refused += 1,
        }
    }
    println!(
        "  phase '{phase}': events={} reads={reads} bytes_read={bytes} seeks={seeks} refused_seeks={refused} contiguous_regions={}",
        evs.len(),
        regions.len()
    );
    for (a, b) in regions.iter().take(40) {
        println!("    region {a}..{b} ({} bytes)", b - a);
    }
    if regions.len() > 40 {
        println!("    ... {} more regions", regions.len() - 40);
    }
    for e in evs.iter().take(print_events) {
        match &e.kind {
            Kind::Read { off, req, got } => println!("    read  off={off} req={req} got={got}"),
            Kind::Seek { arg, from, to } => println!("    seek  {arg:?} from={from} -> {to}"),
            Kind::SeekRefused { arg, from } => println!("    seek REFUSED {arg:?} at {from}"),
        }
    }
    if evs.len() > print_events {
        println!("    ... {} more events", evs.len() - print_events);
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mode = args.get(1).map(String::as_str).unwrap_or("full");
    let path = args.get(2).expect("file path").clone();

    match mode {
        "full" => {
            let t0 = Instant::now();
            let file = File::open(&path).expect("open");
            let mss = MediaSourceStream::new(Box::new(file), MediaSourceStreamOptions::default());
            let format = open(mss);
            let mut s = prepare(format, true);
            let open_ms = t0.elapsed().as_secs_f64() * 1000.0;
            let t1 = Instant::now();
            let st = decode(&mut s, None, true);
            let dec_ms = t1.elapsed().as_secs_f64() * 1000.0;
            println!("open+probe: {open_ms:.2} ms");
            print_stats("full decode (std::fs::File, seekable)", &st, dec_ms);
        }
        "trace" => {
            let seekable = match args.get(3).map(String::as_str) {
                Some("seekable") => true,
                Some("sequential") => false,
                _ => panic!("seekable|sequential"),
            };
            let seek_to = args.iter().position(|a| a == "--seek").and_then(|i| args.get(i + 1)).map(|s| s.parse::<f64>().unwrap());
            let all = args.iter().any(|a| a == "--all");
            let file = File::open(&path).expect("open");
            let len = file.metadata().unwrap().len();
            let trace = Arc::new(Mutex::new(Trace::default()));
            let src = LoggedSource { inner: file, pos: 0, len, seekable, trace: trace.clone() };
            println!("== trace seekable={seekable} file_len={len} seek_to={seek_to:?} all={all}");

            set_phase(&trace, "open");
            let t0 = Instant::now();
            let mss = MediaSourceStream::new(Box::new(src), MediaSourceStreamOptions::default());
            let format = open(mss);
            let mut s = prepare(format, true);
            println!("open: {:.2} ms", t0.elapsed().as_secs_f64() * 1000.0);
            summarize(&trace, "open", 60);

            if let Some(secs) = seek_to {
                set_phase(&trace, "seek");
                let t = Instant::now();
                let r = s.format.seek(
                    SeekMode::Accurate,
                    SeekTo::Time { time: Time::try_from_secs_f64(secs).unwrap(), track_id: Some(s.track_id) },
                );
                s.decoder.reset();
                match &r {
                    Ok(to) => println!(
                        "seek to {secs}s -> required_ts={} actual_ts={} ({:.3}s) in {:.2} ms",
                        to.required_ts.get(),
                        to.actual_ts.get(),
                        ts_secs(s.tb, to.actual_ts),
                        t.elapsed().as_secs_f64() * 1000.0
                    ),
                    Err(e) => println!("seek error: {e}"),
                }
                summarize(&trace, "seek", 60);
                set_phase(&trace, "after-seek-5s");
                let t = Instant::now();
                let st = decode(&mut s, Some(secs + 5.0), false);
                print_stats("decode 5 s after seek", &st, t.elapsed().as_secs_f64() * 1000.0);
                summarize(&trace, "after-seek-5s", 30);
            } else {
                set_phase(&trace, "first-5s");
                let t = Instant::now();
                let st = decode(&mut s, Some(5.0), false);
                print_stats("decode first 5 s", &st, t.elapsed().as_secs_f64() * 1000.0);
                summarize(&trace, "first-5s", 40);
                if all {
                    set_phase(&trace, "rest");
                    let t = Instant::now();
                    let st = decode(&mut s, None, true);
                    print_stats("decode rest", &st, t.elapsed().as_secs_f64() * 1000.0);
                    summarize(&trace, "rest", 0);
                }
            }
            let t = trace.lock().unwrap();
            let total: u64 = t
                .events
                .iter()
                .map(|e| if let Kind::Read { got, .. } = e.kind { got as u64 } else { 0 })
                .sum();
            let seeks = t.events.iter().filter(|e| matches!(e.kind, Kind::Seek { .. })).count();
            println!("TOTAL bytes_read={total} seeks={seeks} events={}", t.events.len());
        }
        _ => panic!("mode: full|trace"),
    }
}
