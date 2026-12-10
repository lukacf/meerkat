"""A path's identity for rows that look at it twice: what a read leaves alone, what a replacement changes."""
import os
import time
from types import SimpleNamespace

import pytest

from path_identity import path_identity

# Where a stat result read as a tuple holds its access time.
ACCESS_TIME = 7
# What the identity takes from lstat, and what it leaves.
COUNTED = ("st_dev", "st_ino", "st_mode", "st_nlink", "st_uid", "st_gid", "st_size", "st_mtime_ns", "st_ctime_ns")
LEFT_OUT = ("st_atime", "st_atime_ns")


def told(path, **changed):
    """What lstat tells of a path, with some of it changed."""
    info = os.lstat(path)
    return SimpleNamespace(**{**{name: getattr(info, name) for name in (*COUNTED, *LEFT_OUT)}, **changed})


@pytest.mark.parametrize("field", COUNTED)
def test_each_thing_lstat_tells_but_the_access_time_is_in_the_identity(tmp_path, monkeypatch, field):
    link = tmp_path / "link"
    link.symlink_to(tmp_path / "file")
    before, first = path_identity(link), told(link)
    # The last bit of a mode is a permission: the path stays a link.
    changed = told(link, **{field: getattr(first, field) ^ 1})
    monkeypatch.setattr(os, "lstat", lambda path: changed)
    assert path_identity(link) != before


def test_the_access_time_is_not_in_the_identity(tmp_path, monkeypatch):
    link = tmp_path / "link"
    link.symlink_to(tmp_path / "file")
    before, first = path_identity(link), told(link)
    later = told(link, st_atime=first.st_atime + 1, st_atime_ns=first.st_atime_ns + 1_000_000_000)
    monkeypatch.setattr(os, "lstat", lambda path: later)
    assert path_identity(link) == before


def test_a_links_target_is_in_the_identity(tmp_path, monkeypatch):
    link = tmp_path / "link"
    link.symlink_to(tmp_path / "one")
    before, first = path_identity(link), told(link)
    link.unlink()
    link.symlink_to(tmp_path / "two")
    # A link made again in the same instant can have the old one's inode
    # number, size and times: then only its target tells the two apart.
    monkeypatch.setattr(os, "lstat", lambda path: first)
    assert path_identity(link) != before


@pytest.mark.parametrize("kind", ["link", "file"])
def test_a_path_put_in_the_place_of_another_has_another_identity(tmp_path, kind):
    file, path, other = tmp_path / "file", tmp_path / "path", tmp_path / "other"
    file.write_bytes(b"kept")

    def make(place):
        if kind == "link":
            place.symlink_to(file)
        else:
            place.write_bytes(b"kept")
            place.chmod(0o600)

    make(path)
    before = path_identity(path)
    # Made while the first one exists and renamed over it: the same name,
    # target, bytes, mode and size, another inode.
    make(other)
    os.replace(other, path)
    assert path_identity(path) != before


def test_a_read_in_a_later_second_leaves_the_identity_and_moves_at_most_the_access_time(tmp_path):
    file, folder, link, unread = (tmp_path / name for name in ("file", "folder", "link", "unread-link"))
    file.write_bytes(b"kept")
    folder.mkdir()
    (folder / "entry").write_bytes(b"kept")
    link.symlink_to(file)
    unread.symlink_to(file)
    # The identity of a link reads its target, so one link is left unread
    # until the later second: its whole result shows what such a read moves.
    looked_at = (file, folder, link)
    whole = {path: os.lstat(path) for path in (file, folder, unread)}
    before = [path_identity(path) for path in looked_at]
    # Into the next second: a whole result holds its access time in seconds.
    time.sleep(1.05 - time.time() % 1)
    assert file.read_bytes() == b"kept"
    assert [entry.name for entry in folder.iterdir()] == ["entry"]
    assert os.readlink(link) == os.readlink(unread) == str(file)
    assert [path_identity(path) for path in looked_at] == before
    for path, first in whole.items():
        moved = [index for index, (old, new) in enumerate(zip(first, os.lstat(path))) if old != new]
        # A file system that keeps no access times leaves the whole result as it was.
        assert moved in ([], [ACCESS_TIME]), path.name
