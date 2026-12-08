# H3 Writer - design

Desktop app (Rust, eframe/egui 0.31) + CLI (`bh3`, also an MCP server) that drives the user's local
model - **Qwen4 35B A3B** Uncensored Heretic v2 (GSQ-RCO IQ3_XXS) on mainline llama.cpp
`llama-server` in the app's own runtime, or a Bonsai-demo folder's launcher - to write **MiniMax H3** video prompts that follow the official guides. It
replaces the model's web UI for this job and manages the server. The app was called Bonsai H3 Writer
before; the crate, the binaries, `bh3`, `%APPDATA%\BonsaiH3Writer`, the `BONSAI_*` variables and
the code's type names (`BonsaiClient`, `BonsaiInstall`) keep the old name.
- Texts name the model the app talks to with `runtime::model_name` (a `ModelName`: the running
  server's `/props` model while it is up, else the chosen one - "Bonsai" for the Bonsai-demo folder,
  a catalog label such as "Qwen4 35B A3B" or a file stem - else "The model"; `mid()` is the form
  inside a sentence, `fill("{model} ...")` fills templates). The GUI asks `AppState::model_name`, the
  service fills `{model}` in its phases and errors, the CLI asks `Ctx::model_name`.

## Environment it is built for
- Windows 11, RTX 4060 Laptop **8 GB**, 16 GB RAM.
- The model is the catalog's only entry, `qwen4-35b-heretic`: OS-Software's
  `Qwen4-35B-A3B-Uncensored-Heretic-v2-GSQ-RCO-IQ3_XXS-00001-of-00002.gguf` (15.5 GB) + ISTA-DASLab's
  BF16 n-gram table (41 GB, saved as the `-00002-of-00002` part; llama.cpp reads it from the disk as
  needed) + `mmproj-Qwen4-35B-A3B-BF16.gguf` (0.9 GB). MoE, 35B total / 3B active. It runs on
  mainline llama.cpp (release `b13056`; Qwen4 needs b12969+), started directly on
  127.0.0.1:**8080** with the tuned launch (`runtime::tuned_launch`): `-ngl 99 --n-cpu-moe 41`,
  `-c 131072` with a Q8_0 KV cache, `-np 1 -t 8 -ub 1024 -b 2048`, `--image-max-tokens 3481`.
  `ctx_size` / `BONSAI_CTX` resizes it (`LaunchProfile::sized`; Settings offers Auto = 128K, 8K,
  16K, 32K, 64K, 128K, 192K, 256K), the experts stay in RAM at every size. Measured (VRAM + RAM,
  `LaunchProfile::measured`, straight lines in between for `memory_mb`): 32K 3.9 + 5.4 GB, 128K
  5.7 + 7.2 GB, 256K 7.9 + 10.4 GB; at 256K Windows swapped (4.7 tok/s instead of ~12). Loads in
  ~16-20 s, 12-15 tok/s generated warm, ~75 tok/s prompt; RAM is the tight spot. So **ComfyUI cannot run at the same time** -> the app auto-starts the model
  when a prompt is requested and auto-stops it after idle minutes to free the GPU.
- A Bonsai-demo folder (`bonsai_dir`, e.g. `D:\Bonsai-demo`) still starts through its
  `scripts\start_llama_server.ps1` with its own build and Bonsai model.
- Generation defaults: **thinking High** (`gen::DEFAULT_THINKING`, sent as `reasoning_effort:
  "xhigh"`) for every job the user can set - prompt writing (`writer.thinking`: Write, Watch,
  Nodes, `bh3 write`, MCP), chat, one- and two-step fixes, picture descriptions - with
  `gen::THINKING_MAX_TOKENS` 32768 for `writer`, `chat` and `fix_max_tokens`. Every step inside a
  job thinks at xhigh too (`gen::thinking_step`: `DEFAULT_THINKING` plus
  `gen::STEP_THINKING_ROOM` 12,000 tokens on the step's own answer limit): Watch (`watch::params`),
  motion texts and their combine, New action's camera lines and writing (it takes the given
  params' thinking), Copy motion, frame details, improve's comparison, Fix plans and the plan's
  writing step, subject details, the pose/box/head/framing questions; prompts at
  temperature 0.4. Measured with Qwen4 35B A3B (four scenarios through `bh3 write --spec-file
  --describe`, 2026-12-08): 5.5-18 minutes and 3,000-8,800 tokens per prompt, all scored 100, the
  best prompts of any model tested. Off is much faster but less careful. (Bonsai 27B, the earlier
  model, gave valid prompts in 10-25 s with thinking off and burned 1-3k tokens without answering
  with it on.) Thinking levels map to Qwen4's `reasoning_effort` (it takes xhigh/high/low/off): Low
  `low`, Medium `high`, High `xhigh`, Off `enable_thinking: false`. The system prompt is cached by
  llama-server when it stays byte-identical.

## Crate layout
| Path | What |
|---|---|
| `src/lib.rs` (`bh3`) | core library, no UI |
| `src/gen.rs` | Mode, ThinkingMode, GenParams, ChatMessage, request body (done) |
| `src/lengths.rs` | H3 24 fps 17k+5 grid, real lengths, timestamps (done) |
| `src/config.rs` | AppConfig in `%APPDATA%\BonsaiH3Writer\config.json` (done) |
| `src/client.rs` | llama-server HTTP client (ureq 2), SSE streaming |
| `src/server.rs` | install detection, start/stop via the launcher or directly (app runtime), state, log |
| `src/runtime.rs` | model / runtime manager: catalog, server builds, resumable downloads, zip extraction, import, VC++ check |
| `src/gpu.rs` | nvidia-smi status |
| `src/lint.rs` | prompt checker (r2v rules) |
| `src/request.rs` | structured request form -> request text |
| `src/library.rs` | built-in texts (`assets/library/*`) + user overrides |
| `src/history.rs` | saved prompts (`history\<id>.json`) |
| `src/writer.rs` | messages, output cleanup, lint, history for one job |
| `src/describe.rs` | describe a reference picture once with the vision input: request per role, cleanup, cache by sha256 + role |
| `src/sections.rs` | a motion prompt from a reference video written section by section: the request's parts, one request for the subjects and one per shot, the rest by the app |
| `src/video.rs` | the reference video (`<Video 1>`): `VideoRole`, `RefVideo` and its shots, its request lines, check facts; ffmpeg: find, probe, cut times, shot stills, `scan` |
| `src/nodes.rs` | the node builder: node kinds and pins, `compile` of a graph into a request + check facts |
| `src/lora.rs` | LoRAs and their trigger words: saved list (`loras.json`), request lines, finding a trigger in a prompt |
| `src/service.rs` | GUI background thread (commands in, events out) |
| `src/cli/mod.rs` | `bh3` CLI (clap): commands, `--json` reports, exit codes; `src/bin/bh3.rs` only calls it |
| `src/cli/models.rs` | `bh3 models ...` / `bh3 runtime ...` |
| `src/gui/nodes_ws.rs` | Nodes workspace: the canvas, Properties, Run (describe, then write into the Prompt node) |
| `src/gui/video_panel.rs` | the Reference video card (a Video node's Properties) and its jobs (`VideoWork` per `VideoSlot`) |
| `src/gui/write.rs`, `src/gui/write/model.rs` | Write workspace: pictures, what happens, length; one button describes, writes, checks and fixes once (`model`: the state, the automatic settings, `write.json`) |
| `src/gui/prompt_common.rs` | what Write, Fix and Nodes share: `SentRequest`, `Handoff`, `followup_job`, `bonsai_blocked` / `needs_start`, issue rows and score colours |
| `src/cli/loras.rs` | `bh3 loras ...` |
| `src/cli/mcp.rs` | `bh3 mcp`: MCP server (JSON-RPC over stdin/stdout) whose tools run the CLI's code paths (docs/MCP.md) |
| `src/main.rs`, `src/gui/*` | desktop app (bin `bonsai-h3-writer`) |
| `rust-toolchain.toml` | pinned Rust (1.99.0) for local builds, CI and releases; bump it on purpose |

## App runtime (no Bonsai-demo folder)
- `config.runtime` (`RuntimeConfig`): `model`, `mmproj`, `server_exe` paths (anywhere: files are
  used in place), `dir` / `models_dir` (storage, default `%LOCALAPPDATA%\BonsaiH3Writer\runtime`),
  `hf_token`. A set `model` takes precedence over `bonsai_dir` (`server::install_from_config`);
  without `server_exe` the newest build in `<runtime>\bin` is used, else `bonsai_dir`'s.
- `BonsaiInstall::from_runtime` gives an install with `runtime: true` (root = the server's folder,
  `models` = the one model); `ServerManager` always starts it directly (`direct_args`: the
  launcher's essential flags, `runtime::default_sampling` - Qwen4's `--temp 1.0 --top-p 0.95
  --top-k 20 --min-p 0.01` - `--webui-config-file` when imported, a `tuned_launch` profile's flags
  via `apply_profile` when the model has one and the build is not CPU, extra args last) and
  re-checks the VC++ DLLs (`missing_dlls`) before each start.
- Catalog (`runtime::CATALOG`): a model may have more parts (`CatalogShard`, even from another
  repo, saved under the split name), and its projector may come from another repo. A Hugging Face
  download of a `-00001-of-0000N.gguf` brings its siblings; `scan_models` lists only the first part,
  and removing a model removes all its parts.
- Server builds (`runtime::RELEASE_TAG` `b13056`, ggml-org/llama.cpp): `choose_backend` picks CUDA
  13.5 (driver CUDA >= 13.5), CUDA 12.4 (>= 12.4), else Vulkan when `vulkaninfo` exists, else CPU; a
  CUDA build is the release zip + the CUDA runtime zip, Vulkan and CPU one zip each.
- Launch options `gpu_layers`, `image_max_tokens`, `kv_cache_4bit` are passed as the launcher's
  `BONSAI_NGL` / `BONSAI_IMAGE_MAX_TOKENS` / `BONSAI_KV4` (both start paths read them);
  `extra_args` go last (to the launcher's `@args` in folder mode).
- Tasks (`runtime::RuntimeTask`: model download, server download, import) run on their own
  service thread (`Command::RunTask` / `CancelTask`, `Event::TaskProgress/Done/Failed/Cancelled`),
  several at once but never two with the same targets; while one writes or moves the chosen
  install's files, Start is refused. The UI applies a finished task (`models_ws::Then`) and sends
  `SetInstall`. The CLI runs the same `runtime::run_task` in the foreground (Ctrl+C = cancel).
- Downloads: `<file>.part`, `Range` resume, redirects followed by hand (token only to its host),
  sha256 from the catalog / Hugging Face tree API / GitHub release digests, free-space check first.
- GUI: Setup dialog ways (Files / Download / Folder), Model workspace bottom area tabs Log /
  Models (`gui/models_ws.rs`), Settings > Model server > Model and Server Files + launch options.
  Screenshot helpers: `BH3_WORKSPACE=models`, `BH3_SETUP_WAY=files|download|folder`,
  `BH3_MODELS_SCROLL=<px>`.

## Contract rules (parallel work)
- Public items in the stub files are the contract. **Do not rename/remove/change signatures or
  struct fields.** You may add private helpers, new public functions/types, tests, and (GUI) fields
  to your own workspace state struct.
- Keep the crate compiling: write whole files, then fix errors fast. Only fix errors in files you own.
- No `unwrap()`/`expect()` on fallible runtime paths outside tests; use `anyhow` with context.
- Windows-only code behind `#[cfg(windows)]` with a portable fallback, so `cargo check` works elsewhere.
- Hidden child processes: `std::os::windows::process::CommandExt::creation_flags(0x0800_0000)` (CREATE_NO_WINDOW).
- Live server for tests: `http://127.0.0.1:8080` may be running. Only health/props/slots/tokenize and
  tiny chats (thinking off, `max_tokens <= 60`). **Never stop or start the real server** unless the
  task explicitly says so.

## Picture descriptions
- A reference picture is described **once** by the model's vision input (`describe::messages`: a fixed
  system prompt, the role's instruction from `describe::instruction`, the picture as an
  `image_url` data URI; `describe::Look::default()`: thinking High, temperature 0.2, max 340 tokens
  plus 8,000 of thinking room; the cache key of a High look ends in `-high-t0.20`, while thinking
  off at 0.2 keeps the untagged key of descriptions cached before), cleaned to one paragraph
  (`clean_description`) and put into the ref's `description`; the prompt request then sends only
  text. `RefImage::auto_description` keeps the model's text: while `description` equals it, the text
  is the model's and may be replaced (re-describe, role change); once edited it is the user's and is
  never overwritten (`describe::apply`; a late description is offered instead).
- Cache: `config_dir()\descriptions\<sha256 of the file bytes>-<role id>-<asked>.json` (`asked`:
  `describe::asked_tag`, a hash of the system prompt and instruction, so a changed instruction asks
  again), then `Look::tag` (`-high-t0.20` for the default look; empty for thinking off at 0.2)
  (`{description, model, created}`); a re-describe skips it. A server without a projector
  (`ServerProps::vision` false) fails with `describe::NO_VISION`.
- GUI: `JobKind::Describe { image, role, use_cache }` runs through the same queue and auto-start as
  other jobs (a cache hit answers at once in `submit`, without a server); `Event::DescribeDone`
  carries the `Described`, routed by job id to the cards with that picture and role. Auto describe
  (`AppConfig::auto_describe`, default on; never with `BH3_DEMO=1`) runs when a picture is picked
  for a Nodes card whose text is empty or the model's. The Write page describes its pictures itself
  when its button is pressed (every picture without a description for its role).
  Describe jobs are not "unsaved work" for the close dialog.
- CLI `bh3 describe <image> --role R [--no-cache]`, `bh3 write --spec-file F --describe`; MCP
  `describe_image`.

## Reference video (`<Video 1>`)
- The official reference guide keeps `<Video N>` for whole-video relationships ("referencing the
  original video's camera movement, cuts, rhythm, or temporal structure"); a person or motion
  taken from it is still a `<Subject N>`; such a video is `[reference generation]`, its retention
  line `<Video 1> (cut and pacing structure): weak_reference - ...`. `VideoRole::Motion` (another
  person's video: shots, camera, movement, body physics; the person from the pictures),
  `Recreate` (the person in the video is the subject), `Camera` (cut times and camera moves).
- The video rules for the model are their own library item (`LibraryItem::SystemR2vVideo`,
  `system_r2v_video.txt`): `Library::system_prompt_for(mode, video)` adds them after the r2v system
  prompt only when `WriteJob::has_video` (check facts with a video, or a `Video 1:` line), so other
  requests do not spend ~265 words on them and the common part stays cached.
- `RequestSpec::video` (r2v only): `RefVideo::request_lines` - the role line, then
  `Shot 1: ...`, `Shot 2 (cut at 00:03.036): ...` for the shots inside the real length - and the
  shot line says `5 cuts as in Video 1`. `video::facts_from_request` reads the lines back, so a
  typed request and History give the same `LintContext::video` (`VideoFacts`: role, shot starts).
- Finding shots (`video::scan`): ffmpeg decodes every frame to 32x48 RGB (`rawvideo` on stdout) and
  `video::CutFinder` finds the cuts - no frame of the 4 before like any of the 4 after (most of the
  brightness taken out), 20 levels and 4x the motion around it at 0.3 (ffmpeg's scene score took
  flashes for cuts and missed alike shots and cross-fades); shots under 0.5 s merged; one still per
  shot of three frames (`select` by frame number from the shot start + `tile`, one ffmpeg run, JPEG)
  in `config_dir()\video_frames\<key of path, size, time>`, reused; a person frame (middle of the
  longest shot) for Recreate. A fresh scan of the test clip: 3.7 s (19 ffmpeg runs and joining in
  Rust took 7 s).
- Stills are described like pictures (`describe` with the new non-picture roles `VideoMotion`,
  `VideoShot`, `VideoCamera`; same cache by bytes + role), but by `describe::describe_shot` (the
  service's `describe_shot_job`, the CLI's `describe_picture`): from the strip Bonsai called every
  shot "medium shot, eye level", so the framing is asked as letters - the 1024 px middle frame
  alone (`middle_messages`: picture first, no system prompt; only so it saw the test clip's
  whole-body and low-angle shots) for size, facing and height, and the start, middle and end frames
  together (768 px, `framing_messages`) for a size change, which is the camera move (alone, each
  frame flipped between neighbouring sizes). `framing_text` puts the letters in words in front of
  the movement Bonsai writes from the strip (the strip instructions no longer ask for framing); a
  camera reference gets the framing only. 5 of 6 shots of the test clip right (a low angle
  missed), ~35 s per shot.
- With LoRAs, `video::lora_plan` gives each shot one trigger phrase in turn (`Per shot, put its
  LoRA phrase ...`, never read back as a LoRA line): asked only for "a trigger in every shot",
  Bonsai left one LoRA out and wrote another's phrase four times into one shot. `video::suggested_duration`: the
  longest requested length whose real H3 length fits the video (11.75 s -> 11, 11.54 s).
- ffmpeg: `AppConfig::ffmpeg_path`, `BH3_FFMPEG`, the PATH, WinGet's links, `C:\ffmpeg\bin`,
  Program Files, next to the exe (`video::find_ffmpeg`).
- Lint: `<Video N>` retention lines; with `LintContext::video`: `<Video 1>` only and cited, one
  shot per video shot within `CUT_TOLERANCE_S` (0.25 s), Motion/Camera never define a person from
  `<Video 1>` (a definition line whose first source is the video and names a person), Motion says
  the person is someone else, Recreate defines one from it (`video-*` codes).
- GUI: `Command::ScanVideo` runs `scan` on its own service thread (`Event::VideoScanned` /
  `VideoScanFailed`); `video_panel` has the card and the jobs (`VideoWork`: scan, stills, describe
  jobs, error) for a `VideoSlot` (a Video node) reached through `nodes_ws::video_parts`. A new
  video sets the clip length; auto describe describes the shots after the scan; a Nodes Run
  waits for them. `NodeKind::Video` goes into the
  Shot's fourth input (`Pin::Video`), so older canvases keep their wires.
- CLI `bh3 video`, `write --video`, `--video-role` / `--video-cuts`; MCP `scan_video`,
  `write_prompt` `video`.

## Writing a motion prompt section by section (`sections`)
- In one request Bonsai has to hold the whole prompt: on the 6-shot test clip it dropped her figure
  from `<Subject 1>` in 3 of 4 prompts and repeated her outfit in every shot (530-954 words). So
  for a fresh r2v write with a **motion** reference video (`WriteJob::by_sections`: the job's
  `sections` flag from the setting `video_sections`, no follow-up, `sections::parse` reads the
  request) each part gets only what it needs:
  - `subjects_messages`: the `Ref N:` lines (and pictures sent along) -> subject_definitions;
  - `shot_messages`: the subject lines, one shot's notes, its cut, its LoRA phrase (the request's
    plan line, with that LoRA's hint) and `words_per_shot` -> one `[Shot N]`; a missing phrase or
    one in a broken sentence (`phrase_is_clean`) is asked once more, then `repair_phrase` /
    `add_phrase`;
  - one short soundscape request.
- The app writes the rest: `summary` (`[reference generation]`, `video::EXCLUDED`, who is where in
  how many shots), `retention` (every subject fully_preserved, `<Video 1>`'s line),
  `style_sentence` from the request's `Style:`, `non_diegetic_music: N/A`, and `tidy_shot` fixes
  each shot: one line, `[Shot N] At MM:SS.mmm, ...` at the video's cut, `<Subject 1>, the woman
  from <Picture 1>` at the first mention, and `fix_labels` puts back the angle brackets (Bonsai
  wrote "Subject 1" in 3 of 4 test runs).
- The parts come from the request text, so a form, a typed request, History and MCP all work;
  other lines (outfit, notes, an action) go to every request as "Also asked". The result is one
  `ChatResult` (time and tokens of all requests) for `writer::finish`. The service runs it as
  `write_by_sections` (each request a phase, nothing streamed), the CLI in `run_job`.
- Measured on the test clip with Bonsai 27B, the earlier model (thinking off): score 98, 517
  words, her figure kept, no outfit in the shots, ~40 s; thinking on took over 10 minutes and
  heated the GPU to 88 C. Each request thinks at the job's thinking (High by default), with the
  job's `max_tokens` added as room for it (`sections::params_for`).

## Nodes workspace
- `bh3::nodes` is canvas-free: `NodeKind` (Picture with `Aspect`s per `RefRole`, Person / Place /
  Prop / Style `SubjectNode`, `Lora`, Shot = a `RequestSpec` without refs), `Pin` (`Aspect(role)`,
  `Subject`, `Lora`; an output feeds an input of the same pin, Subject and LoRA inputs take many
  wires) and `compile(&Graph)` -> a Builder `RequestSpec` (one ref per picture, role from the wired
  aspects via `main_role`, notes for transfers), its text and `LintContext`, Ref order, problems,
  warnings; Run sends it with `WriteJob::from_spec` like Write. It starts
  at the first `Prompt` (output) node with a Shot wired into it (none: "Nothing to run").
  Refs: the first frame first, then subjects by canvas position (y, x, id), inputs in pin order.
- `gui/nodes_ws.rs` draws it with egui-snarl 0.7 (the egui 0.31 release; `Snarl<NodeKind>` is
  what `nodes.json` stores). Like ComfyUI nothing runs on edits: Run compiles (problems are
  listed), describes `Graph::used_aspects` without text (`JobKind::Describe`, cache per picture +
  role), then submits a `JobKind::Write` itself and streams it into the `NodeKind::Prompt` output
  node (score, History id; restored on failure or cancel). Running / failed nodes get a green /
  red frame (`SnarlViewer::node_frame`). `Aspect::apply` keeps typed text (the model's is offered).
  Open in Write loads the History entry (or an unsaved one) with `write::open_entry`. The
  plain mouse wheel zooms: `App::raw_input_hook` adds Ctrl to wheel events over the canvas.
- New `RefRole`s `Face`, `Hair`, `Body`, `Pose` (r2v only) with their own describe instructions.

## Fixing a pasted prompt
- `WriteJob::fix_of_prompt`: a follow-up on a prompt that is not in History (placeholder
  request, the prompt as the earlier answer, no pictures, no parent); `bh3 fix --file/--stdin`,
  MCP `fix_prompt` `prompt`. The GUI's pasted prompt already went through `fix_job` with no
  `last_sent`; it is checked as an r2v prompt (the only kind since the f2v mode was removed).
- `lint` `prompt-cut-off`: the last section does not end a sentence (`.` `!` `?` `…`, maybe in
  quotes or `</d>`; `N/A` is fine; skipped when notes follow). `writer::fix_from_report` (CLI
  `--from-lint`, GUI Fix from check and Write's automatic fix) asks for the whole prompt again when it finds that,
  `missing-section` or `empty-section`, so the answer is not only the end.

## Fix workspace
- `gui/fix_ws.rs`: `FixState` holds the versions (`Version`: prompt, the fix that made it, the
  parent version, its `LintContext` and report, History id, time, `at_limit`), the source request
  (`prompt_common::SentRequest` with the fixes before v1; `None` for a pasted prompt) and one running
  `FixJob`. A fix on version k: `prompt_common::followup_job(sent_of(k), ...)` where `sent_of` is the
  source with the fixes of k's line (`line_of` follows `parent`), so branches keep only their own
  line. `WriteDone` adds the new version (`writer::lint_context_for` for its facts).
- Ways in: `open_from_write` (`write::handoff`; a prompt that is already a version selects
  it), `open_entries` (History's chain via `parent_id`), paste.
  Way out: Use in Write = `write::show_fixed` (refused while Write is writing). Write sends one
  automatic fix of the check's errors itself; every other fix is made here.
- Show the model ("Show {model}"): `FixState::show` (`ShowState::of(source)`: the request's pictures with a file and
  its video; added ones). The video's stills come from a `ScanVideo` of Fix's own
  (`scan_shown_video`, the request's starts so stills made before are reused; an added video
  lets ffmpeg find the cuts), `video::stills_within` keeps the clip's shots. `start_fix` puts
  `ShowState::shown` into `WriteJob::shown` (`writer::Shown`: label + image; pictures the request
  sends already are skipped). `writer::with_shown` lists them after `SHOWN_LEAD` on the fix's own
  message, pictures first (`images_first`); `locate_messages` does the same for a two-step fix,
  whose second request gets none. Labels: `<Picture N> (role)` and `video::still_label`.
- The prompt view is a read-only `TextEdit` with a layouter (`widgets::prompt_layout`) that
  colours the section names and tags. **Changes**: `diff::word_diff` (words and whitespace,
  common start/end cut, LCS of the rest) between `FixState::compared()` (the chosen version, else
  the parent) and the selected one, cached per pair; `Version::delta` holds the word counts
  against the parent for the timeline.

## Two-step fixes
- `WriteJob::focused` (set by `WriteJob::focused(apply_params)` when `fix_method` is two steps):
  `writer::locate_messages` = `LOCATE_SYSTEM` + one user turn (the prompt in `<<< >>>`, the fix,
  the earlier fixes of the chain, the check's problems not already in the fix); the answer goes
  through `WriteJob::set_edits` (`clean_edits`). Then `build_messages` gives the H3 system prompt
  + `apply_message` (prompt + edits); no pictures, no original request, no conversation.
  `WriteOutcome::edits` keeps the list.
- Runners: the service's `run_job` (phases `FIND_EDITS`, `APPLY_EDITS`; `stream_request` per
  request) and the CLI's `run_job` (`find_edits`). The Fix workspace moves the streamed list into
  `FixJob::plan` on `APPLY_EDITS` and stores it in `Version::edits`.

## Chains of fixes
- A fix of a fix used to send only the original request, the latest prompt and the new fix: when
  a fix came back cut off and the next fix asked for the whole prompt again, Bonsai rebuilt it
  from the original request and the first fix was lost.
- The History `request` of a follow-up now holds every fix of its chain (`split_fixes`; the
  original is empty for a pasted prompt). `followup_of` and the GUI (`SentRequest::fixes`, also
  for a pasted prompt) put them into `FollowUp::previous_request`. `build_messages` keeps only the
  original in the first turn (the cached prefix stays the same) and `fix_message` lists the latest
  four earlier fixes before the new one in the last turn.

## LoRA trigger words
- A LoRA next to H3 only fires on its exact trigger words. `lora::Lora` = name, triggers, hint;
  `RequestSpec::loras` holds copies (History keeps them even when the saved one changes), the
  saved ones are `LoraList` in `config_dir()\loras.json` (GUI LoRAs panel, `bh3 loras`, MCP
  `list_loras` / `loras`).
- Request: one `lora::request_line` per LoRA before the notes; `lora::triggers_in_request` reads
  such lines back, so typed requests and edited text keep their triggers. Both system prompts
  have one rule: copy each quoted phrase exactly into the description.
- A fix adds or removes LoRAs: `lora::change_lines` (removal lines - the exact phrase, only its
  sentence - then a keep line with the triggers that stay, then the request lines of the added
  ones) and `lora::changed_triggers` for the new version's `lora_triggers` (CLI `fix --lora` /
  `--remove-lora`, MCP `loras` / `remove_loras`, the Fix workspace's LoRAs card via
  `start_fix(.., Some(triggers))`). Told to take out a LoRA's "trigger words", Bonsai changed
  "breasts" in every other trigger; phrase + keep line: one sentence changed.
- Check: `LintContext::lora_triggers` (saved with the history entry, kept when a fix flips the
  mode); `lora::find_trigger` matches word for word with any whitespace between words and word
  boundaries at the ends -> `lora-trigger-missing` (error) / `lora-trigger-altered` (case or
  apostrophes, warning). The messages are written as instructions, so `fix --from-lint` sends
  them to the model as they are.

## Threading model (GUI)
UI thread never blocks. `service::spawn` runs a control thread that owns `ServerManager`, polls status
(2 s), GPU (3 s), log (2 s), runs one job at a time on a worker thread with a cancel flag, and sends
`Event`s; it calls `repaint` after sending. Workspaces react in `on_event` (match their own job ids).

## Model server lifecycle (who stops what)
- There is one model server: the launcher always serves on 127.0.0.1:8080 (the configured server URL).
  `ServerManager` uses a server that already answers there, otherwise starts the launcher hidden and
  waits for `/health`; it remembers whether it started the server (`started_by_us`).
- Automatic stops - idle (`auto_stop_idle_minutes`), exit (`stop_on_exit`, on `Command::Shutdown`
  from `on_exit`) and `bh3 ... --stop-after` - only happen when `started_by_us`, and end only our
  launcher's own process tree (`taskkill /F /T /PID <launcher>`).
- Manual Stop / Restart / Free GPU also stop a model server the user started, but only the `llama-server`
  that owns our port. Another program's `llama-server` (another port) is never stopped or killed.
- The idle stop respects other clients: our jobs reset the idle clock, and before stopping, the
  control thread asks llama-server (`/slots`) whether a request is still being processed - the web
  UI, `bh3` or a script using the same server - and then waits instead of stopping mid-answer.

## Saved state and closing (GUI)
- The Write workspace autosaves its page (`write.json`: pictures with roles and descriptions,
  action, length, the last prompt with its check, request and History id) in the config folder,
  atomically through a `.tmp` file, and restores it on the next start (a broken file is kept as
  `write.json.bad`). The old `draft.json` / `motion_draft.json` are no longer read.
- Close confirmation: a close request (window X, File > Quit, Alt+F4) while a job is running or
  `LibraryState::has_unsaved()` is answered with `ViewportCommand::CancelClose` and a dialog that asks
  before the work is lost; only a confirmed close reaches `on_exit` (which sends `Shutdown`).

## UI conventions
- Colours/sizes from `gui/theme.rs` (`Palette`; fonts: bundled Inter 4.1 Regular/SemiBold without
  its private-use characters, `theme::semibold` for titles, Phosphor icons via `egui-phosphor`
  0.9 - regular in every text font, filled as `theme::icon_fill`), building blocks from
  `gui/widgets.rs` (`area_header`, `panel` (a collapsible card), `card_frame`, `prop_row`,
  `enum_buttons` (segmented control), `primary_button`, `score_ring`, `icon_button`, `status_dot`,
  `badge`, `section_label`, `copy_button`, `code_view`, `thin_separator`, `fmt_secs`,
  `icons`).
- Window = sidebar (`gui/topbar.rs`: the app menu behind the logo, one icon + name per workspace,
  Settings at the bottom) | top bar (workspace icon, name and `Workspace::subtitle`; the model's
  power switch and Model menu) / workspace / status bar.
- A workspace = **left tool region** (`SidePanel::left`, fill `Palette::SIDE`), **main editor
  area(s)** (`CentralPanel`, fill `Palette::REGION`, each area starts with an `area_header`),
  **right panel** (`SidePanel::right`, fill `Palette::SIDE`) holding `panel` cards of `prop_row`s.
- 13 pt text, dim labels right-aligned in property rows, blue for selected widgets, the accent
  (violet by default; `AppConfig::ui_style` moves a config of the old look off its default
  orange once) for the active workspace, focused fields and the main action.
- Every action reachable by mouse; important ones also by shortcut (Ctrl+Enter write/send,
  Esc cancel, Ctrl+S save, Ctrl+C copy prompt when not editing). Global ones live in `gui/topbar.rs`:
  Ctrl+1..9 workspaces, Ctrl+PageDown/PageUp next/previous workspace, Ctrl+Plus/Minus/0 zoom (egui's
  own keyboard zoom is turned off; the app's zoom is saved as `ui_scale`, 0.75-2.0).
- Screenshot check: `BH3_SCREENSHOT=out.png BH3_WORKSPACE=write cargo run` saves a PNG after ~45
  frames and exits (`BH3_SETUP=1` shows the setup dialog, `BH3_SETUP=0` hides it).
  `BH3_REVIEW=render.mp4` opens a render in the Review workspace at start (with
  `BH3_SCREENSHOT_FRAMES=260`, so its frames are decoded first). `BH3_WINDOW=1536x800` sets the
  window size (a 1920x1080 laptop at 125 %).

### Workspaces
- **Write** - job first, settings automatic (`gui/write.rs`; the state and the pure logic in
  `gui/write/model.rs`). Inputs only: **pictures** (drop / click; thumbnail, a role chip and
  remove; the role is guessed by `model::guess_roles` - one picture `PersonAndPlace`, else
  `Person`, `Place`, then `SamePerson` - until picked by hand, which is kept; the model's
  description folded under it), **what happens** (one text) and the **length** (6 / 10 / 15 s,
  `config.default_duration` when it is one of them), plus a **Thinking** panel under Length
  (**High | Off**, `config.writer_params.thinking`, the same setting as Settings > Prompt writing >
  Thinking shared with Watch, Nodes, `bh3` and MCP, saved at once; Low / Medium set there are
  named in the panel). `model::request_spec` makes the
  `RequestSpec`: r2v, `StylePreset::Natural`, `CameraPreset::Auto`, no pin, cuts from
  `model::auto_cuts` (0 for "one take" / "continuous" / "single shot", else steps - 1, steps split
  at `;`, " then " and sentence ends, clamped to `lengths::suggested_max_cuts`). One button,
  **Write prompt** (Ctrl+Enter; Cancel / Esc): a `Run` goes Describe (`JobKind::Describe`, cached,
  for each picture without a description for its role; once; `write::page_look`: the default look
  with the page's thinking) -> Write (`WriteJob::from_spec` with `write::page_params`:
  `GenParams::prompt_writer()` - temperature 0.4, 32768 tokens - with only the thinking taken from
  `config.writer_params`; sections on; saved to History) -> Fix (when the check has errors, one follow-up made by
  `writer::fix_from_report` through `prompt_common::followup_job`, `model::auto_fix`), streamed
  into the result with one status line (phase + elapsed). The model is started first when it is off
  and does not start by itself (`prompt_common::needs_start`; auto-start and its VRAM check are
  the service's). Result: the prompt (read-only, selectable, `monospace_prompts`), score badge,
  words, Copy, Save .txt, Fix... (`fix_ws::open_from_write` takes `write::handoff`), History id,
  and the check (`prompt_common::issue_row`, a click selects the line). History's and Nodes' Open
  in Write: `write::open_entry` (`model::page_of_entry`: pictures with a file, their roles - kept
  when not the guess - and descriptions, action, length snapped to 6 / 10 / 15, the prompt and
  its `SentRequest`). Review and Camera take `write::latest_prompt`. A motion prompt from a video
  is the Watch workspace's; a reference video, LoRAs and the rest of the form are Nodes'.
- **Chat** - left: conversations (new, rename, delete; saved in `chats\*.json`). Centre: messages
  (role, collapsible reasoning, copy), input (Enter send, Shift+Enter newline), attach images,
  Stop. Right: system prompt (None / H3 r2v / custom), generation settings, context usage
  bar (prompt tokens / n_ctx), regenerate, clear.
- **Library** - left: items (edited badge). Centre: editor with Save (Ctrl+S), Revert, Reset to
  built-in, Copy, token count (via service when Ready). Right: what the item does, parsed preview
  (templates list, fixes count, checklist items).
- **History** - left: search, mode filter, starred only. Centre: table (star, date, mode, title,
  score, tokens/s). Bottom/right: request + prompt preview, Copy, Open in Write, Export .txt, Delete, Star.
- **Model** (server; `Workspace::Server`, called Bonsai before - `from_name` still takes `bonsai`) - left: Install (folder, change, detected parts with check marks), Launch
  options (auto-start, auto-stop minutes, stop on exit, VRAM busy threshold, context size, mmproj on
  CPU, extra env). Centre: status card (state, model, ftype, ctx, slots, vision, build, uptime, idle /
  auto-stop countdown) with Start / Stop / Restart / Open web UI / Free GPU for ComfyUI; GPU card
  (VRAM bar, temp, util, processes - warn about python.exe/ComfyUI); live log (filter, autoscroll, copy,
  open file).
- **Settings** - UI scale, accent colour, monospace prompts, show reasoning, save history, default
  duration, server URL, default writer/chat generation settings, config folder, reset, About.
- **Setup dialog** (first run / Model > Change folder): three ways - model files on this PC (in place;
  server download when none is known), Download the model (sizes, free space), Bonsai-demo folder
  (detected installs, Browse..., validation list, Use this folder, Import into the app); Skip.
