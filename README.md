# H3 Writer

Write **MiniMax H3** video prompts with your local model - **Qwen4 35B A3B** (uncensored) - in a
modern dark desktop app or from the command line.

H3 Writer runs the model's `llama-server` itself - from model files on your PC, from a download,
or from a [Bonsai-demo](https://github.com/PrismML-Eng/Bonsai-demo) install. You describe a clip in plain
words ("Ref 1: a young woman in a red coat. Place: a rainy street at night. 6 s, one take: she
turns to the camera and smiles"), and the model turns that into a prompt in the official H3 format,
ready to paste into ComfyUI. The app replaces the model's web UI for this job: it starts the model when a
prompt is needed, checks the result, and stops the model again so ComfyUI gets the GPU back.

![H3 Writer](docs/screenshot.png)

<!-- docs/screenshot.png: refresh it with the recipe under "Build from source", with a fresh BH3_CONFIG_DIR. -->

## Contents

- [What it does](#what-it-does)
- [Workspaces](#workspaces)
- [Requirements](#requirements)
- [Install](#install)
- [First run](#first-run)
- [Run without Bonsai-demo](#run-without-bonsai-demo)
- [New PC without Bonsai-demo](#new-pc-without-bonsai-demo)
- [Quick start: write a prompt](#quick-start-write-a-prompt)
- [Thinking: xhigh by default](#thinking-xhigh-by-default)
- [The model and ComfyUI share the GPU](#the-model-and-comfyui-share-the-gpu)
- [Closing the app](#closing-the-app)
- [Command line: bh3](#command-line-bh3)
- [Use it from Claude Code (MCP)](#use-it-from-claude-code-mcp)
- [Keyboard shortcuts](#keyboard-shortcuts)
- [Where your data is stored](#where-your-data-is-stored)
- [Troubleshooting](#troubleshooting)
- [Build from source](#build-from-source)
- [Official H3 prompt guides](#official-h3-prompt-guides)
- [License](#license)

## What it does

- **Writes official-format H3 reference-to-video (r2v) prompts**: up to 9 reference pictures
  (`<Picture 1>` ... `<Picture 9>`) give the look of people, places, outfits, props or style, and
  Ref 1 can be pinned as the exact first frame. The prompt has the six sections
  `subject_definitions`, `summary`, `retention_analysis`, `detailed_description`,
  `overall_soundscape` and `non_diegetic_music`.
- **Describes your reference pictures once.** Pick a picture and the model's vision input writes
  what it shows for its role (a person, a place, an outfit, the look) into the description.
  Prompts are then written from that text: fast, cache-friendly, and you can correct
  the description. The same picture is never described twice.
- **Keeps your LoRA trigger words.** A LoRA only fires on its exact trigger words, so save each
  LoRA once with its triggers (`bh3 loras`) and add it to a request: the model is asked to write them word for
  word, and the check flags a trigger that is missing or was changed.
- **Uses the real clip length.** H3 renders 24 fps on a 17k+5 frame grid, so a requested 6 s clip
  is really 6.58 s. Shot timestamps use the real length.
- **Checks every prompt** against the guides: sections and their order, task tags, picture
  numbers, retention markers, shot timestamps, dialogue format and description length. You get a
  score and a list of issues.
- **Manages the model for you.** It starts the model when a prompt or chat message needs it, stops it
  again after 10 idle minutes and when the app closes (if the app started it), refuses to start
  while ComfyUI holds the VRAM, and has a **Free GPU for ComfyUI** button. A power switch at the
  top right turns the model on or off at any time, and the **Model** menu next to it switches between
  the models you used (e.g. Qwen4 35B A3B Uncensored, or a Bonsai-demo folder) in one click. It only stops the
  model server on its own address (port 8080), never another program's `llama-server`.
- **Replaces the model's web UI**: chat with pictures, videos and text files (long pastes become
  file chips), thinking levels, sampling settings, a context usage bar, the live server log and a
  GPU monitor, all without a browser.
- **A modern dark interface**: an icon sidebar with the workspaces (the menu behind the logo), a
  top bar with the workspace's title and the power switch, tool panels on the left and right of
  the editors as rounded cards, the Inter font with Phosphor icons, an accent colour of your
  choice and keyboard shortcuts for the main actions.
- **Has a command line tool, `bh3`**, for scripts and LLM agents such as Claude Code: no
  interactive prompts, JSON output and documented exit codes. `bh3 mcp` also serves it as an MCP
  server, so Claude Code can use it as tools.

## Workspaces

### Nodes

Build an r2v prompt like a ComfyUI workflow: pictures are nodes, you wire what each picture gives
into the people, the place, objects and the style, and press **Run**.

- **Picture** nodes have one output per aspect: Face, Hair, Body, Outfit, Pose, Place, Object,
  Style and First frame. So the face can come from one photo, the outfit from a second and the
  pose from a third.
- **Person** takes a face, hair, body, outfit and pose; **Place**, **Object** and **Style** take
  their aspect. Each has a name and notes in the node. Wire them into the **Shot** (length, cuts,
  action, camera and look in the node; dialogue and the rest in Properties), which also takes a
  First frame (pinned as Ref 1), **LoRA** nodes and a **Video** node (a reference video: its
  shots, cuts, camera and movement - its card in Properties). The Shot's
  Request goes into a **Prompt** node: the output, like ComfyUI's Save Image.
- Nothing happens while you wire. **Run** (Ctrl+Enter) checks the graph and lists what is
  missing, has the model describe the wired aspects and the video's shots that have no text yet
  (pictures it saw before come from the description cache), then writes the prompt into the Prompt node, live, with its
  check score. A person who takes two or more of face, hair, body, outfit and pose from one
  picture is one look at the whole person, not one per aspect (Properties shows it as **Whole
  person**; an aspect you type yourself still wins). The running node has a green outline, a failed one a red outline; **Cancel**
  stops the run. The prompt is saved to History; **Open in Chat** starts a chat with it attached.
- The graph becomes a request form, so the model gets the request it is tuned for
  and the prompt follows the guide: one `Ref N: ... (role).` line per
  picture in the order they are used (shown on the node; people from top to bottom), its role
  from the wires (face -> person, face + place -> person and place, only an outfit -> outfit
  ...), then the shot line. What the role line does not say becomes a note ("Put the outfit of
  Ref 2 on the woman: only the clothes, not the person wearing them"). History keeps the form.
  In ComfyUI, load the pictures in the same Ref order.
- **Video** node (`<Video 1>`): choose or drop a video and **ffmpeg** finds its shots (cut
  times where nothing before looks like anything after; light flashes are no cuts), each shown with one
  still of three frames beside its text; the clip length follows the video (an 11.75 s video gives
  11 s, real 11.54 s). The model describes every shot - its framing (shot size, facing, camera height
  and a pull-back or push-in, picked from fixed choices on big frames) and the movement - like the
  pictures, once, cached, *written by the model - edit freely* - and the request lists the shots with
  their cut times, so the prompt has one `[Shot N]` per shot at the video's cut. The pictures give
  the person; the video gives the shots, cuts, camera, movement and body physics, and the person in
  it never appears (the check warns when the prompt does not say so, or takes her look from the
  video). Add or remove a cut, change its time, **Find shots** again, **Describe shots**; the
  sliders button next to it sets the thinking, temperature and max tokens of the shot descriptions (as for a
  picture; describe again redoes only the model's own shot texts, never yours). ffmpeg
  comes from Settings / `ffmpeg_path`, `BH3_FFMPEG` or the PATH (`winget install ffmpeg`;
  ComfyUI's venv has one in `Lib\site-packages\imageio_ffmpeg\binaries`) - the card offers to
  choose it.
- **LoRA** nodes pick from the LoRA files ComfyUI has (its `models` LoRA folders, Comfy Desktop's
  model paths, `extra_model_paths.yaml` and `lora_dirs` in the settings) and your saved LoRAs
  (`bh3 loras`): of a LoRA's trigger phrases only those that fit go in, one per shot, the one that
  fits the shot's movement, word for word; the check flags one that is missing or changed.
- Right panel: the selected node's Properties (the aspect descriptions, editable, with
  Re-describe; all Shot settings) and the request the graph makes.
- Right-click the canvas to add a node, double-click it to search for one, drop a wire on empty
  space to add a node that fits, Delete removes the selected nodes. The mouse wheel zooms;
  middle-drag (anywhere) or drag the empty canvas to move around; **Fit** (or `.`, as in ComfyUI)
  shows the whole graph, as when the workspace opens; the **Map** in the corner shows it all,
  click or drag in it to go there.
- As in ComfyUI: Ctrl+A selects every node, Ctrl+Z / Ctrl+Y undo and redo, Ctrl+C / Ctrl+V copy
  and paste nodes with their wires. **Ctrl+B bypasses** a node (left out of the run; what is
  wired into it goes on where the pins fit) and **Ctrl+M mutes** it (left out with its wires).
  Right-click a node (or its Properties) for its own title and colour.
- **Groups:** Ctrl+G puts a group around the selected nodes (or right-click the canvas, Add a
  group). Drag its title bar to move it with its nodes, drag the corner to resize it,
  double-click the bar to rename it; right-click the bar for its colour, Fit to its nodes and
  Remove.
- The **Workflow** menu: New, templates (photo to prompt, photo + motion video, two people, photo
  as the first frame), Open and Save as (`.json`).
  Each kind of node has its own colour and icon in its header. The canvas is saved in `nodes.json`
  in the config folder.

### Chat

Talk to the model directly, as in its web UI.

- Conversations on the left (new, rename, delete), saved automatically. **Ctrl+click** picks
  several, **Shift+click** a run of them from the open one, **Ctrl+A** (over the list) all; a bar
  then shows how many with **Delete...** and **Cancel** (Esc), and **Del** or a picked row's
  right-click menu deletes them together. The **...** menu next to "Conversations" has **Select
  all** and **Delete all chats...**. Every delete asks once first.
- Messages with role, collapsible reasoning and copy; Enter sends, Shift+Enter adds a line; Stop.
- **Attach** (or drop on the window) pictures, videos and text files:
  - **Text files** (.txt, .md, .json, .srt ...) show as a chip with their lines and words, not in
    the message box; the model gets their text with the file name. A paste of 2,500 characters or more
    (a whole H3 prompt) becomes such a chip too ("Pasted text 1.txt"). In a sent message the file
    folds open to its text.
  - **Videos** (mp4, mov, webm ...): ffmpeg finds the shots and each shot goes to the model as one
    picture of three frames in time order, with the video's length and shot times (at most 12
    shots, ~1,100 tokens each). Needs ffmpeg, as for reference videos. The frames button on a
    video's chip (it shows the number, **3** by default) sends **6, 9 or 12 frames a shot** instead:
    one grid per shot, each frame's time printed in its corner, the grid 1024 px on its longest
    side, so more frames means each is smaller. Choosing 3 again goes back to the strip as before;
    the last choice is kept for the next videos. The picture button on a
    video's chip attaches one of its frames as a full-size picture: the **first**, the **last**,
    or any - type a time (`3.04`, `00:03.040`) or a frame number (`f120`) and press Attach.
  - **ComfyUI renders** (a video ComfyUI saved its workflow in): once scanned, what it was made
    from comes along, each as its own chip you can take off before sending - its **prompt** as a
    text chip ("Prompt of H3_00029_.mp4.txt", which tells the model which video it made, the seed
    and the input files), the **pictures** it read and its **motion video** (as a video), found
    in ComfyUI's `input` folder next to `output`; a toast names any that are gone. Then ask about
    the render, compare it with its motion video, or have the model change the prompt.
  - **Say which attachment you mean:** click a chip (a text file, a video's still or a picture
    tile), or drag it into the message box, and its name goes in as `@[name]` - at the cursor, or
    where you let go. The message then tells the model that `@[name]` is the attachment with that
    name. **Double-click a text file's chip to rename it**, so two pastes can be `@[prompt]` and
    `@[format]` ("Fix @[prompt] so it follows @[format]"); its `@[name]`s in the message change
    with it. With more than one attachment the model is also told each picture's file name
    ("Picture 4 is cat.png").
- Right panel: system prompt (none, H3 r2v or your own; **Load from a text file...**
  makes a .txt your own), generation settings, a context usage bar (prompt tokens of the context
  size, and what the attachments add), regenerate and clear.

### Library

The texts behind the writer, ready to edit: the r2v system prompt, the r2v video rules
(added to the r2v system prompt only for a request with a reference video), the request templates,
the follow-up fixes, the checklist and short readable guides - also **Guide - motion from a video**
(the book button on the Reference video card opens it): building a motion prompt from a reference
video step by step, what to check in the model's shot texts, LoRAs and ComfyUI. Guides open as a formatted
page (headings, lists, tables); **Edit** shows their text. Save (Ctrl+S), Revert, Reset to
built-in, Copy, and a token count while the model runs. Edited items get a badge; your versions are
stored separately, so the built-in texts are never lost.

### Convert

A copy of an original video as a ComfyUI input for the H3 workflows, like the
`motionref - ... (24fps 512x768).mp4` files: H3 reads reference video at 24 fps, and a full-size
clip costs ComfyUI several GB of RAM to decode.

- **Original video**: Choose or drop it; ffmpeg reads its length, size and frame rate.
- **Frames as pictures** (PNG at the video's full size, saved in the Save as folder): **Save this
  frame** saves the frame the player shows (`<name>_3.040s.png`), **Save last frame** the final
  one (`<name>_last.png`), and **Frames of videos** saves the first or the last frame of several
  videos at once, chosen in a dialog. A picture of the same name is replaced; **Show in folder**
  and **Copy the name** follow.
- **Player and part**: the video plays on the page (click the picture or Space; a frame back /
  on with Left / Right; 1x, 1/2x, 1/4x; **Loop** plays the part over and over). The timeline
  shows the cuts and the part between two blue handles to drag (the player shows the frame at a
  handle); **Start here** / **End here** (I / O) set it at the player's frame, or type the times.
  With **Crop to fill**, the edges cut off are shaded in the player. The player has no sound (the
  copy keeps it).
- **Shots**: **Find shots** (ffmpeg's cuts, kept for the video as on the Watch page) shows each
  shot as a picture that plays when clicked. Ticking shots sets the part from the first ticked
  to the last (one stretch: untick from its ends); **Only this** takes one shot.
- **For ComfyUI**: size 512x768 (portrait) or 768x512 (landscape, picked from the video) or your
  own; how the picture fills it - **Crop to fill** (default: the overhang is cut off evenly),
  **Black bars**, or **Stretch** (squeezes the person when the shape differs); frame rate (24,
  what H3 reads); keep the sound; quality (x264 CRF, 14 by default).
- **Save as**: ComfyUI's input folder, found from its model folders (another one is remembered),
  and the name of the earlier copies (`motionref - <name>[ <start>-<end>s] (24fps 512x768).mp4`),
  or your own. **Convert** runs ffmpeg with a progress bar and Cancel; then **Show in folder** and
  **Copy the name** (for the workflow's video loader).

### Watch

A video to its prompt, step by step (the start page). The model watches the video shot by shot and
writes its motion, with no frame notes: what the subject does from its **video input**, the camera
from **still frames**, the two merged. On a test shot the video caught a leg crossing that frame
notes missed, and the frames got the camera's pull-back right where the video alone did not, so
each does what it is good at. The watched shots then become the prompt, with another subject or
place when you like.

The people step also gets four sharp **still frames** of the piece, and every movement it writes
must agree with them. It may say that someone **holds still** instead of filling the time with
made-up moves. A body faces where its chest and face point. The app **measures how the picture
moves** across the piece (each frame lined up with the next by the slide and zoom that fit best)
and tells both steps when it slides or zooms clearly. A person who stays in place while the room
slides past is travelling, with the camera following them.

The left side is five numbered steps. The step at hand is open with one line saying what to do; a
finished step folds to a ✓ and what was chosen (**Change** opens it again); a later step waits
greyed. The middle follows along: **Shots**, **What the model saw** and **Prompt** tabs.

1. **Video**: Choose or drop one. Its frames are decoded once and shared with Convert.
2. **Shots**: on the **Shots** tab, click a shot's picture to play it (over and over; click again
   to stop) and tick the shots to watch (each shows its times and whether it is watched). They are the video's cuts (`cuts.json`, also Convert's); **Find the
   shots again** asks ffmpeg. Shots next to each other make one prompt.
3. **Watch**: **Watch N shots** (or **Watch the rest**), with the time it takes; the model starts by
   itself, and **Stop** keeps what is watched. Once every ticked shot is watched, **Watch all
   again** (a second click confirms) watches them anew, replacing what the model saw (your edits
   too), e.g. after Watch was improved. The **What the model saw** tab shows each shot's text
   as it comes (editable) beside the shot, which plays when you click it, so you can check what
   the model wrote: the look, every movement with its time, the camera and the place. Once watched,
   the page opens this tab. Each card has **Watch again** (everything, only the movement, only the camera or
   only the shot's text) and **How the model saw it** (the two answers it was made from; a change
   marks the shot's text out of date). A shot watched in parts is put together right after.
   **Copy all** and **Save .txt**; **One text for the whole video** (several shots) writes them as
   one smooth text, which the prompt does not need.
4. **Change** (optional): drop or choose a picture, then pick in a small table where each part
   comes from - **the video** (its still heads the column) or **your picture**: **Face & hair**,
   **Body**, **Clothes** and **Place** (or **the place from another picture**). **The new video**
   says the result in a sentence ("The subject with the face & hair and body from new.jpg and the
   clothes from the video, at the video's place, moving like the video."). The model describes only
   what is used, each part on its own: the picture's parts taken (so its other clothes and its
   pose stay out), the video's parts kept (from a still of the shot, so the old look of a part
   replaced stays out) and the place; **What the model sees** shows each, editable, with **Ask again**.
   Choosing a picture or a part does not start the model: it looks with **Let the model look now** (to
   check or edit what it sees first) or as the first part of Make the prompt. The **Clothes**
   chosen always reach the prompt: when the model leaves them out of subject_definitions, the app
   adds their description to `<Subject 1>`'s line, and every shot names them in short
   (`<Subject 1> wears a white one-piece bikini`).
5. **Prompt**: **with the video as reference** (`<Video 1>`; ComfyUI follows its movement
   closely) or **without the video**, then **Make the prompt**. Each ticked shot goes in as its
   camera and its short timed beats (not the long movement text), and the prompt follows the
   official [reference-mode guide](https://huggingface.co/MiniMaxAI/MiniMax-H3/blob/main/docs/VIDEO_PROMPT_WRITING_GUIDE_ref_en.md):
   about 350-500 words of detailed_description shared by the shots (60-450 per shot), and
   `<Video 1>` cited in subject_definitions (its own line), the summary, retention_analysis and
   each shot. When the face and hair come from your picture, the subject in the video is someone
   else who never appears (said in the summary, so H3 does not copy their look); else the video's
   subject is recreated with the parts your picture gives. The without-video prompt drops every
   `<Video 1>`. The shots must follow each other and last at most 30 s, and a part shorter than
   3 s holds its last moment. The **Prompt**
   tab: the prompt, **Copy**, its score and check, and what ComfyUI needs (the duration, the
   pictures, the video and where to cut it when the shots are only part of it).

How the model watches: its video input looks at only a few frames of a clip, so a shot longer than
the **part length** (3 s by default, 2 to 5 s) is watched in parts. Each part takes three requests
(thinking xhigh, so each takes minutes): its **clip** (made from the decoded frames) - what the subject does: every body
part, weight shifts, steps, leg crossings, what it does to the clothing, body and hair. llama-server
takes a clip's frames at a fixed rate, so the clip plays slower (**clip speed** ½ by default;
normal or ⅓) for the model to see more of them, and the times of its answer are put back to normal
speed; **frames per part** (16 by default; 8, 12 or 24) with their times - the framing at the start
and end and every zoom, push in, pull back, pan or hold; and a **merge** of both into Look, Motion,
Camera, Environment and Beats. Times are moved to the video's. About 2 minutes per part.

- **More options** (folded): the **cut score** for finding the shots, the part length, frames per
  part, clip speed and **Pause when hot** (off by default; waits at 87 °C until 75 °C).
- **The model's video input** (in step 3 when needed): llama-server decodes a clip with ffmpeg and
  ffprobe found on its PATH. **Download ffmpeg** (or `bh3 runtime ffmpeg`) puts gyan.dev's build
  (110 MB, checksum checked) in `%LOCALAPPDATA%\BonsaiH3Writer\runtime\ffmpeg\bin`, and the app puts
  that folder on the model's PATH whenever it starts it. A model started before the download (or
  outside the app) cannot read a clip: the page says so with **Restart the model**.
- Every answer is saved per video as it comes (`watch\<key>.json`), so Stop or a crash loses at
  most the request on its way, and the video reopens with its texts and its prompt.

### Describe

The model describes a video the way Claude watches one: not as a clip, but as **contact sheets**
of frames taken at a steady rate, looked at one sheet at a time, in order.

- **Video**: Choose or drop one. Its frames are read once (shared with Watch and Convert) and laid
  out on sheets, with each frame's time printed in its corner. **Frames a second** is 2 by
  default (1 to 8: more catches quicker movements but makes more sheets). **Frames per sheet** is
  6 by default (3x2 for a portrait video, 2x3 for a landscape one); 4 (2x2) makes more, smaller
  sheets with frames as big, 9 (3x3) fewer sheets with smaller frames. The panel shows how big
  each frame is on its sheet. **Thinking for notes** is Off, Low, High or xhigh (xhigh by
  default): how much the model thinks over each sheet; Off is fastest, xhigh follows movement
  most carefully but is slowest. It can change during a run (from the next sheet) and keeps the
  notes; the description always thinks at xhigh.
- **Shots first**: the video's cuts are found when it opens (the same cuts Watch and Convert use
  and save; change them there), and the video is split at them before the sheets are made: every
  sheet shows one shot, starting from the shot's first frame, so the model never has to tell a
  cut from a movement. **Every sheet is full**: a shot gets the sheets its frames need at the
  chosen rate and then as many frames as fill them, evenly spaced from the shot's first frame to
  its last, so the moment right before a cut is always seen (a 3 s shot at 2 a second needs
  7 frames, so 2 sheets, filled with 12 frames: about 4 a second, the same 2 requests), so the
  rate is never below the one chosen; only a shot too short to have that many frames keeps fewer. Each request names its shot, and the first sheet
  after a cut says a cut comes right before it. The Video panel shows the shot count and cut
  times; the Sheets tab shows the sheets under each shot.
- **Describe** sends one sheet a request, in order: as many looks as there are sheets. Each
  request carries the notes on the sheet just before it only (a movement going on, who is who
  across a cut), so every request stays the same size; the description gets all the notes. The
  model writes what happens: every subject and what it does, the camera's framing, moves and
  cuts, the place, the light and any text on screen. When a request's thinking uses the whole
  limit without an answer, it is asked once more by itself (the second try most often finishes);
  twice, and Describe stops for Go on.
- Then the **Description**: Summary, Shots (one line per shot, when the video has cuts),
  Timeline, Subjects, Camera and Place, written from the notes.
  **Copy** it or **Open in Chat** to talk about it.
- The middle shows the **Sheets** (exactly what the model sees, the one being read marked; click
  one to show its file), the **Notes** and the **Description**. The Notes are a card per sheet
  under its shot: the sheet small beside its notes (hover to see it large, click to show its
  file), each line's time in colour, the thinking it was written with and how long it took, a
  **Copy** on every card and **Copy all notes**; the sheet being read shows the model's thinking
  as it comes (open while it thinks, as in Chat) and then its answer as it is written. The Description is a card per section (Summary,
  Shots, Timeline, Subjects, Camera, Place) with its own **Copy**, plus **Copy all** and **Open
  in Chat**; copied text has no markdown marks. Each request thinks at xhigh, a minute or more each. **Stop** keeps what is
  answered and **Go on** continues; everything is saved per video, frame rate and frames per
  sheet (`video_describe\<key>-<fps>fps.json`, shared with `bh3 describe-video`), so switching
  never loses notes, and a video reopens with the setup it was last described with. Frames a
  second and Frames per sheet are remembered.

### History

Every written prompt is saved with its request, settings, timings and check score (unless you turn
history off in Settings). Search, filter by mode or stars, preview the request and the prompt,
Copy, **Open in Chat** (a new chat with the prompt attached), Export .txt, Star and Delete.

### Model

Everything about the server and the model it runs (the page was called Bonsai before).

- **Install**: the Bonsai-demo folder and its detected parts (launcher, `llama-server.exe`, model,
  vision projector), with Change.
- **Launch options**: auto-start, auto-stop minutes, stop on exit, VRAM busy threshold, context
  size, vision projector on CPU, extra environment variables for the launcher.
- **Status**: state, model and its quantization type, context size, slots, vision, build, uptime
  and the auto-stop countdown, with Start, Stop, Restart, Open web UI and **Free GPU for ComfyUI**.
- **GPU**: VRAM bar, temperature, load and the processes on the GPU, with a warning when
  `python.exe` (ComfyUI) holds memory.
- **Log**: the live server log with filter, autoscroll, copy and open file.

### Settings

UI scale (also Ctrl+Plus / Ctrl+Minus), accent colour, monospace prompts, show reasoning, save
history, default clip duration, describe pictures automatically, server URL, default generation settings for prompts and for chat,
the config folder, reset and About.

## Requirements

- **Windows 10 or 11**, 64-bit.
- **The model**, one of:
  - **model files on your PC** - Qwen4 35B A3B (both parts of the split `.gguf`) or any other GGUF
    that llama.cpp loads (and its `*mmproj*.gguf` for pictures), used where they are; the app
    downloads the matching `llama-server` build (see
    [Run without Bonsai-demo](#run-without-bonsai-demo)),
  - **a download** from the app (server build + Qwen4 35B A3B Uncensored, about 58 GB of disk), or
  - **a working Bonsai-demo folder** ([PrismML-Eng/Bonsai-demo](https://github.com/PrismML-Eng/Bonsai-demo))
    with:
    - `scripts\start_llama_server.ps1`, the official launcher (the app starts Bonsai through it),
    - a built `llama-server.exe` in `bin\cuda\` (or `bin\hip\`, `bin\vulkan\`, `bin\cpu\`),
    - a Bonsai 27B model (`.gguf`) under `models\`, plus its `mmproj` file if you want to send
      images.

    If Bonsai starts with the demo's own scripts, it works with this app.
- The `llama-server` build needs the **Microsoft Visual C++ runtime** (2015-2022, x64). Most PCs
  have it; if not, the app says so and links to Microsoft's
  [vc_redist.x64.exe](https://aka.ms/vs/17/release/vc_redist.x64.exe).
- **An NVIDIA GPU is recommended.** Tested on an RTX 4060 Laptop GPU with 8 GB and 16 GB of RAM;
  Qwen4 35B A3B then uses about 5.7 GB of VRAM and 7.2 GB of RAM at its default 128K context
  (its experts stay in RAM), so RAM is the tight spot: close other programs while it runs. Other llama.cpp backends work, more slowly.
- Windows PowerShell 5.1 (part of Windows) runs a Bonsai-demo folder's launcher. The GPU card uses
  `nvidia-smi`, which comes with the NVIDIA driver.
- To render the prompts: MiniMax H3 in ComfyUI. The app itself does not need ComfyUI.

## Install

1. Download `BonsaiH3Writer-<version>-windows-x64.zip` from the
   [latest release](../../releases/latest).
2. Optional: check the download. The hash must match the one in the `.zip.sha256` file next to it:

   ```powershell
   (Get-FileHash .\BonsaiH3Writer-<version>-windows-x64.zip -Algorithm SHA256).Hash
   ```

3. Extract the zip anywhere, for example to `C:\Tools\BonsaiH3Writer`. There is no installer and
   no admin rights are needed.
4. Start `bonsai-h3-writer.exe`. The executables are not code-signed, so Windows SmartScreen may
   say "Windows protected your PC": click **More info**, then **Run anyway**.

The zip contains:

| File | What |
|---|---|
| `bonsai-h3-writer.exe` | the desktop app |
| `bh3.exe` | the command line tool |
| `README.md`, `CHANGELOG.md`, `LICENSE` | this file, the version history, the MIT license |
| `docs\CLI.md` | the full command line reference |
| `docs\AGENT_GUIDE.md` | the guide for LLM agents (also `bh3 agent-guide`) |
| `docs\MCP.md` | how to connect `bh3 mcp` to Claude Code and other MCP clients |

## First run

The **Setup** dialog opens on the first start. It offers three ways:

- **Model files on this PC** - pick your `.gguf`; it stays where it is (see
  [New PC without Bonsai-demo](#new-pc-without-bonsai-demo)).
- **Download the model** - the server build for your GPU plus Qwen4 35B A3B Uncensored, tanarchy's
  uncensored edit of ISTA-DASLab's GSQ-RCO IQ3_XXS
  ([tanarchy/Qwen4-35B-A3B-Uncensored-GSQ-RCO-GGUF](https://huggingface.co/tanarchy/Qwen4-35B-A3B-Uncensored-GSQ-RCO-GGUF),
  15.5 GB), and from
  [ISTA-DASLab/Qwen4-35B-A3B-GSQ-RCO-GGUF](https://huggingface.co/ISTA-DASLab/Qwen4-35B-A3B-GSQ-RCO-GGUF)
  the 41 GB BF16 n-gram table (saved as the model's second part) and the 0.9 GB vision projector - about 58 GB, with the total
  size and the free disk space shown first.
- **Bonsai-demo folder** - a [Bonsai-demo](https://github.com/PrismML-Eng/Bonsai-demo) install
  still starts through its own launcher, with its own server build and Bonsai model:

1. It lists the Bonsai-demo installs it finds (for example `D:\Bonsai-demo`, `C:\Bonsai-demo`,
   `%USERPROFILE%\Bonsai-demo`, `%USERPROFILE%\Documents\Bonsai-demo` or a `Bonsai-demo` folder
   beside the app's folder). Pick one, or click
   **Browse...** and choose your Bonsai-demo folder (the one with `start_bonsai.bat`, `scripts\`,
   `bin\` and `models\`).
2. The validation list shows what was found: launcher, `llama-server.exe`, model and vision
   projector.
3. Click **Use this folder**.

That's all. From now on the app starts and stops the model itself. To use another folder later, open
the **Model** workspace and click **Change** under Install. **Import into the app** (on the same
page) copies the folder's `llama-server`, model and projector into the app's own folder (or moves
them, with "Move instead of copy") - optional: using the folder needs no copy.

## Run without Bonsai-demo

The app runs the model on its own: it starts llama.cpp's `llama-server.exe` directly (`--jinja`,
the model card's sampling - `--temp 1.0 --top-p 0.95 --top-k 20 --min-p 0.01` - `-ngl`, `-fa on`,
context, `--mmproj`, the image-token cap, the 4-bit KV cache when chosen). Where the files come
from is up to you, and they can be mixed:

| Piece | From |
|---|---|
| Model (`.gguf`) | any file on your PC, used **in place** (nothing is copied) - or downloaded from Hugging Face (the catalog, or any `owner/repo` + file; a split `-00001-of-0000N.gguf` brings its other parts) - or imported from a Bonsai-demo folder |
| Vision projector (`*mmproj*.gguf`) | found next to the model, picked by hand, or downloaded with the model; without it image input is off |
| Server (`llama-server.exe`) | downloaded by the app (mainline llama.cpp, [ggml-org/llama.cpp](https://github.com/ggml-org/llama.cpp) release `b13056`), any `llama-server.exe` of llama.cpp on your PC, or a Bonsai-demo folder's `bin\cuda` |

Qwen4 needs llama.cpp **b12969 or newer**; PrismML's fork (the Bonsai-demo build) cannot load it.
The app picks the build from the NVIDIA driver: CUDA 13.5 or newer (as `nvidia-smi` reports it) ->
the CUDA 13.5 build (631 MB with the CUDA runtime), 12.4 or newer -> CUDA 12.4, no NVIDIA driver ->
Vulkan when `vulkaninfo` is on PATH, else CPU (slow). You can choose another one.

**Qwen4 35B A3B starts with a tuned launch** for the 8 GB GPU and 16 GB of RAM (any model file
whose name contains `qwen4-35b-a3b`, on a GPU build): `-ngl 99` with the routed experts of all
layers in RAM (`--n-cpu-moe 41`), a 128K context (`-c 131072`) with a Q8_0 KV cache, one slot
(`-np 1`), `-t 8`, `-ub 1024 -b 2048` and `--image-max-tokens 3481`; its KV cache and image
tokens replace the general launch options. llama.cpp reads the 41 GB n-gram table from the disk as
needed. Measured on the RTX 4060 Laptop: it loads in about 16-20 s, writes 12-15 tokens/s once warm
and reads the prompt at about 75 tokens/s. It is a mixture-of-experts model (35B in all, 3B active
per token), so RAM is the tight spot: close other programs while it runs. Other models start with
the general launch options.

**Context size** (Settings > Launch Options, or Launch options on the Model page; `ctx_size` /
`BONSAI_CTX`) applies to the tuned launch too: **Auto** (the tuned 128K), 8K, 16K, 32K, 64K, 128K,
192K or 256K. All experts stay in RAM at every size. Measured memory (VRAM + llama-server's RAM):

| Context | VRAM | RAM |
|---|---|---|
| 32K | 3.9 GB | 5.4 GB |
| 128K (default) | 5.7 GB | 7.2 GB |
| 256K | 7.9 GB | 10.4 GB |

Settings and the Model page show these for the chosen size (sizes in between on a straight line),
in the warning colour when the RAM passes 9 GB or the VRAM 7.5 GB. At 256K only 0.3 GB of RAM was
left on the 16 GB laptop and Windows swapped: 4.7 tokens/s instead of about 12.

Downloads go to `%LOCALAPPDATA%\BonsaiH3Writer\runtime\` (`bin\<release>-<backend>\` for server
builds, `models\<owner>--<repo>\` for models); Settings > Model server > **Models folder** puts the
models elsewhere, e.g. on another drive. Downloads resume: a cancelled or broken download keeps its
`.part` file and continues where it stopped. Every file is checked against its sha256 before it is
used. A gated or private repo needs a Hugging Face token (Settings > Model server, or `HF_TOKEN`).

All of this is in **Model > Models** (the tab next to Log): what the model starts from, the downloads
with speed and time left (Cancel / Resume), the server build for this PC, the models on this PC
(**Set active** - applies on the next start, **Restart now** offered - and **Delete**, which asks
first and only ever deletes files in the app's models folder; a split model is listed once, by its
first part, and removing it removes all its parts), the catalog (Qwen4 35B A3B Uncensored, tanarchy's
GSQ-RCO IQ3_XXS) and a form for any Hugging Face model. Settings > Model server holds the paths and the
launch options (GPU layers, image tokens, 4-bit KV cache, extra arguments).

**Switching models.** Every model you choose is remembered, so going back and forth is one click:
the **Model: ...** menu in the top bar (next to the power switch) and the **Switch model** row at
the top of Model > Models list each model used before and **Bonsai** (the Bonsai-demo folder, when
one is set), with a note on speed and memory. Picking one while the model runs restarts it with
the new model right away (Qwen4 35B A3B loads in about 16-20 s); while it is off, the next start uses it. While a job runs (writing, describing, a fix,
Watch, chat) the switch waits: finish or cancel the job first. A model whose file is gone is not
offered. From the command line: `bh3 models switch` lists the choices, `bh3 models switch qwen` /
`bh3 models switch bonsai` switches (and restarts a running model).

From the command line: `bh3 models list | download | import | use | switch | remove` and
`bh3 runtime show | download | ffmpeg` (see [docs/CLI.md](docs/CLI.md#models)).

## New PC without Bonsai-demo

You have `Qwen4-35B-A3B-Uncensored-GSQ-RCO-IQ3_XXS-00001-of-00002.gguf`,
`Qwen4-35B-A3B-Uncensored-GSQ-RCO-IQ3_XXS-00002-of-00002.gguf` (the n-gram table) and
`mmproj-Qwen4-35B-A3B-BF16.gguf` in some folder, and nothing else:

1. Start `bonsai-h3-writer.exe`. The Setup dialog opens on **Model files on this PC**.
2. Click **Browse...** and pick the model's `-00001-of-00002.gguf` (llama.cpp loads the second part
   from the same folder). A `*mmproj*.gguf` in the same folder is found by
   itself (else pick it with the second **Browse...**; without one, image input is off).
3. **Server: Not installed** - click **Download server build (CUDA 13.5, 631 MB incl. CUDA
   runtime)**. The build is picked from `nvidia-smi`; without an NVIDIA driver the dialog says so
   and offers Vulkan / CPU. A progress bar shows the speed and the time left; Cancel keeps what was
   downloaded.
4. When it is done, **Use this model** is enabled: click it. The config now holds the model and
   projector paths (where they are) and the downloaded server.
5. Watch a video (or send a chat message): the model starts by itself.

If Windows lacks the Visual C++ runtime the server needs (`VCRUNTIME140.dll`, `MSVCP140.dll`,
`VCOMP140.DLL`), the dialog and the Model workspace say so before a start and link to
[vc_redist.x64.exe](https://aka.ms/vs/17/release/vc_redist.x64.exe).

The same from the command line:

```powershell
bh3 models use "E:\Models\Qwen4-35B-A3B-Uncensored-GSQ-RCO-IQ3_XXS-00001-of-00002.gguf"   # projector found next to it
bh3 runtime download                                                                                  # the build for this GPU
bh3 status                                                                                            # says what is still missing
bh3 write --mode r2v --request "..."                                                                  # starts the model when needed
```

## Quick start: write a prompt

1. If ComfyUI is running, close it: the model needs the GPU. The app warns you when it is still
   holding VRAM.
2. Open **Watch** (the start page) and choose or drop a video.
3. Tick the shots to use and click **Watch N shots**. If the model is off, the app starts it and
   waits for it to load; each shot takes minutes at thinking High.
4. Optionally, in **Change**, drop a picture and pick which parts come from it (face & hair, body,
   clothes, place).
5. In **Prompt**, choose with or without the video as reference and click **Make the prompt**.
   **Copy** it into H3 in ComfyUI, with the pictures and the video the Prompt tab lists.
6. To ask about a prompt or change it, open it in **Chat** (History's **Open in Chat**, or attach
   the text). Prompts from pictures alone: the **Nodes** workspace, or `bh3 write`.
7. Done? The model stops by itself after 10 idle minutes. To free the GPU right away, use the power
   switch at the top right or **Free GPU for ComfyUI** in the Model workspace.

Tips:

- **The model describes each picture once** and the prompt is written from that text. Sending
  the picture itself with every prompt costs its image tokens and the time to read them each time
  on an 8 GB laptop, and a good description works just as well. The picture order in the request must match the order of the reference images in ComfyUI.
- **Real lengths** used in the prompts:

  | Requested | 3 s | 4 s | 5 s | 6 s | 8 s | 10 s | 15 s |
  |---|---|---|---|---|---|---|---|
  | H3 renders | 3.04 s | 4.46 s | 5.17 s | 6.58 s | 8.00 s | 10.13 s | 15.08 s |

- If an answer goes badly wrong, write it again instead of piling up fixes: long conversations
  fill the model's context.

## Thinking: xhigh by default

Qwen4 35B A3B is a reasoning model, and every job you can set thinks at **xhigh** by default (sent
as `reasoning_effort: "xhigh"`): prompt writing (Watch, Nodes, `bh3 write`, MCP), chat,
fixes in one or two steps and picture descriptions. The steps inside a job think at xhigh too:
Watch's watching of each part, its merges and camera lines, motion texts, `bh3 new-action`, `bh3 copy-motion`,
frame details, a fix plan and the writing of its steps, character details and the picture checks
(pose, framing, head). Each such step gets 12,000 tokens of room for the thinking on top of its
answer's own limit, so a video with many shots takes a long time (minutes per request).
Prompts are written at **temperature 0.4**.
Measured on the RTX 4060 Laptop GPU (8 GB) with four scenarios through `bh3 write --spec-file
--describe`:

- Each prompt took 5.5-18 minutes and generated 3,000-8,800 tokens, reasoning included.
- All four scored 100 on the check, and they were the best prompts of any model tested: they kept
  details the earlier models lost.

**Off** writes at once and is much faster, but less careful. (With Bonsai 27B, the app's earlier
model, thinking off gave valid prompts in 10-25 s and thinking burned its tokens without answering;
those numbers do not apply to Qwen4.) The app names the levels after what they send - **Off**,
**Low**, **High** and **xhigh** - in Settings and the Chat **Generation** panel. Qwen4's chat
template takes `reasoning_effort` xhigh, high, low or off:

| In the app | `--thinking` / `config.json` | Sent to the model | Use it for |
|---|---|---|---|
| Off | `off` | `enable_thinking: false` | fastest; less careful |
| Low | `low` | `reasoning_effort: "low"` | some reasoning; can still use thousands of tokens |
| High | `medium` | `reasoning_effort: "high"` | more reasoning, slower |
| **xhigh** (default) | `high` (or `xhigh`) | `reasoning_effort: "xhigh"` | full reasoning: the best prompts, 5-18 minutes each |

Reasoning and answer share the **Max tokens** budget: 32768 by default for prompts, chat and
fixes. A picture description at High gets 8,000 tokens of thinking room on top of its own limit,
and is cached apart from descriptions made with thinking off.

**Fixes are different.** A fix that changes who someone is has to change every section that
describes them - a man made into a boy also loses his beard - but the original request ("a man
with a thick black beard") pulls the answer back. So a fix goes one of two ways:

- **Two steps** (default): two requests, each in a fresh context, without the request the prompt
  came from. First the model reads only the prompt, the fix, the fixes before it and the problems
  the check finds, and lists every place to change ("subject_definitions: "a man in his forties
  with a thick black beard ..." -> "a boy of about ten ..."); then, under the H3 system prompt,
  it writes the prompt again with that list.
- **One step**: one request after the conversation the prompt came from.

Both ways think at High by default, with 32768 tokens per request (`fix_max_tokens`). Every fix
ends with "Carry this fix through the whole prompt ...". Measured earlier with Bonsai 27B, the
app's earlier model, with "Change the man into a boy of about ten" on a prompt about a bearded
man in his forties (8 GB laptop, at most 8,000 tokens per request); fixes with Qwen4 at High were
not timed:

| Way | Thinking | Time | Result |
|---|---|---|---|
| Two steps | Off | 47 s | every place changed - even "the lines around his eyes" |
| Two steps | Low / High | ~5 min | step 1 thought until it ran out of 8,000 tokens and listed nothing |
| Two steps | Medium | 4.7 min | every place changed |
| One step | Off | 26 s | beard gone, but broad shoulders, deep voice and grey-streaked hair kept |
| One step | Low | 64 s | a boy everywhere: small frame, short dark hair, small footsteps |
| One step | High | 5 min | thought 4,000+ words, cut off at 8,000 tokens, grey-streaked hair kept |

Choose the way and its thinking in Settings > Prompt writing > Fixes (`fix_method`, `fix_steps_thinking`, `fix_thinking`, `fix_max_tokens`);
`bh3 fix --one-step` / `--two-steps` for one fix.
Default settings for prompts: thinking High, temperature 0.4, top-p 0.95, top-k 20, min-p 0.05,
max tokens 32768. For chat: thinking High, temperature 0.7 and max tokens 32768. Both can be
changed in **Settings**.

## The model and ComfyUI share the GPU

On an 8 GB GPU, Qwen4 35B A3B (about 5.7 GB of VRAM at 128K, its experts in RAM) and ComfyUI cannot run
at the same time, so the app hands the GPU back and forth:

- **Auto-start** (on by default): Watch, Nodes and chat messages start the model when it is not
  running. The start is refused while other programs use more than 1,500 MB of VRAM (the **VRAM
  busy threshold**; 0 turns the check off), and the message names them, for example
  "python.exe (ComfyUI?) uses 6.1 GB".
- **Auto-stop** after 10 idle minutes (0 = never) and **stop on exit**: these only apply to a
  model that the app started, and they end only that launcher and its server. Auto-stop also
  waits while another client (the model's web UI, `bh3`, a script) is still getting an answer.
- A model server you started yourself (for example a Bonsai-demo folder's `start_bonsai.bat`) is
  simply used and never stopped automatically. **Stop** and **Free GPU for ComfyUI** stop it anyway: they end the
  `llama-server` on the app's server address (port 8080). A `llama-server` that another program
  runs on another port is never touched.
- Launch options are passed to the launcher as environment variables: context size as
  `BONSAI_CTX`, "vision projector on CPU" as `BONSAI_MMPROJ_CPU=1` (frees about 0.9 GB of VRAM,
  images are encoded more slowly), plus any extra variables you add, such as `BONSAI_KV4=1`.
  Qwen4 35B A3B's tuned launch takes the context size too (Auto = its 128K) and sets its own
  Q8_0 KV cache.

## Closing the app

- If a prompt, a fix or a chat answer is still being written, or the **Library** has unsaved
  edits, closing the window asks first instead of throwing that work away.
- Watch's video and answers and the Nodes graph are kept and come back on the next start.
- A model that the app started is stopped (**Stop on exit**, on by default); a model you started
  yourself keeps running.

## Command line: bh3

`bh3.exe` does the same work as the app, for scripts and LLM agents. It uses the model choice,
settings, library texts and history of the app, starts the model when a prompt needs it, never asks
questions, prints results on stdout and progress on stderr, and gives stable JSON with `--json`.

```powershell
# Is the model installed and running? (exit 0 = ready)
bh3 status

# Write an r2v prompt (the prompt on stdout, the check summary on stderr)
bh3 write --mode r2v --request "Ref 1: a young woman with short black hair in a denim jacket. Ref 2: a rainy neon street at night (place). 6 s, one take: she turns to the camera and smiles. Style: 35mm film look."

# The same from a file, as JSON, and stop the model afterwards if this command started it
bh3 write --request-file req.txt --json --stop-after

# Fix the newest prompt: with your own words, or with what the check found
bh3 fix --last --fix "Make the detailed_description longer (about 350 words)."
bh3 fix --last --from-lint

# Fix a prompt you pasted into a file, also a cut-off one (written again whole)
bh3 fix --file cut.txt --from-lint --duration 6

# Check a prompt you already have
bh3 lint --file p.txt --duration 6 --refs 2

# Let the model describe a reference picture once (cached), for the request's "Ref 1: ..." line
bh3 describe photo.jpg --role person

# A reference video: ffmpeg finds its shots, the model describes them; then a prompt that follows it
bh3 video dance.mp4 --role motion --describe
bh3 write --mode r2v --video dance.mp4 --video-role motion --describe --request "Ref 1: a woman in a white dress (person). 11 s."
bh3 lint --file p.txt --duration 11 --refs 1 --video-role motion --video-cuts "3.04, 4.6, 6.37, 8.04, 9.81"
```

| Commands | What they do |
|---|---|
| `status`, `start [--wait]`, `stop`, `restart` | The model server status and control (`stop` frees the GPU for ComfyUI) |
| `write`, `fix`, `lint` | write a prompt, send a follow-up fix, check any prompt |
| `describe <IMAGE> --role ROLE` | The model describes a picture once (cached) for its role |
| `video <VIDEO> [--role ROLE] [--describe]` | ffmpeg finds a reference video's shots; the model describes them (`<Video 1>`) |
| `chat` | one message to the model, optionally with an H3 system prompt or images |
| `templates`, `template <ID>`, `fixes`, `system-prompt`, `guide` | the library texts, including your edits |
| `history list \| show \| export \| delete` | the saved prompts |
| `lengths`, `tokens`, `gpu`, `logs` | real clip lengths, token counts, GPU and server log |
| `config show \| get \| set`, `install detect \| set \| show` | settings and the Bonsai-demo folder |
| `mcp` | an MCP server on stdin/stdout for Claude Code and other agents (see below) |
| `agent-guide`, `version` | the guide for LLM agents, the version |

Exit codes:

| Code | Meaning |
|---|---|
| 0 | success |
| 1 | failure (with `lint` and `write --strict`: the prompt has check errors) |
| 2 | wrong arguments or empty / invalid input |
| 3 | The model is not running and could not be started |
| 4 | The model answered with an error or an empty answer |
| 130 | cancelled with Ctrl+C |

All commands, options and JSON shapes are in **[docs/CLI.md](docs/CLI.md)** and in `bh3 --help`
(`bh3 <command> --help` for one command).

To call `bh3` from any folder, add the app folder to your user `PATH` (open a new terminal
afterwards):

```powershell
$userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
[Environment]::SetEnvironmentVariable('Path', "$userPath;C:\Tools\BonsaiH3Writer", 'User')
```

**For LLM agents** (Claude Code and others): tell the agent that `bh3` writes and checks MiniMax
H3 prompts with the local model and that it should run `bh3 agent-guide` first. The guide
([docs/AGENT_GUIDE.md](docs/AGENT_GUIDE.md)) gives the recommended flow (`bh3 status --json`, then
`bh3 write ... --json --stop-after`, check `lint.ok`, then `bh3 fix --last ... --json`), how to
describe the pictures, the H3 format rules in brief and the exit codes. Or connect `bh3` as an
MCP server, as described next.

## Use it from Claude Code (MCP)

`bh3 mcp` is an [MCP](https://modelcontextprotocol.io) server: Claude Code (or another MCP client)
starts it and gets tools to write, fix and check H3 prompts with your local model (Qwen4 35B A3B), using the
app's model choice, settings and library. Add it once, with the path of your `bh3.exe`:

```powershell
claude mcp add bonsai-h3 -- "C:\Tools\BonsaiH3Writer\bh3.exe" mcp
```

Then ask Claude for an H3 prompt in plain words; `claude mcp list` shows whether the server
connects. The tools, their arguments and the setup for other clients are in
**[docs/MCP.md](docs/MCP.md)**.

## Keyboard shortcuts

| Keys | Action |
|---|---|
| Ctrl+1 ... Ctrl+9 | Watch, Describe, Nodes, History, Chat, Library, Convert, Model, Settings |
| Ctrl+PageDown / Ctrl+PageUp | next / previous workspace |
| Ctrl+Plus (or Ctrl+=) / Ctrl+Minus | zoom the interface in / out in 10 % steps, saved as the UI scale |
| Ctrl+0 | zoom back to 100 % |
| Ctrl+Enter | Run (Nodes) / send (Chat) |
| Esc | cancel the running job |
| Ctrl+C | copy the prompt (when no text field is being edited) |
| Ctrl+S | save the library item (Library) |
| Enter / Shift+Enter | send / new line (Chat input) |

## Where your data is stored

Downloaded server builds and models: `%LOCALAPPDATA%\BonsaiH3Writer\runtime\` (models elsewhere when
Settings > Model server > Models folder says so). Model files you chose on your PC stay where they
are.


Everything lives in `%APPDATA%\BonsaiH3Writer`
(`C:\Users\<you>\AppData\Roaming\BonsaiH3Writer`):

| Path | What |
|---|---|
| `config.json` | all settings: the model choice and Bonsai-demo folder, launch options, generation defaults, UI |
| `library\` | your edited versions of the built-in texts (Reset to built-in removes them) |
| `history\` | one `<id>.json` per written prompt |
| `chats\` | the saved Chat conversations |
| `descriptions\` | The model's picture descriptions, one `<sha256>-<role>-<asked>.json` per picture, role and instruction |
| `video_frames\` | per video: shot stills, decoded frames (`play-<height>\`) and cuts (`cuts.json`) |
| `watch\` | the Watch page's answers and texts, one `<key>.json` per video (its clips are in `video_frames\<key>\watch\`) |
| `server.log` | The model's console output when the app starts it |

Set the environment variable `BH3_CONFIG_DIR` to use another folder, for example for a portable
install on a USB drive or for tests; the app and `bh3` both use it. To start from scratch, close
the app and delete the folder.

## Troubleshooting

- **"... uses 6.1 GB" when the model should start**: another program (usually ComfyUI's `python.exe`)
  holds the VRAM. Close it and try again, or change the VRAM busy threshold in **Model > Launch
  options**.
- **The model does not start or stays at "Loading model..."**: read the log in the **Model**
  workspace or `%APPDATA%\BonsaiH3Writer\server.log`. Qwen4 35B A3B needs a
  llama.cpp build b12969 or newer (the app downloads `b13056`) and keeps its experts in RAM, so
  close other programs when RAM is full. With a Bonsai-demo folder, check that `start_bonsai.bat`
  in it works on its own. A slow disk can need longer than the default 300 s start
  timeout (`start_timeout_secs` in `config.json`).
- **Something else uses port 8080**: the launcher always serves on `127.0.0.1:8080` and does
  not start when another program answers there. Stop that program.
- **The prompt has check errors**: `bh3 fix --from-lint`, or ask for the change in Chat; for a badly
  wrong answer, write it again.
- **Chat gets slow or the context bar is full**: start a new conversation.
- **SmartScreen blocks the exe**: see [Install](#install), step 4.

## Build from source

You need [rustup](https://rustup.rs) (MSVC toolchain) and the Visual Studio Build Tools with
"Desktop development with C++" (linker and Windows SDK; the SDK's resource compiler embeds the app
icon). `rust-toolchain.toml` pins Rust 1.99.0, the version CI and releases use; rustup downloads
it by itself on the first `cargo` command in the project folder.

```powershell
git clone https://github.com/lamdanet/bonsai-h3-writer.git
cd bonsai-h3-writer
cargo build --release
```

The executables are `target\release\bonsai-h3-writer.exe` and `target\release\bh3.exe`.

The same checks as CI:

```powershell
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --all-targets --locked
```

- `scripts\package.ps1` builds the release zip and its `.sha256` in `dist\`
  (`powershell -NoProfile -ExecutionPolicy Bypass -File scripts\package.ps1`).
- Publishing a release on GitHub is described in [docs/RELEASING.md](docs/RELEASING.md).
- The architecture and UI conventions are in [docs/DESIGN.md](docs/DESIGN.md).
- To refresh the screenshot, the app can save a PNG of a workspace and exit. `BH3_CONFIG_DIR`
  points it at a fresh folder, so your own settings and history stay out of a public picture:

  ```powershell
  $env:BH3_CONFIG_DIR = "$env:TEMP\bh3-screenshot"
  $env:BH3_SCREENSHOT = "docs\screenshot.png"; $env:BH3_WORKSPACE = "watch"; $env:BH3_SETUP = "0"
  cargo run
  Remove-Item Env:BH3_CONFIG_DIR, Env:BH3_SCREENSHOT, Env:BH3_WORKSPACE, Env:BH3_SETUP
  ```

  `BH3_WORKSPACE` picks the workspace (`watch`, `chat`, ...); `BH3_SETUP=0` hides the setup
  dialog and `BH3_SETUP=1` shows it.

Project layout: `src\lib.rs` is the core library `bh3` (server control, client, writer, checker,
library, history), `src\gui\` the desktop app, `src\cli\` the command line tool and its MCP server,
`assets\library\` the built-in texts and `tests\fixtures\` sample prompts for the checker.

## Official H3 prompt guides

The system prompt and the checker follow MiniMax's official guide:

- [Video prompt writing guide - reference mode (r2v)](https://huggingface.co/MiniMaxAI/MiniMax-H3/blob/main/docs/VIDEO_PROMPT_WRITING_GUIDE_ref_en.md)

A short summary is built in: **Library > Guide - r2v (images)**.

## License

[MIT](LICENSE) - Copyright (c) 2026 H3 Writer contributors.

Qwen4 (and its GSQ-RCO and uncensored builds), llama.cpp, Bonsai and MiniMax H3 are separate projects with their own licenses; this app only
talks to a model server that you installed yourself.
