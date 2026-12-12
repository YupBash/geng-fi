//! Flattened "what is playing" view shared by the built-in extensions, plus the
//! `{placeholder}` template renderer used by now-playing files and hook args.

use gengfi_model::time::format_duration_ms;
use gengfi_model::{Event, LikeStatus, PlaybackStatus, PlayerSnapshot, QueueItem};
use serde::Serialize;

/// Player state relevant to scripts, hooks and stream overlays.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct NowInfo {
    /// `stopped`, `loading`, `buffering`, `playing` or `paused`.
    pub status: &'static str,
    pub title: String,
    /// All artists joined with ", ".
    pub artist: String,
    pub artists: Vec<String>,
    pub album: String,
    pub video_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(skip)]
    pub position_ms: u64,
    #[serde(skip)]
    pub volume: u8,
    #[serde(skip)]
    pub muted: bool,
    pub liked: bool,
    /// `https://music.youtube.com/watch?v=<id>` or empty.
    pub url: String,
    /// Best thumbnail URL around 544 px, or empty.
    pub thumbnail: String,
    /// Sound effect on the music (nightcore also plays it faster).
    #[serde(skip)]
    pub sound: gengfi_model::settings::SoundEffect,
}

impl NowInfo {
    /// Builds the view from a snapshot (position interpolated to now).
    pub fn from_snapshot(snapshot: &PlayerSnapshot) -> NowInfo {
        let mut info = NowInfo {
            status: status_name(snapshot.status),
            position_ms: snapshot.position_at(gengfi_model::time::now_ms()),
            volume: snapshot.volume,
            muted: snapshot.muted,
            duration_ms: snapshot.duration_ms,
            sound: snapshot.settings.sound,
            ..NowInfo::default()
        };
        if let Some(item) = &snapshot.current {
            info.set_item(item);
            info.duration_ms = snapshot.duration_ms.or(item.track.duration_ms);
        }
        info
    }

    /// Builds the view from the host snapshot, corrected with the data carried
    /// by `event` (the snapshot may lag behind the event being handled).
    pub fn from_event(snapshot: &PlayerSnapshot, event: &Event) -> NowInfo {
        match event {
            Event::Snapshot { snapshot } => NowInfo::from_snapshot(snapshot),
            Event::TrackChanged { item, .. } => {
                let mut info = NowInfo::from_snapshot(snapshot);
                match item {
                    Some(item) => {
                        let changed = info.video_id != item.track.video_id.as_str();
                        info.set_item(item);
                        if changed {
                            info.position_ms = 0;
                            info.duration_ms = item.track.duration_ms;
                        }
                    }
                    None => info.clear_track(),
                }
                info
            }
            Event::StatusChanged { status } => {
                NowInfo { status: status_name(*status), ..NowInfo::from_snapshot(snapshot) }
            }
            Event::VolumeChanged { volume, muted } => {
                NowInfo { volume: *volume, muted: *muted, ..NowInfo::from_snapshot(snapshot) }
            }
            Event::Position { position_ms, duration_ms } => {
                let mut info = NowInfo::from_snapshot(snapshot);
                info.position_ms = *position_ms;
                if duration_ms.is_some() {
                    info.duration_ms = *duration_ms;
                }
                info
            }
            Event::LikeChanged { video_id, status } => {
                let mut info = NowInfo::from_snapshot(snapshot);
                if info.video_id == video_id.as_str() {
                    info.liked = *status == LikeStatus::Like;
                }
                info
            }
            _ => NowInfo::from_snapshot(snapshot),
        }
    }

    /// `true` when a track is loaded.
    pub fn has_track(&self) -> bool {
        !self.video_id.is_empty()
    }

    fn set_item(&mut self, item: &QueueItem) {
        let track = &item.track;
        self.title = track.title.clone();
        self.artists = track.artists.iter().map(|a| a.name.clone()).collect();
        self.artist = track.artist_line();
        self.album = track.album.as_ref().map(|a| a.name.clone()).unwrap_or_default();
        self.video_id = track.video_id.as_str().to_owned();
        self.liked = track.like_status == Some(LikeStatus::Like);
        self.url = format!("https://music.youtube.com/watch?v={}", self.video_id);
        self.thumbnail = track.thumbnail(544).map(|t| t.url.clone()).unwrap_or_default();
    }

    fn clear_track(&mut self) {
        *self = NowInfo {
            status: self.status,
            volume: self.volume,
            muted: self.muted,
            sound: self.sound,
            ..NowInfo::default()
        };
    }

    /// Value of a template placeholder (`None` for unknown names).
    pub fn placeholder(&self, name: &str) -> Option<String> {
        Some(match name {
            "title" => self.title.clone(),
            "artist" | "artists" => self.artist.clone(),
            "album" => self.album.clone(),
            "status" => self.status.to_owned(),
            "video_id" => self.video_id.clone(),
            "url" => self.url.clone(),
            "duration" => self.duration_ms.map(format_duration_ms).unwrap_or_default(),
            "duration_ms" => self.duration_ms.map(|d| d.to_string()).unwrap_or_default(),
            "position" => format_duration_ms(self.position_ms),
            "position_ms" => self.position_ms.to_string(),
            "volume" => self.volume.to_string(),
            "muted" => self.muted.to_string(),
            "liked" => self.liked.to_string(),
            "thumbnail" => self.thumbnail.clone(),
            _ => return None,
        })
    }

    /// Expands `{name}` placeholders. Unknown placeholders and unbalanced braces
    /// are kept verbatim; `{{` and `}}` produce literal braces.
    pub fn render(&self, template: &str) -> String {
        let mut out = String::with_capacity(template.len() + 32);
        let mut rest = template;
        while let Some(pos) = rest.find(['{', '}']) {
            out.push_str(&rest[..pos]);
            let tail = &rest[pos..];
            if tail.starts_with("{{") || tail.starts_with("}}") {
                out.push_str(&tail[..1]);
                rest = &tail[2..];
                continue;
            }
            if let Some(after) = tail.strip_prefix('}') {
                out.push('}');
                rest = after;
                continue;
            }
            match tail[1..].find('}') {
                Some(end) => {
                    let name = &tail[1..=end];
                    match self.placeholder(name) {
                        Some(value) => out.push_str(&value),
                        None => out.push_str(&tail[..end + 2]),
                    }
                    rest = &tail[end + 2..];
                }
                None => {
                    out.push_str(tail);
                    rest = "";
                }
            }
        }
        out.push_str(rest);
        out
    }
}

/// Stable lower-case name of a playback status.
pub fn status_name(status: PlaybackStatus) -> &'static str {
    match status {
        PlaybackStatus::Stopped => "stopped",
        PlaybackStatus::Loading => "loading",
        PlaybackStatus::Buffering => "buffering",
        PlaybackStatus::Playing => "playing",
        PlaybackStatus::Paused => "paused",
    }
}

/// Local wall-clock time (used by scripts, e.g. "lower the volume at night").
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LocalTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    /// 0 = Sunday ... 6 = Saturday.
    pub weekday: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

/// Current local time.
#[cfg(windows)]
pub fn local_time() -> LocalTime {
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;
    // SAFETY: GetLocalTime only writes into the provided, properly sized struct.
    let st = unsafe {
        let mut st = std::mem::zeroed();
        GetLocalTime(&mut st);
        st
    };
    let small = |v: u16| u8::try_from(v).unwrap_or(0);
    LocalTime {
        year: st.wYear,
        month: small(st.wMonth),
        day: small(st.wDay),
        weekday: small(st.wDayOfWeek),
        hour: small(st.wHour),
        minute: small(st.wMinute),
        second: small(st.wSecond),
    }
}

/// Current time (UTC: no portable local-time source without extra crates).
#[cfg(not(windows))]
pub fn local_time() -> LocalTime {
    let secs = gengfi_model::time::now_secs();
    let days = secs / 86_400;
    let rem = secs % 86_400;
    LocalTime {
        weekday: u8::try_from((days + 4) % 7).unwrap_or(0),
        hour: u8::try_from(rem / 3600).unwrap_or(0),
        minute: u8::try_from(rem % 3600 / 60).unwrap_or(0),
        second: u8::try_from(rem % 60).unwrap_or(0),
        ..LocalTime::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gengfi_plugin::testing::sample_track;

    fn playing() -> PlayerSnapshot {
        let mut track = sample_track("vid1", "Song", "Artist");
        track.duration_ms = Some(200_000);
        PlayerSnapshot {
            status: PlaybackStatus::Playing,
            current: Some(QueueItem { id: 1, track, origin: None }),
            volume: 40,
            ..PlayerSnapshot::default()
        }
    }

    #[test]
    fn template_rendering() {
        let info = NowInfo::from_snapshot(&playing());
        assert_eq!(info.render("{artist} - {title}"), "Artist - Song");
        assert_eq!(info.render("{{title}} {nope} {duration} {status}"), "{title} {nope} 3:20 playing");
        assert_eq!(info.render("open { brace"), "open { brace");
        assert_eq!(info.render("close } x {title"), "close } x {title");
        assert_eq!(info.render(""), "");
        assert_eq!(info.url, "https://music.youtube.com/watch?v=vid1");
    }

    #[test]
    fn event_corrections() {
        let snap = playing();
        let stopped = NowInfo::from_event(&snap, &Event::TrackChanged { item: None, index: None });
        assert!(!stopped.has_track());
        assert_eq!(stopped.volume, 40);
        let paused = NowInfo::from_event(&snap, &Event::StatusChanged { status: PlaybackStatus::Paused });
        assert_eq!(paused.status, "paused");
        let liked =
            NowInfo::from_event(&snap, &Event::LikeChanged { video_id: "vid1".into(), status: LikeStatus::Like });
        assert!(liked.liked);
        let item = QueueItem { id: 2, track: sample_track("vid2", "Other", "B"), origin: None };
        let next = NowInfo::from_event(&snap, &Event::TrackChanged { item: Some(item), index: Some(1) });
        assert_eq!((next.title.as_str(), next.position_ms), ("Other", 0));
    }

    #[test]
    fn local_time_is_plausible() {
        let t = local_time();
        assert!(t.hour < 24 && t.minute < 60 && t.weekday < 7);
    }
}
