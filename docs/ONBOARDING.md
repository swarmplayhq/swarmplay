# First-run onboarding

What a new player goes through between the first start and Home, why it goes that way, and what is
left to do. The code is `src/onboard.rs` (the pages), `ui/onboard.slint` and
`ui/screens/onboard-screen.slint` (how they look), and `src/boot.rs` + `ui/screens/boot.slint` (the
arrival).

## What was wrong

The setup before this (up to 1.53) went: start-up logo → "Press any button" → Language → Controller →
Internet → Who's playing? → Look → Sound → Where games go → Playing → Notifications → a summary →
"Setting up SwarmPlay" with a step list, or "Press the button" and "Who's using this controller?".

- **It already knew your name.** With no name chosen, `app::user_name()` gave the first word of the
  Linux account's real name (or the login). A new player was called that on every page, on the avatar
  and on the start screen before being asked anything, and could reach Home without ever being asked.
- **It read as a settings sheet, not a welcome.** Several rows a page, a progress bar with "4 / 9", the
  title in a corner, questions nobody has on a first day (how controllers reach Windows games, which
  notifications show during a game).
- **One press didn't answer a question.** Choosing another language changed it and stayed there; a second
  press went on.
- **It cut between pages.** The new page slid in, the old one vanished.
- **It ended twice.** After "All set" came another screen to press through, then for some players a
  third asking who was playing, right after they had said so.

## What a console does

From Sony's own set-up page and two walkthroughs of it (sources below). The order is documented; the
look is not described in writing by any source found, so the calm (one centred question, slow light, soft
crossfades) is a design decision made here, in SwarmPlay's own style, and not a measured copy.

| A PS5's first start | Here |
|---|---|
| Start-up graphic | The dot logo coming together (`src/intro.rs`, unchanged) |
| Connect your controller, press its button | **Press**: the same, live: it says so when one connects |
| Select your language | **Language** |
| Set up the internet connection | **Internet**, only when offline (always on SwarmPlayOS): the Wi-Fi networks, with the on-screen keyboard for the password |
| Adjust display settings (area, HDR) | **Text size**, shown live: what a launcher can adjust; area and HDR are the desktop's |
| Power options for Rest Mode (two presets) | **When you're not playing**: keep ready in the background, or only while open |
| User agreement | Left out: SwarmPlay has none |
| System update, restart | Left out: updates come in the background and never hold the setup |
| Sign in or create an account | **Your name**, empty until typed; no account, no password |
| The account's avatar | **Your avatar** |
| Transfer data from another console | Left out: nothing to transfer from. In its place the one question a PC needs, **Where games go**, before the name |
| Home | **The arrival**: "Welcome, Ana", then Home coming in by itself |

## The journey

Every page: one question centred in the light the start screen uses, the highlight already on the
likely answer, ✕ answers and goes on, ○ goes back. The old page fades before the next comes in, title
first. No page numbers.

1. **Press.** "Connect your controller", with how; once there's one, its name and "Press the button on
   your controller". Any button (the PS button too), Enter or a click goes on.
2. **Controller.** Pairing over Bluetooth: always on SwarmPlayOS; on a desktop only when it has Bluetooth
   and no controller is connected yet. It can be skipped.
3. **Language.** ✕ on a language chooses it and goes on; the next page is already in it.
4. **Internet.** Only when needed: the networks around, their password typed here. Connecting is noticed
   (a cable too); it can be skipped. Without NetworkManager it points to the system's own settings.
5. **Text size.** Normal, Large, Largest: the page itself changes as the highlight moves.
6. **When you're not playing.** *Always ready* (closing the window keeps downloads going, updates come by
   themselves) or *Only while it's open*. Not on SwarmPlayOS, whose launcher never closes.
7. **Where games go.** Each drive with its free space, the one in use ticked and highlighted: ✕ keeps it
   and goes on. *Add a place* opens the drives and folders.
8. **Your name.** An empty field; ✕ opens the on-screen keyboard, a real keyboard just types. Each word's
   first letter is a capital by itself on the on-screen one. Next only comes once there's a name.
9. **Your avatar.** Large in the middle, with the initial just typed; a picture and a colour to choose.
10. **The arrival.** The avatar and "Welcome, Ana" rise in the same light with the welcome chord, then
    Home comes in by itself. If the game list is still loading, a thin bar says so and ✕ goes on anyway.

Pop-ups wait for Home: until then notifications only go to their list.

**Settings → System → Set up again** goes through 3–9 (2 too on SwarmPlayOS) and ends back in Settings. **Add user** on the start
screen asks name, avatar, language and look, and ends on who's playing.

## The name

| Who | What they see |
|---|---|
| New player, before typing one | Nothing: an empty field, a plain person icon |
| New player, after | What they typed, always stored as typed |
| Set up before this, no name in the settings (`user_name` empty, `setup_done` true) | The system's name, as before |
| Clears their name in Settings → Users | Keeps the one they had |

`config::shown_name` holds the rule: the system's name only stands in for someone already set up.

## Left out, and where it lives

- **User agreement, account sign-in, system update, data transfer, screen area, HDR**: nothing to do on a PC, as above.
- **Theme, sound, games' windows, controllers in Windows games, notifications**: a console doesn't ask them
  on its first start either. The defaults are good; all are in Settings.
- **The summary page**: a console doesn't read your answers back.

## Steps

- [x] 1. The name: `config::shown_name`, used by the avatar, the start screen and profiles; stored as typed
- [x] 2. The pages and their order (`Step`, `steps()`), one question each, with their tests
- [x] 3. Choices that answer in one press: language, text size (live), when not playing
- [x] 4. The name page: empty field, on-screen keyboard, typing straight in, no Next without a name
- [x] 5. The look: centred, the start screen's light, old page out before the new one in
- [x] 6. The arrival in place of the second and third endings
- [x] 7. Portuguese for every new text; the ones no longer used retired
- [x] 8. `scripts/ui_matrix.py --onboard` follows the new pages; docs updated
- [x] 9. Tests pass; a desktop's pages looked at in English and Portuguese, at 1920×1080 and 1280×720
- [ ] 10. Run `scripts/ui_matrix.py --onboard` with its new steps (written without the tools it needs at hand)
- [ ] 11. With a real controller: connecting it on the first page, its PS button, the button hints, the sounds
- [ ] 12. On SwarmPlayOS (pairing, Wi-Fi) and on Windows

## Sources

- [Getting started with your new PS5 console](https://www.playstation.com/en-us/support/hardware/ps5-get-started-set-up/) (the first start's prompts, in order; then update and sign-in)
- [How to set up a PS5 Pro](https://www.techradar.com/gaming/how-to-set-up-ps5-pro) (start-up graphic, controller first, power options, update, account, transfer last)
- [How To Set Up A New PS5: Every Step In Order](https://gamerheadlines.com/how-to-set-up-new-ps5/) (the same order as Sony's)
