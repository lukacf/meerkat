"""The wire version must parse as a Rust ContractVersion before comparison."""

import pytest

from meerkat.generated.version_compat import is_compatible_with


@pytest.mark.parametrize(
    ("left", "right", "expected"),
    [
        ("0.9.33", "0.9.35", True),
        ("0.9.35-rc.1", "0.9.33-alpha.1+build.5", True),
        ("0.9.0", "0.10.0", False),
        ("1.2.3", "1.4294967295.4294967295", True),
        ("1.2.3", "2.2.3", False),
        ("+0.009.+35", "0.9.35", True),
        pytest.param("0.9." + "0" * 5000 + "35", "0.9.35", True, id="leading-zeros"),
    ],
)
def test_wire_version_compatibility(left, right, expected):
    assert is_compatible_with(left, right) is expected
    assert is_compatible_with(right, left) is expected


@pytest.mark.parametrize(
    "malformed",
    [
        "0.9",
        "0.9-rc.1",
        "0.9.33.1",
        ".9.33",
        "0.9.",
        "0.9.-1",
        "0.9. 1",
        "0.9.1\n",
        "0.9.1_0",
        "0.9.0x10",
        "0.9.1e3",
        "0.9.١",
        "0.9.4294967296",
        "0.9.1+build",
    ],
)
def test_invalid_wire_version_rejected_on_either_side(malformed):
    assert not is_compatible_with(malformed, "0.9.35")
    assert not is_compatible_with("0.9.35", malformed)
