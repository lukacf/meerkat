# Generated from artifacts/schemas/files.json by make regen-schemas.
from typing import Literal, get_args

MAX_CHUNK_BYTES = 262144

FileRight = Literal[
    "read",
    "derive",
    "reshare",
    "deliver",
]
FILE_RIGHTS: tuple[FileRight, ...] = get_args(FileRight)

FileOperation = Literal[
    "limits",
    "begin",
    "begin_result",
    "restart",
    "cancel",
    "status",
    "finalize",
    "list",
    "versions",
    "stat",
    "share",
    "grants",
    "revoke",
    "delete",
    "usage",
]
FILE_OPERATIONS: tuple[FileOperation, ...] = get_args(FileOperation)

FileStatus = Literal[
    "uploading",
    "cancelled",
    "expired",
    "verifying",
    "committed",
]
FILE_STATUSES: tuple[FileStatus, ...] = get_args(FileStatus)

FileErrorCode = Literal[
    "invalid_request",
    "invalid_range",
    "not_found",
    "conflict",
    "expired",
    "too_large",
    "owner_quota",
    "total_quota",
    "integrity",
    "unavailable",
    "denied",
    "unsupported",
]
FILE_ERROR_CODES: tuple[FileErrorCode, ...] = get_args(FileErrorCode)
