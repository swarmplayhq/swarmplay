# Console sound: SwarmPlay's audio next to a PS5's

Goal: the same coverage, behaviour, timing and mix as a PS5's system audio, with audio made here.
Nothing of Sony's is downloaded, sampled, extracted or transcribed: everything stays synthesized in
`src/audio.rs` and `src/music.rs`.

## What is known, and how

**[S]** has a source below; **[J]** is judgement (general knowledge of the console, or taste) and may be wrong.

| # | Fact | Source |
|---|---|---|
| S1 | Settings → Sound → Audio Output has two separate switches: *Home Screen Music* and *Sound Effects* ("sounds heard during some functions such as scrolling"). No level for either | [PlayStation support](https://www.playstation.com/en-us/support/hardware/ps5-change-audio-output/) |
| S2 | Notifications have *Play Sound*, on its own | [PlayStation support](https://www.playstation.com/en-us/support/account/manage-notifications-ps5/) |
| S3 | The beep (power on, off, rest mode, disc) comes from the console's own buzzer: High/Medium/Low, can be muted | [PlayStation support](https://www.playstation.com/en-us/support/hardware/ps5-console-beep-sound/) |
| S4 | Home's music belongs to the game highlighted and changes as you move along the games; a game without music gets the system's standard piece | Web search summary of Digital Trends' PS5 themes page and of articles on Home's music (pages not read in full) |
| S5 | Platinum has its own trophy sound; the usual one is like the PS4's, a little quieter | Search summary of [Push Square](https://www.pushsquare.com/news/2023/03/ps5-firmware-update-adds-fancy-new-animation-for-earning-a-platinum-trophy) and its forum (pages refused the fetch) |
| S6 | The interface sounds "crisper and clearer" than the PS4's; on the keyboard each cursor move is a short, sharp sound | Search summary of the 2020 coverage of 4Gamer's videos |
| S7 | Holding the controller's mute button silences the whole console | PlayStation support (as S1), Push Square |
| S8 | shadPS4 plays its own trophy sound, or `custom_trophy/trophy.wav` in its user folder when there is one | shadPS4's `trophy_ui.cpp`, `path_util.h` |

No source found describes which sound each menu action makes, their pitch, length or level. Those columns are judgement.

## Every moment

| Moment | PS5 | SwarmPlay 1.55.0 | Gap | Do |
|---|---|---|---|---|
| Focus in a list | short crisp tick, softer when held [S6 for crisp, J] | `Move`, 3 takes, 30 ms gap | a held d-pad repeats at full level | soften a run of quick repeats |
| Focus on Home's row | rounder tick [J] | `Tile` | same | same |
| End of a list | nothing or a soft bump [J] | `Boundary`; not in the in-game panel, nor on a level already at its end | missing there | add |
| L1/R1 tabs | tick pair [J] | `Tab` | – | – |
| Enter / back | one sound a press [J] | `Select`, `Back`; often two or three at once (panel closes *and* page opens; in-game panel → Settings plays three) | stacked, louder than meant | one press, one sound (engine rule) |
| Control Center, notifications, profile card | whoosh up, down [J] | `Open`, `Close` | – | – |
| Options menu, Power menu | light pop-up sound [J] | `Select` going in, `Close` going out | wrong one | new `Menu` |
| Switches | up / down pair [J] | `ToggleOn/Off` | – | – |
| Volume, levels | tick per step [J] | `Slider`, pitch follows | silent difference at the ends | `Boundary` at the ends |
| Keyboard | short sharp key [S6] | `Key`, `Erase`, moves panned | – | – |
| Error | low double knock [J] | `Error`, twice on a crash or failed install | doubled | one message at a time |
| Question card | attentive [J] | `Warning` | "close game?" in the in-game panel plays `Move` | `Select` |
| Notification | chime, own switch [S2] | `Notify/Complete/Error`, own switch | over a game with SwarmPlay hidden it is **silent**; over a game with the window merely behind it is at full level | heard over a game, at the over-game level |
| Screenshot, recording | camera sound with the notice [J] | `Shutter` **and** `Complete` together | doubled, and silent when hidden | first message wins |
| Trophy | own chime, platinum its own [S5] | shadPS4 plays its own sound [S8]; SwarmPlay none | not in SwarmPlay's voice | new `Trophy`, put where shadPS4 looks, only if nothing is there |
| Controller on/off | chime with the notice [J] | chime at once, then `Complete`/`Notify` up to 10 s later | second sound for the same thing | the later notice is silent |
| Boot, login, welcome | logo chime; profile [J] | `Boot`, `Profile`, `Start`, `Welcome` | chime rings on after a skip | fades when skipped |
| Turning off | beep [S3], fade [J] | `PowerOff` | – | – |
| Rest mode | beep [S3] | same as turning off; the suspend cuts it, and the rest is heard on waking | wrong | new `Rest`, suspend waits for it |
| Launching | short swell, music gone [J] | `Launch`, music out in 1 s | – | – |
| Trailer | music out of the way [J] | music fades 1 s under the trailer's own sound | overlap | 0.35 s |
| In-game panel closing | as in a game [J] | `Close` played after the over-game level is dropped: louder than `Open`, silent if hidden | bug | right order |
| Home's music | the highlighted game's, else the standard piece [S4] | one piece for everything | the largest gap | a piece composed for each installed game (from its id and genre), after a short rest on it |
| Music and effects | two switches [S1] | sounds at 0 silence the music too | tied | independent |
| Volume, output, mic | [S1] | there | – | – |
| Hold mute = all quiet | [S7] | Settings → Mute, Control Center | the button never reaches the launcher (the controller's driver keeps it) | not done |
| Beep volume | [S3] | – | a PC has no such buzzer | not done |

## Steps, in order, and how each is checked

1. **A way to hear without speakers.** `SWARMPLAY_SOUND_FILE=<wav>` sends the launcher's sound to a file instead of the device, and logs each sound, and each press that made none. *Check:* the file is a valid WAV as long as the run.
2. **Mixer.** A voice cut off early fades (no click); one press, one sound; one message at a time; quick repeats softer. *Check:* unit tests on `Player`.
3. **Loudness.** Each sound measured (K-weighted, ITU-R BS.1770 filters, loudest 100 ms) and set to a level by role. *Check:* test that each take is within 0.5 dB of its role's level; `ffmpeg ebur128` and spectrograms on the exported WAVs.
4. **New sounds** `Menu`, `Rest`, `Trophy`. *Check:* the existing clean-take tests, spectrograms.
5. **Wiring**: the table's moments. *Check:* drive the launcher on a hidden display with step 1 and read the log for silent presses and doubles.
6. **Music**: a piece for each game; own switch; quick fade for a trailer. *Check:* seamless-loop test over many seeds, equal loudness, different games differ, the same game always gets the same piece, time to make one.
7. **Trophy sound for shadPS4.** *Check:* unit test: written when absent, never over someone's own file.
8. Translations, `docs/MODULES.md`, `docs/DEVELOPMENT.md`, demo WAVs.

## What the checks changed

- News that comes under the start-up logo makes no sound; it is only shown.
- Searching from a keyboard answered nothing: now `Select`.
- Long sounds ended at about −50 dB all at once: they close over a tenth of their length now.
- `Boundary` lay under the music's chords (2–5 dB over them in its band): higher and a little louder, about 7 dB over.
- Presses still silent, on purpose: the ones that do nothing (○ with nothing to close, the tab already open).

All of this was measured, not listened to: how the sounds please an ear is still to be judged.
