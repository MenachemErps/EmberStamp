# RetroDate Review controls

This guide describes the Review changes merged in pull requests #53–#56. If the root README or AGENTS.md still describes stamp-based auto-rotation, this guide reflects the newer behavior. A release must be built from #56 or later to include the rotation change.

## Undo an accidental confirmation

Click **Undo** in the bar that appears after the decision, or press **Ctrl+Z** in Review. The bar is temporary; the keyboard shortcut can still undo a decision retained in the current app session. When you are editing the date field, Ctrl+Z can instead undo your text edit. The bar is not shown for a Confirm that changed nothing.

Undo covers Confirm, typing a date, No date, and Confirm all that agree. It restores the prior review decision and selects the restored photo. It does not undo a rotation, change the original scan, or reverse a file you already exported. Undo history is in memory only. The history is capped at 500 photo entries, so a bulk action larger than the cap cannot be fully reversed.

## Try brightened read on a difficult stamp

In Review, press **M** and draw a box around the whole stamp, then choose **Try brightened read**. If you did not mark a box, the button uses the best stamp box the reader found. It tries several ways to separate the digits from the background, including both black-and-white polarities, color masks, local contrast, dot merging, and different margins. This is the manual retry; the automatic scan fallback is unchanged.

A date from this retry still needs your confirmation. The number of variants that agree is not a probability that the date is right: the same reader can make the same mistake on similar versions of the crop. If no valid date is found, the message reports how many copies were tried and, when available, the closest text the reader saw.

## Rotate the scene, not the stamp

A date stamp is aligned to the film frame, not necessarily to the scene. The stamp's position and orientation still help find and read the digits, but they no longer determine which way to turn the photo.

- **R** turns right; **Shift+R** turns left. Neither sends the photo anywhere.
- **O** or **Auto-rotate** asks the configured AI helper to look at four small views of the whole photo, one per rotation. It requires an AI key and permission to send whole-photo previews. An unsure or failed answer leaves the photo as it is. Check the result before saving: the model can still be wrong even when it reports being sure.
- **Auto-rotate all** skips photos you already turned manually. Photos beyond the call limit are left as they were.
- **Save** is separate from Review. With the default save options, JPEG turns use an EXIF orientation tag without re-encoding the pixels; PNG turns rotate the pixels losslessly. A viewer must honor the JPEG tag to display the turn. Auto-rotate uses the same save path as a manual turn.

## Maintainer notes

- Undo: `app/src-tauri/src/services/undo.rs`, `app/src-tauri/src/commands/review.rs`, `app/src/services/undo-api.ts`, and `app/src/components/undo-bar.ts`. `undo_decision` is registered in `main.rs` and `decision-made` is the event that offers Undo. A no-op must not emit that event, because Undo targets the latest remembered decision.
- Brightened read: `crates/ember-core/src/enhance.rs` keeps the fast `read_box` path separate from `read_box_thorough`. `read_enhanced` uses the thorough path. Keep these results in Review and do not treat variant agreement as independent evidence.
- Rotation: `app/src-tauri/src/services/ai/orient.rs` decides from the scene. The Review commands and `RotateSummary` in `app/src/services/types.ts` must stay in sync. Do not bring back stamp-only rotation or reject a scene-based half turn because of the stamp.
- Windows smoke test: on copies, confirm and undo one uncertain photo, try the brightened read on a known difficult crop, then test auto-rotate with whole-photo permission off and on. Save a turned JPEG and PNG to a separate folder and verify both in a viewer. CI passing does not establish accuracy on real scans.
