# Motion prompts from a reference video

Make an H3 r2v prompt whose clip follows a video - its shots, cuts, camera moves and body movement -
with **your** woman from a picture, or with the same woman remade. The video is `<Video 1>` in the
prompt. This guide is for you to read: Bonsai never sees it. Bonsai's own rules for a video are the
Library item **System prompt - r2v video rules**: the app adds them to the r2v system prompt only
when the request has a reference video, so requests without one do not spend tokens on them.

## 1. What you need
- **The video.** Give the app the **original** file: it only reads the cut times (in seconds) and
  takes stills, so any frame rate works, and the original gives sharper stills. ComfyUI needs a
  **24 fps copy** (section 7). Both give the same cuts: on the test clip 3.04, 4.60, 6.37, 8.04,
  9.81 s from the original and within 0.02 s from the 24 fps copy.
- **ffmpeg** finds the cuts. Settings > `ffmpeg_path`, else `BH3_FFMPEG` or the PATH
  (`winget install ffmpeg`). ComfyUI's venv has one:
  `ComfyUI\.venv\Lib\site-packages\imageio_ffmpeg\binaries\ffmpeg-win-x86_64-v7.1.exe`. The card
  offers **Choose ffmpeg.exe...** when none is found.
- **A picture** of the woman (Motion). Best: one that also shows the place - then its role is
  **Person + place** and the place comes from it too.
- **Bonsai with its vision projector** (mmproj), to describe the picture and the shots.

## 2. The three roles
| Role | Use it when | The prompt gets |
|---|---|---|
| **Motion** (from another person) | another woman's video, your woman | her look and place from the pictures; the video's shots, cuts, camera, movement and body physics; "The person in `<Video 1>` is someone else ... keeps exactly their own body size and proportions" |
| **Same person** (recreate) | remake the video with its own woman | `<Subject 1> is the woman in <Video 1>, ...` (Bonsai describes her once) and the video's place |
| **Camera only** | only the cut times and camera moves | your action, people and place; the video's cuts and camera |

All three are `[reference generation]` with a `<Video 1> (...): weak_reference - ...` retention line.

## 3. Step by step (Write, r2v)
1. **Picture.** Add reference -> your woman, role **Person** or **Person + place**. Bonsai describes
   her. **Read the text**: her figure (bust, waist, hips) and her outfit are all H3 knows about
   her body - correct them in your own words when Bonsai got them wrong (it once said "slim
   build" for a very full figure).
2. **Video.** Reference video card -> **Add a video** (or drop it on the card) and pick the role.
   ffmpeg finds the cuts in under a second, each shot gets one still of three frames, and the clip
   length is set to the longest that fits the video (11.75 s -> 11 s, real 11.54 s; **Use N s**
   puts it back). With "Describe pictures automatically" on, Bonsai describes every shot (~10 s
   each); else press **Describe shots**.
3. **Check every shot text** - the step that matters most. Bonsai reads the movement well, but:
   - it calls almost every shot **"medium shot, eye level"**. Write the real framing: *close-up*
     (head and shoulders), *medium shot* (to the waist or thighs), *wide full-body shot* (head to
     feet), *rear view*, *low angle* (looking up, sky behind her);
   - camera moves are hit or miss: check *static, push in, pull back, pan, tracking*;
   - it may name the video's ground or water ("on grass", "toward the water") - delete it (the
     prompt leaves it out anyway);
   - it may describe a head turn when her head is out of frame - write what moves (hips, arms).

   A good shot text, 1-3 sentences: *Wide full-body shot, eye level, static. The woman stands in
   place, sways her hips and opens her right arm to the side, then turns toward the camera.*
   A cut in the wrong place: change its time, remove it (x), or **Add shot** for one ffmpeg
   missed (two shots of the same brightness can be missed); **Find shots** runs ffmpeg again.
4. **LoRAs.** Add your saved LoRAs in the LoRAs panel (Breastplay jiggle, Slop bounce ...). With a
   video, the request asks for a trigger in **every shot** and every trigger at least once; the
   check reports a missing one as an error.
5. **Write prompt** (Ctrl+Enter), about 50 s. Write waits while ffmpeg or Bonsai still work on the
   video. The request lists the shots with their cut times and the exact sentences to copy.
6. **Check panel.** Expect about 98. A good motion prompt has: `[reference generation]`; the
   "someone else ... own body size and proportions" sentence in the summary; a `<Video 1>`
   retention line; one `[Shot N]` per shot opening at the video's cut time; every trigger. 600-730
   words is common (the guide's target is 350-500): only a hint, nothing is cut.
7. **Fix** in the Fix workspace: **Fix from check**, the **LoRAs** card (**Add** a saved LoRA or
   **Remove** one - Bonsai rewrites only that LoRA's sentences), or your own words. Use **Two
   steps** with thinking **Off**: about a minute; medium or high thinking ran out of 8,000 tokens
   on these long prompts.

## 4. What Bonsai does well and where it slips (tested on a 6-shot clip)
| Right | Check |
|---|---|
| all cuts at the frame, the clip length that fits | shot size and camera height of each shot |
| her look, figure and place from the picture | camera moves (one run caught a pull-back, the next missed it) |
| the video's woman kept out, word for word | a head turn written for a hidden head |
| one shot per cut, at its time | the picture's text: figure and outfit |
| a jiggle trigger in every shot, all triggers used | length over 500 words |

Measured on the 8 GB laptop: Bonsai starts in ~12 s, the picture ~12 s, six shots ~60 s, the
prompt ~50 s. Four prompts in a row scored 98.

## 5. The checks for a video
| Code | Means |
|---|---|
| `video-shot-count` | the prompt has a different number of shots than the video |
| `video-cut-time` | a shot opens more than 0.25 s from the video's cut |
| `unused-video` | `<Video 1>` is never named |
| `video-out-of-range` | `<Video 2>` or more (only one video is loaded) |
| `video-person-not-excluded` | Motion: nothing says the video's woman is someone else |
| `video-person-as-subject` | Motion / Camera: a person is defined from `<Video 1>` |
| `video-subject-missing` | Same person: no subject comes from `<Video 1>` |
| `missing-retention` | no `<Video 1> (...): weak_reference - ...` line |
| `bad-task-tag` | `[video editing]` / `[video continuation]`: a reference video is `[reference generation]` |

## 6. Nodes, command line, MCP
- **Nodes:** a **Video** node into the Shot's Video input; its Properties show the same card; Run
  describes the shots without text first.
- **bh3:** `bh3 video clip.mp4 --role motion --describe` (shots, cut times, `suggested_duration`);
  `bh3 write --mode r2v --video clip.mp4 --video-role motion --describe --lora "Breastplay jiggle"
  --request "Ref 1: <her> (person). 11 s."`; `bh3 lint --file p.txt --video-role motion
  --video-cuts "3.04, 4.6, 6.37"`; `bh3 fix --last --remove-lora "Slop bounce"`.
- **MCP:** `scan_video`; `write_prompt` with `video` and `video_role`; `fix_prompt` with `loras` /
  `remove_loras`.

## 7. In ComfyUI
- **Motion video = the 24 fps copy.** H3 reads every frame as 1/24 s: a 29.97 fps video plays about
  25 % slower and the cuts land late. Size it down: 512x768 for a 2:3 clip.
- **The same part of the video** in the app and in ComfyUI: trim both the same way (the workflow's
  "Start in the motion video" and slice), or the cut times no longer match.
- **Duration:** the app's clip length, or up to the video's own length - the shots stay inside it.
- **8 GB laptop:** motion video at 0.1 MP for a 10+ s clip, output 0.2 MP; fans on Max, one render
  at a time.
- **LoRAs:** both jiggle LoRAs at 0.4 together, one alone at 1.0. A LoRA you switch off in
  ComfyUI: take its trigger out too (Fix > LoRAs > Remove).
- Paste the prompt into the workflow's prompt node unchanged.
