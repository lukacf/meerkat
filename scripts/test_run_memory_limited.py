#!/usr/bin/env python3
"""Contract of scripts/run-memory-limited, run without any privilege.

The script tops up swap, starts the memory readings, moves itself into a
control group with a hard limit and runs a command there. Each of those needs
the machine's own files and sudo, so every row runs a copy of the script in
which the four lines that name those files (the control group root,
/proc/meminfo, /proc/swaps and the swap file) name scratch files, beside a
copy of the sampler in which the three lines for the machine's files (the
kernel's counters in /proc/vmstat, /proc/meminfo and /proc/pressure/memory)
do, with stand-ins on PATH: a sudo that refuses or that acts as the calling
user on those scratch files, a df that reports the free space the row names,
a ps that lists no process, so the sampler reads none of the host's, and a
pkill that notes what it was asked for and then is pkill. Where the script's
next step depends on what the kernel did, the sudo stand-in does the same to
the scratch files: a file switched on as swap joins the machine's total, less
the page mkswap keeps, and a removed control group takes its own files with
it. Nothing else in the copies differs from the scripts, and a row holds them
to that.
"""

from pathlib import Path
import os
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import textwrap
import time
import unittest


REPO = Path(__file__).resolve().parents[1]
WRAPPER = REPO / "scripts/run-memory-limited"
SAMPLER = REPO / "scripts/sample-build-memory"
WINDOWS_ACTION = REPO / ".github/actions/build-windows-cross/action.yml"

LABEL = "Probe"
GIB_KIB = 1024 * 1024
# A 16 GB hosted runner: 15.6 GiB of memory, a 3 GiB swap file of the image.
RUNNER_MEMORY_KIB = 16374084
IMAGE_SWAP_KIB = 3145724

SUDO = r"""#!/usr/bin/env bash
# Stand-in for sudo: refuses, or acts as the calling user on scratch files
# and does to them what the kernel does to the machine's.
here="$(cd "$(dirname "$0")" && pwd)"
machine="${here}/../machine"
mode="$(cat "${here}/sudo-mode")"
if [[ "${1:-}" == "-n" ]]; then
  shift
fi
printf '%s\n' "$*" >> "${here}/sudo-calls"
if [[ "${mode}" == refuse ]]; then
  exit 1
fi
if [[ "${mode}" == act-when-alone ]]; then
  # Acts once the script that called it has no other child: by then bash has
  # seen every other process the script started end.
  while (($(pgrep -c -P "${PPID}") > 1)); do
    sleep 0.05
  done
fi
case "$1" in
  true) exit 0 ;;
  fallocate)
    # fallocate -l <N>M FILE
    if [[ "${mode}" == fallocate-fails ]]; then exit 1; fi
    : > "$4"
    printf '%s\n' "${3%M}" > "${here}/swap-file-mib"
    exit 0
    ;;
  mkswap) if [[ "${mode}" == mkswap-fails ]]; then exit 1; fi; exit 0 ;;
  swapon)
    if [[ "${mode}" == swapon-fails ]]; then exit 1; fi
    # The file joins the machine's swap, less the one page (4 KiB) that
    # mkswap keeps for its header, and is listed.
    added=$(($(cat "${here}/swap-file-mib") * 1024 - 4))
    awk -v added="${added}" '
      $1 == "SwapTotal:" || $1 == "SwapFree:" { printf "%s %d kB\n", $1, $2 + added; next }
      { print }
    ' "${machine}/meminfo" > "${machine}/meminfo.next" && mv "${machine}/meminfo.next" "${machine}/meminfo"
    printf '%s file %d 0 -3\n' "$2" "${added}" >> "${machine}/swaps"
    exit 0
    ;;
  rmdir)
    # A control group's own files go with it.
    for name in cgroup.procs memory.max memory.events memory.stat memory.swap.current memory.pressure; do
      if [[ -f "$2/${name}" ]]; then unlink "$2/${name}"; fi
    done
    exec rmdir "$2"
    ;;
  chmod | mkdir | tee) exec "$@" ;;
esac
echo "sudo stand-in: unexpected command: $*" >&2
exit 97
"""

DF = r"""#!/usr/bin/env bash
# Stand-in for df: the free space the row names, in both forms asked for.
avail="$(cat "$(dirname "$0")/df-avail-kib")"
case "$*" in
  *--output=avail*) printf 'Avail\n%s\n' "${avail}" ;;
  *) printf 'Filesystem Avail\nscratch %sK\n' "${avail}" ;;
esac
"""

NOTHING = "#!/usr/bin/env bash\nexit 0\n"

PKILL = r"""#!/usr/bin/env bash
# Stand-in for pkill: notes what it was asked for, then is pkill.
printf '%s\n' "$*" >> "$(dirname "$0")/pkill-calls"
exec "@PKILL@" "$@"
"""

SLOW_PKILL = r"""#!/usr/bin/env bash
# Stand-in for pkill: notes what it was asked for and is pkill, and then
# takes two seconds to return, in which a sampler that was left running
# would go on to its sleep.
printf '%s\n' "$*" >> "$(dirname "$0")/pkill-calls"
"@PKILL@" "$@"
status=$?
sleep 2
exit "${status}"
"""

SAMPLER_RUN = r"""#!/usr/bin/env bash
# Stand-in for the sampler in a row about a sampler that is not at work when
# the build ends: `run` does what the row names, and every other mode is the
# sampler's own.
if [[ "${1:-}" == run ]]; then
  @RUN@
fi
exec bash "$(dirname "$0")/sample-build-memory.copy" "$@"
"""

# A machine on which no task waits for memory.
NO_PRESSURE = ("some avg10=0.00 avg60=0.00 avg300=0.00 total=0\n"
               "full avg10=0.00 avg60=0.00 avg300=0.00 total=0\n")

# A build, for `sh -c`, that ends when the sampler has taken its first
# reading and is in the sleep before the next: a sleep whose parent is a
# child of the script, as this shell is. The sleep of this loop is not
# running when the loop looks.
UNTIL_THE_SAMPLER_SLEEPS = 'until pgrep -x sleep -P "$(pgrep -d, -P "$PPID")" >/dev/null; do sleep 0.05; done'

SLOW_UNITS = r"""#!/usr/bin/env bash
# Stand-in for awk: one of the sampler's unit conversions (`-v kib=`) takes a
# tenth of a second, so that a reading spends its time where its lines are
# put together, inside command substitutions that have another after them.
if [[ "${1:-}" == "-v" && "${2:-}" == kib=* ]]; then
  sleep 0.1
fi
exec "@AWK@" "$@"
"""


def group_outlives(group, seconds):
    """Whether a process of the process group is still there after `seconds`."""
    deadline = time.monotonic() + seconds
    while True:
        try:
            os.killpg(group, 0)
        except ProcessLookupError:
            return False
        except PermissionError:
            return True
        if time.monotonic() >= deadline:
            return True
        time.sleep(0.05)


def end_group(group):
    """Ends what is left of a process group that is known to be there."""
    try:
        os.killpg(group, signal.SIGKILL)
    except (ProcessLookupError, PermissionError):
        pass


class Machine:
    """A scratch machine: its memory and swap, what its tasks waited for
    memory, its control group root, the free space on its disk, and what its
    sudo does. With `sampler_run`, the sampler's `run` is that line of shell
    and its other modes are the sampler's own. With `slow_units` a reading
    takes most of a second, with `slow_pkill` pkill takes two to return."""

    def __init__(self, root, *, memory_kib=RUNNER_MEMORY_KIB, swap_kib=IMAGE_SWAP_KIB, sudo="act",
                 disk_free_kib=100 * GIB_KIB, own_swap_file_in_use=False, sampler=True, slow_units=False,
                 sampler_run=None, slow_pkill=False):
        self.root = Path(root)
        self.files = self.root / "machine"
        self.bin = self.root / "bin"
        self.scripts = self.root / "scripts"
        self.temp = self.root / "runner-temp"
        self.summary = self.root / "summary.md"
        for directory in (self.files / "cgroup", self.bin, self.scripts, self.temp):
            directory.mkdir(parents=True)
        self.swap_file = self.files / "swapfile"
        self.group = self.files / "cgroup" / LABEL.lower()
        self.meminfo = self.files / "meminfo"
        self.meminfo.write_text(
            f"MemTotal:       {memory_kib} kB\nMemAvailable:   {memory_kib - GIB_KIB} kB\n"
            f"SwapTotal:      {swap_kib} kB\nSwapFree:       {swap_kib} kB\n")
        self.pressure = self.files / "pressure"
        self.pressure.write_text(NO_PRESSURE)
        swaps = "Filename\t\t\t\tType\t\tSize\t\tUsed\t\tPriority\n"
        if own_swap_file_in_use:
            swaps += f"{self.swap_file} file 8388604 0 -3\n"
        (self.files / "swaps").write_text(swaps)
        (self.files / "cgroup" / "cgroup.controllers").write_text("cpuset cpu io memory pids\n")
        (self.files / "cgroup" / "cgroup.subtree_control").write_text("cpu memory pids\n")
        # The kernel's count of the processes it killed for want of memory.
        self.vmstat = self.files / "vmstat"
        self.vmstat.write_text("nr_free_pages 1\noom_kill 0\n")
        pkill = shutil.which("pkill")
        if pkill is None:
            raise AssertionError("pkill is not installed; the script ends the sampler's sleep with it")
        for name, text in (("sudo", SUDO), ("df", DF), ("ps", NOTHING), ("free", NOTHING),
                           ("pkill", (SLOW_PKILL if slow_pkill else PKILL).replace("@PKILL@", pkill))):
            (self.bin / name).write_text(text)
            (self.bin / name).chmod(0o755)
        if slow_units:
            (self.bin / "awk").write_text(SLOW_UNITS.replace("@AWK@", shutil.which("awk")))
            (self.bin / "awk").chmod(0o755)
        (self.bin / "sudo-mode").write_text(sudo)
        (self.bin / "sudo-calls").write_text("")
        (self.bin / "pkill-calls").write_text("")
        (self.bin / "swap-file-mib").write_text("0\n")
        (self.bin / "df-avail-kib").write_text(str(disk_free_kib))
        # The copy: the machine's four paths, and nothing else, differ.
        text = WRAPPER.read_text()
        for real, scratch in (("/sys/fs/cgroup", self.files / "cgroup"), ("/proc/meminfo", self.meminfo),
                              ("/proc/swaps", self.files / "swaps"), ("/memory-limited-swapfile", self.swap_file)):
            if real not in text:
                raise AssertionError(f"scripts/run-memory-limited no longer names {real}")
            text = text.replace(real, str(scratch))
        (self.scripts / "run-memory-limited").write_text(text)
        if sampler:
            # The sampler's copy differs in three paths: the kernel's
            # counters, the machine's memory, and what waited for it.
            text = SAMPLER.read_text()
            for real, scratch in (("/proc/vmstat", self.vmstat), ("/proc/meminfo", self.meminfo),
                                  ("/proc/pressure/memory", self.pressure)):
                if real not in text:
                    raise AssertionError(f"scripts/sample-build-memory no longer names {real}")
                text = text.replace(real, str(scratch))
            copy = self.scripts / "sample-build-memory"
            if sampler_run is not None:
                copy.write_text(SAMPLER_RUN.replace("@RUN@", sampler_run))
                copy = self.scripts / "sample-build-memory.copy"
            copy.write_text(text)

    def environment(self, summary=True):
        environment = {key: value for key, value in os.environ.items() if key != "GITHUB_STEP_SUMMARY"}
        environment.update(PATH=f"{self.bin}{os.pathsep}{os.environ['PATH']}", RUNNER_TEMP=str(self.temp))
        if summary:
            environment["GITHUB_STEP_SUMMARY"] = str(self.summary)
        return environment

    def run(self, *command, summary=True, label=LABEL, timeout=30):
        """Runs the script in a process group of its own, so that the row
        fails, with what the script printed, when the script has not ended
        in time or when a process of it is still there 5 s after it ended."""
        process = subprocess.Popen(["bash", str(self.scripts / "run-memory-limited"), label, *command],
                                   env=self.environment(summary), stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                   text=True, start_new_session=True)
        try:
            stdout, stderr = process.communicate(timeout=timeout)
        except subprocess.TimeoutExpired:
            end_group(process.pid)
            stdout, stderr = process.communicate()
            raise AssertionError(f"the script had not ended after {timeout} s; it printed:\n{stdout}{stderr}") from None
        if group_outlives(process.pid, seconds=5):
            end_group(process.pid)
            raise AssertionError(f"a process of the script was still there 5 s after it ended; it printed:\n"
                                 f"{stdout}{stderr}")
        return subprocess.CompletedProcess(process.args, process.returncode, stdout, stderr)

    def start(self, *command, output, summary=True, label=LABEL):
        """Starts the script in a process group of its own, both of its
        output streams in the open file `output`, and returns the process:
        for a row that ends the script while its build runs. The build keeps
        the script's streams, so they cannot be pipes the row waits on."""
        return subprocess.Popen(["bash", str(self.scripts / "run-memory-limited"), label, *command],
                                env=self.environment(summary), stdout=output, stderr=subprocess.STDOUT,
                                start_new_session=True)

    def sudo_calls(self):
        return (self.bin / "sudo-calls").read_text().splitlines()

    def pkill_calls(self):
        return (self.bin / "pkill-calls").read_text().splitlines()

    def samples(self, label=LABEL):
        """The file in which the script keeps a label's readings."""
        return self.temp / f"{label.lower()}-memory.tsv"

    def swap_kib(self):
        """The machine's swap in total, as its meminfo states it now."""
        for line in (self.files / "meminfo").read_text().splitlines():
            if line.startswith("SwapTotal:"):
                return int(line.split()[1])
        raise AssertionError("the scratch meminfo has no SwapTotal line")

    def limit(self):
        """The hard limit written for the build's group; None without a group."""
        path = self.group / "memory.max"
        return int(path.read_text()) if path.exists() else None


def warnings(result):
    return [line for line in result.stdout.splitlines() if line.startswith(f"::warning title={LABEL} memory::")]


def readings(result):
    return [line for line in result.stdout.splitlines() if line.startswith("memory ") and "available" in line]


# The first sample of an earlier call: the kernel's count of kills stood at 4
# then and the sampler, which began at 4, had counted none.
EARLIER_SAMPLE = "\t".join(["1765180800", "08:00:00Z", str(RUNNER_MEMORY_KIB), "15325508", "0", "0", "0", "0", "0",
                            "104857600", "none read", "", "", "", "", "4"]) + "\n"


class RunMemoryLimitedTests(unittest.TestCase):
    def machine(self, **options):
        directory = tempfile.TemporaryDirectory(prefix="run-memory-limited-")
        self.addCleanup(directory.cleanup)
        return Machine(directory.name, **options)

    def test_the_copies_differ_from_the_scripts_in_the_lines_that_name_the_machines_files(self):
        """Every row runs copies. They stand for the scripts as long as the
        only lines that differ are the ones in which the scripts name the
        files of the machine that a row replaces: four in the script, three
        in the sampler. A file of the machine's named anywhere else would be
        the real one in a row, and what a row says of it would be said of
        the host the row runs on."""
        machine = self.machine()
        sampler_names = ["vmstat=/proc/vmstat", "meminfo=/proc/meminfo", "pressure=/proc/pressure/memory"]
        for script, copy, names in (
                (WRAPPER, machine.scripts / "run-memory-limited",
                 ["cgroup_root=/sys/fs/cgroup", "meminfo=/proc/meminfo", "swaps=/proc/swaps",
                  "swap_file=/memory-limited-swapfile"]),
                (SAMPLER, machine.scripts / "sample-build-memory", sampler_names)):
            with self.subTest(script=script.name):
                ours, theirs = script.read_text().splitlines(), copy.read_text().splitlines()
                self.assertEqual(len(ours), len(theirs))
                self.assertEqual([line for line, other in zip(ours, theirs) if line != other], names)
        # The script itself reads nothing else under /proc or /sys, and the
        # sampler only what belongs to a process that ps lists: none in a row.
        self.assertEqual([line for line in WRAPPER.read_text().splitlines() if "/proc/" in line or "/sys/" in line],
                         ["cgroup_root=/sys/fs/cgroup", "meminfo=/proc/meminfo", "swaps=/proc/swaps"])
        others = [line.strip() for line in SAMPLER.read_text().splitlines()
                  if ("/proc/" in line or "/sys/" in line) and not line.lstrip().startswith("#")
                  and line not in sampler_names]
        self.assertTrue(others and all("/proc/${pid}/" in line for line in others), others)

    def test_the_commands_status_is_the_scripts_status(self):
        for command, status in ((("true",), 0), (("sh", "-c", "exit 7"), 7), (("sh", "-c", "exit 101"), 101),
                                (("sh", "-c", "kill -KILL $$"), 137), (("sh", "-c", "kill -TERM $$"), 143),
                                (("/nonexistent/command", "--flag"), 127)):
            for sudo in ("refuse", "act"):
                with self.subTest(command=command, sudo=sudo):
                    result = self.machine(sudo=sudo).run(*command)
                    self.assertEqual(result.returncode, status, result.stdout + result.stderr)

    def test_a_label_alone_is_a_usage_error(self):
        result = self.machine().run()
        self.assertEqual(result.returncode, 2)
        self.assertIn("usage: run-memory-limited LABEL COMMAND", result.stderr)

    def test_a_machine_that_allows_nothing_warns_and_runs_the_command_all_the_same(self):
        machine = self.machine(sudo="refuse")
        result = machine.run("sh", "-c", "echo the build ran; exit 3")
        self.assertEqual(result.returncode, 3)
        self.assertIn("the build ran", result.stdout)
        said = warnings(result)
        self.assertTrue(any("no swap added" in line for line in said), said)
        self.assertTrue(any("runs without a memory limit" in line for line in said), said)
        self.assertIsNone(machine.limit())
        # The summary is written for a build that failed too, and says what
        # the build ran without, after a blank line: the readings' summary
        # ends in a list, and Markdown joins a line that follows a list item
        # directly to that item.
        summary = machine.summary.read_text()
        self.assertIn(f"### {LABEL}: memory during the build step", summary)
        self.assertIn("\n\nThe build ran without a memory limit: the swap could not be topped up (sudo is not "
                      "available without a password).\n", summary)

    def test_without_a_summary_file_the_summary_goes_to_the_log(self):
        result = self.machine(sudo="refuse").run("sh", "-c", "exit 4", summary=False)
        self.assertEqual(result.returncode, 4)
        self.assertIn(f"### {LABEL}: memory during the build step", result.stdout)
        self.assertIn("\n\nThe build ran without a memory limit: the swap could not be topped up (", result.stdout)

    def test_a_missing_sampler_changes_nothing(self):
        for command, status in ((("true",), 0), (("sh", "-c", "exit 5"), 5)):
            with self.subTest(status=status):
                self.assertEqual(self.machine(sampler=False).run(*command).returncode, status)

    def test_a_samples_file_that_cannot_be_written_changes_nothing_and_says_nothing(self):
        """The readings are kept in a file for the summary. Where it cannot
        be written the build runs as it would and every reading is in the
        log all the same, and no line of the log is about the file: the
        sampler would repeat it every minute of a build."""
        machine = self.machine(sudo="refuse")
        machine.temp.rmdir()
        result = machine.run("sh", "-c", f"{UNTIL_THE_SAMPLER_SLEEPS}; exit 3")
        self.assertEqual(result.returncode, 3, result.stdout + result.stderr)
        self.assertEqual(len(readings(result)), 2, result.stdout)
        self.assertEqual(result.stderr, "")
        self.assertIn("No sample was taken.", machine.summary.read_text())

    def test_the_swap_is_topped_up_to_sixteen_gib_and_the_build_is_limited(self):
        # What is missing of 16 GiB, rounded up to a MiB, and one MiB more
        # for the page mkswap keeps, in a file of the script's own.
        for case, swap_kib, size in (("an image with a 3 GiB swap file", IMAGE_SWAP_KIB, "13314M"),
                                     ("an image without swap", 0, "16385M")):
            with self.subTest(case=case):
                machine = self.machine(swap_kib=swap_kib)
                result = machine.run("true")
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                calls = machine.sudo_calls()
                self.assertIn(f"fallocate -l {size} {machine.swap_file}", calls)
                for step in (f"chmod 600 {machine.swap_file}", f"mkswap {machine.swap_file}",
                             f"swapon {machine.swap_file}"):
                    self.assertIn(step, calls)
                self.assertGreaterEqual(machine.swap_kib(), 16 * GIB_KIB)
                # The machine's memory less 2 GiB, and this script inside the
                # group.
                self.assertEqual(machine.limit(), (RUNNER_MEMORY_KIB - 2 * GIB_KIB) * 1024)
                self.assertRegex((machine.group / "cgroup.procs").read_text(), r"^[0-9]+\n$")
                self.assertFalse([line for line in warnings(result)
                                  if "no swap added" in line or "without a memory limit" in line], warnings(result))
                self.assertNotIn("without a memory limit", machine.summary.read_text())

    def test_a_second_call_on_the_machine_is_limited_like_the_first(self):
        """mkswap keeps one page of its file, so a file of exactly the
        missing size leaves the total a page under 16 GiB. A second call
        would then find its own file in use and the total short, and say no
        swap was added, of a machine whose swap is as high as it gets."""
        for case, swap_kib in (("an image with a 3 GiB swap file", IMAGE_SWAP_KIB), ("an image without swap", 0)):
            with self.subTest(case=case):
                machine = self.machine(swap_kib=swap_kib)
                self.assertEqual(machine.run("true").returncode, 0)
                first_calls = len(machine.sudo_calls())
                result = machine.run("sh", "-c", "exit 6")
                self.assertEqual(result.returncode, 6)
                again = machine.sudo_calls()[first_calls:]
                self.assertFalse([call for call in again if call.startswith(("fallocate", "mkswap", "swapon"))], again)
                self.assertEqual(machine.limit(), (RUNNER_MEMORY_KIB - 2 * GIB_KIB) * 1024)
                self.assertFalse([line for line in warnings(result)
                                  if "no swap added" in line or "without a memory limit" in line], warnings(result))

    def test_a_machine_that_needs_no_swap_is_limited_without_one(self):
        for case, options in (("32 GiB of memory", {"memory_kib": 34000000, "swap_kib": 0}),
                              ("16 GiB of swap already", {"swap_kib": 16 * GIB_KIB})):
            with self.subTest(case=case):
                machine = self.machine(**options)
                result = machine.run("true")
                self.assertEqual(result.returncode, 0)
                self.assertFalse([call for call in machine.sudo_calls() if call.startswith(("fallocate", "swapon"))])
                memory = options.get("memory_kib", RUNNER_MEMORY_KIB)
                self.assertEqual(machine.limit(), (memory - 2 * GIB_KIB) * 1024)

    def test_no_limit_is_set_when_the_swap_could_not_be_topped_up(self):
        """The limit takes 2 GiB of the machine's memory from the build and
        the swap gives it more than that back. Without the swap the limit
        alone would end a build that the machine carried before. The summary
        names what the build ran without, and why."""
        not_set_up = "the 13314 MiB swap file {swap_file} could not be set up"
        for case, options, cause in (
                ("the file cannot be allocated", {"sudo": "fallocate-fails"}, not_set_up),
                ("the file cannot be made a swap area", {"sudo": "mkswap-fails"}, not_set_up),
                ("the swap cannot be switched on", {"sudo": "swapon-fails"}, not_set_up),
                ("the file would leave too little disk", {"disk_free_kib": 50 * GIB_KIB},
                 "a 13314 MiB swap file would leave under 40 GiB free on /"),
                ("the script's own file is in use and the total is short",
                 {"own_swap_file_in_use": True, "swap_kib": IMAGE_SWAP_KIB + 8 * GIB_KIB},
                 "{swap_file} is in use already and the total is under 16 GiB")):
            with self.subTest(case=case):
                machine = self.machine(**options)
                result = machine.run("sh", "-c", "echo the build ran; exit 3")
                self.assertEqual(result.returncode, 3)
                self.assertIn("the build ran", result.stdout)
                self.assertIsNone(machine.limit(), "the build was limited without its swap")
                self.assertFalse(machine.group.exists())
                said = warnings(result)
                self.assertTrue(any("no swap added" in line for line in said), said)
                self.assertTrue(any("swap" in line and "runs without a memory limit" in line for line in said), said)
                self.assertIn("\n\nThe build ran without a memory limit: the swap could not be topped up "
                              f"({cause.format(swap_file=machine.swap_file)}).\n", machine.summary.read_text())

    def test_a_build_that_could_not_be_moved_into_a_group_is_named_in_the_summary(self):
        """A machine that needs no swap and does not let the script make a
        control group runs the build without the limit as well."""
        for case, options in (("no sudo", {"sudo": "refuse"}), ("no memory controller", {})):
            with self.subTest(case=case):
                machine = self.machine(memory_kib=34000000, swap_kib=0, **options)
                if case == "no memory controller":
                    (machine.files / "cgroup" / "cgroup.subtree_control").write_text("cpu pids\n")
                result = machine.run("sh", "-c", "exit 3")
                self.assertEqual(result.returncode, 3)
                self.assertIsNone(machine.limit())
                said = warnings(result)
                self.assertFalse([line for line in said if "no swap added" in line], said)
                self.assertTrue(any("control group" in line and "runs without a memory limit" in line
                                    for line in said), said)
                self.assertIn("\n\nThe build ran without a memory limit: it could not be moved into a control group "
                              "of its own.\n", machine.summary.read_text())

    def test_a_kill_after_the_last_minutes_reading_is_in_the_summary(self):
        """The readings come once a minute. A process the kernel kills after
        the last of them ends the build within seconds, so the summary needs a
        reading taken when the build has ended."""
        machine = self.machine()
        group = machine.group
        # What the kernel leaves behind when it kills a process of the group:
        # written when the sampler has taken its first reading.
        script = (f"{UNTIL_THE_SAMPLER_SLEEPS}; printf 'anon 1073741824\\n' > {group}/memory.stat; "
                  f"echo 0 > {group}/memory.swap.current; "
                  f"printf 'some avg10=0.00 avg60=0.00 avg300=0.00 total=0\\nfull avg10=0.00 avg60=0.00 avg300=0.00 "
                  f"total=0\\n' > {group}/memory.pressure; "
                  f"printf 'low 0\\nhigh 0\\nmax 7\\noom 1\\noom_kill 1\\n' > {group}/memory.events; "
                  f"printf 'nr_free_pages 1\\noom_kill 1\\n' > {machine.vmstat}; exit 137")
        result = machine.run("sh", "-c", script)
        self.assertEqual(result.returncode, 137)
        taken = readings(result)
        self.assertEqual(len(taken), 2, result.stdout)
        self.assertIn(" 0 OOM kills,", taken[0])
        self.assertIn(" 1 OOM kills,", taken[1])
        self.assertIn("1 of its processes killed", taken[1])
        summary = machine.summary.read_text()
        self.assertIn("2 samples from ", summary)
        self.assertIn("- OOM kills: 1\n", summary)
        self.assertIn("1 of its processes killed", summary)
        self.assertIn("oom_kill 1", result.stdout)

    def test_a_build_that_ends_before_the_sampler_begins_has_none_of_an_earlier_calls_readings(self):
        """One file per label and temp directory holds a call's readings.
        The sampler empties it when it begins, and a build can end before
        the sampler has got that far. The last reading was then added to
        what an earlier call with the label had left there, and counted the
        kernel's kills from that call's first sample."""
        machine = self.machine(sudo="refuse", sampler_run="exec sleep 600")
        # Two samples of an earlier call, taken when the kernel's count of
        # kills stood at 4. It stands at 7 now.
        machine.samples().write_text(EARLIER_SAMPLE * 2)
        machine.vmstat.write_text("nr_free_pages 1\noom_kill 7\n")
        result = machine.run("true")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        taken = readings(result)
        self.assertEqual(len(taken), 1, result.stdout)
        summary = machine.summary.read_text()
        with self.subTest("the summary holds this call's one reading"):
            self.assertIn("1 samples from ", summary)
            self.assertNotIn("08:00:00Z", summary)
            self.assertEqual(len(machine.samples().read_text().splitlines()), 1)
        with self.subTest("the kills are counted from this call"):
            self.assertIn(" 0 OOM kills,", taken[0])
            self.assertIn("- OOM kills: 0\n", summary)

    def test_the_last_reading_counts_kills_from_where_the_sampler_began(self):
        """The last reading is taken by a process of its own, when the
        sampler has been stopped. It finds the count the sampler began with
        in the first sample, and reports no pressure level, since it cannot
        know which the sampler has reported."""
        machine = self.machine(sudo="refuse")
        samples = machine.temp / "direct.tsv"
        # A first sample, taken when the kernel's count stood at 4 and the
        # sampler, which began at 4, had counted none. The count is 7 now.
        samples.write_text(EARLIER_SAMPLE)
        machine.vmstat.write_text("nr_free_pages 1\noom_kill 7\n")
        result = subprocess.run(["bash", str(machine.scripts / "sample-build-memory"), "once", LABEL, str(samples)],
                                env=machine.environment(), capture_output=True, text=True, timeout=60, check=False)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn(" 3 OOM kills,", result.stdout)
        self.assertNotIn("::warning", result.stdout)
        rows = [row.split("\t") for row in samples.read_text().splitlines()]
        self.assertEqual(len(rows), 2)
        self.assertEqual((rows[1][8], rows[1][15]), ("3", "7"))
        # Without a first sample it counts from now.
        empty = machine.temp / "empty.tsv"
        result = subprocess.run(["bash", str(machine.scripts / "sample-build-memory"), "once", LABEL, str(empty)],
                                env=machine.environment(), capture_output=True, text=True, timeout=60, check=False)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn(" 0 OOM kills,", result.stdout)
        self.assertEqual(len(empty.read_text().splitlines()), 1)

    def test_the_last_reading_reports_no_pressure_level_on_a_machine_at_its_limit(self):
        """A pressure level is reported once, by the sampler. The last
        reading is taken by a process of its own, which cannot know what the
        sampler has reported, so it reports none: on a machine at its limit
        it would raise every one of them a second time."""
        machine = self.machine(sudo="refuse")
        # 15.5 of 16 GiB of swap in use, 0.2 GiB of memory available, and
        # every task waiting for memory for 62.5 percent of the last minute.
        machine.meminfo.write_text(f"MemTotal:       {RUNNER_MEMORY_KIB} kB\nMemAvailable:   {GIB_KIB // 5} kB\n"
                                   f"SwapTotal:      {16 * GIB_KIB} kB\nSwapFree:       {GIB_KIB // 2} kB\n")
        machine.pressure.write_text("some avg10=80.00 avg60=75.00 avg300=40.00 total=1\n"
                                    "full avg10=70.00 avg60=62.50 avg300=30.00 total=1\n")
        at_the_limit = " 15.5 of 16.0 GiB of swap in use, stalled 62.5% of the last minute (75% for some task),"
        samples = machine.temp / "direct.tsv"
        # The sampler reports the highest level of each of the three kinds
        # on its first reading: these files are what a reading is made from.
        said = machine.temp / "sampler.out"
        with open(said, "w", encoding="utf-8") as out:
            process = subprocess.Popen(["bash", str(machine.scripts / "sample-build-memory"), "run", LABEL,
                                        str(samples), "60"], env=machine.environment(), stdout=out,
                                       stderr=subprocess.STDOUT, start_new_session=True)
            try:
                deadline = time.monotonic() + 30
                while len(said.read_text().splitlines()) < 4 and time.monotonic() < deadline:
                    time.sleep(0.05)
            finally:
                end_group(process.pid)
                process.wait()
        lines = said.read_text().splitlines()
        self.assertIn(at_the_limit, lines[0] if lines else "")
        prefix = f"::warning title={LABEL} memory::"
        self.assertEqual([line[len(prefix):].split(": memory ")[0] for line in lines if line.startswith(prefix)],
                         ["90 percent of the swap in use", "stalled on memory for 50 percent of a minute",
                          "under 1 GiB of available memory and free swap left"], said.read_text())
        # The last reading, of the same machine, reports none of them.
        result = subprocess.run(["bash", str(machine.scripts / "sample-build-memory"), "once", LABEL, str(samples)],
                                env=machine.environment(), capture_output=True, text=True, timeout=60, check=False)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn(at_the_limit, result.stdout)
        self.assertNotIn("::warning", result.stdout)
        self.assertEqual(len(result.stdout.splitlines()), 1, result.stdout)

    def test_the_sampler_handles_no_signal_and_ends_at_once_when_terminated(self):
        """The script that stops the sampler waits for it, so the sampler
        must end whenever it is told to. bash can lose a trap handler (the
        row on a script that ends with the build, whatever the sampler is
        doing, says how), so the sampler has none."""
        self.assertNotRegex(SAMPLER.read_text(), r"(?m)^\s*trap\b")
        machine = self.machine(sudo="refuse")
        # Called by itself, the sampler begins with an empty file as well.
        samples = machine.temp / "direct.tsv"
        samples.write_text(EARLIER_SAMPLE)
        process = subprocess.Popen(["bash", str(machine.scripts / "sample-build-memory"), "run", LABEL,
                                    str(samples), "60"], env=machine.environment(),
                                   stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, start_new_session=True)
        try:
            self.assertIn("available", process.stdout.readline())
            process.send_signal(signal.SIGTERM)
            self.assertEqual(process.wait(timeout=5), -signal.SIGTERM)
        finally:
            # The sleep it was in, or the sampler itself if it did not end.
            end_group(process.pid)
            process.communicate()
        self.assertNotIn("08:00:00Z", samples.read_text())

    def test_a_sampler_that_has_ended_is_sent_nothing(self):
        """The script stops the sampler as its job, %1, the first job it
        starts, and not by its number. bash sends a job's signal only to a
        process it has not seen end, and the number of a process it has seen
        end may be another process's by now. The sleep the sampler may be in
        can only be found by the sampler's number, so the script looks for
        it only while bash lists the sampler as running."""
        text = WRAPPER.read_text()
        with self.subTest("the lines that stop the sampler"):
            self.assertEqual([line.strip() for line in text.splitlines() if re.match(r"\s*(kill|pkill|wait) ", line)],
                             ["kill -STOP %1 2>/dev/null || true",
                              'pkill -KILL -P "${sampler}" -x sleep 2>/dev/null || true',
                              "kill -KILL %1 2>/dev/null || true", "wait %1 2>/dev/null || true"])
            # The sampler is the one job the script starts in the background
            # and its first, so %1 is the sampler while bash keeps that job;
            # the script uses %1 only while bash says it is.
            self.assertEqual([line.strip() for line in text.splitlines() if line.rstrip().endswith(" &")],
                             ['bash "${here}/sample-build-memory" run "${label}" "${samples}" 60 "${group}" &'])
            self.assertIn('  if [[ "$(jobs -p %1 2>/dev/null)" == "${sampler}" ]]; then\n    kill -STOP %1 ', text)
        with self.subTest("a sampler that ended while the build ran"):
            machine = self.machine(sudo="refuse", sampler_run="exit 0")
            # The build ends when the script has no child but the build:
            # bash has seen the sampler end by then.
            result = machine.run("sh", "-c", 'while [ "$(pgrep -c -P "$PPID")" -gt 1 ]; do sleep 0.05; done')
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertEqual(machine.pkill_calls(), [])
            self.assertIn(f"### {LABEL}: memory during the build step", result.stdout)
        with self.subTest("a sampler at work"):
            machine = self.machine(sudo="refuse")
            result = machine.run("sh", "-c", UNTIL_THE_SAMPLER_SLEEPS)
            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            calls = machine.pkill_calls()
            self.assertEqual(len(calls), 1, calls)
            self.assertRegex(calls[0], r"^-KILL -P [0-9]+ -x sleep$")
            self.assertEqual(len(readings(result)), 2, result.stdout)

    def test_the_sampler_is_stopped_before_its_sleep_is_looked_for(self):
        """Between the look for the sampler's sleep and the sampler's end, a
        sampler that was left running could finish its reading and begin a
        sleep that nothing would end. The script stops it first. Here a
        reading takes most of a second, the build ends inside the first one,
        and pkill takes two seconds to return: a sampler that was not
        stopped is in its sleep by then, and that sleep is left behind."""
        machine = self.machine(sudo="refuse", slow_units=True, slow_pkill=True)
        result = machine.run("true", timeout=20)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(len(machine.pkill_calls()), 1, machine.pkill_calls())

    def end_the_script_while_the_build_runs(self, machine, number, before=""):
        """Starts the script with a build that runs `before` (shell), writes
        its own process number to a file and sleeps on, and sends the script
        alone the signal `number` once the file is written. Returns the
        script's status, the state of the build's process when the script
        had ended (the letter of /proc/PID/stat, or "gone"), whether
        anything of the script but the build was left 5 s later, and what
        the script printed. Nothing of the script is left when it returns."""
        marker = machine.root / "build-process"
        printed = machine.root / "script.out"
        with open(printed, "w", encoding="utf-8") as out:
            process = machine.start("sh", "-c", f'{before}echo "$$" > {marker}; exec sleep 60', output=out)
            try:
                deadline = time.monotonic() + 30
                while not (marker.exists() and marker.read_text().strip()):
                    if process.poll() is not None or time.monotonic() >= deadline:
                        raise AssertionError(f"the build did not begin; the script printed:\n{printed.read_text()}")
                    time.sleep(0.05)
                build = int(marker.read_text())
                process.send_signal(number)
                try:
                    status = process.wait(timeout=30)
                except subprocess.TimeoutExpired:
                    raise AssertionError(f"the script had not ended 30 s after the signal; it printed:\n"
                                         f"{printed.read_text()}") from None
                try:
                    state = Path(f"/proc/{build}/stat").read_text().rsplit(")", 1)[1].split()[0]
                except (FileNotFoundError, ProcessLookupError):
                    state = "gone"
                try:
                    os.kill(build, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                left = group_outlives(process.pid, seconds=5)
            finally:
                end_group(process.pid)
                process.wait()
        return status, state, left, printed.read_text()

    def test_a_script_ended_while_its_build_runs_stops_its_sampler_and_not_the_build(self):
        """The script can be ended while its build still runs: bash runs the
        EXIT trap as soon as SIGTERM or SIGHUP reaches it. The build is then
        a running job of the shell beside the sampler. The sampler is
        stopped and the sleep it is in ended all the same, and the build is
        sent nothing."""
        for name in ("SIGTERM", "SIGHUP"):
            with self.subTest(signal=name):
                number = getattr(signal, name)
                machine = self.machine(sudo="refuse")
                status, state, left, printed = self.end_the_script_while_the_build_runs(
                    machine, number, before=f"{UNTIL_THE_SAMPLER_SLEEPS}; ")
                self.assertIn(status, (-number, 128 + number), printed)
                self.assertIn(state, ("S", "R"), f"the build was stopped or ended; the script printed:\n{printed}")
                calls = machine.pkill_calls()
                self.assertEqual(len(calls), 1, calls)
                self.assertRegex(calls[0], r"^-KILL -P [0-9]+ -x sleep$")
                self.assertFalse(left, f"something of the script but the build was left; it printed:\n{printed}")

    def test_a_script_ended_while_its_build_runs_stops_no_build_in_a_dead_samplers_place(self):
        """bash takes the job of a sampler that a signal killed out of its
        list once it has reported it, and the build that starts after that
        is the shell's job 1. A script ended while that build runs has no
        sampler to stop, and stops nothing in its place. Here the sampler
        kills itself as it starts, and the script goes on to its build only
        when bash has seen it end."""
        machine = self.machine(sudo="act-when-alone", sampler_run="kill -KILL $$")
        status, state, left, printed = self.end_the_script_while_the_build_runs(machine, signal.SIGTERM)
        self.assertIn(status, (-signal.SIGTERM, 128 + signal.SIGTERM), printed)
        self.assertIn(state, ("S", "R"), f"the build was stopped or ended; the script printed:\n{printed}")
        self.assertEqual(machine.pkill_calls(), [])
        self.assertFalse(left, f"something of the script but the build was left; it printed:\n{printed}")

    def test_a_script_ended_while_its_build_runs_looks_for_no_sleep_of_an_ended_sampler(self):
        """A sampler that ended by itself stays the shell's job 1 until the
        script has waited for it, and its number may be another process's by
        then. A script ended while its build runs has a running job, the
        build. It looks for the sampler's sleep only while the sampler's own
        number is among the running jobs, so it looks for none here. The
        build begins when the script has no child but the build: bash has
        seen the sampler end by then."""
        machine = self.machine(sudo="refuse", sampler_run="exit 0")
        status, state, left, printed = self.end_the_script_while_the_build_runs(
            machine, signal.SIGTERM, before='while [ "$(pgrep -c -P "$PPID")" -gt 1 ]; do sleep 0.05; done; ')
        self.assertIn(status, (-signal.SIGTERM, 128 + signal.SIGTERM), printed)
        self.assertIn(state, ("S", "R"), f"the build was stopped or ended; the script printed:\n{printed}")
        self.assertEqual(machine.pkill_calls(), [])
        self.assertIn(f"### {LABEL}: memory during the build step", printed)
        self.assertFalse(left, f"something of the script but the build was left; it printed:\n{printed}")

    def test_the_script_ends_with_the_build_whatever_the_sampler_is_doing(self):
        """The sampler used to stop through a trap handler. bash 5.2.21 loses
        a handler when the signal arrives while one command substitution of
        a command runs and another follows in it: the handler runs inside the
        parse of the next one, where its own text does not parse. A reading
        is made of such commands. Mostly the sampler then ended with a
        syntax error in the command it was in. Now and then it ran on, and
        the script waited for it without end: 3 of 49 calls whose build
        ended at once never returned. Here a reading spends a tenth of a
        second in each such substitution, and builds of 0.1 to 0.8 s end one
        in each tenth, so some end inside one. None may hold the script,
        leave a process behind, or make the sampler print a syntax error."""
        machine = self.machine(sudo="refuse", slow_units=True)
        for tenths in range(1, 9):
            with self.subTest(tenths=tenths):
                result = machine.run("sleep", f"0.{tenths}", timeout=10)
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
                self.assertNotIn("unexpected EOF", result.stderr)
                self.assertNotIn("Killed", result.stderr)
                self.assertIn(f"### {LABEL}: memory during the build step", result.stdout)

    def test_the_windows_build_runs_through_the_script(self):
        """The cross-build of the four Windows binaries is the build that
        took its runner's memory; its step must keep calling the script."""
        action = WINDOWS_ACTION.read_text()
        self.assertIn("        MEMORY_LIMITED: ${{ github.action_path }}/../../../scripts/run-memory-limited\n", action)
        self.assertIn('        bash "${MEMORY_LIMITED}" "Windows cross-build" \\\n'
                      '          python3 "${WINDOWS_JOBS}" "${jobs}" "${late_jobs}" \\\n'
                      "          cargo xwin build --locked --release --target x86_64-pc-windows-msvc \\\n", action)
        self.assertEqual(action.count("cargo xwin build"), 1)
        # The Rust target alone does not narrow cargo-xwin's SDK download.
        step = action.split("    - name: Cross-compile surface binaries\n", 1)[1].split("    - name:", 1)[0]
        self.assertIn("        XWIN_ARCH: x86_64\n", step.split("      run: |", 1)[0])
        self.assertIn("            -p rkat -p meerkat-rpc -p meerkat-rest -p meerkat-mcp-server\n", step)



class WindowsJobsTests(unittest.TestCase):
    def test_grant_more_jobs_only_after_all_three_windows_rlibs(self):
        # Stand in for Cargo and observe the actual inherited jobserver pipe.
        # The child owns one implicit slot, so a 2 -> 4 build gets 1 + 2 tokens.
        probe = """
import json, os, select, sys
assert sys.argv[1:] == ["--message-format=json-render-diagnostics"]
assert os.environ["CARGO_BUILD_JOBS"] == "2"
reader, writer = map(int, os.environ["CARGO_MAKEFLAGS"].split("auth=")[1].split(","))
assert os.read(reader, 10) == b"+"
def emit(name, root="x86_64-pc-windows-msvc", ext=".rlib"):
    print(json.dumps({"reason": "compiler-artifact", "target": {"name": name, "kind": ["lib"]},
                      "filenames": [f"target/{root}/release/deps/lib{name}-hash{ext}"]}), flush=True)
emit("meerkat_runtime")
emit("meerkat_machine_schema")
emit("meerkat_runtime")
emit("meerkat_mob", root="host")
emit("meerkat_mob", ext=".rmeta")
assert not select.select([reader], [], [], 0.1)[0]
emit("meerkat_mob")
assert select.select([reader], [], [], 4)[0]
assert os.read(reader, 10) == b"++"
emit("meerkat_mob")
assert not select.select([reader], [], [], 0.1)[0]
sys.exit(37)
"""
        result = subprocess.run([sys.executable, REPO / "scripts/windows-cross-jobs.py", "2", "4",
                                 sys.executable, "-c", probe], capture_output=True, text=True, timeout=15)
        self.assertEqual(result.returncode, 37, result.stdout + result.stderr)
        self.assertEqual(result.stdout.count("large libraries complete"), 1)

    def test_missing_artifacts_keep_the_initial_limit_and_small_runners_keep_explicit_jobs(self):
        for maximum in ("2", "4"):
            with self.subTest(maximum=maximum):
                result = subprocess.run([sys.executable, REPO / "scripts/windows-cross-jobs.py", "2", maximum,
                                         sys.executable, "-c", "import sys; print('args', *sys.argv[1:])"],
                                        capture_output=True, text=True, timeout=15)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(result.stdout.strip(), "args --jobs 2" if maximum == "2"
                                 else "args --message-format=json-render-diagnostics")

    @unittest.skipUnless(shutil.which("zip"), "requires the release zip tool")
    def test_windows_packaging_waits_for_all_checks_and_propagates_one_failure(self):
        script = textwrap.dedent(WINDOWS_ACTION.read_text().split("    - name: Package Windows archives\n")[1]
                                 .split("      run: |\n")[1])
        target = "x86_64-pc-windows-msvc"
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            binaries = root / "target" / target / "release"
            binaries.mkdir(parents=True)
            for name in ("rkat", "rkat-rpc", "rkat-rest", "rkat-mcp"):
                (binaries / (name + ".exe")).write_bytes(b"version 0.9.34")
            check = root / "check.py"
            check.write_text(
                'import pathlib, sys, time\n'
                'name = pathlib.Path(sys.argv[1]).name\n'
                'if name.startswith("rkat-rpc-"): sys.exit(9)\n'
                'time.sleep(0.1)\n'
                'pathlib.Path(name + ".checked").touch()\n'
            )
            output = root / "result"
            env = dict(os.environ, TARGET=target, VERSION="v0.9.34", GITHUB_OUTPUT=str(output),
                       SHAPE_CHECK=str(check), MARKER_GUARD=str(REPO / "scripts/check-release-binary-markers"))
            result = subprocess.run(["bash", "-c", script], cwd=root, env=env, capture_output=True,
                                    text=True, timeout=15)
            self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
            self.assertEqual(len(list(root.glob("*.checked"))), 3, result.stdout + result.stderr)
            self.assertFalse(output.exists())


if __name__ == "__main__":
    unittest.main()
