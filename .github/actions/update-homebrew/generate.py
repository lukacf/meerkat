"""Render the existing rkat bundle and one formula for each standalone binary."""

import re
import sys
from pathlib import Path

REPO = "https://github.com/lukacf/meerkat"
SERVERS = ("rkat-rpc", "rkat-rest", "rkat-mcp")
SINGLES = {"rkat-cli": "rkat", **{name: name for name in SERVERS}}
PLATFORMS = {"macos": "apple-darwin", "linux": "unknown-linux-gnu"}
ARCHES = {"arm": "aarch64", "intel": "x86_64"}


def render(tag, manifest):
    if not re.fullmatch(r"v\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?", tag):
        raise ValueError(f"Invalid release tag {tag!r}")
    version = tag[1:]
    checksums = {}
    for line in manifest.splitlines():
        fields = line.split()
        if not fields:
            continue
        if len(fields) != 2 or not re.fullmatch("[0-9a-f]{64}", fields[0]):
            raise ValueError(f"Malformed checksum record {line!r}")
        sha, name = fields
        if name in checksums:
            raise ValueError(f"Duplicate checksum for {name}")
        checksums[name] = sha

    def archive(binary, target, indent):
        name = f"{binary}-{version}-{target}.tar.gz"
        if name not in checksums:
            raise ValueError(f"Missing checksum for {name}")
        return [
            f'{indent}url "{REPO}/releases/download/{tag}/{name}"',
            f'{indent}sha256 "{checksums[name]}"',
        ]

    def formula(name, binary, resources, conflicts):
        klass = "".join(word.capitalize() for word in name.split("-"))
        desc = "Meerkat CLI and servers" if resources else f"Meerkat {binary} executable"
        lines = [
            f"class {klass} < Formula",
            f'  desc "{desc}"',
            f'  homepage "{REPO}"',
            f'  version "{version}"',
            '  license "MIT"',
            "",
        ]
        for other in conflicts:
            shared = SINGLES[other] if resources else binary
            lines.append(f'  conflicts_with "lukacf/meerkat/{other}", because: "both install {shared}"')
        for os, platform in PLATFORMS.items():
            lines.extend(["", f"  on_{os} do"])
            for arch, cpu in ARCHES.items():
                target = f"{cpu}-{platform}"
                lines.append(f"    on_{arch} do")
                lines.extend(archive(binary, target, "      "))
                for resource in resources:
                    lines.append(f'      resource "{resource}" do')
                    lines.extend(archive(resource, target, "        "))
                    lines.append("      end")
                lines.append("    end")
            lines.append("  end")
        lines.extend(["", "  def install", f'    bin.install "{binary}"'])
        for resource in resources:
            lines.append(f'    resource("{resource}").stage {{ bin.install "{resource}" }}')
        lines.extend([
            "  end",
            "",
            "  test do",
            f'    assert_match "{binary} #{{version}}", shell_output("#{{bin}}/{binary} --version")',
            "  end",
            "end",
            "",
        ])
        return "\n".join(lines)

    outputs = {"rkat.rb": formula("rkat", "rkat", SERVERS, SINGLES)}
    for name, binary in SINGLES.items():
        outputs[f"{name}.rb"] = formula(name, binary, (), ("rkat",))
    return outputs


if __name__ == "__main__":
    tag, checksums, tap = sys.argv[1:]
    # Validate the entire platform matrix before replacing any tap file.
    for filename, text in render(tag, Path(checksums).read_text()).items():
        (Path(tap) / filename).write_text(text)
