# How RetroDate reads a date stamp

Each step uses a method with a track record; the sources are listed at the end. Parameter values
are fractions of the print so they hold at any scan resolution. The code is the authority: the header
comment of `crates/ember-core/src/engine.rs` is kept in step with it, and this file follows that.

The order of events for one scan:

1. find the print;
2. read the places you told it about (remembered spots), if any;
3. search the four windows along the print's edges;
4. ask the stamp finder where on the whole scan the stamp is;
5. only if nothing confident turned up, read each window the way a click on it reads, then slide stamp-sized boxes along the strips;
6. decide the verdict, and say why when it is not *Read*;
7. (`boost`) if that still ended with no date it is sure of, look once more for faint rows of dots or dashes - this can only add a *Check*.

## 1. Find the print (`layout::print_rect`)
Flatbed scans often show a flat white or black band of scanner bed around the print. Rows and
columns from each side are trimmed while they are uniform (standard deviation < 10) and very dark or
very bright, never more than a quarter per side. (A genuinely black or blown-out edge of a photo can look
like scanner bed; the quarter limit is what keeps that from costing more than a quarter of a side.)

## 2. Where to look (`layout::search_windows`)
A date back exposes the date at one spot of the frame - usually the bottom right - so on a 4x6 print
the stamp lies **along a long edge, near a corner, facing outward** (the bottom of the digits points at
the edge), however the print lay on the scanner. Four windows per print (45% of the long side by 16%
of the short side, adjustable in Settings), each with the clockwise turn that makes its text upright:

| print | windows (turn) |
|---|---|
| landscape | bottom-right (0), top-left (180), bottom-left (0), top-right (180) |
| portrait | left-bottom (270), right-top (90), left-top (270), right-bottom (90) |

Searching only these windows removes most false finds (faces, clothes, the short ends of the print). A stamp
that would read upside down or sideways is not read at all; a box is never turned round to find a date in it.

## 3. Stamp ink score (`stamp_map`)
Colour thresholding in HSV or Lab is the usual first step for red/orange date stamps
(TimeStampExtractor v2, Stack Overflow's seven-segment answers). On its own it also catches red
clothes and walls, so the score is `warm = (R - B) * hue_weight(R - G)` passed through a **white
top-hat** (the image minus its morphological opening) with a kernel a little smaller than a digit:
only stroke-sized bright features survive. 30% of a top-hat of the red channel is added for faded,
peachy stamps. The threshold is the largest of Otsu, mean + 3 SD and an absolute floor, so a window
without a stamp yields almost nothing.

## 4. Rows (`line_finder`)
LED date digits are drawn as separate dashes. A small closing joins dashes into glyphs; a horizontal
dilation of 1.6 digit heights joins glyphs into rows. A row must be 0.5-1.8 digit heights tall and
2.5-14 times as long as it is tall; pieces of one row split by a wide gap are merged. Rows are ranked
by ink mass.

## 5. Reading a row: two readers

### 5a. The older template reader (`sevenseg`, `dots`)
The classic seven-segment OCR recipe (ssocr, PyImageSearch, SegoDec), made scale-free:
1. close gaps of ~6% of the row height;
2. **deslant**: try shears from -0.35 to 0.35 and keep the one with the most empty columns
   (date-back digits are often italic);
3. cut at empty columns (gaps < 6% of the height are bridged);
4. a mark under half the digit height near the top is the year apostrophe; a narrow full-height mark
   is a `1`;
5. everything else is resampled to 20x36, blurred, and compared by **normalised cross-correlation**
   with blurred templates of the ten seven-segment digits at two stroke widths. Blurring makes the
   match tolerant of dashed, solid and dotted strokes. Confidence combines the best score and its
   margin over the runner-up. (Dot-matrix stamps have their own reader, `dots`.)

### 5b. The trained reader (`stampnet`)
A small convolutional network (about 0.4 million parameters) that reads the row **from its colour pixels**: the
crop is scaled to 32 px high (at most 256 wide), normalised by its own mean and spread, five 3x3 convolutions turn
it into 64 columns, two 1-D convolutions add context, and a CTC head gives, per column, the probability of
blank / `0-9` / apostrophe / space. A prefix beam search turns that into the most likely texts; the first that is a
real date wins, and its **confidence is the probability the network gives to all texts that mean that same
date**. It runs in pure Rust (no runtime to install) and has the last word on a row: when it reads a date, that
replaces the older reader's; when it sees none, the older reader's date is kept at half confidence.

It was first trained only on generated stamps (`tools/stampnet/synth.py`, `train.py`) and can be taught from the
user's own confirmed stamps inside the app (see the README, "Teaching it with your own photos"). A reader trained
only on generated stamps is honest but less sure of real ones, which is why a clear stamp can score a modest
confidence.

When the network's top text is *not* a usable date (a year outside the range, a month 13), `constrain` scores a wider
set of candidate texts with the network's own probabilities (the CTC forward algorithm) and either offers the
closest usable reading with a confidence capped at 0.29 (never enough to skip review), or says there is no date and
why - rather than reporting an unlikely date from far down the list. Neighbouring photos' dates may nudge a torn
reading, never overturn one the network is at least 50% sure of, and are capped at 0.85.

## 6. Date (`date_parse`)
The apostrophe marks the two-digit year (`'98 7 15` is year first; `7 15 '98` is year last: month-day-year or
day-month-year). Validity rules out most swaps; the order setting breaks real ties (default "Automatic": US order).
Each reading carries an **order penalty**: with Automatic, year-last-with-apostrophe prefers month-day-year (0) over
day-month-year (1), year-first prefers year-month-day (0), and a stamp with no apostrophe prefers year-month-day.
With an explicit order chosen in Settings, that order is 0 and the others 2. If the reader added or merged a
group, one stray group is dropped or the digits re-split - those readings rank lower and never count as sure.
Two-digit years are placed inside the year range (default 1975-2015); a year outside it is **not a date at all**
(and the photo says so, with the date that was thrown away).

## 7. The stamp finder (`finder`)
A YOLO detector (Will Pike's, AGPL-3.0; see `THIRD-PARTY.md`), exported to ONNX and run in pure Rust with `tract`,
says where on the whole scan the stamp is. It only ever helps: a reading inside its box gets a bonus; its box is
read as hard as a box you drew; a reading it did not box is kept (it misses stamps). It says *where*, not *what*.
The user can teach a copy of it from their own boxes (`docs/FINDER.md`).

## 8. Remembered spots (`spot`)
A camera prints its date in the same place on every photo. Boxes the user marked or confirmed can be remembered as
*spots* (as fractions of the upright print, so they hold whichever way a print was scanned) and read very hard
first (3, 19 or 51 reads per spot).

## 9. The second look (`engine::analyze_image`) and the last look (`boost`)
Only when no clean, confident date has turned up: each window is read exactly the way a click on that corner reads
it (the reader that finds a stamp the first pass misses), then stamp-sized boxes are slid along each strip (never the
strip as one line: it is about seven times longer than the reader's input is wide). A date from the second look can
only be *Check*, never *Read*: it has no glow measure.

`boost` wraps the whole search (spots, finder, windows, second look) and a box you draw. When all of that ends with no
date it is sure of, it looks again with `dots::find_rows`, which proposes rows of dots or dashes from how the ink is
built rather than how much there is - so a faint dot-matrix stamp, or one beside a red sleeve, is still proposed - and
has the trained reader read each one. It can only add a *Check*, never a *Read*. The optional brightened read
(`enhance`, off by default) works the same way: a box nothing could give a date for is read once more from a
brightened copy, and what it finds always waits for you.

## 10. Verdict (`engine::finish_why`)
Candidates are ranked by `has_date * (0.65 confidence + 0.35 strength) - 0.04 * min(penalty, 5) + bonus`
(`has_date` is 1 with a date and 0.2 without; the bonus is for sitting inside the finder's box). *Strength* is how
much the row glows compared with the brightest row **that read as a date** (a bright shirt that reads as nothing does
not count). Rows of only 1s and 7s (blinds, fences, the scanner edge) have their confidence cut to 30%. A date the
reader is nearly blind to (confidence under 0.10) is kept as text but not offered as a date.

**Read** (`ok`) needs **all** of these, and the log's `verdict:` line (and Review's "why it is waiting for you" line) names the first that fails:
1. a complete date was read;
2. its order is *settled*: the usual layout (penalty 0), or the only date those digits can make (exactly three
   groups, no alternative date, penalty at most 2) - `25 12 '03` can only be 25 December;
3. confidence at least the "sure enough to skip review" setting (default 0.6);
4. strength at least 0.25;
5. no other reading gives a different date that is nearly as good (within 0.1);
6. the finder agrees: with no finder everything passes; with a finder box only a reading inside it does; when the
   finder saw no stamp nothing does;
7. a reading made from the finder's box is only trusted when the trained reader made it.

Anything else is **Check**; no row at all is **No stamp**. The test `tests/synthetic_scans.rs` (drawn scans in all four
orientations) requires at least 6 of 8 right and **none wrong while marked Read**; never loosen that.

## 11. Saving (`exif`, `export`)
A minimal EXIF block (IFD0 DateTime + Exif IFD DateTimeOriginal/DateTimeDigitized, optional Orientation) is written
into a JPEG `APP1` segment or a PNG `eXIf` chunk; the image data is copied byte for byte. Only those tags are
written (camera make, exposure and GPS in an old block are not carried over); the Orientation tag of a photo the user
did not turn is kept, and a photo whose picture was turned drops it so the turn is not applied twice. Times are noon
plus one second per photo of the same day, so libraries keep scan order. Copies are written to a temporary name
(`<name>.retrodate-tmp`) and renamed; a copy is never written over its own source (checked on the real files, however
the folder is spelled), and two photos with the same name are saved as `name.jpg` and `name_2.jpg`. With *Change the
originals*, the first, true original is backed up in `.retrodate-backups` (a backup the older program, called Emberstamp,
made in `.emberstamp-backups` counts as that first original too, so it is never replaced by an already-dated copy).

## Sources
* PyImageSearch, *Recognizing digits with OpenCV and Python* (seven-segment region tests).
* ssocr - Seven Segment Optical Character Recognition (thresholding, segmentation, deterministic decoding).
* scottmudge/SegoDec - simple, reliable seven-segment OCR (contrast, per-segment sampling).
* Stack Overflow 65559254 / 65784205 - Lab/HSV thresholding and template matching for 7-segment digits.
* BoazArdel/TimeStampExtractor v2 - HSV red mask + connected components for photo date stamps, AI as fallback.
* chrizzlewizzle/Date-stamp-OCR-tool - camera date formats, century pivot, seven-segment fonts.
* Big Iron, *Backfilling dates on scanned photos* - layered evidence and honest confidence tags.
* Graves, Fernandez, Gomez and Schmidhuber, *Connectionist temporal classification* (the CTC loss the trained reader uses).
* Google material-color-utilities and m3.material.io - HCT tonal palettes and colour roles.
