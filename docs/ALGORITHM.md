# How Emberstamp reads a date stamp

Each step uses a method with a track record; the sources are listed at the end. Parameter values
are fractions of the print so they hold at any scan resolution.

## 1. Find the print (`layout::print_rect`)
Flatbed scans often show a flat white or black band of scanner bed around the print. Rows and
columns from each side are trimmed while they are uniform (standard deviation < 10) and very dark or
very bright, never more than a quarter per side.

## 2. Where to look (`layout::search_windows`)
A date back exposes the date at one spot of the frame - usually the bottom right - so on a 4x6 print
the stamp lies **along a long edge, near a corner, facing outward** (the bottom of the digits points at
the edge), however the print lay on the scanner. Four windows per print (45% of the long side by 16%
of the short side, adjustable), each with the clockwise turn that makes its text upright:

| print | windows (turn) |
|---|---|
| landscape | bottom-right (0), top-left (180), bottom-left (0), top-right (180) |
| portrait | left-bottom (270), right-top (90), left-top (270), right-bottom (90) |

Searching only these windows removes most false finds (faces, clothes, the short ends of the print).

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

## 5. Characters (`sevenseg`)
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
   margin over the runner-up.

## 6. Date (`date_parse`)
The apostrophe marks the two-digit year (`'98 7 15` YMD, `7 15 '98` MDY or DMY). Validity rules out
most swaps; the order setting breaks real ties (default US order). If the reader added or merged a
group, one stray group is dropped or the digits re-split - those readings rank lower and never count
as sure. Two-digit years are placed inside the year range (default 1975-2015).

## 7. Verdict (`engine::finish`)
Candidates are ranked by `has_date * (0.55 confidence + 0.45 strength)` minus a parse penalty. Rows of
only 1s and 7s (blinds, fences, the scanner edge) have their confidence cut to 30%. **Read** (`ok`)
needs: a valid date with no parse penalty, confidence >= the setting (0.6), the strongest ink of all
candidates (>= 50% of the best) and no rival row giving a different date within 0.1. Anything else is
**Check**; no row at all is **No stamp**.

## 8. Saving (`exif`, `export`)
A minimal EXIF block (IFD0 DateTime + Exif IFD DateTimeOriginal/DateTimeDigitized, optional
Orientation) is written into a JPEG `APP1` segment or a PNG `eXIf` chunk; the image data is copied
byte for byte. Times are noon plus one second per photo of the same day, so libraries keep scan order.
Copies are written to a temporary name and renamed.

## Sources
* PyImageSearch, *Recognizing digits with OpenCV and Python* (seven-segment region tests).
* ssocr - Seven Segment Optical Character Recognition (thresholding, segmentation, deterministic decoding).
* scottmudge/SegoDec - simple, reliable seven-segment OCR (contrast, per-segment sampling).
* Stack Overflow 65559254 / 65784205 - Lab/HSV thresholding and template matching for 7-segment digits.
* BoazArdel/TimeStampExtractor v2 - HSV red mask + connected components for photo date stamps, AI as fallback.
* chrizzlewizzle/Date-stamp-OCR-tool - camera date formats, century pivot, seven-segment fonts.
* Big Iron, *Backfilling dates on scanned photos* - layered evidence and honest confidence tags.
* Google material-color-utilities and m3.material.io - HCT tonal palettes and colour roles.
