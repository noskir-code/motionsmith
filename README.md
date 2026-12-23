# Motionsmith

A non-linear video editor written in Rust. It takes Premiere Pro / After Effects
features (keyframed motion, effect stacks, blend modes, adjustment layers,
transitions) and puts them in a friendly PowerDirector / Pinnacle Studio-style
layout: library rooms on the left, the preview monitor in the middle,
properties on the right and a multi-track timeline below.

## Build & run

Motionsmith runs on **Linux, Windows and macOS (Apple silicon)**. You need:
- Rust 1.95+ and a C/C++ toolchain with **CMake** (whisper.cpp, used for speech to text, is built from source);
- for speech to text on the graphics card (the default on Linux and Windows): the **Vulkan headers and loader** and the **`glslc`** shader compiler (Fedora: `dnf install glslc vulkan-headers vulkan-loader-devel`; Debian/Ubuntu: `apt install glslc libvulkan-dev`; Windows: the LunarG Vulkan SDK, which sets `VULKAN_SDK`; use **1.4.328.1**, as newer SDKs' `glslc` rejects some of the bundled whisper.cpp shaders with *RoundingModeRTE … specified multiple times*). Build with `--no-default-features` to leave it out; macOS uses Metal instead, so build there with `--no-default-features`;
- **FFmpeg 6.0 – 9.0** development files (`libavcodec`, `libavformat`, `libavutil`, `libswresample`), plus libclang for the bindings;
- the `ffmpeg` program for exporting. Motionsmith looks for it in `MOTIONSMITH_FFMPEG`, next to its own executable (or in the macOS app's Resources), in the Homebrew / MacPorts folders on macOS, and finally on the `PATH`.

```sh
cargo run --release                 # open the editor
cargo run --release -- my.msproj    # open a project (or a media file)
```

**Linux** (Fedora: `dnf install ffmpeg-free-devel clang cmake alsa-lib-devel`;
Debian/Ubuntu: `apt install libavcodec-dev libavformat-dev libavutil-dev libswresample-dev libavfilter-dev libavdevice-dev libswscale-dev ffmpeg clang cmake pkg-config libasound2-dev`):
`cargo build --release`.

**Windows**: install Visual Studio Build Tools (C++), CMake and LLVM (`winget install LLVM.LLVM`), download a *shared* FFmpeg build (for example `ffmpeg-n8.1-latest-win64-gpl-shared-8.1.zip` from the FFmpeg-Builds GitHub releases), then

```powershell
powershell -ExecutionPolicy Bypass -File packaging\windows\build.ps1 -FFmpegDir C:\path\to\ffmpeg
```

This builds `target\release\Motionsmith\` (the .exe with its icon, the FFmpeg DLLs and `ffmpeg.exe`) and a portable zip. Release builds have no console window; command-line use (`motionsmith render …`) still prints to the terminal it was started from. If the build stops in `whisper-rs-sys` with *FTK1011 … cannot find the path specified*, the project folder's path is too long for Windows: set a short build folder first (`$env:CARGO_TARGET_DIR = "C:\t"`); the packages then land in `C:\t\release\`.

**macOS** (Apple silicon only): `brew install ffmpeg pkg-config cmake` (and optionally `dylibbundler`), then

```sh
packaging/macos/make-app.sh          # target/release/Motionsmith.app
packaging/macos/make-app.sh --dmg    # …and a .dmg
```

Intel Macs are no longer supported: Homebrew, which provides FFmpeg there, stopped publishing prebuilt Intel macOS packages in August 2026. Building for `x86_64-apple-darwin` stops with a message, and so does `make-app.sh` on an Intel Mac. The app is marked arm64-only.

The bundle declares the `.msproj` document type with its own icon. Set `FFMPEG=/path/to/static/ffmpeg` to ship a self-contained ffmpeg inside the app; with `dylibbundler` installed the FFmpeg libraries are copied into the bundle too.

**CI**: `.github/workflows/build.yml` builds and tests on all three systems and uploads the Linux binary, the Windows zip and the macOS (Apple silicon) .dmg.

### Command line rendering

```sh
motionsmith render project.msproj out.mp4 [--format mp4|hevc|av1|webm|prores|ffv1|gif|png|m4a|mp3|wav|flac]
                                          [--quality draft|good|high|best] [--size 1280x720]
                                          [--hw off|auto|nvenc|qsv|amf|vaapi|videotoolbox]
motionsmith slideshow out.mp4 a.mp4 b.png c.mkv music.mp3   # quick montage + saves out.msproj
motionsmith bench-playback project.msproj [--from S] [--seconds N] [--size WxH] [--mode gpu|cpu|both]
```

`bench-playback` renders a stretch of the timeline as fast as it can, the way the Monitor does during playback, on the GPU, on the processor or both. It prints frames per second, the average and slowest frame and the 1 % low, and appends the result to `playback.log` in the config folder. `render` composites on the GPU too when GPU rendering is on in Preferences.

## Features

**Editing**
- Unlimited video and audio tracks. Upper video tracks composite over lower ones.
- Drag media, titles, colour boards, effects and transitions from the library onto the timeline.
- **Media tiles show the video's first frame**, a sound file shows its waveform, and a video never shows its waveform instead of its picture. The first frame is decoded first, then the filmstrip. Thumbnails, filmstrips and waveforms are **kept on disk** (`media/` in the cache folder, e.g. `~/.cache/motionsmith/media/`), named after the file's path, size and modification time. A project reopens with all its pictures and waveforms at once, and an edited or replaced file is analysed again.
- **Clicking an imported video** previews it in the Monitor with its **sound's waveform under the picture**, the played part highlighted. Click or drag the waveform to move through the clip.
- Video with sound creates linked video and audio clips. Alt+click selects one side only.
- Move clips (including between tracks), trim either edge, split, ripple delete,
  close gaps, insert space, copy/cut/paste/duplicate, and marquee selection.
- Snapping to clip edges, markers, the playhead and the In/Out range, on **both the left and the right edge** of everything dragged: moved clips (each one of a multi-clip selection) and items dropped from the library (media, titles, graphics, particles, stock). A snapped edge lands exactly on its point. Ripple trimming is optional.
- **Clip badges** on the timeline: **fx** (with the count when there are several) on clips with effects, or audio effects on sound clips; **track** on clips with motion-tracking data (with the tracker count when there are several); **◐ matte** / **used as matte** for track mattes.
- Speed changes from 5% to 1600%, reverse playback and enable/disable per clip.
- **Colour labels** on clips and tracks (right-click ▸ Colour). A labelled clip's header is painted in the label colour, with dark or light text, whichever reads better. Its body is tinted, it gets a band down its left edge and its outline takes the colour. A labelled track gets a tinted header with a wide colour band, and its whole lane is lightly tinted.
- Times are shown as **hours:minutes:seconds:frames** (`00:01:23:12`) everywhere: the timeline ruler and tooltips, the Monitor, the keyframe editor and the duration on media, stock and library tiles.
- Markers (named and coloured), an In/Out work area, and loop playback.
- Undo and redo for every change.

**Motion & keyframes (AE-style)**
- Position, scale, independent width/height scale, rotation, anchor point and opacity.
- A stopwatch on every animatable property, previous/add/next keyframe buttons,
  and keyframe diamonds on clips in the timeline.
- Easing per keyframe: Linear, Ease In, Ease Out, Easy Ease, Hold, Overshoot, Bounce and Elastic.
- **Speed curves everywhere**: the same curves (Linear, Ease In, Ease Out, Easy Ease, Overshoot, Bounce, Elastic) can be chosen for motion paths, particle paths, transitions, animation presets and title animations. Each menu entry shows a small graph of its curve.
- On-canvas handles: drag a layer to move it (Shift locks the axis), drag a corner to scale,
  drag the orange knob to rotate (Shift snaps to 15°).
- One-click presets: Ken Burns zoom in/out, pan, fade in/out, spin and picture-in-picture.
- Fit / Fill / Stretch / Original sizing, crop, and 12 blend modes.
  - **Motion paths** (Properties ▸ Motion ▸ Motion Path, and *Motion path* for each layer in the Motion Designer): the clip or layer travels along a path, either a ready-made shape (line, wave, arc, circle, spiral, figure eight, zigzag, heart) or an SVG drawing. You choose where it starts and ends along the path (percent), a delay, the travel time (or the whole clip), the speed curve (any of the speed curves above), *Turn with the path* and *Repeat*. Position then offsets it from the path. The path is moved, resized and turned in the frame with Offset, Size and Turn, and can be reversed. While the clip is selected, the Monitor draws its path in yellow with a ring where the clip is now. In the Motion Designer, the Repeater's delay makes the copies follow each other along the path.
  - **SVG paths**: *Load SVG…* uses the line named **path**: an element whose id, Inkscape label, Illustrator layer name or `<title>` is `path` (also `path-1`, `Path 2`, `motion_path`…, but not Inkscape's automatic `path1234`). It can be a line, a polyline, a curve, a shape or a group of them, and it is read with all its transforms. It can be hidden or have no stroke, so a guide line in a drawing works. Without one, the drawing's first line is used, and the panel says which. The drawing's canvas is fitted into the frame without stretching. The points are stored in the project, so the SVG isn't needed afterwards; ⟳ reads it again after you edit it.
  - **Recenter after cropping** (Properties ▸ Motion ▸ Crop): what's left after cropping moves to where the picture's centre was, and rotation and scale turn around its middle. Off, a crop leaves the rest where it was. *Reset crop* clears the four sides.
- Adjustment layers apply their effects to every track below them.

**Effects (91)**
- Colour: Brightness & Contrast, Exposure, Hue/Saturation, Vibrance, Temperature & Tint,
  Levels, Lift/Gamma/Gain, Tint, Black & White, Sepia, Invert, Posterize, Threshold.
- Blur & sharpen: Gaussian, Directional, Sharpen.
- Stylize: Vignette, Glow, Drop Shadow, Mosaic, Noise/Grain, Find Edges, Emboss,
  Chromatic Aberration, Old Film, Low Frame Rate (holds each picture for 1/N s, 1–30 fps, with optional *Stutter* that jitters the hold lengths like hand-cranked or dropped-frame footage; on a track it holds the whole track).
- Keying: Chroma Key (with spill suppression), Luma Key.
- Distort: Mirror/Flip, Wave Warp, Twirl, Fisheye, Kaleidoscope, Water Ripple, Camera Shake, Mirror Split.
- Film & retro: VHS, Digital Glitch, CRT Scanlines, Night Vision, Thermal, Faded Film.
- Artistic: Cartoon, Pencil Sketch, Halftone, Duotone, Color Splash, Pixel Art.
- Blur: Zoom Blur, Spin Blur, Tilt-Shift.
- Light & particles: Light Leak, Letterbox, Lens Flare, Snow, Rain (amount, drop length, **drop size**, speed and angle), Sparkles, Neon Edges.
- Weather: **Rain on Window** (water beads that work as little lenses, drops that form and dry, trickles that leave clear trails), **Shower Glass** (steamy glass, streams wiping clear streaks, a rippling water sheet), **Mist** (low, drifting wisps) and **Fog** (thicker with distance, drifting patches, glowing lights).
- Pro colour: Shadows / Highlights, Clarity, Dehaze, HSL Secondary (selective colour), Color Replace.
- More distort & stylize: Lens Distortion, Tile / Motion Tile, Polar Coordinates (tiny planet), Strobe Light, Retro Dither.
- Lens & punchy colour: **Lens Defocus** (an out-of-focus camera lens: bokeh discs shaped by a round, hexagon, octagon or cat's-eye iris, glowing highlights, an optional sharp centre and colour fringing), **Oversaturate** (with colour bleed and skin protection), **Over-Contrast** (crushed blacks, blown whites), **Hue / Tint**, and **Hue, Tint, Lightness, Saturation & Contrast** in one effect.
- Comic & cartoon: **Comic Book** (modern, vintage newsprint or pop-art printing: ink lines, flat colour levels and halftone dots), **Manga** (black-and-white with dot, line or cross-hatch screentones), **Cel Shade** (flat cartoon shading with outlines), **Speed Lines** (animated radial action lines around a clear centre) and **Comic Panel** (shows the clip inside a bordered, optionally slanted panel, with zoom and pan).

**Old Film** has a look (sepia, black & white or faded colour), grain, scratches that drift and break, dust and hair, gate weave with the odd frame jump, flicker with uneven exposure, and a burnt vignette. Defects change at 18 fps, like a real projector. **Halftone** can print in black ink or in colour, with real CMYK screens at four angles.

Every effect parameter can be keyframed, and effects can be reordered, reset or bypassed.

**Transitions (47)**: adds Flash, Glitch, Film Burn, Light Leak, Luma Fade, Noise Dissolve, Whip Pan, Zoom Blur, Twirl, Ripple, Squeeze, Card Flip, Rotate In, Split Open, Diagonal Wipe, Heart, Star, Mosaic Tiles and Band Slide to the originals, which are: dissolves, dips, wipes, slides, pushes, irises, clock,
barn doors, blinds, checkerboard, cross zoom, zoom, spin and pixelate. Each has an
adjustable duration, edge softness and a *Speed* curve (Properties, when the transition is selected: Ease In
starts slowly, Bounce bounces at the end; Linear by default). A transition placed on a cut cross-fades
the video and audio of both clips. At a clip's start or end with no neighbouring
clip, it fades from or to transparent. On the timeline each transition is a solid block with a bowtie
mark and its name when there is room. It stays at least 14 px wide when zoomed out,
so it can still be seen and clicked.

**Titles**: presets include lower thirds, subtitles, neon, cinematic, rolling credits, a sticker,
breaking news, speech and thought bubbles, ribbon banner, price tag, arrow callout, hexagon badge,
and comic ones: **POW!, BAM!, ZAP!** bursts, a shout bubble, a comic speech balloon and a "Meanwhile…" caption box.
You can choose any system font and set size, bold/italic, alignment, line and letter spacing,
outline, soft shadow and a background box. Text animations: Fade, Typewriter, Word by Word,
Slide, Pop, Blur In and Rolling Credits. *Speed* (next to *In/Out length*) replaces the animations' own
curves with any speed curve. Exits run the curve forward in time too: an Ease In exit starts slowly and speeds away.
- **Box shapes**: rectangle, pill, slanted, cut corners, hexagon, arrow, tag, ribbon, speech bubble,
  thought bubble, ellipse, underline, brackets, **comic burst** and **comic shout bubble**, each with an optional border (width and colour).
- **Custom boxes**: pick any PNG, JPG, WebP or SVG picture. It stretches to fit the text while its ends
  keep their shape (*Keep ends* %), shown in its own colours or tinted with the box colour.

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
Optional **hardware encoding** (NVIDIA NVENC, Intel Quick Sync, AMD AMF, VA-API on Linux, VideoToolbox on macOS; see *Hardware acceleration*). The export screen shows a live preview and an ETA.

## Creative tools (After Effects / DaVinci Resolve style)

Every creator is available from the library's **Create** room (✏), from buttons in the matching
rooms (Effects, Transitions, Particles, Motion), from the Properties panel when no clip is selected,
and from the **Tools** menu.

- **Motion Designer** (🎬, motion graphics / motion design): build animated graphics from layers.
  - Layer types: rectangle (rounded), ellipse, star, polygon, line, ring/arc, text and **icons** (thumbs up, bell, heart, play, cursor, check, share, comment, fire, lightning, bookmark, music note, pin, arrow, and cartoon ones: star, sparkle, exclamation, question mark, light bulb, anger mark, sweat drop and Zzz).
  - **Loops**: a graphic can loop or ping-pong on the timeline, and each layer can loop its own keyframes (every N seconds, or up to its last keyframe).
  - Keyframeable position, scale, rotation, opacity and **trim / reveal** (trim paths: lines draw on, rings sweep, text types on).
  - Fill, stroke, additive glow, layer in/out times and an anchor offset.
  - **Repeater**: copies with per-copy offset, rotation, scale, opacity and time delay.
  - The preview has play/pause, a time slider and a **🔁 Loop** toggle that replays the graphic continuously while you edit it.
  - 30 presets: shape burst, swipe bars, lower third, pulse rings, loading dots, spinning star, circle timer, hexagon row, and social ones: **Like button, Subscribe button, Like & Subscribe, Notification bell, Breaking News** (with a looping ticker and LIVE badge), **Live badge, Heart burst, Comment & Share and Swipe up**, and cartoon ones: **Idea!, Surprise!, Confused ?, Angry, Sweat Drop, Sleepy Zzz, Dizzy Stars, Sparkles, Comic POW!, Comic BOOM! and Comic WHAM!**. Save your own as templates.
  - Graphics are a clip type of their own (**Motion** room, drag to the timeline) and are designed on a 1920-wide canvas, so they scale with any project resolution.
  - The **📈 Keyframes** panel shows the selected layer's keyframe lanes with a value graph (drag keys, change easing).
  - *Open in node graph* places the graphic in a node graph so you can add effects, mattes and merges on top.
- **Stinger Creator** (⚡): a transition that hard-cuts to the next shot while a full-frame animation covers the frame.
  - Ready-made stingers (**Bar Wipe**, **Circle Burst**) are real transitions in the **Transitions room ▸ Stingers**: drag one onto a cut (or double-click with a clip selected) and it is centred on the cut like any transition. Right-click ▸ *Edit a copy in the Stinger Creator* to make your own version.
  - The stinger can be a motion graphic or a **video file**: with an alpha channel, on a green or blue screen (built-in keyer with spill suppression), or on black (screen blend).
  - Set the cut point, preview it live, match the duration to the video, and save it to *My Transitions*.
- **Effects Creator** (✏): chain any effects (each with mix, mask and keyframes) and preview them on the current frame with a before/after split.
  - 7 starter looks. Save chains to **My Effects** in the Effects room, then drag them onto clips.
  - *Load from selected clip* turns an existing clip's effect stack into a preset.
- **Node graph** (🔀, Effects Creator ▸ Node graph, or Tools ▸ Node Graph Editor): build effects as a graph, like Fusion or Nuke.
  - Nodes: Input, Output, Effect (any effect stack), Merge (blend mode + opacity), Mix, Matte (alpha / luma / inverted), Transform, Motion graphic, Solid and Gradient.
  - Drag from an output port to an input port to connect; click a connected input to unplug it. Right-click the canvas to add a node; Del removes the selected node; drag the background to pan, wheel to zoom, double-click to fit.
  - Graph presets: empty, glowing motion graphic over clip, neon outline + clarity, colour spotlight (luma matte) and framed picture over blurred copy. *Stack → graph* converts the current chain.
  - Graphs are saved with *My Effects* and applied as a **Node Graph** effect; its card in Properties has *Edit node graph…*, which reopens it and updates the clip.
- **Motion Tracker** (🎯, Tools ▸ Motion Tracker, or Properties ▸ Motion ▸ Track motion…): point tracking on video clips.
  - Place the yellow box on a detailed spot in the Monitor, then track forward or backward. Tracking runs in the background with sub-pixel matching and stops when it loses the target.
  - When AI features use the GPU, large search areas are matched on the graphics card (one thread per offset): 4 ms instead of 13 ms a frame for the widest search, with the same positions and scores as the processor. Small searches stay on the processor, where they are quicker than the trip to the card.
  - The path, pattern box and search area are drawn on the Monitor; drag the box at any frame to correct the track.
  - **Inverted coordinates**: *Invert X* / *Invert Y* (step 3) apply the tracked motion mirrored on that axis. An attached clip then moves the opposite way (the point goes right, the clip goes left: mirror effects, parallax, counter-motion), and *Stabilize* follows the motion on that axis instead of countering it.
  - **Attach** another clip (title, graphic, image…) so it follows the track, or **Stabilize** the tracked clip with an adjustable zoom.

- **Comic Page Layout** (🗯, Tools ▸ Comic Page Layout, the Create room or the command palette): turns the selected video clips into the panels of a comic page.
  - 10 page templates (two side by side, stacked or slanted, three strips, big + two, wide + three, four and six grids), with page margin, gutter, border width and colour.
  - Each clip gets a **Comic Panel** effect (fine-tune its zoom, pan and border in Properties ▸ Effects) and can get a Comic Book, Manga or Cel Shade look.
  - *Stack the clips* moves them to start together, each on its own track (linked audio follows), so all panels play at once. A paper-coloured board is added on a track below.
- **Record Audio** (🎙, Alt+R, the timeline's microphone button or Tools ▸ Record audio): records a voice-over from any microphone or audio interface onto a new audio track, starting at the playhead.
  - Level meter with a −12 dB guide, optional 3-second count-in, and *play along* to hear the project while recording. A red band on the timeline shows the take being recorded.
  - Takes are saved as 24-bit WAV files in a `Recordings` folder next to the project (`~/Videos/Motionsmith/Recordings` for unsaved projects) and placed on a "Voice-over" track.
  - A microphone plugged into one input of a stereo interface is saved as a centred mono voice, not left-only. You are warned if the take clipped.
- **Particle Creator** (Tools ▸ Particle Creator or the Particles room) adds a particle generator clip.
  - Emitters: point, line, box, ring, or the top/bottom edge of the frame.
  - Physics: rate, bursts, lifetime, speed, spread, gravity, wind, drag and turbulence.
  - **Paths** (Path section): a ready-made shape or an SVG's line named **path** (see Motion paths), used in one of three ways. *Born along the path*: particles appear anywhere on the line, then fly as usual. *Flow along the path*: each particle travels the line from start to end over its lifetime, with turbulence on top. *Emitter moves along the path*: the emitter, with its shape, travels the line in a set time, once or repeating, and leaves a trail. When flowing or moving the emitter, *Speed* sets the curve of the travel (for example Ease In: slow at the start, then faster). *Path width* spreads particles across the line. Everything is still simulated on the GPU and matches the processor.
  - **Path editor** (under the path, in the Particle Creator and in Properties ▸ Particles; also for motion paths):
    - **✎ Edit points** turns any path into a few editable points: a ready-made shape, an SVG line or a drawn path (a curve becomes a smooth curve through a handful of points, a zigzag keeps its corners).
    - Drag a point to move it, click on the line to add a point there (elsewhere to add one at the end), and right-click a point to remove it.
    - **✏ Draw** sketches a new path with the mouse, simplified to a few points.
    - *Smooth* (a curve through the points, or straight lines) and *Closed* (a loop) apply to the edited points. Offset, Size and Turn still place the whole path. The selected particle clip's path is shown dashed in the Monitor.
  - Shapes: glow, circle, square, star, spark, ring, heart, confetti, smoke, flame, leaf and custom pictures.
  - Colour (start, optional middle, end) and size over life, spin, and additive blending.
  - 22 presets: fireworks, confetti, snow, rain, embers, magic dust, bubbles, smoke, hearts, fountain, **fire, torch flame, wall of fire, campfire sparks, explosion**, fireflies, falling leaves, cherry blossoms, warp speed, gold glitter rain, party balloons and blizzard. You can save your own.
- **Mask Creator** (Properties ▸ Masks): rectangle, ellipse and pen masks that move with the clip.
  - Modes: add, subtract, intersect and difference.
  - Feather, expansion, opacity and rotation are all keyframeable, and masks can be inverted.
  - Edit masks directly in the viewer: drag shapes and handles. With the pen, click to add points and right-click a point to delete it.
- **Transition Creator** (Tools ▸ Transition Creator): design a transition with a live preview, then save it to *My Transitions*.
  - 12 reveal patterns, including a hard cut for stingers.
  - Scale, rotation, movement and fade for both the outgoing and incoming clip.
  - Blur, flash, glowing edge and easing.
  - **Motion graphic overlay**: draw any motion preset, template or Motion Designer graphic over the transition.
- **Color Wheels**: Resolve-style lift / gamma / gain / offset trackballs with contrast, pivot and saturation.
- **LUTs**: load any 3D `.cube` file.
- **Expressions**: right-click any property name for `wiggle(freq, amp)`.
- **Motion blur** per clip, with samples and shutter angle.
- **Track mattes**: alpha, luma and inverted mattes, using the track above.

## Pro tools

These are Motionsmith's own tools for jobs that editors usually buy plug-ins for.

- **Film Emulation** (effect): 10 original film stocks. Each stock sets the tone curve, colour response, split toning, fade, grain and halation. You can adjust the strength, exposure, grain and halation.
- **Optical effects**: Halation, Diffusion, Light Rays, Star Glint, Prism (chromatic dispersion) and Skin Smoothing, which detects skin tones.
- **Looks**: 14 one-click grades in the Effects room. Each look is a chain of ordinary effects, so you can edit it afterwards.
- **Retiming & Noise Reduction** (Properties of a video clip):
  - *Frame interpolation* (Nearest, Frame blend or Optical flow) for smooth slow motion. Optical flow uses pyramidal Lucas–Kanade motion estimation in both directions, with an occlusion check.
  - *Video noise reduction* (temporal + spatial) with optional motion compensation.
- **Audio repair** (🩹 Repair menu in the audio effects): De-noise (it learns the noise profile itself), De-reverb, De-hum (50/60 Hz plus harmonics), De-click, De-clip and De-ess. There are also *Dialogue repair* presets. Playback compensates for the latency these effects add.
- **Animate room** (〰): 31 animation presets for any clip: In, Out and Loop (fade, slide, zoom, pop, elastic, shake, pulse, orbit…). Hover a tile to see it move, click it to preview, and double-click or drag it onto a clip to apply it. The preview plays the animation on the selected clip (picture, video, particles, graphic…), or on the animation's name when nothing is selected. The presets write ordinary keyframes. *Speed* (next to *In / out length*) sets the curve of every preset applied after it, and the tiles preview it; *Preset's own* keeps each preset's curves (a pop overshoots, a drop bounces).
- **Scopes** panel (📊): waveform, RGB parade, vectorscope with skin-tone line, and histogram.
- **Workspaces** (☰ in the top bar): Editing, Premiere Pro style, After Effects style, Pinnacle Studio style, Color, Effects, Motion and Audio.

## Faces, speech and subtitles

- **Face blur** (Properties ▸ *Faces* of a video or picture clip). *Find faces* analyses the clip in the background, then lists every person with a thumbnail and screen time.
  - Faces are followed as they move, and the same person is **recognised again after a cut** or when they come back later.
  - Three modes: **1 · Blur one face** (pick a person), **2 · Blur the faces I pick**, **3 · Blur all faces except the ones I pick** (new people are hidden automatically).
  - Look: *Blur*, *Pixelate* or *Solid colour*, with strength, grow and soft edge. Face boxes and names are shown in the Monitor while the tab is open; *⏵ Go to* jumps to a person's best shot.
  - Precision (5 / 10 / 25 looks per second) and sensitivity can be set before analysing.
  - Runs locally with YuNet (detection) and SFace (recognition) from the OpenCV model zoo: on the graphics card when *Preferences ▸ Performance ▸ AI features* is set to GPU (the default), else on the processor with the pure-Rust `tract` engine. On an RX 6750 XT a detection takes 5 ms instead of 49 ms and an identity 4 ms instead of 36 ms, with the same faces and identities. The models (38 MB) are downloaded once from Hugging Face; no picture leaves the computer.
- **Background removal** (Properties ▸ *Background* of a video or picture clip): cuts the subject out like a green screen, without one.
  - Subject: the main subject of the frame, or **draw a box** around the person or object in the Monitor. The subject is followed as it moves.
  - Background: *transparent* (the tracks below show through), *blur*, *solid colour* or *greyscale*. Edges can be snapped to fine detail (hair), shrunk or grown and softened; *Show matte* displays the mask.
  - Two models: *Fast* (U²-Net small, 4.6 MB) and *Quality* (44 MB). Analysis runs in the background on all CPU cores; the result is stored in the cache folder, so playback and export stay fast.
  - Runs on this computer: on the graphics card when AI features use the GPU (the default), else on the processor with the `tract` engine. On the card *Fast* takes 46 ms a frame instead of 675 ms and *Quality* 140 ms instead of 7.3 s. The models are downloaded once from GitHub (rembg releases); no picture leaves the computer.
- **Speech to text** (💬 Subtitles panel ▸ *Auto subtitles*). Runs OpenAI Whisper (whisper.cpp) on this computer: about 100 languages, detected automatically or chosen, with optional translation into English.
  - Source: whole timeline, In/Out range or the selected clips. Line length, accuracy (Tiny 75 MB … Large v3 3 GB) and replace/append are adjustable.
  - Runs on the graphics card (whisper.cpp's Vulkan backend, Metal on macOS) when *Preferences ▸ Performance ▸ AI features* is set to GPU, the default; the heaviest model, *Large v3*, is then the default. On the processor *Small* is the default.
  - Caption timing is snapped to the speech, and the model is downloaded on first use.
- **Subtitles** (💬 Subtitles panel, Tools menu or the command palette): **several languages for the same video** (for example English, French, Spanish and Japanese), each one a track in the language table.
  - **Regional variants**: English (United States, United Kingdom, Canada, Australia, New Zealand, Ireland, India, South Africa), French (France, Canada, Belgium, Switzerland), Spanish (Spain, Mexico, Latin America, Argentina, Colombia, United States), Portuguese (Portugal, Brazil), German, Chinese (Simplified / Traditional, Taiwan, Hong Kong) and more. They use standard tags such as `fr-CA` or `en-AU`.
  - The table shows each language's caption count. **Monitor** chooses which languages appear over the preview (right-click a language and pick *Show only this language*). **Export** chooses which languages go into the exported file.
  - **➕ Add language ▸ Same timing as …** creates a translation track. It copies the timings of an existing language, and the cue list shows the original text as a guide, with a progress count ("Translation of English: 3 / 12 done").
  - Edit captions in a list (times, *set to playhead*, text), add one at the playhead, and import several `.srt` / `.vtt` files at once. The language is guessed from file names such as `movie.fr-CA.srt`.
  - Export one language as SRT (YouTube, VLC, most players) or WebVTT, or export *all languages* as one file each.
  - Auto subtitles can be labelled with a regional variant (e.g. Whisper "French" → *French (Canada)*).
  - Captions are drawn over the Monitor, or **burned in** with their own style (size, colour, outline, box, position). Several shown or burned languages stack instead of overlapping. Japanese, Chinese, Korean, Arabic and other scripts automatically use a system font that has their characters.
  - On export, every exported language becomes a **selectable subtitle stream** with its language tag (MP4/MOV: `mov_text` with 3-letter codes, MKV: SRT and WebM: WebVTT keep the regional tag such as `fr-CA`). VLC, YouTube and other players show them by language. Optional `name.<lang>.srt` sidecar files are written too.
- **RNNoise** (audio effect, 🩹 Repair menu): the RNNoise neural voice denoiser (via `nnnoiseless`, pure Rust). It has a mix control, an optional voice-activity gate with gate depth, and latency compensation.
- **Custom particle shapes**: particles can use any PNG, JPG, WebP or SVG picture (*Custom image* shape), in their own colours or tinted with the particle colour.

## Pitch, preview sound and proxies

- **Pitch** (Properties ▸ *Audio* ▸ *Pitch*): shift a clip's pitch by semitones plus a fine tune in cents (±24 semitones, two octaves). **Keep pitch when the speed changes** is on by default, so a clip played at 2× or 0.5× keeps its natural voice; turn it off for the classic tape effect. There is also a **Pitch Shift** audio effect (semitones, fine tune, mix) for clips and tracks. Both use a phase vocoder, and playback compensates for the latency it adds.
- **Sound in the video preview**: clicking a video in the Media library or in the Stock room plays it in the Monitor **with its sound** when it has any. The picture starts at once and the sound joins as soon as it has been decoded.
- **Proxies** (*Proxy* button under the Monitor, Preferences ▸ ⚡ *Performance*): lighter copies of big videos (540p, 720p, half or quarter size, H.264 tuned for fast decoding) used for playback and scrubbing. They can be turned on or off at any time.
  - Made automatically for videos on the **timeline**, **imported media** (off by default) and **downloaded stock videos**, for videos taller than a chosen height (any, 720, 1080 or 1440). You can also create one by right-clicking a video in the Media library, or create proxies for every video in the project.
  - A green **P** on a Media tile marks a ready proxy, and a progress bar shows one being made. The Monitor shows the progress too.
  - With proxies on, the Monitor (in *Auto* quality) and the library previews of effects, titles, transitions and graphics also render at the proxy size, so effects stay fast too. Choose *Full* quality to see full resolution.
  - Exports, face analysis and tracking always use the original files.
  - Proxies are stored in the cache folder (`~/.cache/motionsmith/proxies`, `%LOCALAPPDATA%\Motionsmith\cache\proxies`, `~/Library/Caches/Motionsmith/proxies`) or a folder you choose. They are recreated if the original file changes.

## Timeline cache (render preview)

Heavy effects, titles, particles and graphics are rendered once into short video files, and the sound into separate audio files, so playback stays smooth.
- **Automatic**: ¾ of a second after the last change (and when playback stops), the timeline is cached in the background, **starting at the playhead** and moving forward (what comes before it follows at a third of the pace). Only the parts that changed are rendered again; playback or a new edit stops the automatic run, which picks up again afterwards. Turn it off in Preferences ▸ ⚡ *Performance* ▸ *Automatic*.
- **Timeline toolbar**: **⚡ Cache** turns the cache on or off (off = the Monitor always renders live and nothing is cached), **⟳** creates the cache now for the In/Out range or the whole timeline (it shows the percentage while working; click to stop), **⌫** deletes it. The same is in *Timeline ▸ Render the timeline cache* (**Ctrl+Enter**) / *Delete timeline cache*. A loading bar in the status bar shows the progress and time left (✖ stops it; finished parts are kept).
- A **green line** on the ruler marks cached picture, a **blue line** cached sound.
- **Edits only re-render what they change.** The picture is cut into 1-second segments; each is named after what its frames *look like* — the source frame on screen, every keyframe's value at that moment, the transition in progress — not after the clip's settings. So **splitting a clip** (or trimming its far end) keeps its cache: the picture is the same. Titles, particles and motion graphics play in clip time and really restart in the second part of a split, so that part (and a title's out-animation) is rendered again.
- **Fast**: all workers render the same segment together, each a slice of it, while the previous one is encoded, so segments are ready one after another (the first in well under a second on a heavy timeline) instead of all at the end.
- **Sound cache**: the final mix (all tracks, effects, fades, master) is stored in 5-second blocks as lossless FLAC files in `My film.mscache/audio/`, rendered with a second of lead-in so echo and reverb tails stay continuous. Blocks are keyed by what they sound like, so splits keep them too. During playback the blocks around the playhead are loaded in the background; where a block is missing or stale the mix runs live. The status bar shows *🔊 on (cached)* while cached sound plays.
- The picture segments are H.264 videos (tuned for fast decoding, about 5× smaller than one picture per frame) in a folder next to the project: `My film.msproj` → `My film.mscache/` (unsaved projects use the app cache folder). **Delete that folder**, or use ⌫, to render everything again.
- Preferences ▸ ⚡ *Performance* ▸ *Timeline cache*: cache on/off, automatic on/off, cache size (½ of the project size, 720p or full size), encode on GPU (default) or CPU, the folder, its size on disk, Cache now and Delete. Exports always render from the original files.
- **Library previews are pre-rendered too**: clicking an effect, transition, title, particle preset or motion graphic first renders all its frames in the background ("Preparing preview…" with a loading bar), then plays them smoothly in a loop.

## CPU limit

Preferences ▸ ⚡ *Performance* ▸ *Processor* ▸ **CPU limit** (80 % by default, 10–100 %) sets how much of the processor Motionsmith may use: e.g. 50 % on a 16-thread CPU uses at most 8 threads. The Monitor, timeline cache, library previews and exports follow a new limit at once; FFmpeg encodes (exports, proxies, cache), video decoding, background removal and speech to text get the same thread count. Other background work uses the limit set when the app started.

## Playback performance

Motionsmith borrows the playback tricks of the big editors:

- **GPU rendering** (like Premiere's Mercury Playback Engine or Resolve's GPU image processing, on by default): the Monitor's frames are put together on the graphics card, while playing and while paused, so a paused frame looks exactly like the same frame during playback. Each clip's picture is drawn with its position, scale, rotation and opacity, its colour effects run, and the 12 blend modes and track opacity are applied there. The finished frame stays on the GPU and the Monitor shows it as it is. Paused frames and frames the Scopes look at are copied back to memory for the scopes and tools. Turn it off in Preferences ▸ ⚡ *Performance* ▸ *Playback*. The status bar shows *render … ms (GPU)*. On a 1080p grading timeline (graded video, a rotated picture-in-picture and a title) a frame takes 2 ms instead of 35 ms on the processor; on a timeline with masks, effect masks, transitions, Snow and particles, 22 ms instead of 49 ms.
  - **Video colour conversion on the GPU**: decoded video frames go to the card as they come from the decoder (YUV planes: 4:2:0, 4:2:2, 4:4:4, NV12/NV21, 8 to 16 bits, limited or full range, BT.601/709/2020), and a shader turns them into RGB. The processor no longer converts every pixel.
  - **Effects on the GPU**: every built-in effect runs as shader passes (colour effects fused into one pass; blurs, glows, keys, distortions, lens, stylise, comic and manga, weather, film looks…), on clips, tracks and adjustment layers, with its mix amount and effect mask. Node-graph effects run on the card too, node by node, motion-graphic nodes included. Each effect is tested against the processor's result at several settings.
  - **Crop and masks on the GPU**: rectangle, ellipse and pen masks (all four modes, feather, expansion, opacity, invert) are cut in the shader, per source pixel, as the processor does.
  - **Transitions, motion blur, track mattes, adjustment layers and burned-in subtitles on the GPU**: all 47 built-in transitions and designed transitions are drawn on the card (the two clips are drawn on their own, then combined; a designed transition's stinger or motion graphic is laid over them); motion blur averages its samples there; mattes and adjustment layers work on the card's textures; captions are drawn once per caption and reused.
  - Everything above gives the same picture as the processor, within 1/255 (checked by tests for every effect, transition, mask mode and matte mode).
  - **Optical-flow slow motion and noise reduction on the GPU**: in-between frames (*Frame interpolation ▸ Optical flow*) and motion-compensated noise reduction are computed on the card (pyramidal Lucas–Kanade flow, warping and blending), the same steps as on the processor; a 1080p in-between frame takes 20 ms instead of 70 ms.
  - **Drawn on the GPU**: colour boards, gradients and shapes; **particles**, simulated on the card (each particle's path, size, colour and spin, then drawn tile by tile in birth order; the processor only lists which particles may be alive) at 8 ms instead of 31 ms a 1080p frame for a busy system; **titles** (outline and bold, all box shapes, gradients, shadow, glow and animation blur on the card; only the glyph shapes come from the processor); **motion graphics** (every shape, icon and repeater copy in one pass, 3 ms instead of 13 ms at 1080p). All match the processor within 1/255.
  - **Face blur and background removal on the GPU**: the face rectangles and the matte (from the detection models) are applied to the frame on the card, right after its YUV conversion: blur, pixelate and solid styles, the matte's guided-filter edges, choke, feather and replacement background. A 1080p frame with faces and a cut-out takes 25 ms instead of 160 ms.
  - **OpenFX plug-ins**: a plug-in is third-party processor code, so it runs on the processor. Only that clip is drawn there, up to its last plug-in; effects after the plug-in, the other tracks and the compositing stay on the GPU. Before, one plug-in sent the whole track to the processor. Plug-ins that render with OpenGL, CUDA, Metal or OpenCL are offered processor rendering only.
  - **Still on the processor** (and handed to the GPU as finished layers): frame blending, stinger video frames, a clip with both a plug-in and motion blur, and the glyph shapes of titles. Video decoding uses the graphics card when *GPU video decoding* is on.
  - **Playback FPS meter** (on by default; show or hide it with the **FPS** button under the Monitor, Ctrl+Shift+F, View ▸ Playback FPS Meter, Find a tool or Preferences ▸ Performance ▸ Playback; hidden, the picture gets its strip back): a one-line strip above the Monitor's picture (it never covers the frame) shows, while playing, the frames per second against the project rate, the 1 % low, how long a frame takes to render and where (GPU, CPU or timeline cache), dropped frames and the GPU/CPU/timeline-cache share. When playback stops, the strip and the status bar show a summary and it is appended to `playback.log` in the config folder (`~/.config/motionsmith/` on Linux), so you can compare GPU and CPU runs. `motionsmith bench-playback` measures the same thing from the command line. On a 1080p test timeline (graded stock video with blur and vignette, an animated title with glow, outline and shadow, and snowfall) the GPU renders 120 frames/s against 11 on the processor.
  - The playhead follows a steady clock that stays locked to the audio. The sound card takes audio in uneven bursts, and before this the picture jumped by a buffer now and then, which skipped frames at 60 fps and above. A 120 fps project now plays at its full rate on a fast-refresh monitor. On a monitor whose refresh rate isn't a multiple of the project rate, frames are shown for one or two refreshes in turn, so the 1 % low sits below the average even when no frame is dropped.
- **Fused colour effects**: a run of per-pixel colour effects in a clip's stack (Brightness/Contrast, Exposure, Hue/Saturation, Vibrance, Temperature, Levels, Lift/Gamma/Gain, Tint, Black & White, Sepia, Invert, Posterize, Threshold, Colour Wheels and 3D LUTs) is done in one pass: one shader pass on the GPU, one read and write of the picture on the CPU. Ten such effects cost about as much as one. Each still clamps and mixes exactly as it does on its own, so the picture is the same.
- **Half-float compositing**: the GPU compositor works in RGBA 16-bit float. Layer pictures are uploaded as half floats (half the bytes of 32-bit floats, converted on all threads with the processor's F16C instructions) and the frame is built in an RGBA16F texture, with results within 1/255 of the processor's 32-bit renderer.
- **Pools instead of per-frame allocation**: the GPU source textures are reused by size from frame to frame, a picture that did not change (a still, a title, a colour board, a LUT) is not uploaded again, and the frame and output textures live as long as the preview size. On the processor, frame buffers go back to a memory pool (up to 1 GB) and are reused by the next frame instead of being allocated and zeroed again.
- **Render-ahead** (like Premiere and Resolve's playback buffering): while one frame is shown, the next one is already being rendered, so frames arrive on time instead of one render late. A seek or an edit drops the frame rendered ahead.
- Also: proxies and a playback-resolution setting (Premiere, Resolve, Vegas, PowerDirector, Pinnacle), the background render cache (Premiere's render previews, Resolve's Smart Cache, Vegas's selective prerender, PowerDirector's preview render), GPU decoding and encoding, and dropping late frames instead of falling behind.

## Hardware acceleration

Preferences ▸ ⚡ *Performance* ▸ *Hardware acceleration*:
- **GPU video decoding** (on by default): H.264, HEVC, VP9, AV1, MPEG-2, VP8 and VC-1 are decoded on the graphics card with VA-API (Linux), D3D11VA / DXVA2 (Windows), VideoToolbox (macOS) or CUDA (NVIDIA). Frames stay frame-accurate. If the GPU can't decode a file, it switches to the CPU on its own. The panel shows how many frames the GPU decoded.
- **Export encoder**: *Off* (software x264 / x265 / SVT-AV1), *Auto*, NVIDIA NVENC, Intel Quick Sync, AMD AMF, VA-API or VideoToolbox, for H.264, H.265 and AV1. Each encoder is tested once with a tiny encode, and those that don't work on this computer are greyed out. The Produce screen can override the choice per export, and the command line takes `--hw`.
- **GPU or CPU for proxies and the timeline cache**: Preferences ▸ ⚡ *Performance* ▸ *Encode on* (in the Timeline cache and Proxies sections) offers **GPU** (default) or **CPU**. On the GPU the graphics card does the whole job, not just the final encode:
  - **Proxies** are decoded, scaled and encoded on the card (VA-API, Quick Sync, NVIDIA CUDA, VideoToolbox). A file the card can't decode is decoded and scaled on the processor and still encoded on the card. With VA-API a 1080p clip takes about 10× less processor time than before (0.2 s instead of 2.4 s for the stock test clip). A proxy of a file without colour tags is read with the same colour matrix as its original (an HD original reads as BT.709, so its smaller proxy no longer turns greener or redder).
  - **Timeline cache**: the frames are composited on the card, like GPU playback: video frames are converted from YUV there and the card draws, colour-grades, runs the GPU effects and blends them. The processor only decodes and prepares what GPU playback leaves to it (see above). The finished frames are then converted to YUV (BT.709) and encoded on the card (VA-API; with the other encoders the YUV conversion stays on the processor). On a 10-second 1080p test timeline (graded clips with masks, effect masks, Snow, VHS, titles, particles and transitions) caching takes 70 % less processor time than on the CPU (27 s instead of 89 s, summed over all threads) and is faster (76 instead of 57 frames/s). The cache still uses the processor up to the CPU limit while it runs; lower the limit to leave more of it free.
  - The page says what runs on the card, e.g. *VA-API on the graphics card: decoded, scaled and encoded there*. The CPU is used only without a working GPU encoder or when a GPU encode fails. Settings saved as *Auto* by older versions now mean GPU.

## OpenFX plug-ins (DaVinci Resolve format)

Motionsmith hosts **OpenFX** image-effect plug-ins (`.ofx.bundle`). This is the plug-in format DaVinci Resolve, Nuke, Vegas and Natron use.
- Search folders: `OFX_PLUGIN_PATH`, `/usr/OFX/Plugins`, `/opt/resolve/OFX/Plugins`, `~/.local/share/OFX/Plugins` (the Windows and macOS standard folders on those systems), plus any folders you add in **Tools › OpenFX Plugins…**.
- Plug-ins are probed in a separate process, so a crashing plug-in can't take the editor down. Results are cached in `ofx_cache.ron`.
- Plug-ins appear in the Effects room and the command palette. Their parameters are keyframeable in Properties.
- Supported: filter and general contexts, 8-bit and float RGBA, and the property, parameter, image effect, memory, multithread, message, progress and time-line suites. Plug-ins that need GPU-only rendering, custom overlays or extra input clips may not work.
- **Premiere Pro / After Effects plug-ins** (`.prm`, `.aex`) can't be loaded. They are Windows/macOS binaries built against Adobe's proprietary host SDK. Most vendors also sell an OpenFX (Resolve) edition of the same plug-in, and that edition works here.

## Stock media (⬇ Stock room)

Search free online libraries without leaving the editor. Click a result to preview it in the Monitor (photos, videos, and music with a waveform and sound). Double-click it, use *Download & add at playhead*, or drag it onto a track: the full-quality file downloads and is imported and placed.

| Library | What | Key |
| --- | --- | --- |
| **Pexels** | photos, videos | free API key from pexels.com/api |
| **Pixabay** | photos, videos | free API key from pixabay.com/api/docs |
| **Public domain** (Openverse) | public-domain / CC0 photos, music and sound effects from museums, archives, Flickr, Wikimedia and Freesound; tick *Include CC BY* for works that need a credit | none |

- Paste your keys under *More… › API keys*. They are saved in `config.ron`, and only your search words and the key are sent to the service.
- Downloads go to a `Stock media` folder next to the project (you can change it). Every download is credited in `CREDITS.txt` there.
- **Mixkit** and **Public Work** have no public API. *More…* opens their websites, and *Import from Downloads…* lists the newest media files in your Downloads folder for one-click import.

## Project file icon

`.msproj` files use the Motionsmith project icon (`assets/motionsmith-file-icon*.svg` / `.ico`) and open in Motionsmith when you double-click them.
- Linux: a `application/x-motionsmith-project` MIME type and icons are installed under `~/.local/share` at start-up, or with `motionsmith install-desktop`.
- Windows: the `.msproj` association and icon are registered for the current user, no admin rights needed. The .exe carries the app icon.
- macOS: the app bundle (`packaging/macos/make-app.sh`) declares the project type and its icon. Finder shows the icon and offers Motionsmith in *Open With*. Opening a double-clicked project directly isn't supported yet: use File ▸ Open, the recent-projects list, or drop the file on the window.

## Finding your way around

- **Click to preview**: a single click on any title, effect, transition, particle preset, motion graphic, generator, media file (audio files too, with sound) or stock result plays a looping preview in the Monitor (effects and transitions use the current frame). From the preview, *Add at playhead* or *Apply to selected clip* uses it; *Back to timeline preview* or Esc returns. Double-click a tile, or drag it, to use it straight away.
- **Command palette** (🔍 Find a tool, F1 or Ctrl+P): type a few letters to find any command, tool, room, effect, transition, title, motion graphic, particle preset or saved preset. Use the arrow keys and Enter. It also changes the **current project**: type “resolution”, “fps” or “preset” to switch to 720p, 1080p, 4K, vertical 9:16, square, 23.976–120 fps or any project preset (the current one is ticked; Ctrl+Z undoes it). Close it with Esc, its ✕, a click outside, or the button / F1 again.
- **Hints**: when there is no message, the status bar says what you can do now (empty project, selected clip, preview, tracker…).
- **Empty project**: the Monitor has quick-start buttons (Import media, Add a title, Motion graphics, Find a tool) and the timeline shows where to drop things.

## Windows & panels

- **Dock panels anywhere.** Library, Monitor, Properties, Timeline and Audio Mixer are tabs.
  - Drag a tab onto any edge of another panel to split there, or onto a tab bar to group it as a tab. The other panels resize, so no space is left reserved.
  - Drag a tab out of the dock, use 🗗, or right-click the tab to open it as its own OS window, which you can move to another screen. 🗖 or closing that window docks it back.
  - Close a panel with ✖ and reopen it from the **Window** menu.
  - The workspace is saved in `workspace.ron`, and *View › Workspace layout* has eleven presets, including Premiere Pro, After Effects and Pinnacle Studio-style layouts.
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
  - *General*: startup behaviour, the recent list and **Discord Rich Presence** (on by default: shows
    "Editing a video" with the timeline time or export progress; the project name is only shown if you allow it).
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
  - **Right-click a track header** for its menu: rename, add a video or audio track above or below it, duplicate the track with its clips, move it up or down, hide / mute, lock, solo, colour, height, blend mode and opacity (video) or volume (audio), track effects, select or delete all its clips, delete the track.
  - Video tracks: opacity, blend mode and track video FX.
  - Audio tracks: volume, pan and an audio FX chain.

  *Select at playhead* (D) and *Delete at playhead* act on the selected track.
  *Auto-select clip at playhead* keeps the clip under the playhead selected as you move.
- **Audio effects** (per clip and per track): EQ, bass boost, voice enhancer,
  high-/low-pass, telephone, compressor, limiter, noise gate, reverb, echo, chorus,
  distortion, stereo width and mono, the repair tools, plus presets such as *Podcast voice*.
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
| Del or X / Shift+Del or Shift+X | Delete / ripple delete |
| Alt+← / Alt+→ | Select the previous / next clip on the track |
| Alt+Shift+← / Alt+Shift+→ | Extend the selection to the previous / next clip (back again to shrink it) |
| Alt+↑ / Alt+↓ | Select the clip on the track above / below, at the same moment |
| Ctrl+Shift+→ / Ctrl+Shift+← | Select everything from the playhead forward / backward (selected tracks, else all) |
| Ctrl+Shift+A / Ctrl+Shift+I | Select all clips on the selected track / invert the selection |
| Ctrl+C / X / V / D | Copy / cut / paste at playhead / duplicate |
| Ctrl+Z / Ctrl+Shift+Z | Undo / redo |
| M | Add marker |
| I / O / Alt+X | Set In / Out / clear |
| N | Toggle snapping |
| + / − / \ | Zoom timeline in / out / fit |
| Ctrl+wheel / Shift+wheel | Zoom / scroll timeline |
| Ctrl+I / Ctrl+E | Import / Produce |
| Ctrl+S / Ctrl+O / Ctrl+N | Save / open / new project |
| F1 / Ctrl+P | Find a command or tool |
| Alt+R | Record audio from the microphone / stop |
| Ctrl+Enter | Render the timeline cache (In/Out or all) |

## Architecture

| Module | Role |
| --- | --- |
| `model.rs` | Project, tracks, clips, markers, edit operations (split, ripple, overwrite) |
| `keyframe.rs` | Animatable values with easing |
| `media.rs` | FFmpeg probing, frame-accurate decoding, YUV→RGB conversion, audio decode + rubato resampling, thumbnails, waveforms |
| `render.rs` | CPU compositor (rayon): transforms, crop, effects, transitions, blend modes; the frame plan handed to the GPU compositor |
| `gpu/` | GPU compositor (wgpu, `compose.wgsl`, `effects.wgsl`): layer transforms, effects, transitions, blend modes, texture pool; `nn.rs` runs the ONNX models on the card (compute shaders), `flow.rs` the compute-program builder and optical flow, `retouch.rs` face blur and cut-outs, `draw.rs` / `draw_title.rs` / `draw_motion.rs` shapes, particles, titles and motion graphics, `track.rs` tracker matching |
| `paths.rs` | Paths: presets, SVG lines named "path", distance lookup, motion paths |
| `fps.rs` | Playback FPS meter (live numbers, summary, `playback.log`) |
| `pixelops.rs` | Per-pixel colour operations and fused runs of them (shared by the CPU and the GPU shader) |
| `effects.rs`, `effects_extra.rs`, `effects_more.rs`, `effects_pro.rs`, `effects_lens.rs`, `effects_comic.rs`, `effects_weather.rs` | The 91 video effects (including the Node Graph effect), film stocks and looks |
| `flow.rs` | Optical flow, frame interpolation and video noise reduction |
| `animations.rs` | In / Out / Loop animation presets |
| `audio_fx.rs`, `audio_repair.rs` | Real-time audio effects; STFT-based repair (de-noise, de-reverb, de-click…) |
| `stock.rs` | Stock media search and downloads (Pexels, Pixabay, Openverse) |
| `faces.rs` | Face detection (YuNet) and recognition (SFace) on the GPU (`gpu::nn`) or with `tract`, identity tracking across cuts, face blur |
| `speech.rs` | Speech to text with Whisper (whisper-rs), model downloads, timeline audio mixdown |
| `subtitles.rs` | Subtitle tracks, SRT / WebVTT read & write, languages, burn-in |
| `pitch.rs` | Phase-vocoder pitch shifter (clip pitch, keep-pitch on speed changes, Pitch Shift effect) |
| `proxy.rs` | Proxy settings, background proxy builder (ffmpeg), proxy lookup for playback |
| `discord.rs` | Discord Rich Presence over the local IPC socket / named pipe (background thread, reconnects, rate-limited) |
| `timeline_cache.rs` | Timeline cache: look-based frame / segment / audio-block fingerprints (splits keep the cache), 1-second H.264 segments and 5-second FLAC sound blocks in the `.mscache` folder, the cooperative background render job |
| `cpu.rs` | CPU limit: percentage → thread count, the limited render pool used by the Monitor, caches and export |
| `hwaccel.rs` | GPU decoding (FFmpeg hw device contexts, frame download, CPU fallback) hardware encoder selection / probing, GPU-or-CPU choice and speed test for proxies and the timeline cache |
| `cutout.rs` | Background removal: U²-Net salient-object models on the GPU (`gpu::nn`) or with `tract`, subject following, compressed matte cache, guided-filter edges |
| `record.rs` | Microphone recording (cpal input), interface channel folding, 24-bit WAV writer |
| `rnnoise.rs` | RNNoise voice denoiser wrapper (frame queueing, latency, voice gate) |
| `platform.rs` | Windows / macOS / Linux differences: finding ffmpeg, console-free helper processes, fonts, opening files |
| `ofx/` | OpenFX host (C ABI suites, `shim.c` for variadic calls, out-of-process probing) |
| `graph.rs` | Node-graph compositing (evaluated per frame) |
| `tracking.rs` | Point tracker (normalised cross-correlation, background job) |
| `transitions.rs`, `text.rs` | Transitions (built-in, custom, stingers) and title rendering |
| `motion.rs` | Motion graphics engine: shape / text / icon layers, trim paths, repeaters, loops |
| `audio.rs` | Mixer shared by playback and export; cpal output engine that also provides the master clock |
| `export.rs` | Renders frames and pipes them to the `ffmpeg` CLI |
| `ui/` | egui interface: library rooms, preview, timeline, inspector, produce screen |

Projects are saved as human-readable RON (`.msproj`).

## Notes and limitations

- Colour conversion is done in-house, so `libswscale` headers are not needed. Supported pixel
  formats: 8/10-bit planar YUV 4:2:0/4:2:2/4:4:4, NV12/NV21/P010, packed RGB(A), gray,
  YUYV/UYVY, GBRP and PAL8. Other formats show a red "offline" placeholder.
- Audio is decoded fully into memory (about 23 MB per minute), which suits typical projects.
- With GPU rendering on, exports are composited on the GPU like playback (frames read back and piped to the encoder): 1280×720 FFV1 in 0.53 s instead of 1.14 s for 50 frames, within 4/255 of the processor's export. A frame the GPU can't plan falls back to the processor.
  Use `--release` for smooth playback of HD material. The preview's Auto quality renders at half resolution during playback.
# motionsmith
