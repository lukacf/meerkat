#!/usr/bin/env python3
"""The contract of scripts/sample-build-memory-macos, run on any machine with
stand-ins for vm_stat, sysctl, ps and df on the PATH (the script calls
nothing else that reads the machine)."""
import os
import pathlib
import signal
import stat
import subprocess
import sys
import tempfile
import time
import unittest

HERE = pathlib.Path(__file__).resolve().parent
SCRIPT = HERE / "sample-build-memory-macos"
LABEL = "Gateway build"

VM_STAT = """Mach Virtual Memory Statistics: (page size of 16384 bytes)
Pages free:                               {free}.
Pages active:                            150000.
Pages inactive:                           {inactive}.
Pages speculative:                         1000.
Pages throttled:                              0.
Pages wired down:                         90000.
Pages purgeable:                           2000.
"Translation faults":                  91234567.
Pages copy-on-write:                    1234567.
Pages zero filled:                     45678901.
Pages reactivated:                       234567.
Pages purged:                             34567.
File-backed pages:                        80000.
Anonymous pages:                         120000.
Pages stored in compressor:              300000.
Pages occupied by compressor:             {compressor}.
Decompressions:                          456789.
Compressions:                            987654.
Pageins:                                 345678.
Pageouts:                                  1234.
Swapins:                                   {swapins}.
Swapouts:                                  {swapouts}.
"""

STUBS = {
    "vm_stat": '#!/bin/sh\ncat "$STUB_DIR/vm_stat.txt"\n',
    "sysctl": (
        "#!/bin/sh\n"
        'case "$2" in\n'
        "  hw.memsize) echo 7516192768 ;;\n"
        '  vm.swapusage) cat "$STUB_DIR/swapusage.txt" ;;\n'
        '  kern.memorystatus_vm_pressure_level) cat "$STUB_DIR/level.txt" ;;\n'
        "  *) exit 1 ;;\n"
        "esac\n"
    ),
    # Only the forms the ps of macOS takes: a keyword's `=` ends its -o
    # argument there, so `-o rss=,pid=,comm=` would be one column headed
    # ",pid=,comm=".
    "ps": (
        "#!/bin/sh\n"
        'case "$*" in\n'
        '  "-ax -o rss= -o pid= -o comm=") cat "$STUB_DIR/ps.txt" ;;\n'
        '  "-o args= -p 4242") echo "/Users/runner/.rustup/toolchains/x/bin/rustc --edition=2021 '
        '--crate-name meerkat_meta --crate-type lib meta/crates/meerkat-meta/src/lib.rs" ;;\n'
        "  *) exit 1 ;;\n"
        "esac\n"
    ),
    "df": (
        "#!/bin/sh\n"
        'echo "Filesystem   1024-blocks      Used Available Capacity iused      ifree %iused  Mounted on"\n'
        'echo "/dev/disk3s5   239362496 157286400  52428800    76% 1234567  524288000    0%   /System/Volumes/Data"\n'
    ),
}

PS = """ 3145728  4242 /Users/runner/.rustup/toolchains/x/bin/rustc
  524288   777 /usr/bin/cargo
   20480   123 /Applications/Some App.app/Contents/MacOS/Some App
   10240    55 /bin/bash
"""


class Machine:
    """A directory of stand-ins, first on the PATH of what a row runs."""

    def __init__(self, directory):
        self.root = pathlib.Path(directory)
        self.bin = self.root / "bin"
        self.bin.mkdir()
        for name, body in STUBS.items():
            path = self.bin / name
            path.write_text(body)
            path.chmod(path.stat().st_mode | stat.S_IXUSR)
        self.samples = self.root / "samples.tsv"
        self.set(free=10000, inactive=50000, compressor=20000, swapins=10, swapouts=500,
                 swap="total = 3072.00M  used = 1203.25M  free = 1868.75M  (encrypted)", level="1")
        (self.root / "ps.txt").write_text(PS)

    def set(self, swap=None, level=None, **pages):
        if pages:
            self.pages = {**getattr(self, "pages", {}), **pages}
            (self.root / "vm_stat.txt").write_text(VM_STAT.format(**self.pages))
        if swap is not None:
            (self.root / "swapusage.txt").write_text(swap + "\n")
        if level is not None:
            (self.root / "level.txt").write_text(level + "\n")

    def env(self, path=None):
        return {"PATH": f"{self.bin}:{path if path is not None else os.environ['PATH']}", "STUB_DIR": str(self.root),
                "HOME": str(self.root)}

    def run(self, *arguments, path=None):
        return subprocess.run(["bash", str(SCRIPT), *arguments], env=self.env(path), cwd=self.root,
                              capture_output=True, text=True, timeout=30)

    def rows(self):
        return [line.split("\t") for line in self.samples.read_text().splitlines()]

    def first_reading(self, sampler):
        """The first line a running sampler prints, once its row is in the
        samples file too: the line is printed first."""
        line = sampler.stdout.readline()
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline and not (self.samples.exists() and self.samples.read_text().endswith("\n")):
            time.sleep(0.02)
        return line


class SampleBuildMemoryMacosTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.machine = Machine(self.directory.name)

    def test_a_reading_states_what_the_machine_says(self):
        result = self.machine.run("once", LABEL, str(self.machine.samples))
        self.assertEqual((result.returncode, result.stderr), (0, ""))
        line = result.stdout.strip()
        # (10000 + 50000 + 1000 + 2000) pages of 16384 bytes are 0.96 GiB of
        # the machine's 7.0; the compressor's 20000 pages are 0.3 GiB.
        self.assertRegex(line, r"^memory \d\d:\d\d:\d\dZ: 1\.0 of 7\.0 GiB available, "
                               r"the compressor occupies 0\.3 GiB, 1\.2 of 3\.0 GiB of swap in use, "
                               r"0 pages swapped out, pressure level 1, 50\.0 GiB of disk free; largest: ")
        # The three with the most resident memory, a rustc with its crate, a
        # command with a space in its path by its file name.
        self.assertTrue(line.endswith("largest: rustc meerkat_meta 3.0 GiB | cargo 0.5 GiB | Some App 0.0 GiB"), line)
        (row,) = self.machine.rows()
        self.assertEqual(len(row), 12)
        self.assertEqual(row[2:10], ["7516192768", str(63000 * 16384), str(20000 * 16384), "3072", "1203", "0", "1",
                                     "52428800"])
        self.assertEqual(row[11], "500")

    def test_a_reading_names_no_directory_and_no_argument_of_a_process(self):
        """`ps` gives the path of every process, and the sampler asks for the
        whole command line of a rustc. A reading keeps the file name of each
        process and, of a rustc's command line, the crate's name alone."""
        (self.machine.root / "ps.txt").write_text(
            " 3145728  4242 /Users/runner/.rustup/toolchains/x/bin/rustc\n"
            "  524288   777 /Users/runner/runners/2.330.0/.credentials-holder/bin/Runner.Worker\n"
            "   20480   123 /private/var/secret place/helper\n"
        )
        result = self.machine.run("once", LABEL, str(self.machine.samples))
        self.assertEqual((result.returncode, result.stderr), (0, ""))
        line = result.stdout.strip()
        self.assertTrue(line.endswith("largest: rustc meerkat_meta 3.0 GiB | Runner.Worker 0.5 GiB | helper 0.0 GiB"),
                        line)
        written = result.stdout + self.machine.samples.read_text()
        for text in ("/", "rustup", "credentials", "secret", "--", "edition", "lib.rs"):
            with self.subTest(text=text):
                self.assertNotIn(text, written)

    def test_the_last_reading_counts_swapped_out_pages_from_where_the_sampler_began(self):
        sampler = subprocess.Popen(["bash", str(SCRIPT), "run", LABEL, str(self.machine.samples), "600"],
                                   env=self.machine.env(), cwd=self.machine.root, stdout=subprocess.PIPE, text=True)
        try:
            first = self.machine.first_reading(sampler)
        finally:
            sampler.kill()
            sampler.wait(timeout=10)
            sampler.stdout.close()
        self.assertIn("0 pages swapped out", first)
        self.machine.set(swapouts=1700, free=1000, inactive=2000, compressor=150000, level="4",
                         swap="total = 4.00G  used = 3.50G  free = 512.00M  (encrypted)")
        result = self.machine.run("once", LABEL, str(self.machine.samples))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("1200 pages swapped out, pressure level 4,", result.stdout)
        self.assertIn("3.5 of 4.0 GiB of swap in use", result.stdout)
        rows = self.machine.rows()
        self.assertEqual([row[7] for row in rows], ["0", "1200"])
        self.assertEqual([row[11] for row in rows], ["500", "1700"])

    def test_a_run_starts_from_an_empty_samples_file(self):
        """The file may hold an earlier call's samples, and the last reading
        would then count swapped-out pages from that call's first sample."""
        self.machine.samples.write_text("0\t00:00:00Z\t0\t0\t0\t0\t0\t7\t1\t0\tearlier\t7\n" * 3)
        sampler = subprocess.Popen(["bash", str(SCRIPT), "run", LABEL, str(self.machine.samples), "600"],
                                   env=self.machine.env(), cwd=self.machine.root, stdout=subprocess.PIPE, text=True)
        try:
            sampler.stdout.readline()
            deadline = time.monotonic() + 10
            while time.monotonic() < deadline and "earlier" in self.machine.samples.read_text():
                time.sleep(0.02)
            while time.monotonic() < deadline and not self.machine.samples.read_text().endswith("\n"):
                time.sleep(0.02)
        finally:
            sampler.kill()
            sampler.wait(timeout=10)
            sampler.stdout.close()
        rows = self.machine.rows()
        self.assertEqual([(len(row), row[7], row[10][:5]) for row in rows], [(12, "0", "rustc")])

    def test_the_summary_names_the_extremes(self):
        self.machine.run("once", LABEL, str(self.machine.samples))
        first = self.machine.rows()[0]
        self.machine.set(swapouts=1700, free=1000, inactive=2000, compressor=150000, level="4",
                         swap="total = 4.00G  used = 3.50G  free = 512.00M  (encrypted)")
        self.machine.run("once", LABEL, str(self.machine.samples))
        second = self.machine.rows()[1]
        result = self.machine.run("summary", LABEL, str(self.machine.samples))
        self.assertEqual((result.returncode, result.stderr), (0, ""))
        lines = result.stdout.splitlines()
        self.assertEqual(lines[0], f"### {LABEL}: memory during the build step")
        self.assertEqual(lines[2], f"2 samples from {first[1]} to {second[1]} on a machine of 7.0 GiB of memory.")
        self.assertIn(f"- Least memory available: 0.1 GiB at {second[1]}. Largest then: rustc meerkat_meta 3.0 GiB",
                      result.stdout)
        self.assertIn(f"- Most occupied by the compressor: 2.3 GiB at {second[1]}.", result.stdout)
        self.assertIn(f"- Most swap in use: 3.5 of 4.0 GiB at {second[1]}.", result.stdout)
        self.assertIn("- Pages swapped out: 1200", result.stdout)
        self.assertIn(f"- Highest memory pressure level: 4 at {second[1]} (1 normal, 2 warning, 4 critical)",
                      result.stdout)
        self.assertIn("- Least disk space free: 50.0 GiB", result.stdout)

    def test_a_summary_without_samples_says_so(self):
        result = self.machine.run("summary", LABEL, str(self.machine.samples))
        self.assertEqual(result.returncode, 0)
        self.assertEqual(result.stdout, f"### {LABEL}: memory during the build step\n\nNo sample was taken.\n")

    def test_a_machine_without_its_tools_is_read_as_zeros_and_fails_nothing(self):
        """What a Linux runner would give this script: no vm_stat, a sysctl
        that knows none of the names, a ps and a df that refuse."""
        for name in ("vm_stat", "sysctl", "ps", "df"):
            (self.machine.bin / name).write_text("#!/bin/sh\nexit 1\n")
        result = self.machine.run("once", LABEL, str(self.machine.samples))
        self.assertEqual((result.returncode, result.stderr), (0, ""))
        self.assertRegex(result.stdout.strip(),
                         r"^memory \d\d:\d\d:\d\dZ: 0\.0 of 0\.0 GiB available, the compressor occupies 0\.0 GiB, "
                         r"0\.0 of 0\.0 GiB of swap in use, 0 pages swapped out, pressure level \?, "
                         r"0\.0 GiB of disk free; largest: none read$")

    def test_a_samples_file_that_cannot_be_written_changes_nothing_and_says_nothing(self):
        result = self.machine.run("once", LABEL, str(self.machine.root / "missing" / "samples.tsv"))
        self.assertEqual((result.returncode, result.stderr), (0, ""))
        self.assertIn("pages swapped out", result.stdout)

    def test_the_sampler_handles_no_signal_and_ends_at_once_when_terminated(self):
        sampler = subprocess.Popen(["bash", str(SCRIPT), "run", LABEL, str(self.machine.samples), "600"],
                                   env=self.machine.env(), cwd=self.machine.root, stdout=subprocess.PIPE, text=True)
        try:
            self.assertIn("pages swapped out", self.machine.first_reading(sampler))
            started = time.monotonic()
            sampler.send_signal(signal.SIGTERM)
            self.assertEqual(sampler.wait(timeout=10), -signal.SIGTERM)
            self.assertLess(time.monotonic() - started, 5)
        finally:
            if sampler.poll() is None:
                sampler.kill()
                sampler.wait(timeout=10)
            sampler.stdout.close()
        self.assertEqual(len(self.machine.rows()), 1)

    def test_a_mode_without_its_arguments_is_a_usage_error(self):
        for arguments in ((), ("run",), ("once", LABEL), ("summary",), ("stop", LABEL, "x")):
            with self.subTest(arguments=arguments):
                result = self.machine.run(*arguments)
                self.assertEqual(result.returncode, 2)
                self.assertIn("usage: sample-build-memory-macos run LABEL SAMPLES_FILE", result.stderr)


if __name__ == "__main__":
    unittest.main()
