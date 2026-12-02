# SwarmPlay's UI (Slint)

Everything is laid out on a 1920×1080 canvas and scaled by `S.k` (set from Rust on every resize).

| File | What's in it |
|---|---|
| `app.slint` | The window: its background, the order the screens stack in (later = on top) and which one shows. No screen's insides. |
| `state.slint` | `global AppState`: every property Rust sets and every callback it handles. Rust reaches it through `ui.st()` (`ui.st().set_overlay(…)`, `ui.st().on_click(…)`). Screens read it as `AppState.…`. |
| `theme.slint` | Tokens: `Theme` (colours), `Motion` (durations and curves), `S` (scale), `Icons`, `Zone` (focus zones, mirrored in `src/app.rs`) and the shared structs. |
| `parts.slint` | Pieces several screens draw: the Home hero's layer, a theme's wallpaper. |
| `widgets.slint` | Small controls: buttons, chips, the focus ring, switches, key caps, covers. |
| `screens/*.slint` | One file per screen or panel (Home, Library/Store, Game Hub, Settings, Control Center…). |
| `overlay.slint` | The in-game overlay, a window of its own (its globals are a copy: Rust syncs `S`, `Theme`, `Motion`). |
| `intro.slint`, `onboard.slint`, `downloads.slint`, `library.slint` | The start-up logo, the first-run pages, Downloads, the Library's pickers. |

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
and `on: entered && AppState.closing != <its Overlay number>`; Rust's `back_soft` sets `closing` for the
fade out.

## Checking a change

`scripts/check.sh` builds, tests and shoots every screen. `UI_MATRIX_STEPS=00-boot,01-home` runs only
those steps; `UI_MATRIX_VIDEO=1` also records the run (`run.mp4`) and logs frame times
(`SWARMPLAY_FRAME_STATS=1`, in `launcher.log`).
