# Frame generation

SwarmPlay's own frame generation: between two frames a game draws, the graphics card makes the
ones in the middle, so a game running at 30 fps shows 60. It needs nothing else installed (no
Lossless Scaling, no lsfg-vk) and copies nothing from them.

## How it fits together

| Part | Where |
|---|---|
| The Vulkan layer, loaded into the game | `framegen/` (its own crate, a `.so`) |
| How many frames, and which moments (tested against a simulated game and screen) | `framegen/src/pace.rs` |
| The shaders (WGSL, compiled to SPIR-V by naga in `framegen/build.rs`) | `framegen/shaders/` |
| Putting the layer in place, turning it on for a game, its config file | `src/framegen.rs` |
| Settings → Screen and video; PS in a game → Frames (a card with every choice, the frame limit and the upscaling too) | `src/overlay_ui.rs`, `src/settings.rs`, `ui/overlay.slint` |

- The layer is **embedded in the `swarmplay` binary** (`build.rs`), because self-update replaces only
  that file. It's written to `~/.local/share/swarmplay/framegen/` when a game starts.
- Its manifest goes in `~/.local/share/vulkan/implicit_layer.d/` (where Proton's container also
  looks) with an `enable_environment`: it's inert in every program SwarmPlay didn't start.
- It reads `~/.config/swarmplay/framegen.conf` again when it changes, as MangoHud does with its own,
  so the PS panel changes it while the game runs. Off, it passes every call straight through.
- It writes what it's doing to `~/.cache/swarmplay/framegen.status` about once a second.

## A frame

1. The game presents an image. The layer copies it (the game's queue, after the game's semaphores).
2. Both frames become small pyramids; the motion between them is searched from the coarsest level
   to the finest, by blocks, *as seen from the middle frame* (no holes to fill afterwards).
3. Each pixel of the new frame picks among the motions around it, "didn't move" being preferred:
   that keeps the game's HUD and text still. After a scene cut nothing is blended.
4. The new frame is presented, then the game's. V-Sync (FIFO) spaces them evenly.

## Pace

Presenting with V-Sync, every frame made takes a turn on the screen, and the game waits for its own.

- **Keep the game's speed** (`pace=free`, how SwarmPlay comes): the layer works out how fast the
  game is by itself and makes only as many as the screen has room for, 2x to 4x being the most. 30
  fps at 60 Hz: one in between. 45: frames at the screen's own moments, the game's frames themselves
  moved to them. 60: none, nothing is copied, and the panel says `2x · 60 fps`. A game kept waiting
  by the screen looks slow, so every few seconds one of ours is left out: a game that was waiting
  comes sooner, and gets its room back.
- **Even steps** (`pace=even`): always 2, 3 or 4 for each of the game's. Smoother at an odd rate,
  but a game the screen can't fit is held back (60 fps at 60 Hz with 2x plays at 30).

`hz=` is the screen's rate, the Gamescope's when the game has one.

### With a frame limit

Settings → Game picture → Frame rate limit is the game's own frames. The layer sits in the game,
before Gamescope, and Gamescope's `--framerate-limit` counts what it is handed, generated frames
too: 30 with 2x on would leave the game 15. So (src/gamescope.rs `Pace`):

- Gamescope's limit is the game's times what's made from each (30 with 2x: 60), as many as fall
  evenly on the screen's refreshes (30 with 4x at 60 Hz is 2x).
- That limit only works as a whole share of Gamescope's refresh rate (it rounds up), so Gamescope
  runs at a multiple of it: 60 with 2x on a 144 Hz screen is `-r 120 --framerate-limit 120`.
- The layer is told that rate as `hz=`, in even steps.
- Changed during the game (PS → Frames), the limit changes too: `gamescopectl debug_set_fps_limit`.
  Its `GAMESCOPE_FPS_LIMIT` property on the root window doesn't limit anything there. A limit turned
  on in the game itself holds only if it's a whole share of the rate Gamescope already runs at: the
  panel offers those. Upscaling and sharpness change live by the root window's
  `GAMESCOPE_NEW_SCALING_SCALER`, `GAMESCOPE_NEW_SCALING_FILTER` and `GAMESCOPE_SHARPNESS`.

Measured with vkcube in a headless Gamescope 3.17: 30 with 2x showed 60 from the game's 30; 4x
turned on live at 120 Hz, 119 from 30. A game the layer can't work on (OpenGL) gets the whole shown
limit: with 2x on, 60 instead of 30.

## Limits

- It adds up to one of the game's frames of delay (33 ms at 30 fps), as any interpolation does.
- It can't go over the screen's refresh rate (35–40 fps at 60 Hz shows 60, not 70–80): at 60 Hz it does nothing for a game already at 60. In
  even steps such a game is held to 30, so the panel says so when it's turned on there.
- The graphics card does the work: a game already taking all of it draws somewhat fewer frames.
- Some games tie their speed to their frame rate and play in slow motion when held back. Storm
  Connections does (its title screen takes 54 s at 60 fps, 70 s capped to 30 by MangoHud with this
  off, 75 s with 2x at about 28): it's the game's doing, not the layer's.
- Vulkan only (which DXVK and VKD3D make of Windows games). No OpenGL, no 32-bit games, no
  Windows build yet.
- 8-bit and 10-bit SDR swapchains; anything else (HDR in 16-bit float) passes through untouched.

## Steps

- [x] 1. The layer passes a game through untouched, reads its config, survives swapchain changes
- [x] 2. The motion search and the new frames, measured offline (`framegen/examples/offline.rs`)
- [x] 3. Presenting them: in vkcube, then in a real game under Proton and Gamescope
- [x] 4. Settings, the PS panel, translations, embedding in the binary
- [x] 5. As many frames as the screen has room for, without slowing the game
- [ ] 6. A per-game choice, 32-bit games, Windows
