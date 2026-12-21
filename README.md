# MotionSmith

A non-linear video editor written in Rust. It takes Premiere Pro / After Effects
features (keyframed motion, effect stacks, blend modes, adjustment layers,
transitions) and puts them in a friendly PowerDirector / Pinnacle Studio-style
layout: library rooms on the left, the preview monitor in the middle,
properties on the right and a multi-track timeline below.

## Build & run

Requirements: Rust 1.95+, FFmpeg **runtime** libraries plus the `libavcodec`,
`libavformat`, `libavutil` and `libswresample` development headers, and the
`ffmpeg` command-line program (used for exporting).

```sh
cargo run --release                 # open the editor
cargo run --release -- my.msproj    # open a project (or a media file)
```

### Command line rendering

```sh
motionsmith render project.msproj out.mp4 [--format mp4|hevc|av1|webm|prores|ffv1|gif|png|m4a|mp3|wav|flac]
                                          [--quality draft|good|high|best] [--size 1280x720]
motionsmith slideshow out.mp4 a.mp4 b.png c.mkv music.mp3   # quick montage + saves out.msproj
```

## Features

**Editing**
- Unlimited video and audio tracks. Upper video tracks composite over lower ones.
- Drag media, titles, colour boards, effects and transitions from the library onto the timeline.
- Video with sound creates linked video and audio clips. Alt+click selects one side only.
- Move clips (including between tracks), trim either edge, split, ripple delete,
  close gaps, insert space, copy/cut/paste/duplicate, and marquee selection.
- Snapping to clip edges, markers, the playhead and the In/Out range. Ripple trimming is optional.
- Speed changes from 5% to 1600%, reverse playback and enable/disable per clip. Clips can carry colour labels.
- Markers (named and coloured), an In/Out work area, and loop playback.
- Undo and redo for every change.

**Motion & keyframes (AE-style)**
- Position, scale, independent width/height scale, rotation, anchor point and opacity.
- A stopwatch on every animatable property, previous/add/next keyframe buttons,
  and keyframe diamonds on clips in the timeline.
- Easing per keyframe: Linear, Ease In, Ease Out, Easy Ease, Hold, Overshoot and Bounce.
- On-canvas handles: drag a layer to move it (Shift locks the axis), drag a corner to scale,
  drag the orange knob to rotate (Shift snaps to 15°).
- One-click presets: Ken Burns zoom in/out, pan, fade in/out, spin and picture-in-picture.
- Fit / Fill / Stretch / Original sizing, crop, and 12 blend modes.
- Adjustment layers apply their effects to every track below them.

**Effects (56)**
- Colour: Brightness & Contrast, Exposure, Hue/Saturation, Vibrance, Temperature & Tint,
  Levels, Lift/Gamma/Gain, Tint, Black & White, Sepia, Invert, Posterize, Threshold.
- Blur & sharpen: Gaussian, Directional, Sharpen.
- Stylize: Vignette, Glow, Drop Shadow, Mosaic, Noise/Grain, Find Edges, Emboss,
  Chromatic Aberration, Old Film.
- Keying: Chroma Key (with spill suppression), Luma Key.
- Distort: Mirror/Flip, Wave Warp, Twirl, Fisheye, Kaleidoscope, Water Ripple, Camera Shake, Mirror Split.
- Film & retro: VHS, Digital Glitch, CRT Scanlines, Night Vision, Thermal, Faded Film.
- Artistic: Cartoon, Pencil Sketch, Halftone, Duotone, Color Splash, Pixel Art.
- Blur: Zoom Blur, Spin Blur, Tilt-Shift.
- Light & particles: Light Leak, Letterbox, Lens Flare, Snow, Rain, Sparkles.

Every effect parameter can be keyframed, and effects can be reordered, reset or bypassed.

**Transitions (47)**: adds Flash, Glitch, Film Burn, Light Leak, Luma Fade, Noise Dissolve, Whip Pan, Zoom Blur, Twirl, Ripple, Squeeze, Card Flip, Rotate In, Split Open, Diagonal Wipe, Heart, Star, Mosaic Tiles and Band Slide to the originals, which are: dissolves, dips, wipes, slides, pushes, irises, clock,
barn doors, blinds, checkerboard, cross zoom, zoom, spin and pixelate. Each has an
adjustable duration and edge softness. A transition placed on a cut cross-fades
the video and audio of both clips. At a clip's start or end with no neighbouring
clip, it fades from or to transparent.

**Titles**: presets include lower thirds, subtitles, neon, cinematic, rolling credits and a sticker.
You can choose any system font and set size, bold/italic, alignment, line and letter spacing,
outline, soft shadow and a background box. Text animations: Fade, Typewriter, Word by Word,
Slide, Pop, Blur In and Rolling Credits.

**Colour boards & shapes**: solid mattes, linear and radial gradients, rectangles,
rounded boxes, ellipses and outline frames.

**Audio**
- Waveforms on the timeline, plus clip volume (keyframeable) and pan.
- Fade in/out, and equal-power crossfades on transitions.
- A mixer with track volume, pan, mute and solo, a master fader with a peak meter,
  and an auto-duck helper.

**Produce (export)** to MP4 (H.264 / H.265 / AV1), WebM (VP9 + Opus), ProRes 422 HQ,
FFV1 lossless, GIF, PNG sequences or audio only (AAC / MP3 / WAV / FLAC). You can export
at any resolution, at four quality levels, for the whole movie or just the In/Out range.
Optional VA-API hardware encoding. The export screen shows a live preview and an ETA.

## Creative tools (After Effects / DaVinci Resolve style)

- **Particle Creator** (Tools ▸ Particle Creator or the Particles room) adds a particle generator clip.
  - Emitters: point, line, box, ring, or the top/bottom edge of the frame.
  - Physics: rate, bursts, lifetime, speed, spread, gravity, wind, drag and turbulence.
  - Shapes: glow, circle, square, star, spark, ring, heart, confetti and smoke.
  - Colour and size over life, spin, and additive blending.
  - 10 presets (fireworks, confetti, snow, rain, embers, magic dust, bubbles, smoke, hearts, fountain), and you can save your own.
- **Mask Creator** (Properties ▸ Masks): rectangle, ellipse and pen masks that move with the clip.
  - Modes: add, subtract, intersect and difference.
  - Feather, expansion, opacity and rotation are all keyframeable, and masks can be inverted.
  - Edit masks directly in the viewer: drag shapes and handles. With the pen, click to add points and right-click a point to delete it.
- **Transition Creator** (Tools ▸ Transition Creator): design a transition with a live preview, then save it to *My Transitions*.
  - 11 reveal patterns.
  - Scale, rotation, movement and fade for both the outgoing and incoming clip.
  - Blur, flash, glowing edge and easing.
- **Color Wheels**: Resolve-style lift / gamma / gain / offset trackballs with contrast, pivot and saturation.
- **LUTs**: load any 3D `.cube` file.
- **Expressions**: right-click any property name for `wiggle(freq, amp)`.
- **Motion blur** per clip, with samples and shutter angle.
- **Track mattes**: alpha, luma and inverted mattes, using the track above.

## Windows & panels

- **Undock any panel.** Library, Properties, Monitor, Timeline and Audio Mixer can each become a separate OS window, using the 🗗 button on the panel or the **Window** menu. Use 🗖 or close the window to dock it back. The layout is remembered.
- **Keyframe Editor** (📈, After Effects-style). Every animatable property gets its own lane.
  - Drag keys to retime them, double-click to add one, right-click to delete.
  - Set each key's interpolation.
  - The value graph lets you drag key values.
- **LUT Creator** (🌈). Build a look and see it live on the current frame with a before/after split.
  - Controls: exposure, contrast and pivot, saturation and vibrance, white balance, hue, fade, lift/gamma/gain wheels, split toning, and master/R/G/B curves.
  - Starts from 10 looks.
  - Output: export a `.cube` file (17³, 33³ or 65³), save it to *My LUTs*, or apply it to the selected clip.
- **Particle Creator** (💫). The full particle designer next to a live animated preview on a dark, checker or current-frame background. Add the result to the timeline, or update an existing particle clip.
- **Audio scrubbing.** You hear the audio while you drag the playhead or step through frames. Toggle it with the 🔊 Scrub button; the grain length is in Preferences ▸ Audio.
- The default layout now has a big timeline.

## Supported files

Video: MP4, MOV, MKV, WebM, AVI, FLV/F4V, WMV/ASF, MPEG/VOB/TS/M2TS, 3GP, OGV, MXF, DV, RM/RMVB, Y4M, raw H.264/HEVC, GIF/APNG and more.
Images: PNG, JPEG, WebP, BMP, TIFF, TGA, EXR, HDR, DPX, PSD, QOI, JPEG 2000, JPEG XL, AVIF/HEIC (when your FFmpeg supports them), and **SVG**, which is rendered as vectors.
Audio: MP3, WAV, FLAC, OGG/Opus, AAC/M4A, WMA, AIFF, CAF, AC3/E-AC3, DTS, MKA, MP2, AMR, WavPack, APE and more.
Any pixel format FFmpeg decodes is converted, including 10/12/16-bit, 4:1:1, float, gray+alpha and packed RGB.

The logos in `assets/` are used for the window/taskbar icon, the menu bar, the launcher, the About box and the empty-monitor watermark.

## Taskbar icon

The app icon (`assets/motionsmith-timeline-app-icon.svg`) is built into the program. On Linux the app installs `~/.local/share/applications/motionsmith.desktop` and hicolor icons on first start, which Wayland needs in order to show the icon in the taskbar. You can turn this off in the settings file (`desktop_integration`), reinstall with `motionsmith install-desktop`, and export the logo with `motionsmith export-icon logo.png 512`.

## Launcher, preferences & customisation

- **Launcher**: recent projects (thumbnail, resolution, frame rate, duration, last opened),
  New Project (aspect ratio 16:9 / 9:16 / 1:1 / 4:3 / 21:9, 720p, 1080p, 2K QHD, 4K UHD or
  2K DCI, any common frame rate, save location), Open Project, and Quick Start.
- **Preferences** (Ctrl+,):
  - *General*: startup behaviour and the recent list.
  - *Editing*: drop behaviour, default durations, auto-select at playhead and undo levels.
  - *Interface*: four themes, accent colour, UI scale, layout presets, library and
    properties on either side or hidden, tile size, and status bar.
  - *Shortcuts*: every action is rebindable, with multiple keys per action and conflict handling.
  - *Audio*: monitor volume and meters.

  Settings are saved in `~/.config/motionsmith/config.ron`.
- **Drag & drop (PowerDirector style)**: dropping onto existing clips (or moving clips onto
  them) asks: Overwrite, Insert, Insert and move all clips, Crossfade, or Replace. Dropping
  below the last track creates a new track. You can drop media, titles and effects straight
  onto the preview.
- **Tracks are selectable**: click a header to get track settings.
  - Video tracks: opacity, blend mode and track video FX.
  - Audio tracks: volume, pan and an audio FX chain.

  *Select at playhead* (D) and *Delete at playhead* act on the selected track.
  *Auto-select clip at playhead* keeps the clip under the playhead selected as you move.
- **Audio effects** (per clip and per track): EQ, bass boost, voice enhancer,
  high-/low-pass, telephone, compressor, limiter, noise gate, reverb, echo, chorus,
  distortion, stereo width and mono, plus presets such as *Podcast voice*.
- **Effect options**: a mix amount and a keyframeable rectangle or ellipse mask (with
  feather and invert) on every effect.

## Keyboard shortcuts

These are the defaults; you can change all of them in Preferences ▸ Shortcuts.


| Key | Action |
| --- | --- |
| Space | Play / pause |
| J / K / L | Back 1 s / stop / play (L again: 2×, 4×) |
| ← / → (Shift) | Previous / next frame (1 second) |
| ↑ / ↓ | Previous / next edit point |
| S or Ctrl+K | Split at playhead |
| Del / Shift+Del | Delete / ripple delete |
| Ctrl+C / X / V / D | Copy / cut / paste at playhead / duplicate |
| Ctrl+Z / Ctrl+Shift+Z | Undo / redo |
| M | Add marker |
| I / O / Alt+X | Set In / Out / clear |
| N | Toggle snapping |
| + / − / \ | Zoom timeline in / out / fit |
| Ctrl+wheel / Shift+wheel | Zoom / scroll timeline |
| Ctrl+I / Ctrl+E | Import / Produce |
| Ctrl+S / Ctrl+O / Ctrl+N | Save / open / new project |

## Architecture

| Module | Role |
| --- | --- |
| `model.rs` | Project, tracks, clips, markers, edit operations (split, ripple, overwrite) |
| `keyframe.rs` | Animatable values with easing |
| `media.rs` | FFmpeg probing, frame-accurate decoding, YUV→RGB conversion, audio decode + rubato resampling, thumbnails, waveforms |
| `render.rs` | CPU compositor (rayon): transforms, crop, effects, transitions, blend modes |
| `effects.rs`, `transitions.rs`, `text.rs` | Effect, transition and title rendering |
| `audio.rs` | Mixer shared by playback and export; cpal output engine that also provides the master clock |
| `export.rs` | Renders frames and pipes them to the `ffmpeg` CLI |
| `ui/` | egui interface: library rooms, preview, timeline, inspector, produce screen |

Projects are saved as human-readable RON (`.msproj`).

## Notes and limitations

- Colour conversion is done in-house, so `libswscale` headers are not needed. Supported pixel
  formats: 8/10-bit planar YUV 4:2:0/4:2:2/4:4:4, NV12/NV21/P010, packed RGB(A), gray,
  YUYV/UYVY, GBRP and PAL8. Other formats show a red "offline" placeholder.
- Audio is decoded fully into memory (about 23 MB per minute), which suits typical projects.
- Compositing runs on the CPU. Use `--release` for smooth playback of HD material.
  The preview's Auto quality renders at half resolution during playback.
# motionsmith
