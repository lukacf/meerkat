"""Publish a portable team for review or check its bytes against a separate approval."""
from __future__ import annotations

import argparse
import hashlib
import os
from pathlib import Path
import stat
import tempfile


def verify(team: Path, approved_sha256: str) -> str:
    """Check exact file bytes. The destination still validates the team and its prerequisites."""
    fd = os.open(team, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, "rb") as stream:
        if not stat.S_ISREG(os.fstat(fd).st_mode):
            raise ValueError("Expected a regular team file.")
        digest = hashlib.file_digest(stream, "sha256").hexdigest()
    if digest != approved_sha256:
        raise ValueError("Team bytes do not match the approved SHA-256.")
    return digest


def publish(blueprint: Path, team: Path) -> str:
    """Write the same bytes as Forge's preview, leaving all earlier reviews intact."""
    from .blueprint import parse_blueprint_json
    from .portable_team import export_team

    return publish_bytes(export_team(parse_blueprint_json(blueprint.read_bytes())), team)


def publish_bytes(content: bytes, team: Path) -> str:
    """Publish an already compiled local export under a new private name."""
    digest = hashlib.sha256(content).hexdigest()
    with tempfile.NamedTemporaryFile(dir=team.parent, prefix=".team-") as stream:
        stream.write(content)
        stream.flush()
        os.fsync(stream.fileno())
        verify(Path(stream.name), digest)
        # Atomically publish only a new name, even if another export races this one.
        os.link(stream.name, team, follow_symlinks=False)
    directory = os.open(team.parent, os.O_RDONLY | os.O_DIRECTORY)
    try:
        os.fsync(directory)
    finally:
        os.close(directory)
    return digest


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(required=True, dest="command")
    export = commands.add_parser("export", help="Write a new team file and print its SHA-256.")
    export.add_argument("blueprint", type=Path)
    export.add_argument("team", type=Path)
    check = commands.add_parser("verify", help="Print the SHA-256 only if it matches the approval.")
    check.add_argument("team", type=Path)
    check.add_argument("--sha256", required=True, help="Independently approved lowercase digest.")
    args = parser.parse_args()
    try:
        if args.command == "export":
            print(publish(args.blueprint, args.team))
        else:
            print(verify(args.team, args.sha256))
    except FileExistsError:
        parser.error("Choose a new team filename. The existing file was preserved.")
    except (OSError, ValueError, RecursionError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
