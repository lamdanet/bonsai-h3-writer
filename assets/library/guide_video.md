# Motion prompts from a reference video

Make an H3 r2v prompt whose clip follows a video - its shots, cuts, camera moves and body movement -
with **your** woman from a picture, or with the same woman remade. The video is `<Video 1>` in the
prompt. This guide is for you to read: Bonsai never sees it. Bonsai's own rules for a video are the
Library item **System prompt - r2v video rules**: the app adds them to the r2v system prompt only
when the request has a reference video, so requests without one do not spend tokens on them.

## Quick start (5 steps)
1. **Close ComfyUI** (or let it idle with no model loaded): Bonsai needs ~7.7 GB of the 8 GB of
   graphics memory. The Motion page warns when other programs hold it.
2. **Motion** (first in the sidebar): drop **her picture** on the left - best one that also shows the
   place - and drop the **video** whose moves she should copy. The app finds the video's shots.
3. Her feet not in the picture? Click her **shoes** in the yellow box (or type them in Notes).
4. **LoRAs**: tick the ones you load in ComfyUI. The app lists the files in ComfyUI's LoRA folder;
   one without trigger words asks for its description: **Edit**, paste the Civitai page, **Find
   triggers** (or **Ask Bonsai**), Add, Save. Only the phrases that fit a shot's movement go in.
5. Press the big button (**Start Bonsai and write** / **Describe and write** / **Write the
   prompts**): it describes what has no text yet, then writes. The tabs on the right are the three
   prompts - **With the video**, **Without the video**, **Cut prompts** - each with Copy;
   **Save** keeps all of them in a folder with a README. The **In ComfyUI** line says the duration and
   files to load. Afterwards **Stop Bonsai** (under Check) frees the GPU for ComfyUI.

The rest of this guide explains each step and what to correct.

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
| **Motion** (from another person) | another woman's video, your woman | her look and place from the pictures; the video's shots, cuts, camera, movement and body physics; `<Subject 1> is the woman whose look comes from <Picture 1> and whose body movement comes from <Video 1>`; "`<Subject 1>` moves exactly as the person in `<Video 1>` does, beat for beat ... that person is someone else ..." |
| **Same person** (recreate) | remake the video with its own woman | `<Subject 1> is the woman in <Video 1>, ...` (Bonsai describes her once) and the video's place |
| **Camera only** | only the cut times and camera moves | your action, people and place; the video's cuts and camera |

All three are `[reference generation]` with a `<Video 1>` retention line: Motion `attribute_transfer` (the movement goes to your woman, as the guide's marker for a feature moved to another subject), Same person and Camera only `weak_reference`.

## 3. Step by step (the Motion workspace)
The **Motion** workspace (first in the sidebar) has only what this needs: her picture, the video
card, LoRAs and notes on the left, the prompts on the right, and one button on top. It has its own
form, prompt and draft - nothing typed on Write shows up here. The video is only there: Write has no
video card and never sends it (the other roles, Same person and Camera only, are in a Video node in
Nodes).

1. **Picture.** Drop your woman's picture on the left (or Add a picture), role **Person** or
   **Person + place**. Bonsai describes
   her in a fixed order: her age as a number, her hair and how it is worn (loose, ponytail, bun)
   and the bangs, skin, eyes and lips, her figure, each garment (a dress, or a top and a skirt)
   with its knit, fit, sleeves, neckline, buttons and length, the shoes or "feet not visible", the
   jewellery's shapes and the nail colours. **Read the text**: her figure (bust, waist, hips) and
   her outfit are all H3 knows about her body - correct them in your own words when Bonsai got them
   wrong (it once said "slim build" for a very full figure). Feet not in the picture: write her
   shoes in Notes ("white high heels"), or she may take the video woman's bare feet.
   On the Motion page a new picture is **Person + place** by itself (the video's place is never used,
   so the place comes from her picture); a Person picture shows "No place yet" with a **Use Person +
   place** button. With **Person + place** she is the one subject, `<Subject 1>`, which ends "Preserve her
   exact identity, face, hairstyle, body proportions, <her clothes>."; the place is told in the
   summary and the shots.
2. **Video.** Reference video card -> **Add a video** (or drop it on the card).
   ffmpeg finds the cuts in under a second, each shot gets one still of three frames, and the clip
   length is set to the longest that fits the video (11.75 s -> 11 s, real 11.54 s; **Use N s**
   puts it back). With "Describe pictures automatically" on, Bonsai describes every shot (~35 s
   each: the framing, then the movement); else press **Describe shots**.
3. **Check every shot text** - the step that matters most. Each text starts with the framing,
   which Bonsai picks from fixed choices on big frames of the shot (the middle frame for size,
   facing and camera height; the start and end frames for a size change), then the movement from
   the shot's still: *Medium shot from the thighs up, facing the camera, eye level; the camera
   pulls back to a wide full-body shot. The woman ...* On the test clip 5 of 6 framings were right
   (before: "medium shot, eye level" for every shot). Check:
   - a **low angle** (looking up, only sky behind her) can be missed - write it in;
   - **steady framing** only means the size stays: a pan or tracking shot is not found - write it;
   - **a small step** may be invented where she stands in place, and a leg cross read as a step;
   - the video's ground or water ("on grass") - delete it (the prompt leaves it out anyway).

   A good shot text, 1-3 sentences: *Wide full-body shot, facing the camera, eye level, steady
   framing. The woman stands in place, sways her hips and opens her right arm to the side, then
   turns toward the camera.*
   A cut in the wrong place: change its time, remove it (x), or **Add shot** for one ffmpeg
   missed (two shots of the same brightness can be missed); **Find shots** runs ffmpeg again.
4. **LoRAs.** Add your saved LoRAs in the LoRAs panel (Breastplay jiggle, Slop bounce ...). With a
   video, the request gives **each shot one trigger phrase, in turn** (shot 1 the first phrase,
   shot 2 the second ...), so every phrase is used and none piles up in one shot (asked only for
   "a trigger in every shot", Bonsai left Slop out and wrote one phrase four times into a shot).
   The check reports a missing trigger as an error.
5. **Write prompt** (Ctrl+Enter), about 40-60 s. Write waits while ffmpeg or Bonsai still work on
   the video. A motion request is written **section by section** (always from Motion; from Nodes when
   Settings > Prompt writing > Video prompts is ticked): Bonsai writes subject_definitions from the picture text alone, then each shot alone
   with its notes, cut and LoRA phrase (the status line shows "Writing shot 3 of 6"), then the
   soundscape; the app writes the summary, the retention lines, the style sentence and the cut
   times. In one request Bonsai dropped her figure from `<Subject 1>` in 3 of 4 prompts and
   repeated her outfit in every shot; section by section kept the figure and stayed near 500
   words. Her clothes and hair are named in her introduction, and every later shot says where she
   is, her clothes and her hair once ("She is on the grey asphalt path from <Picture 1>, dressed in
   her ..., with her long straight black hair falling past her shoulders."): without them a render
   took the video's lake and the other woman's pigtails in a shot that looked like the video. Write
   waits until her picture gives the place. Thinking stays off: on, it took over 10 minutes and
   heated the GPU to 88 C.
6. **Check panel.** Expect 98-100. A good motion prompt has: `[reference generation]`; the
   "someone else ... own body size and proportions" sentence in the summary; a `<Video 1>`
   retention line; one `[Shot N]` per shot opening at the video's cut time; every trigger. 530-760
   words is common (the guide's target is 350-500): only a hint. Do not ask Bonsai to shorten it -
   in a test it cut only 50 words and dropped `<Subject 1>` from the shots.
7. **Fix** in the Fix workspace: **Fix from check**, the **LoRAs** card (**Add** a saved LoRA or
   **Remove** one - Bonsai rewrites only that LoRA's sentences), or your own words. Use **Two
   steps** with thinking **Off**: about a minute; medium or high thinking ran out of 8,000 tokens
   on these long prompts. To let Bonsai **see** what is wrong, tick the video (and her picture) in
   **Show Bonsai**: each shot goes as one still, labelled with its times, and **Match the video**
   puts a fix into the field that checks every `[Shot N]` against its still (shot size, angle,
   camera move, facing, pose, movement). Six stills and her picture add about 4,000 tokens and a
   minute to each fix.

## 4. What Bonsai does well and where it slips (tested on a 6-shot clip)
| Right | Check |
|---|---|
| all cuts at the frame, the clip length that fits | a low angle (missed in shot 5) |
| shot size, facing and rear view of 5 of 6 shots | pans and tracking (not found) |
| the pull-back of shot 2 (start and end size) | an invented small step |
| her look, outfit and the place as `<Subject 2>` | her figure (one run left it out of `<Subject 1>`) |
| the video's woman kept out, word for word | length over 500 words |
| one shot per cut, at its time; each shot its own trigger | |

Measured on the 8 GB laptop: Bonsai starts in ~12 s, the picture ~15 s, six shots ~3.5 min, the
prompt ~70 s. Four prompts in a row scored 98, 98, 96 and 100.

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
| `missing-retention` | no `<Video 1> (...): ...` retention line |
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
- **Duration and video = the "In ComfyUI:" line of the Motion page.** The prompt has a `[Shot N]`
  only for the shots inside its length: an 11.5 s render with the 6-shot video from a 9 s prompt
  (5 shots, from the 9.98 s trim) had 2 s with no words, and H3 copied the video's lake and
  pigtails there. Want the longer clip: load that video in the app and write the prompt again.
- **The video's place shows up:** the prompt must name her place in every shot ("She is on the ...
  path from <Picture 1>"); Motion writes it once her picture is Person + place.
- **8 GB laptop:** motion video at 0.1 MP for a 10+ s clip, output 0.2 MP; fans on Max, one render
  at a time.
- **LoRAs:** both jiggle LoRAs at 0.4 together, one alone at 1.0. A LoRA you switch off in
  ComfyUI: take its trigger out too (Fix > LoRAs > Remove).
- **Her clothes vanish:** the prompt names her outfit in every shot ("She is dressed in her ...")
  and in the summary and retention line; check those are there. Then render the same seed with
  both LoRAs at 0: clothes that stay mean the LoRAs take them off - use 0.2-0.25 each, or one
  LoRA. A reference video with a lot of bare skin (a bikini) pulls the same way.
- Paste the prompt into the workflow's prompt node unchanged.

## 8. Worked example: your woman, another woman's moves
Tested in the app with an 11.75 s clip of a woman in a pink bikini posing by a lake (6 shots) and a
photo of another woman in a white ribbed top and pencil skirt on a campus path. Goal: the woman
from the photo does exactly the clip's moves, on her own path, with jiggle.

**1. Motion workspace.** Drop the photo on the left: it becomes **Person + place** (it shows the
path too). Bonsai writes (~15 s):
> a young woman with long straight black hair and fair skin ... She wears a white short-sleeved
> ribbed top with a deep V-neckline and a row of small white buttons, the fabric stretched over a
> very full bust. Below, a tight white midi skirt hugs her wide hips and full thighs ... a thin
> silver necklace and small earrings. The setting is an outdoor paved walkway beside a building
> with reddish-brown walls and green shrubs, under soft diffused daylight.

Check the figure and the outfit - add what is missing (here: *white pointed-toe high heels*).

**2. Reference video card -> Add a video** -> the original clip, role **Motion**. In under a second:
`11.75 s · clips up to 11 s fit it`, six shots at 0, 3.04, 4.60, 6.37, 8.04, 9.81 s, and the clip
length goes to 11 s. Bonsai describes the six shots (~3.5 min).

**3. Correct the shot texts.** What Bonsai wrote, and what the clip really shows:

| Shot | Bonsai | Correct it? |
|---|---|---|
| 1 | Medium shot from the thighs up, at a three-quarter angle, eye level, steady framing. The woman ... raises both arms overhead while tilting her head back | right |
| 2 | Medium shot from the thighs up, facing the camera, eye level; the camera pulls back to a wide full-body shot. ... hands behind her head ... takes one small step to the right | the step is a leg cross: *crosses one leg in front of the other* |
| 3 | Medium shot from the thighs up, at a three-quarter angle ... both hands resting on her lower belly ... small hip sway | right (the clip is closer to a side view) |
| 4 | Wide full-body shot, facing the camera, eye level, steady framing. The woman stands in place, her right arm sweeping outward ... | right |
| 5 | Medium shot from the thighs up, at a three-quarter angle, eye level ... pivots her torso to the right, turning her head to look over her shoulder | the camera is low: *low angle looking up, sky behind her* |
| 6 | Medium shot from the thighs up, from behind (rear view), eye level, steady framing. ... hips sway gently from side to side | right |

**4. LoRAs card:** tick **Breastplay jiggle** and **Slop bounce**. The card says which phrase goes
into which shot: the sway shots get "causing her breasts to jiggle side to side", a shot that sways
and raises its arms gets "breasts bounce, shake, jiggle and sway"; "bounce up and down" stays out
when no shot is a step or a jump.

**5. Write prompt.** What Bonsai gets (Text tab), shortened:
```text
Ref 1: <her description> (person and place). Use the place from Ref 1.
Video 1: motion reference - another person, who never appears in the clip. Copy its shots, cuts, camera moves and timing, and its body movement beat for beat onto the person of the clip. ...
Write in the summary: "<Subject 1> moves exactly as the person in <Video 1> does, beat for beat, ... keeps exactly their own body size and proportions."
Write in retention_analysis: "<Video 1> (shots, cuts, camera moves and movement): attribute_transfer - ..."
Video 1 shots (one [Shot N] for each, opening at its cut time; about 70 words per shot, in the place of the pictures, without describing the person's looks or clothes again):
Shot 1: Medium shot from the thighs up, at a three-quarter angle, eye level, steady framing. The woman ...
Shot 2 (cut at 00:03.036): Medium shot from the thighs up, facing the camera, eye level; the camera pulls back to a wide full-body shot. ...
...
11 s (real length 11.54 s), 5 cuts as in Video 1. Style: natural live-action look, soft daylight, true colours.
LoRA "Breastplay jiggle" trigger words, write each one word for word in the description: "causing her breasts to jiggle side to side"; "causing her breasts to bounce up and down". ...
LoRA "Slop bounce" trigger words, ...: "breasts bounce, shake, jiggle and sway". ...
Per shot, put its LoRA phrase word for word into that [Shot N], once, tied to the shot's movement: Shot 1 "causing her breasts to jiggle side to side"; Shot 2 "causing her breasts to bounce up and down"; Shot 3 "breasts bounce, shake, jiggle and sway"; Shot 4 "causing her breasts to jiggle side to side"; ...
```
and the video rules after the r2v system prompt. ~70 s later, score 100 (530 words). The prompt,
shortened:
```text
subject_definitions:
<Subject 1> is the woman in <Picture 1>, a young woman with long straight black hair and fair skin, wearing a white short-sleeved ribbed top with a deep V-neckline and a row of small white buttons, a tight white midi skirt, ... a thin silver necklace and small earrings.
<Subject 2> is the outdoor paved walkway environment in <Picture 1>, beside a building with reddish-brown walls and green shrubs under soft diffused daylight.

summary:
[reference generation] <Subject 1> moves exactly as the person in <Video 1> does, beat for beat, with the same turns, arm and leg moves, poses and timing; that person is someone else, and their face, hair, figure, clothes and place do not appear, and <Subject 1> keeps exactly their own body size and proportions. ...

retention_analysis:
<Subject 1> (appears in [Shot 1], ... [Shot 6]): fully_preserved - ...
<Subject 2> (appears in [Shot 1], ... [Shot 6]): fully_preserved - ...
<Video 1> (shots, cuts, camera moves and movement): attribute_transfer - the body movement, poses, timing and body physics of the person in <Video 1> are transferred to <Subject 1>, and the shots, cut times and camera moves are kept.

detailed_description:
The target video is a natural live-action look with soft daylight, true colours, a 50mm lens and shallow depth of field. No subtitles, captions, text, watermarks or logos.
[Shot 1] A medium shot from the thighs up, at a three-quarter angle, eye level, steady framing. <Subject 1>, the woman from <Picture 1>, stands in <Subject 2> ... raises both arms overhead while tilting her head back and gazing upward, ... causing her breasts to jiggle side to side.
[Shot 2] At 00:03.036, the camera cuts to a medium shot from the thighs up, facing the camera, eye level, then the camera pulls back to a wide full-body shot. ... causing her breasts to bounce up and down.
...
[Shot 6] At 00:09.810, the camera cuts to a medium shot from the thighs up, from behind (rear view), eye level, steady framing. ... and as she sways, her breasts bounce, shake, jiggle and sway.
```

**6. Before you render, check:** score 90+; the "moves exactly as" summary sentence and the `attribute_transfer` line; one `[Shot N]` per shot at
00:03.036, 00:04.605 ...; her figure and outfit (this run left her figure out of `<Subject 1>`:
add *a very full figure with a heavy chest, a narrow waist and wide hips*); no grass, lake or
bikini; a trigger in every shot.
Something off: Fix workspace -> Fix from check, or your own fix (*"In [Shot 4] she stands in a
wide full-body shot."*). A shot that does not match the video: tick the video in **Show Bonsai**
and send **Match the video**.

**7. ComfyUI:** the motion transfer workflow, Picture 1 = the photo, Motion video = the 24 fps
copy, duration 11 (or 11.5 - inside the video), 0.2 MP, motion video 0.1 MP, Breastplay 0.4 +
Slop 0.4, the prompt pasted into the prompt node. First test: the same steps with a 3-4 s piece
of the clip (trim both copies the same) before the whole 11 s.

## 9. The ideal prompt for this example, and what Bonsai's needs
Written by hand from five frames of every shot and the photo (score 100, 451-word description,
all checks with the video's cuts and both LoRAs). Use it as the target when you check Bonsai's.

```text
subject_definitions:
<Subject 1> is the woman whose look comes from <Picture 1> and whose body movement comes from <Video 1>, an adult woman in her mid-twenties with long straight black hair worn loose over her shoulders, soft wispy bangs, fair skin and soft pink lips. She has a very full, extremely curvy, soft figure with a heavy chest, a narrow waist and wide hips, and wears a white tightly fitted ribbed-knit midi dress with short sleeves, a deep V neckline above a row of small white buttons, a snug pencil skirt below the knees, white pointed-toe high heels, a thin silver necklace and long white nails with pastel pink accents.
<Subject 2> is the campus path environment in <Picture 1>, with a grey asphalt path, low concrete curbs, fallen leaves, trimmed green hedges, young trees and a red-brown building with tall windows under soft overcast daylight.

summary:
[reference generation] <Subject 1> moves exactly as the person in <Video 1> does, beat for beat, with the same turns, arm and leg moves, poses and timing; that person is someone else, and their face, hair, figure, clothes and place do not appear, and <Subject 1> keeps exactly their own body size and proportions. The target video shows <Subject 1> posing on the path of <Subject 2> in six shots that follow the cuts, camera and movement of <Video 1>.

retention_analysis:
<Subject 1> (appears in [Shot 1] to [Shot 6]): fully_preserved - her face, loose black hair with bangs, full curvy figure, white ribbed-knit dress with its buttons and V neckline, white heels, necklace and nails are retained.
<Subject 2> (appears in [Shot 1] to [Shot 6]): fully_preserved - the asphalt path, curbs, hedges, young trees and red-brown building are retained in soft overcast daylight.
<Video 1> (shots, cuts, camera moves and movement): attribute_transfer - the body movement, poses, timing and body physics of the person in <Video 1> are transferred to <Subject 1>, and the shots, cut times and camera moves are kept.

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

Bonsai's prompt above, with nothing corrected by hand, against the ideal (the earlier app, before
the framing questions, the outfit text, the place subject and the LoRA plan, in brackets):

| | Bonsai (score 100) | Ideal | What to do in the app |
|---|---|---|---|
| Format, cut times, `[reference generation]`, the "someone else" sentence, the `<Video 1>` line | right | same | nothing |
| Her look and place | V neckline, buttons, midi skirt, necklace; the walkway as `<Subject 2>` (before: no outfit details, the place inside Subject 1) | the same plus white heels | add what the photo hides (heels) to the picture text |
| Her figure | left out of `<Subject 1>` in this run, in the others "very full bust, wide hips and full thighs" | "very full, extremely curvy, soft figure with a heavy chest, a narrow waist and wide hips" | check `<Subject 1>` says it; Fix: *"Add her figure to <Subject 1>: ..."* |
| Shot framing | right in shots 1-4 and 6 (before: "medium shot at eye level" in all) | close-up / medium / wide full-body / low angle / close rear view per shot | write *low angle* into shot 5's text |
| Camera | the pull-back of shot 2, steady elsewhere (before: an invented push-in, the pull-back missed) | the same | nothing |
| Moves | hands on her lower belly, she stands in place in shot 4; a small step in shot 2 | the leg cross in shot 2 | correct shot 2's text |
| Jiggle | each shot its own phrase, every phrase twice (before: Slop once, one phrase 4 times in a shot) | every shot tied to its own move | nothing |
| Length | 530 words (other runs up to 760) | 451 words | nothing: only a hint |

In short: the app now gets the structure, the framing of most shots, the camera move, the outfit,
the place and the LoRAs right by itself; check the low angle, small steps and her figure.
