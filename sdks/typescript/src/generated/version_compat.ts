// Generated contract-version compatibility helper for the Meerkat SDK
// Source: meerkat-contracts ContractVersion::is_compatible_with (version.rs)
//
// Compatibility: same major version (for 1.0+), or same major+minor (for 0.x). Mirrors `meerkat_contracts::ContractVersion::is_compatible_with`.

// ContractVersion::from_str strips the first '-' and its suffix, then parses three u32s.
function coreParts(version: string): number[] | null {
  if (typeof version !== "string") return null;
  const fields = version.split("-", 1)[0].split(".");
  if (fields.length !== 3 || !fields.every((field) => /^\+?[0-9]+$/.test(field))) {
    return null;
  }
  const parts = fields.map(Number);
  return parts.every((part) => part <= 0xffffffff) ? parts : null;
}

/**
 * True iff a server contract version is compatible with a client contract
 * version under the canonical rule (0.x: same major+minor; >=1.0: same major).
 */
export function isCompatibleWith(server: string, client: string): boolean {
  const s = coreParts(server);
  const c = coreParts(client);
  if (s === null || c === null) {
    return false;
  }
  if (s[0] === 0 && c[0] === 0) {
    return s[1] === c[1];
  }
  return s[0] === c[0];
}
