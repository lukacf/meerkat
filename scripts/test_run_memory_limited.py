#!/usr/bin/env python3
"""Contract of scripts/run-memory-limited, run without any privilege.

The script tops up swap, starts the memory readings, moves itself into a
control group with a hard limit and runs a command there. Each of those needs
the machine's own files and sudo, so every row runs a copy of the script in
which the four lines that name those files (the control group root,
/proc/meminfo, /proc/swaps and the swap file) name scratch files, beside a
copy of the sampler in which the one line for the kernel's counters
(/proc/vmstat) does, with stand-ins on PATH: a sudo that refuses or that acts
as the calling user on those scratch files, a df that reports the free space
the row names, and a ps that lists no process, so the sampler reads none of
the host's. Where the script's next step depends on what the kernel did, the
sudo stand-in does the same to the scratch files: a file switched on as swap
joins the machine's total, less the page mkswap keeps, and a removed control
group takes its own files with it. Nothing else in the copies differs from
the scripts, and a row holds them to that.
"""

from pathlib import Path
import os
import shutil
import signal
import subprocess
import tempfile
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
    """A scratch machine: its memory and swap, its control group root, the
    free space on its disk, and what its sudo does."""

    def __init__(self, root, *, memory_kib=RUNNER_MEMORY_KIB, swap_kib=IMAGE_SWAP_KIB, sudo="act",
                 disk_free_kib=100 * GIB_KIB, own_swap_file_in_use=False, sampler=True, slow_units=False):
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
        (self.files / "meminfo").write_text(
            f"MemTotal:       {memory_kib} kB\nMemAvailable:   {memory_kib - GIB_KIB} kB\n"
            f"SwapTotal:      {swap_kib} kB\nSwapFree:       {swap_kib} kB\n")
        swaps = "Filename\t\t\t\tType\t\tSize\t\tUsed\t\tPriority\n"
        if own_swap_file_in_use:
            swaps += f"{self.swap_file} file 8388604 0 -3\n"
        (self.files / "swaps").write_text(swaps)
        (self.files / "cgroup" / "cgroup.controllers").write_text("cpuset cpu io memory pids\n")
        (self.files / "cgroup" / "cgroup.subtree_control").write_text("cpu memory pids\n")
        # The kernel's count of the processes it killed for want of memory.
        self.vmstat = self.files / "vmstat"
        self.vmstat.write_text("nr_free_pages 1\noom_kill 0\n")
        for name, text in (("sudo", SUDO), ("df", DF), ("ps", NOTHING), ("free", NOTHING)):
            (self.bin / name).write_text(text)
            (self.bin / name).chmod(0o755)
        if slow_units:
            (self.bin / "awk").write_text(SLOW_UNITS.replace("@AWK@", shutil.which("awk")))
            (self.bin / "awk").chmod(0o755)
        (self.bin / "sudo-mode").write_text(sudo)
        (self.bin / "sudo-calls").write_text("")
        (self.bin / "swap-file-mib").write_text("0\n")
        (self.bin / "df-avail-kib").write_text(str(disk_free_kib))
        # The copy: the machine's four paths, and nothing else, differ.
        text = WRAPPER.read_text()
        for real, scratch in (("/sys/fs/cgroup", self.files / "cgroup"), ("/proc/meminfo", self.files / "meminfo"),
                              ("/proc/swaps", self.files / "swaps"), ("/memory-limited-swapfile", self.swap_file)):
            if real not in text:
                raise AssertionError(f"scripts/run-memory-limited no longer names {real}")
            text = text.replace(real, str(scratch))
        (self.scripts / "run-memory-limited").write_text(text)
        if sampler:
            # The sampler's copy differs in one path: the kernel's counters.
            text = SAMPLER.read_text()
            if "/proc/vmstat" not in text:
                raise AssertionError("scripts/sample-build-memory no longer names /proc/vmstat")
            (self.scripts / "sample-build-memory").write_text(text.replace("/proc/vmstat", str(self.vmstat)))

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

    def sudo_calls(self):
        return (self.bin / "sudo-calls").read_text().splitlines()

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


class RunMemoryLimitedTests(unittest.TestCase):
    def machine(self, **options):
        directory = tempfile.TemporaryDirectory(prefix="run-memory-limited-")
        self.addCleanup(directory.cleanup)
        return Machine(directory.name, **options)

    def test_the_copies_differ_from_the_scripts_in_the_lines_that_name_the_machines_files(self):
        """Every row runs copies. They stand for the scripts as long as the
        only lines that differ are the ones in which the scripts name the
        files of the machine that a row replaces: four in the script, one in
        the sampler. A file of the machine's named anywhere else would be the
        real one in a row."""
        machine = self.machine()
        for script, copy, names in (
                (WRAPPER, machine.scripts / "run-memory-limited",
                 ["cgroup_root=/sys/fs/cgroup", "meminfo=/proc/meminfo", "swaps=/proc/swaps",
                  "swap_file=/memory-limited-swapfile"]),
                (SAMPLER, machine.scripts / "sample-build-memory", ["vmstat=/proc/vmstat"])):
            with self.subTest(script=script.name):
                ours, theirs = script.read_text().splitlines(), copy.read_text().splitlines()
                self.assertEqual(len(ours), len(theirs))
                self.assertEqual([line for line, other in zip(ours, theirs) if line != other], names)
        # The script itself reads nothing else under /proc or /sys.
        self.assertEqual([line for line in WRAPPER.read_text().splitlines() if "/proc/" in line or "/sys/" in line],
                         ["cgroup_root=/sys/fs/cgroup", "meminfo=/proc/meminfo", "swaps=/proc/swaps"])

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
        # The summary is written for a build that failed too.
        self.assertIn(f"### {LABEL}: memory during the build step", machine.summary.read_text())

    def test_without_a_summary_file_the_summary_goes_to_the_log(self):
        result = self.machine(sudo="refuse").run("sh", "-c", "exit 4", summary=False)
        self.assertEqual(result.returncode, 4)
        self.assertIn(f"### {LABEL}: memory during the build step", result.stdout)

    def test_a_missing_sampler_changes_nothing(self):
        for command, status in ((("true",), 0), (("sh", "-c", "exit 5"), 5)):
            with self.subTest(status=status):
                self.assertEqual(self.machine(sampler=False).run(*command).returncode, status)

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
        alone would end a build that the machine carried before."""
        for case, options in (("the file cannot be allocated", {"sudo": "fallocate-fails"}),
                              ("the file cannot be made a swap area", {"sudo": "mkswap-fails"}),
                              ("the swap cannot be switched on", {"sudo": "swapon-fails"}),
                              ("the file would leave too little disk", {"disk_free_kib": 50 * GIB_KIB}),
                              ("the script's own file is in use and the total is short",
                               {"own_swap_file_in_use": True, "swap_kib": IMAGE_SWAP_KIB + 8 * GIB_KIB})):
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

    def test_a_kill_after_the_last_minutes_reading_is_in_the_summary(self):
        """The readings come once a minute. A process the kernel kills after
        the last of them ends the build within seconds, so the summary needs a
        reading taken when the build has ended."""
        machine = self.machine()
        group = machine.group
        # What the kernel leaves behind when it kills a process of the group:
        # written a second into the build, after the first reading.
        script = (f"sleep 1; printf 'anon 1073741824\\n' > {group}/memory.stat; echo 0 > {group}/memory.swap.current; "
                  f"printf 'some avg10=0.00 avg60=0.00 avg300=0.00 total=0\\nfull avg10=0.00 avg60=0.00 avg300=0.00 "
                  f"total=0\\n' > {group}/memory.pressure; "
                  f"printf 'low 0\\nhigh 0\\nmax 7\\noom 1\\noom_kill 1\\n' > {group}/memory.events; "
                  f"printf 'nr_free_pages 1\\noom_kill 1\\n' > {machine.vmstat}; exit 137")
        result = machine.run("sh", "-c", script)
        self.assertEqual(result.returncode, 137)
        readings = [line for line in result.stdout.splitlines() if line.startswith("memory ") and "available" in line]
        self.assertEqual(len(readings), 2, result.stdout)
        self.assertIn(" 0 OOM kills,", readings[0])
        self.assertIn(" 1 OOM kills,", readings[1])
        self.assertIn("1 of its processes killed", readings[1])
        summary = machine.summary.read_text()
        self.assertIn("2 samples from ", summary)
        self.assertIn("- OOM kills: 1\n", summary)
        self.assertIn("1 of its processes killed", summary)
        self.assertIn("oom_kill 1", result.stdout)

    def test_the_last_reading_counts_kills_from_where_the_sampler_began(self):
        """The last reading is taken by a process of its own, when the
        sampler has been stopped. It finds the count the sampler began with
        in the first sample, and reports no pressure level, since it cannot
        know which the sampler has reported."""
        machine = self.machine(sudo="refuse")
        samples = machine.temp / "direct.tsv"
        # A first sample, taken when the kernel's count stood at 4 and the
        # sampler, which began at 4, had counted none. The count is 7 now.
        samples.write_text("\t".join(["1765180800", "08:00:00Z", str(RUNNER_MEMORY_KIB), "15325508", "0", "0", "0", "0",
                                      "0", "104857600", "none read", "", "", "", "", "4"]) + "\n")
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

    def test_the_sampler_handles_no_signal_and_ends_at_once_when_terminated(self):
        """The script that stops the sampler waits for it, so the sampler
        must end whenever it is told to. bash can lose a trap handler (see
        the next row), so the sampler has none."""
        self.assertNotRegex(SAMPLER.read_text(), r"(?m)^\s*trap\b")
        machine = self.machine(sudo="refuse")
        process = subprocess.Popen(["bash", str(machine.scripts / "sample-build-memory"), "run", LABEL,
                                    str(machine.temp / "direct.tsv"), "60"], env=machine.environment(),
                                   stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, start_new_session=True)
        try:
            self.assertIn("available", process.stdout.readline())
            process.send_signal(signal.SIGTERM)
            self.assertEqual(process.wait(timeout=5), -signal.SIGTERM)
        finally:
            # The sleep it was in, or the sampler itself if it did not end.
            end_group(process.pid)
            process.communicate()

    def test_the_script_ends_with_the_build_whatever_the_sampler_is_doing(self):
        """The sampler used to stop through a trap handler. bash 5.2.21 loses
        a handler when the signal arrives while one command substitution of
        a command runs and another follows in it: the handler runs inside the
        parse of the next one, where its own text does not parse. A reading
        is made of such commands. The sampler then ran on, and the script
        waited for it without end: in 3 of 49 calls whose build ended at
        once. Here a reading spends a tenth of a second in each such
        substitution, and builds of 0.1 to 0.8 s end one in each tenth, so
        some end inside one. None may hold the script, leave a process
        behind, or make the sampler print a syntax error."""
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
                      "          cargo xwin build --locked --release --target x86_64-pc-windows-msvc \\\n", action)
        self.assertEqual(action.count("cargo xwin build"), 1)


if __name__ == "__main__":
    unittest.main()
