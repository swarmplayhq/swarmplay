# A console's screens and settings: audit and plan

The request: every screen and every setting should look and work as on a PS5. This is what was found
on each screen, what changes, and in which order. Status is kept at the end.

**What "as on a PS5" means here.** The layout, hierarchy, spacing, focus treatment, information
architecture and settings structure. Drawn from scratch: no logos, icons, wallpapers, fonts or
artwork from Sony, and SwarmPlay never calls itself one. The fonts and icons are the ones already in
the repo (Inter, `assets/icons`).

Marks used below: **[S*n*]** comes from a source at the end; **[J]** is judgement, from knowing the
console rather than from a page that says so. No source found gives sizes in pixels, the focus
ring's weight or the durations of its motion, so all of those are [J].

## Shared tokens (fixed once, in `ui/theme.slint` and `ui/widgets.slint`)

| Token | Today | Change |
|---|---|---|
| Type | 30 different sizes, 11 to 104 px | `Type`: title 40, head 28, body 24, label 22, sub 19, hint 18, small 15. New and reworked screens use only these [J] |
| Focus, tiles | white ring touching the art, wide blue halo | thin white ring with a gap round the item, faint white glow [J] |
| Focus, rows | three looks: outline, solid white, blue tint | one: outline and a light fill, everywhere a list is [J] |
| Focus, buttons | white fill, blue halo | white fill, ring with a gap [J] |
| Surfaces | four navy gradients on cards, menus and dialogs | `Theme.sheet`: one neutral dark, one line round it [J] |
| Radius, margins | per screen | `Shape`: card 20, row 12, page margin 96 |
| Screen title | drawn again in eight screens | `ScreenHeader`: icon, title, line under it |
| Button hints | four styles | `HintBar`: bottom right, no box |

`Motion` already is one set of tokens and is kept. Not done on purpose: the light that travels round
the console's focus ring. It would redraw the window all the time an item is selected.

## Screens

Size: S under an hour, M a few hours, L a day. Priority 1 is seen most.

| Screen | On a PS5 | SwarmPlay today | Change | Size | Pri |
|---|---|---|---|---|---|
| Home | Games and Media tabs, search, settings and profile at the top [S1][S5]; a row of small tiles, the chosen one bigger, its name beside its foot; the game's art behind [S6] | same parts; the name pushes the neighbours away from the big tile; hints in a pill | neighbours follow the big tile; name under them; plain hints | M | 1 |
| Game hub | art full screen, logo, Play, cards further down [S5] | same structure | tokens (buttons, cards' ring, hints) | S | 1 |
| Control center | a row of icons at the bottom over what's running, cards above, an icon opens its own menu [S3][S4] | a navy panel with labelled buttons and function cards | no box, centred icons, label under the chosen one, cards only for what's going on | L | 1 |
| Settings, first page | one list of categories [S1] | a grid of tiles, 5 a row | one centred list, icon, name, note | M | 1 |
| Settings, a category | its pages on the left, the page's rows on the right [S1] | every category on the left again | sub-pages | L | 1 |
| Notifications | a list by day [S3] | same; focus tinted blue | tokens | S | 2 |
| Options menu, power, profile card, dialogs | dark cards, one highlighted line [J] | solid white line, navy gradients | sheet, one row focus | M | 2 |
| Profile, trophies | cover, avatar, tabs; trophy list by game [J] | trophy counts out of place, titles under Back, dates cut off | fix, tokens | M | 2 |
| Media gallery, viewer | grid by date, filter tabs, viewer full screen [J] | Back over the title in the viewer | fix, tokens | S | 2 |
| Game library, installed games | tabs, a grid, sort and filter [S5] | same | header, tabs, hints | S | 2 |
| Store, downloads | tabs, a featured game, shelves [J] | same | header, tabs, hints | S | 3 |
| In-game overlay | the control center over the game [S3] | a boxed panel | sheet, tokens | S | 3 |
| Keyboards, folders, remote card, splash, setup | - | consistent already | tokens only where they differ | S | 3 |

## Settings: what a console has

Order and names after [S1]; what doesn't apply to a launcher on a PC is left out, not shown empty.

| PS5 category | Here | Pages |
|---|---|---|
| Guide, health, other information | not present: nothing to show | |
| Accessibility [S2] | Accessibility | one: reduce motion, text size, bigger focus |
| Network | Network | Internet (SwarmPlayOS), VPN (was inside Downloads) |
| Users and accounts | Users | Profile, Who plays here |
| Family and parental controls | not present: no accounts to enforce it | |
| System | System | Software and updates, Language, Start-up, Remote play (was a category; it is under System on the console too), About |
| Storage | Storage | one |
| Sound | Sound | Volume and output, SwarmPlay's sounds |
| Screen and video | Screen and video | Video output, PS5 games, Frame generation |
| Accessories | Controllers | General, Bluetooth (SwarmPlayOS) |
| Saved data and game settings | Games | Your games, Playing, PS5 emulator (was "Advanced") |
| Voice command | not present: nothing to command | |
| Notifications | Notifications | Pop-ups, What lets you know |
| Captures and broadcasts | Captures and overlay | In-game overlay, Captures |
| - | Downloads, Theme | SwarmPlay's own; one page each |

Console settings that are missing and would need a feature behind them, so no row is added for them:
invert colours, colour correction, high contrast, bold text, screen reader, closed captions [S2],
auto-captures, HDR and HDMI options [S1], date and time (the PC's own).

## Steps

1. `ui_matrix.py`: run a copy of the launcher; fix the steps that had drifted to the wrong screen.
2. Tokens and shared components.
3. Home. 4. Hub. 5. Control center. 6. Settings: pages, then the first page.
7. Menus, dialogs, profile card, notifications. 8. Profile and trophies. 9. Media.
10. Library, installed games, Store, downloads: headers and hints. 11. In-game overlay.
12. Every screen again at 1280x720, 1920x1080, 3440x1440 and in pt_BR; frame times; tests.

## Status

Done: steps 1 to 11, on every screen in the table. Beyond the plan:

- The Control Center opens over the screen you're on (Settings, a game's hub, your games, the gallery,
  the profile) and Back returns to it; it used to close everything first.
- The card that asks before restarting, turning off or deleting shows over that screen too. Settings
  used to appear behind it, wherever it was asked.
- The notifications list says "Today" in every language, counted from midnight here: it compared a
  translated word with an English one, and days began at UTC's midnight.
- `ui_matrix.py` can't start a download: its launcher only downloads through a VPN that doesn't exist.

Still unlike a PS5, on purpose or for lack of something behind it:

- No light travelling round the focus ring (it would redraw the window all the time).
- The console settings listed above as missing.
- The Control Center's icons can't be reordered or hidden [S3], and its cards are only for a running
  game, remote play and downloads.
- Button hints are one colour, and Home has them only with a keyboard.
- Fonts, icons and sounds are SwarmPlay's own.

Not done: the first-run setup and the splash (only their halo's colour changed), and `Type` on every
older text: screens that weren't rebuilt keep some sizes of their own.

## Sources

- **[S1]** bossrush.net, 2023-11-15, "How to navigate your PlayStation 5 settings menu": the
  categories, their order and their pages; the gear at Home's top right by the profile.
- **[S2]** playstation.com support, "PS5 accessibility settings".
- **[S3]** playstation.com support, "Customize PS5 control center": its icons and cards.
- **[S4]** androidcentral.com, "How to customize the control center on PS5": a row of icons at the
  bottom of the screen.
- **[S5]** makeuseof.com, "Ways the PS5 UI is better than PS4's": tabs, the Store at the far left,
  Play and activities, the Create options.
- **[S6]** thenextweb.com, "PlayStation 5 UI looks cooler than PS4 but cluttered": tabs, background
  art, the control center over the game.
