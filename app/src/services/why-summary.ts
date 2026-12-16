// Counts WHY the photos that need a look are waiting, for the Scan page: "96 because the finder saw no stamp, 31 because
// the reader is under 60% sure ...". The reason on each photo is the engine's own sentence (see `PhotoRecord.why`); those
// sentences carry numbers ("52% sure"), so they are sorted into a few plain groups here.
//
// This file has no imports besides a type, so it can be tested on its own.

/** The part of a photo record this needs (a real `PhotoRecord` has all of it). */
export interface WhyInput {
  id: number;
  status: string;
  why?: string | null;
}

export interface WhyGroup {
  /** A stable name for the group. */
  key: string;
  /** What the user reads. */
  label: string;
  /** One line of help: what usually fixes it. */
  hint: string;
  /** How many photos. */
  count: number;
  /** The first photo in the list that belongs to the group (the "Look" button opens it). */
  firstId: number;
}

interface Rule {
  key: string;
  label: string;
  hint: string;
  /** Matches the start of the engine's sentence. */
  test: RegExp;
}

// The sentences come from `engine::why_not_ok`, `engine::verdict_for` and `scanner::EXTRA_SEARCH_WHY`.
const RULES: Rule[] = [
  {
    key: "reader",
    label: "The reader is not sure enough",
    hint: "Teaching the reader from your confirmed stamps helps most (Settings > Teaching).",
    test: /^the reader is only/i,
  },
  {
    key: "finder-none",
    label: "The stamp finder saw no stamp",
    hint: "Teaching the finder from boxes you draw (M in Review) helps most.",
    test: /^the stamp finder saw no stamp/i,
  },
  {
    key: "finder-elsewhere",
    label: "The finder found a stamp somewhere else",
    hint: "The finder boxed a different spot from the one that was read. Look at which is the stamp.",
    test: /^the stamp finder found a stamp somewhere other/i,
  },
  {
    key: "order",
    label: "The order of the numbers is a guess",
    hint: "Month and day could be swapped. Only you can say which.",
    test: /^the order of the numbers is a guess/i,
  },
  {
    key: "faint",
    label: "The stamp is much fainter than something else",
    hint: "Another bright row in the picture is far stronger than this stamp.",
    test: /^the stamp looks much fainter/i,
  },
  {
    key: "rival",
    label: "Two different dates read about equally well",
    hint: "Another reading in the picture gives a different date that is nearly as good.",
    test: /^another reading in the picture/i,
  },
  {
    key: "no-date",
    label: "No complete date could be read",
    hint: "Something stamp-like was found, but not a full date. Draw a box round the stamp (M) to read it harder.",
    test: /^(no complete date|the best reading has no date)/i,
  },
  {
    key: "finder-box",
    label: "Read from the finder's box only",
    hint: "The trained reader was not available to confirm what was read from the finder's box.",
    test: /^it was read from the finder's box/i,
  },
  {
    key: "extra",
    label: "Found by an extra search",
    hint: "A remembered spot, the second-chance search or the brightened read found it. A date found that way always waits for you.",
    test: /^it came from an extra search/i,
  },
];

const OTHER: Omit<Rule, "test"> = {
  key: "other",
  label: "Waiting for another reason",
  hint: "No engine reason was recorded for these. Open one to see what was read.",
};

/** Which group a reason belongs to. */
export function groupFor(why: string | null | undefined): Omit<Rule, "test"> {
  const text = (why ?? "").trim();
  const hit = RULES.find((r) => r.test.test(text));
  if (!hit) return OTHER;
  const { test: _unused, ...group } = hit;
  void _unused;
  return group;
}

/**
 * The reasons for the photos still waiting for a look, biggest group first. A photo counts only while its status is
 * "check": once you confirm it, or it is read as ok, it is no longer waiting.
 */
export function summarize(records: ReadonlyArray<WhyInput | undefined | null>): WhyGroup[] {
  const groups = new Map<string, WhyGroup>();
  for (const r of records) {
    if (!r || r.status !== "check") continue;
    const g = groupFor(r.why);
    const have = groups.get(g.key);
    if (have) {
      have.count += 1;
      // the lowest-numbered photo, so "Look" opens the first of them in the list
      if (r.id < have.firstId) have.firstId = r.id;
    } else {
      groups.set(g.key, { ...g, count: 1, firstId: r.id });
    }
  }
  return [...groups.values()].sort((a, b) => b.count - a.count || a.label.localeCompare(b.label));
}
