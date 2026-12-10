# Changelog

All notable changes to H3 Writer (called Bonsai H3 Writer before) are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).
The section of a version becomes the notes of its GitHub release (see `docs/RELEASING.md`).

## [Unreleased]

### Added

- **Chat: more frames of a video's shots** - a video chip's frames button sends 6, 9 or 12
  frames of each shot as a grid with each frame's time on it (laid out as the Describe page's
  sheets) instead of the three-frame strip; 3 stays the default and goes back to the strip as
  before. The choice is remembered for the next videos; the grids are made once per video and
  kept beside its stills.
- **Describe page** - the model describes a video the way Claude watches one: frames at a steady
  rate (1 to 8 a second, 2 by default) on contact sheets of 4, 6 or 9 frames with each frame's
  time printed on it, looked at one sheet a request in order with the notes on the sheet before (asked once more
  when thinking uses the whole limit without an answer), then the
  description (Summary, Shots, Timeline, Subjects, Camera, Place) to copy or open in Chat. Videos
  with several shots are split at their cuts (shared with Watch and Convert) before the sheets
  are made, so every sheet shows one shot and each request is told its shot; a shot's sheets are filled up
  with more frames, evenly spaced from its first frame to its last, so every sheet is full and
  the moment right before a cut is always seen. Saved per video,
  frame rate and frames per sheet; the settings are remembered; Stop and Go on. Notes are a
  card per sheet (the sheet beside its notes, times in colour, Copy on each, Copy all notes) and
  the description a card per section, each with its own Copy. Thinking for notes: Off, Low, High
  or xhigh (describe-video --thinking); each card shows the thinking and time it took, and the
  sheet being read shows its thinking live as in Chat. Also `bh3 describe-video`.
- **Frames of a video as pictures** - any frame, at the video's full size, as a PNG. On the
  Convert page: **Save this frame** (the player's frame), **Save last frame**, and **Frames of
  videos** (the first or last frame of several videos at once), saved in the Save as folder. In
  Chat, a video chip's picture button attaches its first, last or any frame (a time like `3.04`
  or a frame number like `f120`). On the command line: `bh3 frame VIDEO... --at
  last|first|TIME|fN [--out DIR]`.
- **Delete several chats at once** - in Chat's conversation list, Ctrl+click picks chats,
  Shift+click a run of them, Ctrl+A all; a bar shows how many with Delete... and Cancel (Esc), and
  Del or a picked row's menu deletes them together. The list's ... menu has Select all and
  Delete all chats... . Each delete asks once.
- **Open in Chat** in History and on the Nodes Prompt node: a new chat with the prompt attached as
  a text file.
- **Name an attachment in a Chat message** - click an attachment's chip (or drag it into the
  message box) to put `@[name]` in the message, at the cursor or where it is dropped; the message
  tells the model what `@[name]` means. Double-click a text file's chip to rename it (its
  mentions follow), so two pasted texts can be `@[prompt]` and `@[format]`. A message with more
  than one attachment also names each picture to the model ("Picture 4 is cat.png").
- **A render's prompt and inputs in Chat** - attach or drop a ComfyUI render in Chat and, once it
  is scanned, its prompt (a text chip that says which video it made, the seed and the input
  files), the pictures it read and its motion video are attached too, each its own chip; a toast
  names inputs no longer in ComfyUI's input folder.

### Changed

- **The model is tanarchy's Qwen4 35B A3B Uncensored GSQ-RCO IQ3_XXS** ([tanarchy/Qwen4-35B-A3B-Uncensored-GSQ-RCO-GGUF](https://huggingface.co/tanarchy/Qwen4-35B-A3B-Uncensored-GSQ-RCO-GGUF)),
  replacing OS-Software's Heretic v2: ISTA-DASLab's IQ3_XXS with only 54 of 911 tensors edited
  (6/100 refusals, KL 0.077), the 2026-12-08 version with the multilingual fix. The catalog id is
  `qwen4-35b-uncensored` (`qwen4-35b-heretic` still works); the n-gram table is the same, and the
  vision projector now comes from ISTA-DASLab's repo. The app names it **Qwen4 35B A3B
  Uncensored** (model switch, status, messages).
- **Thinking levels are named after what they send** - Off, Low, High and **xhigh** (was Off,
  Low, Medium, High) in the Chat Generation panel and Settings; xhigh, the default, is
  `reasoning_effort: "xhigh"`. `--thinking` and `config.json` keep their values (`medium` sends
  high, `high` / `xhigh` send xhigh).
- **Qwen4 35B A3B Uncensored is the model** - the catalog's only entry, `qwen4-35b-heretic`
  (Download the model, `bh3 models download qwen4-35b-heretic`), is OS-Software's
  [Qwen4-35B-A3B Uncensored Heretic v2](https://huggingface.co/OS-Software/Qwen4-35B-A3B-Uncensored-Heretic-v2-GGUF)
  in ISTA-DASLab's GSQ-RCO IQ3_XXS format (15.5 GB), with ISTA-DASLab's 41 GB BF16 n-gram table
  saved as its second part and its 0.9 GB vision projector. It is a mixture-of-experts model (3B
  active): it starts with a tuned launch - every layer's routed experts in RAM (`--n-cpu-moe 41`),
  a 128K context with a Q8_0 KV cache, one slot - and llama.cpp reads the n-gram table from the
  disk as needed. It loads in about 20 s and writes 12-15 tokens/s.
- **Context size applies to Qwen4** - Auto is its 128K; Settings and the Model page offer 8K to
  256K and show the measured VRAM and RAM for the choice (128K: 5.7 + 7.2 GB; 256K: 7.9 +
  10.4 GB, which left 0.3 GB of RAM free on a 16 GB PC and slowed to a third when Windows swapped).
- **Thinking High (xhigh) by default** - for prompt writing, chat, both fix methods and picture
  descriptions, with 32,768 tokens for the reasoning and the answer. Qwen4 wrote the best prompts
  of the tests with it (5-18 minutes each). Off and the other levels are still a click away.
- **Every step inside a job thinks at xhigh too** - Watch's watching of each part, its merges and
  camera lines, motion texts, New action, Copy motion, frame details, the improve comparison, Fix
  plans and the writing of a plan's steps, character details and the pose / framing / head
  questions about a picture. Each step gets 12,000 tokens of room for the thinking on top of its
  own answer limit. Watching a video with many shots now takes a long time.
- **Write page: a Thinking switch (High | Off)** under Length - the prompt-writing setting, also
  used for the page's picture descriptions. The page used to write with thinking off always.
- **Server builds come from mainline llama.cpp** (release `b13056`) instead of PrismML's fork,
  which has no Qwen4 support: CUDA 13.5 (driver with CUDA 13.5 or newer), CUDA 12.4, Vulkan (one
  zip now) or CPU.
- **Split models** - a catalog model can have parts from another repo, a Hugging Face download of
  a `-00001-of-0000N.gguf` file brings its other parts, the later parts are not listed as models
  of their own, and removing a model removes all its parts.
- **Thinking "Medium"** sends `reasoning_effort: high` (Qwen4's template takes xhigh, high, low or
  off).

### Removed

- **The Copy motion and Motion transfer pages** - Watch makes the prompt from a video; the app
  keeps Watch, Nodes, History, Chat, Library, Convert, Model and Settings (Ctrl+1 to Ctrl+8; Describe then came as the ninth).
  `bh3 copy-motion` and the MCP tools stay; a saved video's watching is still read by Watch.
- **The Write, New action, Review, Camera, Fix and LoRAs pages** - the app keeps Watch, Motion
  transfer, Copy motion, Nodes, History, Chat, Library, Convert, Model and Settings. Their work
  stays on the command line and MCP: `bh3 write`, `bh3 new-action`, `bh3 fix`, `bh3 loras`,
  `bh3 describe`. History's and Nodes' Open in Write / Open in Fix became Open in Chat; the saved
  Write page (`write.json`) is no longer read.
- **Bonsai** - Bonsai 2.5 27B Uncensored and the small Bonsai 2 models (9B, 4B, 2B) left the
  catalog, with their sampling defaults; a Bonsai-demo folder still starts as before.

### Changed

- **Bonsai 2.5 27B Uncensored is the recommended model** - the catalog's `27b-ptq1` (Download
  Bonsai, `bh3 models download 27b-ptq1`) is now AtomicChat's
  [Ternary-Bonsai-2.5-27B-Uncensored-PTQ1_0](https://huggingface.co/AtomicChat/Ternary-Bonsai-2.5-27B-Uncensored-GGUF)
  (5.99 GB, the same size and format as Bonsai 2 27B PTQ1_0) and is named "Bonsai 2.5 27B". Its
  repo has no vision projector, so the projector comes from PrismML's Bonsai 2.5 repo (the same
  file as Bonsai 2's); a catalog model can now take its projector from another repo.

### Removed

- **Qwen3.8 27B Q4 and Bonsai 2 27B PQ2_0** - both are gone from the catalog and the model
  switch's notes, with Qwen's tuned launch (27 GPU layers, 8 threads, one slot, larger batches,
  projector on the CPU). A Qwen file chosen by hand still starts, with the general settings. Bonsai 2
  27B PTQ1_0 also left the catalog (Bonsai 2.5 replaces it); its file still works as a model on
  this PC.

### Added

- **Chat: edit a message, regenerate any answer, copy with attachments** - each of your messages
  has an **Edit** button: the message, with its pictures, files and videos, goes into the message
  box (a line above it says so, with Cancel); Send replaces it and everything after it and asks
  again, and the box gets back what you had typed before. Each answer has a **Regenerate** button
  that drops it and everything after it and asks again. **Copy** on a message with attachments
  keeps them: pasting its text in the message box (Ctrl+V or the right-click menu) brings them
  along; a message of attachments only puts them in the box.

- **Right-click menu in Chat's text boxes** - the message box and the custom system message have
  Undo, Redo, Cut, Copy, Paste and Select all on the right button (the keys Ctrl+Z, Ctrl+Y,
  Ctrl+X, Ctrl+C, Ctrl+V and Ctrl+A work as before). A pick works like its key, so a paste from the
  menu also turns a long text into a file and brings a copied message's attachments.

- **Chat templates: write a prompt by hand** - the Chat page's new **Templates** menu (next to
  Attach) sets up a chat for each step, with the words the Write page sends. **1. Describe a
  picture**: a new chat with the describe system prompt and settings, and the person-and-place
  instruction in the message box; attach the picture and send. **2. Write the H3 prompt** (6, 10 or
  15 s): a new chat with the H3 r2v writer prompt and Write's request, with the describe chat's
  last answer already put in as the description, so only `[what happens]` is left to fill in
  (`[the picture's description]` when it does not come from a describe chat). Describing turns
  vision on when it is off.

- **Vision on / off** - the Chat page's **Vision** switch (also the Server settings' "Read
  pictures", `bh3 config set vision false`) restarts the model without its vision projector, so
  its memory goes to the text once the picture is described, and back with it. Off sets
  `BONSAI_NO_VISION=1`: the server starts directly, since the Bonsai-demo launcher always loads the
  projector it finds. Pictures waiting in Chat say that vision is off.

- **Token speed always in the status bar** - next to VRAM and temperature: while the model writes
  (a prompt, a description, a fix, a chat answer, Watch) an estimate from the text so far
  ("~31 tok/s writing"), then the last request's exact speed with its prompt tokens (details on
  hover). Chat answers now count too.

- **Describing shows its text and speed, like writing** - on the Write page a picture being
  described shows what the model does now (starting, processing the prompt, writing),
  for how long and about how many tokens a second, and the text as it comes (each request of
  the describe - the looks, the pose, the close-up - a paragraph). The finished description
  says which model made it and how fast ("Description · Bonsai 2 27B PQ2 · 31.5 tok/s · 28 s",
  or "from the cache"). Describe text no longer runs into the Prompt card during a run.

- **A click starts the model only for a job that needs it** - when the model is off and does not
  start by itself, a button that runs a job (Write prompt, Describe now, Fix, Watch, Nodes, LoRAs)
  starts it for that job; a picture whose description is in the cache no longer starts it.
  Uncensored remakes of catalog models are named like them in the Model menu ("Bonsai 2 27B PQ2").

- **Edit a picture's description** - on the Write page, open a picture's description and correct
  what the model got wrong: the prompt is written from your text (it counts as yours, not the
  model's), and it is saved to the describe cache, so the same picture in the same role brings it
  back. **Describe again** asks the model anew and replaces the edit.

- **A close-up of the face** - after the description and the pose, a person's picture gets a
  closer look: the model gives the box of the face, the face with a little room around it (hair,
  headband, ears, chin) is cut from the picture at its own resolution and enlarged, the model is
  asked about it on its own in fixed lines (hair, bangs, eyes, lips, what is on the head,
  earrings, skin; "unclear" when it cannot tell), and the description is written again with those
  facts. In a blind review of the four test pictures (the same run before and after) the head
  details went from 18 to 23 of 28 right and the points from 58 to 64 of 100, with fewer wrong
  and fewer invented details: wispy bangs instead of "straight", grey eyes instead of "dark", the
  pink headband that was missing. A first version cut down to the shoulders for the necklace: it
  took in arms and chest and guessed pendant shapes ("key", "teardrop"), so the necklace is left
  to the whole picture. Asked in the same conversation, Bonsai only copied its own words, so the
  close-up is a fresh question. About 15 s more per person picture with Bonsai.

- **The pose is asked on its own** - in one long description every model guessed the pose: in
  blind reviews (Bonsai, Qwen 27B and three smaller vision models, 2026-11-17) a woman standing
  bent forward with her hands on her knees became "kneeling" or "crouching", one sitting on a pool
  deck "kneeling", a hand at the back of the thigh "on her hip". A person's or a frame's picture
  is now described without the pose, then asked a short question in fixed lines (body position,
  which way the chest and hips face, head, each hand, legs, expression), with the positions told
  apart by where the weight rests; the answer becomes the closing "Pose: ..." sentence. On the
  four test pictures Bonsai now gets all four positions right (two before), and the question
  costs about 4 s because llama-server reuses the picture. A `pose` picture is that question
  alone; a frame with no one in it gets no pose. Nails hidden behind the head are "nails not
  visible" instead of a guessed colour. Descriptions are made again once (new cache tag).

- **Smaller build folder** - `target\` had grown to 32 GB because cargo keeps every older copy
  of a build (each cargo-watch rebuild, each test build); the current build was under 6 GB.
  `scripts\clean-target.ps1` deletes build files not written in the last 3 days (`-Days N`,
  `-WhatIf` to see what it would delete); cargo rebuilds what it still needs. Debug builds now
  keep only line numbers for panics and backtraces (`debug = "line-tables-only"`), not the full
  debugger info, so each copy is smaller and links faster.

- **Pictures are described at full detail** - a picture is described once and cached, so it is
  now sent at its own resolution instead of shrunk to 1024 px: enlarged to at least 1 megapixel
  (about 1,024 image tokens; Qwen-VL misreads colours below that) and shrunk to at most 3.5
  megapixels (about 3,400 tokens: a 3,450-token picture took Bonsai 2 min on the 8 GB laptop).
  On the test picture (1024x1536) both models stopped inventing nail art and a choker and saw
  the multi-strand necklace, the headband, the ribbon, the thong and the wrist scrunchies;
  Bonsai takes about 40 s instead of 15 s, Qwen about 3 min. Descriptions made from the 1024 px
  copy are made again once (new cache tag); video frames and pictures sent with a prompt keep
  their size. Qwen's tuned launch now allows these pictures (`--image-max-tokens 3481`) and
  drops `--image-min-tokens`, which also applied to every Watch video frame.

- **Describe a picture when you choose** - each picture on the Write page has **Describe now**
  (before it has a description) and **Describe again** (after). Nothing is described just
  because a picture was added or its role changed, so a wrong picture starts no job; Write
  prompt still describes what is missing first. Descriptions are cached by the picture file's
  content and role: the same picture is never described twice (also across sessions and when
  only what happens changes), a changed file is described anew, and Describe again asks the
  model past the cache and saves its answer (also how to get a new model's description after
  switching models). Removing a picture or changing its role cancels its describe.

- **Write it in your own words** - the Write page no longer counts sentences, `;` and "then"
  to decide the cuts (it split "walks then stops" into two shots, and made you phrase the text
  its way). What happens is sent as you wrote it and Bonsai decides the shots: the shots, cuts
  and camera moves you name, one take if you ask for one, otherwise at most about one cut per
  3 s. The result shows what it chose ("3 shots, cuts at 00:03.500 and 00:07.000"). The word
  budget lists words per shot for each shot count (a total alone ran to 680 words; with the
  list, 482). Request forms and `--spec-file` take this as `cuts_auto: true`.

- **Switch the model in one click** - a **Model: ...** menu in the top bar, next to the Bonsai
  switch, and a **Switch model** row at the top of Bonsai > Models offer **Bonsai** (the
  Bonsai-demo folder) and every model used before (e.g. **Qwen3.8 27B Q4**), each with a note on
  speed and memory. Picking one while Bonsai runs restarts it with that model at once ("Switching
  to Qwen3.8 27B Q4 - it loads in about 35 s"); while it is off, the next start uses it. While a
  job runs the switch is off ("Finish or cancel the running job first"). Models are now
  remembered in the config (`runtime.remembered`): every model chosen in the app or with `bh3
  models use` / `download --use` / `import`, and the one in use when an older config loads, so
  going back to Qwen after Bonsai no longer means browsing for the file. A model whose file is
  gone is not offered; deleting one in the app forgets it. `bh3 models switch` lists the choices
  (`--json` too); `bh3 models switch qwen` (a name, a catalog id or a unique start of one) or
  `bh3 models switch bonsai` switches and restarts a running Bonsai (`--wait` waits for the load).
- **A fix is one plan, with questions** - Bonsai no longer offers three options to pick from: it
  plans the fix in steps, in the order it will do them, each with its changes. When parts of the
  fix go against each other or the prompt, or something is unclear, it asks (saying which way it
  planned meanwhile); your answer goes back with **Answer and plan on** and it goes on with the
  plan, asking again only when something still conflicts. **Fix with this plan** writes the
  steps in one at a time, each step's ticked changes as a new version that the next step is made
  from (one change at a time comes out better than all at once); a step that fails, is cancelled
  or is cut off stops the rest. The setting is now **Plan first**.
- **A render shows what it was made with** - opening a ComfyUI render on the Fix page shows the
  pictures and the motion video from its metadata (every Load Image picture, in the workflow's
  order, as thumbnails, also offered in Show Bonsai), or that it was made from the prompt alone.
- **Fix from a render** - the Fix page opens a ComfyUI render of a prompt (a welcome card, the
  From a render card, or drop it): its prompt becomes v1, and the video it copies is its motion
  video when Watch watched it, else the video Watch made the prompt from, found by the prompt (a
  prompt made without the video), or one chosen. Show the render: Side by side (both play
  together), What Bonsai saw (each piece's notes of both) and To fix. Its prompt is checked as
  soon as it is read, without Bonsai: a stretch of a shot no beat tells (shot 1's beats stopping
  at 2.79 s of 5.58 s), a start or end pose that faces the other way or puts a hand elsewhere
  than the beat at that moment, and clothes, a hair colour or furniture in the shots that
  subject_definitions do not have (the video person's pink top and skirt, the video's
  windowsill). Let Bonsai watch the render: each piece's people from the clip and camera from
  frames, as Watch watches, then the notes and looks compared piece by piece - the differences
  in movement, pose, timing, framing and camera, the video person's clothes, hair or place
  showing in the render, and what the prompt says two ways, each with its times and the prompt's
  words that let it happen. To fix lists them in three groups (in its prompt, the render's
  movement, the video's look in the render) to tick; Use as the fix puts them into Your fix,
  planned and versioned like any fix. Kept per render (`improve\<key>.json`).
- **The shots of a Watch prompt are what Bonsai saw** - Bonsai writes the prompt as before, and
  each `[Shot N]` in it is then made from what Bonsai wrote watching that shot: its camera, the pose
  at the start, every beat with its times and the pose at the end, in those words (`Subject 1`
  becomes `<Subject 1>`; the video person's hair and clothes, the video's ground when the place is
  another, and "with no zoom, pan ..." lists are left out; "The shot takes place in" the place's
  label). Rewriting the notes once more, Bonsai had swapped arms, sides and front and back and
  dropped the end pose. Also fixed: the Prompt step never passed the watching steps' own beats,
  poses and camera to the request, only the joined text.
- **Watch writes what the video does, not made-up moves** - on a kneeling shot that barely moves,
  Watch wrote a knee lift, a foot off the floor and a forward tilt, and had her facing the
  picture's right with her chest toward its left; on a crawl the camera panned along with, it
  wrote hip pumping in place and a fixed camera. Renders followed the misread prompt. The people
  step now gets four sharp still frames of the piece with the clip, every movement agreeing with
  them; it may say someone holds still, and is told that a body faces where its chest and face
  point. The app measures how the picture slides and zooms across each piece (the frames lined
  up with each other) and tells the camera step, and tells the people step when the room slides
  past someone who stays in place: they are travelling, the camera following. Tested on that
  video: the kneel became "holds still, kneeling upright", facing the picture's left; the crawl
  became pushes toward the picture's left with the right arm and knee, and the camera a pan to
  the left following her (in one of two runs; the other called it a push-in). **Watch all
  again** (under the Watch button once every ticked shot is watched; a second click confirms)
  watches the ticked shots anew - before, only one shot at a time could be watched again.
- **Watch sees the camera's angle and arcs, and Bonsai writes the shot in a fixed order** - the
  camera step called a camera arcing around the woman a "pan" and never said it was above her
  looking down, so renders came out level and still; it now tells an arc (the person stays in the
  middle while the background swings) from a pan or a truck, gives the camera's height and angle
  from the horizon, and says "from head to feet" only when the feet are in the picture. The people
  step names a limb by the person's own right or left but every direction by the picture ("from
  facing the picture's right side to facing the camera"), after "turns her torso left" for a turn
  toward the camera. The prompt request gives the start and end pose as two notes and asks for each
  shot as: framing, angle and camera move once (an arc is not a pan), the start pose, one sentence
  per beat, "The shot ends with" the end pose, and the `<Video 1>` sentence - no looks, light or
  fabric in a shot - and `non_diegetic_music: N/A`.
- **A short shot is its own length** - a Watch prompt for a shot under 3.04 s asks for the H3
  length that fits it (0.9, 1.6 or 2.3 s: 22, 39 or 56 frames) instead of 3 s: a 3 s render of a
  1.67 s motion video stretched the movement and made up the rest. Watch's camera step now also
  writes which way the body and face are turned in the first and last frame (a render started
  facing the camera where the video's woman stood side-on).
- **Motion from a video is copied, not loosely followed** - a Watch prompt with someone else's
  face moved like the video only loosely: the joined text had cut each beat to a few words, put
  the camera move in front of every beat and dropped the start and end poses, and `<Video 1>` was
  a `weak_reference` ("only broad similarity"). The prompt now gets the people step's beats
  whole, the camera step's poses at the start and end and its camera once, and asks for every
  beat with which arm or leg moves, which way and how far, the Pose winning where a beat
  disagrees. As the guide writes it, `<Subject 1>` is the person "whose look comes from
  `<Picture 1>` and whose body movement comes from `<Video 1>`", the summary says they move
  exactly as the person in `<Video 1>`, beat for beat, and `<Video 1>` is `attribute_transfer`
  (the movement goes to another subject). The Motion page uses the same lines. A text edited by
  hand is used as it is.
- **Convert page: a player and the shots** - the video plays on the page (click the picture or
  Space; a frame back / on, 1x / 1/2x / 1/4x, Loop plays the part over and over), with a timeline
  whose two blue handles set the part (the player shows the frame at a handle), the cuts and Start
  here / End here (I / O). Find shots shows each shot as a picture that plays; ticking shots sets
  the part from the first ticked to the last, Only this takes one. The cuts are kept per video, as
  on the Frames and Watch pages; with Crop, the edges cut off are shaded in the player.
- **Watch page prompt as the official reference-mode guide** - about 350-500 words of
  detailed_description shared by the shots (it was 3,000 and more: the shots now go in as their
  camera and short timed beats, not the long movement text), and `<Video 1>` cited in
  subject_definitions (its own line), the summary, retention_analysis and each shot. With the
  face and hair from a picture, the video's subject is someone else who never appears (a motion
  reference); the without-video prompt drops `<Video 1>` from subject_definitions too. The
  check warns when detailed_description is twice as long as it should be.
- **Watch page: the swap as a table** - step 4 is a picture and a small table: for Face & hair,
  Body, Clothes and Place, the video or your picture (the place also from another picture), and
  the new video in a sentence. Bonsai describes only what is used, each part on its own (the
  picture's parts taken; the video's parts kept, from a still of the shot; the place), shown under
  What Bonsai sees, editable, with Ask again; Bonsai looks only when asked: **Let Bonsai look now**,
  or Make the prompt, which then writes when they are in.
- **Watch page: play the shots** - a shot's picture plays it (click; over and over at the video's
  speed, click again to stop) on the Shots tab and beside each text on What Bonsai saw, so what
  Bonsai wrote can be checked against the shot. Once watched, the page opens What Bonsai saw (the
  prompt when there is one), which says what the texts are and that the prompt is made from them.
- **Watch page, step by step** - the page is five numbered steps for a beginner: 1 Video,
  2 Shots, 3 Watch, 4 Change (optional), 5 Prompt. The step at hand is open with one line saying
  what to do, a finished one folds to a check mark and what was chosen (Change opens it again), a
  later one waits greyed; the middle follows (Shots, What Bonsai saw, Prompt). The shots are
  pictures to tick on the Shots tab, with whether each is watched. Watch puts a shot watched in
  parts together right after (no Combine to press); one text of the whole video is a button on
  What Bonsai saw, not needed for the prompt. Plain words: parts, Watch again, How Bonsai saw it;
  the cut score, how Bonsai watches and Compare are under More options.
- **Watch page: the video's prompt** (the Watch page is now the start page, first in the
  sidebar) - under the watching, **Change** (optional): swap the person for the one in a picture,
  taking only what is ticked (face & hair, body, outfit), and the place from the video, the same
  picture or another picture (each picture described by Bonsai once, editable); **Prompt**: with
  the video as reference or without it, **Make the prompt**. The ticked shots' Watch texts go into
  the request in full - every movement and camera move at its time, about 90-220 words per shot -
  as a video to recreate (`bh3::video_prompt`); the Prompt tab shows it with Copy, the score, the
  check and what ComfyUI needs (where to cut the video when the shots start later in it). A part
  shorter than H3's 3 s holds its last moment. The Watch page keeps every shot's text with its
  times (`watch::Saved::shots`) and the prompt's setup per video.
- **Watch page** - Bonsai watches a video shot by shot and writes its motion, with no frame notes.
  The shots come from the Frames page's cuts (Find cuts, tick the shots); a shot longer than the
  piece length (3 s) is split. Per piece three requests: its clip through Bonsai's video input
  (`input_video`) for what the people do, its frames with their times (16 by default) for the
  camera and each person's pose in the first and last frame, and a merge into Look / Motion /
  Camera / Environment / Beats (short beat lines) with the times moved to the video's; where the
  clip's text ends a body part somewhere the frames do not show it, the merge follows the frames,
  and the Look is the frames' (sharper on hair and clothing). The clip's request runs at
  temperature 0.1. llama-server takes a clip's frames at a fixed rate, so the clip plays slower
  (**Clip speed** ½ by default, normal or ⅓; the same frames, each held longer) for Bonsai to see
  more of them, and the answer's times are scaled back (`watch::body_text`).
  Pieces are joined per shot and combined into one complete text (editable, Copy / Save
  .txt); Redo a step; every answer saved per video. **Compare with Motion text** puts it beside
  the Motion text of the same video (`bh3::watch`, `motion_text::find_for_video`).
- **ffmpeg for Bonsai's video input** - `bh3 runtime ffmpeg` (and Download ffmpeg on the Watch
  page) installs gyan.dev's ffmpeg + ffprobe (sha256 checked) in `<runtime>\ffmpeg\bin`; the app
  puts that folder first on Bonsai's PATH whenever it starts it, which llama-server needs to decode
  a clip. `runtime show` lists it; `find_ffmpeg` looks there too.
- Pictures sent to Bonsai can carry a caption (a text part right before the picture) and a video
  file goes as `input_video` (`ImageAttachment::with_caption`, `video_from_file`).
- **Motion text: Combine** - the parts joined into one complete motion text of the whole video:
  each shot's parts merged smoothly, then the shots combined (in groups when the video is too long
  for one request) into Look, Motion (each person and the camera moment by moment, cuts as
  transitions), Camera, Environment and Beats. Runs by itself after the last part is written, or
  with Combine; the Complete motion card is editable with Copy and Save .txt and says when it is out
  of date (`motion_text::shot_messages`, `video_messages`, `groups`; saved with what it was made
  from).
- **Frames: work is never lost, and saved JSON loads back** - the page saves its session (the
  video's location, frame size, rate, range, Loop, the player's position, the card page) as it
  changes and reopens it at the next start; Copy and save shows that the explanations save
  themselves, with Show in folder. **Open .json...** loads a saved JSON: its video opens at its rate
  (Find the video... when it moved), the frames are checked against it (frame count, rate, size and
  each frame's picture fingerprint, `code` in the JSON: "All 15 frames match", or "frame 100-102 do
  not match"), then Load / Replace / Merge (asked when explanations are saved already), "anyway"
  when something does not match, or Cancel. The JSON now has the video's facts and a code per frame
  (`frames::frame_code`, `parse_export`, `check_export`); older JSON still loads.
- **Frames: three tracks per frame** - Character (each person's look, pose and what moved, with
  what it did to the clothing, body and hair), Camera (the framing every frame: shot size, which
  part of the person is in the picture, how much of the height they fill, where; and how the camera
  moved relative to the people) and Environment (place, background, light and what changed) in
  place of Details / Changed. Each request also shows a frame about 1 s earlier in the same shot
  for the camera only: a slow zoom out that frame-to-frame comparison called a body movement is
  now written as the camera pulling back (shot 2 of the test clip: 95 % to 80 % of the height).
  Older notes still open; the JSON has `character`, `camera`, `environment`. Motion text reads
  the tracks, writes the Camera paragraph from every frame's framing and adds an Environment
  paragraph.
- **Motion text workspace**: the `.json` the Frames page saves (chosen, dropped or pasted) turned
  by Bonsai into a smooth, detailed text of the video - per shot Look, Character (everything the
  person does, the tiny frame changes joined into continuous movements, with times), Camera and
  timed Beats - a long shot written in parts that go on from each other, one editable card per part
  with Write again, Copy all and Save .txt (shots in order, a cut marked between them), saved per
  input (`bh3::motion_text`).
- **Frames workspace**: every frame of a video explained by Bonsai - Details (pose, each body part,
  clothing, camera, background, light) and what Changed since the frame before - at the video's
  own rate or a lower one (24 / 16 / 12 / 8 / 6 / other: the frame nearest each step), with a
  player that shows the original beside the video at that rate (speed 1x, 1/2x, 1/4x), a
  filmstrip with a thumbnail of every frame (explained ones marked; a click shows it) and a real
  copy at that rate for the system player. Bonsai sees a run of frames (6 by default) and the one
  before them, with what the pixels say changed between them; full details on every frame or every
  Nth, Pause when hot (optional), progress and time left, explanations saved after every request
  (per video, size and rate) to continue later, editable cards with Explain again, Copy and Save
  as .txt or .json (`bh3::frames`). A range between two handles on the timeline (Start / End at
  the player's frame with I / O) limits what is explained, copied and saved, and Loop (L) plays
  only the range; the cuts are found by ffmpeg (with a sensitivity) or set by hand (C), the shots
  are ticked or left out and saved per video, a loop button plays one shot, and a request never
  compares across a cut (the first frame of a shot gets "New shot (cut)").
- **Sidebar**: the entries get lower in a window too short for all of them (only the icon under
  46 px), so the last ones no longer run into Settings.
- **Convert workspace**: a ComfyUI input copy of an original video, as the motion references were
  made by hand before - 24 fps, 512x768 or 768x512 (or your own size; crop to fill, black bars or
  stretch), the whole video or one shot picked from ffmpeg's cuts with its still, with the sound,
  x264 CRF 14 - saved into ComfyUI's input folder (found from its model folders) under the same
  `motionref - ... (24fps 512x768).mp4` name, with progress and Cancel (`bh3::video_prep`).
- **LoRAs workspace**: the saved LoRAs with their trigger phrases and descriptions, edited there
  (the same `loras.json` the LoRAs cards of Motion and Write use), phrases read from a pasted
  description at once or by Bonsai with High thinking (Ask Bonsai, or a question to copy into Chat
  and its answer pasted back; the LoRAs card's Ask Bonsai thinks High too), and
  rules to copy into Bonsai's chat with a prompt of any format: a phrase only where the prompt
  shows what it is for, one LoRA's phrases never together, nothing added for a phrase, word for
  word, replace and do not append, everything else and the format kept.
- **Thinking and temperature per picture describe** (Write and Motion). A sliders button on each
  picture card, and on the reference video card for its shots, sets Bonsai's Thinking (Off, Low,
  Medium, High), Temperature and Max tokens (auto by default) when it describes the picture, with Reset and "Describe again with
  these" (a video redoes only Bonsai's own shot texts). Off / 0.2 stays the default; thinking gets
  3,000-8,000 more tokens and says so when it used them all. Saved with the picture; each setting
  has its own cached description (`describe::Look`). `bh3 describe` takes `--thinking`,
  `--temperature` and `--max-tokens`.
- **Chat takes videos and text files, like Bonsai's web UI.** Attach (or drop) a text file and it
  shows as a chip with its lines and words while Bonsai gets its text; a paste of 2,500 characters
  or more (a whole prompt) becomes a "Pasted text" chip instead of filling the message box. A video
  is scanned by ffmpeg and sent as one picture per shot (three frames each) with its length and shot
  times. The system prompt can be loaded from a text file. Sent files fold open to their text.
- **Fix shows options before it changes the prompt.** A fix (typed, from the library, Fix from check
  or Write's Fix card) is thought through first (thinking on, shown live): the fix spelled right,
  what the scene does now and what you most likely mean; then three options from Bonsai, worked
  through the whole movement, and ideas that would make the clip better (tick to add). Each option: a short name, what you will see and how
  it differs, and the option's own changes (the words now and the new words written out in full, to
  edit). Fix with this writes in only that option's changes and keeps every other word; options of
  earlier rounds stay to pick, "Not quite?" and In my words ask for new ones, Fix as I wrote it
  skips them, and Show options first (Your fix) turns them off (`bh3::fix_plan`). Before, "make her
  hands move with the shake" kept "her arms swinging loosely at her sides", added "fingers splaying
  and curling" beside it and a finger sound to the soundscape.
- **Nodes work more like ComfyUI**:
  - **Pan:** middle-mouse drag pans anywhere, also over nodes.
  - **Search:** double-click the empty canvas to search for a node.
  - **Undo:** Ctrl+Z / Ctrl+Y undo and redo graph changes.
  - **Copy and paste:** Ctrl+C / Ctrl+V copy and paste nodes with their wires.
  - **Select all:** Ctrl+A selects every node.
  - **Bypass and mute:** Ctrl+B bypasses a node (left out; its inputs go on where the pins fit), Ctrl+M mutes it (left out with its wires).
  - **Titles and colours:** right-click a node, or its Properties, for its own title and colour.
  - **Groups:** Ctrl+G groups the selected nodes. Drag the bar to move the group with its nodes, drag the corner to resize it, double-click to rename it, right-click for colour, fit and remove.
  - **Minimap:** the Map in the canvas corner shows the whole graph and the part on screen; click or drag in it to go there.
  - **Workflow menu:** New, templates (photo to prompt, photo + motion video, two people, photo as the first frame), Open and Save as.
  - **Fewer describes:** a person taken whole from one picture is one describe, not one per aspect.
- **Motion page, redone after an expert review and a first-time-user review.** One button that does
  what is missing (Start Bonsai and write / Describe and write / Write the prompts), the steps above
  it, inputs and outputs in two columns, the prompt with the video, without it and one clip per shot
  as tabs with Copy and score, Save to a set folder in one click, ComfyUI values to copy, the check
  folded at the bottom, shoe quick picks, a warning when ComfyUI holds the graphics memory.
- **LoRAs from ComfyUI.** The LoRAs card lists the LoRA files in ComfyUI's folders with a tick each;
  saved triggers are matched to files, a file's own trigger words (training tags, Civitai sidecars)
  are offered, and a LoRA without any asks for its description. Edit reads trigger phrases out of a
  pasted Civitai page at once or with Bonsai, and splits a pasted template sentence into phrases.
  `bh3 loras found`, `bh3 loras triggers`, setting `lora_dirs`.
- **Motion plans too**, shot by shot: what Bonsai understood of the clip, what will not fit, and
  per shot the video's still, the camera (drawn) and what she does, all editable; then it writes from
  the edited shots.
- **Write plans before it writes.** Bonsai says what it understood from the short action, offers
  three worked-out actions, three cameras (each drawn as what it frames) and a length and cuts with
  their reasons (the best marked Recommended) and may ask a question; the user picks, edits or says what to change and plans again,
  then Write with this plan fills the form and writes. Write now skips it (`bh3::plan`).
- **Write laid out like Motion**: steps and one button on top with the mode, Templates and Writing
  settings, the form (what happens first) or your own wording on the left, the prompt with its check
  and checklist on the right. The Bonsai card and Tips are gone (the top bar's switch and the button
  start Bonsai).
- Motion's **Shots** view: each `[Shot N]` of the prompt beside the video's still of that shot and
  the camera it asks for; Edit jumps to its line.
- **Only the triggers that fit.** A LoRA's phrases are not all forced in: each shot gets the phrase
  that fits its movement, a prompt without shots the phrase that fits the action (plus keywords).
- **Camera workspace.** Each shot's camera of a prompt in 3D: a figure facing the front, every
  shot's camera placed from its words (distance from the shot size, angle from the facing, low /
  eye-level / high), pull-backs, push-ins, arcs, pans and tracks moving along the timeline, the
  inset showing what the camera frames. Drag to orbit, scroll to zoom.
- **Review workspace.** Open a render: the prompt and the motion video come from ComfyUI's
  metadata in the video (the motion video from the `input` folder next to `output`). A player
  with the reference video in step beside it, a timeline with the prompt's shots and notes, Space
  / Left / Right. **Check shots with Bonsai** reads every shot's framing in the render and says
  what differs from the camera its `[Shot N]` asks for (`bh3::camera`: shot size, facing, height,
  move). Notes at a frame are kept per render and go to Fix with the findings as one fix.
- **Prompt forms on the Motion page.** The written motion prompt also comes **without the video**
  (for a picture-only r2v render: the same shots and cut times, the video's sentences and
  retention line gone) and as **one single-take clip per cut** of equal length (3-8 s, default 5:
  the move once at natural speed, then a still hold - render them one by one and join them). Copy
  or Show each with its check; **Save prompt set...** writes all of them with a README into a new
  folder. `bh3 forms` does the same (`--out DIR` for the set).
- **Fuller subject lines, like the ones written from the photo.** Bonsai describes a person in a
  fixed order: the age as a number, the hair and **how it is worn** (loose, ponytail, bun) and the
  bangs, skin, eyes and lips, the figure, each garment (a dress, or a top and a skirt) with its
  knit, fit, sleeves, neckline, buttons and length, **the shoes or "feet not visible"**, the shapes
  of the jewellery and the nail colours (70-120 words; 150 with the place). The subject_definitions
  request gets the same form and one example line, and her line ends with her clothes by name, as
  in the prompts written from the photo: "Preserve her exact identity, face, hairstyle, body
  proportions, white ribbed knit top and white fitted pencil skirt." The outfit reader keeps a
  garment with words after it ("pencil skirt to mid-calf") and drops "separate"; her hair keeps
  "long, straight, black" and the whole "worn loose down the back over the shoulders"; the summary
  says "on" a path; the soundscape has no creaking trees.
  On the Motion page, a picture without her feet asks for her shoes in Notes (a render without
  shoes in the prompt took the video woman's bare feet). Describe her picture again (↻) to use it.
- **Motion prompts hold her place, hair and clothes in every shot.** A render copied the video's
  lake, grass and the other woman's pigtails in a shot that looked like the video, and lost her
  skirt: the prompt named no place (her picture was "Person"), her hair only in `<Subject 1>`, and
  only her top as her clothes. Now every shot after the first says "She is on the grey asphalt path
  from <Picture 1>, dressed in her ... top and ... skirt, with her long straight black hair falling
  past her shoulders." (shot 1 has the clothes and hair in her introduction); the Motion page's
  Write waits until her picture gives the place (**Use Person + place**); the outfit reader keeps
  "paired with a ... skirt"; a LoRA phrase after her expression moves back to the movement.
- **"In ComfyUI:" on the Motion page** - the duration, motion video and pictures the prompt is
  written for: an 11.5 s render with a 6-shot video from a 9 s, 5-shot prompt had a last shot with
  no words, and H3 copied the video there.
- **Fix can show Bonsai the pictures and the video.** A **Show Bonsai** card in the Fix
  workspace lists the request's pictures and its reference video (and **+ Picture...** /
  **+ Video...** for others). What is ticked goes with every fix: pictures as they are, the video
  as one still per shot, each labelled for Bonsai, on the fix's own message (a two-step fix shows
  them to the step that finds what to change). **Match the video** and **Match her picture** are
  ready fixes that check the shots against the stills and her definition against her picture; the
  card says what the pictures cost and warns when a fix may not fit Bonsai's context.
- **The reference video is the Motion page's only.** Write has no video card any more and never
  sends or checks against the video (an earlier video was sent with a Write request too); a
  prompt written with a video opens on Motion from History, Nodes and Fix. Same person and Camera
  only stay in a Video node (Nodes) and `bh3 write --video-role`.
- **Her picture brings the place.** On the Motion page a new picture is "Person + place" (the
  video's place is never used, and a Person description leaves the background out, so the clip
  had no place); a picture still set to Person shows "No place yet" with a **Use Person + place**
  button that has Bonsai describe it again with the place.
- **Motion page, new layout.** Two columns: the setup (Write on top, step chips that tick off her
  picture, the video, the shot texts and LoRAs, then her picture, the video and LoRAs) and the
  prompt at full height. Each shot shows its still beside a five-line text box. No left panel,
  no first-frame pin, "Send to Bonsai" or video role switch, and the right side has only Bonsai,
  Check and Fix.
- **One subject for her picture.** A person-and-place picture gives one subject, `<Subject 1>`,
  ending "She wears this exact outfit, fully dressed, in every shot."; the place is told in the
  summary and the shots from the picture (before, the place was `<Subject 2>`).
- **Motion always writes section by section.** Its page no longer has the switch (an unticked
  box had sent a motion prompt to the one-request writer: padded shots, music, no clothes in the
  shots); Write still follows Settings > Prompt writing > Video prompts. Shot 1 names her clothes
  in her introduction ("<Subject 1>, the woman from <Picture 1>, dressed in her ..."), a doubled
  "from <Picture 1>" and a missing closing full stop are fixed, and the soundscape has no
  footsteps when she stands in place.
- **Her clothes in every shot.** A motion prompt written section by section names her main
  garments (taken from `<Subject 1>`) in the summary, her retention line and one short sentence
  per shot ("She is dressed in her white ribbed top and white midi skirt."): with the outfit only
  in `<Subject 1>`, a render with a bikini reference video and jiggle LoRAs lost her clothes. Each
  shot also keeps exactly its own LoRA phrase (one shot had three, nine in six shots): extra
  `causing ...` phrases go, a wrong one becomes the planned one, and a LoRA hint that quotes the
  other phrases is not sent.
- **Motion workspace.** A page for a motion prompt from her picture and another person's video:
  the steps, the guide and its settings on the left; her picture, the reference video card, LoRAs
  and notes; Write; the prompt and its check. No Text tab or templates. It shares Write's form
  but sends only the pictures, video, LoRAs, length, style and notes.
- **Motion prompts section by section.** A request with a motion reference video is written in
  parts: Bonsai writes subject_definitions from the picture text alone, then each `[Shot N]` alone
  with its notes, cut and LoRA phrase, then the soundscape; the app writes the summary, the
  retention lines, the style sentence, `non_diegetic_music` and the cut times, puts the labels'
  angle brackets back and names the person at the first shot. A shot whose LoRA phrase is missing
  or in a broken sentence is asked again, then repaired. On the test clip: her figure kept (one
  request dropped it in 3 of 4 prompts), no outfit repeated in the shots, 517 words, ~40 s.
  Settings > Prompt writing > Video prompts (on by default), `bh3 write --one-call`, config
  `video_sections`, MCP `write_prompt` `one_call`.
- **Video shots get their framing right.** Bonsai called every shot of a reference video "medium
  shot, eye level" and guessed the camera. Now each shot's framing is asked as fixed choices on big
  frames (shot size, facing, camera height on the middle frame; a size change from the start to the
  end frame is a pull-back or push-in) and put in front of the movement: *"Medium shot from the
  thighs up, facing the camera, eye level; the camera pulls back to a wide full-body shot. The
  woman ..."*. On the 6-shot test clip 5 framings and the pull-back were right (before: 1). A shot
  takes ~35 s instead of ~10 s.
- **One LoRA phrase per shot.** With a reference video and LoRAs, the request gives each shot one
  trigger phrase in turn, so every phrase is used and none piles up (before, Bonsai left a LoRA out
  and wrote one phrase four times into a shot). `bh3 write --spec-file ... --lora` now adds it for a
  form with a video too.
- **The outfit and the place.** Person and Person + place pictures are described garment by
  garment (neckline, buttons, length, shoes, jewellery), and a Person + place picture asks for the
  place as its own `<Subject 2>`. A video's shots ask for no repeat of her looks, and the video
  rules keep each shot to its framing, movement and LoRA phrase. The test prompt: score 100, 530
  words (before: 98, 600-950 words).
- **Guides read as pages.** The Library shows the guides formatted - headings, lists, bold,
  tables and code boxes - with a **Read | Edit** switch (Edit: the text as before).
- **Video rules only with a video.** Bonsai's rules for a reference video moved out of the r2v
  system prompt into their own Library item, **System prompt - r2v video rules**; they are added at
  the end of the system prompt only when the request has a video, so other r2v requests save about
  265 words. `bh3 system-prompt r2v --video` shows the combined text; the r2v guide's video section
  moved to **Guide - motion from a video**.
- **Guide - motion from a video** in the Library (the book button on the Reference video card,
  `bh3 guide video`, MCP `get_guide` `video`): building a motion prompt from a reference video step
  by step - the roles, which file goes where (the original to the app, a 24 fps copy to ComfyUI),
  what to check in Bonsai's shot texts, LoRAs, fixes, the checks and ComfyUI - with the test results.
- **Add or remove a LoRA with a fix.** The Fix workspace has a **LoRAs** card (the version's
  LoRAs with Remove, your saved LoRAs to Add); `bh3 fix --lora NAME` / `--remove-lora NAME` and
  MCP `fix_prompt` `loras` / `remove_loras` do the same, also without a fix text. A removal asks
  Bonsai to rewrite only the sentence with the LoRA's exact phrase and lists the triggers that
  stay, and the new version is no longer checked for it (before, the check kept asking for the
  removed trigger and Fix from check put it back).
- **A reference video for motion prompts (`<Video 1>`, r2v).** Write's Builder has a
  **Reference video** card and Nodes a **Video** node: ffmpeg finds the video's shots (scene
  changes; all 5 cuts of the test clip at the frame, in under half a second), each shot becomes a
  still of three frames that Bonsai describes once (cached like pictures), and the request lists
  the shots with their cut times - one `[Shot N]` per shot, at the video's cut. Three roles:
  **Motion from another person** (the pictures give the person, the video the shots, camera,
  movement and body physics; the person in it never appears), **Same person (recreate)** and
  **Camera and cuts only**. The clip length follows the video. The system prompt and the r2v
  guide have the official `<Video N>` forms (`[reference generation]`, `<Video 1> (cut and pacing
  structure): weak_reference - ...`); the check accepts them and adds `video-*` codes: shots
  against the video's cuts (0.25 s), `<Video 1>` cited, and the person rules of each role.
  `bh3 video`, `bh3 write --video`, `--video-role` / `--video-cuts` check facts, MCP `scan_video`
  and `write_prompt`'s `video`; setting `ffmpeg_path` (else `BH3_FFMPEG` or the PATH).
  Tested on a 6-shot motion clip: the request spells out the summary's "someone else ... keeps
  their own body size and proportions" sentence and the `<Video 1>` retention line, leaves the
  video's ground and water out, and asks for a LoRA trigger in every shot; pictures are described
  with the figure as it looks (it said "slim build" before). Four runs: score 98, triggers in all
  six shots. Bonsai still calls every shot "medium shot, eye level": check the shot texts.
- **Pictures in Write are shown big**: each reference card has a large thumbnail, cropped to fill
  its square, with the role's icon; an empty one says *Add picture*. Pictures can be dropped from
  Explorer onto the References card (onto a card, else into the first empty one, else as new
  references).
- **Fixes in two steps.** A fix no longer has to fight the request the prompt came from: by
  default Bonsai first lists every place the fix touches, reading only the prompt (with the fix,
  the earlier fixes and the check's problems), then writes the prompt with that list - two
  requests in fresh contexts, no thinking needed (47 s for "man into a boy", every place changed).
  **One step** (the follow-up in the old conversation, thinking Low, 64 s) stays as an option.
  Settings `fix_method`, `fix_steps_thinking`, `fix_thinking`, `fix_max_tokens` (Fix workspace's
  Your fix card, Settings > Prompt writing > Fixes, `bh3 config`); `bh3 fix --one-step /
  --two-steps`, MCP `fix_prompt` `two_steps`; `bh3 fix --json` gives the `edits`, and the dry
  run shows step 1 with `steps: 2`. Every fix message ends with "Carry this fix through the
  whole prompt ...". The Fix workspace shows the list, the thinking and the step while it runs,
  and keeps the list with the version. High thinking ran out of tokens in the tests.
- **Fix: see what a fix changed.** **Changes** shows the selected version against the one it was
  made from (or any other): removed words struck through in red, added ones in green; every
  version in the timeline shows how many words its fix added and removed. The word diff is in
  the library (`bh3::diff`).
- **Nodes in the new look**: node headers in their kind's colour with an icon, a grid behind
  the canvas, pictures cropped to fill their square, and **Fit** (or `.`) to show the whole graph -
  done by itself when the workspace opens.
- **Fix workspace.** Fixing moved out of Write into its own workspace: every fix becomes a version
  (v1, v2, v3 ...) in a timeline with its score ring, the fix that made it and the time; click a
  version to see it, fix any version further (a branch keeps only its own fixes), copy it or take
  it back to Write (**Use in Write**, undoable). The prompt is shown with its sections and tags
  coloured, next to its check with **Fix from check**, the library's fixes and a field for your
  own (Ctrl+Enter). Prompts come from Write (**Fix this prompt**, **Fix from check**), from
  History (**Open in Fix**, with the fixes before it as versions) or pasted.
- **Nodes workspace.** A node canvas next to Write builds r2v prompts like a ComfyUI workflow:
  Picture nodes give Face, Hair, Body, Outfit, Pose, Place, Object, Style and First frame
  outputs, wired into Person, Place, Object and Style nodes, a Shot (with LoRA nodes) and a
  Prompt output node. Nothing runs while you wire: **Run** (Ctrl+Enter) validates the graph, has
  Bonsai describe the wired aspects without text (cached per picture and aspect), then writes the
  prompt into the Prompt node with its score; the running node is outlined green, a failed one
  red, Cancel stops it. Widgets sit in the nodes, the rest in Properties; the mouse wheel zooms.
  The face, the outfit and the pose can come from different photos. The graph becomes the same
  Builder form Write sends (one `Ref N: ... (role).` line per picture, notes for what comes
  from another photo), so the prompt follows the guide like one from Write. Open in Write fixes a result. Saved in `nodes.json`.
- Picture roles `face`, `hair`, `body` and `pose` (Builder, `bh3 describe --role`, MCP
  `describe_image`): Bonsai describes only that part of the picture, and the request uses only
  it ("Copy only the pose of Ref 3, not the person in it.").

- **LoRA trigger words.** A LoRA used with H3 only fires on its exact trigger words. The Write
  form has a **LoRAs** panel: add a saved LoRA or a new one (name, trigger phrases, optional hint
  for Bonsai), save it for later or delete saved ones. Each LoRA adds a line to the request
  (`LoRA "Wind" trigger words, write each one word for word in the description: "..."`), and
  both system prompts tell Bonsai to copy those phrases exactly. The check reports a missing
  trigger as `lora-trigger-missing` (error) and one with other case or apostrophes as
  `lora-trigger-altered` (warning); the triggers are saved with the history entry, so fixes and
  re-checks keep them. Saved LoRAs live in `loras.json` in the config folder.
- CLI: `bh3 loras list | show | add <NAME> --trigger T [--hint H] | remove | path`, and
  `--lora NAME` / `--trigger TEXT` on `write`, `fix` and `lint`. MCP: `list_loras`, and
  `loras` / `triggers` on `write_prompt`, `fix_prompt` and `lint_prompt`. Spec files take
  `loras`.
- **Fix a pasted or cut-off prompt.** The check reports a prompt that stops mid-sentence as
  `prompt-cut-off` (warning), and a fix from the check of an incomplete prompt (cut off, or a
  section missing) asks Bonsai to write the whole prompt again. In the Write workspace the
  Check panel has **Fix from check**, and a pasted prompt of the other kind is checked and fixed
  as that kind. CLI: `bh3 fix --file FILE` / `--stdin` [`--mode`] fixes a prompt that is not in
  History; MCP: `fix_prompt` takes `prompt` (and `mode`, `duration_s`, `refs`, ...).

- **Bonsai describes reference pictures once.** In the Write workspace, a picture picked for a
  reference is described by Bonsai's vision input for the card's role (person, place, outfit,
  prop, style, first/last frame...) into its empty description, and the prompt is then written
  from text - no ~1,100 picture tokens and ~18 s with every prompt, and the request stays
  cache-friendly. The card shows "Describing... 12 s" with Cancel, then "written by Bonsai - edit
  freely" with Re-describe; errors (e.g. a Bonsai without vision projector) show inline. Text you
  typed is never overwritten ("Describe with Bonsai" instead, and a late description is offered).
  Picking several pictures at once adds a reference for each. Setting **Describe pictures
  automatically** (Settings > Prompt writing and the Write tips; `auto_describe`, default on).
  Descriptions are cached by picture content and role in `descriptions\` of the config folder.
- CLI: `bh3 describe <image> [--role ...] [--no-cache] [--json]`, and `bh3 write --spec-file F
  --describe` fills a form's empty descriptions from its pictures first. MCP: `describe_image`.

- **Run without the Bonsai-demo folder.** The app starts PrismML's `llama-server.exe` itself, with
  the flags `start_llama_server.ps1` passes for a Bonsai 2 model, from:
  - model files anywhere on the PC, used in place (the config stores only the paths; a
    `*mmproj*.gguf` next to the model is found by itself),
  - downloads: the server build for this PC (release `prism-b10787-73bfe6c`; CUDA 13.3 / 12.4 by
    the driver's CUDA version, else Vulkan or CPU) from GitHub, and models from Hugging Face (catalog:
    27B PTQ1_0, 27B PQ2_0, 9B, 4B, 2B with their projectors; or any repo + file, optional token),
  - an import (copy, or move) of a Bonsai-demo folder's server build, model and projector.
  Downloads resume (`.part` + HTTP Range), are checked against sha256 before use, and report
  speed and time left; a full disk, 401/403 (gated repo) and 404 get clear messages.
- Setup dialog: three ways - **Model files on this PC** (with "Download server build" when no
  server is known), **Download Bonsai** (sizes and free space first), **Bonsai-demo folder** (plus
  **Import into the app**).
- Bonsai workspace: a **Models** area next to the log - what Bonsai starts from, downloads with
  progress (Cancel / Resume), the server build for this PC, installed models (Set active, Delete
  with confirmation), the catalog and a Hugging Face form.
- Settings > Bonsai server: model / projector / server paths, models folder, Hugging Face token,
  and the launch options GPU layers, image token cap, 4-bit KV cache and extra llama-server
  arguments (they also reach the Bonsai-demo launcher as `BONSAI_NGL`, `BONSAI_IMAGE_MAX_TOKENS`,
  `BONSAI_KV4`, and its `@args`).
- CLI: `bh3 models list | download <id|hf:repo/file> [--mmproj] [--use] | import <dir> [--move] |
  use <id|file.gguf|none> [--mmproj] [--server] | remove <id>` and `bh3 runtime show | download
  [--backend]`, all with `--json`; progress on stderr, Ctrl+C keeps the partial download.
- Before a start from the app's runtime, missing system DLLs of the server build (the Visual C++
  runtime: VCRUNTIME140, MSVCP140, VCOMP140) are found and named, with Microsoft's download link.

### Changed

- **The describe instruction works on any kind of picture** - tested on varied pictures (a man in
  a café, character sheets of a man and a woman, two people on a beach, a woman in a cabana, a
  pool photo), not only the earlier beach set. The looks list now speaks of any person ("a
  25-year-old woman", "a 50-year-old man"), asks whether the clothes are one piece or separate
  pieces, names "any jewellery" instead of listing kinds, and says to state only what is there (the
  model used to pad with "no earrings, no bracelet"). With more than one person it describes each
  in turn and says where each is (before, the second person was often left out). The pose
  question's legs line asks for straight or bent, together or apart. In a blind review against
  the old and a longer wording, the new one was best on 5 of 6 pictures, with the fewest mistakes
  (14 vs 16 and 24) and the least padding (7 vs 12 and 16), at about 100 words.

- **The app is now called H3 Writer, and its texts name the model that runs.** It writes with
  Bonsai or Qwen3.8 27B Q4, so the window title, the About box, the setup dialog, `bh3 --help`,
  the MCP server's title and the docs say **H3 Writer** instead of Bonsai H3 Writer. Where a text
  means the running model - the top bar's status chip and power switch, the status bar, the
  Write page ("Qwen3.8 27B Q4 is describing it..."), the job phases ("Starting Qwen3.8 27B
  Q4..."), the start, stop and error toasts, the auto-start and VRAM hints and the `bh3`
  messages ("Qwen3.8 27B Q4 is not running", `bh3 status`'s first line `Model    Qwen3.8 27B Q4:
  Ready`) - it now names that model: the running server's model while it is up, else the chosen
  one, "The model" when none is chosen. The **Bonsai** page in the sidebar is now **Model** (a
  saved last page "bonsai" still opens it). "Bonsai" stays where it means Bonsai: the Bonsai-demo
  folder, the Bonsai choice in the model switch, the Bonsai catalog models and their facts. Kept
  as they were: the `bh3` command, `bonsai-h3-writer.exe`, the settings folder
  `%APPDATA%\BonsaiH3Writer` (and `BH3_CONFIG_DIR`), the `BONSAI_*` variables, the MCP server and
  tool names (`bonsai-h3-writer`, `bonsai_status`, `start_bonsai`, `stop_bonsai`) and every JSON
  field name of `bh3 --json`.

- **A new Write page, job first; the old Write and Motion pages are gone.** Its only inputs are
  the **pictures** (drop or click; each with a thumbnail, a role chip and Remove; the role is
  guessed - one picture gives the person and the place, with more the first the person, the
  second the place, the others the same person - until you pick one, which is then kept; Bonsai's
  description folds out under it), **what happens** (one text) and the **length** (6, 10 or 15 s).
  Everything else is set for you: the tested writing settings (thinking off, temperature 0.4), r2v,
  the natural look, the camera left to Bonsai, no first-frame pin, and the cuts read from the text
  (none for "one take", "continuous" or "single shot", else one between steps). One button,
  **Write prompt**, starts Bonsai when needed, describes the pictures that have no description,
  writes the prompt (streamed, saved to History), checks it and, when the check finds errors, sends
  one fix of them by itself and shows the fixed prompt; one status line shows the step and the
  time. The result has the score and issues, Copy, Save .txt, **Fix...** (to the Fix page, whose
  **Use in Write** brings a version back) and the History id. The page is kept in `write.json`
  (`draft.json` and `motion_draft.json` are no longer read). No plan step, templates, own wording,
  checklist, LoRAs, place, outfit, extra people or dialogue on it: the Watch page makes a motion
  prompt from a video, and Nodes (and `bh3 write`) has the reference video, LoRAs and the rest of
  the form. History's and Nodes' **Open in Write** load an entry's pictures, action, length and
  prompt; Review and Camera take Write's prompt (Review's first visit opens the video of the
  newest History entry written with one).
- **Write and Motion are separate pages** with their own form, prompt and draft
  (`motion_draft.json`; the old shared draft is split once). Write's action, length, LoRAs and
  prompt no longer spill into Motion. History opens a prompt on its page ("Open in Motion"; Motion
  prompts show as `motion` with their picture and video), Fix takes and returns a prompt by page.
- The app opens on the page used last (Motion the first time, now first in the sidebar);
  Ctrl+1..9. Write's button starts Bonsai when it is off.
- Review reopens the last review, else takes Motion's prompt and video, and offers the newest
  render in ComfyUI's output folder. Camera follows the latest prompt with its real clip length.
- A prompt with N video shots may have ~110 words a shot before `description-long`.
- Setup says in plain words what Bonsai is; the motion guide starts with a 5-step quick start.

- **Write sends the tab you see.** An edited Text tab was sent even with the Builder open, so an
  old template went out instead of the picture and video on screen, and Bonsai made up two people
  on a city street. Now the Builder sends the form and the Text tab its wording; a request with
  template blanks (`<person 1, look, clothes>`, `<...>`) is refused in the app, `bh3 write` and MCP.
- The picture description cache key holds a hash of what Bonsai is asked, so pictures are
  described again once after an update that changes an instruction.
- **A new look.** The Blender-style interface is replaced by a modern dark one: an icon sidebar
  with the workspaces (the File, Bonsai, View and Help menus are behind the logo at its top), a top
  bar with the workspace's title and the Bonsai switch, rounded cards for the tool panels, a
  segmented control for choices, a score ring in the check, the bundled Inter font (its licence is
  in the zip as `licenses/Inter-OFL.txt`) and Phosphor icons in place of emoji. The default accent
  is violet; settings still on the old default orange switch to it once, a colour you picked
  stays. New accent presets: Violet, Blue, Teal, Orange, Pink.
- `bh3 status` / `install show` report the app's runtime (`"source": "runtime"`) and name what is
  missing (no server build, model file not found, Visual C++ runtime).
- New config fields (`runtime.*`, `gpu_layers`, `image_max_tokens`, `kv_cache_4bit`,
  `extra_args`); config files of 0.1.0 load unchanged.
- HTTPS support in the HTTP client (ureq `tls`), plus the `sha2` and `zip` (deflate) crates.
- `egui-snarl` 0.7.1 (the release for egui 0.31) draws the node canvas.
- The `missing-section` message reads as an instruction ("the section `summary:` is missing:
  write it ..."), so a fix from the check asks for it.

### Fixed

- **Qwen3.8 27B Q4 as a second writer** - the Models catalog lists Qwen3.8 27B abliterated
  Q4_K_M (huihui-ai, 16.6 GB with its vision projector). In blind reviews it wrote better H3
  prompts than Bonsai 27B, but on an 8 GB GPU about 9 GB of it runs from RAM: about 1.5-1.9
  tokens/s, 8-11 minutes per prompt. Whenever it is the model in use, the server starts with the
  settings tested best on the RTX 4060 laptop, over the general settings: 27 GPU layers, 8
  threads, 16k context, one slot, batches 1024/2048, 1,024 image tokens per picture (Qwen-VL
  misreads colours below that) and the vision projector on the CPU (`runtime::tuned_launch`; the
  server log says "tuned launch"). Switch between Bonsai and Qwen on the Models page or with
  `bh3 models use <file> --mmproj <file>` / `bh3 models use none`.
- **A picture that only gives the look no longer gives the pose** - a Write prompt opened a
  walking, crouching or sitting scene in the photo's pose ("in a three-quarter back pose, one hand
  raised near her chin") in 6 of 8 tested scenarios. Bonsai's description of a person now ends
  with a separate `Pose: ...` sentence, and the request leaves it out unless the picture is the
  exact first frame (pin on), a keyframe or a pose reference. Descriptions made before keep their
  pose; describe the picture again to get the new form.
- **Write prompts keep to the guide's length** - the request now gives Bonsai a word budget in
  numbers (`Length: detailed_description about 160 words per shot, about 480 in all.`), and the
  system prompt asks to say the looks once instead of in every shot. One-take and two-shot
  prompts now land at 380-480 words (they ran to 597-887); 15-second clips with 3-4 cuts can
  still go over 500.
- **Every picture is cited, and a place given in words is not credited to a picture** - another
  photo of the same person whose outfit is not used still gives the face and hair (`<Picture 3>`
  was left out), and a place or outfit typed in the form no longer becomes "the rainy street in
  `<Picture 1>`".
- **A Watch prompt always dresses the subject in the outfit you chose** - Bonsai wrote
  subject_definitions with the picture's face, hair and body but not its bikini, and the shots
  name no clothes (the video person's are taken out), so the render came out naked. After Bonsai
  writes, the outfit description of your choice in step 4 - the picture's, or the video person's
  when Clothes stays with the video - goes at the end of `<Subject 1>`'s line (`..., wearing the
  outfit from <Picture 1>, a white one-piece bikini with ...`) when subject_definitions name no
  clothes, and every shot says `<Subject 1> wears the white one-piece bikini from <Picture 1>`
  (the outfit's own label when Bonsai gave it one). As the H3 reference guide asks ("state what
  each asset provides"), Bonsai is told to begin the person's line with what each reference gives,
  the outfit included: `whose face, hair, body and outfit come from <Picture 1> and whose body
  movement comes from <Video 1>` (with the clothes kept: `... and whose outfit and body movement
  come from <Video 1>`).
  The prompt check (Fix from a render) flags a person whom neither subject_definitions nor any
  shot gives clothes - not an animal or a creature. A subject with no outfit - its description
  names no garment (`None.`, fur, feathers, scales) or says it is unclothed - is said to be bare
  as in its reference: `..., bare with no clothing, as in <Picture 1>.` in its line and
  `<Subject 1> is bare, with no clothing, as in <Picture 1>` in every shot; never when anything
  in the subject's descriptions may describe someone under 18 (an age, teen, girl, child ...),
  where nothing is added. Edit the outfit under What Bonsai sees to `None.` for no outfit.
- **The video person's clothes and room stay out of Watch's prompts** - the shots are made from
  Watch's notes of the person in the video, and their clothes got through wherever a sentence
  named them past its start ("stretching the pink top across her chest and pulling the skirt
  taut", "gripping the fabric of her skirt"): a woman in a white bikini by a pool was rendered in
  the video's pink top and skirt, on its windowsill. When the picture gives the clothes, every
  part of a sentence that names clothing now goes (the rest of it stays: "so her belly drops");
  when the place is another, the video's furniture becomes "the surface" ("sits on the surface")
  and its room "the scene", and walls, windows, curtains and the like go like grass and paths
  did. Also: a shot's start no longer runs several poses together ("... thighs., her body is
  turned ..."), and "with no zoom ... throughout the 2.46-second clip" no longer leaves
  ".46-second clip" behind. Make the prompt again in Watch for a prompt made before.
- **A shot watched in pieces keeps every piece's movement** - when Bonsai told a piece's movement
  as a Motion paragraph ("From 0.00 to 0.75 s, ...") instead of Beats lines, the piece was left
  out: shot 1 of a 12 s clip stopped at 2.79 s of its 5.58, without the person pushing off the
  ledge and going down on hands and knees. Such a paragraph now gives the beats. The camera of
  every piece after the first opens with its times ("From 2.79 to 5.58 s, ..."), so "the shot
  starts as ..." no longer reads as the shot's start; the hair's look ("her long blonde hair")
  goes like the clothes when the picture gives the hair; a sentence after a beat's time starts
  small ("From 5.78 to 6.18 s, she ...").
- **Shots are found where the cuts are** (Convert, Watch, the reference video) - ffmpeg's scene
  score put cuts on light flashes inside a shot, let a flash a few frames before a cut take the
  cut's place (the shot began with frames of the one before) and missed cuts between alike shots and
  cross-fades. Cuts are now found on every frame decoded small, most of the brightness taken out: a
  frame starts a shot when none of the few frames before it looks like any of the few after it, by
  far more than the shot's own motion; of two cuts closer than 0.5 s the stronger stays. On a
  3.5-minute edit checked by eye every cut was found and no flash was taken for one (about as fast
  as before). Saved cuts stay: **Find shots** again for a video found before.
- **Fix plans and planned fixes are quick again** - a plan asked Bonsai to think first and spent all
  5,000 tokens thinking (170 s, the GPU at 89 °C) with no plan; it now plans with thinking off
  (about a minute, the plan thought through in its own lines). Writing a planned fix in no longer
  uses the fix's own thinking setting (medium, 32,000 tokens took 10 minutes): the plan has the
  changes, so it writes them with thinking off (about a minute).
- **History keeps Watch's final prompt** - History saved Bonsai's answer before Watch put in the
  shots it saw, so a fix opened from History started from the older text; the entry now gets
  the prompt as Watch shows it, with its check.
- **Watch page swap: no bleed between the old look and the new** - a swap that kept the video's
  outfit lost it: the request gave the picture's whole description (its own clothes and pose) next
  to "the outfit stays as in Video 1", and the video's look only in brackets with the parts being
  replaced, and Bonsai wrote no outfit at all. Now the request has only the picture's parts taken
  and the video's kept parts written out ("outfit as in Video 1: a pink two-piece ..."); tested
  with Bonsai, the prompt kept the video's swimwear with the picture's face, hair and body, and
  nothing of the picture's dress or the old pigtails. The body description leaves out the pose.
- **Nodes**, after an audit:
  - **Run:** it starts Bonsai on its click when Bonsai is off (before, every job failed), and it uses the section writer. It finds the shots of a video that has none, and only the run's own video errors stop it.
  - **Two people:** a person given only hair or build is that picture's person, and with several people every picture says whose it is.
  - **LoRA node:** it picks from the LoRAs card's list (ComfyUI's files). A LoRA that needs no triggers is kept, and an empty LoRA node is said.
  - **Shot node:** Length and Cuts follow a wired video.
  - **Open in Motion / Write:** the button names the page it opens, and Motion keeps the Write-only parts as notes.
  - **Warnings:** a motion video without a place warns, and the "not described yet" warnings are one line.
  - **Smaller fixes:** the mouse wheel scrolls a Prompt node's text, new nodes appear in view, Esc cancels a run, and the left panel scrolls.
- **Write's one-take prompts are written part by part**, like Motion's: her subject line with the
  "Preserve her exact identity, ..." sentence, one take of ~320-420 words that tells the action
  from start to end without her looks again, every chosen LoRA phrase in it, and a summary that ends
  "in one continuous take of N seconds". In one request Bonsai had padded the take with her hair and
  nails, dropped one LoRA's phrase and never said the clip's length.
- A LoRA hint that quotes a phrase not chosen for the prompt is left out (it brought that phrase
  back), and a chosen trigger still missing after writing is added in a sentence of its own, so
  `lora-trigger-missing` no longer happens on a written prompt.
- Motion's Write was blocked at every start by "ffmpeg is finding the video's shots" while only
  the stills of known shots were made.
- Motion showed Write's warnings ("The action is empty", "send to Bonsai").
- Area headers drew the word count over the title in narrow windows.

- **A fix of a fix lost the earlier fixes.** Each follow-up sent only the original request, the
  latest prompt and the new fix, so when a fix came back cut off and the next one asked for the
  whole prompt again, Bonsai wrote it from the original request without the first fix. Follow-ups
  now send the earlier fixes of the chain along (the latest four) and History saves the whole
  chain (`bh3 history show` lists it). Also for pasted prompts, in Write, `bh3 fix` and MCP
  `fix_prompt`.

### Removed

- **The f2v (first-frame video) mode** - I2VA and FL2VA prompts are gone from the whole app: the
  f2v system prompt, guide, templates, fixes and checklist section, the f2v check rules and their
  codes (`wrong-mode`, `r2v-words-in-f2v`, `f2v-line1-*`, `fl2va-*`, `f2v-description-start`;
  `f2v-words-in-r2v` stays and reports pasted f2v text), the "last frame" picture role, Chat's
  "H3 f2v writer", History's Mode filter and the f2v guide links. Every prompt is r2v: `--mode`
  (CLI) and `mode` (MCP) are optional with r2v as the default, and `--last-frame` /
  `has_last_frame` are gone. Old saved files still load: history entries, write and request
  forms, chats and `config.json` that say f2v are read as r2v (a last-frame picture as a
  keyframe), and f2v sections in your edited templates, fixes and checklist are skipped. Asking
  for it is an error that says so: `bh3 ... --mode f2v` and a spec file with `"mode": "f2v"` or
  a `last_frame` picture exit 2, and MCP tools return a usage error for `mode: "f2v"` (and
  `chat` for `system: "f2v"`).
- **Frames and Motion text pages**: the Watch page does what they were for (Bonsai watches the video
  itself: the movement from its video input, the camera from still frames), so they are gone, with
  Watch's Compare tab and its "the Frames page's video" button. Convert and Fix (from a render) show the shots.

## [0.1.0] - 2026-10-28

First release: a desktop app, a command line tool and an MCP server that write MiniMax H3 video
prompts with a local Bonsai 27B and manage the Bonsai server for you.

### Added

- **Desktop app** (`bonsai-h3-writer.exe`) with a Blender-style layout: a top bar with menus,
  workspace tabs and a Bonsai power switch; a left toolbar, editor areas and a right N-panel in
  every workspace; a status bar; a dense dark theme with UI scale and accent colour settings.
- **Keyboard shortcuts**: Ctrl+1 ... Ctrl+6 pick a workspace, Ctrl+PageDown / Ctrl+PageUp go to the
  next / previous one, Ctrl+Plus / Ctrl+Minus / Ctrl+0 zoom the interface (saved as the UI scale),
  Ctrl+Enter writes or sends, Esc cancels, Ctrl+S saves a library item.
- **Write workspace**: r2v prompts (up to 9 reference pictures) and f2v prompts (first frame, or
  first + last frame). Request builder with reference roles, descriptions and optional images for
  Bonsai's vision input; shot duration with the real H3 clip length, cuts and action; style,
  camera, place and outfit; people without a photo; dialogue; notes. Or write the request as text,
  starting from a template. Streaming output, optional reasoning view, live prompt check with score
  and issues, one-click follow-up fixes, the pre-render checklist and last-run statistics (new and
  cached tokens, tokens per second, time). The draft is saved and comes back after a restart.
- **Chat workspace**: free chat with Bonsai that replaces its web UI - saved conversations, the H3
  system prompts or a custom one, image attachments, collapsible reasoning, a context usage bar,
  regenerate, stop and clear.
- **Library workspace**: edit the built-in system prompts, request templates, follow-up fixes,
  checklist and guides, with token counts. Edits are saved as overrides and can be reset to the
  built-in text at any time.
- **History workspace**: every written prompt is saved with its request, settings, timings, check
  score and the facts it was checked against (mode, clip length, pictures), so a later fix is
  checked the same way; search, mode filter, stars, open again in Write, export to `.txt`.
- **Bonsai workspace**: install detection, launch options (context size, vision projector on CPU,
  extra environment variables), a status card, a GPU card (VRAM, temperature, load, processes, a
  ComfyUI warning) and the live server log.
- **Settings**: UI scale, accent colour, monospace prompts, reasoning display, history, default
  clip duration, server URL and the default generation settings for prompts and chat.
- **Safe closing**: closing the window asks first while a prompt, fix or chat answer is still being
  written or the Library has unsaved edits.
- **Bonsai server management**: starts Bonsai through the Bonsai-demo launcher when a prompt or chat
  message needs it, waits for the model to load, stops it after idle minutes (default 10) and when
  the app closes if the app started it, refuses to auto-start while other programs hold the VRAM,
  and frees the GPU for ComfyUI with one click. Automatic stops end only the launcher the app
  started, and the idle stop waits while another client is still getting an answer; Stop ends only
  the server on the app's port (8080), never another program's `llama-server`.
- **Generation controls**: thinking Off / Low / Medium / High (Off by default - tested fastest and
  most reliable for this job), temperature (0.4 for prompts), max tokens, top-p, top-k, min-p and
  seed.
- **Prompt checker** for r2v and f2v prompts based on the official MiniMax H3 guides: sections and
  their order, task tags, picture numbers, retention markers, shot timestamps against the real clip
  length, the f2v first line, dialogue format and description length.
- **`bh3` command line tool** for scripts and LLM agents: `status`, `write`, `fix`, `lint`, `chat`,
  `history` and more, with `--json` output and documented exit codes (see `docs/CLI.md` and
  `docs/AGENT_GUIDE.md`).
- **MCP server**: `bh3 mcp` gives Claude Code and other MCP clients tools to write, fix and check H3
  prompts with the local Bonsai (`claude mcp add bonsai-h3 -- "<path>\bh3.exe" mcp`, see
  `docs/MCP.md`).
- **Built-in library** tested on Bonsai 27B with thinking off: r2v and f2v system prompts, request
  templates, follow-up fixes for each mode, a checklist and short readable guides.
- **Release zip and GitHub workflows**: CI (format, clippy, tests and a release build on Windows)
  and a tag-triggered release that publishes a zip with both executables, the README, this
  changelog, the license and the CLI, agent and MCP guides, plus a SHA-256 checksum. Both
  workflows use the Rust version pinned in `rust-toolchain.toml` (1.99.0); `scripts/package.ps1`
  builds the same zip locally.
