# Moving a show | VoidCast Studio Community / Pro

**Copy the entire package, not just the `.voidshow` file.** Import, collection and verification work the same in both editions. Turn off external output, finish transitions and return to editing. Back up with F11 → **Save current as…**. Keep the originals until rehearsal passes.

This release reads `.voidshow` v1–v8. Shows with two decks, default deck names, colors and layer order, no AutoShow timeline and no project phrases save as v7. Others save as v8. Timelines and project phrases use extended v8, which earlier v8 readers may reject. **Save As does not downgrade.** Use the same release on both machines.

## 1. Import from Resolume (skip for VoidCast shows)

1. Press F9 and choose a local XML composition (`.avc`, `.avc6` or `.avc7`). Choose **Locate media…** for missing files. If different sources match one file, compare paths and visuals. Click **Use for this clip** only for confirmed matches.
2. Choose **Batch import** → **Test batch frames**, then review destinations. Failed decodes are skipped. Batches fill blank or new decks. **Single-page import replaces a whole deck, including gaps.** Pages split at ten columns and the available visual track count. Split layers cannot play together. Beyond six decks, save batches as separate shows.
3. F9 video proxies omit audio and alpha. Clips using proxies collect only proxies. Choose **Use originals** before importing if needed.
4. **Map common FX** approximates some effects and opacity animations, not groups, plug-ins or audio. Render complex composites in the source app first. Confirm import, read the **Compatibility report** and save a new show. Imported clips do not autoplay.

## 2. Collect on the original machine

- [ ] F11 collects the **current workspace**. Choose **Discard preview** for an unrelated preview. To collect the previewed show instead, save your edits and **Load show** first.
- [ ] Save As does not collect media. Choose **Collect show and media** and pick a local folder outside the app, without links. Fix offline slots or **Missing timeline visual** warnings and collect again.
- [ ] Copy the whole folder. Keep `Show.voidshow`, `Media.json` and `Media/` together without renaming anything inside. Built-in templates may need no files.

## 3. Verify and rehearse on the new machine

1. Disconnect the old drive. Choose F11 → **Open package folder**, select the folder containing both `Show.voidshow` and `Media.json`, and wait for results. **A preview alone is not verification.** After cancellation, retry with **Verify media package**. Missing or invalid inventory? Recopy or collect again.
2. Check **Originally offline**, **Affected slots** and timeline warnings. Originally offline files were not collected. Failed files stay offline in the preview. Resolve warnings even if loading is available. Size and SHA-256 checks do not test decoding or external relinks.
3. **Load show** stops Program and replaces the workspace. Preview each deck’s first and last visuals, same-name clips and transparency. Rehearse AutoShow from the start, especially changed cues. In timeline warnings, `D6 / L1 / C60` means deck 6, layer 1, local column 10 (global column 60).
4. Bring and play songs separately. Rebind audio inputs after loading. Check local routing before enabling output. Packages do not transfer Pro-only features or drivers to Community.

**Missing visuals?** Restore package files from an intact copy and reopen it. Verification after loading checks the original on disk without refreshing the workspace. For originally offline clips, use F11 → **Relink current workspace** → **Locate media folder…**. Review matches before **Apply new paths**. Saving creates a separate show, not an updated package. Collect again before moving.
