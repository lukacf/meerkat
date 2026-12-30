"""What says that a path is the one a row looked at before, neither replaced nor written."""
import os
import stat


def path_identity(path):
    """Everything lstat tells of a path but its access time, and a link's target.

    For a row that looks at a path twice, around code that may read it.
    Reading a file, listing a directory or reading a link's target moves the
    access time, so two whole lstat results differ whenever such a read falls
    in a later second than the first look, although nothing was replaced or
    written. A whole result also holds its times in whole seconds; these are
    as fine as the file system keeps them.
    """
    info = os.lstat(path)
    return (info.st_dev, info.st_ino, info.st_mode, info.st_nlink, info.st_uid, info.st_gid, info.st_size,
            info.st_mtime_ns, info.st_ctime_ns, os.readlink(path) if stat.S_ISLNK(info.st_mode) else None)
