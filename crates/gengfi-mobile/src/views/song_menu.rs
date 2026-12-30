//! What can be done with a song: its menu, in a sheet from the bottom.

use super::{artists, text_line};
use crate::app::{DIM, DetailKey, MobileApp, Screen, TEXT, accent};
use crate::i18n::tr;
use crate::icons::{self, Icon};
use egui::{Color32, Painter, Pos2, Rect, Sense, Stroke, Ui, pos2, vec2};
use gengfi_model::service::PlaylistItemRef;
use gengfi_model::{AlbumId, ArtistId, BlockTarget, Command, EnqueuePosition, PlaylistId, Track};

/// The heights of the song shown at the top, and of a line.
const HEAD: f32 = 70.0;
const LINE: f32 = 54.0;

enum Entry {
    /// The song of a link: not in any list to be tapped in.
    Play,
    /// To the host of the room this phone is in.
    Propose,
    Next,
    Queue,
    Like,
    Radio,
    AddTo,
    /// Out of the user's playlist on screen.
    Remove(PlaylistId, PlaylistItemRef),
    Album(AlbumId, String),
    Artist(ArtistId, String),
    Dislike,
    /// Never again in radio, autoplay and playlists.
    Block(BlockTarget),
}

/// What `track` offers. A file of the phone is not on YouTube Music: it can
/// only go to the queue.
fn entries(app: &MobileApp, track: &Track) -> Vec<Entry> {
    // In a friend's room, what plays is theirs to choose.
    let follows = app.follows_friend();
    let mut all = if follows { Vec::new() } else { vec![Entry::Next, Entry::Queue] };
    if app.room.can_propose() && !track.video_id.is_local() {
        all.insert(0, Entry::Propose);
    }
    if !follows && app.shared.as_ref() == Some(&track.video_id) {
        all.insert(0, Entry::Play);
    }
    if track.video_id.is_local() {
        return all;
    }
    all.push(Entry::Like);
    if !follows {
        all.push(Entry::Radio);
    }
    all.push(Entry::AddTo);
    if let Screen::Detail(DetailKey::Playlist(id)) = app.screen()
        && let Some(set_video_id) = &track.set_video_id
        && app.can_edit(id)
    {
        let item = PlaylistItemRef { video_id: track.video_id.clone(), set_video_id: set_video_id.clone() };
        all.push(Entry::Remove(id.clone(), item));
    }
    if let Some(album) = &track.album
        && let Some(id) = &album.id
    {
        all.push(Entry::Album(id.clone(), album.name.clone()));
    }
    all.extend(track.artists.iter().filter_map(|a| Some(Entry::Artist(a.id.clone()?, a.name.clone()))).take(3));
    all.push(Entry::Dislike);
    if follows {
        return all;
    }
    all.push(Entry::Block(BlockTarget::Track {
        video_id: track.video_id.clone(),
        title: track.title.clone(),
        artist: artists(track),
    }));
    if let Some(artist) = track.artists.first() {
        all.push(Entry::Block(BlockTarget::Artist { id: artist.id.clone(), name: artist.name.clone() }));
    }
    all
}

/// The height of the sheet, its handle included.
pub fn height(app: &MobileApp, track: &Track) -> f32 {
    26.0 + HEAD + LINE * entries(app, track).len() as f32 + 20.0
}

/// The menu; true once something was chosen.
pub fn body(ui: &mut Ui, app: &mut MobileApp, track: &Track) -> bool {
    ui.spacing_mut().item_spacing.y = 0.0;
    let width = ui.available_width();
    let (head, _) = ui.allocate_exact_size(vec2(width, HEAD), Sense::hover());
    let art = Rect::from_min_size(head.min + vec2(24.0, 4.0), vec2(48.0, 48.0));
    app.art.paint(ui, &app.net, art, &track.thumbnails, super::SMALL);
    let x = art.max.x + 14.0;
    let room = head.max.x - x - 24.0;
    text_line(ui, pos2(x, art.min.y + 4.0), &track.title, 16.5, TEXT, room);
    text_line(ui, pos2(x, art.min.y + 27.0), &artists(track), 13.5, DIM, room);
    let mut chosen = false;
    for entry in entries(app, track) {
        let (rect, r) = ui.allocate_exact_size(vec2(width, LINE), Sense::click());
        if r.is_pointer_button_down_on() {
            ui.painter().rect_filled(rect, 0.0, super::PRESSED);
        }
        let at = pos2(rect.min.x + 44.0, rect.center().y);
        let icon = |icon, color| icons::paint(ui.painter(), Rect::from_center_size(at, vec2(26.0, 26.0)), icon, color);
        let label = match &entry {
            Entry::Play => {
                icon(Icon::Play, TEXT);
                tr("Play").to_owned()
            }
            Entry::Propose => {
                icon(Icon::Headphones, TEXT);
                tr("Propose to the room").to_owned()
            }
            Entry::Next => {
                icon(Icon::Next, TEXT);
                tr("Play next").to_owned()
            }
            Entry::Queue => {
                icon(Icon::Queue, TEXT);
                tr("Add to queue").to_owned()
            }
            Entry::Like if app.liked(track) => {
                icon(Icon::HeartFilled, accent());
                tr("Remove from liked songs").to_owned()
            }
            Entry::Like => {
                icon(Icon::Heart, TEXT);
                tr("Add to liked songs").to_owned()
            }
            Entry::Radio => {
                icon(Icon::Visualizer, TEXT);
                tr("Start radio").to_owned()
            }
            Entry::AddTo => {
                icon(Icon::Library, TEXT);
                tr("Add to a playlist").to_owned()
            }
            Entry::Remove(..) => {
                icon(Icon::Close, TEXT);
                tr("Remove from this playlist").to_owned()
            }
            Entry::Album(_, name) => {
                disc(ui.painter(), at);
                tr("Go to album: {name}").replace("{name}", name)
            }
            Entry::Artist(_, name) => {
                person(ui.painter(), at);
                tr("Go to artist: {name}").replace("{name}", name)
            }
            Entry::Dislike => {
                let on = app.disliked(track);
                icon(Icon::Heart, if on { accent() } else { TEXT });
                strike(ui.painter(), at, if on { accent() } else { TEXT });
                if on { tr("Take the dislike back") } else { tr("Dislike") }.to_owned()
            }
            Entry::Block(target) => {
                ui.painter().circle_stroke(at, 9.0, pen());
                let across = vec2(6.4, -6.4);
                ui.painter().line_segment([at - across, at + across], pen());
                match target {
                    BlockTarget::Artist { name, .. } => tr("Never play {name}").replace("{name}", name),
                    BlockTarget::Track { .. } => tr("Never play this song").to_owned(),
                }
            }
        };
        text_line(ui, pos2(rect.min.x + 86.0, at.y - 10.0), &label, 16.0, TEXT, rect.width() - 110.0);
        if r.clicked() {
            // Choosing a playlist takes this sheet's place.
            chosen = !matches!(entry, Entry::AddTo) || !app.signed_in();
            act(app, track, entry);
        }
    }
    chosen
}

fn act(app: &mut MobileApp, track: &Track, entry: Entry) {
    let enqueue = |position| Command::Enqueue { tracks: vec![track.clone()], position };
    match entry {
        Entry::Play => {
            app.command(Command::PlayTracks { tracks: vec![track.clone()], start_index: 0, origin_title: None })
        }
        Entry::Propose => app.propose(track),
        Entry::Next => {
            let playing = app.current().is_some();
            app.command(enqueue(EnqueuePosition::Next));
            app.toast(if playing { tr("Plays after this song") } else { tr("Added to the queue") });
        }
        Entry::Queue => {
            app.command(enqueue(EnqueuePosition::Added));
            app.toast(tr("Added to the queue"));
        }
        Entry::Like => app.toggle_like(track),
        Entry::Radio => app.command(Command::StartRadio { video_id: track.video_id.clone() }),
        Entry::AddTo => app.choose_playlist(track),
        Entry::Remove(playlist, item) => app.remove_song(&playlist, item),
        Entry::Album(id, _) => app.go(Screen::Detail(DetailKey::Album(id))),
        Entry::Artist(id, _) => app.go(Screen::Detail(DetailKey::Artist(id))),
        Entry::Dislike => app.toggle_dislike(track),
        Entry::Block(target) => {
            app.command(Command::Block { target });
            app.toast(tr("Blocked. To undo it: More, then Blocked."));
        }
    }
}

/// A line across an icon: not that.
fn strike(p: &Painter, c: Pos2, color: Color32) {
    let across = vec2(10.0, -10.0);
    p.line_segment([c - across, c + across], Stroke::new(1.6, color));
}

/// The line of what the icon fonts lack: a disc, a person.
fn pen() -> Stroke {
    Stroke::new(1.6, TEXT)
}

fn disc(p: &Painter, c: Pos2) {
    p.circle_stroke(c, 10.0, pen());
    p.circle_stroke(c, 3.0, pen());
}

fn person(p: &Painter, c: Pos2) {
    p.circle_stroke(c - vec2(0.0, 5.0), 4.5, pen());
    let shoulder = |i: u8| {
        let (sin, cos) = (std::f32::consts::PI * f32::from(i) / 16.0).sin_cos();
        c + vec2(-9.0 * cos, 10.0 - 7.0 * sin)
    };
    p.add(egui::Shape::closed_line((0..=16).map(shoulder).collect(), pen()));
}
