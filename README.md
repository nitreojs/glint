# glint

screenshots and screen recording on linux, windows and macos, living in your tray or menu bar

**[download glint](https://github.com/nitreojs/glint/releases/latest)** · [afterglow](#afterglow)

on windows, run the exe and look in your tray\
glint checks for updates from there

on macos, [build the menu bar app](#macos)

on linux, [build glint](#linux)

<p align="center"><picture><source media="(prefers-color-scheme: light)" srcset="docs/readme/hero-light.png"><img src="docs/readme/hero.png" alt="glint: grab it, record it, trim it, send it" width="880"></picture></p>

## screenshots

<picture><source media="(prefers-color-scheme: light)" srcset="docs/readme/head-screenshots-light.png"><img src="docs/readme/head-screenshots.png" alt="draw on it, type on it, blur the rest" width="880"></picture>

`ctrl+printscreen`, drag over the thing, done

or don't stop there: pens, arrows, boxes, numbered steps, text in any font you have, blur and pixelate for the stuff nobody should see

- make the toolbar yours: hide tools, move them around, give them your keys
- draw outside the selection and resize it to reframe\
  only what's inside gets copied or saved\
  turn on the magnifier if you need it
- hold `shift` while drawing with the pen for a straight line
- with **blur** or **pixelate**, drag a box or `shift+drag` to paint just the bits you want
- `ctrl+shift+c` copies the text in the selection instead of the picture, read on your pc\
  select a qr code and you get what it holds; links are copied, never opened\
  **copy text** in the tray menu skips the editor, and pins and the gallery have it too
- **redact** (`k`) hides emails, phone numbers, ips, usernames, local paths and tokens on windows: it reads the shot and puts solid masks over them\
  click a mask to keep that one after all, drag to hide something it missed\
  masks are burned into whatever you copy, save, upload or pin

<img src="docs/readme/1-screenshot.avif" alt="taking a screenshot and marking it up" width="880">

## scrolling screenshots

pick a region from the tray menu (**scrolling screenshot…**) or press `s` in the screenshot editor, then scroll\
glint stitches what you scroll past into one tall image and shows it growing beside the region

- press play on the pill and glint scrolls the window for you, until the end or until something goes wrong\
  sticky headers and footers are kept once, and a spot it isn't sure about is marked in amber
- lost the place? the pill turns amber: scroll back a little and it carries on
- the check (or the screenshot hotkey) finishes it like any screenshot, the x throws it away\
  `esc` stops the automatic scrolling, and throws the capture away when you scroll by hand
- windows only, for now

## linux

build with rust, a c compiler, pkg-config, and the development files for cairo, pango, wayland, xkbcommon, pipewire (0.3.65 or newer) and spa. on endeavourOS or arch install `base-devel cairo pango wayland libxkbcommon libpipewire ffmpeg`. on recent ubuntu:

```sh
sudo apt install build-essential pkg-config libcairo2-dev libpango1.0-dev libwayland-dev libxkbcommon-dev libpipewire-0.3-dev libspa-0.2-dev ffmpeg
```

then build and try a screenshot without starting the tray:

```sh
cargo build --release -p glint
./target/release/glint --screenshot
```

run `./target/release/glint` to add glint to your status notifier tray. click the icon to take a screenshot; use its menu to record, browse the gallery, open settings or quit.

### gallery on linux

choose **gallery** in the tray or run `glint --gallery` to browse png and jpeg screenshots and mp4 recordings in your output folder and history. `glint --gallery /path/to/clip.mp4` selects a listed capture. filter by kind, date or recording length. press space to preview a screenshot, or click a capture or press enter to open it in your default viewer or player (requires `gio` from glib). recordings show their filename and available duration instead of a video preview.

### record on linux

choose `record` or run `glint --record` without the tray. you need a desktop screencast portal, pipewire, a private `XDG_RUNTIME_DIR` and `ffmpeg` with `libx264` on your path. choose one window or monitor in the portal. for a monitor, press `enter` for the whole screen or drag over a region. `esc` or right-click cancels the picker. the elapsed-time indicator may appear in a monitor recording.

in settings → recording, choose an encoder. `software` (the default) uses `libx264` without testing the gpu. `auto` tries nvenc, then va-api, then software. `nvenc` and `vaapi` try only that hardware family before falling back to software. hardware needs `ffprobe`, a compatible ffmpeg encoder, driver and device access.

before recording starts, allow up to 5 seconds per device for a test encode and decode. this wait isn't part of the recording. if a check fails, even because temporary storage is unavailable, glint tries the next option without changing your preference, picture size or frame rate. cancelling stops the checks. if hardware startup fails before any output is written, glint retries once with software. once output exists, an encoder failure stops the recording rather than switching encoders mid-file.

glint remembers up to four successful hardware checks in a private file under `XDG_RUNTIME_DIR` for this desktop session. full-screen and region recordings can stay cached side by side. glint skips the check only when the exact picture size, frame rate, encoder preference, quality, effort and available devices match. when the cache is full, a new successful check replaces the least recently used entry. glint doesn't remember software fallback or failed checks.

in settings → audio, turn on system sound or microphone (both off by default). glint uses the default output monitor and your selected or default microphone through pipewire, separately from the screen portal. requested devices must be available. if one disconnects, recording ends instead of switching devices. enable ffmpeg's aac encoder for audio. the h.264 mp4 keeps separate 48 khz tracks: system sound (stereo), then microphone (mono). linux ignores custom track names and grouping.

use pause or resume in the indicator or tray, or run `glint --pause-recording` to toggle. elapsed time stays frozen until a fresh frame arrives. click stop or run `glint --stop-recording` from another terminal to save in your output folder, even while paused. stopping before recording starts cancels. quitting the tray leaves the recorder running. if stop times out, saving can continue: use the printed `glint --stop-recording <session-id>` command to check that recording without stopping a newer one. only the most recent result is kept.

#### benchmark linux recording

from the checkout root, run the quick check or the full release matrix. the ignored test needs `ffmpeg`, `ffprobe`, `timeout` and readable process statistics in `/proc`. it records a synthetic moving grid, text, color bars and frame counter to temporary mp4s, never your desktop or audio.

```sh
GLINT_BENCH_SMOKE=1 cargo test --locked -p glint --lib encoder_matrix -- --ignored --nocapture --test-threads=1
cargo test --release --locked -p glint --lib encoder_matrix -- --ignored --nocapture --test-threads=1
```

the quick check runs 640x360 at 30 fps (1 second warmup, one 3-second trial). the full run tests software, nvenc and va-api at 1920x1080, 3840x2160 and 5120x2160, each at 30 and 60 fps, quality 22, effort 50. each available combination gets a 5-second warmup and three paced 30-second trials. allow at least 95 seconds per combination plus probing, decoding and finalization. hardware falling back to software is marked `skipped`.

output starts with the revision, build, ffmpeg and available adapter/driver details. each settings block shows the requested and actual route, then `key=value` results per run. decoding checks frame numbers, colors, timestamps, keyframe spacing, seeking and duration. `unique_fps` counts distinct source frames per video second. each missing source frame (`drops`) must be replaced by a repeat (`duplicates`). `cpu_pct` counts the test and encoder together (100 per core), `peak_rss_kib` is their sampled combined peak, `bytes` is the mp4 size and `finalize_ms` measures stopping through file close.

`p95_ms` estimates the 95th percentile from scheduled frame time to observed ffmpeg input consumption, not gpu completion. `lag_frames` compares median backlog in the second and last quarters. both sample ffmpeg's process read bytes once per frame, so other reads can skew the estimate. the summary excludes warmup and reports `median_unique_fps` and `realtime=true` only if every trial misses under 1% of frames, shows no backlog growth and finishes feeding within one frame of schedule.

### take screenshots on linux

to set a desktop keyboard shortcut, bind `glint --screenshot` in your desktop's keyboard settings. use the full path if `glint` isn't on `PATH`.

on wayland, the native picker uses `wlr-screencopy`, layer-shell, and viewporter. it freezes the displays before showing the picker, and each selection stays within one output. if those protocols are unavailable or a display is rotated, glint uses the desktop screenshot portal instead. the portal may ask for permission; cancelling cancels the capture, and denial or other errors aren't retried through another backend.

clipboard copy uses the wayland clipboard when available. when wayland clipboard access isn't available and `DISPLAY` is set, glint can fall back to `xclip`; install `xclip` for that fallback.

in the screenshot editor, `enter` uses your screenshot settings, `ctrl+c` copies, `ctrl+s` saves, and `esc` cancels. run `glint --settings` to set the format, copy/save actions, output folder, and toolbar shortcuts.

## pin a grab

<picture><source media="(prefers-color-scheme: light)" srcset="docs/readme/head-grab-light.png"><img src="docs/readme/head-grab.png" alt="grab a piece, make it bigger" width="880"></picture>

grab a piece of the screen or paste a picture with `ctrl+v`, then pin it above every window\
drag a corner to resize; hold `shift` to keep its shape

<details>
<summary>see it in action</summary>

<img src="docs/readme/2-grab.avif" alt="grabbing a piece of the screen and blowing it up" width="440">

</details>

## recording

<picture><source media="(prefers-color-scheme: light)" srcset="docs/readme/head-recording-light.png"><img src="docs/readme/head-recording.png" alt="record it, then cut the boring part" width="880"></picture>

`ctrl+alt+printscreen`, pick a region or a window, go\
it records straight off the gpu with your mic and system sound\
it can show your clicks and keys, too

then trim it, crop it, mute a track, squeeze it under a size\
use `←` and `→` to go frame by frame

<details>
<summary>the timeline, one move at a time</summary>

use **+ add video** or drop a video on the timeline to add it to the project\
use **+ add sound** or drop an mp3 or wav into the editor to add it at the playhead

- `shift+drag` a clip to move it along the timeline or between tracks
- drag a video or sound track by its name to reorder it
- the higher video track supplies the picture, and overlapping ends on the same track crossfade
- drag a sound clip's volume line to adjust its level, or drag its top corners to fade in or out

**save** exports the whole timeline\
to keep editing later, click the arrow next to **save** and choose **save project…**\
keep the source files and drop the `.glint` file back into the editor to pick up where you left off

open **clip details** for the selected recording's individual pieces, clicks, and keys:

- **trim** — drag an edge to the playhead to snap there\
  hold `ctrl` to bypass snapping
- **cut a piece out** — press `s` at both ends, then right-click the piece in the thumbnail strip to remove it, the rest closes up (`ctrl+z` brings it back)
- **change speed** — `shift+drag` an edge of a kept piece\
  the other edge stays put, and the clip keeps the same source frames\
  speed and duration show as you drag\
  pitch follows speed on windows and stays the same on macos
- **pick a side at a split** — park the playhead in the piece you want, or drag from that side of the split
- **undo a stretch or join two pieces** — double-click a retimed piece to go back to `1×`; `ctrl+z` brings its speed back\
  right-click a split to merge two kept pieces at the same speed
- **group or ungroup** — press `g` to switch between linked editing and editing individual audio pieces
- **quiet part of one track** — choose **ungroup this track** in its menu, click its waveform, then press `s` at each cut\
  click the piece and scroll over it in **clip details** to change volume, or press `delete` / `backspace` to silence it\
  right-click a piece to silence or restore it, or right-click a split to merge pieces with matching audio settings\
  **group this track** goes back to linked editing without losing your audio changes
- **start with your mix** — set the whole track's volume, then choose **remember track volume** in its `…` menu\
  future clips with that track name use the remembered volume without changing what gets recorded\
  remember `100%` to clear the default
- **style clicks and keys on windows** — right-click the label on either timeline lane for its style controls\
  left-click still hides or shows the overlay\
  on macos, choose overlays before you record because they become part of the picture

glint and afterglow collect waveforms and an overview while recording\
for other videos, the editor draws waveforms as the audio comes in\
previews are cached on your pc, not in the video

</details>

<details>
<summary>save it, send it, keep the original (or don't)</summary>

- pick **original**, **compress**, or **size limit** under **output**\
  codec and manual bitrate are under **advanced encoding**
- if nothing needs re-encoding, glint says so and exports losslessly\
  when sound is combined, tracks that end early go quiet while the clip keeps playing
- drag the saved thumbnail or filename into a chat, or click it and paste with `ctrl+v`\
  after eight seconds idle, the card shrinks beside **save**, but still works the same way\
  hover for size or click the folder to show it in explorer
- in **settings → recording → after trimming**, keep both files (the default), keep only the trimmed copy, or ask each time\
  glint only recycles the original on editor close if the edited copy saved successfully and still exists\
  unsaved edits or a later failed or cancelled export keep the original

</details>

<img src="docs/readme/3-record.avif" alt="recording a region and trimming it" width="880">

## gallery

<picture><source media="(prefers-color-scheme: light)" srcset="docs/readme/head-gallery-light.png"><img src="docs/readme/head-gallery.png" alt="everything, findable" width="880"></picture>

every shot and clip in one place\
hover to play, search by app or game or day, drag straight into a chat\
search also finds screenshots by the words in them

- under **filter → video edits**, pick **untrimmed** for originals or **trimmed** for exports
- `shift+click` a video to open a separate editor without leaving the gallery
- text in screenshots is read in the background on this pc with windows' own text recognition and kept in `%LOCALAPPDATA%\glint\text.jsonl`. turn it off or clear it under **settings → screenshots → find text**

<img src="docs/readme/4-gallery.avif" alt="the gallery" width="880">

## afterglow

<picture><source media="(prefers-color-scheme: light)" srcset="docs/readme/head-afterglow-light.png"><img src="docs/readme/head-afterglow.png" alt="it was recording the whole time" width="880"></picture>

glint's little sibling for games\
it keeps the last minute of your screen and sound; `alt+f10` saves it\
clips open in glint's editor

**[download afterglow](https://github.com/nitreojs/glint/releases?q=afterglow)**

<details>
<summary>if a save gets stuck</summary>

open **diagnostics** from either tray menu to see the current or previous run\
search for a clip, filter by event type or level, or select an error to see what happened around it\
**open raw log** opens the whole thing in notepad

afterglow writes mp4s directly\
diagnostics says if a clip saved, was shortened by the memory cap, or timed out\
if a save stalls, you can try again after 90 seconds\
any `.mp4.part` stays separate from finished clips

</details>

<details>
<summary>building it yourself</summary>

on windows with rust:

```sh
cargo build --release -p glint
```

the exe ends up in `target/release/glint.exe`\
use `-p afterglow` to build afterglow instead

</details>

## macos

macos 15.2 or newer\
build with rust and the xcode command line tools

```sh
./tools/macos-app.sh
open target/macos/glint.app
```

to keep screen recording permission across rebuilds, sign with the same apple development identity\
set it once with `GLINT_SIGN_IDENTITY="<certificate name or fingerprint>" ./tools/macos-app.sh`\
builds reuse the selected identity from `target/macos/signing-identity`

if a previous ad-hoc build still appears enabled after changing the signing identity, reset the old screen recording grant with `tccutil reset ScreenCapture io.github.nitreojs.glint`\
open the rebuilt app and grant access again

look for the glint icon in the menu bar\
when a screen capture needs permission, glint opens screen & system audio recording in system settings\
allow glint there and reopen it\
microphone access is needed only if you turn on the microphone in recording settings

- `ctrl+shift+4` selects a screenshot region\
  the editor stays on the frozen screen with its toolbar next to the selection\
  drag the selection handles to reframe, or use the toolbar to draw, add text, or blur part of the image\
  `enter` uses your screenshot settings, `cmd+c` copies, `cmd+s` saves, and `esc` closes the editor
- `ctrl+shift+3` captures the monitor under the pointer\
  add `option` to capture all displays and open a preview
- `ctrl+option+shift+4` selects a recording region\
  press the same shortcut again to stop\
  use **record window…** in the menu for a single window\
  a countdown can be set in recording settings\
  pause or resume with **ctrl+option+shift+p**\
  system sound and the microphone are saved as separate tracks
- screenshots can go to the clipboard, disk, or both\
  recordings save to mp4\
  the default folder is `~/Pictures/glint`\
  **recent** in the menu opens saved captures

both systems use the same screenshot editor for the toolbar, marks, text styling, selection, clipboard strip, and undo\
windows draws it with direct2d and directwrite\
macos takes input through appkit and draws it with core graphics and textkit\
the clipboard strip shows the current clipboard image and recent glint screenshots\
the crosshair and pixel magnifier can be turned on in general settings\
**draw first** and **pin to screen** are available on macos

settings, diagnostics, the gallery, and the clip editor use the same views on both platforms\
recordings open in the clip editor from the gallery or **trim last recording** in the menu\
macos uses avfoundation for clip playback and export\
gallery files can be dragged out, and screenshots and recordings can be uploaded using the same upload settings\
the updater and afterglow are windows-only

the same script can package a notarized release\
use a developer id application certificate and a `notarytool` keychain profile\
use a separate target directory to keep the development app and its screen recording grant

```sh
GLINT_TARGET_DIR="$PWD/target/distribution" \
  GLINT_SIGN_IDENTITY="Developer ID Application: …" \
  GLINT_NOTARY_PROFILE="glint-release" \
  ./tools/macos-app.sh release
```

the notarized zip is written under `target/distribution/macos`\
set `GLINT_MACOS_TARGET` to `aarch64-apple-darwin` or `x86_64-apple-darwin` to build for a specific architecture
