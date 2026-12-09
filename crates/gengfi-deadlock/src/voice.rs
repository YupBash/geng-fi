//! Voice-chat ducking: lower only the music while a friend talks in Discord,
//! TeamSpeak or Mumble.
//!
//! Discord's own "attenuation" lowers every other app, the game included.
//! Here a polling thread reads the output level of the voice apps' audio
//! sessions (the same meter the Windows volume mixer shows, see
//! `gengfi_win::SessionMeter`) every [`POLL`] and [`VoiceDucker`] turns the
//! levels into "someone is talking": the music goes down to
//! `voice.level_percent` of the volume with `Command::SetDuck`, then comes
//! back once the voices have been quiet for [`RELEASE`]. The volume itself
//! is never changed, so the volume slider and the rest of the companion
//! keep working as usual.
//!
//! Nothing is recorded or captured: only the peak level of the voice app's
//! output is read, and only while the setting is on.

use crate::config::{VoiceConfig, normalize_exe};
use gengfi_model::Command;
use gengfi_plugin::Host;
use gengfi_win::SessionPeak;
use serde::Serialize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// How often the voice apps' levels are read.
pub const POLL: Duration = Duration::from_millis(50);
/// A voice must be heard this long before the music goes down (filters out
/// clicks and notification blips).
pub const ATTACK: Duration = Duration::from_millis(80);
/// The voices must be quiet this long before the music comes back (bridges
/// the gaps between words and sentences).
pub const RELEASE: Duration = Duration::from_millis(700);
/// Duck level meaning "no ducking".
const NO_DUCK: u8 = 100;

/// Turns meter readings into "someone is talking", with an attack and a
/// release so the music does not pump between words. Pure: the caller passes
/// the time, which keeps it testable with a fake clock.
#[derive(Clone, Debug)]
pub struct VoiceDucker {
    attack: Duration,
    release: Duration,
    heard_since: Option<Instant>,
    quiet_since: Option<Instant>,
    ducked: bool,
    talker: Option<String>,
}

impl Default for VoiceDucker {
    fn default() -> Self {
        Self::new()
    }
}

impl VoiceDucker {
    /// A ducker with the default [`ATTACK`] and [`RELEASE`].
    pub fn new() -> Self {
        Self::with_timings(ATTACK, RELEASE)
    }

    pub fn with_timings(attack: Duration, release: Duration) -> Self {
        Self { attack, release, heard_since: None, quiet_since: None, ducked: false, talker: None }
    }

    /// Feeds one reading taken at `now`: `talker` is the voice app heard
    /// above the threshold, if any. Returns the new state when the music
    /// should go down (`Some(true)`) or come back (`Some(false)`).
    pub fn update(&mut self, now: Instant, talker: Option<&str>) -> Option<bool> {
        match talker {
            Some(app) => {
                self.quiet_since = None;
                let since = *self.heard_since.get_or_insert(now);
                if self.ducked {
                    // Follow whoever talks now.
                    if self.talker.as_deref() != Some(app) {
                        self.talker = Some(app.to_owned());
                    }
                    return None;
                }
                if now.saturating_duration_since(since) >= self.attack {
                    self.ducked = true;
                    self.talker = Some(app.to_owned());
                    return Some(true);
                }
                None
            }
            None => {
                self.heard_since = None;
                if !self.ducked {
                    return None;
                }
                let since = *self.quiet_since.get_or_insert(now);
                if now.saturating_duration_since(since) >= self.release {
                    self.ducked = false;
                    self.quiet_since = None;
                    self.talker = None;
                    return Some(false);
                }
                None
            }
        }
    }

    /// The music is lowered right now.
    pub fn is_ducked(&self) -> bool {
        self.ducked
    }

    /// The voice app that triggered (or keeps) the duck.
    pub fn talker(&self) -> Option<&str> {
        self.talker.as_deref()
    }
}

/// The loudest session at or above `threshold`, if any.
pub fn loudest(peaks: &[SessionPeak], threshold: f32) -> Option<&SessionPeak> {
    peaks.iter().filter(|p| p.peak >= threshold).max_by(|a, b| a.peak.total_cmp(&b.peak))
}

/// Display name of a voice app from its executable name.
pub fn app_label(exe: &str) -> String {
    let exe = exe.trim().to_lowercase();
    let stem = exe.strip_suffix(".exe").unwrap_or(&exe);
    if stem.starts_with("discord") {
        "Discord".into()
    } else if stem.starts_with("ts3client") || stem.starts_with("teamspeak") {
        "TeamSpeak".into()
    } else if stem.starts_with("mumble") {
        "Mumble".into()
    } else {
        stem.to_owned()
    }
}

/// Voice-chat part of `GET /status`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct VoiceStatus {
    /// The setting is on and the voice apps are listened to.
    pub enabled: bool,
    /// Someone is talking: the music is lowered.
    pub talking: bool,
    /// Who is talking ("Discord", "TeamSpeak", "Mumble" or the exe name).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
}

/// Reads the voice apps' session levels; `wanted` filters lower-cased
/// executable names.
pub type Meter = Box<dyn FnMut(&dyn Fn(&str) -> bool) -> Vec<SessionPeak>>;
/// Creates a [`Meter`] on the polling thread (COM lives on that thread).
pub type MeterFactory = Arc<dyn Fn() -> Meter + Send + Sync>;

/// The real meter: Windows audio sessions (nothing elsewhere).
pub fn default_meter() -> MeterFactory {
    Arc::new(|| {
        let mut meter = gengfi_win::SessionMeter::new();
        Box::new(move |wanted: &dyn Fn(&str) -> bool| meter.peaks(wanted))
    })
}

struct Shared {
    stop: Mutex<bool>,
    wake: Condvar,
    config: Mutex<VoiceConfig>,
    /// Bumped on every config change.
    generation: AtomicU64,
    status: Mutex<VoiceStatus>,
}

/// The polling thread, running while the setting is on. Dropping it stops
/// the thread and brings the music back.
pub struct VoiceWatch {
    shared: Arc<Shared>,
    handle: Option<JoinHandle<()>>,
}

impl VoiceWatch {
    /// Starts listening to the voice apps of `config`.
    pub fn start(host: Arc<dyn Host>, config: VoiceConfig, meter: MeterFactory) -> std::io::Result<Self> {
        let shared = Arc::new(Shared {
            stop: Mutex::new(false),
            wake: Condvar::new(),
            config: Mutex::new(config),
            generation: AtomicU64::new(0),
            status: Mutex::new(VoiceStatus { enabled: true, ..VoiceStatus::default() }),
        });
        let thread_shared = shared.clone();
        let handle = std::thread::Builder::new()
            .name("gengfi-voice".into())
            .spawn(move || run(&thread_shared, host.as_ref(), meter.as_ref()))?;
        Ok(Self { shared, handle: Some(handle) })
    }

    /// Applies new settings (level, sensitivity, apps) without restarting.
    pub fn set_config(&self, config: VoiceConfig) {
        *self.shared.config.lock().unwrap_or_else(PoisonError::into_inner) = config;
        self.shared.generation.fetch_add(1, Ordering::Release);
    }

    pub fn status(&self) -> VoiceStatus {
        self.shared.status.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Stops the thread (the music comes back) and waits for it.
    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        *self.shared.stop.lock().unwrap_or_else(PoisonError::into_inner) = true;
        self.shared.wake.notify_all();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for VoiceWatch {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// What the polling thread needs from [`VoiceConfig`], prepared once per change.
struct Prepared {
    apps: Vec<String>,
    threshold: f32,
    level: u8,
}

impl Prepared {
    fn new(config: &VoiceConfig) -> Self {
        Self {
            apps: config.apps.iter().map(|a| normalize_exe(a)).filter(|a| !a.is_empty()).collect(),
            threshold: config.threshold(),
            level: config.level_percent.min(NO_DUCK),
        }
    }
}

fn run(shared: &Shared, host: &dyn Host, factory: &(dyn Fn() -> Meter + Send + Sync)) {
    let mut meter = factory();
    let mut ducker = VoiceDucker::new();
    let mut generation = u64::MAX;
    let mut prepared = Prepared::new(&VoiceConfig::default());
    let mut sent = NO_DUCK;
    tracing::debug!("voice chat: listening");
    loop {
        {
            let stop = shared.stop.lock().unwrap_or_else(PoisonError::into_inner);
            let (stop, _) = shared.wake.wait_timeout_while(stop, POLL, |s| !*s).unwrap_or_else(PoisonError::into_inner);
            if *stop {
                break;
            }
        }
        let current = shared.generation.load(Ordering::Acquire);
        if current != generation {
            generation = current;
            prepared = Prepared::new(&shared.config.lock().unwrap_or_else(PoisonError::into_inner));
        }
        let apps = &prepared.apps;
        let peaks = meter(&|exe: &str| apps.iter().any(|a| *a == exe));
        let talker = loudest(&peaks, prepared.threshold).map(|p| p.exe.clone());
        ducker.update(Instant::now(), talker.as_deref());
        let want = if ducker.is_ducked() { prepared.level } else { NO_DUCK };
        if want != sent {
            match host.dispatch(Command::SetDuck { percent: want }) {
                Ok(()) => sent = want,
                Err(e) => tracing::debug!("voice chat: cannot set the music level: {e}"),
            }
        }
        let status = VoiceStatus { enabled: true, talking: ducker.is_ducked(), app: ducker.talker().map(app_label) };
        let mut shown = shared.status.lock().unwrap_or_else(PoisonError::into_inner);
        if *shown != status {
            *shown = status;
        }
    }
    if sent != NO_DUCK {
        let _ = host.dispatch(Command::SetDuck { percent: NO_DUCK });
    }
    tracing::debug!("voice chat: stopped listening");
}

#[cfg(test)]
mod tests {
    use super::*;
    use gengfi_plugin::testing::MockHost;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// Feeds `talker` every 50 ms from `from` for `span`; returns the changes.
    fn feed(d: &mut VoiceDucker, t0: Instant, from: u64, span: u64, talker: Option<&str>) -> Vec<(u64, bool)> {
        (from..from + span).step_by(50).filter_map(|t| d.update(t0 + ms(t), talker).map(|change| (t, change))).collect()
    }

    #[test]
    fn ducks_after_the_attack_and_comes_back_after_the_release() {
        let t0 = Instant::now();
        let mut d = VoiceDucker::new();
        assert_eq!(feed(&mut d, t0, 0, 500, None), vec![], "silence does nothing");
        // Heard at 500, 550: not yet 80 ms. At 600 the voice has lasted 100 ms.
        assert_eq!(feed(&mut d, t0, 500, 1000, Some("discord.exe")), vec![(600, true)]);
        assert!(d.is_ducked());
        assert_eq!(d.talker(), Some("discord.exe"));
        // Quiet from 1500: the music comes back 700 ms later, not before.
        assert_eq!(feed(&mut d, t0, 1500, 1000, None), vec![(2200, false)]);
        assert!(!d.is_ducked());
        assert_eq!(d.talker(), None);
    }

    #[test]
    fn short_blips_are_ignored() {
        let t0 = Instant::now();
        let mut d = VoiceDucker::new();
        for start in (0..2000).step_by(200) {
            // 50 ms of sound (one reading), then quiet.
            assert_eq!(d.update(t0 + ms(start), Some("discord.exe")), None);
            assert_eq!(feed(&mut d, t0, start + 50, 150, None), vec![]);
        }
        assert!(!d.is_ducked());
    }

    #[test]
    fn pauses_between_words_keep_the_music_down() {
        let t0 = Instant::now();
        let mut d = VoiceDucker::new();
        assert_eq!(feed(&mut d, t0, 0, 200, Some("mumble.exe")), vec![(100, true)]);
        // Talking with 600 ms pauses: shorter than the release.
        let mut t = 200;
        for _ in 0..5 {
            assert_eq!(feed(&mut d, t0, t, 600, None), vec![]);
            assert_eq!(feed(&mut d, t0, t + 600, 300, Some("ts3client_win64.exe")), vec![]);
            t += 900;
        }
        assert!(d.is_ducked());
        assert_eq!(d.talker(), Some("ts3client_win64.exe"), "follows who talks now");
    }

    #[test]
    fn custom_timings() {
        let t0 = Instant::now();
        let mut d = VoiceDucker::with_timings(Duration::ZERO, ms(100));
        assert_eq!(d.update(t0, Some("discord.exe")), Some(true));
        assert_eq!(d.update(t0 + ms(50), None), None);
        assert_eq!(d.update(t0 + ms(150), None), Some(false));
    }

    fn peak(exe: &str, peak: f32) -> SessionPeak {
        SessionPeak { pid: 1, exe: exe.into(), peak }
    }

    #[test]
    fn the_loudest_app_above_the_threshold_wins() {
        let peaks = [peak("discord.exe", 0.05), peak("mumble.exe", 0.2), peak("ts3client_win64.exe", 0.001)];
        assert_eq!(loudest(&peaks, 0.01).map(|p| p.exe.as_str()), Some("mumble.exe"));
        assert_eq!(loudest(&peaks, 0.5), None);
        assert_eq!(loudest(&[], 0.0), None);
    }

    #[test]
    fn app_labels() {
        assert_eq!(app_label("discord.exe"), "Discord");
        assert_eq!(app_label("DiscordCanary.exe"), "Discord");
        assert_eq!(app_label("ts3client_win64.exe"), "TeamSpeak");
        assert_eq!(app_label("TeamSpeak.exe"), "TeamSpeak");
        assert_eq!(app_label("mumble.exe"), "Mumble");
        assert_eq!(app_label("vesktop.exe"), "vesktop");
    }

    /// A fake meter whose level is set by the test.
    fn fake_meter(level: Arc<Mutex<Vec<SessionPeak>>>) -> MeterFactory {
        Arc::new(move || {
            let level = level.clone();
            Box::new(move |wanted: &dyn Fn(&str) -> bool| {
                level.lock().unwrap().iter().filter(|p| wanted(&p.exe)).cloned().collect()
            })
        })
    }

    fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !f() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            std::thread::sleep(ms(10));
        }
    }

    #[test]
    fn the_watch_lowers_only_the_music_and_brings_it_back() {
        let host = MockHost::new();
        let level = Arc::new(Mutex::new(vec![peak("chrome.exe", 0.9)]));
        let config = VoiceConfig { enabled: true, ..VoiceConfig::default() };
        let watch = VoiceWatch::start(host.clone(), config.clone(), fake_meter(level.clone())).unwrap();
        std::thread::sleep(ms(300));
        assert!(host.take_commands().is_empty(), "other apps are ignored");
        assert_eq!(watch.status(), VoiceStatus { enabled: true, talking: false, app: None });

        *level.lock().unwrap() = vec![peak("discord.exe", 0.3)];
        let mut commands = Vec::new();
        wait_for("duck", || {
            commands.extend(host.take_commands());
            !commands.is_empty()
        });
        assert_eq!(commands, vec![Command::SetDuck { percent: 35 }]);
        assert_eq!(watch.status(), VoiceStatus { enabled: true, talking: true, app: Some("Discord".into()) });

        // A new level applies while ducked.
        watch.set_config(VoiceConfig { level_percent: 20, ..config.clone() });
        wait_for("new level", || host.take_commands() == vec![Command::SetDuck { percent: 20 }]);

        *level.lock().unwrap() = vec![peak("discord.exe", 0.0001)];
        wait_for("release", || host.take_commands() == vec![Command::SetDuck { percent: 100 }]);
        assert!(!watch.status().talking);

        // Stopping while ducked brings the music back.
        *level.lock().unwrap() = vec![peak("discord.exe", 0.3)];
        wait_for("duck again", || host.take_commands() == vec![Command::SetDuck { percent: 20 }]);
        watch.stop();
        assert_eq!(host.take_commands(), vec![Command::SetDuck { percent: 100 }]);
    }
}
