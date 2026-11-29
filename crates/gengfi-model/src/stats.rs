//! Local listening statistics ("your year in music", all year round). Plays are
//! recorded on this PC only; nothing is uploaded.

use crate::ids::{ArtistId, VideoId};
use serde::{Deserialize, Serialize};

/// One finished play, as stored in the local listening log.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ListenRecord {
    /// When the play started (ms since the epoch, UTC).
    pub at_ms: u64,
    pub video_id: VideoId,
    pub title: String,
    #[serde(default)]
    pub artists: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub artist_ids: Vec<Option<ArtistId>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub album: Option<String>,
    /// Time actually listened, in ms.
    pub played_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// Game running while this was playing (from the game companion).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game: Option<String>,
    /// Small artwork URL, for the stats screen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<String>,
    /// Local UTC offset in minutes at the time of the play (for hour-of-day charts).
    #[serde(default)]
    pub utc_offset_min: i32,
}

/// Period covered by a [`StatsReport`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StatsRange {
    Week,
    #[default]
    Month,
    Year,
    All,
}

impl StatsRange {
    pub const ALL: [StatsRange; 4] = [StatsRange::Week, StatsRange::Month, StatsRange::Year, StatsRange::All];

    pub fn as_str(self) -> &'static str {
        match self {
            StatsRange::Week => "week",
            StatsRange::Month => "month",
            StatsRange::Year => "year",
            StatsRange::All => "all",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        StatsRange::ALL.into_iter().find(|r| r.as_str().eq_ignore_ascii_case(s.trim()))
    }

    pub fn label(self) -> &'static str {
        match self {
            StatsRange::Week => "Last 7 days",
            StatsRange::Month => "Last 30 days",
            StatsRange::Year => "Last 12 months",
            StatsRange::All => "All time",
        }
    }

    /// Length of the range in days (`None` = unbounded).
    pub fn days(self) -> Option<u64> {
        match self {
            StatsRange::Week => Some(7),
            StatsRange::Month => Some(30),
            StatsRange::Year => Some(365),
            StatsRange::All => None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TopTrack {
    pub video_id: VideoId,
    pub title: String,
    pub artist: String,
    pub plays: u32,
    pub played_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TopArtist {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<ArtistId>,
    pub plays: u32,
    pub played_ms: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GameStats {
    pub game: String,
    pub played_ms: u64,
    pub plays: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top_artist: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top_track: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DayStats {
    /// Local date, `YYYY-MM-DD`.
    pub date: String,
    pub played_ms: u64,
}

/// Aggregated statistics for a period.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StatsReport {
    pub range: StatsRange,
    pub total_played_ms: u64,
    pub plays: u32,
    pub distinct_tracks: u32,
    pub distinct_artists: u32,
    pub top_tracks: Vec<TopTrack>,
    pub top_artists: Vec<TopArtist>,
    /// Listening time per local hour of day (index 0 = midnight).
    pub by_hour_ms: Vec<u64>,
    /// Listening time per local day, oldest first (only days with plays).
    pub by_day: Vec<DayStats>,
    pub by_game: Vec<GameStats>,
    /// First recorded play overall (ms since the epoch).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_play_ms: Option<u64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_parse() {
        for r in StatsRange::ALL {
            assert_eq!(StatsRange::parse(r.as_str()), Some(r));
        }
        assert_eq!(StatsRange::parse(" WEEK "), Some(StatsRange::Week));
        assert_eq!(StatsRange::parse("decade"), None);
    }
}
