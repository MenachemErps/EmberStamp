# Stamp reader training

A small CRNN-style network (about 0.4 M parameters) that reads one stamp row from the colour
pixels, trained only on generated stamps (`synth.py`): LED dashes, dot matrix and solid
seven-segment digits; orange, red, yellow and yellow-green; slanted, faint, burnt out; on stripes,
leaves, red stitching and white walls; blurred, grainy, JPEG'd. 8% of samples hold no stamp and 4%
an upside-down one, both labelled "nothing".

    python tools/stampnet/synth.py 1 sheet.png       # look at 24 samples
    python tools/stampnet/train.py --out crates/ember-core/assets

CTC is used with prefix beam search at read time (in Rust), which keeps doubled digits such as
`'00` and `11` apart. Only three-group readings that are valid dates are accepted.

Accuracy in `stampnet.txt` is on generated stamps; real scans are the real test.
