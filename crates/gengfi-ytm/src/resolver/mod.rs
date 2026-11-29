//! Stream resolvers: native InnerTube player clients, the yt-dlp fallback and the
//! chain combining them.

pub mod chain;
pub mod native;
pub mod player;
pub mod ytdlp;

pub use chain::ChainResolver;
pub use native::{NativeResolver, PlayerClientSpec};
pub use ytdlp::{YtDlpResolver, locate_ytdlp};
