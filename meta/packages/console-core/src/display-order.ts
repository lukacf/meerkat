/** User-facing names, e.g. Worker 2 before Worker 10. Keep the collator
 * out of sort callbacks. Stable sorts keep the supplied order for ties
 * unless a view provides its own rank or identifier as a tiebreaker.
 * Never use this order for protocol cursors or canonical keys. */
export const compareDisplayNames = new Intl.Collator(undefined, {
  numeric: true,
  sensitivity: "base",
}).compare;
