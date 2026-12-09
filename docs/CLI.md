# bh3 - command line reference

`bh3.exe` is the command line tool of H3 Writer. It writes MiniMax H3 video prompts with
your local model (Qwen4 35B A3B), checks them against the official H3 format and manages the
model server,
like the desktop app, for scripts and LLM agents (Claude Code and others).

- It uses the app's settings, chosen model (or Bonsai-demo folder), library texts and history
  (`%APPDATA%\BonsaiH3Writer`, or the folder in `BH3_CONFIG_DIR`).
- It never asks questions and never waits for typing.
- Results go to **stdout**, progress and notes to **stderr**. With `--json`, stdout is exactly
  one JSON document, also when the command fails.
- Exit codes say what happened (see [Exit codes](#exit-codes)).
- `write`, `fix` and `chat` start the model when it is not running and leave it running; `--stop-after`
  stops it again if that command started it. `bh3 stop` frees the GPU at any time.

A compact guide for LLM agents is in [AGENT_GUIDE.md](AGENT_GUIDE.md) (also `bh3 agent-guide`).

## Contents

- [Quick start](#quick-start)
- [Global options](#global-options)
- [Exit codes](#exit-codes)
- [Server: status, start, stop, restart](#server-status-start-stop-restart)
- [write](#write)
- [describe](#describe)
- [video](#video)
- [describe-video](#describe-video)
- [frame](#frame)
- [fix](#fix)
- [lint](#lint)
- [forms](#forms)
- [loras](#loras)
- [chat](#chat)
- [Library: templates, template, fixes, system-prompt, guide](#library-templates-template-fixes-system-prompt-guide)
- [history](#history)
- [lengths](#lengths)
- [tokens](#tokens)
- [config](#config)
- [install](#install)
- [models](#models)
- [runtime](#runtime)
- [gpu, logs, agent-guide, version](#gpu-logs-agent-guide-version)
- [mcp](#mcp)
- [Request spec files](#request-spec-files)
- [Check codes](#check-codes)
- [Text encoding on Windows](#text-encoding-on-windows)
- [Recipes](#recipes)

## Quick start

```powershell
bh3 status                                   # is the model ready? (exit 0 = yes, 3 = no)
bh3 write --mode r2v --request "Ref 1: a young woman with short black hair in a denim jacket. Ref 2: a rainy neon street at night (place). 6 s, one take: she turns to the camera and smiles."
bh3 fix --last --from-lint                   # let the model fix what the check found
bh3 history show last --field prompt         # the newest prompt again
bh3 stop                                     # free the GPU for ComfyUI
```

`bh3 --help` and `bh3 <command> --help` list every option.

## Global options

These work with every command, before or after its name.

| Option | Meaning |
|---|---|
| `--url <URL>` | The model server address. Default: `server_url` from the config (`http://127.0.0.1:8080`). The launcher always serves on port 8080, so another URL is only useful for a server you run yourself. |
| `--bonsai-dir <DIR>` | Bonsai-demo folder for starting the model. Default: `bonsai_dir` from the config; when none is set, the first usable folder `bh3 install detect` finds. |
| `--json` | Print the result as one JSON document on stdout. A failure prints `{"error": "...", "exit_code": N, "kind": "..."}` instead (and the message on stderr), except for the exits listed under [Exit codes](#exit-codes) that print the normal result. |
| `-q`, `--quiet` | No progress messages on stderr. Warnings and errors are still printed. |

Help and version: `-h` (short help), `--help` (long help with all possible values), `-V` / `--version`.

## Exit codes

| Code | `kind` | Meaning |
|---|---|---|
| 0 | `ok` | success |
| 1 | `failure` | something failed (file not found, entry not found, nothing to fix, ...). `lint` and `write --strict`: the prompt has check errors |
| 2 | `usage` | wrong arguments or unusable input (unknown option, missing value, empty request, bad spec JSON, unknown setting) |
| 3 | `unavailable` | The model is not running and could not be started (no model or Bonsai-demo folder, auto-start off, GPU busy, start failed or timed out) |
| 4 | `generation` | The model answered with an error or an empty answer |
| 130 | `cancelled` | cancelled with Ctrl+C (the request is aborted on the server; a start keeps going) |

The first Ctrl+C while the model starts or writes cancels cleanly; a second Ctrl+C ends `bh3` at once.

With `--json` these non-zero exits print the normal result, not the error object: `status`
(exit 3, `message` says why), `lint` and `write` / `fix --strict` (exit 1, the report shows the
errors), `install show` (exit 1, see `problems`) and an `--out` file that cannot be written
(exit 1: the `write` / `fix` / `chat` result with the problem in `warnings`; the prompt was
written and saved to the history, so do not write it again).

JSON error example (`bh3 --url http://127.0.0.1:9 write ... --no-auto-start --json`, exit 3):

```json
{
  "error": "Qwen4 35B A3B Uncensored is not running at http://127.0.0.1:9 (--no-auto-start). Start it with `bh3 start --wait`.",
  "exit_code": 3,
  "kind": "unavailable"
}
```

## Server: status, start, stop, restart

### status

```text
bh3 status [--json]
```

Server state, the model, the Bonsai-demo folder and the GPU. Exit 0 when the model is ready, 3 otherwise.

```text
Model    Qwen4 35B A3B Uncensored: Ready - http://127.0.0.1:8080
File     Qwen4-35B-A3B-Uncensored-GSQ-RCO-IQ3_XXS-00001-of-00002.gguf (IQ3_XXS - 3.0625 bpw)
Server   context 131072, 1 slot, vision on, build b13056-...
Install  C:\Users\you\AppData\Local\BonsaiH3Writer\runtime\bin\b13056-cuda-13.5 (CUDA, usable, the app's own runtime)
GPU      NVIDIA GeForce RTX 4060 Laptop GPU: 5.7 GB of 8.0 GB used (71%), 49 °C, load 0%
         PID 22240   llama-server.exe (llama.cpp)
```

JSON:

```json
{
  "state": "ready",
  "state_label": "Ready",
  "ready": true,
  "url": "http://127.0.0.1:8080",
  "message": null,
  "llama_server_pids": [22240],
  "install": {
    "root": "C:\\Users\\you\\AppData\\Local\\BonsaiH3Writer\\runtime\\bin\\b13056-cuda-13.5",
    "source": "runtime",
    "usable": true,
    "problems": [],
    "warnings": [],
    "launcher": null,
    "server_exe": "C:\\Users\\you\\AppData\\Local\\BonsaiH3Writer\\runtime\\bin\\b13056-cuda-13.5\\llama-server.exe",
    "backend": "CUDA",
    "model": "C:\\Users\\you\\AppData\\Local\\BonsaiH3Writer\\runtime\\models\\tanarchy--Qwen4-35B-A3B-Uncensored-GSQ-RCO-GGUF\\Qwen4-35B-A3B-Uncensored-GSQ-RCO-IQ3_XXS-00001-of-00002.gguf",
    "models": ["C:\\Users\\you\\AppData\\Local\\BonsaiH3Writer\\runtime\\models\\tanarchy--Qwen4-35B-A3B-Uncensored-GSQ-RCO-GGUF\\Qwen4-35B-A3B-Uncensored-GSQ-RCO-IQ3_XXS-00001-of-00002.gguf"],
    "mmproj": "C:\\Users\\you\\AppData\\Local\\BonsaiH3Writer\\runtime\\models\\tanarchy--Qwen4-35B-A3B-Uncensored-GSQ-RCO-GGUF\\mmproj-Qwen4-35B-A3B-BF16.gguf"
  },
  "props": {
    "model_path": "C:\\Users\\you\\AppData\\Local\\BonsaiH3Writer\\runtime\\models\\tanarchy--Qwen4-35B-A3B-Uncensored-GSQ-RCO-GGUF\\Qwen4-35B-A3B-Uncensored-GSQ-RCO-IQ3_XXS-00001-of-00002.gguf",
    "model_name": "Qwen4-35B-A3B-Uncensored-GSQ-RCO-IQ3_XXS-00001-of-00002.gguf",
    "model_ftype": "IQ3_XXS - 3.0625 bpw",
    "n_ctx": 131072,
    "total_slots": 1,
    "vision": true,
    "build_info": "b13056-..."
  },
  "gpu": {
    "name": "NVIDIA GeForce RTX 4060 Laptop GPU",
    "mem_used_mb": 5830,
    "mem_total_mb": 8188,
    "temp_c": 49,
    "util_pct": 0,
    "processes": [{ "pid": 22240, "name": "llama-server.exe", "mem_mb": 0 }],
    "mem_free_mb": 2358,
    "vram_used_by_others_mb": 0,
    "other_processes": [],
    "vram_busy_mb": 1500,
    "busy": null
  }
}
```

- `state`: `stopped`, `starting`, `loading` (the model loads), `ready`, `stopping` or `failed`.
- `message`: why the model is not ready, e.g. "Nothing answers on ..." or "llama-server.exe is
  running (PID ...) but does not answer ...". `null` when ready.
- `install`: `null` when no model, no folder is set and none was found. `source` is `option`
  (`--bonsai-dir`), `config`, `detected` or `runtime` (the app's own runtime, `runtime.model` set:
  `root` is the server's folder, `launcher` is `null`). A folder that is not a Bonsai-demo folder has
  `usable: false` and the reason in `problems`; for the runtime `problems` names what is missing
  (no llama-server build, a model file not found, the Visual C++ runtime).
- `props`: `null` unless ready. `gpu`: `null` without `nvidia-smi`.
- `gpu.busy`: why a start without `--force` would be refused right now (other programs use more
  than `vram_busy_mb` of VRAM; on Windows the per-process memory is usually unknown, `mem_mb: 0`).

### start

```text
bh3 start [--wait] [--timeout SECS] [--force]
```

Starts the chosen model (the app's own `runtime.model` directly, else the Bonsai-demo folder's
model through its `scripts\start_llama_server.ps1`), hidden, with the
launch options from the config (`ctx_size` as `BONSAI_CTX`, `mmproj_cpu` as
`BONSAI_MMPROJ_CPU=1`); Qwen4 35B A3B starts with its tuned launch at the chosen `ctx_size`
instead (see [models](#models)). The server keeps running after `bh3` exits; its console output goes to
`server.log` (`bh3 logs`).

| Option | Meaning |
|---|---|
| `--wait` | Wait until the model is loaded (Qwen4 35B A3B: about 16-20 s). Exit 3 when the start fails or times out. |
| `--timeout SECS` | How long `--wait` waits. Default: `start_timeout_secs` (300). |
| `--force` | Start even while other programs (ComfyUI's `python.exe`?) use more than `vram_busy_mb` of VRAM. Without it such a start is refused with exit 3 and the programs are named. |

Already running: exit 0 and "Qwen4 35B A3B Uncensored is already running" (the messages name the model in use). Already loading: exit 0 (with `--wait`:
waits for it).

### stop

```text
bh3 stop
```

Stops the model: the `llama-server.exe` that listens on the server URL's port (also one started by
`start_bonsai.bat` or by the app) and a launcher this command started, then waits until the GPU memory
is free. Other llama-server processes (another port, another app) keep running. Exit 0 also when nothing was running.

### restart

```text
bh3 restart [--wait] [--timeout SECS] [--force]
```

`stop` (when something runs), then `start` with the same options.

JSON of `start`, `stop` and `restart`:

```json
{
  "action": "start",
  "state": "ready",
  "state_label": "Ready",
  "ready": true,
  "url": "http://127.0.0.1:8080",
  "started": true,
  "stopped": false,
  "pid": 12345,
  "log": "C:\\Users\\you\\AppData\\Roaming\\BonsaiH3Writer\\server.log",
  "install": "C:\\Users\\you\\AppData\\Local\\BonsaiH3Writer\\runtime\\bin\\b13056-cuda-13.5",
  "message": "Qwen4 35B A3B Uncensored is ready at http://127.0.0.1:8080 (18 s)."
}
```

`started` / `stopped` say what this command did; `pid`, `log` and `install` are `null` when
nothing was started.

## write

```text
bh3 write [--mode r2v] (--request TEXT | --request-file FILE | --spec-file FILE | --stdin) [options]
```

Sends the request to the model with the r2v system prompt, cleans the answer (code fences,
lead-ins, markdown headings, trailing notes), checks it and saves it to the history.

**Input** (exactly one):

| Option | Meaning |
|---|---|
| `--request TEXT` | the request in plain words |
| `--request-file FILE` | the request from a text file (UTF-8, or UTF-16 with BOM) |
| `--spec-file FILE` | a request form as JSON, see [Request spec files](#request-spec-files); it also gives the mode and the check facts |
| `--stdin` | the request from stdin |
| `--mode r2v` | the prompt kind: r2v (reference-to-video), the only one and the default. The first-frame mode was removed on 2026-11-16: `--mode f2v` (also `i2va`, `fl2va`) is a usage error (exit 2), and so is a spec file with `"mode": "f2v"` or a `last_frame` picture |
| `--image PATH` | a picture for the model's vision input, repeatable, in Ref order. Costs ~1,100 tokens and ~18 s per picture with every prompt on the laptop; describing it once with [`bh3 describe`](#describe) and putting the text into the request is cheaper |
| `--describe` | with `--spec-file`: the model first describes the form's pictures that have no description (see [describe](#describe)); with `--video` also the video's shots |
| `--video FILE` | a reference video (`<Video 1>`): ffmpeg finds its shots and their cut times, which go into the request (a typed one gets the lines of [video](#video) at its end; a spec file's `video` is set); the role comes from `--video-role` [default: `motion`] |
| `--one-call` | a motion request with a reference video is written **section by section** (setting `video_sections`, on by default): the model writes subject_definitions, then each `[Shot N]` alone with its notes, cut and LoRA phrase, then the soundscape; the app writes the summary, the retention lines, the style sentence, `non_diegetic_music: N/A`, the cut times and the labels' brackets. `--one-call` writes the whole prompt in one request instead. Other roles, dialogue and fixes always use one request |

Write the request like the templates (`bh3 templates`): one line per picture (`Ref 1: ...`), the
length and cuts (`6 s, one take: ...`), the action, camera and
style, dialogue in quotes.

**Check facts.** The checker needs a few facts about the clip. For a text request they are read
from the request; these options override them:

| Option | Read from the request | Checks that use it |
|---|---|---|
| `--duration SECONDS` | the first length (`6 s`, `<6> s`, `10-second`, `15s`) | shot times inside the real length |
| `--refs N` | the highest `Ref N` / `Picture N` | `<Picture N>` numbers, unused pictures |
| `--pinned[=BOOL]` | `Ref 1 is the first frame` (off when not mentioned) | keyframe tags and first-frame lines |
| `--lora NAME` | the quoted triggers of `LoRA ... trigger words ...: "..."` lines | the LoRA triggers word for word ([loras](#loras)) |
| `--trigger TEXT` | (same) | the same, for one phrase without a saved LoRA |
| `--video-role motion\|recreate\|camera` | a `Video 1:` line (its role) | the reference video's person rules (`video-person-*`, `video-subject-missing`) |
| `--video-cuts TIMES` | the `Shot N (cut at MM:SS.mmm)` lines | one `[Shot N]` per shot of the video at its cut (`video-shot-count`, `video-cut-time`); seconds or `MM:SS.mmm`, separated by commas or spaces, 0 added |

`--pinned` alone means true; write `--pinned=false` to say it is off (also `yes`/`no`, `1`/`0`).
`--lora` and
`--trigger` are repeatable and add to the triggers the request already names; on `write` they
also add their `LoRA ...` line to the request (a spec file gets the LoRA in its `loras`). A spec file gives
all facts exactly. `lint_context` in the JSON shows the facts that were used.

The request is read the way the templates write it, so other numbers can be misread (an age
such as `in her 20s`, `3 sisters`). Scripts and agents should pass `--duration`, `--refs`,
and `--pinned` explicitly when a request text is ambiguous, and check
`lint_context` with `--dry-run` first.

**Generation** (defaults: `writer.*` in the config - thinking high, temperature 0.4, max tokens
32768, top-p 0.95, top-k 20, min-p 0.05, random seed):

| Option | Meaning |
|---|---|
| `--thinking off\|low\|medium\|high` | The model's reasoning: low, medium and high send `reasoning_effort` `low`, `high` and `xhigh` (what Qwen4's template takes). **High** is the default: with Qwen4 35B A3B it wrote the best prompts of the tests (four scenarios through `--spec-file --describe`: all scored 100, 5.5-18 minutes and 3,000-8,800 tokens each). **Off** is much faster but less careful. Aliases: `none`, `xhigh`, `max`. |
| `--temperature T` | 0-2 |
| `--max-tokens N` | new tokens, reasoning included |
| `--top-p P`, `--top-k K`, `--min-p P` | sampling |
| `--seed N` | fixed seed for repeatable answers |

**Result:**

| Option | Meaning |
|---|---|
| `--no-history` | do not save the prompt (then `bh3 fix --last` fixes an older prompt, not this one) |
| `--strict` | exit 1 when the check finds errors (the prompt is printed anyway) |
| `--dry-run` | print what would be sent (request, check facts, settings) and exit 0; the model is not used |

**Server and output:**

| Option | Meaning |
|---|---|
| `--no-auto-start` | exit 3 instead of starting the model. Also off when `auto_start` is false in the config |
| `--timeout SECS` | how long to wait for a start (default `start_timeout_secs`, 300) |
| `--stop-after` | stop the model afterwards **if this command started it**, also after a failure (frees the GPU for ComfyUI). A the model that was already running is left alone |
| `--stream` | print the reasoning and the raw answer to stderr while the model writes |
| `--out FILE` | also save the prompt to FILE: UTF-8 with BOM and CRLF, like Save .txt in the app (exit 1 when it cannot be written) |
| `--copy` | also copy the prompt to the clipboard (a failure is only a warning) |

When the model is not ready, `write` waits for a server that is loading, or starts one (not forced:
it refuses while other programs hold the GPU memory and tells you about `bh3 start --force`).

**Output.** Plain: the prompt on stdout; progress, speed and the check summary on stderr:

```text
Writing an r2v prompt (6 s = 6.58 s real, 2 pictures; thinking high, temperature 0.4)...
note: thinking high: Full reasoning (xhigh), the default. Best prompts in the test; 5-18 min each.
Qwen4 35B A3B is writing...
Done in 435.1 s: 1300 new + 672 cached prompt tokens, 5480 generated at 12.7 tok/s.
Check: score 92 - 0 errors, 1 warning, 0 info (r2v, 6 s, 2 pictures)
  warning description-short (line 12): detailed_description has 157 words; aim for 350-500
Saved to the history as 20261028-121637-817. To fix what the check found: bh3 fix --id 20261028-121637-817 --from-lint
```

JSON (`--json`): the fields of the written result, the mode and what the run did:

```json
{
  "mode": "r2v",
  "prompt": "subject_definitions:\n<Subject 1> is the woman in <Picture 1>, ...",
  "reasoning": "The request gives two pictures: ...",
  "lint": {
    "mode": "r2v",
    "ok": true,
    "score": 92,
    "word_count": 327,
    "description_words": 157,
    "shots": [{ "number": 1, "time_s": null, "words": 157 }],
    "issues": [
      {
        "severity": "warning",
        "code": "description-short",
        "message": "detailed_description has 157 words; aim for 350-500",
        "line": 12
      }
    ],
    "errors": 0,
    "warnings": 1,
    "infos": 0
  },
  "lint_context": {
    "mode": "r2v",
    "duration_s": 6.0,
    "ref_count": 2,
    "first_frame_pinned": false
  },
  "result": {
    "content": "subject_definitions:\n...",
    "reasoning": "The request gives two pictures: ...",
    "finish_reason": "stop",
    "timings": {
      "prompt_n": 1300,
      "cache_n": 672,
      "prompt_ms": 3299.6,
      "prompt_per_second": 393.99,
      "predicted_n": 5480,
      "predicted_ms": 431496.06,
      "predicted_per_second": 12.7
    },
    "usage": { "prompt_tokens": 1972, "completion_tokens": 5480, "total_tokens": 7452, "cached_tokens": 672 },
    "elapsed_ms": 435100,
    "cancelled": false
  },
  "history_id": "20261028-121637-817",
  "parent_id": null,
  "started_server": false,
  "stopped_server": false,
  "out_file": null,
  "copied": false,
  "warnings": []
}
```

- `prompt`: the cleaned prompt, ready for ComfyUI. `result.content` is the model's raw answer.
- `lint`: the check report (`ok` = no errors; score = 100 - 25 per error - 8 per warning - 2 per
  info). See [Check codes](#check-codes).
- `history_id`: `null` with `--no-history` (or when saving failed: then `warnings` says so).
- `parent_id`: the fixed entry (`fix` only).
- `started_server` / `stopped_server`: this command started / stopped the model.
- `warnings`: problems that did not stop the command (token limit reached, clipboard, a failed
  stop, `--out` failed).

`--dry-run --json`:

```json
{
  "mode": "r2v",
  "request": "Ref 1: a young woman in a red coat. ...",
  "parent_id": null,
  "lint_context": { "mode": "r2v", "duration_s": 6.0, "ref_count": 2, "first_frame_pinned": false },
  "params": { "thinking": "high", "temperature": 0.4, "top_p": 0.95, "top_k": 20, "min_p": 0.05, "max_tokens": 32768, "seed": null, "stream": true },
  "images": 0,
  "messages": 2,
  "save_history": true
}
```

## describe

```text
bh3 describe <IMAGE> [--role ROLE] [--no-cache] [--thinking LEVEL] [--temperature T] [--max-tokens N] [options]
```

The model looks at one picture with its vision input (the server needs its `*mmproj*.gguf`) and
writes **one compact paragraph** of what it shows for the picture's role, in the plain visual words
the requests use. Use it as the Ref's description: the prompt is then written from text, which is
faster and cache-friendly (a picture sent with every prompt costs ~1,100 tokens and ~18 s each
time). It is what the app does when you pick a picture for a reference.

| Option | Meaning |
|---|---|
| `IMAGE` | the picture: png, jpg, webp, gif or bmp (bigger than 1024 px: scaled down before sending) |
| `--role ROLE` | what the picture gives the video, and so what is described [default: `person`]: `person` / `same-person` (age range, face, hair, skin, build, clothing with colours and materials, accessories, pose), `face` (only the face: age range, eyes, lips, skin, makeup, expression), `hair` (only the hairstyle), `body` (only the build), `pose` (only the pose, in fixed lines: body position, turn, head and gaze, each hand, legs, expression; not who it is), `place` (setting, light, time of day, key objects, colours, mood; no people), `person-and-place`, `outfit` (the garments only), `prop` (the object only), `style` (colour grade, light, lens and film look; not the content), `first-frame` / `keyframe` (exactly what the frame shows: who, framing, camera angle, setting, then the pose), `storyboard`. Also accepted: `background`, `object`, `look`, `identity`, `figure`, `first`, `last` (a keyframe), and `_` instead of `-` |
| `--no-cache` | ask the model again even when this picture and role were described before |
| `--thinking LEVEL` | `high` (default), `medium`, `low` or `off`: how much the model reasons before it describes, with 8,000 / 5,000 / 3,000 / no more tokens for it; `off` is much faster |
| `--temperature T` | 0-2 [default: 0.2] |
| `--max-tokens N` | most new tokens, thinking included, 64-16384 [default: 340, plus the thinking room] |
| `--no-auto-start`, `--timeout`, `--stop-after`, `--stream`, `--out`, `--copy` | as for `write` |

- Settings of the request: thinking high (`xhigh`), temperature 0.2, at most 340 new tokens plus
  8,000 of thinking room; a fixed system prompt (cached by llama-server), the role's instruction
  and the picture. A description made with other thinking or temperature is cached apart: the
  default's cache key ends in `-high-t0.20`, while descriptions made with thinking off (the default
  before 2026-12-08) keep their untagged key and are still found with `--thinking off`.
- **The pose is a question of its own:** for `person`, `same-person`, `person-and-place`,
  `first-frame` and `keyframe` the description leaves the pose out, and a second request (the same
  conversation, so llama-server reuses the picture: about 4 s) asks for it in fixed lines - body
  position (standing, standing bent forward, sitting, kneeling, crouching, lying, walking), which
  way the chest and hips face, head and gaze, each hand, legs, expression - told apart by where the
  weight rests. The answer ends the description as one sentence: "Pose: standing bent forward,
  facing the camera; head: tilted slightly down, eyes looking at the camera; right hand: resting
  on the right thigh; ...". A `pose` picture is that question alone; a frame with no one in it
  gets no pose. In a prompt request only a frame's and a pose picture's pose is used (a person's
  picture gives the look, not the photo's pose).
- **A close-up of the head:** for `person`, `same-person` and `person-and-place` the model then
  gives the box of the face (`410 90 560 260`, thousandths of the picture), the face with a little
  room around it (hair, headband, ears, chin; no shoulders or arms) is cut from the picture at its
  own resolution and enlarged to about 1 megapixel, and the model is asked about it on its own, in
  fixed lines: hair, bangs, eyes, lips, what is on the head, earrings, skin ("unclear" when too
  small to tell: that line is left out). The description is then written again with those facts
  (kept only when it has 70% to 150% of the first one's words). The necklace comes from the whole
  picture. No face, or a picture that is a close-up already: no close-up. About 15 s more with
  Bonsai 27B, the app's earlier model, all on the GPU (about 30 s for a person in all).
- The answer is cleaned: quotes, markdown, list marks and lead-ins such as "This image shows" are
  removed, so it starts with the subject ("a young woman in her twenties with ..."). A paragraph
  cut at the token limit loses its unfinished last sentence (a warning says so).
- **Cache:** `<config folder>\descriptions\<sha256 of the file>-<role>-<asked>.json`
  (`{"description", "model", "created"}`; `asked`: 8 hex digits of the texts the model gets for the
  role). The same picture (same bytes, any file name) and role is answered from it at once,
  without the model; another role, or a changed instruction after an update, is described again.
- A server without a vision projector is exit 1: "this model has no vision projector (mmproj),
  so it cannot see pictures - describe the picture in words". The model not running and not started:
  exit 3. A missing file or one that is not a picture: exit 2.

The description goes to stdout. With `--json`:

```json
{
  "path": "D:\\refs\\cafe.jpg",
  "role": "place",
  "description": "an empty corner cafe with tall windows, light oak tables, rattan chairs and a white marble counter; soft morning daylight, warm beige and green tones, a calm quiet mood.",
  "cached": false,
  "model": "Qwen4-35B-A3B-Uncensored-GSQ-RCO-IQ3_XXS-00001-of-00002.gguf",
  "created": "2026-10-28 14:03:12",
  "elapsed_ms": 20950,
  "timings": { "prompt_n": 1210, "cache_n": 0, "predicted_n": 64, "predicted_per_second": 14.1 },
  "finish_reason": "stop",
  "started_server": false,
  "stopped_server": false,
  "out_file": null,
  "copied": false,
  "warnings": []
}
```

`cached: true` has `elapsed_ms: 0`, no `timings` and `finish_reason: "cache"`.

**In a request form:** `bh3 write --spec-file form.json --describe` first describes every used ref
that has an `image_path`, an empty `description` and `send_image` off (cache first, one model
request per new picture), then writes the prompt from the filled-in form. With `--dry-run` only
cached descriptions are filled in. `--describe` needs `--spec-file`.

## video

```text
bh3 video <VIDEO> [--role motion|recreate|camera] [--cuts TIMES] [--threshold T] [--describe] [--no-cache]
          [--ffmpeg FILE] [options]
```

A reference video for an r2v prompt (`<Video 1>`). **ffmpeg** decodes every frame small and its
shots are found (`video::CutFinder`): a frame starts a shot when none of the 4 frames before it
looks like any of the 4 after it (most of the brightness taken out, so light flashes are no
cuts), by far more than the shot's own motion; `--threshold` [default 0.3] scales that (lower
finds more), and of two cuts under 0.5 s apart the stronger stays. Each shot becomes **one still of three frames** in time
order (side by side for a portrait video, stacked for a landscape one) in
`<config folder>\video_frames\<key>\`, next to three single frames (start, middle, end, 768 px)
and the middle frame at 1024 px. With `--describe` the model describes every shot once for the role
(cached like pictures, ~35 s each): it picks the framing from fixed choices for the middle frame
(shot size, facing, camera height) and for the three frames (a size change is a pull-back or
push-in), and the app puts it in words in front of the movement the model writes from the still -
*"Medium shot from the thighs up, facing the camera, eye level; the camera pulls back to a wide
full-body shot. The woman ..."*. For `recreate` it also describes the person once.

| Option | Meaning |
|---|---|
| `VIDEO` | the video (mp4, mov, webm ...: anything ffmpeg reads) |
| `--role ROLE` | what the video gives [default: `motion`]: `motion` - another person's video gives the shots, cuts, camera, movement and body physics, the person comes from the pictures and never appears (stills described as framing, camera and movement, not her looks); `recreate` - the person in the video is the subject (stills: framing, camera, action, place; the person once); `camera` - only the cut times and camera moves (stills: the camera only). Also `same-person`, `camera-only` |
| `--cuts TIMES` | use these shot starts instead of finding the cuts: seconds or `MM:SS.mmm` (`"3.04, 4.61"`; 0 is added) |
| `--threshold T` | 0.05-0.95; lower finds more cuts (two shots of similar brightness may need 0.2) |
| `--describe` | The model describes every shot without text |
| `--no-cache` | ask the model again even for stills described before |
| `--ffmpeg FILE` | ffmpeg.exe [default: the `ffmpeg_path` setting, `BH3_FFMPEG`, the PATH, WinGet's links, `C:\ffmpeg\bin`] |
| `--no-auto-start`, `--timeout`, `--stop-after`, `--stream` | as for `write` (only with `--describe`) |

```text
dance.mp4: 11.75 s, 896x1344, 29.97 fps - 6 shots (Motion from another person; clips up to 11 s fit it)
Shot 1  00:00.000  a close medium shot from chest height at a three-quarter front angle; the woman sways ...
Shot 2  00:03.036  a close frontal shot; she holds both hands behind her head, then the camera pulls back ...
```

With `--json`: `video` (the object for a spec file's `video` field: `role`, `path`, `length_s`,
`person`, `shots[]` with `start_s` and `description`), `fps`, `width`, `height`,
`suggested_duration` (the longest requested clip whose real H3 length fits the video: 11.75 s ->
11, real 11.54 s), `stills`, `person_frame`, `started_server`, `stopped_server`, `warnings`.
No ffmpeg: exit 1 with how to get one. A missing video: exit 2.

**In a request.** `bh3 write --video FILE` does the same and adds to the request:

```text
Video 1: motion reference - another person, who never appears in the clip. Copy only its shots, cuts, camera moves, body movement, timing and body physics; the person in Video 1, their looks, clothes and place are not used.
Video 1 shots (one [Shot N] for each, opening at its cut time):
Shot 1: a close medium shot ...
Shot 2 (cut at 00:03.036): a close frontal shot ...
```

(`recreate`: `Video 1: the person and place to recreate - <person>. Recreate Video 1 shot for
shot ...`; `camera`: `Video 1: camera reference only. ...`). The form's shot line then says `11 s
(real length 11.54 s), 5 cuts as in Video 1: ...`; shots that start after the clip's real length
are left out (with a note). The check facts come from these lines: `--video-role` and
`--video-cuts` override them. The system prompt has the official forms for it:
`[reference generation]`, a `<Video 1> (shots, cuts, camera moves and movement): weak_reference -
...` retention line, and for `motion` the person only from the pictures.

ComfyUI: H3 reads every frame of the video as 1/24 s - give it a 24 fps copy, sized down.

## describe-video

```text
bh3 describe-video <VIDEO> [--fps 1-8] [--per-sheet 4|6|9] [--thinking LEVEL] [--again] [--sheets-only] [--ffmpeg FILE] [options]
```

Describes a video the way Claude watches one (the app's **Describe** page): frames every 1/fps
seconds on contact sheets (the time printed on each frame), one sheet a request in order with
the notes on the sheet before (a request whose thinking uses the whole limit without an answer is
asked once more), then the description from all the notes, with the headings Summary, Shots
(when it has cuts), Timeline, Subjects, Camera and Place. Thinking xhigh: a minute or more a
request.

The video's cuts are the saved ones of Watch and Convert, else found with ffmpeg and saved for
them. The video is split at them first: every sheet shows one shot, and each request names its
shot. Every sheet is full: a shot gets the sheets its frames at `--fps` need, filled with that many
frames evenly spaced from its first frame to its last (so `--fps` is the least rate and the frame
right before a cut is always on a sheet). `--json` gives each sheet's `shot`.

| Option | Meaning |
|---|---|
| `VIDEO` | the video (anything ffmpeg reads) |
| `--fps N` | frames a second on the sheets, 1 to 8 [default: the video's last, else the Describe page's, else 2] |
| `--thinking LEVEL` | thinking for each sheet's notes: `off`, `low`, `medium` (High in the app), `high` (xhigh) [default: the Describe page's, else high]; the description always thinks high |
| `--per-sheet N` | frames on one sheet: 4 (2x2), 6 (3x2 portrait, 2x3 landscape) or 9 (3x3) [default: as `--fps`, else 6] |
| `--again` | drop the saved notes and description of this video and start over |
| `--sheets-only` | only make the sheets and print their paths (no model) |
| `--ffmpeg FILE` | ffmpeg.exe [default: the `ffmpeg_path` setting, `BH3_FFMPEG`, the PATH] |
| `--no-auto-start`, `--timeout`, `--stop-after`, `--stream`, `--out`, `--copy` | as for `write` |

Every answer is saved per video, frame rate and frames per sheet as it comes
(`<config folder>\video_describe\<key>-<fps>fps.json`, `-<n>a-sheet` added when not 6; shared with
the app), so running it again goes on where it stopped. Prints the description; with `--json`:
`description`, `cuts` (seconds), `sheets[]` (`path`, `shot`, `start_s`, `end_s`, `notes`, `thinking`, `took_s`),
`started_server`, `stopped_server`, `warnings`.

## frame

```text
bh3 frame <VIDEO>... [--at last|first|TIME|fN] [--out DIR] [--ffmpeg FILE]
```

Saves one frame of each video as a PNG at the video's full size (turned upright like a player
shows it) - e.g. the last frame of a render to start the next clip from. Each picture is named
after its video and the frame, and one of the same name is replaced:

| `--at` | Frame | Saved as |
|---|---|---|
| `last` (default), `end` | the final frame | `clip_last.png` |
| `first`, `start` | the first frame | `clip_first.png` |
| `3.04`, `3.04s`, `00:03.040` | the frame shown at that time | `clip_3.040s.png` |
| `f120`, `#120`, `frame120` | frame 120, counted from 1 | `clip_frame120.png` |

| Option | Meaning |
|---|---|
| `VIDEO...` | one or more videos (mp4, mov, webm ...: anything ffmpeg reads) |
| `--at FRAME` | which frame (table above) |
| `--out DIR` | the folder [default: the Convert page's save folder - the `convert_dir` setting, else ComfyUI's input folder - else each video's own folder] |
| `--ffmpeg FILE` | ffmpeg.exe [default: the `ffmpeg_path` setting, `BH3_FFMPEG`, the PATH] |

Prints each saved picture's path. With `--json`: one object per video with `video`, `frame` (the
picture, or `null`) and `error` (or `null`). A time after the video's end, a frame number past its
last frame or a missing video is an error for that video; the others are still saved, and the exit
code is 1.

## fix

```text
bh3 fix (--id ID | --last | --file FILE | --stdin [--mode r2v]) (--fix TEXT | --from-lint | --lora NAME | --remove-lora NAME) [options]
```

Sends a follow-up fix for a saved prompt: the model gets the same system prompt, the entry's request,
its prompt and then the fix (with the earlier fixes of its chain, and the instruction to carry
the fix through the whole prompt), so the cached system prompt is reused. The result is saved as
a new history entry whose `parent_id` is the fixed one.

A fix goes **in two steps** by default (`fix_method`): two requests, each in a fresh context
without the request the prompt came from (which would pull the answer back: a man made into a
boy kept the man's beard). Step 1 sends only the prompt, the fix, the fixes before it and the
problems the check finds, and the model lists every place to change; step 2 sends the prompt and
that list under the H3 system prompt, and the model writes it. stderr shows the list; `--json`
has it as `edits`. **One step** (`--one-step`) sends the fix after the entry's request and
prompt in one conversation. Thinking: `fix_steps_thinking` for two steps and `fix_thinking` for
one, both `high` (`xhigh`) by default; `fix_max_tokens` (32768, per request, reasoning included)
for both. `--thinking` and `--max-tokens` override them for one fix. Measured earlier with "Change
the man into a boy of about ten" (8 GB laptop, Bonsai 27B, the app's earlier model, at most 8,000
tokens per request; fixes with Qwen4 at High were not timed):

| Way | Thinking | Time | Result |
|---|---|---|---|
| Two steps | Off | 47 s | every place changed - even "the lines around his eyes" |
| Two steps | Low / High | ~5 min | step 1 thought until it ran out of 8,000 tokens and listed nothing |
| Two steps | Medium | 4.7 min | every place changed |
| One step | Off | 26 s | beard gone, but broad shoulders, deep voice and grey-streaked hair kept |
| One step | Low | 64 s | a boy everywhere: small frame, short dark hair, small footsteps |
| One step | High | 5 min | thought 4,000+ words, cut off at 8,000 tokens, grey-streaked hair kept |

| Option | Meaning |
|---|---|
| `--id ID` / `--last` | the entry to fix (`bh3 history list`); `--last` is the newest |
| `--file FILE` / `--stdin` | fix this prompt instead of a saved one (see [Fixing a pasted prompt](#fixing-a-pasted-prompt)) |
| `--mode r2v` | kind of the `--file` / `--stdin` prompt: r2v, the only one [default: r2v] |
| `--fix TEXT` | what to change. Tested texts: `bh3 fixes` (fill their `<...>` parts) |
| `--from-lint` | check the saved prompt again and send its errors and warnings as the fix ("Fix these problems and keep everything else the same: - ..."). Exit 1 when the check finds nothing to fix |
| `--two-steps` / `--one-step` | how to send the fix [default: the `fix_method` setting, two steps] |
| `--lora NAME` | add a saved LoRA, repeatable (alone, or with `--fix` / `--from-lint`): its `LoRA ... trigger words ...` line goes into the fix and the new prompt is checked for its triggers |
| `--remove-lora NAME` | take a LoRA out, repeatable (alone or with the others): a saved LoRA's name or one trigger phrase. The fix asks the model to find the exact phrase and rewrite only the sentence that holds it, and names the triggers of the LoRAs that stay word for word; the new prompt is no longer checked for the removed ones |

LoRAs: `bh3 fix --last --lora "Slop bounce"` adds one, `bh3 fix --last --remove-lora "Slop bounce"`
takes it out again. Tested on a 6-shot motion prompt (Bonsai 27B, two steps, thinking off, ~60 s each):
adding both jiggle LoRAs put their triggers into every shot (+58 words, score 98); removing one
changed one sentence and kept the other LoRA's six triggers. For a request with a reference
video's shots (`--video` or a form with a video), `--lora` on `write` also adds the line that
gives each shot one trigger phrase in turn (`Per shot, put its LoRA phrase ...: Shot 1 "..."; Shot
2 "..."`), made again from every trigger of the request. Told to take out a LoRA's "trigger
words", the model (Bonsai 27B then) had changed "breasts" to "chest" in every other trigger: the fix now speaks of the
whole phrase and lists what stays.

The check facts are the ones the entry was checked with (saved with it; for older entries its
form, or its request read as in `write`; an entry saved with the removed f2v mode is read as
r2v); `--duration`, `--refs` and `--pinned` override them, and after "Make it 10 s ..." the new length is taken from the fix. The pictures a
form sent to the model's vision input are sent again; one that cannot be read any more is a
warning, and the fix goes without the pictures. All generation, result and server options of
`write` work the same, `--dry-run` included (it prints the fix text that would be sent). The JSON
is the same as for `write`, with `parent_id` set. The entry's LoRA triggers stay checked;
`--lora` / `--trigger` add more (with `--fix`, their `LoRA ...` lines are added to the fix).

```powershell
bh3 fix --last --fix "Make the detailed_description longer (about 350 words): add light, fabric, hair movement, small gestures and the camera." --json
bh3 fix --id 20261028-121637-817 --from-lint --dry-run
```

If an answer goes badly wrong, write it again instead of piling up fixes: every fix adds the
previous prompt to the conversation.

### Fixing a pasted prompt

`--file FILE` or `--stdin` fixes a prompt that is not in History: one from another chat, an
edited one, or one that is cut off (copied in part, or an answer that hit `--max-tokens`).
The model gets the r2v system prompt, the prompt as its earlier answer and the fix; there are no
pictures and no `parent_id`. The check knows only the facts you give (`--duration`, `--refs`,
`--pinned`, `--lora`, `--trigger`); unknown facts skip their checks.

With `--from-lint`, a prompt that stops mid-sentence (`prompt-cut-off`) or misses a section is
asked for again whole: "This prompt is incomplete. Write the whole prompt again from the start,
complete, fix these problems and keep everything else the same: - the prompt stops mid-sentence
at the end of `detailed_description:` (...) - the section `overall_soundscape:` is missing:
write it ...". The answer is saved to History like any fix.

```powershell
bh3 fix --file cut.txt --from-lint --duration 6 --refs 2 --json
Get-Clipboard | bh3 fix --stdin --fix "Finish the last shot: she sits down and smiles."
```

## lint

```text
bh3 lint [--mode r2v] [--file FILE] [--duration N] [--refs N] [--pinned[=BOOL]]
         [--lora NAME]... [--trigger TEXT]... [--video-role ROLE] [--video-cuts TIMES] [--json]
```

Checks a prompt against the official H3 format: sections and their order, task tags, picture
numbers, retention lines, shot timestamps against the real clip length, dialogue tags and description length. Exit 0 when there are no errors, 1 when there are.

- Without `--file` the prompt is read from stdin (a terminal or empty stdin is a usage error).
- Every prompt is checked as r2v; text of the removed first-frame format (an I2VA / FL2VA line,
  `integrated_multimodal_description`) is the error `f2v-words-in-r2v`.
- The check facts are only what you pass: unknown facts skip their checks.
- A motion transfer prompt: `--video-role motion --video-cuts "3.04, 4.6, 6.37"` checks one
  `[Shot N]` per shot of the video at its cut and the person rules (see `video-*` below).

```text
r2v prompt: score 0 - 5 errors, 1 warning, 2 info (r2v, 15 s, 2 pictures)
231 words, description 87 words, 4 shots: [Shot 1], [Shot 2] at 5.000 s, [Shot 3] at 10.000 s, [Shot 4] at 13.000 s
  error markdown-headings: section headings are written in markdown (line 1): write each one as `subject_definitions:` on its own line, ...
  error single-take-with-shots (line 8): "single continuous take" but the description has 4 shots: ...
  error shot-time-format (line 19): [Shot 2] opens with "Around 00:05.000"; write "[Shot 2] At 00:05.000, ..."
  warning description-short (line 15): detailed_description has 87 words; aim for 350-500
  info unused-subject (line 1): <Subject 2> is defined but never appears in detailed_description
Not ready: fix the errors before rendering.
```

JSON: the check report with counts and the facts used:

```json
{
  "mode": "r2v",
  "ok": false,
  "score": 0,
  "word_count": 231,
  "description_words": 87,
  "shots": [{ "number": 1, "time_s": null, "words": 25 }, { "number": 2, "time_s": 5.0, "words": 18 }],
  "issues": [
    { "severity": "error", "code": "shot-time-format", "message": "[Shot 2] opens with \"Around 00:05.000\"; write \"[Shot 2] At 00:05.000, ...\"", "line": 19 }
  ],
  "errors": 5,
  "warnings": 1,
  "infos": 2,
  "context": { "mode": "r2v", "duration_s": 15.0, "ref_count": 2, "first_frame_pinned": null }
}
```

Issues are sorted errors first, then by line. `line` is 1-based or `null`.

## forms

```text
bh3 forms [--file FILE] [--clip-seconds 3..10] [--lora NAME]... [--out DIR]
          [--duration SECONDS] [--picture NAME]... [--video NAME]
```

A motion prompt (with `[Shot N]` lines) in the forms a render can use:

- **without the video** - for a picture-only r2v workflow: the same subjects, shots and cut times;
  the "someone else" sentence, "that follow the cuts ... of <Video 1>" and the `<Video 1>`
  retention line go;
- **one single take per cut** - every shot as its own clip of `--clip-seconds` (default 5): no
  cut time, "in one continuous take", the person named at the first mention, and a last sentence
  that the move is made once at natural speed and then held. The `--lora` triggers a shot lacks
  are added to the hold, so every clip is checked for all of them.

Without `--out` it prints the forms (`--json`: `without_video`, `clips`, `clip_seconds`). With
`--out DIR` it writes a prompt set into the new folder: `1 - with video.txt`, `2 - without
video.txt`, `3 - one clip per cut\cut N - S s.txt` and a `README.txt` that says how to render each
(`--duration`, `--picture` and `--video` go into the README). A folder that holds files is refused.

```text
bh3 forms --file motion.txt --lora "Breastplay jiggle" --lora "Slop bounce" --out "D:\sets\white top"
```

## loras

```text
bh3 loras list                                            # the saved LoRAs and their trigger words
bh3 loras show <NAME>                                     # one LoRA and the request line it adds
bh3 loras add <NAME> --trigger TEXT [--trigger TEXT]... [--hint TEXT]   # save (replaces the same name)
bh3 loras remove <NAME>
bh3 loras path                                            # where loras.json is
bh3 loras found                                           # the LoRA files in ComfyUI's folders, their saved LoRA and the triggers their files name
bh3 loras triggers [--file PATH]                          # the trigger phrases in a description (a Civitai page), from a file or stdin
```

`loras found` looks in ComfyUI's LoRA folders: Comfy Desktop's model paths
(`%APPDATA%\Comfy Desktop\instance-model-paths\*.yaml`) and installs, `extra_model_paths.yaml`,
the `models\loras` above ffmpeg's path, and `lora_dirs` in the settings. For each file it prints the
saved LoRA that belongs to it, or the trigger words the file's metadata (`modelspec.trigger_phrase`,
a short `ss_tag_frequency`) or a Civitai sidecar (`.civitai.info`, `.metadata.json`, `.json`) names,
or "no trigger words yet".

`loras triggers` reads trigger phrases out of a pasted description: `Trigger words: ...` lines and
the short lines under a `Trigger Words` heading, quoted phrases, template sentences with a
placeholder (`The woman <insert action here>, causing her breasts to jiggle side to side/bounce up
and down` gives `causing her breasts to jiggle side to side` and `causing her breasts to bounce up
and down`) and `a/b` choices.

```powershell
Get-Clipboard | bh3 loras triggers
```

**Only the triggers that fit go in.** A request does not force every trigger of a LoRA into the
prompt: with a reference video each shot gets the one phrase that fits its movement (the share of
its sway / up-down / hands / hips words; a phrase used already counts a little less, so a close
second gets a turn; every LoRA gets at least one shot), without one the phrase that fits the action
best plus every one-word keyword. The request lines, the per-shot plan and the check
(`lora_triggers`) hold just those. A trigger with a placeholder, `a/b` choices or more than 16
words is never used word for word.

A LoRA loaded next to H3 in ComfyUI only works when the prompt holds its trigger words word for
word. Save a LoRA once (here; the app's Nodes LoRA picker reads the same `loras.json` in
the config folder), then name it on `write`, `fix` or `lint` with `--lora NAME` (any case):

- the request gets one line per LoRA, before the notes:
  `LoRA "Wind" trigger words, write each one word for word in the description: "hair blowing in the wind"; "dress fluttering". Tie it to the gusts.`
  (the hint, if any, ends the line). The system prompts tell the model to copy such phrases exactly
  into the description.
- the check reports a trigger that is not in the prompt word for word as `lora-trigger-missing`
  (error) and one written with other case or apostrophes as `lora-trigger-altered` (warning). The
  words must not be part of longer words: `bounce` is not found in `bounces`. Line breaks between
  the words do not matter.
- the triggers are saved with the history entry (`lint_context.lora_triggers`), so `fix` and
  `fix --from-lint` keep checking them.

Triggers are tidied when saved: spaces collapsed, a closing `.` `,` `;` dropped, `"` becomes `'`.
A typed request can name triggers itself with a line such as `LoRA trigger: "slow motion"` or
`LoRA triggers: "rim light"; "lens flare"`. `--trigger TEXT` adds a phrase without saving a LoRA.

```powershell
bh3 loras add Wind --trigger "hair blowing in the wind" --trigger "dress fluttering" --hint "Tie it to the gusts"
bh3 write --request-file req.txt --lora wind --json
bh3 lint --file prompt.txt --lora Wind
```

JSON (`list`): `{ "path": "...", "loras": [{ "name", "triggers", "hint", "request_line" }] }`.

## chat

```text
bh3 chat (--message TEXT | --message-file FILE | --stdin) [--system none|r2v|file:PATH] [--image PATH]... [options]
```

One message to the model, like its web UI. `--system r2v` uses the H3 prompt writer's system prompt,
`file:PATH` your own. Generation defaults are `chat.*` in the config (thinking high,
temperature 0.7, max tokens 32768 with the reasoning). The server and output options of `write` work the same
(`--no-auto-start`, `--timeout`, `--stop-after`, `--stream`, `--out`, `--copy`). Chats are not
saved.

Plain output: the answer on stdout. JSON: the answer and the run facts:

```json
{
  "content": "Blue",
  "reasoning": "",
  "finish_reason": "stop",
  "timings": { "prompt_n": 17, "cache_n": 0, "prompt_ms": 120.5, "prompt_per_second": 141.1, "predicted_n": 2, "predicted_ms": 124.2, "predicted_per_second": 16.1 },
  "usage": { "prompt_tokens": 17, "completion_tokens": 2, "total_tokens": 19, "cached_tokens": 0 },
  "elapsed_ms": 1320,
  "cancelled": false,
  "started_server": false,
  "stopped_server": false,
  "out_file": null,
  "copied": false,
  "warnings": []
}
```

An empty answer is exit 4 (e.g. thinking used all tokens: the message says so).

## Library: templates, template, fixes, system-prompt, guide

The texts behind the writer, including your edits from the app's Library workspace.

| Command | Prints | JSON |
|---|---|---|
| `bh3 templates [--mode r2v]` | the request templates: number, id, mode, title | `[{"number", "id", "title", "mode", "text"}]` |
| `bh3 template <ID>` | one template's text (id or number) | `{"id", "title", "mode", "text"}` |
| `bh3 fixes [--mode r2v]` | the tested follow-up fixes, numbered | `["Make the detailed_description longer ...", ...]` |
| `bh3 system-prompt [r2v]` | the system prompt the model gets | `{"mode", "item", "overridden", "official_guide": null, "text"}` |
| `bh3 system-prompt r2v --video` | the r2v system prompt with the video rules at its end, as a request with a reference video gets it (without `--video`: as every other r2v request) | `{"mode", "item", "overridden", "official_guide", "text"}` |
| `bh3 guide <r2v\|video>` | the short readable H3 guide; `video` (also `motion`): motion prompts from a reference video, step by step | `{"mode", "item", "overridden", "official_guide", "text"}` |

`overridden` is true when the text is your edited version. Template ids: `1-photo-of-a-person`,
`several-photos-of-the-same-person`, `person-place-photo`, `one-photo-gives-the-person-and-the-place`,
`two-or-more-people`, `a-person-without-a-photo-joins-the-scene`, `outfit-or-prop-from-another-photo`,
`style-mood-from-a-photo`, `ref-1-is-the-exact-first-frame`, `with-dialogue`. An unknown id is
exit 1 and lists them. Sections of an edited templates file that name f2v are skipped.

## history

Every prompt `write` and `fix` write is saved as `history\<id>.json` (unless `--no-history` or
`save_history` is false). Ids are local times such as `20261028-121637-817`.

### history list

```text
bh3 history list [--limit N] [--mode r2v] [--search WORDS] [--starred]
```

Newest first, 20 by default (`--limit 0` = all). `--search` keeps entries containing all the
words (title, request, prompt, id).

```text
ID                   DATE              MODE  SCORE  ERR  TITLE
20261028-121901-477  2026-10-28 12:19  r2v      98    0  Fix: Make the detailed_description longer (about 350 words)...
20261028-121637-817  2026-10-28 12:16  r2v      92    0  Ref 1: a young woman in her late twenties with...
```

JSON:

```json
[
  {
    "id": "20261028-121901-477",
    "created": "2026-10-28T12:19:01.477+05:45",
    "date": "2026-10-28 12:19",
    "mode": "r2v",
    "title": "Fix: Make the detailed_description longer (about 350 words)...",
    "lint_score": 98,
    "lint_errors": 0,
    "duration_s": 6,
    "starred": false,
    "parent_id": "20261028-121637-817",
    "fix": "Make the detailed_description longer (about 350 words): add light, fabric, hair movement, small gestures and the camera.",
    "words": 412,
    "tokens_per_second": 31.5
  }
]
```

### history show

```text
bh3 history show <ID|last> [--field prompt|request|fix|reasoning|json]
```

Without `--field`: a readable view (facts, request, fix, reasoning, prompt). With `--field`: only
that part, e.g. `--field prompt` for the prompt alone. `request` is the original request without
the fixes of a follow-up; `fix` is the follow-up's latest fix (empty otherwise). The readable view
also lists the earlier fixes of a fix of a fix.

With `--json` (or `--field json`): the whole entry as saved:

```json
{
  "id": "20261028-121637-817",
  "created": "2026-10-28T12:16:37.817+05:45",
  "mode": "r2v",
  "title": "Ref 1: a young woman in her late twenties with...",
  "request": "Ref 1: ...",
  "output": "subject_definitions:\n...",
  "reasoning": "The request gives two pictures: ...",
  "params": { "thinking": "high", "temperature": 0.4, "top_p": 0.95, "top_k": 20, "min_p": 0.05, "max_tokens": 32768, "seed": null, "stream": true },
  "timings": { "prompt_n": 1300, "cache_n": 672, "prompt_ms": 3299.6, "prompt_per_second": 393.99, "predicted_n": 5480, "predicted_ms": 431496.06, "predicted_per_second": 12.7 },
  "lint_score": 92,
  "lint_errors": 0,
  "duration_s": 6,
  "parent_id": null,
  "spec": null,
  "starred": false
}
```

A follow-up's `request` holds the original request (empty for a fix of a pasted prompt), then
each fix of the chain after `\n\nFollow-up fix: `, oldest first. `bh3 fix` on such an entry sends
the earlier fixes along with the new one, so a prompt written again keeps them.
`--json --field prompt` gives `{"id": "...", "prompt": "..."}`.

### history export / delete

```text
bh3 history export <ID|last> <FILE>     # the prompt as .txt: UTF-8 with BOM, CRLF (Notepad, ComfyUI)
bh3 history delete <ID>                 # the id itself; `last` is refused
```

JSON: `{"id": "...", "file": "..."}` and `{"deleted": "..."}`. A missing entry is exit 1.

## lengths

```text
bh3 lengths [SECONDS...]
```

H3 renders 24 fps on a 17k+5 frame grid, so the requested length is rounded up and prompts must
use the real length. Without arguments: 3, 4, 5, 6, 8, 10, 12, 15 and 20 s.

```text
Requested  Frames  Real length  Max cuts  Max size (8 GB laptop)
      3 s      73       3.04 s         1  0.5 MP
      6 s     158       6.58 s         2  0.5 MP
     10 s     243      10.13 s         3  0.4 MP
     15 s     362      15.08 s         4  0.3 MP
```

JSON: `[{"seconds": 6.0, "frames": 158, "real": "6.58", "real_s": 6.58, "max_cuts": 2, "max_megapixels": 0.5}]`.
`max_cuts` is the most cuts that still give each shot time to play out; `max_megapixels` the
largest output size that rendered reliably on the 8 GB laptop.

## tokens

```text
bh3 tokens (--text TEXT | --file FILE | < stdin)
```

Counts tokens with the model's tokenizer. Needs the model running (exit 3 otherwise; it is not started
for this). Plain: the number. JSON: `{"tokens": 131, "chars": 516}`.

## config

```text
bh3 config show               # all settings (the whole config.json with --json)
bh3 config path               # the config.json path (JSON: {"path", "dir", "exists"})
bh3 config get <KEY>          # one value (JSON: {"key", "value"})
bh3 config set <KEY> <VALUE>  # change one value (JSON: {"key", "value"})
```

The app and `bh3` share these settings (close the app before changing them, or it may save its
own copy over yours). A config.json that cannot be read is reported (exit 1), never overwritten.

| Key | Values | Default | Meaning |
|---|---|---|---|
| `bonsai_dir` | folder, or `none` | not set | the Bonsai-demo folder (`bh3 install set` checks it first); not used while `runtime.model` is set |
| `runtime.model` | file, or `none` | not set | model `.gguf` started directly, where it is (set: no Bonsai-demo folder needed; `bh3 models use`, `bh3 models switch`) |
| `runtime.mmproj` | file, or `none` | not set | its vision projector (none = no image input) |
| `runtime.server_exe` | file, or `none` | not set | llama-server.exe (unset: the newest build in the app's storage, else `bonsai_dir`'s) |
| `runtime.dir` | folder, or `none` | `%LOCALAPPDATA%\BonsaiH3Writer\runtime` | storage of downloads and imports |
| `runtime.models_dir` | folder, or `none` | `<runtime.dir>\models` | where models are downloaded / imported to |
| `runtime.hf_token` | token, or `none` | not set (`HF_TOKEN` is used) | Hugging Face token for gated / private repos; shown as `***` |
| `server_url` | URL | `http://127.0.0.1:8080` | llama-server address |
| `auto_start` | true/false | true | start the model when `write` / `fix` / `chat` need it |
| `auto_stop_idle_minutes` | number | 10 | the app stops the model after this many idle minutes if it started it (0 = never) |
| `stop_on_exit` | true/false | true | the app stops the model when it closes, if it started it |
| `vram_busy_mb` | number | 1500 | refuse a start (not forced) while other programs use more VRAM (0 = never refuse) |
| `ctx_size` | number | 0 | context size (`BONSAI_CTX`; 0 = automatic: Qwen4 35B A3B's tuned 128K, else the launcher's default). Settings offers 8K, 16K, 32K, 64K, 128K, 192K and 256K |
| `mmproj_cpu` | true/false | false | vision projector in system RAM (`BONSAI_MMPROJ_CPU=1`, frees ~0.9 GB VRAM) |
| `gpu_layers` | number, or `auto` | auto | layers on the GPU (`BONSAI_NGL`; auto = all, 0 for the CPU build) |
| `image_max_tokens` | number, or `auto` | auto | image token cap (`BONSAI_IMAGE_MAX_TOKENS`; auto = none with CUDA, 1024 otherwise; 0 = no cap) |
| `kv_cache_4bit` | true/false | false | q4_0 KV cache (`BONSAI_KV4=1`), ~3.5x less context memory |
| `extra_args` | text | empty | extra llama-server arguments, last on its command line (quotes group words) |
| `start_timeout_secs` | number | 300 | how long to wait for the model to load |
| `default_duration` | 1-120 | 6 | the app's default clip length |
| `save_history` | true/false | true | save written prompts |
| `auto_describe` | true/false | true | the app describes a picture picked for a reference once with the model (see [describe](#describe)) |
| `video_sections` | true/false | true | a motion request with a reference video is written section by section (see `write --one-call`) |
| `ffmpeg_path` | a path or `none` | none | ffmpeg.exe that finds a reference video's shots ([video](#video)); none: `BH3_FFMPEG`, the PATH or a usual install folder |
| `writer.thinking` | off/low/medium/high | high | prompt writing: thinking (also picture descriptions, Watch and Nodes) |
| `writer.temperature` | 0-2 | 0.4 | prompt writing: temperature |
| `writer.max_tokens` | number | 32768 | prompt writing: max new tokens, reasoning included |
| `writer.top_p` / `writer.min_p` | 0-1 | 0.95 / 0.05 | prompt writing: sampling |
| `writer.top_k` | 0-1000 | 20 | prompt writing: sampling |
| `writer.seed` | number, or `none` | none | prompt writing: fixed seed |
| `fix_method` | one_step/two_steps | two_steps | how fixes (`bh3 fix`, MCP `fix_prompt`) are sent |
| `fix_steps_thinking` | off/low/medium/high | high | two-step fixes: thinking of both requests |
| `fix_thinking` | off/low/medium/high | high | one-step fixes: thinking |
| `fix_max_tokens` | number | 32768 | fixes: max new tokens per request, reasoning included |
| `chat.*` | as `writer.*` | thinking high, temperature 0.7, max tokens 32768 | chat defaults |

Booleans also take `yes`/`no`, `on`/`off`, `1`/`0`. Keys ignore case, and `writer_params.` /
`chat_params.` work as prefixes too. An unknown key or a bad value is exit 2.

## install

```text
bh3 install detect        # Bonsai-demo folders found on this PC (D:\, C:\, E:\, your user folder, ...)
bh3 install set <DIR>     # check DIR and save it as bonsai_dir (exit 1 when it is not a Bonsai-demo folder)
bh3 install show          # the folder in use and what was found in it (exit 1 when it is not usable)
```

With `runtime.model` set (see [models](#models)), `install show` describes the app's runtime instead
(`"source": "runtime"`) and `install set` warns that the runtime takes precedence.

A Bonsai-demo folder has `scripts\start_llama_server.ps1` and/or `bin\<cuda|hip|vulkan|cpu>\llama-server.exe`;
it is usable with a `llama-server.exe` and a model (`*.gguf`) under `models\`. JSON: `detect` gives
`{"configured": "...", "installs": [...]}`, `set` and `show` one install object (as in `status`).

## models

The model without a Bonsai-demo folder: the app starts llama.cpp's `llama-server.exe` directly
(`--jinja`, the model card's sampling `--temp 1.0 --top-p 0.95 --top-k 20 --min-p 0.01`, `-ngl`,
`-fa on`, context, `--mmproj`, the image-token cap and the launch options). Files you choose stay where they
are (only their paths are saved); downloads and imports go to the app's storage (`runtime.dir`,
models to `runtime.models_dir`).

Qwen4 35B A3B (a file name with `qwen4-35b-a3b`) starts with a **tuned launch** for the 8 GB
RTX 4060 Laptop and 16 GB of RAM on any GPU build: `-ngl 99` with the routed experts of all
layers in RAM (`--n-cpu-moe 41`), `-c 131072` with a Q8_0 KV cache (`--cache-type-k q8_0
--cache-type-v q8_0`), `-np 1`, `-t 8`, `-ub 1024 -b 2048` and `--image-max-tokens 3481`; these
replace `gpu_layers`, `image_max_tokens`, `mmproj_cpu` and `kv_cache_4bit`, and `extra_args` still
go last. `ctx_size` (`BONSAI_CTX`) still applies: 0 keeps the tuned 128K, any other size replaces
it, and the experts stay in RAM at every size. The log names it (`tuned launch: ...`). Measured:
it loads in about 16-20 s, generates 12-15 tok/s warm and reads prompts at about 75 tok/s; RAM is
the tight spot, so close other programs. llama.cpp reads the 41 GB n-gram table from the disk as
needed. Memory by context (VRAM + llama-server's RAM, Q8_0 KV cache):

| Context | VRAM | RAM |
|---|---|---|
| 32K (`32768`) | 3.9 GB | 5.4 GB |
| 128K (`131072`, default) | 5.7 GB | 7.2 GB |
| 256K (`262144`) | 7.9 GB | 10.4 GB |

Other sizes lie in between on a straight line; Settings and the Model page show the estimate for
the chosen size, in the warning colour above 9 GB of RAM or 7.5 GB of VRAM. At 256K only 0.3 GB
of RAM was free on the 16 GB laptop and Windows swapped (4.7 tok/s instead of about 12).

```text
bh3 models list                                     # models in the app's folder + the one in use, and the catalog
bh3 models use <ID | FILE.gguf | none> [--mmproj FILE|none] [--server EXE]
bh3 models switch [NAME] [--wait]                   # one step between the models used before (and a Bonsai-demo folder)
bh3 models download <ID | hf:OWNER/REPO/FILE.gguf> [--mmproj FILE|none] [--use]
bh3 models import <BONSAI_DEMO_DIR> [--move] [--no-use]
bh3 models remove <ID> [--force]
```

- `use` sets `runtime.model` (and `runtime.mmproj`: the `*mmproj*.gguf` next to the model unless
  `--mmproj` says otherwise; `none` = no image input) and, with `--server`, `runtime.server_exe`.
  `<ID>` is a model id from `list` (file name without `.gguf`, or a catalog id); any existing
  `.gguf` path works too and is used in place. `use none` switches back to `bonsai_dir`. Without a
  known llama-server it warns and names the build `bh3 runtime download` would get. Applies on the
  next start of the model. JSON: `{"model", "mmproj", "server_exe", "bonsai_dir", "install"}`.
- `switch` goes between the models used before in one step. Every model chosen (`use`,
  `download --use`, `import`, the app's Models area and its top bar) is remembered in the config
  (`runtime.remembered`, one entry per model file with the projector it was used with; the model in
  use of an older config is added when it loads). The choices are `Bonsai` (the Bonsai-demo folder,
  when `bonsai_dir` is set and usable) and every remembered model whose file is there (one whose
  file is gone is not offered but stays in the config, e.g. for a drive that is not plugged in;
  `remove` forgets the model it deletes). Without `NAME` it lists them, `*` marking the one in use,
  with a short note on speed and memory:

  ```text
    Bonsai         Bonsai-demo folder: fast, all on the GPU
  * Qwen4 35B A3B Uncensored  Experts split between the 8 GB GPU and RAM, the n-gram table read from the disk [qwen4-35b-uncensored]
  ```

  `NAME` is matched in any case against `bonsai`, a label, a catalog id (`qwen4-35b-uncensored`), a
  model's file name (with or without `.gguf`) or path, else a unique start of one of them (`qwen`);
  an unknown or ambiguous name is exit 2 (the message lists the choices). The choice is saved like
  `use` / `use none`; when the model runs (or loads) on the server URL it is restarted with it at once
  (as `bh3 restart`; `--wait` waits until the new model is loaded, exit 3 when it fails), else it is
  used on the next start. A choice that is already in use changes nothing. JSON of the list:
  `{"active", "choices": [{"label", "note", "kind": "folder"|"model", "dir" | "model", "mmproj",
  "catalog_id", "active", "usable", "load_secs"}]}`; of a switch: `{"choice", "changed",
  "restarted", "server", "install", "message"}` (`server`: the restart as `bh3 restart --json`
  reports it, `null` when the model was not restarted).
- `download` takes a catalog id - `qwen4-35b-uncensored` (the old `qwen4-35b-heretic` too; Qwen4
  35B A3B Uncensored, the only one: tanarchy's `Qwen4-35B-A3B-Uncensored-GSQ-RCO-IQ3_XXS-00001-of-00002.gguf`,
  15.5 GB, plus ISTA-DASLab's BF16 n-gram table `ngram/Qwen4-35B-A3B-ngram-BF16.gguf`, 41 GB,
  saved as its `-00002-of-00002.gguf` part, and ISTA-DASLab's 0.9 GB projector `mmproj-Qwen4-35B-A3B-BF16.gguf`;
  about 58 GB) - or any Hugging Face file as `hf:owner/repo/file.gguf`
  (also a pasted `https://huggingface.co/.../resolve/main/...` link), with an optional projector of
  the same repo (`--mmproj`). A split model's `-00001-of-0000N.gguf` brings its other parts. Sizes and sha256 come from the catalog or the repo's file list; a
  file is renamed into place only when its checksum matches. `--use` uses it afterwards.
- `import` copies the Bonsai-demo folder's llama-server build (`bin\<backend>\llama-server.exe` and
  its DLLs, no other tools), the model the launcher would pick and its projector, and
  `scripts\webui-config.json` into the app's storage, then uses them (`--no-use`: only copy).
  `--move` moves them out of the folder instead. Files already in the app are skipped.
- `remove` deletes a model of the app's models folder (all parts of a split model, and its
  projector when no other model there uses it). `list` shows a split model once, by its first part. Files outside that folder are never deleted (exit 2: not found there). The model in use
  needs `--force` (the setting is then cleared).

Downloads print progress on stderr (one updated line on a terminal, else a line every 5 s:
`Downloading <file> (1/3): 42% 6.5 GB of 15.5 GB · 38.0 MB/s · 4m 2s left`). The first Ctrl+C
cancels (exit 130) and keeps `<file>.part`: the same command continues where it stopped (HTTP
Range). Errors are clear: `not found (404)`, `access denied (401/403) ... set a Hugging Face token`,
`not enough disk space ...`, `checksum mismatch ...` (the damaged file is deleted). JSON of
`download` / `import`: `{"task", "server_exe", "model", "mmproj", "notes", "message", "used",
"install"}`.

## runtime

```text
bh3 runtime show                                          # server build in use, builds in the app, the build for this PC, storage
bh3 runtime download [--backend cuda-13.5|cuda-12.4|vulkan|cpu] [--no-use]
bh3 runtime ffmpeg [--force]                              # ffmpeg + ffprobe for the model's video input
```

`bh3 runtime ffmpeg` downloads gyan.dev's ffmpeg 9.0.2 essentials build (the fixed GitHub link,
sha256 checked) and keeps `ffmpeg.exe`, `ffprobe.exe` and its license in `<runtime>\ffmpeg\bin`.
llama-server decodes video input (the Watch page's clips) with them, found on its PATH: the app
puts that folder first on the model's PATH at every start, so a model server that runs already needs a
restart. `runtime show` says whether they are there; the app's other ffmpeg uses find them too.

The server builds come from mainline llama.cpp
([ggml-org/llama.cpp](https://github.com/ggml-org/llama.cpp)), release `b13056` on GitHub (Qwen4
needs b12969 or newer; PrismML's fork cannot load it). Without `--backend` the build
is picked from the NVIDIA driver: `nvidia-smi` reports CUDA 13.5 or newer -> `cuda-13.5`
(release zip + CUDA runtime zip, ~631 MB), 12.4 or newer -> `cuda-12.4` (~733 MB), else `vulkan`
when `vulkaninfo` is on PATH (one zip, ~37 MB), else `cpu` (~24 MB, slow); without an NVIDIA
driver the reason says so. Only `llama-server.exe` and its DLLs are kept, in
`<runtime.dir>\bin\<release>-<backend>\`, and it is used (`runtime.server_exe`) unless `--no-use`.
If Windows lacks the Visual C++ runtime the build needs (`VCRUNTIME140.dll`, `MSVCP140.dll`,
`VCOMP140.DLL`), `download`, `show` and `status` name the missing DLLs and link to
https://aka.ms/vs/17/release/vc_redist.x64.exe.

New PC without the Bonsai-demo folder:

```powershell
bh3 models use "E:\Models\Qwen4-35B-A3B-Uncensored-GSQ-RCO-IQ3_XXS-00001-of-00002.gguf"
bh3 runtime download
bh3 status            # exit 3 and install.problems while something is missing
```

## gpu, logs, agent-guide, version

| Command | Prints |
|---|---|
| `bh3 gpu` | GPU memory, temperature, load, the processes on the GPU and, while no llama-server runs, whether a start would be refused. JSON: the `gpu` object of `status`. Exit 1 without `nvidia-smi` |
| `bh3 logs [--lines N]` | the last N lines (default 50) of `server.log`, written when `bh3` or the app starts the model. JSON: `{"path", "exists", "lines": [...]}` |
| `bh3 agent-guide` | the guide for LLM agents ([AGENT_GUIDE.md](AGENT_GUIDE.md)). JSON: `{"guide": "..."}` |
| `bh3 version` | `bh3 0.1.0 (H3 Writer)`. JSON: `{"name", "app", "version"}` |

## mcp

```text
bh3 [--url URL] [--bonsai-dir DIR] mcp
```

Runs a Model Context Protocol server on stdin/stdout for AI agents: newline-delimited JSON-RPC
2.0, stdout carries only protocol messages, notes go to stderr. MCP clients start it themselves,
e.g. `claude mcp add bonsai-h3 -- "C:\path\to\bh3.exe" mcp`. Its tools (`write_prompt`,
`fix_prompt`, `lint_prompt`, `bonsai_status`, `start_bonsai`, `stop_bonsai`, ...) do what the
commands do; only `stop_bonsai` stops the model. It runs until stdin closes (exit 0). The settings
are read again for every call. Setup, tools and arguments: [MCP.md](MCP.md).

## Request spec files

`write --spec-file FILE` takes the app's request form as JSON. Every field is optional; missing
fields get these defaults:

```json
{
  "mode": "r2v",
  "refs": [
    { "role": "person", "description": "a young woman with short black hair in a denim jacket", "image_path": null, "send_image": false },
    { "role": "place", "description": "a rainy neon street at night" }
  ],
  "duration_s": 6,
  "cuts": 0,
  "action": "she turns to the camera and smiles",
  "place": "",
  "outfit": "",
  "style": "film35mm",
  "style_custom": "",
  "camera": "auto",
  "camera_custom": "",
  "dialogue": [{ "speaker": "she", "words": "Good evening." }],
  "extra_people": "",
  "notes": "",
  "first_frame_pinned": false,
  "loras": [{ "name": "Wind", "triggers": ["hair blowing in the wind"], "hint": "" }],
  "video": null
}
```

| Field | Values |
|---|---|
| `mode` | `r2v` (the default; `f2v` is a usage error) |
| `refs[].role` | `person`, `same_person`, `place`, `person_and_place`, `outfit`, `prop`, `style`, `first_frame`, `keyframe`, `storyboard` (`last_frame` is a usage error) |
| `refs[].image_path`, `refs[].send_image` | a picture file and whether to send its pixels to the model with the prompt (relative paths are relative to the spec file and saved to the history as absolute paths); `write --describe` fills an empty `description` from the picture instead |
| `refs[].auto_description` | set by the app / `--describe`: the description the model wrote (while `description` equals it, it counts as the model's text and may be replaced by a new description) |
| `duration_s`, `cuts` | requested seconds; 0 cuts = one take |
| `cuts_auto` | `true`: the model decides the shots from `action` (the shots and camera moves it names, one take if it asks for one, else at most about one cut per 3 s) and `cuts` is not sent; the word budget then lists words per shot for each shot count. Default `false` |
| `style` | `film35mm`, `natural`, `documentary`, `commercial`, `noir`, `anime`, `custom` (then `style_custom`) |
| `camera` | `auto`, `static`, `push_in`, `pull_out`, `tracking`, `arc`, `handheld`, `close_side_view`, `custom` (then `camera_custom`) |
| `first_frame_pinned` | Ref 1 is the exact first frame (First-frame pin on) |
| `loras` | LoRAs and their trigger words (see [loras](#loras)); default none. `--lora NAME` adds saved ones |
| `video` | the reference video `{ "role": "motion" \| "recreate" \| "camera", "path", "length_s", "person", "shots": [{ "start_s", "description" }] }` (what `bh3 video --json` gives as `video`); a video with a `path` and no `shots` is scanned with ffmpeg, `--describe` describes shots without text; `write --video FILE` sets it |

Up to 9 refs are used. The form becomes a request text like the templates (see it
with `--dry-run`), and its facts drive the check. Problems such as an empty action are printed as
notes; a picture to send that cannot be read is exit 1.

## Check codes

Codes are stable: scripts and agents can match on them. Severity `error` breaks the H3 format
(fix before rendering), `warning` is likely to hurt the video, `info` is a hint from the guides.

| Code | Severity | Meaning |
|---|---|---|
| `empty-prompt` | error | nothing to check |
| `internal` | error | the checker itself could not run |
| `markdown-headings` | error | `**summary**` / `### summary` instead of `summary:` (sections are still parsed) |
| `missing-section` | error | a required section / field is missing |
| `duplicate-section` | error | a section appears twice |
| `section-order` | error | sections are not in the required order |
| `empty-section` | error | a section has no text |
| `text-before-sections` | warning | lead-in text before the first section |
| `text-after-sections` | warning | notes after the last section, separated by a blank line |
| `prompt-cut-off` | warning | the last section stops mid-sentence: the prompt is cut off ([fix it](#fixing-a-pasted-prompt)) |
| `missing-task-tag` | error | summary does not start with a `[task]` tag |
| `bad-task-tag` | error | unknown or repeated tag, or a video editing / continuation / audio tag (a reference video that guides shots, camera or movement is `[reference generation]`) |
| `keyframe-without-frame` | error | keyframe tag, `is the first frame` or `begins from <Picture N>` with the First-frame pin off |
| `pinned-frame-not-used` | warning | Ref 1 is pinned but the tag / first-frame line / "begins from" is missing |
| `first-frame-picture` | error | the first frame is a picture other than `<Picture 1>` |
| `keyframe-tag-unused` | warning | `[keyframe completion]` but no picture is named as a frame |
| `picture-out-of-range` | error | `<Picture N>` above the loaded pictures (or 0, or above 9) |
| `unused-picture` | warning | a loaded picture is never cited |
| `no-subjects` | error | subject_definitions defines no `<Subject N>` |
| `undefined-subject` | error | `<Subject N>` used but not defined |
| `unused-subject` | info | a defined subject never appears in detailed_description |
| `missing-retention` | warning | a defined label has no retention_analysis line |
| `retention-format` | warning | not `<Subject N> (appears in [Shot 1]): marker - ...` |
| `bad-retention-marker` | error | marker is not fully_preserved / partially_preserved / attribute_transfer / weak_reference |
| `speaker-id-in-retention` | error | `(S1)` ids in retention_analysis |
| `unknown-shot` | warning | `[Shot N]` cited but the description has no such shot |
| `shot-count-mismatch` | warning | the summary's shot count differs from the description |
| `missing-style-sentence` | warning | no style sentence before `[Shot 1]` |
| `style-sentence-start` | info | the style sentence does not start "The target video is" |
| `missing-shot-1` | error | no `[Shot 1]` in the description |
| `shot-numbering` | error | shots are not numbered 1, 2, 3 ... |
| `shot1-time` | error | `[Shot 1]` has a time |
| `shot-time-missing` | error | a later shot has no time |
| `shot-time-format` | error | a later shot's time is not `At MM:SS.mmm,` (e.g. `Around 00:05.000`) |
| `shot-time-order` | error | shot times do not increase |
| `shot-time-past-end` | error | a shot time is at or past the real clip length |
| `short-shot` | info | a shot lasts under 1 s |
| `many-cuts` | info | more cuts than the length suggests (`bh3 lengths`, max cuts) |
| `time-inside-shot` | warning | a time inside a shot ("At 00:01.200, she ...") |
| `cut-without-shot` | warning | "cuts to" inside a shot instead of a new `[Shot N]` |
| `single-take-with-shots` | error | "single continuous take" / "no cuts" / "one take" but more than one shot |
| `description-short` | warning | description under 200 words |
| `description-below-target` | info | under 350 words |
| `description-long` | info | over 600 words |
| `description-too-long` | warning | over twice that (1,200 words) |
| `no-subtitles-line` | info | "No subtitles, captions, text, watermarks or logos." is missing |
| `soundscape-long` | info | overall_soundscape over 4 sentences |
| `music-long` | info | non_diegetic_music over 3 sentences |
| `dialogue-in-soundscape` | warning | speech in overall_soundscape |
| `dialogue-unclosed` | error | `<d>` without `</d>` |
| `dialogue-language` | warning | `<d>` without a `[Language]` tag |
| `dialogue-speaker` | warning | `<d>` without a `(S1)` id before it |
| `dialogue-not-tagged` | warning | quoted speech (`she says "..."`) outside `<d>` |
| `f2v-words-in-r2v` | error | a field or alignment line of the removed first-frame (f2v) format (`integrated_multimodal_description`, the I2VA / FL2VA line) |
| `lora-trigger-missing` | error | a LoRA trigger is not in the prompt word for word ([loras](#loras)) |
| `lora-trigger-altered` | warning | a LoRA trigger is there only with other case or apostrophes |
| `video-out-of-range` | error | a reference video is known and `<Video N>` is not `<Video 1>` |
| `unused-video` | warning | a reference video is known but `<Video 1>` is never cited |
| `video-shot-count` | warning | the description has a different number of shots than the video (`--video-cuts`) |
| `video-cut-time` | warning | a shot opens more than 0.25 s from the video's cut |
| `video-person-as-subject` | warning | motion / camera reference: a person is defined from `<Video 1>` (she is someone else) |
| `video-person-not-excluded` | warning | motion reference: nothing says the person in `<Video 1>` is a different person who does not appear |
| `video-subject-missing` | warning | recreation: no `<Subject N>` comes from `<Video 1>` |

`<Video 1> (...): marker - ...` lines are retention lines without any video facts too.

## Text encoding on Windows

H3 prompts contain non-ASCII characters (an em dash, curly quotes). `bh3` writes UTF-8 to
pipes and files, and the console shows it correctly. PowerShell, Windows PowerShell 5.1 and
PowerShell 7 alike, decodes the output it captures from programs (`$r = bh3 ...`, `bh3 ... |
ConvertFrom-Json`) with `[Console]::OutputEncoding`, which is the console code page (437, 850,
...) unless Windows' system-wide UTF-8 option is on. So in PowerShell either use the file options
(`--out`, `history export`, `--request-file`) or switch to UTF-8 first:

```powershell
[Console]::OutputEncoding = [Text.UTF8Encoding]::new()
$OutputEncoding = [Text.UTF8Encoding]::new()      # for text piped *into* bh3 (PowerShell 7 has it already)
```

Input files may be UTF-8 (with or without BOM) or UTF-16 with BOM (what `>` writes in PowerShell
5.1). Git Bash and files written by cmd.exe redirection (`bh3 ... > out.txt`) keep the UTF-8
bytes as they are.

## Recipes

Write, check and copy in one go (PowerShell):

```powershell
[Console]::OutputEncoding = [Text.UTF8Encoding]::new()   # PowerShell 5.1 and 7: read bh3's output as UTF-8
$r = bh3 write --mode r2v --request-file req.txt --json --stop-after | ConvertFrom-Json
if ($LASTEXITCODE -ne 0) { throw $r.error }
if (-not $r.lint.ok) {
    $r = bh3 fix --id $r.history_id --from-lint --json --stop-after | ConvertFrom-Json
}
Set-Clipboard $r.prompt
```

The same in bash:

```bash
out=$(bh3 write --request-file req.txt --json) || { echo "$out" | jq -r .error; exit 1; }
[ "$(echo "$out" | jq .lint.ok)" = true ] || out=$(bh3 fix --last --from-lint --json)
echo "$out" | jq -r .prompt > prompt.txt
```

Check every prompt in a folder:

```powershell
Get-ChildItem prompts\*.txt | ForEach-Object {
    $report = bh3 lint --file $_.FullName --json | ConvertFrom-Json
    "{0}: score {1}, {2} errors" -f $_.Name, $report.score, $report.errors
}
```

Free the GPU before a ComfyUI render: `bh3 stop` (or `--stop-after` on the last `write` / `fix`).
