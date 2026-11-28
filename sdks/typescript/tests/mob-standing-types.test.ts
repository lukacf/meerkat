// The three vocabularies of `mob/standing` may grow: a later server can send
// a word this SDK does not list. The generated types say so: each alias is
// its known words or any other string, so an answer that carries such a
// word is a `MobStandingResult` and code that handles it type-checks.
import type {
  MobStandingResult,
  WireMobStanding,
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

// @ts-expect-error A standing is a word, not a number.
const notAWord: WireMobStanding = 7;
void [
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
