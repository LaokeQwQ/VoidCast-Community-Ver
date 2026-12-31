# Community plugins: try, build and share a Look

[简体中文](PLUGINS.zh-CN.md) · [Catalog](../marketplace/index.json) · [Builder](../examples/plugin/look_pack.py) · [Live guide](vj-live.md)

**[Get the 0.3.0 packs](https://github.com/LaokeQwQ/VoidCast-Community-Ver/releases/tag/v0.3.0).** Under Assets, choose a `.voidpkg` and compare its SHA-256 with the published checksums. The same three Looks ship in the app. You only need the standalone file to share or inspect a pack.

A Look remembers which built-in generators to put in a column. It contains no media, audio or executable code. You can try it without connecting an output or installing anything.

## Start with Blue Hour

1. Save a copy of the show. In **Authoring**, stop outputs, finish any transition and leave guided practice. Set pad clicks to **Preview**. Select an empty pad in the column you want.
2. Open **F7 → Plugins → Marketplace** and choose **Blue Hour**. Or use **Open file…** to inspect a local `.voidpkg`; you can also drop one file here. Review the ID, author, version, license and layer list. The card describes the contents; it doesn't play a clip.
3. Choose **Add to Looks**. If the Look is already saved, choose **Find in library**. In the library, **Mine** shows personal copies; **Local** also searches built-ins. Search by title, author or tag.
4. Check the Deck and column printed on **Stage**. Click it to place the Look without changing Program or the show BPM. The suggested empty column can be on another Deck. A Look needs one Material or Overlay track per generator. Check the proposed layout if the tracks were remapped.
5. In column review, switch between **Layers** and **Sketch**. If the review isn’t open, right-click the column header and choose **Review column**. For a moving preview, choose **Close review**, then click a clip’s title. With **Play now** selected, a left click on a header launches that column immediately. Pad Preview mode does not intercept number keys, MIDI or OSC.

**Keep the original column?** Use **Stage**, not **Replace col**. Confirming **Replace** clears all four clips and their pad FX, even on rows marked `null`. If no column is free, make space in a copy of the show first.

| Sample | Tracks | A move to try in rehearsal |
| --- | --- | --- |
| [Blue Hour](../marketplace/community.blue-hour/payload.json) · 86 BPM | 2 | Start with dark pillars. Raise the refracted light just enough to catch their edges. |
| [Mercury Fold](../marketplace/community.mercury-fold/payload.json) · 106 BPM | 2 | Let liquid chrome fill the frame. Fade in the ribbon over eight beats and take it back out. |
| [Vanishing Point](../marketplace/community.vanishing-point/payload.json) · 122 BPM | 3 | Set a grid behind the pillars. Bring in the ribbon on the next phrase. |

The BPM values are search hints. The moves are yours to perform, not recorded automation. No sample adds a strobe effect. Check your own layers, FX and brightness with outputs off before a show.

## What gets saved, and how to undo it

A package is a snapshot. Opening it does not install a runtime or subscribe you to updates. Keep your original package and show before testing a new version.

| File or profile | Try it | Undo or remove |
| --- | --- | --- |
| Look · `look-v1` | Add it to the library, then stage it separately. | **F7 → Mine → Delete** removes the local copy. It leaves staged clips alone. Reopen the earlier show to restore a replaced column. |
| FX rack · `rack-v1` or `.voidfx` | **Mix** adjusts the copy. **Save as FX preset** leaves active FX alone. Preview it in **Effects → Presets & save → My presets**. | Discard the preview. Use **Remove…** on the saved copy. Removing a preset does not roll back an applied rack. |
| Four-beat gesture · `gesture-v1` | **Open in draft** opens an empty slot in the phrase editor. Click **Preview**, not Play. The gesture uses your own visual FX pads, not an audio sample. | Use **Undo** before saving. To remove a saved copy, right-click its slot and choose **Remove favorite…**. |
| MIDI · `controller-map` | Back up the current map. Check the assignments, choose a free A–C slot and confirm. Only **M → Load** changes the active map. | Load the earlier map in **M**. Restoring it does not erase the imported slot. |

If import is disabled, stop outputs, leave practice and return to normal Authoring. If a file fails validation, use **Back to previous preview** when offered. For a digest mismatch, get a fresh copy from a trusted source rather than editing the digest.

## Share a local creation

- **One column:** select a column with a built-in generator. In **F7 → From column**, enter a name, author and comma-separated tags. Choose **Save to my library**. Only the generators and Look metadata travel. Files, inputs, lyrics, effects and mixer settings stay on your machine.
- **One file:** select your Look, open **Plugins → Pack from this desk**, choose the source and **Export .voidpkg** to a new filename. Reopen it and check the card. The app creates a new content-based package ID; export does not preserve a publisher's manifest, license or release history. Keep the original with its credits.
- **Plain Look JSON:** use **Import JSON** in F7, not the plugin picker. A plain Look is the `content` object below, without the package wrapper. Import up to 32 files at once, each at most 16 KiB. An optional **Team Hub** can share Looks with your own team. It does not publish packages to this repository.

## Build a catalog package

The repository lists **Looks only**. F7 also reads the other local profiles above. The catalog is [source in this repository](../marketplace/index.json), not a hosted store. The offline selection in F7 ships with the app and changes only with a new build.

Use Python 3.9+ from the repository root. No third-party dependencies, account or network are needed. Start with new output names; the builder never overwrites a file.

```sh
python examples/plugin/look_pack.py list
python examples/plugin/look_pack.py check
python examples/plugin/look_pack.py test
python examples/plugin/look_pack.py build community.blue-hour blue-hour.voidpkg
python examples/plugin/look_pack.py check blue-hour.voidpkg
```

The last check compares the entire file with a reproducible build from this checkout. Other valid F7 packages, including app exports, need not match.

### Make your own

1. Copy the [Blue Hour directory](../marketplace/community.blue-hour) to `marketplace/community.my-look/`. Use a unique stable ID: `community.` followed by a lowercase letter, then lowercase letters, digits or single internal hyphens; 72 characters total at most. Keep only `manifest.json`, `payload.json` and an optional `README.md` (up to 64 KiB). Use ordinary files. Save JSON as UTF-8 without BOM, with LF line endings and a final LF.
2. Edit the [payload](../marketplace/community.blue-hour/payload.json). For instance, this is a two-track Look:

```json
{
  "profile": "look-v1",
  "content": {
    "version": 1,
    "name": "Blue Hour",
    "author": "VoidCast Community",
    "tags": ["ambient", "prism", "开场", "折射"],
    "bpm": 86,
    "layers": [6, 10, null, null]
  }
}
```

   Use a new name (1–64 characters), author (1–48), up to eight tags (1–24 each) and a number from 40 to 240 for BPM. Use printable text without outer spaces. The four positions address physical L1–L4 even after reordering. Each is `null` or an integer generator ID from 0 to 11; at least one must be populated. Generator 0 is valid. Do not add code, file paths, URLs or custom fields.

3. Compute the hash over the **exact payload bytes**. The command below uses the example ID; replace it with yours. It works before the new entry has been indexed.

```sh
python examples/plugin/look_pack.py digest community.blue-hour
```

4. Copy the lowercase digest into `sha256` in the [manifest](../marketplace/community.blue-hour/manifest.json) and corresponding item in [index.json](../marketplace/index.json). Match the directory ID, name, author, package version, kind and license in both. Keep name and author identical to the Look. Start at `1.0.0` for the package. Keep the manifest's `schema_version` and `engine_api_min` at the string `"1"`, `kind` at `show-template`, `entry_point` at `payload.json` and both permission flags false.
5. Insert one index item per ID in ascending order. Set `profile` to `look-v1`, `min_studio` to the earliest compatible Studio version (at least `0.3.0`), `preview.en` and `preview.zh-CN` to short rehearsal instructions (up to 160 characters each), and `source` to a credit and origin note (up to 320). Keep the index at schema `"1"`, no more than 256 items and 1 MiB. Run the checks and build your ID as above. Open the package in F7 and rehearse it in a copy of a show.

**Wire format:** a catalog package contains two regular files at the root of a stored ZIP32 archive, each at most 16 KiB. F7's broader local reader accepts stored or deflated ZIP32 up to 2 MiB, a manifest up to 16 KiB and a payload up to 1 MiB before profile checks. A `show-template` payload is capped at 128 KiB and wraps one `look-v1`, `rack-v1` or `gesture-v1` object. A `controller-map` carries a nonempty exported MIDI map directly, up to 64 KiB. Use F7 to export those other profiles. A README belongs in the source directory only. Never pack scripts, code modules, shaders or media.

## Submit, review and release

- **Author:** send a pull request with the source folder and index change, not built archives. State what changed, who made it, redistribution terms, required tracks, Studio version tested and any sharp brightness or motion changes. Avoid personal paths, credentials and private show details. The three examples use `AGPL-3.0-or-later`; see [LICENSE](../LICENSE) and the [plugin interface exception](../LICENSE-EXCEPTION-PLUGINS.md) for its scope.
- **Reviewer:** inspect the source and credits, check the license, run the checks and open the built package in F7. Confirm the preview instructions in both languages, the empty-column destination, duplicate import and removal. Verify Program and BPM did not change. Check with the minimum supported version before accepting a compatibility claim. A SHA-256 hash checks bytes, not identity or authorship.
- **Maintainer:** keep the ID for updates. Increase the package version for any changed archive: patch for fixes, minor for compatible additions, major for incompatible changes. Compare against the last published index; explicitly review removals and changed minimum versions. Never replace published bytes under an existing version. Inclusion in the catalog does not automatically add an item to the offline selection.

```sh
python examples/plugin/look_pack.py release dist
python examples/plugin/look_pack.py check --previous dist/index.json
```

`release` needs a new or empty directory. It writes `<id>-<version>.voidpkg`, `index.json` and `SHA256SUMS` covering the **archives and index**. For the next change, keep that index and run the second command against it before releasing to another directory. To withdraw a broken release, remove the entry and source folder together in a reviewed change, or restore the last good payload under a **newer** version. Tell users which version to restore; existing local copies do not update automatically.
