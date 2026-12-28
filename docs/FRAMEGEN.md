# Frame generation

SwarmPlay's own frame generation: between two frames a game draws, the graphics card makes the
ones in the middle, so a game running at 30 fps shows 60. It needs nothing else installed (no
Lossless Scaling, no lsfg-vk) and copies nothing from them.

## How it fits together

| Part | Where |
|---|---|
| The Vulkan layer, loaded into the game | `framegen/` (its own crate, a `.so`) |
| The shaders (WGSL, compiled to SPIR-V by naga in `framegen/build.rs`) | `framegen/shaders/` |
| Putting the layer in place, turning it on for a game, its config file | `src/framegen.rs` |
| Settings → Screen and video; PS in a game → Frames | `src/overlay_ui.rs`, `src/settings.rs`, `ui/overlay.slint` |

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

## Limits

- It adds up to one of the game's frames of delay (33 ms at 30 fps), as any interpolation does.
- It can't go over the screen's refresh rate: at 60 Hz, 2x is for games running at about 30. One
  already at 60 is held to 30 to make room, so the panel says so when it's turned on there.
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
- [ ] 5. A per-game choice, 32-bit games, a frame count that follows the screen, Windows
