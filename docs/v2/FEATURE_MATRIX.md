# Feature matrix

Baseline: SnipClip v1.8.1 (`2fc1955`), checked against its source. Competitors checked 2026-12-28 against their own documentation, changelog or source code.

**Legend:** ● yes · ◐ partial, see note · ○ no · ? no first-party source found, not checked by hand · – not that kind of product

Competitor cells are what the vendor documents, not what we tested. Nothing here is a performance claim; see [BENCHMARKS.md](BENCHMARKS.md).

## Clipboard

| Feature | SnipClip 1.8.1 | Windows Win+V | Ditto | V2 target |
|---|---|---|---|---|
| History size | ● 50–100,000 unpinned | 25 items, 4 MB each [W1] | ● user-set limit [D1] | 100,000+ |
| Survives a restart | ● | ◐ pinned items only [W1] | ● | ● |
| Honours "do not record" clipboard flags | **○** | ● [W2] | ● [D2] | ● |
| Ignore list by app | ● 32 entries | ? | ● [D1] | ●, with password managers preset |
| Full-text search | ◐ popup only; the main window scans | ? | ● | ● both |
| Rich text and copied files kept | ○ plain text and images only | ◐ text, HTML, bitmap [W1] | ● | ● |
| Folders, tags, collections | ○ one pin flag | ○ | ● groups | ● |
| Expiring clips | ○ | ○ | ◐ global expiry [D1] | ● per clip |
| Duplicate handling | ◐ last 8 rows only | ? | ● [D1] | ● content hash |
| Text transformations | ● 21 | ? | ◐ scripting [D3] | ● |
| Paste queue | ◐ multi-select paste | ○ | ? | ● |
| Text expansion | ○ | ○ | ? | ● |
| QR codes | ○ | ○ | ● create [D3] | ● create and read |
| Encrypted at rest | ◐ in v1.8.1 (AUDIT V1); ● on `v2` | ? | ? | ● |
| Backup and restore | **○ broken**, see AUDIT V2 and V3 | ○ | ? | ● |

## Screenshots

| Feature | SnipClip 1.8.1 | ShareX 22.5 [S1][S2] | V2 target |
|---|---|---|---|
| Region | ● one monitor at a time | ● | ● across monitors |
| Window / monitor / full screen | ○ | ● | ● |
| Scrolling | ○ | ● | ● |
| Magnifier | ○ | ● | ● |
| OCR | ● Windows OCR | ● | ●, indexed for search |
| Arrow, shapes, steps, highlight | ● | ● | ● |
| Text tool | ○ | ● | ● |
| Move or edit placed items | ○ | ● | ● |
| Redaction | ◐ solid fill is sound; blur is weak and the original stays on disk | ◐ blur, pixelate, smart eraser | ● irreversible, replaces the original |
| Pin to screen | ○ | ● | ● |
| Image combining | ○ | ● | ● |
| Backgrounds and padding | ○ | ● | ● |
| Formats | ◐ PNG | ● several | ● PNG, JPEG, WebP |
| QR scan | ○ | ● | ● |
| HDR correction | ◐ in V2, not yet tried on an HDR screen | ● | ● |
| Upload destinations | ○ | ● | ○ by design, local-first |

## Recording and replay

| Feature | SnipClip 1.8.1 | Medal [M1][M2][M3] | NVIDIA App [N1][L1] | ShareX 22.5 [S2] | V2 target |
|---|---|---|---|---|---|
| Instant replay | ● 5 s–10 min | ● 15 s–10 min | ● | ? | 5 s–60 min |
| Max resolution and FPS | 60 FPS | 4K, 144 FPS | 4K 120 / 8K 30 HDR; 240 FPS on RTX 40/50 | 120 FPS | 4K 120 |
| Codecs | H.264 | H.264, H.265, AV1 (early access) | H.264, HEVC, AV1 | H.264, HEVC | H.264, HEVC, AV1 |
| Hardware encoding | ◐ replay only | ● NVENC, AMF, QSV | ◐ NVIDIA GPUs only | ● | ● all three, everywhere |
| Microphone | ○ | ● | ● | ● | ● |
| Separate tracks | ○ | ● game, mic, Discord | ● mic track | ? | ● |
| Per-app audio | ○ | ● | ? | ? | ● |
| Noise suppression, push-to-talk | ○ | ● | ? | ? | ● |
| Game detection | ○ | ● 1,000+ games | ● | – | ● |
| Per-game profiles | ○ | ● | ● | – | ● |
| Automatic highlights | ○ | ● supported games | ● supported games | – | ◐ official local APIs only |
| Bookmarks | ○ | ● | ? | ? | ● |
| HDR | ○ | ? | ● | ● tone mapping | ● |
| Works without an account | ● | ? | ? | ● | ● |

## Editor and library

| Feature | SnipClip 1.8.1 | Medal | V2 target |
|---|---|---|---|
| Trim | ◐ not frame accurate; hidden footage stays in the file | ● | ● frame accurate |
| Crop | ● | ? | ● |
| Split, merge, speed | ○ | ◐ speed [M1] | ● |
| Mix audio tracks | ○ | ● | ● |
| GIF export | ◐ from MP4; GIF recordings cannot be saved | ? | ● |
| Size and vertical presets | ○ | ? | ● |
| Cancel and progress | ○ | ? | ● |

## Where SnipClip can win

1. **One app instead of three.** None of the products above combines a clipboard manager, a screenshot editor and instant replay.
2. **Local-first on any GPU.** NVIDIA's recorder needs an NVIDIA card, and Medal is built around a social feed. ShareX is the closest rival in spirit. Version 22 added native recording, but we found no documented replay buffer.
3. **Find a screenshot by the text in it**, next to clipboard history.
4. **Redaction that is honest.** Remove the original, and say plainly that blur is not safe for secrets.

## Where SnipClip is behind today

- **Privacy flags.** Windows and Ditto both honour them. This is the gap most at odds with the product's promise.
- **Audio.** Medal's separate game, mic and Discord tracks are a headline feature; SnipClip has no microphone at all.
- **Frame rate and codecs.** 60 FPS and H.264 only.

## Independent performance evidence

LTT Labs, August 2026, Ryzen 7 7800X3D with RTX 5060 and RX 9060 XT, 60 FPS H.264 [L1]:

| Recorder | Reported cost |
|---|---|
| Xbox Game Bar | about 1 FPS on average |
| Steam Recording | 3% on NVIDIA, 3–5% on AMD |
| ShadowPlay | 97% of baseline for both average and 1% low |
| AMD ReLive | 4% at 1080p, 7% at 1440p |
| OBS (game capture) | 5% at 1080p and 19% at 1440p on NVIDIA, the latter skewed by F1 24 |

Medal was not tested there, and we found no independent, controlled Medal benchmark. The V2 goal of under 3% impact therefore means matching ShadowPlay.

## Sources

- [W1] [Using the clipboard, Microsoft Support](https://support.microsoft.com/en-us/windows/using-the-clipboard-30375039-ce71-9fe4-5b30-21b7aab6b13f)
- [W2] [Clipboard formats, Microsoft Learn](https://learn.microsoft.com/en-us/windows/win32/dataxchg/clipboard-formats)
- [D1] [Ditto `Options.h`](https://github.com/sabrogden/Ditto/blob/master/src/Options.h)
- [D2] [Ditto `Clip.cpp`](https://github.com/sabrogden/Ditto/blob/master/src/Clip.cpp)
- [D3] [Ditto source tree](https://github.com/sabrogden/Ditto/tree/master/src)
- [S1] [ShareX home page](https://getsharex.com/)
- [S2] [ShareX changelog](https://getsharex.com/changelog)
- [M1] [Medal features and FAQ](https://medal.tv/features)
- [M2] [Medal settings guide](https://support.medal.tv/support/solutions/articles/48001271487-getting-to-know-medal-s-settings)
- [M3] [Medal video quality guide](https://support.medal.tv/support/solutions/articles/48001159618-video-quality-settings-guide)
- [N1] [NVIDIA App](https://www.nvidia.com/en-us/software/nvidia-app/)
- [L1] [LTT Labs: Your Screen Recorder Wants to Steal Your Frames](https://www.lttlabs.com/articles/2026/08/24/your-screen-recorder-wants-to-steal-your-frames)
