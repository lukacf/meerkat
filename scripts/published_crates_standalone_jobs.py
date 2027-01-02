#!/usr/bin/env python3
"""The census workflow's jobs: which release crates each job tests.

The census (`published_crates_standalone.py census`) tests its crates one
after another and writes its report once, after the last. A runner lost
under one crate's check takes the finished crates' verdicts with it. The
workflow therefore gives the crate `--isolate` names a job of its own and
starts the other jobs from the census's stride. The eight-way workflow
keeps a few crates with peers that build the same dependencies.

  published_crates_standalone_jobs.py run --job K --partitions N
      --isolate NAME --out DIR
      The Kth job, in release-list order, without NAME. With eight jobs
      and meerkat-mob isolated, the placements in BUILD_WITH below move
      whole crates. Other configurations use `census --shard K/N`'s stride.

  published_crates_standalone_jobs.py run --job isolated --partitions N
      --isolate NAME --out DIR
      NAME alone. NAME must be a release crate: a name the list no longer
      has fails this job, so the stale name is seen; the partitions are
      then whole and still test every crate once.

  published_crates_standalone_jobs.py run --job isolated --partitions N
      --isolate NAME --out DIR --phase PHASE
      One step of NAME's census (`census --phase PHASE`): the workflow
      runs the isolated job's census as one step per phase, in the census's
      order and with one DIR, and uploads DIR's parts and logs after each,
      so a runner lost under a later phase leaves the earlier phases'
      results. The first phase, `package`, is the packaging and unpacking;
      `test-build` compiles the declared features before `test`. The other
      phases run the same commands in the same order as the unphased job
      and write the same census.json. Each phase prints one line of
      the runner's free memory, free disk and load, each beside its total,
      when the phase starts, every minute while it runs and when it ends,
      and appends each line to DIR/logs/resources.log as it is printed. The
      phase's command prints its output into the step's log as it arrives
      (the census's `--phase` does that). Only the isolated job has phases.

  published_crates_standalone_jobs.py plan --partitions N --isolate NAME
      Print every job's crates, one job per line, and then the phases of
      the isolated job. It runs nothing.

`run` hands the job's crates to `make published-crates-standalone-census`
as `--crate` arguments and passes no `--shard`. Selection happens here,
once, over the whole list. A job without a crate (NAME was the only crate of
its partition, or the list is shorter than N) does not start the census,
because a census without `--crate` tests every release crate: it says that
it has nothing to test and exits 0, as a census of an empty partition does.

Exit: `run` is non-zero when the census fails (make's status); with
`--phase` it is non-zero when the packaging or the phase's command fails,
and for the last
phase when the crate's row has any problem, so the step of a failed command
fails and with it the job. 2 = usage error (an unknown job or phase, a phase
for a partition job, a NAME that is not a crate name, a release list with a
repeated or malformed name).
"""

from __future__ import annotations

import argparse
import contextlib
import datetime
import importlib.util
import os
import pathlib
import re
import shutil
import subprocess
import sys
import threading

ROOT = pathlib.Path(__file__).resolve().parent.parent
ISOLATED = "isolated"
CRATE_NAME = re.compile(r"[a-z][a-z0-9-]*")
# How often a phase prints the runner's resources while its command runs.
RESOURCE_INTERVAL_SECONDS = 60.0


class UsageError(Exception):
    pass


def census_module():
    """The census script, loaded as a module: its `release_crates` is the one
    reader of the release list."""
    path = pathlib.Path(__file__).resolve().parent / "published_crates_standalone.py"
    spec = importlib.util.spec_from_file_location("published_crates_standalone", path)
    if spec is None or spec.loader is None:
        raise UsageError(f"cannot load {path}")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def checked_list(crates: list[str], isolate: str) -> list[str]:
    """The release list, refused unless every name is a crate name and none
    repeats; `isolate` must be a crate name too (it need not be listed)."""
    if not CRATE_NAME.fullmatch(isolate):
        raise UsageError(f"--isolate must name a crate, got {isolate!r}")
    malformed = [name for name in crates if not CRATE_NAME.fullmatch(name)]
    if malformed:
        raise UsageError(f"not crate names in the release list: {malformed}")
    repeated = sorted({name for name in crates if crates.count(name) > 1})
    if repeated:
        raise UsageError(f"repeated in the release list: {', '.join(repeated)}")
    return crates


# Group whole crates so Cargo can reuse matching build units within each
# target directory. In particular, codegen's tests and the two Mob extensions
# build meerkat-mob. Never combine their feature selections into one command.
# The peer's position in the release list determines the job, even if a new
# crate moves it. A missing peer leaves the crate on its original stride.
BUILD_WITH = {
    "meerkat-machine-codegen": "meerkat-mob-adaptive",
    "meerkat-mob-pack": "meerkat-mob-adaptive",
    "meerkat-machine-kernels": "meerkat-machine-schema",
    "meerkat-llm-core": "meerkat-live",
    "meerkat-anthropic": "meerkat-gemini",
}


def job_crates(crates: list[str], job: str, partitions: int, isolate: str) -> list[str]:
    """The crates the job tests, in list order."""
    crates = checked_list(crates, isolate)
    if partitions < 1:
        raise UsageError(f"--partitions must be at least 1, got {partitions}")
    if job == ISOLATED:
        if isolate not in crates:
            raise UsageError(f"{isolate} is not a release crate: the isolated job has nothing to test")
        return [isolate]
    if not re.fullmatch(r"[1-9][0-9]*", job) or int(job) > partitions:
        raise UsageError(f"--job must be {ISOLATED} or K with 1 <= K <= {partitions}, got {job!r}")
    ordinary = {name: str(i % partitions + 1) for i, name in enumerate(crates)}
    peers = BUILD_WITH if partitions == 8 and isolate == "meerkat-mob" and isolate in ordinary else {}

    def owner(name: str) -> str:
        peer = peers.get(name)
        return ordinary[peer] if peer in ordinary else ordinary[name]

    return [name for name in crates if name != isolate and owner(name) == job]


def jobs(partitions: int) -> list[str]:
    return [str(k) for k in range(1, partitions + 1)] + [ISOLATED]


def census_arguments(names: list[str], phase: str | None = None) -> list[str]:
    """The census's selection of exactly `names`, and of the one command
    `phase` names when there is one. Never empty: a census without `--crate`
    tests every release crate."""
    if not names:
        raise UsageError("a census needs at least one crate to select")
    words = [word for name in names for word in ("--crate", name)]
    return words if phase is None else [*words, "--phase", phase]


def census_command(names: list[str], out: pathlib.Path, phase: str | None = None) -> list[str]:
    return [
        "make",
        "published-crates-standalone-census",
        f"STANDALONE_CENSUS_OUT={out}",
        f"STANDALONE_CENSUS_ARGS={' '.join(census_arguments(names, phase))}",
    ]


def start_census(command: list[str]) -> int:
    return subprocess.run(command, cwd=ROOT).returncode


def resource_reading(out: pathlib.Path) -> str:
    """The runner's resources now, as `name=value` words, each value beside
    its total: the memory and swap the kernel reports available and their
    sizes, the free space and the size of the file system that holds `out`
    (the census's builds are written there), and the load averages with the
    processor count. A value this cannot read is `unknown`."""
    try:
        meminfo = pathlib.Path("/proc/meminfo").read_text()
    except OSError:
        meminfo = ""
    words = []
    for word, name in (("mem_available_mib", "MemAvailable"), ("mem_total_mib", "MemTotal"),
                       ("swap_free_mib", "SwapFree"), ("swap_total_mib", "SwapTotal")):
        match = re.search(rf"^{name}:\s+(\d+) kB$", meminfo, re.M)
        words.append(f"{word}={int(match.group(1)) // 1024 if match else 'unknown'}")
    try:
        existing = next(path for path in (out, *out.parents) if path.exists())
        disk = shutil.disk_usage(existing)
        words += [f"disk_free_mib={disk.free // (1024 * 1024)}", f"disk_total_mib={disk.total // (1024 * 1024)}"]
    except (OSError, StopIteration):
        words += ["disk_free_mib=unknown", "disk_total_mib=unknown"]
    try:
        words.append("load=" + ",".join(f"{value:.2f}" for value in os.getloadavg()))
    except OSError:
        words.append("load=unknown")
    words.append(f"cpus={os.cpu_count() or 'unknown'}")
    return " ".join(words)


@contextlib.contextmanager
def resource_readings(phase: str, out: pathlib.Path, interval: float):
    """Print one resource line when the phase starts, one every `interval`
    seconds while it runs and one when it ends, and append each to
    out/logs/resources.log as it is printed: the job log shows the lines as
    they happen, and the file holds every line printed so far, so the upload
    after a phase that failed or was stopped has them too. The census makes
    that directory in its packaging phase: a line printed before it exists is
    written with the next one. (scripts/ci-resource-readings.sh, Meta CI's
    sampler, prints into a step's log only; a lost runner's log is not
    always kept, the earlier phases' uploads are.) Readings only: no cause
    is claimed from them, and a line that cannot be written is not an error
    of the phase."""
    lines: list[str] = []
    kept = 0

    def emit(at: str) -> None:
        nonlocal kept
        now = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
        lines.append(f"resources phase={phase} at={at} utc={now} {resource_reading(out)}")
        print(lines[-1], flush=True)
        try:
            if (out / "logs").is_dir():
                with (out / "logs" / "resources.log").open("a") as log:
                    log.write("".join(f"{line}\n" for line in lines[kept:]))
                kept = len(lines)
        except OSError:
            pass

    stop = threading.Event()

    def every_interval() -> None:
        while not stop.wait(interval):
            emit("running")

    emit("start")
    sampler = threading.Thread(target=every_interval, daemon=True)
    sampler.start()
    try:
        yield
    finally:
        stop.set()
        sampler.join()
        emit("end")


def run(crates: list[str], job: str, partitions: int, isolate: str, out: pathlib.Path,
        phase: str | None = None, phases: tuple[str, ...] = ()) -> int:
    names = job_crates(crates, job, partitions, isolate)
    if phase is not None:
        if job != ISOLATED:
            raise UsageError(f"--phase belongs to the {ISOLATED} job: job {job} runs its census whole")
        if phase not in phases:
            raise UsageError(f"--phase must be one of {', '.join(phases)}, got {phase!r}")
    if not names:
        print(
            f"job {job} of {partitions}: no crate in this partition to test; "
            "the census is not started, since without --crate it tests every release crate",
            flush=True,
        )
        return 0
    if phase is None:
        print(f"job {job} of {partitions}: {' '.join(names)}", flush=True)
        return start_census(census_command(names, out))
    print(f"job {job} of {partitions}: {' '.join(names)}, phase {phase}", flush=True)
    with resource_readings(phase, out, RESOURCE_INTERVAL_SECONDS):
        return start_census(census_command(names, out, phase))


def plan(crates: list[str], partitions: int, isolate: str, phases: tuple[str, ...] = ()) -> int:
    for job in jobs(partitions):
        try:
            names = " ".join(job_crates(crates, job, partitions, isolate)) or "(no crate)"
        except UsageError as err:
            names = f"(fails: {err})"
        print(f"{job}: {names}")
    print(f"{ISOLATED} phases, one step each, in this order: {' '.join(phases)}")
    return 0


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    sub = parser.add_subparsers(dest="command", required=True)
    for name in ("run", "plan"):
        command = sub.add_parser(name)
        command.add_argument("--partitions", required=True, type=int)
        command.add_argument("--isolate", required=True)
        if name == "run":
            command.add_argument("--job", required=True)
            command.add_argument("--out", required=True, type=pathlib.Path)
            command.add_argument("--phase")
    args = parser.parse_args(argv)
    try:
        census = census_module()
        crates = census.release_crates(ROOT)
        if args.command == "plan":
            return plan(crates, args.partitions, args.isolate, census.ISOLATED_STEPS)
        if args.phase is None:
            return run(crates, args.job, args.partitions, args.isolate, args.out)
        return run(crates, args.job, args.partitions, args.isolate, args.out, args.phase, census.ISOLATED_STEPS)
    except UsageError as err:
        print(f"published_crates_standalone_jobs: {err}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
