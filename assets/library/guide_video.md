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

## 8. Worked example: your woman, another woman's moves
Tested in the app with an 11.75 s clip of a woman in a pink bikini posing by a lake (6 shots) and a
photo of another woman in a white ribbed top and pencil skirt on a campus path. Goal: the woman
from the photo does exactly the clip's moves, on her own path, with jiggle.

**1. Write workspace, mode r2v.** Add reference -> the photo, role **Person + place** (it shows the
path too). Bonsai writes (~12 s):
> a young woman with long straight black hair and fair skin, wearing a white short-sleeved ribbed
> top and a white pencil skirt, ... her chest very full ..., her waist narrow and hips wide, ...
> standing on a paved path outdoors with a red brick building and green trees in the background

Check the figure and the outfit - add what is missing (here: *white pointed-toe heels*).

**2. Reference video card -> Add a video** -> the original clip, role **Motion**. In under a second:
`11.75 s · clips up to 11 s fit it`, six shots at 0, 3.04, 4.60, 6.37, 8.04, 9.81 s, and the clip
length goes to 11 s. Bonsai describes the six shots (~60 s).

**3. Correct the shot texts.** What Bonsai wrote, and what the clip really shows:

| Shot | Bonsai | Corrected |
|---|---|---|
| 1 | Medium shot, eye level, static. The woman stands in profile ... raises both arms overhead, tilts her head back | Medium shot from the thighs up, three-quarter front, eye level, static. The woman sways and spreads both arms out, then raises them overhead and looks up. |
| 2 | Medium shot, eye level, static. ... hands behind her head ... crosses one leg over the other | Close shot, both hands behind her head; the camera pulls back fast to a wide full-body shot as she crosses one leg in front of the other. |
| 3 | ... with a slow push in. She stands in profile, hands on her hips | Medium side view, static. Hands on her stomach, she turns her head and shoulders toward the camera. |
| 4 | Medium shot ... The woman stands on grass ... raises her right arm outward | Wide full-body shot, eye level, static. She stands in place, sways her hips and opens her right arm to the side. |
| 5 | Medium shot, eye level, static. ... turns her body to the right | Low-angle shot from waist height looking up at her. She turns her body to the right and looks back down into the camera. |
| 6 | Medium shot, eye level, static. ... back to the camera | Close rear view at hip height, static. Her back to the camera, she shifts her hips from side to side. |

**4. LoRAs panel:** Use **Breastplay jiggle** and **Slop bounce**.

**5. Write prompt.** What Bonsai gets (Text tab), shortened:
```text
Ref 1: <her description> (person and place). Use the place from Ref 1.
Video 1: motion reference - another person, who never appears in the clip. Copy only its shots, cuts, camera moves, body movement, timing and body physics. ...
Write in the summary: "The person in <Video 1> is someone else ... keeps exactly their own body size and proportions."
Write in retention_analysis: "<Video 1> (shots, cuts, camera moves and movement): weak_reference - ..."
Video 1 shots (one [Shot N] for each, opening at its cut time; about 70 words per shot, in the place of the pictures):
Shot 1: Medium shot from the thighs up, three-quarter front ...
Shot 2 (cut at 00:03.036): Close shot, both hands behind her head; the camera pulls back fast ...
...
11 s (real length 11.54 s), 5 cuts as in Video 1. Style: natural live-action look, soft daylight, true colours.
LoRA "Breastplay jiggle" trigger words, write each one word for word in the description: "causing her breasts to jiggle side to side"; "causing her breasts to bounce up and down". ...
LoRA "Slop bounce" trigger words, ...: "breasts bounce, shake, jiggle and sway". ...
Put at least one LoRA trigger phrase into every [Shot N], tied to that shot's movement, and use every trigger phrase at least once.
```
and the video rules after the r2v system prompt. ~50 s later, score 98. The prompt, shortened:
```text
summary:
[reference generation] The person in <Video 1> is someone else and only a reference for the shots, camera, movement and body physics; their face, hair, figure, clothes and place do not appear, and the person from the pictures keeps exactly their own body size and proportions. The target video shows <Subject 1> on a paved path ...

retention_analysis:
<Subject 1> (appears in [Shot 1], ... [Shot 6]): fully_preserved - her long straight black hair, ... full chest, narrow waist, wide hips ... are retained in every shot.
<Video 1> (shots, cuts, camera moves and movement): weak_reference - only the shots, cut times, camera moves, body movement, timing and body physics are kept.

detailed_description:
The target video is a natural live-action clip ... No subtitles, captions, text, watermarks or logos.
[Shot 1] A medium shot at eye level frames <Subject 1>, the woman from <Picture 1>, ... she raises both arms overhead, tilts her head back, ... causing her breasts to jiggle side to side. ...
[Shot 2] At 00:03.036, the camera cuts to ... She shifts her weight, crosses one leg over the other, ... causing her breasts to bounce up and down, ...
...
[Shot 6] At 00:09.810, the camera cuts to ... She shifts her weight, turning her hips slightly to the right, then back, ... causing her breasts to bounce up and down. ... As she sways, her breasts bounce, shake, jiggle and sway, ...
```

**6. Before you render, check:** score 90+; the "someone else" sentence; one `[Shot N]` per shot at
00:03.036, 00:04.605 ...; her figure and outfit; no grass, lake or bikini; a trigger in every shot.
Something off: Fix workspace -> Fix from check, or your own fix (*"In [Shot 4] she stands in a
wide full-body shot."*).

**7. ComfyUI:** the motion transfer workflow, Picture 1 = the photo, Motion video = the 24 fps
copy, duration 11 (or 11.5 - inside the video), 0.2 MP, motion video 0.1 MP, Breastplay 0.4 +
Slop 0.4, the prompt pasted into the prompt node. First test: the same steps with a 3-4 s piece
of the clip (trim both copies the same) before the whole 11 s.

## 9. The ideal prompt for this example, and what Bonsai's needs
Written by hand from five frames of every shot and the photo (score 100, 451-word description,
all checks with the video's cuts and both LoRAs). Use it as the target when you check Bonsai's.

```text
subject_definitions:
<Subject 1> is the woman in <Picture 1>, an adult woman in her mid-twenties with long straight black hair worn loose over her shoulders, soft wispy bangs, fair skin and soft pink lips. She has a very full, extremely curvy, soft figure with a heavy chest, a narrow waist and wide hips, and wears a white tightly fitted ribbed-knit midi dress with short sleeves, a deep V neckline above a row of small white buttons, a snug pencil skirt below the knees, white pointed-toe high heels, a thin silver necklace and long white nails with pastel pink accents.
<Subject 2> is the campus path environment in <Picture 1>, with a grey asphalt path, low concrete curbs, fallen leaves, trimmed green hedges, young trees and a red-brown building with tall windows under soft overcast daylight.

summary:
[reference generation] The person in <Video 1> is someone else and only a reference for the shots, camera, movement and body physics; their face, hair, figure, clothes and place do not appear, and the person from the pictures keeps exactly their own body size and proportions. The target video shows <Subject 1> posing on the path of <Subject 2> in six shots that follow the cuts, camera and movement of <Video 1>.

retention_analysis:
<Subject 1> (appears in [Shot 1] to [Shot 6]): fully_preserved - her face, loose black hair with bangs, full curvy figure, white ribbed-knit dress with its buttons and V neckline, white heels, necklace and nails are retained.
<Subject 2> (appears in [Shot 1] to [Shot 6]): fully_preserved - the asphalt path, curbs, hedges, young trees and red-brown building are retained in soft overcast daylight.
<Video 1> (shots, cuts, camera moves and movement): weak_reference - only the shots, cut times, camera moves, body movement, timing and body physics are kept.

detailed_description:
The target video is a photorealistic vertical clip in soft overcast daylight with natural colours and gentle depth of field. No subtitles, captions, text, watermarks or logos.
[Shot 1] A medium shot from the thighs up at a three-quarter front angle, eye level, with a static camera. <Subject 1>, the woman from <Picture 1>, stands on the asphalt path of <Subject 2>, smiling at the camera with her arms low. The woman sways and spreads both arms out to her sides, causing her breasts to jiggle side to side, then lifts both arms high overhead and tilts her head back to look up, causing her breasts to bounce up and down.
[Shot 2] At 00:03.036, the camera cuts to a close frontal shot of her face and chest. She holds both hands behind her head with her lips parted in a short exclamation, and the camera pulls back quickly to a wide full-body shot of her on the path in her white heels. The woman bends one knee across the other and shifts her weight, causing her breasts to bounce up and down.
[Shot 3] At 00:04.605, the camera cuts to a medium side view from the thighs up, with a static camera. She stands turned to her right with both hands resting on her stomach, the hedges and the red-brown building behind her. The woman turns her head and shoulders toward the camera, causing her breasts to jiggle side to side.
[Shot 4] At 00:06.373, the camera cuts to a wide full-body shot at eye level, with a static camera. She stands in place on the path, facing the camera. The woman sways her hips from side to side and opens her right arm out to the side, causing her breasts to jiggle side to side, and as she sways, her breasts bounce, shake, jiggle and sway.
[Shot 5] At 00:08.041, the camera cuts to a low-angle shot from waist height looking up at her against the pale overcast sky, with a static camera. She starts facing the camera, then the woman turns her body to her right and looks back down into the lens with her lips parted, causing her breasts to jiggle side to side.
[Shot 6] At 00:09.810, the camera cuts to a close rear view at hip height, framing her from her shoulders to her upper thighs, with a static camera. Her back is to the camera and her long black hair falls down her back. The woman shifts her hips from side to side and turns her upper body slightly to her left, causing her breasts to bounce up and down, while her breasts bounce, shake, jiggle and sway at the edge of the frame.

overall_soundscape: Quiet outdoor campus ambience with a light breeze in the leaves, distant birdsong, the soft rustle of her dress and the click of her heels on the path.

non_diegetic_music: N/A
```

| | Bonsai (score 98) | Ideal | What to do in the app |
|---|---|---|---|
| Format, cut times, `[reference generation]`, the "someone else" sentence, the `<Video 1>` line | right | same | nothing |
| Her look and place | from the photo, but no heels, no buttons, no V neckline; place in one sentence inside Subject 1 | full outfit, place as its own `<Subject 2>` | add the missing outfit to the picture text; role **Person + place** |
| Her figure | "chest very full ..., waist narrow and hips wide" | the same, plus "keeps exactly their own body size and proportions" in the summary | check the picture text says it |
| Shot framing | every shot "medium shot at eye level" | close-up / medium / wide full-body / low angle / close rear view per shot | correct the shot texts (step 3) |
| Camera | static everywhere, a push-in in shot 3 that is not there | the fast pull-back in shot 2, static elsewhere | correct the shot texts |
| Moves | shot 1 "in profile", shot 3 "hands on her hips" | three-quarter front, hands on her stomach | correct the shot texts |
| Shot 5 | "turns her body to the right" | low angle against the sky, looks back down into the lens | correct the shot text |
| Jiggle | a trigger in every shot, Slop once | every shot tied to its own move; Slop twice (shots 4 and 6) | nothing (the check counts them) |
| Length | 605-733 words | 451 words | nothing: only a hint; or fix "Shorten detailed_description to about 450 words" |
| Extras | "her chest ... protruding from the open top", music added in one run | neither | edit the picture text; `non_diegetic_music: N/A` if you want none |

In short: with the shot texts and the picture text corrected (steps 1 and 3), Bonsai's prompt is
close to the ideal; without them it gets the structure right but the camera wrong.
