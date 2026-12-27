//! "Friends can listen along from Discord": while the switch is on and a song
//! plays, a room is open through Cloudflare and the button on the user's
//! profile leads to it. Off, no room is opened, no other program runs, and the
//! button only names the song.

use gengfi_model::api::{RoomHostRequest, RoomRole, RoomStatus};
use gengfi_model::listen::{ListenLink, RoomInvite};
use gengfi_plugin::Host;
use std::time::{Duration, Instant};

/// Paused for this long, the room closes unless someone is in it.
const IDLE: Duration = Duration::from_secs(10 * 60);
/// Delay before asking again for a room that couldn't be opened.
const AGAIN: Duration = Duration::from_secs(60);

/// What happened to the public room.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    None,
    /// The user closed it by hand: they no longer want it.
    ClosedByUser,
}

#[derive(Debug, Default)]
pub struct Share {
    /// We asked for the room, and saw it open.
    open: bool,
    /// Since when nothing plays.
    idle_since: Option<Instant>,
    retry_at: Option<Instant>,
    /// Where the button leads besides the song.
    room: Option<(RoomInvite, String)>,
}

impl Share {
    /// Opens or closes the room. `allowed`: the switch is on and the button can
    /// be seen; `playing`: there is something to listen to.
    pub fn update(&mut self, host: &dyn Host, allowed: bool, playing: bool, name: &str) -> Change {
        if !allowed {
            self.close(host);
            return Change::None;
        }
        let status = host.room_status();
        if status.role == Some(RoomRole::Guest) {
            // Listening to a friend: their music isn't ours to share.
            *self = Self::default();
            return Change::None;
        }
        if status.public {
            self.open = true;
            if playing || !status.members.is_empty() {
                self.idle_since = None;
            } else if self.idle_since.get_or_insert_with(Instant::now).elapsed() >= IDLE {
                self.close(host);
                return Change::None;
            }
            self.show(status);
            return Change::None;
        }
        self.room = None;
        if std::mem::take(&mut self.open) {
            return Change::ClosedByUser;
        }
        if playing && self.retry_at.is_none_or(|t| Instant::now() >= t) {
            let request = RoomHostRequest { name: name.to_owned(), tunnel: true, public: true, ..Default::default() };
            match host.room_host(&request) {
                Ok(status) => {
                    self.open = true;
                    self.idle_since = None;
                    self.show(status);
                }
                Err(e) => {
                    tracing::warn!("discord: can't open a room: {e}");
                    self.retry_at = Some(Instant::now() + AGAIN);
                }
            }
        }
        Change::None
    }

    fn show(&mut self, status: RoomStatus) {
        self.room = status.invite.map(|i| (i, status.host_name));
    }

    pub fn close(&mut self, host: &dyn Host) {
        if self.open {
            host.room_unpublish();
        }
        *self = Self::default();
    }

    /// Where "Listen on Geng-fi" leads for this song; `None` for a file of the
    /// user's own that nobody else could play.
    pub fn link(&self, video_id: &str) -> Option<ListenLink> {
        let song = ListenLink::song(video_id);
        match &self.room {
            Some((invite, host)) => Some(song.unwrap_or_default().with_room(invite.clone(), host)),
            None => song,
        }
    }

    #[cfg(test)]
    pub fn idle_for(&mut self, time: Duration) {
        self.idle_since = Instant::now().checked_sub(time);
    }
}
