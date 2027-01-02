# VoidCast Community 0.3.2 · First show

[简体中文](vj-live.zh-CN.md)

**Preview** is private. **Program** goes to active outputs even while you edit. Leave outputs off for your first run.

[AutoShow](./AUTOSHOW.md) · [Lighting & timecode](./LIGHTING.md) · [Move a show](./MOVE.md) · [Recover work](./RECOVERY.md) · [Compare editions](./EDITIONS.md)

## Install

- **Windows x64:** Run `VoidCast-Community-Setup.exe`, choose an installation folder, then open VoidCast Community from Start or the desktop shortcut.
- **Mac:** Open the DMG for Apple silicon (arm64) or Intel (x86_64). Drag **VoidCast Community** into **Applications** and launch it there.

Press **F1 → Practice with me → Start local practice** and follow Domo’s arrows. In practice, clicking the picture plays the clip locally. Esc hides the tips. Click **End practice** to leave practice, then press **F2** for the full desk.

## Rehearse a change without losing the overlay

Suppose your event logo needs to stay on screen while the background changes. Keep the logo on L2 and switch only L1.

1. Choose the **Preview** eye above the grid, not the **Play now** projector. Select a blank L1 pad and use **Import** to add a background. Put another background next to it and a transparent logo on L2.
2. Click the first background’s **title**. Wait for Preview, then click **TAKE**. Repeat for the logo. Lower L2 opacity to let the background show through.
3. Click the second background’s title. Only Preview should change. **TAKE** replaces L1, keeping L2. Video continues from the preview position. Shift-click TAKE for the next beat.
4. Click the column header in Preview mode or right-click it and choose **Review column**. An empty L2 may stop the logo. With the editor active and outputs off, **Column preview** can play a muted mix. Posters stand in for unavailable layers. **Sketch** is a still. Check the layers before choosing **Take column** or **Next beat**.

No files? Press **F7**, pick a scene, check the Deck and column, and click **Stage**. This leaves Program unchanged.

With **Play now**, clicking a thumbnail restarts the clip and clicking a column header launches that column immediately. Click the title instead to preview. Keep a tested local backup picture ready. Use **Ctrl+Shift+S** (**⇧⌘S** on Mac) to save a copy outside the installation folder.

## Organize the desk

- **Decks:** Click **+** beside the tabs to add a page. Right-click a tab and choose **Name and color…** to mark a section of the set. Each Deck has ten columns. You can have up to six. Switching Decks doesn’t stop playback.
- **Files:** Switch between list and card views. In the folder menu, choose **Add current folder** to keep a shortcut. With outputs off and the editor in focus, hover over a video for one second to preview it muted. Move off it to stop.
- **Controllers:** MIDI and OSC use absolute column numbers. Column 21 is the first column on Deck 3. In a two-Deck show, that MIDI note won’t launch a clip or cancel a queued change.
- **Layers:** Right-click a layer name and open **Layer order**. Bring a logo to the front or send a background to the back. Layer numbers and MIDI assignments stay the same. The change affects the live picture.
- **Selection:** Choose **Select** and click two opposite corners. Shift-click inside the range to exclude a pad or add it back. Shift-click outside to extend the range. Press Esc to leave selection mode.
- **Load:** Turn on **Settings → General → Performance meter**. If temperatures aren’t available, check utilization and playback. A missing reading does not mean zero.

### Working across Decks and moving a show

Clear the selection and open **Clip → Active clips** to see what’s running on another page. The tenth pad on Deck 6 is column 60 for MIDI and OSC.

- **Migrating from Resolume?** Press **F9**. Batch import uses blank or new Decks. Single-page import replaces a whole page. Check the compatibility report for missing clips and approximate effects.
- **Moving computers?** Save As does not copy media. Choose **F11 → Collect show and media**, then copy the entire new folder. On the destination computer, choose **F11 → Open package folder** and wait for verification. Pick local devices again and rehearse before going live. See [Move a show](./MOVE.md).
- **After a crash:** Reopen Community on the same computer under the same user. Choose **F11 → Recovery Center**. Save any work on the current desk before restoring a snapshot. Save the restored show under a new name. [Check autosaves and export diagnostics](./RECOVERY.md).

Studio reads `.voidshow` v1–v8. A show with two default Decks, default layer order and no AutoShow timeline or show phrases saves as v7. Adding a Deck, naming or coloring a tab, changing layer order or saving a timeline or show phrases writes v8. Some older v8 readers can’t open timelines or show phrases. Keep the original before editing; Save As won’t downgrade it.

On Windows, optional local status sharing uses VCT1 for two Decks, even if renamed. Three to six Decks use VCT2. If the other app stops showing status, check that it reads VCT2.

## Desk keys

Use these in the main workspace, outside text fields.

| Keys | Action |
| --- | --- |
| `F1`, `F2`, `F3` | Help, Studio layout, Live layout. Use `F6` to edit the layout. Changing layouts does not switch the On-Air lock. |
| `[`, `]` | Go to Deck 1 or Deck 2. |
| `Ctrl+[`, `Ctrl+]` | Previous or next Deck. On Mac, use `⌘` instead of `Ctrl`. |
| `1`–`9`, `0` | Launch columns 1–10 on the current Deck. Mouse Preview mode doesn’t intercept these keys, MIDI or OSC. |
| `Q W E R`, `U I O P` | Play effects on Program. Hold to sustain, release to fade, or hold Shift for a softer hit. |
| `J` | Open the phrase desk. In Authoring, look for **Preview only** before trying pads. On-Air, pads and glides go straight to Program. |
| `M` | Enter or leave MIDI Learn. Select the on-screen control, then move the hardware control. Leave Learn before performing. |
| `F`, `B` | Freeze or black out Program. Press again to clear. A layer’s B bypasses only that layer. Its × stops playback without deleting clips. |
| `F8`, `F11` | Audio, video and network settings; show management. |

## Let AutoShow run a section

1. With practice closed, click **AutoShow** or press **Ctrl+Shift+A** (**⇧⌘A** on Mac). Start with a template or choose a local track. Check the grid against the first downbeat. Play the song separately; AutoShow runs the visuals.
2. Choose **Preview from start**. Stop, select a section and adjust the cut rate. Preview again before committing.
3. In Community, start from the editor, not the locked On-Air desk. Choose **Perform**, wait at least half a second and click **Confirm to Program** within five seconds. The show starts from the beginning, not at the preview cursor. Active outputs follow Program.
4. Choose **Fold and keep playing** to hide the editor without stopping. To stop automatic switches and keep the current clips, choose **Take over** or press **Esc**. Restarting begins at the start. [Adjust the grid, sections and transitions](./AUTOSHOW.md).

## Match the music

**For movement only:** In **F8 → Audio & beat → Live audio**, choose a mic or interface and click **Start analysis**. Check the meters. Start with automatic sensitivity and threshold. **Drum** includes kicks, snares and cymbals. These meters estimate activity in a mix, not isolated tracks. Raise the threshold for false hits or lower it for missed beats. Return to the desk, select L2 and open **Layer → Audio reaction**. If you see **Set up this layer**, click it. With the effect off, choose **Low**, then **Zoom**. This changes Program without changing show BPM. **Move to this layer** transfers an active effect immediately.

**For beat-timed changes:** Enable **Follow audio** in the metronome settings. Re-enable it after changing inputs. Under **Calibrate**, use **Compare taps** for four beats. If the detector reads 70 and you want 140, select 2×. Choose **Make this beat 1** on the downbeat. If detection lags, adjust **Input advance**. At 48 kHz, choose 512 samples and click −32 once to advance the beat by 480 samples (10 ms). For fine adjustment, negative offsets move the beat earlier, positive offsets later.

Use **Compare taps** to check timing. **Tap tempo** takes over the clock and cancels queued takes and FX.

## Follow the lighting desk or an external clock

Open **Settings → Inputs & outputs → Lighting & timecode**. Use DMX Learn to map a lighting console fader to a visual control. Studio receives Art-Net; it doesn’t drive fixtures. To follow a playback system instead, select LTC, MTC or ArtTimeCode. Check the lock before starting AutoShow. Timecode takes priority over beat following.

Click the **pause icon beside DMX** in the top bar to stop the lighting desk from changing visuals. On narrow screens only the icon appears. Take over AutoShow separately. If timecode stops or jumps, check the start point, regain lock and confirm the run again. [Set up channels and timecode](./LIGHTING.md).

## Check the signal with the receiving operator

Run these checks off the audience feed.

- **Screen:** Stop all outputs before changing **Settings → Program & output → Program**. Set the frame size and apply it. Check the aspect ratio in a window, then choose the correct full-screen display and confirm.
- **Test card:** Toggle the test card in the Output menu. With active outputs, repeat within four seconds to confirm. The card replaces Program. Check edges and colors at the receiver, then turn it off.
- **NDI®:** Use the same LAN at both ends. In `F8`, check the NDI adapter. If the runtime is missing, stop sending and receiving, install NDI Runtime and refresh. Allow Local Network access on Mac. Use an even Program width. Confirm **Send Program**, then select `VoidCast Program` at the receiver. Video only.
- **Camera:** Refresh sources and preview the camera before routing it to a layer. **Back to preview** restores the layer. Stop receiving and stop sending are separate controls.
- **Verify:** Show the backup picture. Preview something else and confirm the receiver has not changed. TAKE, then test freeze and blackout, clearing each in turn. External delay applies to both; local monitors bypass it.

[Video routing and speed tests · 2-page PDF in Chinese](./video-routing.zh-CN.pdf)

### On the same computer: Syphon and Spout

Use **Syphon** on Mac or **Spout 2** on Windows. Enable the sender in the other app first. In **F8**, refresh local sources, check the app and source name, then choose a material or overlay layer and start receiving. The original picture returns if the sender drops or you stop receiving. Stop reception before changing the target layer. If a sender restarts and the picture does not return, stop receiving, refresh and select the source again. Syphon will not silently switch to another sender with the same name.

To send the mix to another app, open the Syphon or Spout output under **Settings → Program & output**, then select `VoidCast Program` in the other app. Avoid routing the two apps back into one another.

On Mac, the Syphon bridge uses shared memory when available. Metal can skip a copy on compatible devices. The bridge switches to a fallback automatically. To check for stutter, watch the picture in the receiving app, not the network meter.

### Troubleshoot NDI stutter

On Mac, refresh sources under **Video Input** and check **VoidCast Community** in **System Settings → Privacy & Security → Local Network**. Check Community separately from Pro. Test with the actual sender and receiver before going live.

Program sends **Full NDI (NDI High Bandwidth)**. The receiver requests the highest quality available. That setting cannot change an HX camera's encoding.

1. **Check this computer.** In Authoring, stop external video inputs, outputs and conversions. Find NDI in **F8** and choose **Test locally**. After connecting, VoidCast sends a test pattern, not your show, at Program resolution for six seconds. The target is 60 fps. Compare frames sent with unique frames received. P95 is the time in milliseconds within which 95% of the returned frames arrived.
2. **Check the live connection.** Connect the actual sender and receiver, then choose **Measure traffic**. For ten seconds VoidCast samples adapter counters without adding test video. Compare mean and peak rates in each direction. Keep the adapter, source and project unchanged. With one measured adapter and a known link speed you can also see its utilization.
3. **Read the units.** Mbps covers all apps on the selected adapter. Automatic selection can include several adapters. MB/s describes raw picture data inside the computer, not network traffic. Neither figure is the bitrate of one NDI stream. If local testing is smooth but the receiver stutters, pause other transfers, check again at the receiver and try a smaller Program size.

## Lock, return and stop

End practice. Hold **Go live** in the top bar for three seconds to open **On-Air preflight**. No external screen is required. Resolve errors and review warnings, then choose **Enter On-Air**. The lock restricts editing; it does not turn on outputs. Use the editor instead if you plan to start AutoShow.

To finish, hold **Back to Studio** for three seconds and release. Within 12 seconds, hold **Confirm exit** (**Exit** on a narrow screen) for another three seconds. **Outputs are still running.** Close each output, stop audio input and save the show. To keep a [performance report](./RECOVERY.md), export it from **About → Show performance** before changing shows or closing Studio.

For an emergency cut while On-Air or sending, press `Ctrl+Shift+F12` in the active main window. Use Control on Mac too. This clears the delay queue, stops local sends and latches blackout. The receiver may hold its last frame. Check with the receiving operator. Run preflight to reset and restart the required outputs manually.
