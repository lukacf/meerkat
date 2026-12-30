"""Select the two outputs of the current remote Web link for hosted packaging."""

import hashlib
import json
import math
from pathlib import Path
import re
import sys
import tomllib


def require(condition, message):
    if not condition:
        raise ValueError(message)


def sha(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def records(text):
    # Bazel emits successive JSON objects, each potentially multi-line.
    decoder = json.JSONDecoder()
    pos = 0
    while pos < len(text):
        if text[pos].isspace():
            pos += 1
            continue
        item, pos = decoder.raw_decode(text, pos)
        if item["mnemonic"] == "ReleaseWebWasm":
            yield item


def select(base, workspace):
    action, = records((base / "web-wasm-execution.json").read_text())
    require(action["targetLabel"] == "//tools/buildbuddy:release_web_wasm"
            and action["exitCode"] == 0 and not action["status"], "Web link failed")
    hit = action["cacheHit"]
    require((hit is False and action["runner"] == "remote")
            or (hit is True and action["runner"] in ("remote", "remote cache hit")),
            "Web link requires remote execution or a remote cache hit")
    root = (base / "execroot/_main").resolve(strict=True)
    outputs = {}
    for entry in action["actualOutputs"]:
        name = entry["path"]
        require(re.fullmatch(r"bazel-out/[a-zA-Z0-9_.+-]+/bin/tools/buildbuddy/"
                             r"meerkat_web_runtime\.(wasm|metrics\.json)", name),
                "unexpected Web link output")
        path = root / name
        require(path.resolve(strict=True) == path and path.is_file()
                and path.stat().st_size == int(entry["digest"]["sizeBytes"])
                and sha(path) == entry["digest"]["hash"], "Web link output mismatch")
        outputs[path.suffix] = path
    require(len(action["actualOutputs"]) == 2 and set(outputs) == {".wasm", ".json"},
            "expected one module and one report")
    wasm, report = outputs[".wasm"], outputs[".json"]
    require(wasm.parent == report.parent, "mixed Web link configurations")
    metrics = json.loads(report.read_bytes())
    version = json.loads((workspace / "sdks/web/package.json").read_bytes())["version"]
    rust = tomllib.loads((workspace / "rust-toolchain.toml").read_text())["toolchain"]["channel"]
    require(metrics["version"] == version and metrics["rustc"].startswith(f"rustc {rust} ")
            and metrics["cargo_lock_sha256"] == sha(workspace / "Cargo.lock")
            and metrics["wasm_sha256"] == sha(wasm), "Web link inputs differ")
    seconds = metrics["elapsed_seconds"]
    peak, jobs = metrics["peak_rss_kib"], metrics["cargo_jobs"]
    require(type(peak) is int and peak > 0 and type(jobs) is int and jobs > 0
            and math.isfinite(seconds) and seconds > 0, "invalid Web compile measurements")
    # On cache hits the report describes the original compilation.
    print(f"Web link remote cache hit={hit}, producer Cargo jobs={jobs}, "
          f"producer elapsed={seconds}s, peak child RSS={peak} KiB, sha256={sha(wasm)}",
          file=sys.stderr)
    return wasm


if __name__ == "__main__":
    path = select(Path(sys.argv[1]), Path.cwd())
    require(not set("\r\n").intersection(str(path)), "unsafe output path")
    print(f"wasm={path}")
