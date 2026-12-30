"""Load the required checkout SDK or a standalone Connect host's optional SDK."""

import sys
from importlib import import_module
from importlib.util import find_spec
from pathlib import Path

import pytest


def _load():
    tests = Path(__file__).resolve().parent
    checkout = tests.parents[3]
    local = checkout / "meta/sdk/python"
    if (
        tests == checkout / "connect/sdk/python/tests"
        and (checkout / "scripts/connect-test-python").is_file()
    ):
        # A monorepo checkout must exercise matching sources. An absent or
        # broken implementation must fail even if an older SDK is installed.
        if str(local) not in sys.path:
            sys.path.insert(0, str(local))
        module = import_module("meerkat_meta.files")
        if Path(module.__file__).resolve() != local / "meerkat_meta/files.py":
            raise ImportError("expected this checkout's Meta Files SDK")
        return module
    # Only genuine absence is optional. Exceptions importing the parent
    # package, the module itself or one of its dependencies must surface.
    if find_spec("meerkat_meta") is None or find_spec("meerkat_meta.files") is None:
        pytest.skip(
            "standalone Connect requires a Meta Files SDK for this test", allow_module_level=True
        )
    return import_module("meerkat_meta.files")


_files = _load()
FileClient = _files.FileClient
FileIntegrityError = _files.FileIntegrityError
FileLimits = _files.FileLimits
FilePrincipal = _files.FilePrincipal
FileRevision = _files.FileRevision
FileServiceError = _files.FileServiceError
FileUploadInterrupted = _files.FileUploadInterrupted
FileVersion = _files.FileVersion
