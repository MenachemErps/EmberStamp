// Checks how the Scan page's "why photos are waiting" card sorts the engine's reasons.
//
// Run it from the app folder:   node --experimental-strip-types tests/why-summary.test.mts
// (CI runs it too, in the Windows job, right after the type check.)
//
// The SENTENCES below are copies of what the engine writes: `engine::why_not_ok`, `engine::verdict_for` and
// `scanner::EXTRA_SEARCH_WHY` in Rust. This test cannot see the Rust side, so when one of those sentences is reworded,
// change the copy here AND the matching pattern in src/services/why-summary.ts, or the photos with that reason fall into
// "Waiting for another reason". (The card still works when that happens - it just says less.)

import assert from "node:assert/strict";
import { groupFor, summarize } from "../src/services/why-summary.ts";

const S = {
  reader: "the reader is only 52% sure of it (60% is needed to skip review)",
  readerOther: "the reader is only 9% sure of it (60% is needed to skip review)",
  none: "the stamp finder saw no stamp on this photo",
  elsewhere: "the stamp finder found a stamp somewhere other than where this was read",
  order: "the order of the numbers is a guess (\"6 4 '99\" could mean more than one date, or is not in the usual layout)",
  faint: "the stamp looks much fainter than something else in the same picture",
  rival: "another reading in the picture gives a different date that is nearly as good",
  nodate: "no complete date could be read from it",
  nodate2: "the best reading has no date",
  box: "it was read from the finder's box and the trained reader is not available to confirm it",
  extra:
    "it came from an extra search (a stamp spot you remembered, the second-chance search for faint dots or dashes, or the brightened read), and a date found that way always waits for you to confirm it",
};

// every sentence lands in its own group, and the numbers inside them never split a group
const keys = Object.fromEntries(Object.entries(S).map(([k, v]) => [k, groupFor(v).key]));
assert.deepEqual(keys, {
  reader: "reader", readerOther: "reader", none: "finder-none", elsewhere: "finder-elsewhere", order: "order",
  faint: "faint", rival: "rival", nodate: "no-date", nodate2: "no-date", box: "finder-box", extra: "extra",
});

// no reason, an empty one, or one nobody wrote falls in "other"
for (const v of [undefined, null, "", "   ", "something new the engine says one day"]) assert.equal(groupFor(v).key, "other");
// case and surrounding spaces do not matter
assert.equal(groupFor("  The Reader Is Only 3% sure").key, "reader");

const records = [
  { id: 0, status: "ok", why: null },
  { id: 1, status: "check", why: S.reader },
  { id: 2, status: "check", why: S.none },
  { id: 3, status: "check", why: S.readerOther },
  { id: 4, status: "confirmed", why: S.reader }, // confirmed since: no longer waiting
  { id: 5, status: "check", why: S.none },
  { id: 6, status: "check", why: S.none },
  { id: 7, status: "no_stamp", why: null },
  { id: 8, status: "check", why: undefined }, // an older record with no reason
  undefined, // a hole in the list (a photo not read yet)
  null,
];
const out = summarize(records);
assert.deepEqual(out.map((g) => [g.key, g.count, g.firstId]), [
  ["finder-none", 3, 2],
  ["reader", 2, 1],
  ["other", 1, 8],
]);

// the first photo of a group is the LOWEST number, even when a later one is listed first
assert.equal(summarize([{ id: 9, status: "check", why: S.order }, { id: 4, status: "check", why: S.order }])[0].firstId, 4);
// nothing waiting: nothing to show
assert.deepEqual(summarize([]), []);
assert.deepEqual(summarize([{ id: 0, status: "ok" }, { id: 1, status: "confirmed" }]), []);
// ties are sorted by name, so the order never jumps about between redraws
const tie = summarize([{ id: 0, status: "check", why: S.order }, { id: 1, status: "check", why: S.faint }]);
assert.deepEqual(tie.map((g) => g.label), [...tie.map((g) => g.label)].sort((a, b) => a.localeCompare(b)));

console.log("why-summary: all checks passed (" + out.map((g) => `${g.count} x ${g.label}`).join(" | ") + ")");
