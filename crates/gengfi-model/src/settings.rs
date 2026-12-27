//! User-tunable playback settings (changed at runtime from the GUI/API and
//! persisted by the engine), the sleep timer state and the blocklist.

use crate::ids::{ArtistId, PlaylistId, VideoId};
use crate::media::Track;
use serde::{Deserialize, Serialize};

/// Centre frequencies (Hz) of the 10-band graphic equalizer.
pub const EQ_BANDS_HZ: [f32; 10] = [31.0, 62.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0];
/// Gain range of one equalizer band or the preamp, in dB.
pub const EQ_MAX_DB: f32 = 12.0;
/// Longest supported crossfade, in seconds.
pub const MAX_CROSSFADE_SECS: f32 = 12.0;

/// A named equalizer curve.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EqPreset {
    /// Stable id stored in settings (`"flat"`, `"competitive"`, ...).
    pub id: &'static str,
    /// User-facing name.
    pub label: &'static str,
    /// One-line explanation shown in the GUI.
    pub hint: &'static str,
    pub bands_db: [f32; 10],
}

/// Built-in presets. `"custom"` is not a preset: it means "use `bands_db`".
pub const EQ_PRESETS: &[EqPreset] = &[
    EqPreset { id: "flat", label: "Flat", hint: "No change", bands_db: [0.0; 10] },
    EqPreset {
        id: "competitive",
        label: "Competitive",
        hint: "Pulls the music out of the 1-5 kHz range so footsteps and callouts stay audible",
        bands_db: [0.0, 0.0, -1.0, -2.0, -3.0, -5.0, -8.0, -7.0, -3.0, 0.0],
    },
    EqPreset {
        id: "bass_boost",
        label: "Bass boost",
        hint: "More low end",
        bands_db: [6.0, 5.0, 4.0, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
    },
    EqPreset {
        id: "treble_boost",
        label: "Treble boost",
        hint: "More air and detail",
        bands_db: [0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 2.0, 4.0, 5.0, 6.0],
    },
    EqPreset {
        id: "vocal",
        label: "Vocal",
        hint: "Voices up front",
        bands_db: [-2.0, -2.0, -1.0, 0.0, 2.0, 3.0, 3.0, 2.0, 0.0, -1.0],
    },
    EqPreset {
        id: "electronic",
        label: "Electronic",
        hint: "Punchy lows and crisp highs",
        bands_db: [5.0, 4.0, 2.0, 0.0, -1.0, 0.0, 1.0, 2.0, 3.0, 4.0],
    },
    EqPreset {
        id: "rock",
        label: "Rock",
        hint: "Guitars and drums forward",
        bands_db: [4.0, 3.0, 2.0, 0.0, -1.0, -1.0, 1.0, 2.0, 3.0, 4.0],
    },
    EqPreset {
        id: "acoustic",
        label: "Acoustic",
        hint: "Warm and open",
        bands_db: [3.0, 2.0, 1.0, 1.0, 2.0, 2.0, 2.0, 3.0, 2.0, 1.0],
    },
    EqPreset {
        id: "low_volume",
        label: "Low volume",
        hint: "Keeps bass and treble present when listening quietly",
        bands_db: [5.0, 4.0, 2.0, 0.0, 0.0, 0.0, 0.0, 1.0, 3.0, 4.0],
    },
];

/// Looks up a built-in preset by id.
pub fn eq_preset(id: &str) -> Option<&'static EqPreset> {
    EQ_PRESETS.iter().find(|p| p.id == id)
}

/// Equalizer settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Equalizer {
    pub enabled: bool,
    /// A preset id from [`EQ_PRESETS`], or `"custom"` for [`Equalizer::bands_db`].
    pub preset: String,
    /// Custom band gains in dB (used when `preset == "custom"`).
    pub bands_db: [f32; 10],
    /// Gain applied before the bands, in dB (negative avoids clipping on boosts).
    pub preamp_db: f32,
}

impl Default for Equalizer {
    fn default() -> Self {
        Self { enabled: false, preset: "flat".into(), bands_db: [0.0; 10], preamp_db: 0.0 }
    }
}

impl Equalizer {
    /// Effective band gains (preset or custom), clamped to the supported range.
    pub fn effective_bands(&self) -> [f32; 10] {
        let raw = match eq_preset(&self.preset) {
            Some(p) => p.bands_db,
            None => self.bands_db,
        };
        raw.map(|g| if g.is_finite() { g.clamp(-EQ_MAX_DB, EQ_MAX_DB) } else { 0.0 })
    }

    /// `true` when the equalizer changes the signal at all.
    pub fn is_active(&self) -> bool {
        self.enabled && (self.effective_bands().iter().any(|g| *g != 0.0) || self.preamp_db != 0.0)
    }

    /// An enabled equalizer using a built-in preset.
    pub fn from_preset(id: &str) -> Self {
        Self { enabled: true, preset: id.to_owned(), ..Self::default() }
    }
}

/// How autoplay (radio after the queue ends) picks recommendations.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutoplayMode {
    /// YouTube Music's regular radio.
    #[default]
    Balanced,
    /// Mostly songs and artists you already listen to.
    Familiar,
    /// Mostly artists you have not heard yet.
    Discover,
    /// The most played songs of related artists.
    Popular,
    /// Lesser-known songs.
    DeepCuts,
}

impl AutoplayMode {
    pub const ALL: [AutoplayMode; 5] = [
        AutoplayMode::Balanced,
        AutoplayMode::Familiar,
        AutoplayMode::Discover,
        AutoplayMode::Popular,
        AutoplayMode::DeepCuts,
    ];

    /// YouTube Music radio tuned for this mode, seeded by `seed`: the queue
    /// chips ("Popular", "Discover", "Deep cuts") of the player are radio
    /// playlists with a fixed prefix in front of the video id (same prefixes in
    /// every language). `None` = the regular radio (Familiar re-ranks it locally).
    pub fn radio_playlist(self, seed: &VideoId) -> Option<PlaylistId> {
        let prefix = match self {
            AutoplayMode::Balanced | AutoplayMode::Familiar => return None,
            AutoplayMode::Popular => "RDATpYv",
            AutoplayMode::Discover => "RDATiXv",
            AutoplayMode::DeepCuts => "RDATpXv",
        };
        Some(PlaylistId::from_browse_id(&format!("{prefix}{}", seed.as_str())))
    }

    pub fn label(self) -> &'static str {
        match self {
            AutoplayMode::Balanced => "Balanced",
            AutoplayMode::Familiar => "Familiar",
            AutoplayMode::Discover => "Discover",
            AutoplayMode::Popular => "Popular",
            AutoplayMode::DeepCuts => "Deep cuts",
        }
    }
}

/// Autoplay recommendation tuning (the "Flow tuner").
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutoplayTuning {
    pub mode: AutoplayMode,
    /// Skip recommendations whose kind is a music video (keep official audio).
    pub songs_only: bool,
}

/// Runtime playback settings. Persisted by the engine; every field has a default
/// so older files keep loading.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlaybackSettings {
    /// Crossfade between consecutive tracks in seconds (0 = off).
    pub crossfade_secs: f32,
    /// Start the next track without any silence (needs the next track preloaded).
    pub gapless: bool,
    /// Attenuate loud tracks to a common loudness (attenuate only).
    pub normalize: bool,
    /// Skip the non-music parts (intros, outros, skits) of music videos using the
    /// community SponsorBlock database.
    pub skip_non_music: bool,
    /// Shuffle avoids playing the same artist twice in a row when possible.
    pub spread_artists: bool,
    /// Prefer Opus streams (better quality at the same size) when available.
    pub prefer_opus: bool,
    /// Look up time-synced lyrics on LRCLIB (sends the song title and artist to lrclib.net).
    pub synced_lyrics: bool,
    pub equalizer: Equalizer,
    /// Slowed + reverb, nightcore or bass boost, on top of the equalizer.
    pub sound: SoundEffect,
    pub autoplay: AutoplayTuning,
}

/// A sound effect on everything that plays.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SoundEffect {
    #[default]
    None,
    /// Slower and lower, with a big reverb.
    SlowedReverb,
    /// Faster and higher.
    Nightcore,
    /// Much more bass.
    BassBoost,
    /// "8D": the song turns slowly around the listener's head (headphones).
    #[serde(rename = "8d")]
    EightD,
    /// Muffled and slowly swaying, as heard from under the water.
    Underwater,
    /// A worn tape: soft highs, a little wobble and crackle.
    LoFi,
    /// Through the small speaker of an old telephone.
    Telephone,
}

impl SoundEffect {
    pub const ALL: [SoundEffect; 8] = [
        Self::None,
        Self::SlowedReverb,
        Self::Nightcore,
        Self::BassBoost,
        Self::EightD,
        Self::Underwater,
        Self::LoFi,
        Self::Telephone,
    ];

    /// Songs last as long as without it.
    pub fn keeps_time(self) -> bool {
        self.speed_permille() == 1_000
    }

    /// A guest of a room may go from this effect to `to`: any that leaves the
    /// speed alone, unless the host slowed or sped up the music for everybody.
    pub fn guest_may_pick(self, to: SoundEffect) -> bool {
        self == to || self.keeps_time() && to.keeps_time()
    }

    /// Playback speed in thousandths (the pitch follows, like a record).
    pub fn speed_permille(self) -> u32 {
        match self {
            Self::SlowedReverb => 850,
            Self::Nightcore => 1_250,
            Self::None | Self::BassBoost | Self::EightD | Self::Underwater | Self::LoFi | Self::Telephone => 1_000,
        }
    }
}

impl Default for PlaybackSettings {
    fn default() -> Self {
        Self {
            crossfade_secs: 0.0,
            gapless: true,
            normalize: true,
            skip_non_music: true,
            spread_artists: true,
            prefer_opus: false,
            synced_lyrics: true,
            equalizer: Equalizer::default(),
            sound: SoundEffect::None,
            autoplay: AutoplayTuning::default(),
        }
    }
}

impl PlaybackSettings {
    /// Settings with every value brought into its valid range.
    pub fn sanitized(mut self) -> Self {
        self.crossfade_secs =
            if self.crossfade_secs.is_finite() { self.crossfade_secs.clamp(0.0, MAX_CROSSFADE_SECS) } else { 0.0 };
        let eq = &mut self.equalizer;
        eq.bands_db = eq.bands_db.map(|g| if g.is_finite() { g.clamp(-EQ_MAX_DB, EQ_MAX_DB) } else { 0.0 });
        eq.preamp_db = if eq.preamp_db.is_finite() { eq.preamp_db.clamp(-EQ_MAX_DB, EQ_MAX_DB) } else { 0.0 };
        if eq.preset != "custom" && eq_preset(&eq.preset).is_none() {
            eq.preset = "flat".into();
        }
        self
    }

    /// Crossfade length in milliseconds.
    pub fn crossfade_ms(&self) -> u64 {
        (self.crossfade_secs.clamp(0.0, MAX_CROSSFADE_SECS) * 1000.0) as u64
    }
}

/// What the audio backend should apply (derived from [`PlaybackSettings`] plus
/// temporary overrides such as the in-game equalizer).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct AudioEffects {
    pub crossfade_ms: u64,
    pub gapless: bool,
    pub equalizer: Equalizer,
    #[serde(default)]
    pub sound: SoundEffect,
}

/// The sleep timer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SleepTimer {
    /// Wall-clock time (ms since the epoch) when playback pauses.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ends_at_ms: Option<u64>,
    /// Pause at the end of the current track instead.
    #[serde(default)]
    pub end_of_track: bool,
}

/// An artist the user never wants to hear.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockedArtist {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<ArtistId>,
    pub name: String,
}

/// A track the user never wants to hear.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockedTrack {
    pub video_id: VideoId,
    pub title: String,
    #[serde(default)]
    pub artist: String,
}

/// What a Block/Unblock command targets.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BlockTarget {
    Artist {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<ArtistId>,
        name: String,
    },
    Track {
        video_id: VideoId,
        #[serde(default)]
        title: String,
        #[serde(default)]
        artist: String,
    },
}

/// Artists and tracks excluded from radio, autoplay and queued collections.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Blocklist {
    pub artists: Vec<BlockedArtist>,
    pub tracks: Vec<BlockedTrack>,
}

/// Upper bound on blocklist entries (keeps the file and lookups small).
pub const MAX_BLOCKLIST_ENTRIES: usize = 2000;

fn same_name(a: &str, b: &str) -> bool {
    a.trim().eq_ignore_ascii_case(b.trim())
}

impl Blocklist {
    pub fn is_empty(&self) -> bool {
        self.artists.is_empty() && self.tracks.is_empty()
    }

    pub fn len(&self) -> usize {
        self.artists.len() + self.tracks.len()
    }

    /// `true` when `track` or one of its artists is blocked.
    pub fn blocks(&self, track: &Track) -> bool {
        if self.tracks.iter().any(|b| b.video_id == track.video_id) {
            return true;
        }
        track.artists.iter().any(|a| {
            self.artists.iter().any(|b| match (&b.id, &a.id) {
                (Some(x), Some(y)) => x == y,
                _ => !b.name.trim().is_empty() && same_name(&b.name, &a.name),
            })
        })
    }

    /// Adds `target`; returns `false` when it was already there or the list is full.
    pub fn add(&mut self, target: BlockTarget) -> bool {
        if self.len() >= MAX_BLOCKLIST_ENTRIES {
            return false;
        }
        match target {
            BlockTarget::Artist { id, name } => {
                let exists = self.artists.iter().any(|b| match (&b.id, &id) {
                    (Some(x), Some(y)) => x == y,
                    _ => same_name(&b.name, &name),
                });
                if exists || (id.is_none() && name.trim().is_empty()) {
                    return false;
                }
                self.artists.push(BlockedArtist { id, name: name.trim().to_owned() });
            }
            BlockTarget::Track { video_id, title, artist } => {
                if video_id.is_empty() || self.tracks.iter().any(|b| b.video_id == video_id) {
                    return false;
                }
                self.tracks.push(BlockedTrack { video_id, title, artist });
            }
        }
        true
    }

    /// Removes `target`; returns `false` when it was not blocked.
    pub fn remove(&mut self, target: &BlockTarget) -> bool {
        let before = self.len();
        match target {
            BlockTarget::Artist { id, name } => self.artists.retain(|b| match (&b.id, id) {
                (Some(x), Some(y)) => x != y,
                _ => !same_name(&b.name, name),
            }),
            BlockTarget::Track { video_id, .. } => self.tracks.retain(|b| &b.video_id != video_id),
        }
        self.len() != before
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::ArtistRef;

    #[test]
    fn autoplay_modes_map_to_radio_chips() {
        let seed = VideoId::from("4D7u5KF7SP8".to_owned());
        let id = |m: AutoplayMode| m.radio_playlist(&seed).map(|p| p.as_str().to_owned());
        assert_eq!(id(AutoplayMode::Balanced), None);
        assert_eq!(id(AutoplayMode::Familiar), None);
        // Taken from a real `next` response (fixture next.json of gengfi-innertube).
        assert_eq!(id(AutoplayMode::Popular).as_deref(), Some("RDATpYv4D7u5KF7SP8"));
        assert_eq!(id(AutoplayMode::Discover).as_deref(), Some("RDATiXv4D7u5KF7SP8"));
        assert_eq!(id(AutoplayMode::DeepCuts).as_deref(), Some("RDATpXv4D7u5KF7SP8"));
    }

    fn track(id: &str, artist: &str, artist_id: Option<&str>) -> Track {
        Track {
            video_id: id.into(),
            title: format!("song {id}"),
            artists: vec![ArtistRef { name: artist.into(), id: artist_id.map(Into::into) }],
            ..Default::default()
        }
    }

    #[test]
    fn blocklist_matches_by_id_name_and_track() {
        let mut b = Blocklist::default();
        assert!(b.add(BlockTarget::Artist { id: Some("UC1".into()), name: "Band".into() }));
        assert!(!b.add(BlockTarget::Artist { id: Some("UC1".into()), name: "Band".into() }));
        assert!(b.add(BlockTarget::Artist { id: None, name: "Solo Act".into() }));
        assert!(b.add(BlockTarget::Track { video_id: "v9".into(), title: "x".into(), artist: String::new() }));
        assert!(b.blocks(&track("v1", "Other name", Some("UC1"))));
        assert!(b.blocks(&track("v2", "  solo act ", None)));
        assert!(b.blocks(&track("v9", "Anyone", None)));
        assert!(!b.blocks(&track("v3", "Band", Some("UC2"))), "same name, different artist id");
        assert!(b.remove(&BlockTarget::Artist { id: None, name: "SOLO ACT".into() }));
        assert!(!b.blocks(&track("v2", "Solo Act", None)));
        assert_eq!(b.len(), 2);
    }

    #[test]
    fn settings_defaults_and_sanitize() {
        let s: PlaybackSettings =
            serde_json::from_str(r#"{"crossfade_secs": 99, "equalizer": {"preset": "nope"}}"#).unwrap();
        let s = s.sanitized();
        assert_eq!(s.crossfade_secs, MAX_CROSSFADE_SECS);
        assert_eq!(s.equalizer.preset, "flat");
        assert!(s.gapless && s.normalize && s.skip_non_music);
        assert_eq!(s.crossfade_ms(), 12_000);
    }

    #[test]
    fn equalizer_presets() {
        assert!(!Equalizer::default().is_active());
        let comp = Equalizer::from_preset("competitive");
        assert!(comp.is_active());
        assert_eq!(comp.effective_bands()[6], -8.0);
        let custom = Equalizer { enabled: true, preset: "custom".into(), bands_db: [40.0; 10], preamp_db: 0.0 };
        assert_eq!(custom.effective_bands()[0], EQ_MAX_DB);
        assert!(EQ_PRESETS.iter().all(|p| p.bands_db.iter().all(|g| g.abs() <= EQ_MAX_DB)));
    }
}
