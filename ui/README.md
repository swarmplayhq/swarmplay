# SwarmPlay's UI (Slint)

Everything is laid out on a 1920×1080 canvas and scaled by `S.k` (set from Rust on every resize).

| File | What's in it |
|---|---|
| `app.slint` | The window: its background, the order the screens stack in (later = on top) and which one shows. No screen's insides. |
| `state.slint` | `global AppState`: every property Rust sets and every callback it handles. Rust reaches it through `ui.st()` (`ui.st().set_overlay(…)`, `ui.st().on_click(…)`). Screens read it as `AppState.…`. |
| `theme.slint` | Tokens: `Theme` (colours), `Type` (text sizes), `Shape` (margins, corners), `Ring` (the focus ring), `Motion` (durations and curves), `S` (scale), `Icons`, `Zone` (focus zones, mirrored in `src/app.rs`) and the shared structs. |
| `parts.slint` | Pieces several screens draw: the Home hero's layer, a theme's wallpaper. |
| `widgets.slint` | What every screen shares: `ScreenHeader`, `Tabs`, `HintBar`, `EmptyState`, the highlights (`GlideRing`, `GlideRow`, `RowFocus`, `FocusRing`); and small controls (buttons, chips, switches, key caps, covers). |
| `trophy-parts.slint` | A trophy's cup, the count by grade, a progress line (the profile page and the Game Hub). |
| `screens/*.slint` | One file per screen or panel (Home, Library/Store, Game Hub, Settings, Control Center…). |
| `overlay.slint` | The in-game overlay, a window of its own (its globals are a copy: Rust syncs `S`, `Theme`, `Motion`, `FocusPrefs`, `LookPrefs`). |
| `intro.slint`, `onboard.slint`, `downloads.slint`, `library.slint` | The start-up logo, the first-run pages, Downloads, the Library's pickers. |

## One look for every screen

A new screen, list or dialog is put together from these, so what's chosen, what a title looks like and
where the hints are never change from one screen to the next:

- **Text**: a size of `Type` (`title`, `head`, `body`, `label`, `sub`, `hint`, `small`), not one of its own.
- **Title**: `ScreenHeader` (an icon or Back, the name, a line beside it), `Shape.margin` from the sides.
- **Tabs**: `Tabs`, words with a line under the chosen one, L1 and R1 at the sides.
- **Focus**: a tile, card or button has a `FocusRing` (thin, white, a gap round the item); a row in a
  list has a `RowFocus` (an outline and a light fill). Bigger focus highlight reaches both through `Ring`.
  One highlight travels: a `GlideRing` for tiles and buttons, a `GlideRow` for a list (the rows only draw their hover);
  `FocusRing` is for what stands alone.
  Keep where it was in a property while the focus is elsewhere, so it fades in place.
- **Surfaces**: menus, cards and dialogs over a screen are `Theme.sheet` with a `Theme.sheet-line` round them.
  What sits straight on the art (a button, a chip, a card) is `Theme.glass` with a `Theme.glass-line`, and the line
  between a list's rows is `Theme.hair`: High contrast makes the first ones solid and all the lines clear. A surface
  with a colour of its own asks `LookPrefs.contrast`.
- **Bold text** is a font family (`LookPrefs.font`), each weight a step heavier: leave `font-family` alone and a text follows.
- **Hints**: `HintBar`, bottom right, no box. Only keys that do something there.
- **Controller buttons**: named the PlayStation way everywhere (`"✕"`, `"L1"`, `"☰"`, `"Guide"`, `"Create"`): `KeyCap` and
  `HintBar` show the ones of the controller in hand (`Pads.key`). A sentence that names one has two texts,
  chosen with `Pads.xbox` (Slint) or `pad_kind::pick` (Rust).

Settings is a table in `src/settings.rs`: `SECTIONS` (the first page, in order), `PAGES` (a section's pages,
its left column when it has more than one) and `place(id)`, which page a row is on. A row that `place`
doesn't name stays beside the one built before it.

## Motion

Every `animate` uses the `Motion` tokens, so all screens move alike and Settings → Accessibility →
Reduce motion (`Motion.k = 0`) reaches all of them:

```slint
animate opacity { duration: Motion.short; easing: Motion.standard; }
animate x { duration: Motion.long; easing: Motion.glide; }   // a highlight gliding along a row
animate width { duration: Motion.page; easing: Motion.spring; } // a tile growing as it takes focus
```

Durations: `micro` 120 · `short` 180 · `base` 240 · `medium` 300 · `long` 420 · `page` 560 · `slow` 900 ms, and
`step` (30 ms) for staggered lists. Curves: `standard` (nearly everything), `glide`, `pop` (arrivals),
`spring`, `exit` (leaving). Don't write raw milliseconds in a new `animate`.

A panel that opens and closes follows the existing pattern: `property <bool> entered; init => { entered = true; }`
and `on: entered && AppState.closing != <its Overlay number>`. Leaving is Rust's (src/flow.rs): `back_soft`
(Back), `leave_for(then)` (something on it was chosen: it goes, then `then`) and `leave_all` (down to Home,
`all-leaving`) set `closing`, wait as long as `Motion.k` says, then close it. What's pressed meanwhile waits
for it. Plain `back` closes in one frame: only for what isn't seen.

The same kind of move looks the same everywhere:

- **Into a page** (the Store, a library, Settings, Downloads, the Hub…): it fades in (`base`) from 98.5% to
  its size (`long`, `glide`), and out the same way.
- **On down a page** (the Hub from Home's cards): it rises from below, and goes back down.
- **A panel** slides from its side; **a menu or a card** rises a little where it was called from.
- **Into a game**: its art grows out of its tile (`LaunchSplash`), stays behind the game (`launch-cover`), and
  goes back into the tile as SwarmPlay returns, with Home closing in around it in 0.4 s (`back-in`).

## Checking a change

`scripts/check.sh` builds, tests and shoots every screen. `UI_MATRIX_STEPS=00-boot,01-home` runs only
those steps; `UI_MATRIX_VIDEO=1` also records the run (`run.mp4`) and logs frame times
(`SWARMPLAY_FRAME_STATS=1`, in `launcher.log`). `SWARMPLAY_SLOW_MOTION=4` makes every move four times as
long, to look at one frame by frame.
