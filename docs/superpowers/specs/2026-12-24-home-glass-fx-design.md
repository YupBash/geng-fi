# Home shortcuts, pins, Glass look, three sound effects

Asked for on 2026-12-24: take the best ideas of Rustify (Davidonchik) without its look,
add effects, and make the app prettier, livelier and handier.

**Goals.** Start one's own music in one click; keep favourites in sight; a look worth
showing; small animations that answer the user. Desktop first; the effects also reach Android.

**Never.** No code, font or image from Rustify. No constant blur, no work while the window is
hidden, nothing that costs a game its frames. True black stays the default. "Animations: off"
turns every new movement off.

**Approaches.** A: its ideas in Geng-fi's own style (picked, by the user). B: a full glass
redesign: heavier, a copy. C: effects only (picked too, part of A).

**Decisions**
- *Places* (`places.rs`): an album, playlist or artist with its name and picture, kept in
  `gui.toml` (this computer only). Recent ones are remembered when **played**, newest first,
  12 at most; 6 show on Home under a greeting. "Remove from Home" is in their menu.
- *Pins*: in the menu of every card and tile, a button on the pages. They show in the sidebar under
  Library, 20 at most. Ctrl+1 … Ctrl+9 plays them. Diagnostics moves to Settings > Service.
- *Glass*: a switch in Settings > Appearance. The cover, shrunk to 48 px and blurred once by
  the loader thread, is stretched behind the window; panels are rounded cards on it. Songs
  cross-fade. Colors are capped so text keeps a 4.5:1 contrast whatever the cover.
- *Effects*: Underwater, Lo-fi, Telephone, in the decoder thread like the others.
- *Life*: cards zoom gently under the pointer and their play button pops; hearts fly when a
  song is liked; the cover of Now playing glows and breathes to the beat.
