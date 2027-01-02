# Lighting consoles & timecode | VoidCast Studio Community / Pro

**To give the lighting operator control of visuals, start with one fader. To follow a playback system, go straight to section 4.** These are separate functions. VoidCast receives console data to control visuals. It does not send DMX to physical fixtures.

**Need to take over now?** Click **DMX pause** in the top bar (a pause icon at narrow widths), or **Take over** on the lighting page. If AutoShow is also switching visuals, use **Take over** in AutoShow separately or press **Esc**. Neither action cuts to black or selects a fallback for you.

## 1. Practice, monitoring and live control

For the first test, turn off external video outputs and have a fallback image ready. Press **Ctrl+,** (**⌘,** on Mac) and open **Settings → Inputs & outputs → Lighting & timecode**. You can also search Settings for **DMX Learn**.

| State | What you can do |
|---|---|
| Local practice | The offline lesson hides lighting and network settings. If the lighting page is visible but says **View only**, you can inspect tabs, not edit mappings, select a timecode source or enable DMX. Click **End practice** to return to the unlocked desk. |
| Manual | You can enter a patch or import a template without a console. With a listener and incoming data, you can watch values and learn addresses. Faders do not change the picture yet. |
| DMX active | Mappings control visuals only after you click **Enable DMX** and confirm. **This is not a test button:** any active external outputs will change too. |

## 2. Test one fader on L2

1. **Choose the interface.** Press **F8 → Interfaces**. Under **Show control · OSC / Art-Net**, choose the computer’s private IPv4 address on the console network and click **Apply**. If the address is unchanged but the port is not listening, click **Rebind**. If Link blocks the change, turn Link off first.
2. **Set unicast on the console.** Target the **computer’s** control IP and the UDP port shown on the lighting page, normally **6454**. For example, if the computer is `192.168.10.20` and the console is `192.168.10.30`, send to `192.168.10.20:6454`. Do not target `0.0.0.0`. If **Devices & presets** shows **All interfaces**, select a control adapter under **Interfaces** first. Unicast does not require discovery.
3. **Check the signal.** Send ArtDmx continuously. In **Patch & Learn**, set **Universe 0, Start 1, Footprint 1, Fixture channel 1, 8 bit**. Raise CH 1 slowly. Its reading should climb from 0 toward 255. **A dash means no data for that channel, not zero.** Each page shows 16 channels; amber numbers are mapped. A console’s “Universe 1” may send 0. Match the actual Art-Net Port-Address (0–32767).
4. **Assign a target.** Put a background on L1 and a different visible image on L2. Choose **Layer opacity → L2 → Map control**. Unsure of the 8-bit address? Select the target, click **DMX Learn**, allow one steady frame, then move just one fader. Learn suggests the channel in this universe with the largest change from baseline, at least 4 counts. Click **Use CH…**, check the address, then map or confirm **Replace mapping**. Learning returns to Manual and does not save a mapping.
5. **Watch, then enable.** In **Mappings**, check U0 · CH 1 → L2. **Manual 1/1** means one of one mappings has data; 0/0 means there are no mappings yet. Lower trigger channels to zero and match faders to the current visual levels. Enable DMX and confirm. Wait for a frame, then slowly move the fader. Only L2 should change. The first frame sets a baseline; subsequent moves use absolute fader positions.
6. **Test takeover.** Pause DMX and keep moving the fader. Readings should change, but L2 should not. Before handing back control, check the fader positions and explicitly enable DMX again.

## 3. Give the lighting operator a patch sheet

**Start** is the fixture’s first address. **Footprint** reserves its entire block. **Coarse channel = Start + Fixture channel − 1.** For 16 bit, the next channel is fine. For example, Start 101, Footprint 8, Fixture channel 3 uses **CH 103 + 104**. With coarse 128 and fine 0, **Mappings** should read **32768** (128 × 256 + 0).

**16-bit Learn checks the selected pair; it does not guess the address.** Enter the example settings above, choose **16 bit**, click **DMX Learn** and move only that fader. A change of at least 4 in the combined value from baseline brings up **Use CH 103**. Check both 103 and 104 before mapping. A dash? Make sure the console sends both channels.

Controls on the same fixture share a start and footprint but must not overlap. Other fixtures cannot use gaps in this block. The whole block must fit within 1–512 in one universe.

**Reading the table:** With eight 16-bit faders starting at CH 1, all eight rows show the same fixture range, `[1–16]`. That is the entire fixture block. Check **Input address** for the actual pair on each row (CH 1+2, 3+4, etc.). **Live value** combines both bytes. With no console connected, **Manual 0/8** means the eight mappings exist but none have data yet.

**Built-in presets** are in **Devices & presets**. Export a backup first and check the universe and start address. Applying a preset replaces matching targets.

| Preset | Start / footprint | Order from the start address |
|---|---|---|
| 8 faders · 8 bit | 1–505 / 8 | Master, crossfader, L1–L4 opacity, Program FX 1 mix and main parameter |
| 8 faders · 16 bit | 1–497 / 16 | Same order, two channels each, coarse then fine |
| 8 cue keys | 1–505 / 8 | Show columns 1–8, independent of the visible Deck |

**Virtual fixture templates** are input maps for VoidCast, not vendor console libraries. The examples in `docs/dmx` both start at U0 · CH 1. Choose one:

- `VoidCast-16.voiddmx.json`: 1–8 are eight 8-bit faders; 9–16 trigger columns 1–8. **The 16 in the filename is the channel count, not the resolution.**
- `VoidCast-32.voiddmx.json`: 1–16 are eight 16-bit faders, 17–18 control selected clip speed, 19–26 trigger columns 1–8, 27–30 trigger the first clip on L1–L4 respectively, and 31–32 are reserved.

**Save two files for handoff.** **Mappings → Export patch CSV** gives the operator one row per byte. Coarse and fine share a mapping ID. The sheet includes address ranges, targets and trigger conditions. It cannot be imported. Use **Devices & presets → Export map** to save a `.voiddmx.json` file separately for reuse on another computer. Use new filenames. Confirming **Import map** replaces all mappings and the source preference and leaves control in Manual. Check the source IP after importing.

## 4. Follow timecode in AutoShow

**Two senders?** In ArtTimeCode, choose a sender IP to follow just that clock. This does not change the DMX controller. If that clock stops, AutoShow holds its picture; it does not follow the other console. Select **Automatic** to release the pin. Selecting a sender requires three new, evenly timed frames to lock. Review and start following again; a signal alone never starts playback. The list shows up to eight recent senders and retains a selected address when offline. Pins last only for this desk session.


On the unlocked desk, open **Lighting & timecode → Timecode**. **Choosing a source changes the readout. It does not open a device, start a show or play a song.** DMX need not be enabled.

| Source | Setup |
|---|---|
| LTC L / LTC R | In **F8 → Audio & beat**, choose a dedicated PCM input (LTC decoder range: 16–384 kHz). Click **Add to Sources**, then **Enable** in Sources. A temporary F8 test ends when the panel closes. Choose L for left or mono, R for right. Keep the timecode signal out of the PA. |
| JACK (Pro on Windows only) | Start the JACK server, choose the output port carrying LTC and enable the audio source as above. Use **LTC L** only for this mono input. Try 48 kHz and a 512-frame buffer in rehearsal. Studio follows the server settings. The timecode bridge passes decoded readings, not raw audio. |
| MTC | Connect an input in the MIDI panel and exit MIDI Learn. Send continuous forward quarter frames. Full frames locate only. MIDI Clock is not MTC. |
| Art-Net | Use the listener from section 2 and send **ArtTimeCode master stream 0** from one sender at a time. Neither ArtDmx nor ArtSync carries timecode. |
| Local clock | No external follow. Select this if you decide to run without external code, then confirm the performance again. |

1. **Wait for lock.** Check SMPTE and frame rate. All three external inputs support 24, 25, 29.97 DF and 30. **Only LTC also detects 23.976 and 29.97 NDF.** Allow pre-roll at normal speed for rate detection. Look for **Locked** after three valid forward readings. Repeated frames do not count as progress.
2. **Set the start.** Prepare an [AutoShow timeline](AUTOSHOW.md). Preview does not follow external code. During performance, external code takes priority over beat follow. Click **Perform**, wait at least half a second, then click **Confirm to Program** on cue within 5 seconds. **The reading at confirmation marks the relative start, not an absolute song position.** A cut still needs a new forward reading after confirmation. Holding the same frame cannot trigger it, even with negative delay.
3. **Align a cut.** Rehearse against the same drum hit. If the picture is 100 ms early, add 100 ms to **Follow delay**. If late, subtract. Range: ±2000 ms. **Zero** clears compensation. With +100 ms set, confirm at 01:00:00:00. No cut occurs in the first 100 ms. Two seconds later the timeline should be about 1.9 seconds in. The readout still shows raw source time. Changing sources resets delay.
4. **Restart after loss.** A jump, reverse or 250 ms without progress stops follow. There is no automatic switch to the local clock. **Lost · held** shows the last reading. Keep the current visual or manually select your fallback. Restore continuous forward code and click **Reacquire** if needed. **Relocking does not restart the show.** Agree on a fresh start with playback and repeat step 2.

## 5. Troubleshooting and recovery

| Symptom | Checks and recovery |
|---|---|
| Lock icon beside DMX Learn or Enable DMX | Check the Art-Net listener, address and desk lock. Connecting a MIDI input enters MIDI Learn. If still active, close Settings, press **M** to leave MIDI Learn, then return. The input stays connected. Before enabling DMX, finish learning or editing and make sure a mapping exists. |
| Other source blocked | In **Devices & presets**, check the IP and physical port P (not the UDP port). **Automatic** locks the first IP and physical port per universe until more than 2 seconds of signal loss. Two sources are never merged in one universe. Selecting an IP under **Preferred source** limits DMX to that console across all universes. It does not select the timecode sender. |
| Using two consoles? | Choose **Automatic**. Give the consoles different IPs and separate universes, e.g. A on U0 and B on U1. Each can send ArtSync, or one can run in Immediate mode. A’s pulse cannot commit B’s changes. |
| Steady fps and changing readings, but no visual response | Check that DMX is enabled, then check **Last frame** and **Immediate / ArtSync**. Immediate processes frames on arrival. After the first matching ArtSync pulse, the next pulse from that IP applies the latest values across its universes together. After about 4 seconds without pulses, only that sender returns to Immediate. Pending actions are discarded. Wait for a new baseline, then move the fader. |
| A trigger only fires once | Clip and column triggers use the coarse channel. Raise it to ≥128 to fire once. Lower it to ≤96 to rearm. Columns outside the current show are inactive. |
| Only some targets respond | Program FX slots 1–8 need an effect with bypass off. Rack preview blocks Program FX changes. Speed controls the selected clip (0.1–4×). FX and speed are unavailable when locked On-Air. An invalid target can also block other actions in the same packet. |
| Offline · holding | After 2 seconds without data, parameters hold. They do not go to zero or freeze the video. If DMX is still enabled, the first returning frame sets a baseline; move the fader again. After takeover, learning, map or source changes, project changes, rebinding or an emergency cut, resolve the cause and explicitly enable DMX again. |

## 6. Small-show acceptance checklist

Rehearse on the actual console, computer and network. Record models, software versions, control IP, universe, start address, frame rate and delay. **Visible data alone does not establish compatibility.** Verify the full setup at the venue.

- [ ] External outputs are off and the fallback works. In Manual, the expected sender and channels show data without changing the picture.
- [ ] Enabling causes no first-frame jump. Faders affect only their targets. A held trigger fires once; lowering and raising it fires again.
- [ ] Check coarse/fine order and fixture end addresses against the CSV. Importing the backup JSON leaves control in Manual.
- [ ] Test DMX signal recovery and manual takeover separately. After takeover, returning data must not change the picture.
- [ ] If using timecode, test a stall and loss of lock. No new frame after confirmation means no cut. After relock, confirm again to test the first cut and delay.
- [ ] **If anything fails, stay in Manual and stop automatic cuts.** Once all checks pass, verify the output destination and agree on start and takeover cues with lighting and playback.
