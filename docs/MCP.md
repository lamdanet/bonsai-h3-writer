# bh3 mcp - MCP server for AI agents

`bh3 mcp` runs a [Model Context Protocol](https://modelcontextprotocol.io) server on
stdin/stdout. Claude Code and other MCP clients then use H3 Writer as native tools: write
a MiniMax H3 prompt with the local model (Qwen4 35B A3B), check it, fix it, and start or
stop the model. The tools do what the `bh3` commands do ([CLI.md](CLI.md)) and share the app's settings,
chosen model (or Bonsai-demo folder), library texts and history. The server presents itself as
`bonsai-h3-writer` (title "H3 Writer"); the tool names (`bonsai_status`, `start_bonsai`, `stop_bonsai`)
stay as they were.

## Setup

### Claude Code

```powershell
claude mcp add bonsai-h3 -- "C:\path\to\bh3.exe" mcp
```

Add `--scope user` after `add` to use it in every project. `claude mcp list` (or `/mcp` inside
Claude Code) shows whether it is connected. Global options go before `mcp`, e.g.
`-- "C:\path\to\bh3.exe" --bonsai-dir D:\Bonsai-demo mcp`.

### Other clients

The usual JSON configuration (Claude Desktop, Cursor, VS Code and others use this form):

```json
{
  "mcpServers": {
    "bonsai-h3": {
      "command": "C:\\path\\to\\bh3.exe",
      "args": ["mcp"]
    }
  }
}
```

The client starts `bh3 mcp` itself; it runs until the client closes its stdin (exit 0).
`BH3_CONFIG_DIR` in the server's environment selects another settings folder, as for every
`bh3` command.

## Tools

| Tool | Arguments | What it does |
|---|---|---|
| `bonsai_status` | - | state (`ready`, `loading`, `starting`, `stopped`, `failed`), URL, model, context, slots, vision, the Bonsai-demo folder, `auto_start`, GPU memory and temperature, other programs on the GPU. Changes nothing |
| `write_prompt` | `request`; optional `mode` (`r2v`, the only one and the default; `f2v` is an error), `duration_s`, `refs`, `first_frame_pinned`, `loras` (saved LoRA names), `triggers`, `images` (absolute paths), `video` (a reference video, absolute path), `video_role` (`motion` default, `recreate`, `camera`), `describe_video` (default true), `one_call` (default false: a motion request with a video is written section by section, setting `video_sections`), `thinking`, `temperature`, `max_tokens` (256-32768), `auto_start`, `save_history` | writes, cleans, checks and saves a prompt, like `bh3 write`; with `video` ffmpeg finds its shots, the model describes them and they go into the request with their cut times |
| `describe_image` | `path` (absolute); optional `role` (`person` default, `same-person`, `face`, `hair`, `body`, `pose`, `place`, `person-and-place`, `outfit`, `prop`, `style`, `first-frame`, `keyframe`, `storyboard`), `no_cache`, `auto_start` | The model looks at the picture once and writes one paragraph for its role, like `bh3 describe`; the same picture and role comes from the cache without the model. Put the text into `write_prompt`'s request (`Ref 1: <description>`) instead of sending `images` with every prompt. Fails (`failure`) when the model has no vision projector |
| `scan_video` | `path` (absolute); optional `role` (`motion` default, `recreate`, `camera`), `cuts` (shot starts in seconds, instead of finding them), `threshold` (0.05-0.95, default 0.3), `describe` (default true), `no_cache`, `auto_start` | a reference video for r2v (`<Video 1>`), like `bh3 video`: ffmpeg finds the shots (cut times from scene changes), each becomes one still of three frames that the model describes for the role (motion: framing, camera and movement, not the person's looks; the framing is picked from fixed choices on big frames, ~35 s per shot). Gives the shots, `suggested_duration` (the longest clip whose real H3 length fits the video) and `video` (for a request form). Needs ffmpeg (setting `ffmpeg_path`, `BH3_FFMPEG` or the PATH) |
| `fix_prompt` | `fix` or `from_lint: true` (or only `loras` / `remove_loras`); optional `history_id` (default `last`) or `prompt` (a prompt that is not saved, maybe cut off) with `mode` (`r2v`), `duration_s`, `refs`, `first_frame_pinned`, `video_role`, `video_cuts`, `loras` (LoRAs to add), `remove_loras` (saved names or trigger phrases to take out), `triggers`, `two_steps`, `thinking`, `temperature`, `max_tokens`, `auto_start`, `save_history` | follow-up fix of a saved or a pasted prompt, saved as a new entry, like `bh3 fix`: by default in two steps (the model lists what to change in the prompt alone, then writes it), `two_steps: false` for one request |
| `lint_prompt` | `prompt`; optional `mode` (`r2v`), `duration_s`, `refs`, `first_frame_pinned`, `video_role`, `video_cuts` (the video's cut times in seconds), `loras`, `triggers` | checks any prompt without the model, like `bh3 lint`; with the video facts also one `[Shot N]` per shot of the video at its cut and the person rules |
| `clip_length` | `seconds` | frames, real length (`6.58` for 6 s), suggested most cuts, laptop size limit |
| `get_guide` | optional `mode` (`r2v`, the default, or `video`) | the short H3 guide of the mode and the official guide's URL; `video`: how to build a motion prompt from a reference video |
| `list_templates` | optional `mode` | request templates with `<...>` parts to fill |
| `list_loras` | - | the user's saved LoRAs: name, trigger words, hint (`bh3 loras list`) |
| `list_history` | optional `limit` (default 20, max 200), `search`, `starred` | saved prompts, newest first |
| `get_history_entry` | `id` (or `last`) | one saved entry with a fresh check report (`lint`) |
| `start_bonsai` | optional `wait` (default true), `force`, `timeout_s` | like `bh3 start [--wait] [--force]` |
| `stop_bonsai` | - | like `bh3 stop`: ends the `llama-server.exe` on the model's port and frees the GPU |
| `chat` | `message`; optional `system` (`none`, `r2v` or your own text), `thinking`, `temperature`, `max_tokens`, `auto_start` | one question to the model, nothing saved |

`thinking` is `off`, `low`, `medium` or `high` (sent as Qwen4's `reasoning_effort` `low`, `high`
and `xhigh`). Left out, it is the app's setting: `writer.thinking` for `write_prompt`,
`fix_steps_thinking` / `fix_thinking` for `fix_prompt`, `chat.thinking` for `chat` - all `high` by
default. `describe_image` has no `thinking` argument and describes at High too. High wrote the best prompts in
the tests but takes 5-18 minutes per prompt (3,000-8,800 tokens with the reasoning); `off` is much
faster and less careful.
The check facts of `write_prompt` are read from the request like `bh3 write` does; pass
`duration_s`, `refs` and `first_frame_pinned` when the text is ambiguous (ages such as "in her
20s"). A fix keeps the facts its entry was checked with. The first-frame mode (f2v) was removed:
`mode: "f2v"` (any tool) and `system: "f2v"` (`chat`) are usage errors, and `has_last_frame` is
no longer an argument.

LoRAs: a LoRA only works when the prompt holds its trigger words word for word. Pass the names
of saved LoRAs (`list_loras`) in `loras`, or the phrases in `triggers`: `write_prompt` adds a
`LoRA ... trigger words ...` line to the request and the check reports a missing trigger as
`lora-trigger-missing` (error), one with other case or apostrophes as `lora-trigger-altered`.
The triggers are saved with the entry, so `fix_prompt` keeps checking them. `fix_prompt` with
`loras` adds a LoRA to a saved prompt, with `remove_loras` takes one out (the model rewrites only the
sentences with its trigger phrase; the check stops asking for it).

A prompt the user pastes (from another chat, or cut off mid-sentence) goes into `fix_prompt`'s
`prompt` instead of `history_id`, with the facts you know. `from_lint: true` then sends the
check's problems; a cut-off prompt (`prompt-cut-off`) or a missing section makes the model write
the whole prompt again, complete.

## Results

- `write_prompt` / `fix_prompt` text: the prompt, a blank line, `Check: score 92 - 0 errors, 1
  warning, 0 info (r2v, 6 s, 2 pictures)` with one line per error and warning, `History id: ...`
  and warnings. `structuredContent`: `prompt`, `mode`, `lint` (`ok`, `score`, `errors`,
  `warnings`, `infos`, `issues[]` with `severity`, `code`, `message`, `line`), `lint_context`,
  `history_id`, `parent_id`, `started_server`, `finish_reason`, `timings`, `warnings`.
- `describe_image` text: the description. `structuredContent`: `path`, `role`, `description`,
  `cached`, `model`, `created`, `elapsed_ms`, `timings`, `finish_reason`, `started_server`,
  `warnings`.
- `scan_video` text: the video's length and size, then one line per shot (`Shot 2  00:03.036
  <description>`). `structuredContent`: `video` (`role`, `path`, `length_s`, `person`, `shots[]`
  with `start_s`, `description`), `fps`, `width`, `height`, `suggested_duration`, `stills`,
  `person_frame`, `started_server`, `stopped_server`, `warnings`.
- The prompt goes into MiniMax H3 unchanged; problems are fixed with `fix_prompt`, not by hand.
- A failed call is a normal result with `isError: true`: the text says why (with the tool to
  use, e.g. "Start it with start_bonsai."), `structuredContent` is `{"error", "kind"}` with
  `kind` `unavailable` (the model not running or could not start), `generation` (empty or failed
  answer), `usage` (a bad argument), `failure` (e.g. unknown history id) or `cancelled`.
- Unknown tools, arguments that are not an object, unknown methods and broken JSON are JSON-RPC
  errors (-32602, -32601, -32700).

## Typical flow

1. Picture files from the user: `describe_image` once per picture (with its `role`), then use
   the descriptions as the picture lines of the request. A motion video (r2v): pass it as
   `write_prompt`'s `video` with its `video_role` (or look at it first with `scan_video`), and
   ask for a clip of `suggested_duration` seconds.
2. `write_prompt` with `mode` and a request in plain words (`list_templates` shows the form);
   with the user's LoRAs in `loras` when they render with LoRAs (`list_loras`).
3. `structuredContent.lint.ok` false: `fix_prompt` with `from_lint: true`, or with `fix` in your
   own words. One round is usually enough; a badly wrong prompt is written again instead.
4. Give the user `structuredContent.prompt`.
5. The user renders in ComfyUI next: `stop_bonsai` (only when they want the GPU back).

## The model and the GPU

- `write_prompt`, `describe_image`, `fix_prompt` and `chat` start the model when it is not running and auto-start is
  on (the app's `auto_start`; the `auto_start` argument overrides it for one call). Loading takes
  about 16-20 s for Qwen4 35B A3B; the call waits up to `start_timeout_secs` (300 s).
- A start is refused while other programs (ComfyUI's `python.exe`?) hold more than
  `vram_busy_mb` of GPU memory: the model needs most of the 8 GB (Qwen4 35B A3B about 5.7 GB at its default 128K context, with its experts in RAM). `start_bonsai` with
  `force: true` starts anyway; do that only when the user agrees.
- No tool except `stop_bonsai` stops the model, and it keeps running when the client exits. The
  app's idle auto-stop only covers a model the app started.
- `notifications/cancelled` stops the running call: an answer being written is aborted on the
  server; a start keeps loading in the background.

## Troubleshooting

- Notes and progress go to stderr; clients keep them in their MCP logs. The server log of
  llama-server: `bh3 logs`.
- "Qwen4 35B A3B Uncensored is not running ... (auto_start is off in the settings)" (the message names the model in use):
  call `start_bonsai`, pass
  `auto_start: true`, or turn it on with `bh3 config set auto_start true`.
- "Not starting Qwen4 35B A3B: python.exe (ComfyUI?) uses ..." (the message names the model in use): close ComfyUI, or `start_bonsai` with
  `force: true`.
- No model or Bonsai-demo folder found: `bh3 models use <file.gguf>`, `bh3 install set D:\Bonsai-demo`, or
  add `--bonsai-dir` before `mcp`.
- Try it by hand in PowerShell: `'{"jsonrpc":"2.0","id":1,"method":"tools/list"}' | bh3 mcp`.

Protocol: newline-delimited JSON-RPC 2.0 over stdio, UTF-8; protocol versions 2024-11-05,
2025-03-26 and 2025-06-18 (others get 2025-06-18); the `tools` capability only. A batch (JSON
array) is answered with an array; notifications get no answer.
