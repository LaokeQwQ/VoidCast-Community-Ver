# Show recovery, preview presets and performance reports

For **VoidCast Community and Pro in Studio**. Use **Project** in the top bar or **F11** to recover a show. Use **About** to change preview presets, read a performance report or export diagnostics. Developer options are not required.

## Studio closed unexpectedly. How do I get my show back?

1. Reopen Studio on the **same computer, with the same user account and edition**. Community and Pro keep separate recovery lists. Recovery Center may open at startup. Otherwise, choose **Project → Recovery Center**. If another show is being previewed, select **Discard preview** first.
2. Check the show name, age, format version, clip count and number of snapshots. **Each row is a session**, not a file. The number beside Recovery Center counts sessions on this page. Each page lists up to 32, newest valid snapshot first within the scanned batch. If **Next page** appears, continue there. Even an empty page can have more results when a scan limit is reached. **Refresh** starts over. A session still in use by another window is excluded.
3. To keep any edits on the current desk, choose **Save current as…** first. Return to editing, stop Stage, NDI and Spout outputs, let transitions finish and resolve pending FX previews and phrase drafts. Select **Restore** on the correct row. **If the current show has no unsaved changes, one click replaces the desk.** Otherwise, select **Discard edits & restore** within 10 seconds only if you no longer need those edits.
4. Studio opens the **newest valid snapshot** in that session, skipping damaged or incompatible copies. It opens as an untitled show. It does not overwrite the original, resume playback or start outputs. Choose **Project → Save current as…** and use a new name such as `Saturday-recovered.voidshow`. Shortcut: **Ctrl+Shift+S** or **⇧⌘S** on macOS.
5. If media is offline, go to **Project → Relink current workspace → Locate media folder…**. Compare the old and proposed paths, select **Apply new paths**, then save the show again. Snapshots store references, not copies of videos or images.

**Clearing an old session?** Check that the saved show opens, then select **Discard → Confirm discard** on its row. This removes the session’s recovery copies, not just one snapshot. Avoid clearing the recovery folder by hand; unreadable files may have been retained. If the workspace or snapshot has changed, select **Refresh** and review the row again.

### How can I check that autosave is working?

In a normal Studio session, Studio checks for show edits about every 15 seconds. Open **Project** and look for **Verified autosave** and its age. Unchanged shows are not written repeatedly. Transitions, preflight, practice and confirmation dialogs can delay the next snapshot. Each session normally retains the last **three valid snapshots**. If autosave fails, save a separate copy immediately and check free space and write permissions.

Autosave is **crash recovery, not version history**. Edits after the last verified snapshot, unapplied previews and local drafts may not be recoverable. Do not rely on recovering work after saving normally, confirming a discard or replacing a show. Save important versions separately.

## Which preset should I rehearse with?

Stop external outputs, leave practice and any temporary quality test, then close other panels. Open **About → Preview presets** and start with **Balanced**.

| Preset | Preview quality | Hover playback |
|---|---|---|
| Low | Economy, to reduce preview load | Off |
| Balanced | Adapts to window size and load | On |
| High | Prioritizes detail, up to 720p with GPU acceleration | On |

Presets change only these two settings, not Program size. Changing presets restarts **Current session** measurements. To compare presets, export the first report before switching, then rehearse the same clips, layers and effects. During this Studio session, **Restore original** returns to the settings before the first switch. Manually changing either preference or restarting Studio clears this option.

## How do I investigate a hitch after a set?

1. For GPU and VRAM readings, enable **Settings → General → Performance meter** before rehearsal or the show. Unsupported metrics appear as **—**, not zero.
2. Hold **Go live** for three seconds, review preflight, resolve any issues and confirm **Enter On-Air** when prompted. Locking the desk does not start external outputs. Recording is automatic; no report window needs to be open. Playback in editing mode counts toward **Current session** instead.
3. After the set, hold **Back to Studio** for three seconds and release. **Within 12 seconds**, hold **Confirm exit** for three seconds. Narrow windows use **Exit**. Returning to editing does not stop external outputs.
4. Open **About → Show performance**. Choose **Last On-Air run** or **Current session**. **Export any report you need before switching shows, going On-Air again or closing Studio.** Reports are not restored from show files or autosaves.

| Metric | Interpretation |
|---|---|
| Compose / Frame interval | Time spent composing locally versus the gap between completed passes. Gaps exclude deliberate NDI idle periods. Neither verifies what a receiver displayed. |
| P95 / P99 / Max | The first two are estimates over the entire run. P99 of 35 ms means roughly 99% of samples were at or below 35 ms. Max is the longest actual sample. |
| Longest blocked period | Longest continuous wait for Program, rendering or media. Deliberate freezes and blackouts are excluded. |
| System peaks | System-wide CPU, GPU, RAM and VRAM peaks, not just Studio usage. |

## How do I share diagnostics with support?

Select the run, click **Export sanitized ZIP**, then click **Show file** when it appears. Each export creates a new ZIP in the Studio profile’s `Diagnostics` folder. Nothing is uploaded automatically. Keep the archives you need and delete old ZIPs manually.

- `report.txt`: a summary in the current interface language.
- `report.json`: build, platform, run settings, timings and load statistics. Output readiness describes local status only.
- `hardware.csv`: the last valid value for each metric in each of the most recent 600 sampled minutes. Blank cells mean unavailable.

The ZIP excludes projects, media, paths, logs and accounts. **Recovery snapshots are not diagnostic packages.** They may contain media paths. Share only a diagnostic ZIP you have reviewed.
