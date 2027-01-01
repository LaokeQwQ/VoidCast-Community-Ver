<img src="./assets/brand/voidcast-app-icon.png" alt="" width="72" height="72">

# VoidCast Community

**Live visuals for Windows and macOS** · [简体中文](./README.zh-CN.md)

Mix video, stills and built-in visuals across four layers. Keep a logo on screen while you try a new background, bring it in on the next beat, or play effects from a keyboard or MIDI controller. You can rehearse with the built-in scenes offline, without an account.

**[Download Community 0.3.0](https://github.com/LaokeQwQ/VoidCast-Community-Ver/releases/tag/v0.3.0)** · [First show](./docs/vj-live.md) · [Community vs Pro](./docs/EDITIONS.md)

**Testing 0.3.1?** Ask the publisher for a new public key and v2 manifest for [signed media](./docs/transfers.md). Local projects and media need no conversion.

## Install

Choose an installer under **Assets** on the release page. The Windows installer and Mac app include the video tools. You don't need the source archives, Rust or Go to run them.

| Computer | Download | Open |
| --- | --- | --- |
| Windows x64 | `VoidCast-Community-Setup.exe` | Choose an install folder. Launch VoidCast Community from Start or the desktop shortcut. |
| Mac with Apple silicon | DMG ending in `-arm64.dmg` | Open the disk image and drag **VoidCast Community** into **Applications**. |
| Mac with an Intel processor | DMG ending in `-x86_64.dmg` | Open the disk image and drag **VoidCast Community** into **Applications**. |

**Mac:** Check **Apple menu → About This Mac** for the chip and system version. The app requires macOS 12.0 or later. An M-series chip uses ARM64. Launch the app from Applications.

**NDI® is optional.** For network video, check the runtime in **F8**. If it’s missing, end practice, stop receiving and turn off all outputs. In Authoring, choose **Install runtime** and refresh after installation.

## Try a change on the next beat

Leave external outputs off. **Preview** is for you. **Program** is what active outputs send, even while you edit.

1. Press **F2** to return to the Studio layout. Above the grid, choose **Preview**, not **Play now**. Press **F7**, choose a built-in scene, check the Deck and column number and click **Stage**.
2. Check which layers will start, stop or keep playing. If the review is not open, click the column header. **Sketch** uses stills for files. Click **Take column** to see the mix on Program.
3. Stage another scene in a different column. Click **Close review**, then click the **title** of a different background on the same layer. Wait for Preview, then **Shift-click TAKE**. Only that layer changes on the next beat.

Want to follow along on screen? Press **F1** and choose **Practice with me**. End practice before setting up outputs. Pad Preview mode does **not** intercept number keys, MIDI or OSC.

## Build a set

- **Organize the grid.** Start with two Decks of ten columns each. Click **+** beside the tabs to add up to six Decks in total. Right-click a tab and choose **Name and color…**. Reorder layers without changing their MIDI addresses. Choose a light or dark desk and an accent color.
- **Browse before you commit.** In Authoring, hover over an idle picture pad for one second to check the source. Move away to restore Preview. In the FX library, switch between a compact list and cards. Hover over a card for one second to see a sample, not your live picture. Add Strobe manually.
- **Play the accents.** Hold a pad key (`Q W E R` or `U I O P`) to sustain an effect on Program. For a private rehearsal, press **J** in Authoring and check for **Preview only** before playing.
- **Keep a favorite mix.** Use **Reprise** to review a recent combination, even across Decks. Check it before switching back. Reprise uses your current faders and effects.
- **Try an offline Look.** With outputs off and practice closed, open **F7 → Plugins → Marketplace**, select **Blue Hour** and click **Add to Looks**. This saves a local copy without changing Program. See the [plugin guide](./docs/PLUGINS.md) to share a `.voidpkg` or submit a Look.
- **Connect the booth.** **F8** opens audio analysis, video inputs and network settings. Test the screen or NDI® receiver with a local backup picture before the audience sees it. The On-Air lock protects edits; it does not start or stop outputs.
- **Share video with other apps.** Use Syphon on Mac, Spout 2 on Windows or Full NDI over the LAN. **F8** shows adapter traffic and offers separate tests for local processing and live network load.

## Guides and source

[Rehearsal, timing and output checks](./docs/vj-live.md) · [Plugin packages](./docs/PLUGINS.md) · [Build and contribute](./CONTRIBUTING.md)

This repository contains Community. For a source build, the desktop interface uses `gpui-ui`. If you [report a problem](https://github.com/LaokeQwQ/VoidCast-Community-Ver/issues), include your app version, OS, GPU, output size and the steps to reproduce it. Remove personal paths and venue details from screenshots.

[AGPL-3.0 license](./LICENSE) · [Plugin exception](./LICENSE-EXCEPTION-PLUGINS.md) · [Third-party notices](./NOTICE)

NDI® is a registered trademark of Vizrt NDI AB.
