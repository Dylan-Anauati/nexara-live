# Midulive guide

## Getting started

1. Open **Settings → Stream** (`⌘,`), paste the stream key of each platform and turn it on. For Twitch and YouTube, **Connect** fills it in for you.
2. Add sources with **+** in the Sources panel. Drag them in the preview to move and resize (they snap to edges and center; hold `Shift` to resize freely).
3. Hold **Start Streaming** until it fills up (or press `⇧⌘S`). Stopping works the same way.

macOS asks for camera, microphone and screen recording permission the first time each one is used.

## Shortcuts

| Keys | Action |
| --- | --- |
| `⇧⌘S` | Start / stop streaming |
| `⇧⌘R` | Start / stop recording |
| `⌘1` … `⌘9` | Switch scene |
| `⌘,` | Settings |
| `⌘Z` / `⇧⌘Z` | Undo / redo |
| `⌘C` / `⌘V` | Copy / paste a scene or source |
| Arrows | Nudge the selected source |
| `⌘+` / `⌘-` | Chat text size |

On Windows, use `Ctrl` where these say `⌘` (for example `Ctrl+Shift+S`).

## Destinations

| Platform | Where to find the key | Notes |
| --- | --- | --- |
| YouTube | **Connect to YouTube**, or YouTube Studio → Go live | Supports HEVC |
| Twitch | **Connect to Twitch**, or Creator Dashboard → Settings → Stream | Up to 8500 kbps. Enhanced Broadcasting optional |
| Kick | Dashboard → Settings → Stream URL & Key | Use the server URL Kick gives you |
| Instagram | instagram.com → Create → Live video | Vertical. Audio is sent at 44.1 kHz, as Instagram requires |
| TikTok | LIVE Studio / LIVE Producer | Needs RTMP access on your account; paste the server URL too |
| X | Media Studio → Producer → Sources | Requires Premium |

The **Destinations** switches work mid-stream: turning one on joins it right away, turning one off asks first and the rest keep streaming. A destination that drops retries after 1, 2, 4 and 8 s, then every 10 s.

## Vertical canvas

Turn it on in **Settings → Video** (1080×1920, 720×1280 or 4:5). It has its own position, crop and visibility for every source, and is encoded separately. In **Settings → Stream**, pick which destinations get it (Instagram and TikTok switch to it automatically). The top bar switches which canvas the preview shows and edits. Recording always uses the main canvas.

**YouTube horizontal and vertical at once**: in **Settings → Stream → YouTube**, set **Canvas** to **Horizontal and vertical** and paste the second key. It's a second output with its own key. It can go out as a separate live stream (YouTube shows it in the Shorts feed) or as part of the same one: in YouTube Studio's vertical preview, choose **Encoder** and that second key, then click **Go live** once both signals arrive. Chat follows both streams in the same panel, your messages go to both and viewer counts add up.

## Twitch

- **Connect to Twitch** (Settings → Stream → Twitch) opens the browser to authorize Midulive; no password is ever typed in the app. The stream key, chat and stream info (title, category, tags, language) appear in the side panel.
- **Enhanced Broadcasting**: Twitch picks the qualities it wants for your Mac; Midulive encodes them all on the Media Engine and sends them over one connection. With **Dual Format** it also sends the vertical canvas.
- **Test mode**: Twitch receives the stream (Enhanced Broadcasting included) but doesn't publish it or notify followers. Check the result in Twitch Inspector.
- Chat moderation commands (`/ban`, `/slow`, `/raid`…) autocomplete as you type.
- **Music live only** (Windows, Settings → Audio → Music): tick one or more programs as music (Spotify and the browser, say). For Twitch, choose **Always**, **Live only** (the default) or **Never**. With **Live only**, viewers hear the music live, but the saved video (VOD) and clips get a second audio track without it, the way OBS's "Twitch VOD Track" does. It works with Enhanced Broadcasting and Dual Format. YouTube and Kick have no such track: there the music is either on or off. Sound from audio or video files added as scene sources is not a program and always goes out; play music from a program to keep it out of the saved video. Recordings always keep the music, plus separate tracks if you turn them on.

Once reconnected with the new permissions, **Polls, rewards…** (Controls) opens the Twitch tools: polls, predictions, channel point rewards (each one can read its message aloud or run an app action), clips with the link copied, and the next ads with a 5-minute snooze. Polls, predictions and rewards need a Twitch Affiliate or Partner channel.

## YouTube

**Connect to YouTube** (Settings → Stream → YouTube) signs in with your Google account, fills in the server and key, and adds the live chat to the side panel while a stream is live.

## Chat

- Click a message to show it on stream, with its author's picture and emojis. Click it again (or its ✕ in the preview) to hide it.
- The **Chat** source shows the latest Twitch and/or YouTube messages on the canvas, in one of several styles (bubbles, panel, transparent, light) with adjustable text, colors and spacing. Without a live chat, the preview shows sample messages that never go out on stream.
- Messages removed by moderators disappear from the canvas too.

## Live extras (Windows)

Settings → Live:

- **Phone control**: scan the QR code with a phone on the same Wi-Fi to get a page with scenes, mic, marks, clips and sounds. Off by default. The page is only served to addresses in your local network, and the code carries a key: don't show it on stream. **Change the code** locks out earlier phones.
- **Chat sounds**: `!name` plays a sound, with an image or GIF if the scene has the **Sound GIFs** source. Each can cost bot points or be limited to mods and VIPs. They can also be a channel point reward or a shortcut.
- **Play the transition**: the **Play the transition** button (Controls), a shortcut or the phone page plays the chosen transition over the current scene without changing it, like a flashbang going off mid-stream.
- **Marks**: the **Mark this moment** button, a shortcut or `!marca name` (mods) saves the time, minus a few seconds. Stream marks appear in its summary, ready to paste as YouTube chapters; recording marks go to a text file next to the video. On Twitch it also creates a stream marker.
- **Raids**: change to a scene and back, greet in chat and give the official Twitch shoutout. Each part is separate, with a minimum of viewers.
- **Automatic clips**: when you shout or the chat speeds up, it saves the replay, creates a Twitch clip, or both.
- **Automatic captions**: the **Captions** source writes what you say. Speech recognition (whisper.cpp) runs on your PC; the model is downloaded once, 59 or 190 MB.

Sources → + → Animations adds the **prize wheel**, **stream boss**, **leaderboard**, **Twitch vote**, **end credits**, **captions** and **sound GIFs**.

## Phone as a camera (Windows)

Sources → + → **Phone** shows a QR code. Scan it once with NEXARA LIVE for Android ("My PC") and the phone's camera and mic arrive as one more source, encrypted, over your home network. It finds the PC again if its address changes.

- The rotate button on the phone switches between landscape and portrait, also while connected. A portrait image keeps its shape inside the source's box.
- The phone hears everything around it: its voice filter (the waves button in the mixer, on by default) removes background noise and evens out the volume, like the PC microphone's noise reduction and voice processing.
- The headphones button in the mixer plays the phone (or the microphone) on this PC, so you can check how it sounds. Only you hear it, even while it is muted. Use headphones to avoid feedback.
- With a weak signal the phone lowers the quality by itself, down to 480p, and raises it again. The source keeps its size and crop.
- **Outside, on mobile data**: the phone first looks for the PC on the home network for 2 seconds; if it isn't there, it meets the PC over the internet through NEXARA's meeting service and opens a direct path between the two. Video and sound never go through the service, and it can't read what the two exchange. The source shows "Connected · direct" or "Connected · Wi-Fi", and the phone shows the path and the data used so far. If the network changes (Wi-Fi to data), the phone finds the PC again by itself.
- Some networks don't let the two meet directly. The phone then says so and offers to stream from the phone instead.
- **Test connection** (phone Settings → My PC): with Wi-Fi off, it measures for 30 seconds and tells you whether 1080p, 720p or 480p will come through from that place, or that it won't come through well.
- **Remote** on the phone, while connected: scenes, mute the phone, mute the PC, "Be right back", and start or end the stream (two taps). If the PC can't start, the phone says why. Disconnecting with the stream running asks whether to end it, leave "Be right back" or carry on without the phone.
- **I'm going out** (source properties): keeps the PC awake while you're away and checks that the phone is paired, the connection was tested from outside, the destinations are ready and the meeting service is reachable. While the phone is outside, the PC microphone is muted (on by default) and comes back when you return.
- If it drops for 3 seconds while live, the stream changes to the scene you chose, or the source shows "Be right back". It returns after 3 steady seconds. Changing scenes by hand leaves you in control.
- If it doesn't come back, the stream ends after 30 minutes. You can change that or turn it off.
- Its sound is only heard while the source is in the scene on air.
- Other apps that send SRT with H.264 work too: the same window has their details. Don't show the code or the password on stream; **Unpair** changes them.

## Effects and sources

- **Effects** for any source with an image: rounded or circular mask, border, shadow and **background removal** for cameras (no green screen).
- **Scenes** switch with a cut, fade or fade through black, from 150 ms to 1.5 s.
- **Browser source**: any `http(s)` URL or local HTML file, with a transparent background and custom CSS, at 10–60 fps. It only runs while visible in some scene. Its sound goes to the stream and the recordings; turn it off per source (Windows).
- **Goal**: a bar that fills with your channel's total followers (live), new followers, subs or donations.
- **PNGtuber** (Windows): a drawn character that opens its mouth when your microphone picks up your voice. Give it a quiet image, and optionally talking, blink and blink-while-talking images (transparent PNGs, all the same size). It blinks every few seconds and does a little hop when you start talking. If background noise opens its mouth, lower the sensitivity; a muted microphone keeps it quiet.
- **Avatar via Spout2** (Windows): what VTube Studio, VSeeFace, Warudo, VNyan or any other Spout2 sender draws, with its transparent background and no delay. No green screen and no window capture. Turn on Spout2 output in that program (VTube Studio: Settings → Spout2; VSeeFace: Settings → Spout2 output) and leave its background transparent. Pick the program in the source, or leave "The one active in Spout". Both programs must run on the same graphics card.
- **Avatar on both canvases**: a PNGtuber or Spout2 avatar is one source with its own place on each canvas, received and drawn once. On the vertical canvas it goes big, centered and at the bottom (a Spout2 window spills over the sides, which are transparent, so the character fills the width). **Place in vertical** in the source puts it back there. Both canvases blink at the same moment.
- **Vtuber expressions** (Settings → Live): name them, and each one can change the PNGtuber's images (pick them in the PNGtuber source) and trigger a VTube Studio hotkey. They last until triggered again or a few seconds. Trigger them with a shortcut (Settings → General), from the phone page or with a Twitch channel points reward. For VTube Studio, turn on its API (Settings → Start API), switch on "Connect to VTube Studio" in NEXARA and accept the prompt VTube Studio shows the first time.
- **Screen captures leave out macOS notifications** (banners and Notification Center), so a private message never shows up on stream or in a recording. You still see them. Turn it off in Settings → General. Windows can't keep its notifications out of a capture, so there the same row opens the Do not disturb settings: turn it on before you go live.

## Recording

`⇧⌘R` records to MP4 or FLV, reusing the stream's encoded video (no second encode). The MP4 is finalized every few minutes, so a crash or power cut keeps everything up to that point. Recording stops cleanly if less than 2 GB of disk space is left.

## Staying live

- **Adaptive bitrate**: if your upload can't keep up, the bitrate drops until the network recovers, then climbs back. A single slow destination drops frames without hurting the others.
- **Bitrate watch**: the bitrate naturally falls when the picture is calm. If it falls because of the connection, missing frames or the encoder, a notice says so, and the stream summary shows the average, the lowest point and the cause for each destination. The log keeps one line per minute.
- Cameras, microphones, screen and system audio captures reopen by themselves if macOS stops them or a device is unplugged. A lost encoder session is recreated without cutting the stream.
- **Pre-flight checks** warn about a muted or silent mic, a black source or a destination without a key.
- **Controls → Resync audio and video** flushes the send queues and restarts from a keyframe.
- The status bar shows GPU usage and whether compositing and encoding really run on the GPU and hardware. Click it for details and one-click fixes.

## Backup (Windows)

**Settings → General → Backup** saves scenes, images, alerts, transitions, the bot, points and history to one `.nexaralive` file, without keys or accounts, and restores it here or on another PC. The same place imports your OBS Studio setup.

## Importing from OBS

With Midulive closed:

```sh
/Applications/Midulive.app/Contents/MacOS/midulive --import-obs --dry-run   # preview
/Applications/Midulive.app/Contents/MacOS/midulive --import-obs             # import
```

Imports the active OBS profile and scene collection: canvas, encoder, bitrates, recording folder, stream service, Aitum Multistream outputs, microphone and the main canvas's scenes and sources. Your previous settings are backed up first, and a report lists anything without an equivalent. `--obs-dir <folder>` reads another OBS installation.

## Files

- Settings: `~/Library/Application Support/Midulive/config.json` (permissions `600`: it holds your stream keys).
- Log: `~/Library/Logs/Midulive/midulive.log`.
