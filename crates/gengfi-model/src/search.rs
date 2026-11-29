//! Search requests and results.

use crate::media::MediaItem;
use serde::{Deserialize, Serialize};

/// Search scope/filter. `All` mirrors the YouTube Music search page (top result +
/// one shelf per type); the other filters return a single paginated list.
/// `YoutubeVideos` searches the regular YouTube catalog (WEB client), which is
/// useful for covers, live sets, mixes and anything absent from the music catalog.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SearchFilter {
    #[default]
    All,
    Songs,
    Videos,
    Albums,
    Artists,
    CommunityPlaylists,
    FeaturedPlaylists,
    Podcasts,
    Episodes,
    Profiles,
    YoutubeVideos,
}

impl SearchFilter {
    pub const ALL: [SearchFilter; 11] = [
        SearchFilter::All,
        SearchFilter::Songs,
        SearchFilter::Videos,
        SearchFilter::Albums,
        SearchFilter::Artists,
        SearchFilter::CommunityPlaylists,
        SearchFilter::FeaturedPlaylists,
        SearchFilter::Podcasts,
        SearchFilter::Episodes,
        SearchFilter::Profiles,
        SearchFilter::YoutubeVideos,
    ];

    /// Stable machine name (same as the serde representation).
    pub fn as_str(self) -> &'static str {
        match self {
            SearchFilter::All => "all",
            SearchFilter::Songs => "songs",
            SearchFilter::Videos => "videos",
            SearchFilter::Albums => "albums",
            SearchFilter::Artists => "artists",
            SearchFilter::CommunityPlaylists => "community_playlists",
            SearchFilter::FeaturedPlaylists => "featured_playlists",
            SearchFilter::Podcasts => "podcasts",
            SearchFilter::Episodes => "episodes",
            SearchFilter::Profiles => "profiles",
            SearchFilter::YoutubeVideos => "youtube_videos",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|f| f.as_str().eq_ignore_ascii_case(s))
    }

    /// Short English label for UIs.
    pub fn label(self) -> &'static str {
        match self {
            SearchFilter::All => "All",
            SearchFilter::Songs => "Songs",
            SearchFilter::Videos => "Videos",
            SearchFilter::Albums => "Albums",
            SearchFilter::Artists => "Artists",
            SearchFilter::CommunityPlaylists => "Community playlists",
            SearchFilter::FeaturedPlaylists => "Featured playlists",
            SearchFilter::Podcasts => "Podcasts",
            SearchFilter::Episodes => "Episodes",
            SearchFilter::Profiles => "Profiles",
            SearchFilter::YoutubeVideos => "YouTube",
        }
    }
}

/// One titled group of results ("Songs", "Albums", ...). Titles are localized by
/// YouTube; `kind` is the locale-independent classification when it can be inferred.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SearchSection {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<SearchFilter>,
    pub items: Vec<MediaItem>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SearchResults {
    pub query: String,
    pub filter: SearchFilter,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top_result: Option<MediaItem>,
    pub sections: Vec<SearchSection>,
    /// Present for filtered searches that have more pages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continuation: Option<String>,
    /// "Did you mean" / "Showing results for" correction, if YouTube applied one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub corrected_query: Option<String>,
}

impl SearchResults {
    /// Total number of items across all sections (+ top result).
    pub fn item_count(&self) -> usize {
        self.sections.iter().map(|s| s.items.len()).sum::<usize>() + usize::from(self.top_result.is_some())
    }
}

/// Autocomplete entry.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SearchSuggestion {
    /// Full suggested query text.
    pub text: String,
    /// `true` when the suggestion comes from the user's own search history.
    #[serde(default)]
    pub from_history: bool,
    /// Rich suggestion (YouTube Music sometimes suggests a concrete song/artist).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<MediaItem>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_names_roundtrip() {
        for f in SearchFilter::ALL {
            assert_eq!(SearchFilter::parse(f.as_str()), Some(f));
            let json = serde_json::to_string(&f).unwrap();
            assert_eq!(json, format!("\"{}\"", f.as_str()));
        }
    }
}
