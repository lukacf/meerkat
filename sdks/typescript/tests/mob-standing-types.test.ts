// The three vocabularies of `mob/standing` may grow: a later server can send
// a word this SDK does not list. The generated types say so: each alias is
// its known words or any other string, so an answer that carries such a
// word is a `MobStandingResult` and code that handles it type-checks.
import type {
  MobStandingResult,
  WireMobStanding,
  WireMobStandingComposed,
  WireMobStandingReason,
  WireMobUnknownCause,
} from "../src/generated/types.js";

const standing: WireMobStanding = "a_word_from_a_later_server";
const reason: WireMobStandingReason = "a_reason_from_a_later_server";
const cause: WireMobUnknownCause = "a_cause_from_a_later_server";

const later: MobStandingResult = {
  mob_id: "quiet",
  standing: "a_word_from_a_later_server",
  reason: "a_reason_from_a_later_server",
  causes: ["a_cause_from_a_later_server"],
};

// The known words are still the type's own: they stay assignable.
const known: WireMobStanding = "unknown";
const knownIdle: WireMobStanding = "idle";
const knownReason: WireMobStandingReason = "completed";
const knownCause: WireMobUnknownCause = "observation_timed_out";
const knownUnread: WireMobUnknownCause = "members_placed";

/**
 * A reader's handling: only the word `idle` reads as idle. A word it does
 * not know is treated as unknown, never as idle.
 */
function readsAsIdle(answer: MobStandingResult): boolean {
  switch (answer.standing) {
    case "idle":
      return true;
    default:
      return false;
  }
}

// The mark of a composed answer is an optional member of the answer. An
// answer without it is a `MobStandingResult`, and so is one with it; its
// own words are the answer's own vocabularies, so a word this SDK does not
// list is accepted inside it too.
const mark: WireMobStandingComposed = {
  own_standing: "unknown",
  own_causes: ["owned_mob_members_unread"],
};
const composedIdle: MobStandingResult = {
  mob_id: "planner",
  standing: "idle",
  composed: mark,
};
const laterMark: WireMobStandingComposed = {
  own_standing: "an_own_word_from_a_later_server",
};
// @ts-expect-error The mark holds the mob's own standing.
const emptyMark: WireMobStandingComposed = {};

/**
 * A reader that tells the two answers apart: the mob's own word, or the
 * host's word with the mob's own beside it. A composed answer with a word
 * the reader does not know is still not idle.
 */
function ownStanding(answer: MobStandingResult): WireMobStanding {
  return answer.composed ? answer.composed.own_standing : answer.standing;
}

// @ts-expect-error A standing is a word, not a number.
const notAWord: WireMobStanding = 7;
void [
  mark,
  composedIdle,
  laterMark,
  emptyMark,
  ownStanding,
  standing,
  reason,
  cause,
  later,
  known,
  knownIdle,
  knownReason,
  knownCause,
  knownUnread,
  readsAsIdle,
  notAWord,
];
