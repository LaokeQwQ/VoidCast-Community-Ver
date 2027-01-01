# VoidCast Community 0.3.0 · First show

[简体中文](vj-live.zh-CN.md)

**Preview** is private. **Program** goes to active outputs, even in Authoring. Start with outputs off.

## Install

- **Windows x64:** Run `VoidCast-Community-Setup.exe`, choose an installation folder, then open VoidCast Community from Start or the desktop shortcut.
- **Mac:** Open the DMG for Apple silicon (arm64) or Intel (x86_64). Drag **VoidCast Community** into **Applications** and launch it there.

Press `F1`, choose **Practice with me** and follow Domo’s arrows. For the steps below, end practice and press `F2` to return to the Studio layout.

## Rehearse a change without losing the overlay

1. Above the grid, choose **Preview**, not **Play now**. Click an empty pad, then **Import**. Place two backgrounds on L1 and a transparent image on L2, an Overlay layer. No files? Press `F7`, pick a scene, check the Deck and column, and click **Stage**. This leaves Program unchanged.
2. Click the first background’s **title**. Wait for Preview, then click **TAKE**. Repeat for the overlay and lower L2 opacity.
3. Click the second background’s title. Only Preview should change. **TAKE** replaces L1, keeping L2. Video continues from the preview position. Shift-click TAKE for the next beat.
4. Right-click a header and choose **Review column**. An empty L2 may stop your overlay. **Sketch** shows stills, not playback. Check the layers before choosing **Take column** or **Next beat**.

With **Play now** selected, a click on a thumbnail restarts its clip. A click on a column header launches that column immediately. Keep a tested local backup picture ready. Save a separate show with `Ctrl+Shift+S` (Mac: `⇧⌘S`).

## Organize the desk

- **Decks:** Click **+** beside the tabs to add a page. Right-click a tab and choose **Name and color…** to mark a section of the set. Each Deck has ten columns. You can have up to six. Switching Decks doesn’t stop playback.
- **Controllers:** MIDI mappings and OSC target absolute columns. Column 21 is the first column on Deck 3. In a two-Deck show, pressing that MIDI note won't launch a clip or cancel a queued change. To review all pages at once, use `--inspect-show` with `--contact-sheet`.
- **Layers:** Right-click a layer name and open **Layer order**. Bring a logo to the front or send a background to the back. Layer numbers and MIDI assignments stay the same. The change affects the live picture.
- **Selection:** Choose **Select** and click two opposite corners. Shift-click inside the range to exclude a pad or add it back. Shift-click outside to extend the range. Press Esc to leave selection mode.
- **Load:** Turn on **Settings → General → Performance meter**. If temperatures aren’t available, check utilization and playback. A missing reading does not mean zero.

## Desk keys

Use these in the main workspace, outside text fields.

| Keys | Action |
| --- | --- |
| `F1`, `F2`, `F3` | Help, Studio layout, Live layout. Use `F6` to edit the layout. Changing layouts does not switch the On-Air lock. |
| `[`, `]` | Go to Deck 1 or Deck 2. |
| `Ctrl+[`, `Ctrl+]` | Previous or next Deck. On Mac, use `⌘` instead of `Ctrl`. |
| `1`–`9`, `0` | Launch columns 1–10 directly. Mouse Preview mode does not intercept these keys, MIDI or OSC. |
| `Q W E R`, `U I O P` | Hit FX on Program. Hold to sustain, release to let the effect fade. Hold Shift for a softer hit. To rehearse, press `J` in Authoring and check for **Preview only** first. |
| `F`, `B` | Freeze or black out Program. Press again to clear. The **B** on a layer bypasses just that layer. |
| `F8`, `F11` | Audio, video and network settings; show management. |

## Match the music

**For movement only:** In **F8 → Audio & beat → Live audio**, choose a mic or interface and click **Start analysis**. Check the meters. Start with automatic sensitivity and threshold. **Drum** includes kicks, snares and cymbals. These meters estimate activity in a mix, not isolated tracks. Raise the threshold for false hits or lower it for missed beats. Return to the desk, select L2 and open **Layer → Audio reaction**. If you see **Set up this layer**, click it. With the effect off, choose **Low**, then **Zoom**. This changes Program without changing show BPM. **Move to this layer** transfers an active effect immediately.

**For beat-timed changes:** Enable **Follow audio** in the metronome settings. Re-enable it after changing inputs. Under **Calibrate**, use **Compare taps** for four beats. If the detector reads 70 and you want 140, select 2×. Choose **Make this beat 1** on the downbeat. If detection lags, adjust **Input advance**. At 48 kHz, choose 512 samples and click −32 once to advance the beat by 480 samples (10 ms). For fine adjustment, negative offsets move the beat earlier, positive offsets later.

Use **Compare taps** to check timing. **Tap tempo** takes over the clock and cancels queued takes and FX.

## Check the signal with the receiving operator

Run these checks off the audience feed.

- **Screen:** Stop all outputs before changing **Settings → Program & output → Program**. Set the frame size and click **Apply**. Check the aspect ratio in a window, then select the correct full-screen display and confirm.
- **Test bars:** Toggle test bars in the Output menu. With active outputs, repeat within four seconds to confirm. The bars replace Program. Check edges and colors at the receiver, then turn them off.
- **NDI®:** Use the same LAN at both ends. In `F8`, check the NDI adapter. If the runtime is missing, stop sending and receiving, install NDI Runtime and refresh. Allow Local Network access on Mac. Use an even Program width. Confirm **Send Program**, then select `VoidCast Program` at the receiver. Video only.
- **Camera:** Refresh sources and preview the camera before routing it to a layer. **Back to preview** restores the layer. Stop receiving and stop sending are separate controls.
- **Verify:** Show the backup picture. Preview something else and confirm the receiver has not changed. TAKE, then test freeze and blackout, clearing each in turn. External delay applies to both; local monitors bypass it.

## Lock, return and stop

End practice. **Preflight** appears in the top bar when an output is active. To rehearse without an output, press `F3` for the Live layout. Hold **Preflight** for three seconds. Resolve errors and review warnings before confirming. The On-Air lock restricts editing; it does not start outputs.

To finish, hold **Back to Studio** for three seconds, release, then complete a separate three-second hold on **Confirm exit** within 12 seconds. **Outputs are still running.** Close each one, stop audio input and save the show.

For an emergency cut while On-Air or sending, press `Ctrl+Shift+F12` in the active main window. This clears the delay queue, stops local sends and latches blackout. The receiver may hold its last frame. Check with the receiving operator. Run preflight to reset and restart the required outputs manually.
