<img src="./assets/brand/voidcast-app-icon.png" alt="" width="72" height="72">

# VoidCast Community

**Live visuals for Windows and macOS** · [简体中文](./README.zh-CN.md)

Keep the event logo on one layer. Try a new background underneath it, switch on the downbeat and hold a key to stretch the effect. Community gives you four layers, up to six Decks and offline practice without an account.

**[Download Community](https://github.com/LaokeQwQ/VoidCast-Community-Ver/releases/latest)** · [First show](./docs/vj-live.md) · [Community vs Pro](./docs/EDITIONS.md)

**New in 0.3.2**

- [AutoShow](./docs/AUTOSHOW.md) turns a track or one of eight templates into an editable timeline. Preview a section before sending it to Program.
- [Lighting & timecode](./docs/LIGHTING.md) lets a lighting desk control visuals over Art-Net or a playback system drive the timeline via LTC, MTC or ArtTimeCode.
- [Collect a show](./docs/MOVE.md) with its media and verify it on the next computer. After an unexpected exit, try [Recovery Center](./docs/RECOVERY.md).

## Install

Check the version on the release page. Open **Assets** and pick the installer for your computer. The Windows installer and Mac app include the video tools. You don’t need the source archives, Rust or Go.

Using [signed media](./docs/transfers.md)? If you still use v1 manifests, ask the publisher for a new public key and v2 manifest. Local shows and media do not need conversion.

| Computer | Download | Open |
| --- | --- | --- |
| Windows x64 | `VoidCast-Community-Setup.exe` | Choose an install folder. Launch VoidCast Community from Start or the desktop shortcut. |
| Mac with Apple silicon | DMG ending in `-arm64.dmg` | Open the disk image and drag **VoidCast Community** into **Applications**. |
| Mac with an Intel processor | DMG ending in `-x86_64.dmg` | Open the disk image and drag **VoidCast Community** into **Applications**. |

**Mac:** Check **Apple menu → About This Mac** for the chip and system version. The app requires macOS 12.0 or later. An M-series chip uses ARM64. Launch the app from Applications.

**NDI® is optional.** For network video, check the runtime in **F8**. If it’s missing, end practice, stop receiving and turn off all outputs. In Authoring, choose **Install runtime** and refresh after installation.

## Try a set without importing files

Leave external outputs off. Choose **Start with a template → Festival EDM** on first launch. Already at the desk? Open **AutoShow** on a fresh show, select **Style preset → Festival EDM → Built-in pack**, then **Create template show**. Choose **Preview from start**. Stop, pick a section, try **Half as fast** and preview again. The cut rate changes, not the BPM.

Prefer to play by hand? Press **F1 → Practice with me → Start local practice** and follow Domo’s arrows. Click **End practice** before setting up an output. Esc only hides the tips.

## Try a change on the next beat

**Preview** is for you. **Program** goes to every active output, even while you edit. Leave outputs off for this exercise.

1. Press **F2** to return to the Studio layout. Above the grid, choose **Preview** (eye), not **Play now** (projector). Press **F7**, choose a built-in scene, check the Deck and column number and click **Stage**.
2. Click the column header if the layer review isn’t already open. Check which layers will start, stop or keep playing. **Column preview** shows a muted mix when available. A layer that can’t play may show a poster instead. Click **Take column** to put the mix on Program.
3. Stage a second scene in another column. Close the review and click the **title** of a different background on the same layer. Wait for Preview, then **Shift-click TAKE**. Only that layer changes on the next beat.

**Preview only changes how the mouse launches pads and columns.** Number keys, MIDI and OSC still trigger directly.

## Build a set

- **Organize the grid.** Start with two Decks of ten columns. Click **+** beside the tabs to add up to six Decks in total. Right-click a tab and choose **Name and color…**. Reordering layers leaves their MIDI addresses unchanged.
- **Browse without switching.** In Files, switch between list and card views. In the active editor with outputs off, hover over a video for one second for a muted preview. In the FX library, hovering over a card shows the effect on a sample, not on Program.
- **Play the accents.** Hold a pad key (`Q W E R` or `U I O P`) to sustain an effect on Program. For a private rehearsal, press **J** in Authoring and check for **Preview only** before playing.
- **Keep a favorite mix.** Use **Reprise** to review a recent combination, even across Decks. Check it before switching back. Reprise uses your current faders and effects.
- **Try an offline Look.** With outputs off and practice closed, open **F7 → Plugins → Marketplace**, select **Blue Hour** and click **Add to Looks**. This saves a local copy without changing Program. See the [plugin guide](./docs/PLUGINS.md) to share a `.voidpkg` or submit a Look.
- **Check the booth.** Press **F8** for audio, video inputs and network settings. Check the backup picture on the receiving screen. Hold **Go live** for three seconds to open preflight. The On-Air lock restricts editing; it does not turn outputs on or off.
- **Share video with other apps.** Use Syphon on Mac, Spout 2 on Windows or Full NDI over the LAN. **F8** shows adapter traffic and offers separate tests for local processing and live network load.

## Guides and source

[Rehearsal, timing and output checks](./docs/vj-live.md) · [Plugin packages](./docs/PLUGINS.md) · [Build and contribute](./CONTRIBUTING.md) · [Community source boundaries](./docs/architecture/OPEN_CORE_BOUNDARY.md)

This repository contains Community. For a source build, the desktop interface uses `gpui-ui`. If you [report a problem](https://github.com/LaokeQwQ/VoidCast-Community-Ver/issues), include your app version, OS, GPU, output size and the steps to reproduce it. Remove personal paths and venue details from screenshots.

[AGPL-3.0 license](./LICENSE) · [Plugin exception](./LICENSE-EXCEPTION-PLUGINS.md) · [Third-party notices](./NOTICE)

NDI® is a registered trademark of Vizrt NDI AB.
