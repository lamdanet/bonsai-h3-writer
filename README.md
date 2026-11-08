# Bonsai H3 Writer

Write **MiniMax H3** video prompts with your local **Bonsai 27B**, in a modern dark desktop app
or from the command line.

Bonsai H3 Writer runs Bonsai's `llama-server` itself - from model files on your PC, from a download,
or from your [Bonsai-demo](https://github.com/PrismML-Eng/Bonsai-demo) install. You describe a clip in plain
words ("Ref 1: a young woman in a red coat. Place: a rainy street at night. 6 s, one take: she
turns to the camera and smiles"), and Bonsai turns that into a prompt in the official H3 format,
ready to paste into ComfyUI. The app replaces Bonsai's web UI for this job: it starts Bonsai when a
prompt is needed, checks the result, and stops Bonsai again so ComfyUI gets the GPU back.

![Bonsai H3 Writer - the Write workspace](docs/screenshot.png)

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
- [Why thinking is off by default](#why-thinking-is-off-by-default)
- [Bonsai and ComfyUI share the GPU](#bonsai-and-comfyui-share-the-gpu)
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

- **Writes official-format H3 prompts** for both ways of using H3:
  - **r2v** (reference-to-video): up to 9 reference pictures (`<Picture 1>` ... `<Picture 9>`)
    give the look of people, places, outfits, props or style. The prompt has the six sections
    `subject_definitions`, `summary`, `retention_analysis`, `detailed_description`,
    `overall_soundscape` and `non_diegetic_music`.
  - **f2v** (first-frame video): a first frame (I2VA) or a first and a last frame (FL2VA). The
    prompt starts with the alignment line, then `integrated_multimodal_description`,
    `overall_soundscape` and `non_diegetic_music`.
- **Describes your reference pictures once.** Pick a picture and Bonsai's vision input writes
  what it shows for its role (a person, a place, an outfit, the look) into the description, in
  about 18 s. Prompts are then written from that text: fast, cache-friendly, and you can correct
  the description. The same picture is never described twice.
- **Keeps your LoRA trigger words.** A LoRA only fires on its exact trigger words, so save each
  LoRA once with its triggers and add it to a request: Bonsai is asked to write them word for
  word, and the check flags a trigger that is missing or was changed.
- **Uses the real clip length.** H3 renders 24 fps on a 17k+5 frame grid, so a requested 6 s clip
  is really 6.58 s. Shot timestamps and the FL2VA alignment line use the real length.
- **Checks every prompt** against the guides: sections and their order, task tags, picture
  numbers, retention markers, shot timestamps, dialogue format and description length. You get a
  score, a list of issues and one-click fixes.
- **Manages Bonsai for you.** It starts Bonsai when a prompt or chat message needs it, stops it
  again after 10 idle minutes and when the app closes (if the app started it), refuses to start
  while ComfyUI holds the VRAM, and has a **Free GPU for ComfyUI** button. A power switch at the
  top right turns Bonsai on or off at any time. It only stops the Bonsai on its own address
  (port 8080), never another program's `llama-server`.
- **Replaces Bonsai's web UI**: chat with pictures, videos and text files (long pastes become
  file chips), thinking levels, sampling settings, a context usage bar, the live server log and a
  GPU monitor, all without a browser.
- **A modern dark interface**: an icon sidebar with the workspaces (the menu behind the logo), a
  top bar with the workspace's title and the Bonsai switch, tool panels on the left and right of
  the editors as rounded cards, the Inter font with Phosphor icons, an accent colour of your
  choice and keyboard shortcuts for the main actions.
- **Has a command line tool, `bh3`**, for scripts and LLM agents such as Claude Code: no
  interactive prompts, JSON output and documented exit codes. `bh3 mcp` also serves it as an MCP
  server, so Claude Code can use it as tools.

## Workspaces

### Write

Turn a request into a prompt, laid out like Motion.

- **Top**: the steps (Pictures, What happens, Prompt), the mode (**r2v** reference to video /
  **f2v** first frame to video), **Templates** (one click puts a template into your own wording),
  **Writing** (thinking, temperature, max tokens, advanced; Describe pictures automatically; the
  last run's numbers) and one button: **Start Bonsai and write**, **Describe and write** (pictures
  without text are described first) or **Write the prompt** (Ctrl+Enter; Esc stops).
- **Plan first** (the main button, **Plan the clip**): Bonsai says what it understood from your short
  action - the place to catch a misread one - works it out into three options that fit her picture
  (how the move starts, builds and ends), suggests three cameras - each drawn as what it frames, a
  moving one looping its move - and the clip's length and cuts with why, the best of each marked
  *Recommended* (your own length and cuts marked *yours*), and may ask a question. Pick an option (or edit its text), write what to
  change ("slower", "I meant dancing, not shaking", "closer camera") and **Plan again** as often as
  you like; **Write with this plan** puts the action, camera, length and cuts into the form and writes
  the prompt.
  **Write now** skips the plan; **Back to my words** restores your own action.
- **Left**: **Form** or **Own wording**.
  - *Form*: **What happens** first (duration with the real H3 length, cuts, action), then the
    references (role such as person, place, outfit, prop, style or first frame; a description; an
    optional picture shown as a large thumbnail with its role's icon - click the slot, or drop
    pictures from Explorer onto the References card - and a "send to Bonsai" switch with a token
    warning; reorder and remove; up to 9 in r2v, first and last frame in f2v), the look (style,
    camera, place, outfit, people without a photo), dialogue lines, LoRAs (the same card as
    Motion's, see LoRAs below) and notes.
  - **Pictures are described for you**: pick a picture (click the slot; pick several at once to
    add a reference for each) and Bonsai looks at it once for the card's role - "Describing...
    12 s" with Cancel - and writes one paragraph into the empty description, marked *written by
    Bonsai - edit freely*, with a Re-describe button. Changing the role describes it again while
    the text is still Bonsai's. Text you typed is never overwritten: such a card has a **Describe
    with Bonsai** button, and a description that arrives after you typed is offered ("Use it")
    instead. Descriptions are saved by picture and role (`descriptions\` in the config folder),
    so the same picture is never described twice.
  - **Describe settings per picture** (Write and Motion): the sliders button in front of
    Re-describe / Describe with Bonsai sets the card's **Thinking** (Off, Low, Medium, High),
    **Temperature** and **Max tokens** (auto: 340, plus the thinking room) for Bonsai's
    description, with Reset and **Describe again with these**. Off and
    0.2 are the default and the tested setting (~18 s); thinking gives Bonsai 3,000-8,000 more
    tokens to reason first, takes 1-3 minutes a picture and runs the GPU hot. The button shows
    the settings when they are not the default ("Thinking low · 0.50"); they are saved with the
    picture, and each setting keeps its own saved description. Without a vision projector (mmproj) the card
    says so and you describe the picture in words. The Write button waits until the pictures are
    described. "Send to Bonsai" (off by default) still sends the picture itself with every prompt,
    at ~1,100 tokens and ~18 s each time.
  - No reference video: that is the **Motion** page's (below). Write neither shows nor sends it.
  - *Own wording*: the request text, editable, with "Rebuild from form" after you edit it. **Write
    sends what you see**: the form, or your own wording. A text that still has template blanks
    (`<person 1, look, clothes>`, `<...>`) is not sent - Bonsai would make up a scene.
- **One take** (no cuts) from the form is written part by part: her subject line (ending "Preserve
  her exact identity, face, hairstyle, body proportions, <her clothes>."), the take from start to
  end with every chosen LoRA phrase, and a summary that says "in one continuous take of N seconds".
  With cuts, dialogue or your own wording it is one request.
- **Right**: the prompt (monospace, editable, re-checked while you edit; Bonsai's reasoning above it
  when thinking is on), Copy, Save .txt, word count and score; below, the **Check** (issues, **Fix
  from check**, **Fix...**, Stop Bonsai) and the **Checklist** (before you render).
- **A pasted prompt** in the Prompt area, also one that is cut off mid-sentence, is checked as
  the kind it is (a cut-off end is reported as `prompt-cut-off`).
- The draft is saved: the request you are working on is still there after a restart.

### Motion

Her picture and another person's video in, the prompt in three forms out. The page the app
opens on (first in the sidebar; afterwards the page used last).

- **Top: the steps and one button.** Her picture · Video · Shot texts 6/6 · Prompt, each ticked,
  running or to do, and one button that does what is missing: **Start Bonsai and write** (when
  Bonsai is off and does not start by itself), **Describe and write** (her picture or shots have no
  text yet: Bonsai describes them, then writes), **Write the prompts** / **Write again**. Ctrl+Enter
  is the same button, Esc stops it. A line under it says what runs or what is missing, and warns
  when other programs (ComfyUI) hold the graphics memory.
- **Left: the inputs** - her picture (a short card; the description scrolls), shoe quick picks when
  her feet are not in the picture, the reference video card, LoRAs, notes. **Right: the outputs** as
  tabs - **With the video**, **Without the video**, **Cut prompts** (a Copy row for every cut, each cut opens to show its text) - each with Copy, its
  score and words; **Save** keeps the set (all forms + README) in `prompt_sets`, or in a folder you
  pick, or one prompt as .txt. Under the tabs, **In ComfyUI** (click a value to copy it) and the
  folded **Check** (Fix from check, Fix..., Stop Bonsai). Drag the line between the columns.
- **Plan first**, like Write: the main button (**Plan the clip**) has Bonsai go through the shots -
  what it understood of the whole clip, what will not fit (the video's props or ground, shoes her
  picture does not show), and for each shot the video's still, its camera (drawn as what it frames)
  and what she does in her own place and clothes, both editable. Say what to change and **Plan
  again**; **Write with this plan** puts the shots' words into the video's shot texts and writes.
  **Write now** skips it, **Back to my words** puts the shot texts back.
- **Its own page**: Motion has its own form, prompt and draft (`motion_draft.json`); nothing typed
  on Write shows up here, and Write never shows Motion's prompt. The reference video is only here:
  Write neither shows nor sends it, and a prompt written with a video opens here from History,
  Nodes and Fix.

- **Her place is required**: the video's place is never used, so Write waits until her picture
  gives one (Person + place, or a place picture); a picture still set to Person shows **Use Person
  + place**. A prompt without a place let H3 copy the video's lake and grass.
- **In ComfyUI:** the line under the steps names the duration, the motion video and the pictures
  the prompt is written for. Render with exactly these: a longer duration or a video with more
  shots leaves shots without words, and H3 copies the video there.
- **Reference video** (`<Video 1>`): choose or drop a video and **ffmpeg** finds its shots (cut
  times from the scene changes; the 6 cuts of the test clip at the frame), each shown with one
  still of three frames beside its text; the clip length follows the video (an 11.75 s video gives
  11 s, real 11.54 s). Bonsai describes every shot - its framing (shot size, facing, camera height
  and a pull-back or push-in, picked from fixed choices on big frames) and the movement - like the
  pictures, once, cached, *written by Bonsai - edit freely* - and the request lists the shots with
  their cut times, so the prompt has one `[Shot N]` per shot at the video's cut. The pictures give
  the person; the video gives the shots, cuts, camera, movement and body physics, and the person in
  it never appears (the check warns when the prompt does not say so, or takes her look from the
  video). Add or remove a cut, change its time, **Find shots** again, **Describe shots**; the
  sliders button next to it sets the thinking, temperature and max tokens of the shot descriptions (as for a
  picture; describe again redoes only Bonsai's own shot texts, never yours). ffmpeg
  comes from Settings / `ffmpeg_path`, `BH3_FFMPEG` or the PATH (`winget install ffmpeg`;
  ComfyUI's venv has one in `Lib\site-packages\imageio_ffmpeg\binaries`) - the card offers to
  choose it.
- **The three forms**: the same shots **without the video** (picture-only r2v, same duration) and
  as **cut prompts** - one per cut of the video, a single take of 3-8 s (5 s by default): the move once at
  natural speed, then a still hold, to render one by one and join; each clip says which part of
  the video it is (`shot 2 of the video, 00:03.042-00:04.625`). `bh3 forms` does the same on the
  command line. Tested: with the video the motion and the cut timing match
  best; without it one 11 s clip makes the moves in order but its cuts land 0.3-0.9 s late; one
  clip per cut keeps every move whole.
- **Section by section**, always: Bonsai writes the subjects, then each shot alone with its notes,
  cut and LoRA phrase; the app writes the summary, the retention lines, the style sentence and the
  cut times. Her figure and outfit stay in `<Subject 1>`, and every shot names where she is, her
  clothes and her hair once ("She is on the grey asphalt path from <Picture 1>, dressed in her ...,
  with her long straight black hair falling past her shoulders.") - without them a shot that looked
  like the video took its place and the other woman's pigtails. A LoRA phrase Bonsai put after her
  expression moves back to the movement.
- The video's other roles are in a **Video** node (Nodes) and `bh3 write --video-role`: **Same
  person** (the person in the video is the subject, described once; the clip remakes the video
  shot for shot) and **Camera only** (the cut times and camera moves; the action is yours). There,
  Settings > Prompt writing > Video prompts decides whether a motion request is written section by
  section.

### LoRAs (Write and Motion)

The LoRAs card lists the LoRA files ComfyUI has - found in its `models\loras` folders (Comfy
Desktop's model paths, `extra_model_paths.yaml`, the folders above her picture or ffmpeg, and
`lora_dirs` in the settings) - with a tick each: nobody types a name. Each row says what it has:

- **trigger phrases** (saved ones are matched to their file: "Slop bounce" is `H3_slop_bounce`) -
  and when ticked, **which phrase goes into which shot**: of a LoRA's phrases only those that fit
  go in, one per shot, the one that fits the shot's movement ("jiggle side to side" for a sway,
  "bounce up and down" for a step or a jump; a phrase is not used when no shot fits it);
- trigger words its **file** names (training tags such as `BBWBOUNCE`, Civitai sidecars:
  `.civitai.info`, `.metadata.json`, `.json`);
- **needs no trigger words** (a speed or quality LoRA: nothing goes into the prompt);
- **no trigger words yet** - Edit and paste its description.

**Edit**: the phrases one per line, a hint, "needs no trigger words", and its **description** -
paste the whole Civitai page or README: **Find triggers** reads "Trigger words: ..." lines, the
lines under a "Trigger Words" heading, quoted phrases and template sentences ("The woman <insert
action here>, causing her breasts to jiggle side to side/bounce up and down" gives both phrases) at
once; **Ask Bonsai** reads it with Bonsai, with High thinking (1-3 minutes, the GPU runs hot; only
phrases whose words are in the text are kept). Tick
the found phrases, Add, Save. A trigger that can not go into a prompt word for word (a pasted
template or a/b choices) is flagged with **Split into phrases**. `bh3 loras found` and `bh3 loras
triggers` do the same on the command line.

### Review

A render beside its reference video, shot by shot. The first visit opens the review of last time;
without one, Motion's prompt and video wait for a render, and **Open the newest render** opens the
newest video in ComfyUI's `output` folder.

- **Open a render** (or drop it): ComfyUI saved the prompt it was made from and the files it read
  in the video, so the prompt fills in and the motion video is found in ComfyUI's `input` folder
  next to `output`. Either can be picked or pasted too (or *Take the Motion page's prompt*).
- **Player**: ffmpeg decodes both videos into small frames once; the reference follows the
  render's time. The timeline shows the prompt's shots and your notes - click or drag to seek;
  Space plays and pauses, Left / Right step one frame.
- **Shots** (right): the camera each `[Shot N]` asks for (shot size, facing, height, move).
  **Check shots with Bonsai** makes a still of every shot of the render at the prompt's cut times
  and Bonsai reads its framing (about 15 s a shot, cached); each shot then says what differs
  ("wider: full body instead of thighs up", "faces side instead of from behind", "eye level
  instead of low angle"). Bonsai needs the GPU: close ComfyUI first.
- **Notes**: type what is wrong at the frame on screen (Enter adds it at that time). **Send to
  Fix** turns the notes and the camera findings into one fix of the prompt in the Fix workspace.
  The review (notes, prompt, reference, findings) is kept per render (`reviews` in the config
  folder) and comes back when the render is opened again.

### Camera

Each shot's camera of a prompt in 3D, to see before rendering whether the words ask for the
video's cameras. It follows the Motion page's prompt (else Write's) and its real clip length;
*Take Review's prompt* or a pasted one stops that. Cameras at the same place share one label
("1·3·5").

- The `[Shot N]` lines are read into cameras - shot size, facing, height, move - the same way the
  Review workspace reads them, and drawn around a 1.65 m figure that faces the front: the shot size
  sets the distance (close-up, waist up, thighs up, full body fill a 2:3 frame), the facing the
  angle around her (front, three-quarter, side, behind), the height a low, eye-level or high
  camera. A pull-back or push-in moves in the first part of the shot, an arc, pan or track across
  it; moving cameras show their path.
- Drag to turn the view, scroll to zoom, double-click to reset (Front, Side, Top, 3/4 presets).
  The timeline plays the cameras through the clip; the inset shows what the camera of the moment
  frames. A shot whose words name no camera stands at eye level in front - a hint to name it.

### Fix

Fix a prompt step by step: every fix becomes a version, so nothing a fix changed is lost.

- **Options first**: Bonsai thinks your fix through with the whole prompt (its thinking shows live):
  your fix spelled right, what the scene does now and what you most likely mean. Then it offers
  three ways to do the fix, worked through the whole movement, and ideas that would make the clip
  better (click one to add it). Each option has a short name, what you will
  see and how it differs, and its own changes (the words now struck through, the new words to
  edit). Pick one and **Fix with this**: only its changes are written in, every other word stays.
  "Not quite?" or **In my words** gets new options (earlier ones stay to pick); **Fix as I wrote
  it** skips them. Untick **Show options first** in Your fix to fix at once.
- **Where the prompt comes from**: Write (**Fix this prompt**, or **Fix from check**, which sends
  the check's problems at once), History (**Open in Fix**: the entry and the fixes before it
  that History still has become the versions) or pasted on the empty page, also cut off.
- **Timeline** on the left: v1, v2, v3 ... with their score rings, the fix that made each one,
  how many words it added and removed, the time and "from v1" when a version was fixed from an
  older one; the running fix at the end
  with its step, time and Cancel. Click a version to see it.
- **Centre**: the fix that made the version, then the prompt with its sections and the
  `<Subject N>` / `<Picture N>` / `[Shot N]` tags coloured, or - with **Changes** - what the fix
  changed: removed words struck through in red, added ones in green, against the version it was
  made from or any other you pick; **Copy** and **Use in Write** (shows
  it in Write with the request and fixes behind it; Undo there brings yours back).
- **LoRAs of vN** (right): the LoRAs whose trigger words the version is checked for, each with
  **Remove**, and your saved LoRAs to **Add**. Either sends a fix: Bonsai puts the triggers into
  the shots, tied to their movement, or rewrites only the sentences with the removed LoRA's
  phrase and keeps the others word for word; the new version is checked for the new set.
- **Show Bonsai** (right): let Bonsai look while it fixes. It lists the pictures (with a file) of
  the request the prompt came from and its reference video; **+ Picture...** and **+ Video...**
  add others (for a pasted prompt too; ffmpeg finds an added video's cuts). What you tick goes with
  every fix: her picture as it is, the video as one still per shot of the clip (its start, middle
  and end - the Motion page's stills are reused), each labelled for Bonsai (`<Picture 1> (Person +
  place)`, `<Video 1> shot 2 (00:03.036 to 00:04.605) ... the person in it is someone else`). They
  go on the fix's own message, so the earlier turns stay the same; a two-step fix shows them to
  the step that finds what to change. **Match the video** and **Match her picture** put a ready
  fix into the field (every shot against its still; her definition against her picture). The
  card says what it costs (about 500 tokens a still, 600-1,000 a picture, ~18 s per 1,100 tokens)
  and warns when a fix with this Max tokens may not fit Bonsai's context. Nothing is ticked at
  first.
- **Right**: the version's check with **Fix from check**, the library's fixes as buttons and a
  field for your own, **One step | Two steps** with the thinking for it (see [Why thinking is off
  by default](#why-thinking-is-off-by-default)); **Fix vN** (Ctrl+Enter in the field) makes a new
  version from the one selected. A two-step fix shows what it found to change while it runs and
  keeps the list with the version (*What Bonsai changed*). The fixes before it go along with the new fix, so a version written again whole
  (after a fix came back cut off) keeps them.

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
  shots, cuts, camera and movement - the same card as in Write, in Properties). The Shot's
  Request goes into a **Prompt** node: the output, like ComfyUI's Save Image.
- Nothing happens while you wire. **Run** (Ctrl+Enter) checks the graph and lists what is
  missing, has Bonsai describe the wired aspects and the video's shots that have no text yet
  (pictures it saw before come from the description cache), then writes the prompt into the Prompt node, live, with its
  check score. A person who takes two or more of face, hair, body, outfit and pose from one
  picture is one look at the whole person, not one per aspect (Properties shows it as **Whole
  person**; an aspect you type yourself still wins). The running node has a green outline, a failed one a red outline; **Cancel**
  stops the run. The prompt is saved to History; **Open in Write** checks and fixes it there.
- The graph becomes the same form the Builder makes, so Bonsai gets the request it is tuned for
  and the prompt follows the guide like one from Write: one `Ref N: ... (role).` line per
  picture in the order they are used (shown on the node; people from top to bottom), its role
  from the wires (face -> person, face + place -> person and place, only an outfit -> outfit
  ...), then the shot line. What the role line does not say becomes a note ("Put the outfit of
  Ref 2 on the woman: only the clothes, not the person wearing them"). History keeps the form,
  so Open in Write opens it in the Builder. In ComfyUI, load the pictures in the same Ref order.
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

Talk to Bonsai directly, as in its web UI.

- Conversations on the left (new, rename, delete), saved automatically.
- Messages with role, collapsible reasoning and copy; Enter sends, Shift+Enter adds a line; Stop.
- **Attach** (or drop on the window) pictures, videos and text files:
  - **Text files** (.txt, .md, .json, .srt ...) show as a chip with their lines and words, not in
    the message box; Bonsai gets their text with the file name. A paste of 2,500 characters or more
    (a whole H3 prompt) becomes such a chip too ("Pasted text 1.txt"). In a sent message the file
    folds open to its text.
  - **Videos** (mp4, mov, webm ...): ffmpeg finds the shots and each shot goes to Bonsai as one
    picture of three frames in time order, with the video's length and shot times (at most 12
    shots, ~1,100 tokens each). Needs ffmpeg, as for reference videos.
- Right panel: system prompt (none, H3 r2v, H3 f2v or your own; **Load from a text file...**
  makes a .txt your own), generation settings, a context usage bar (prompt tokens of the context
  size, and what the attachments add), regenerate and clear.

### Library

The texts behind the writer, ready to edit: the r2v and f2v system prompts, the r2v video rules
(added to the r2v system prompt only for a request with a reference video), the request templates,
the follow-up fixes, the checklist and short readable guides - also **Guide - motion from a video**
(the book button on the Reference video card opens it): building a motion prompt from a reference
video step by step, what to check in Bonsai's shot texts, LoRAs and ComfyUI. Guides open as a formatted
page (headings, lists, tables); **Edit** shows their text. Save (Ctrl+S), Revert, Reset to
built-in, Copy, and a token count while Bonsai runs. Edited items get a badge; your versions are
stored separately, so the built-in texts are never lost.

### LoRAs

A page of its own for your LoRAs and their trigger words, connected to nothing else.

- **Your LoRAs** (left): the saved LoRAs with their trigger phrases and descriptions - the same
  `loras.json` list the LoRAs cards of Motion and Write pick from. Tick the ones to put into the
  rules; click one to edit it, or **New LoRA**.
- **Edit** (middle): name, trigger phrases (one per line, word for word), what each phrase is for,
  and the description (its Civitai page). **Read the phrases** finds the trigger phrases in the
  description at once; **Ask Bonsai (High thinking)** has Bonsai read it, thinking it through
  (1-3 minutes, the GPU runs hot; Cancel stops it), and adds the phrases it finds and what each is
  for; **Copy a question for Bonsai** does the same through Chat (set Thinking to High there) -
  paste its answer under *Bonsai's answer* and **Read the answer** adds them. Save, Delete.
- **Rules for Bonsai's chat** (right): **Copy the rules**, paste them into Chat, paste your prompt
  of any format below *The prompt:* and send. They list the ticked LoRAs with their phrases, what
  each is for and their descriptions, and tell Bonsai: use a phrase only where the prompt already
  shows what it is for (else leave that part, or the whole prompt, unchanged); the phrases of one
  LoRA never go together; never add a movement just to use one; word for word; replace words
  that say the same instead of adding beside them; keep every other word, line and the format.
  Templates with placeholders (`<insert action here>`, `a/b`) stay out.

### Convert

A copy of an original video as a ComfyUI input for the H3 workflows, like the
`motionref - ... (24fps 512x768).mp4` files: H3 reads reference video at 24 fps, and a full-size
clip costs ComfyUI several GB of RAM to decode.

- **Original video**: Choose or drop it; ffmpeg reads its length, size and frame rate.
- **Part**: the whole video or a start and end; **Find shots** lists its shots (ffmpeg's cuts)
  with a still each, **Use this shot** keeps just that one (a motion reference of one shot).
- **For ComfyUI**: size 512x768 (portrait) or 768x512 (landscape, picked from the video) or your
  own; how the picture fills it - **Crop to fill** (default: the overhang is cut off evenly),
  **Black bars**, or **Stretch** (squeezes the person when the shape differs); frame rate (24,
  what H3 reads); keep the sound; quality (x264 CRF, 14 by default).
- **Save as**: ComfyUI's input folder, found from its model folders (another one is remembered),
  and the name of the earlier copies (`motionref - <name>[ <start>-<end>s] (24fps 512x768).mp4`),
  or your own. **Convert** runs ffmpeg with a progress bar and Cancel; then **Show in folder** and
  **Copy the name** (for the workflow's video loader).

### Frames

Every frame of a video explained by Bonsai: what is visible in it and what changed since the
frame before, so the whole motion is written down instead of guessed from a few stills. Not
connected to the other workspaces: copy or save what it wrote.

- **Video**: Choose or drop it; ffmpeg decodes every frame once (small JPEGs, reused next time).
- **Frame rate**: the video's own (every frame) or 24 / 16 / 12 / 8 / 6 / Other; at a lower rate
  the frame nearest each step is kept, as ffmpeg's `fps` filter does (11.75 s at 30 fps: 352
  frames; at 12 fps: 141). **Play a real copy at 12 fps** makes a copy at that rate with its sound
  and opens it in your video player.
- **Player**: the original beside the video at the chosen rate (each kept frame held until the
  next, so you see what the rate loses), Play (Space), one kept frame back / on (Left / Right),
  speed 1x, 1/2x, 1/4x, and the shown frame's explanation under it.
- **Timeline and range**: every frame from left to right with the range between two handles (drag
  them; the rest is dimmed), the cuts as amber lines with the shot's number, the shots left out in
  red, the explained frames as a green line and the player's position (click or drag to move it).
  Under it: the range as frame numbers, **Start here (I)** / **End here (O)** at the player's frame,
  **Whole video**, and **Loop (L)**, which plays only the range over and over (also at 1/2x, 1/4x).
- **Filmstrip**: every kept frame as a thumbnail in a row under the player, with its number and a
  dot (green: explained, orange: being explained); the frames outside the range or in a shot left
  out are dimmed, each cut is marked with its shot; the player's frame is framed in blue and the
  row follows it. A click shows that frame in the player and its card.
- **Cuts and shots**: **Find cuts** (ffmpeg, with a **Sensitivity**: lower finds more cuts, soft
  ones too; it replaces the cuts there are), **Cut before frame N (C)** at the player's frame, and
  the shots, one row each: a tick to use it, its first frame, its frames and length, a loop button
  (the range becomes the shot, played over and over) and the cut's remove button. Saved per video.
- What is explained, copied and saved: the kept frames inside the range **and** in a ticked shot.
  A request never compares across a cut: the first frame of a shot is shown alone and gets
  "New shot (cut)" as its Changed.
- **Bonsai**: frame size (384 / 512 / 768 px, the longest side), frames per request (6 by default),
  **Full details** on every frame or only on every Nth (the frames between get only what changed:
  faster), and **Pause when hot** (waits between requests from 87 °C until 75 °C; off by default).
  The estimate says how many requests and about how long (one request of 6 frames takes ~45 s on
  the RTX 4060 laptop, and the GPU runs at ~88 °C).
- Each request shows Bonsai a run of frames, the kept frame before them (with the last full
  description written) and, for the camera only, a frame about **1 second earlier** in the same
  shot (one frame to the next a slow zoom is a few pixels; over a second it shows). It also says
  what the pixels say changed between frames (how much of the picture, and where, or that a frame
  is a repeat). Each frame gets three tracks:
  - **Character**: each person (Subject 1, Subject 2) - how they look, their whole pose, what moved
    since the frame before and what that did to the clothing, the body and the hair (movement and
    look stay together);
  - **Camera**: the framing of the frame - shot size, which part of each person is in the picture
    from top to bottom, about how much of the picture's height they fill (a percentage), where they
    are, angle and height - and how the camera moved relative to the people (zooming out from
    Subject 1, following, panning, holding). Written for every frame, so a zoom out and back in, or
    a pan left then right, shows in the order of the frames;
  - **Environment**: the place, background and light, and what changed in them (more coming into
    view as the camera pulls back, the horizon moving).

  Thinking is off. Explanations written before the tracks (Details / Changed) still open and
  export; **Explain again** gives them the tracks.
- **Explain / Continue / Stop**: progress, time left, the GPU temperature. The explanations are
  saved after every request (and an edit a moment after typing), per video, frame size and rate:
  Stop (or a crash) loses at most the request on its way, and Continue goes on with the first frame
  not explained. **Copy and save** says so and has **Show in folder**.
- **The page remembers where you were**: the video's location, frame size, rate, range, Loop, the
  player's position and the card page are saved as they change; the next start (or coming back to
  Frames) opens the same video there, with its explanations and cuts. A video that was moved is
  named, to choose again.
- **Frame cards**, 24 a page: the picture (click: show it in the player), Character, Camera and
  Environment to edit, **Explain again**. **Copy all**, **Save .txt** or **.json**: the JSON has
  the video's path, rate, frame count, size and length, and per frame `character`, `camera`,
  `environment` and a `code` - a fingerprint of the frame's picture.
- **Open .json...** loads such a JSON to go on editing it: its video opens at its rate (when it was
  moved, **Find the video...**), and the frames are checked against it - the frame count, rate and
  size, and each frame's picture against its code ("All 47 frames match the video", or "3 of 47
  frames do not match: frame 100-102" for another video, encode or cut). Then **Load** (or
  **Replace** / **Merge** when explanations are already saved for the video at that rate: Merge
  keeps the others and lets the JSON's frames win), with "anyway" when something does not match,
  or **Cancel**. An older JSON without codes is checked by its frame count and rate only. Its shots
  become the video's cuts when it has none.

Small moves between frames 1/30 s apart are hard for Bonsai to see at 512 px; a bigger frame size
or a lower rate (bigger steps) shows more of them.

### Motion text

The `.json` the Frames page saves turned into a smooth, detailed text of the video: per shot the
person's whole look, everything they do and the camera, with timed beats. Not connected to the
other workspaces: copy or save the text.

- **Frame notes (JSON)**: Choose or drop the `.json` (Frames > Copy and save > .json), or paste
  it. **What it holds** lists the video, its rate, the explained frames and the shots.
- All the notes of a video are far more than Bonsai reads at once, so each shot is written on its
  own; a shot longer than **Frames per part** (60 by default) or with very long notes is split
  into parts, each going on from the end of the one before. A request has the first frame in full,
  one every 10 frames, and for every frame its Camera track and what moved (older notes: the
  description and every frame's change), in time order.
- Each shot gets **Look** (each person's hair, face, body, clothing), **Character** (one smooth
  paragraph of everything each person does, in order with times: the tiny changes joined into
  continuous movements, what they do to the clothing and body, still frames as holds), **Camera**
  (the framing at the start and end and every zoom, push in, pull back, pan, tilt or hold with its
  times and relative to whom, read from every frame's framing), **Environment** (the place,
  background and light and what changes in them) and **Beats** (`2.00-2.40 s: ...`, one line per
  stretch where the movement changes). Only what the notes say; thinking off.
- **Combine** (it runs by itself when the last part is written): Bonsai joins the parts of each
  shot into one smooth text, then the shots into one **complete motion** text of the whole video -
  **Look** once per person, **Motion** (everything in order with times, what each person and the
  camera do at the same moment, each cut told as a transition), **Camera**, **Environment** and
  **Beats** for the whole video with a line per cut. Each movement and time is kept and told once
  where parts meet. A long video is combined in groups first (Bonsai reads ~16k tokens at once).
  The **Complete motion** card on top is editable, with **Copy** and **Save .txt**; when a part is
  written again or edited it says the text is out of date: **Combine again**.
- One card per part under it, its text editable, **Write again**; **Copy parts** and **Save parts
  .txt** give the parts shot by shot with `--- cut ---` between shots. All texts are saved per
  input (by its content), so the same JSON reopens with them.

### Watch

A video to its prompt, step by step (the start page). Bonsai watches the video shot by shot and
writes its motion, with no frame notes: what the subject does from its **video input**, the camera
from **still frames**, the two merged. On a test shot the video caught a leg crossing that frame
notes missed, and the frames got the camera's pull-back right where the video alone did not, so
each does what it is good at. The watched shots then become the prompt, with another subject or
place when you like.

The left side is five numbered steps. The step at hand is open with one line saying what to do; a
finished step folds to a ✓ and what was chosen (**Change** opens it again); a later step waits
greyed. The middle follows along: **Shots**, **What Bonsai saw** and **Prompt** tabs.

1. **Video**: Choose or drop one, or open **the Frames page's**. Its frames are decoded once and
   shared with the Frames page.
2. **Shots**: on the **Shots** tab, click a shot's picture to play it (over and over; click again
   to stop) and tick the shots to watch (each shows its times and whether it is watched). They are the Frames page's cuts (the same `cuts.json`); **Find the
   shots again** asks ffmpeg. Shots next to each other make one prompt.
3. **Watch**: **Watch N shots** (or **Watch the rest**), with the time it takes; Bonsai starts by
   itself, and **Stop** keeps what is watched. The **What Bonsai saw** tab shows each shot's text
   as it comes (editable) beside the shot, which plays when you click it, so you can check what
   Bonsai wrote: the look, every movement with its time, the camera and the place. Once watched,
   the page opens this tab. Each card has **Watch again** (everything, only the movement, only the camera or
   only the shot's text) and **How Bonsai saw it** (the two answers it was made from; a change
   marks the shot's text out of date). A shot watched in parts is put together right after.
   **Copy all** and **Save .txt**; **One text for the whole video** (several shots) writes them as
   one smooth text, which the prompt does not need.
4. **Change** (optional): drop or choose a picture, then pick in a small table where each part
   comes from - **the video** (its still heads the column) or **your picture**: **Face & hair**,
   **Body**, **Clothes** and **Place** (or **the place from another picture**). **The new video**
   says the result in a sentence ("The subject with the face & hair and body from new.jpg and the
   clothes from the video, at the video's place, moving like the video."). Bonsai describes only
   what is used, each part on its own: the picture's parts taken (so its other clothes and its
   pose stay out), the video's parts kept (from a still of the shot, so the old look of a part
   replaced stays out) and the place; **What Bonsai sees** shows each, editable, with **Ask again**.
   Choosing a picture or a part does not start Bonsai: it looks with **Let Bonsai look now** (to
   check or edit what it sees first) or as the first part of Make the prompt.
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

How Bonsai watches: its video input looks at only a few frames of a clip, so a shot longer than
the **part length** (3 s by default, 2 to 5 s) is watched in parts. Each part takes three requests
(thinking off): its **clip** (made from the decoded frames) - what the subject does: every body
part, weight shifts, steps, leg crossings, what it does to the clothing, body and hair. llama-server
takes a clip's frames at a fixed rate, so the clip plays slower (**clip speed** ½ by default;
normal or ⅓) for Bonsai to see more of them, and the times of its answer are put back to normal
speed; **frames per part** (16 by default; 8, 12 or 24) with their times - the framing at the start
and end and every zoom, push in, pull back, pan or hold; and a **merge** of both into Look, Motion,
Camera, Environment and Beats. Times are moved to the video's. About 2 minutes per part.

- **More options** (folded): the **cut score** for finding the shots, the part length, frames per
  part, clip speed, **Pause when hot** (off by default; waits at 87 °C until 75 °C), and **Compare
  with the Motion text page** (a Compare tab: the text beside the Motion text page's text of the
  same video, found by the video of its Frames JSON, or any `.txt` with **Open .txt...**).
- **Bonsai's video input** (in step 3 when needed): llama-server decodes a clip with ffmpeg and
  ffprobe found on its PATH. **Download ffmpeg** (or `bh3 runtime ffmpeg`) puts gyan.dev's build
  (110 MB, checksum checked) in `%LOCALAPPDATA%\BonsaiH3Writer\runtime\ffmpeg\bin`, and the app puts
  that folder on Bonsai's PATH whenever it starts it. A Bonsai started before the download (or
  outside the app) cannot read a clip: the page says so with **Restart Bonsai**.
- Every answer is saved per video as it comes (`watch\<key>.json`), so Stop or a crash loses at
  most the request on its way, and the video reopens with its texts and its prompt.

### History

Every written prompt is saved with its request, settings, timings and check score (unless you turn
history off in Settings). Search, filter by mode or stars, preview the request and the prompt,
Copy, **Open in Write**, **Open in Fix**, Export .txt, Star and Delete.

### Bonsai

Everything about the server.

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
- **Bonsai itself**, one of:
  - **model files on your PC** - a Bonsai 2 `.gguf` (and its `*mmproj*.gguf` for pictures), used
    where they are; the app downloads the matching `llama-server` build (see
    [Run without Bonsai-demo](#run-without-bonsai-demo)),
  - **a download** from the app (server build + Bonsai 2 27B, about 6.7 GB), or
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
- **An NVIDIA GPU is recommended.** Tested on an RTX 4060 Laptop GPU with 8 GB; Bonsai 27B then
  uses about 7.7 GB of VRAM. Other llama.cpp backends work, more slowly.
- Windows PowerShell 5.1 (part of Windows) runs the launcher. The GPU card uses `nvidia-smi`, which
  comes with the NVIDIA driver.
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
- **Download Bonsai** - the server build for your GPU plus Bonsai 2 27B PTQ1_0 and its vision
  projector (about 6.7 GB), with the total size and the free disk space shown first.
- **Bonsai-demo folder** - as before:

1. It lists the Bonsai installs it finds (for example `D:\Bonsai-demo`, `C:\Bonsai-demo`,
   `%USERPROFILE%\Bonsai-demo`, `%USERPROFILE%\Documents\Bonsai-demo` or a `Bonsai-demo` folder
   beside the app's folder). Pick one, or click
   **Browse...** and choose your Bonsai-demo folder (the one with `start_bonsai.bat`, `scripts\`,
   `bin\` and `models\`).
2. The validation list shows what was found: launcher, `llama-server.exe`, model and vision
   projector.
3. Click **Use this folder**.

That's all. From now on the app starts and stops Bonsai itself. To use another folder later, open
the **Bonsai** workspace and click **Change** under Install. **Import into the app** (on the same
page) copies the folder's `llama-server`, model and projector into the app's own folder (or moves
them, with "Move instead of copy") - optional: using the folder needs no copy.

## Run without Bonsai-demo

The app can run Bonsai on its own: it starts PrismML's `llama-server.exe` directly with the flags
the demo's `start_llama_server.ps1` passes for a Bonsai 2 model (`--jinja`, the model card's
sampling, `-ngl`, `-fa on`, context, `--mmproj`, the image-token cap, the 4-bit KV cache when
chosen). Where the files come from is up to you, and they can be mixed:

| Piece | From |
|---|---|
| Model (`.gguf`) | any file on your PC, used **in place** (nothing is copied) - or downloaded from Hugging Face (the catalog, or any `owner/repo` + file) - or imported from a Bonsai-demo folder |
| Vision projector (`*mmproj*.gguf`) | found next to the model, picked by hand, or downloaded with the model; without it image input is off |
| Server (`llama-server.exe`) | downloaded by the app (PrismML's llama.cpp release `prism-b10787-73bfe6c`), any `llama-server.exe` of PrismML's fork on your PC, or a Bonsai-demo folder's `bin\cuda` |

The Bonsai 2 formats (PTQ1_0, PQ2_0) only load in **PrismML's llama.cpp fork**, not in stock
llama.cpp. The app picks the build like the demo's `setup.ps1`: NVIDIA driver with CUDA 13.3 or
newer (as `nvidia-smi` reports it) -> the CUDA 13.3 build (~545 MB with the CUDA runtime), 12.4 or
newer -> CUDA 12.4, no NVIDIA driver -> Vulkan when `vulkaninfo` is on PATH, else CPU (slow). You can
choose another one.

Downloads go to `%LOCALAPPDATA%\BonsaiH3Writer\runtime\` (`bin\<release>-<backend>\` for server
builds, `models\<owner>--<repo>\` for models); Settings > Bonsai server > **Models folder** puts the
models elsewhere, e.g. on another drive. Downloads resume: a cancelled or broken download keeps its
`.part` file and continues where it stopped. Every file is checked against its sha256 before it is
used. A gated or private repo needs a Hugging Face token (Settings > Bonsai server, or `HF_TOKEN`).

All of this is in **Bonsai > Models** (the tab next to Log): what Bonsai starts from, the downloads
with speed and time left (Cancel / Resume), the server build for this PC, the models on this PC
(**Set active** - applies on the next start, **Restart now** offered - and **Delete**, which asks
first and only ever deletes files in the app's models folder), the catalog (27B PTQ1_0, 27B PQ2_0,
9B, 4B, 2B) and a form for any Hugging Face model. Settings > Bonsai server holds the paths and the
launch options (GPU layers, image tokens, 4-bit KV cache, extra arguments).

From the command line: `bh3 models list | download | import | use | remove` and
`bh3 runtime show | download | ffmpeg` (see [docs/CLI.md](docs/CLI.md#models)).

## New PC without Bonsai-demo

You have `Ternary-Bonsai-2-27B-Uncensored-Heretic-PTQ1_0.gguf` and
`Ternary-Bonsai-2-27B-mmproj-Q8_0.gguf` in some folder, and nothing else:

1. Start `bonsai-h3-writer.exe`. The Setup dialog opens on **Model files on this PC**.
2. Click **Browse...** and pick the model `.gguf`. A `*mmproj*.gguf` in the same folder is found by
   itself (else pick it with the second **Browse...**; without one, image input is off).
3. **Server: Not installed** - click **Download server build (CUDA 13.3, 544 MB incl. CUDA
   runtime)**. The build is picked from `nvidia-smi`; without an NVIDIA driver the dialog says so
   and offers Vulkan / CPU. A progress bar shows the speed and the time left; Cancel keeps what was
   downloaded.
4. When it is done, **Use this model** is enabled: click it. The config now holds the model and
   projector paths (where they are) and the downloaded server.
5. Write a prompt: Bonsai starts by itself.

If Windows lacks the Visual C++ runtime the server needs (`VCRUNTIME140.dll`, `MSVCP140.dll`,
`VCOMP140.DLL`), the dialog and the Bonsai workspace say so before a start and link to
[vc_redist.x64.exe](https://aka.ms/vs/17/release/vc_redist.x64.exe).

The same from the command line:

```powershell
bh3 models use "E:\Models\Ternary-Bonsai-2-27B-Uncensored-Heretic-PTQ1_0.gguf"   # projector found next to it
bh3 runtime download                                                            # the build for this GPU
bh3 status                                                                      # says what is still missing
bh3 write --mode r2v --request "..."                                            # starts Bonsai when needed
```

## Quick start: write a prompt

1. If ComfyUI is running, close it: Bonsai needs the GPU. The app warns you when it is still
   holding VRAM.
2. Open the **Write** workspace and choose **r2v** or **f2v** in the left toolbar.
3. Describe the clip in the **Builder**: a role and a picture (Bonsai describes it) or a short
   description for each reference, the duration, the action, the look. Or click a template on the left and fill in the
   `< >` parts in the **Text** tab.
4. Click **Write prompt** or press **Ctrl+Enter**. If Bonsai is off, the app starts it and waits
   for the model to load; the status bar shows the progress. With thinking off, the prompt is
   written in about 10-25 s.
5. Look at the check badge and the **Check** panel. If something is wrong, click a **Fix** (for
   example "Make the detailed_description longer") or type your own. Fixes are sent as follow-ups
   and cost only a few hundred tokens, because Bonsai keeps the system prompt cached.
6. **Copy** (Ctrl+C) and paste the prompt into H3 in ComfyUI. The **Checklist** panel lists the
   ComfyUI settings to check before you render (duration, size, reference order).
7. Done? Bonsai stops by itself after 10 idle minutes. To free the GPU right away, use the power
   switch at the top right or **Free GPU for ComfyUI** in the Bonsai workspace.

Tips:

- **Pick a picture: Bonsai describes it once** (~18 s) and the prompt is written from that text -
  edit the description if something is wrong. Sending the picture itself with every prompt costs
  about 1,100 tokens and 18 s each time on an 8 GB laptop, and a good description works just as
  well. The picture order in the request must match the order of the reference images in ComfyUI.
- **Real lengths** used in the prompts:

  | Requested | 3 s | 4 s | 5 s | 6 s | 8 s | 10 s | 15 s |
  |---|---|---|---|---|---|---|---|
  | H3 renders | 3.04 s | 4.46 s | 5.17 s | 6.58 s | 8.00 s | 10.13 s | 15.08 s |

- If an answer goes badly wrong, write it again instead of piling up fixes: long conversations
  fill Bonsai's context.

## Why thinking is off by default

Bonsai 27B is a reasoning model, but for this job the app switches thinking **off**
(`enable_thinking: false`) and uses **temperature 0.4**. That was measured, not guessed, on an
RTX 4060 Laptop GPU (8 GB):

- With thinking on (`low` and `xhigh`), Bonsai spent 1,000-3,000 tokens reasoning without
  writing the prompt.
- With thinking off and temperature 0.4, every test run gave a valid prompt in 10-25 s.

The system prompts already contain the rules and worked examples, so Bonsai does not need to
reason its way to the format. You can still choose per job in the **Generation** panel:

| Thinking | Sent to Bonsai | Use it for |
|---|---|---|
| **Off** (default) | `enable_thinking: false` | prompt writing: fastest and most reliable |
| Low | `reasoning_effort: "low"` | some reasoning; can still use thousands of tokens |
| Medium | `reasoning_effort: "medium"` | more reasoning, slower |
| High | `reasoning_effort: "xhigh"` | full reasoning; slowest, may hit the token limit |

Reasoning and answer share the **Max tokens** budget, so raise it when you turn thinking on.

**Fixes are different.** A fix that changes who someone is has to change every section that
describes them - a man made into a boy also loses his beard - but the original request ("a man
with a thick black beard") pulls the answer back. So a fix goes one of two ways:

- **Two steps** (default): two requests, each in a fresh context, without the request the prompt
  came from. First Bonsai reads only the prompt, the fix, the fixes before it and the problems
  the check finds, and lists every place to change ("subject_definitions: "a man in his forties
  with a thick black beard ..." -> "a boy of about ten ..."); then, under the H3 system prompt,
  it writes the prompt again with that list. The list itself is the reasoning, so no thinking is
  needed; the Fix workspace shows it with the version.
- **One step**: one request after the conversation the prompt came from, thinking Low.

Every fix ends with "Carry this fix through the whole prompt ...". Measured with "Change the man
into a boy of about ten" on a prompt about a bearded man in his forties (8 GB laptop):

| Way | Thinking | Time | Result |
|---|---|---|---|
| **Two steps** (default) | **Off** (default) | 47 s | every place changed - even "the lines around his eyes" |
| Two steps | Low / High | ~5 min | step 1 thought until it ran out of 8,000 tokens and listed nothing |
| Two steps | Medium | 4.7 min | every place changed |
| One step | Off | 26 s | beard gone, but broad shoulders, deep voice and grey-streaked hair kept |
| One step | **Low** (default) | 64 s | a boy everywhere: small frame, short dark hair, small footsteps |
| One step | High | 5 min | thought 4,000+ words, cut off at 8,000 tokens, grey-streaked hair kept |

Choose the way and its thinking in the Fix workspace's **Your fix** card or in Settings > Prompt
writing > Fixes (`fix_method`, `fix_steps_thinking`, `fix_thinking`, `fix_max_tokens`);
`bh3 fix --one-step` / `--two-steps` for one fix.
Default settings for prompts: temperature 0.4, top-p 0.95, top-k 20, min-p 0.05, max tokens 1500.
For chat: temperature 0.7 and max tokens 2048. Both can be changed in **Settings**.

## Bonsai and ComfyUI share the GPU

On an 8 GB GPU, Bonsai 27B (about 7.7 GB) and ComfyUI cannot run at the same time, so the app
hands the GPU back and forth:

- **Auto-start** (on by default): Write prompt and chat messages start Bonsai when it is not
  running. The start is refused while other programs use more than 1,500 MB of VRAM (the **VRAM
  busy threshold**; 0 turns the check off), and the message names them, for example
  "python.exe (ComfyUI?) uses 6.1 GB".
- **Auto-stop** after 10 idle minutes (0 = never) and **stop on exit**: these only apply to a
  Bonsai that the app started, and they end only that launcher and its server. Auto-stop also
  waits while another client (Bonsai's web UI, `bh3`, a script) is still getting an answer.
- A Bonsai you started yourself (for example with `start_bonsai.bat`) is simply used and never
  stopped automatically. **Stop** and **Free GPU for ComfyUI** stop it anyway: they end the
  `llama-server` on the app's server address (port 8080). A `llama-server` that another program
  runs on another port is never touched.
- Launch options are passed to the launcher as environment variables: context size as
  `BONSAI_CTX`, "vision projector on CPU" as `BONSAI_MMPROJ_CPU=1` (frees about 0.9 GB of VRAM,
  images are encoded more slowly), plus any extra variables you add, such as `BONSAI_KV4=1`.

## Closing the app

- If a prompt, a fix or a chat answer is still being written, or the **Library** has unsaved
  edits, closing the window asks first instead of throwing that work away.
- The **Write** draft is kept and comes back on the next start.
- A Bonsai that the app started is stopped (**Stop on exit**, on by default); a Bonsai you started
  yourself keeps running.

## Command line: bh3

`bh3.exe` does the same work as the app, for scripts and LLM agents. It uses the Bonsai folder,
settings, library texts and history of the app, starts Bonsai when a prompt needs it, never asks
questions, prints results on stdout and progress on stderr, and gives stable JSON with `--json`.

```powershell
# Is Bonsai installed and running? (exit 0 = ready)
bh3 status

# Write an r2v prompt (the prompt on stdout, the check summary on stderr)
bh3 write --mode r2v --request "Ref 1: a young woman with short black hair in a denim jacket. Ref 2: a rainy neon street at night (place). 6 s, one take: she turns to the camera and smiles. Style: 35mm film look."

# The same from a file, as JSON, and stop Bonsai afterwards if this command started it
bh3 write --mode f2v --request-file req.txt --json --stop-after

# Fix the newest prompt: with your own words, or with what the check found
bh3 fix --last --fix "Make the detailed_description longer (about 350 words)."
bh3 fix --last --from-lint

# Fix a prompt you pasted into a file, also a cut-off one (written again whole)
bh3 fix --file cut.txt --from-lint --duration 6

# Check a prompt you already have
bh3 lint --file p.txt --duration 6 --refs 2

# Let Bonsai describe a reference picture once (cached), for the request's "Ref 1: ..." line
bh3 describe photo.jpg --role person

# A reference video: ffmpeg finds its shots, Bonsai describes them; then a prompt that follows it
bh3 video dance.mp4 --role motion --describe
bh3 write --mode r2v --video dance.mp4 --video-role motion --describe --request "Ref 1: a woman in a white dress (person). 11 s."
bh3 lint --file p.txt --duration 11 --refs 1 --video-role motion --video-cuts "3.04, 4.6, 6.37, 8.04, 9.81"
```

| Commands | What they do |
|---|---|
| `status`, `start [--wait]`, `stop`, `restart` | Bonsai server status and control (`stop` frees the GPU for ComfyUI) |
| `write`, `fix`, `lint` | write a prompt, send a follow-up fix, check any prompt |
| `describe <IMAGE> --role ROLE` | Bonsai describes a picture once (cached) for its role |
| `video <VIDEO> [--role ROLE] [--describe]` | ffmpeg finds a reference video's shots; Bonsai describes them (`<Video 1>`) |
| `chat` | one message to Bonsai, optionally with an H3 system prompt or images |
| `templates`, `template <ID>`, `fixes`, `system-prompt`, `guide` | the library texts, including your edits |
| `history list \| show \| export \| delete` | the saved prompts |
| `lengths`, `tokens`, `gpu`, `logs` | real clip lengths, token counts, GPU and server log |
| `config show \| get \| set`, `install detect \| set \| show` | settings and the Bonsai folder |
| `mcp` | an MCP server on stdin/stdout for Claude Code and other agents (see below) |
| `agent-guide`, `version` | the guide for LLM agents, the version |

Exit codes:

| Code | Meaning |
|---|---|
| 0 | success |
| 1 | failure (with `lint` and `write --strict`: the prompt has check errors) |
| 2 | wrong arguments or empty / invalid input |
| 3 | Bonsai is not running and could not be started |
| 4 | Bonsai answered with an error or an empty answer |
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
H3 prompts with the local Bonsai and that it should run `bh3 agent-guide` first. The guide
([docs/AGENT_GUIDE.md](docs/AGENT_GUIDE.md)) gives the recommended flow (`bh3 status --json`, then
`bh3 write ... --json --stop-after`, check `lint.ok`, then `bh3 fix --last ... --json`), how to
describe the pictures, the H3 format rules in brief and the exit codes. Or connect `bh3` as an
MCP server, as described next.

## Use it from Claude Code (MCP)

`bh3 mcp` is an [MCP](https://modelcontextprotocol.io) server: Claude Code (or another MCP client)
starts it and gets tools to write, fix and check H3 prompts with your local Bonsai, using the
app's Bonsai folder, settings and library. Add it once, with the path of your `bh3.exe`:

```powershell
claude mcp add bonsai-h3 -- "C:\Tools\BonsaiH3Writer\bh3.exe" mcp
```

Then ask Claude for an H3 prompt in plain words; `claude mcp list` shows whether the server
connects. The tools, their arguments and the setup for other clients are in
**[docs/MCP.md](docs/MCP.md)**.

## Keyboard shortcuts

| Keys | Action |
|---|---|
| Ctrl+1 ... Ctrl+8 | Write, Nodes, Fix, History, Chat, Library, Bonsai, Settings |
| Ctrl+PageDown / Ctrl+PageUp | next / previous workspace |
| Ctrl+Plus (or Ctrl+=) / Ctrl+Minus | zoom the interface in / out in 10 % steps, saved as the UI scale |
| Ctrl+0 | zoom back to 100 % |
| Ctrl+Enter | Write prompt (Write) / Run (Nodes) / send the fix (Fix, in the fix field) / send (Chat) |
| Esc | cancel the running job |
| Ctrl+C | copy the prompt (when no text field is being edited) |
| Ctrl+S | save the library item (Library) |
| Enter / Shift+Enter | send / new line (Chat input) |

## Where your data is stored

Downloaded server builds and models: `%LOCALAPPDATA%\BonsaiH3Writer\runtime\` (models elsewhere when
Settings > Bonsai server > Models folder says so). Model files you chose on your PC stay where they
are.


Everything lives in `%APPDATA%\BonsaiH3Writer`
(`C:\Users\<you>\AppData\Roaming\BonsaiH3Writer`):

| Path | What |
|---|---|
| `config.json` | all settings: Bonsai folder, launch options, generation defaults, UI |
| `library\` | your edited versions of the built-in texts (Reset to built-in removes them) |
| `history\` | one `<id>.json` per written prompt |
| `chats\` | the saved Chat conversations |
| `descriptions\` | Bonsai's picture descriptions, one `<sha256>-<role>-<asked>.json` per picture, role and instruction |
| `video_frames\` | per video: shot stills, decoded frames (`play-<height>\`), the Frames page's explanations (`frame-notes-<size>-<rate>.json`) and cuts (`cuts.json`) |
| `frames_preview\` | the Frames page's copies at another frame rate (safe to delete) |
| `frames_session.json` | the video and place the Frames page was on, reopened at the next start |
| `motion_text\` | the Motion text page's texts, one `<key>.json` per input JSON |
| `watch\` | the Watch page's answers and texts, one `<key>.json` per video (its clips are in `video_frames\<key>\watch\`) |
| `server.log` | Bonsai's console output when the app starts it |

Set the environment variable `BH3_CONFIG_DIR` to use another folder, for example for a portable
install on a USB drive or for tests; the app and `bh3` both use it. To start from scratch, close
the app and delete the folder.

## Troubleshooting

- **"... uses 6.1 GB" when Bonsai should start**: another program (usually ComfyUI's `python.exe`)
  holds the VRAM. Close it and try again, or change the VRAM busy threshold in **Bonsai > Launch
  options**.
- **Bonsai does not start or stays at "Loading model..."**: read the log in the **Bonsai**
  workspace or `%APPDATA%\BonsaiH3Writer\server.log`. Check that `start_bonsai.bat` in your
  Bonsai-demo folder works on its own. A slow disk can need longer than the default 300 s start
  timeout (`start_timeout_secs` in `config.json`).
- **Something else uses port 8080**: the Bonsai launcher always serves on `127.0.0.1:8080` and does
  not start when another program answers there. Stop that program.
- **The prompt has check errors**: **Fix from check**, or a fix of your own, in the Fix workspace; for a badly wrong answer, write it
  again.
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
  $env:BH3_SCREENSHOT = "docs\screenshot.png"; $env:BH3_WORKSPACE = "write"; $env:BH3_SETUP = "0"
  cargo run
  Remove-Item Env:BH3_CONFIG_DIR, Env:BH3_SCREENSHOT, Env:BH3_WORKSPACE, Env:BH3_SETUP
  ```

  `BH3_WORKSPACE` picks the workspace (`write`, `chat`, ...); `BH3_SETUP=0` hides the setup
  dialog and `BH3_SETUP=1` shows it.

Project layout: `src\lib.rs` is the core library `bh3` (server control, client, writer, checker,
library, history), `src\gui\` the desktop app, `src\cli\` the command line tool and its MCP server,
`assets\library\` the built-in texts and `tests\fixtures\` sample prompts for the checker.

## Official H3 prompt guides

The system prompts and the checker follow MiniMax's official guides:

- [Video prompt writing guide - reference mode (r2v)](https://huggingface.co/MiniMaxAI/MiniMax-H3/blob/main/docs/VIDEO_PROMPT_WRITING_GUIDE_ref_en.md)
- [Video prompt writing guide - first frame and text (T2VA, I2VA, FL2VA, L2VA)](https://huggingface.co/MiniMaxAI/MiniMax-H3/blob/main/docs/VIDEO_PROMPT_WRITING_GUIDE_base_en.md)

Short summaries are built in: **Library > Guide - r2v (images)** and **Guide - f2v (first frame)**.

## License

[MIT](LICENSE) - Copyright (c) 2026 Bonsai H3 Writer contributors.

Bonsai, llama.cpp and MiniMax H3 are separate projects with their own licenses; this app only
talks to a Bonsai server that you installed yourself.
