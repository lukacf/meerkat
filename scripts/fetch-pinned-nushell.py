#!/usr/bin/env python3
"""Fetch the one Nushell release this repository pins, into a directory.

    python3 -I scripts/fetch-pinned-nushell.py DIR
    python3 -I scripts/fetch-pinned-nushell.py --print-platform

The pin is ci/nushell-pin.json: one version and, for each platform it names,
the release archive's address, its sha256 and the binary's place inside it.
This script downloads exactly that archive for the host's platform into DIR,
verifies the sha256 BEFORE it unpacks anything, unpacks the one binary and
nothing else, runs `nu --version` and compares it with the pinned version,
and prints the binary's absolute path as its only line on standard output
(everything else goes to standard error). An archive already in DIR whose
sha256 is the pinned one is used again without a download.

It installs nothing and changes no PATH: the caller decides what runs the
binary, for example for one command:

    PATH="$(dirname "$(python3 -I scripts/fetch-pinned-nushell.py DIR)"):$PATH" ...

Exit status: 0 the path was printed; 1 a refusal, said in one line on
standard error (no archive for this platform, a digest that is not the pinned
one, an archive without the pinned member or that cannot be read, a binary of
another version, a failed download, a directory that cannot be written);
2 a usage error.

What a refusal leaves in DIR. A call that gets as far as the archive first
removes this version's unpacked binary and any partial download, and builds
the binary again from the verified archive, so a refusal from there on leaves
no binary of the pinned version and no partial file. A refusal before that
(the pin cannot be read, the host's platform has no archive in it, a refused
name, member or address) writes and removes nothing: DIR is not created, and
whatever an earlier call left in it stays. An archive already in DIR whose
digest is not the pinned one is replaced only by a download that verified;
when that download fails it stays, unused. Other versions' files in DIR are
never touched.

Standard library only. `--pin FILE` reads another pin; only such a pin may
name a `file:` address (the contracts in scripts/ci-nightly-nushell-selftest.mjs
use one with a fixture archive); the tree's pin is held to https there.
"""
import hashlib
import json
import os
import platform
import shutil
import subprocess
import sys
import tarfile
import urllib.error
import urllib.parse
import urllib.request

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
DEFAULT_PIN = os.path.join(ROOT, "ci", "nushell-pin.json")
MAX_ARCHIVE_BYTES = 512 * 1024 * 1024
ATTEMPTS = 3
TIMEOUT_SECONDS = 60

PLATFORMS = {
    ("linux", "x86_64"): "x86_64-unknown-linux-gnu",
    ("linux", "aarch64"): "aarch64-unknown-linux-gnu",
    ("darwin", "arm64"): "aarch64-apple-darwin",
    ("darwin", "x86_64"): "x86_64-apple-darwin",
}


class Refusal(Exception):
    """A reason to stop that is said to the caller, with status 1."""


def say(text):
    print(text, file=sys.stderr)


def host_platform():
    key = (sys.platform, platform.machine())
    if key not in PLATFORMS:
        raise Refusal("no Nushell platform name is known for this host (%s, %s)" % key)
    return PLATFORMS[key]


def read_pin(path):
    try:
        with open(path, encoding="utf-8") as handle:
            pin = json.load(handle)
    except (OSError, ValueError) as error:
        raise Refusal("the pin %s cannot be read: %s" % (path, error)) from error
    version = pin.get("version") if isinstance(pin, dict) else None
    archives = pin.get("archives") if isinstance(pin, dict) else None
    if not isinstance(version, str) or not version or not isinstance(archives, dict):
        raise Refusal("the pin %s needs a version and an archives table" % path)
    return version, archives


def pinned_archive(version, archives, name_of_platform, pin_path, fixture_pin):
    archive = archives.get(name_of_platform)
    if not isinstance(archive, dict):
        raise Refusal(
            "the pin %s has no archive for %s (pinned: %s)"
            % (pin_path, name_of_platform, ", ".join(sorted(archives)) or "none")
        )
    fields = {}
    for field in ("name", "url", "sha256", "binary"):
        value = archive.get(field)
        if not isinstance(value, str) or not value:
            raise Refusal("the pin's archive for %s needs %s" % (name_of_platform, field))
        fields[field] = value
    if os.path.basename(fields["name"]) != fields["name"] or fields["name"].startswith("."):
        raise Refusal("refused archive name %r" % fields["name"])
    top = "nu-%s-%s" % (version, name_of_platform)
    if fields["binary"] != top + "/nu":
        raise Refusal("refused member %r: the one member that is unpacked is %s/nu" % (fields["binary"], top))
    scheme = urllib.parse.urlsplit(fields["url"]).scheme
    if scheme != "https" and not (scheme == "file" and fixture_pin):
        raise Refusal("refused address %r: https, or a file of a pin named with --pin" % fields["url"])
    if len(fields["sha256"]) != 64 or any(char not in "0123456789abcdef" for char in fields["sha256"]):
        raise Refusal("the pin's sha256 for %s is not 64 lowercase hex digits" % name_of_platform)
    return fields, top


def sha256_of(path):
    digest = hashlib.sha256()
    with open(path, "rb") as handle:
        for block in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def download(url, part):
    last = None
    for attempt in range(1, ATTEMPTS + 1):
        try:
            with urllib.request.urlopen(url, timeout=TIMEOUT_SECONDS) as response, open(part, "wb") as out:
                final = urllib.parse.urlsplit(response.geturl()).scheme
                if final != urllib.parse.urlsplit(url).scheme:
                    raise Refusal("the download left %s for %s" % (urllib.parse.urlsplit(url).scheme, final))
                written = 0
                for block in iter(lambda: response.read(1024 * 1024), b""):
                    written += len(block)
                    if written > MAX_ARCHIVE_BYTES:
                        raise Refusal("the archive is larger than %d bytes" % MAX_ARCHIVE_BYTES)
                    out.write(block)
            return
        except (urllib.error.URLError, OSError) as error:
            last = error
            say("download attempt %d of %d failed: %s" % (attempt, ATTEMPTS, error))
    raise Refusal("the archive could not be downloaded from %s: %s" % (url, last))


def remove(path):
    if os.path.isdir(path) and not os.path.islink(path):
        shutil.rmtree(path, ignore_errors=True)
    elif os.path.lexists(path):
        os.remove(path)


def fetch(directory, pin_path, fixture_pin):
    version, archives = read_pin(pin_path)
    name_of_platform = host_platform()
    fields, top = pinned_archive(version, archives, name_of_platform, pin_path, fixture_pin)
    try:
        os.makedirs(directory, exist_ok=True)
    except OSError as error:
        raise Refusal("the directory %s cannot be made: %s" % (directory, error)) from error
    directory = os.path.abspath(directory)
    archive = os.path.join(directory, fields["name"])
    part = archive + ".part"
    unpacked = os.path.join(directory, top)
    binary = os.path.join(unpacked, "nu")
    # Whatever an earlier call left of this version is rebuilt from the
    # verified archive: the binary on disk is never trusted on its own.
    try:
        remove(unpacked)
        remove(part)
    except OSError as error:
        raise Refusal("what an earlier call left in %s cannot be removed: %s" % (directory, error)) from error
    try:
        return unpack_verified(fields, version, archive, part, unpacked, binary)
    except (OSError, tarfile.TarError) as error:
        remove_quietly(unpacked, part)
        raise Refusal("%s cannot be read or unpacked: %s" % (fields["name"], error)) from error
    except BaseException:
        remove_quietly(unpacked, part)
        raise


def remove_quietly(*paths):
    for path in paths:
        try:
            remove(path)
        except OSError:
            pass


def unpack_verified(fields, version, archive, part, unpacked, binary):
    if os.path.isfile(archive) and sha256_of(archive) == fields["sha256"]:
        say("using %s (sha256 %s, the pinned one); nothing downloaded" % (archive, fields["sha256"]))
    else:
        say("downloading %s" % fields["url"])
        download(fields["url"], part)
        actual = sha256_of(part)
        if actual != fields["sha256"]:
            raise Refusal(
                "%s: sha256 %s is not the pinned %s; nothing is unpacked" % (fields["name"], actual, fields["sha256"])
            )
        os.replace(part, archive)
        say("%s: sha256 %s, the pinned one" % (fields["name"], actual))
    with tarfile.open(archive, "r:gz") as tar:
        try:
            member = tar.getmember(fields["binary"])
        except KeyError as error:
            raise Refusal("%s has no member %s" % (fields["name"], fields["binary"])) from error
        if not member.isfile():
            raise Refusal("%s: the member %s is not a regular file" % (fields["name"], fields["binary"]))
        source = tar.extractfile(member)
        os.makedirs(unpacked)
        with source, open(binary, "wb") as out:
            shutil.copyfileobj(source, out)
    os.chmod(binary, 0o755)
    try:
        ran = subprocess.run([binary, "--version"], capture_output=True, text=True, timeout=TIMEOUT_SECONDS, check=False)
    except (OSError, subprocess.TimeoutExpired) as error:
        raise Refusal("%s --version could not be run: %s" % (binary, error)) from error
    printed = ran.stdout.strip()
    if ran.returncode != 0 or printed != version:
        raise Refusal('%s prints version "%s", the pin says "%s"' % (binary, printed, version))
    say("%s: version %s, sha256 %s" % (binary, printed, sha256_of(binary)))
    return binary


def main(arguments):
    pin_path, fixture_pin = DEFAULT_PIN, False
    if arguments[:1] == ["--pin"] and len(arguments) >= 2:
        pin_path, fixture_pin, arguments = arguments[1], True, arguments[2:]
    if arguments == ["--print-platform"]:
        print(host_platform())
        return 0
    if len(arguments) != 1 or arguments[0].startswith("-"):
        say(__doc__.strip())
        return 2
    print(fetch(arguments[0], pin_path, fixture_pin))
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main(sys.argv[1:]))
    except Refusal as refusal:
        say("fetch-pinned-nushell: %s" % refusal)
        sys.exit(1)
