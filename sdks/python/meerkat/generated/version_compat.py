"""Generated contract-version compatibility helper for the Meerkat SDK.

Source: meerkat-contracts ContractVersion::is_compatible_with (version.rs)

Compatibility: same major version (for 1.0+), or same major+minor (for 0.x). Mirrors `meerkat_contracts::ContractVersion::is_compatible_with`.
"""

from __future__ import annotations


def _core_parts(version: str) -> list[int] | None:
    # ContractVersion::from_str strips the first '-' and its suffix, then parses three u32s.
    if not isinstance(version, str):
        return None
    fields = version.partition("-")[0].split(".")
    if len(fields) != 3:
        return None
    parts = []
    for field in fields:
        digits = field.removeprefix("+")
        if not digits.isascii() or not digits.isdecimal():
            return None
        digits = digits.lstrip("0") or "0"
        if len(digits) > 10 or int(digits) > 0xFFFFFFFF:
            return None
        parts.append(int(digits))
    return parts


def is_compatible_with(server: str, client: str) -> bool:
    """True iff a server contract version is compatible with a client version.

    Canonical rule: 0.x requires same major+minor; >=1.0 requires same major.
    """
    s_parts = _core_parts(server)
    c_parts = _core_parts(client)
    if s_parts is None or c_parts is None:
        return False
    if s_parts[0] == 0 and c_parts[0] == 0:
        return s_parts[1] == c_parts[1]
    return s_parts[0] == c_parts[0]
