// Generated from artifacts/schemas/files.json by make regen-schemas.
export const MAX_CHUNK_BYTES = 262144;

export const FILE_RIGHTS = ["read", "derive", "reshare", "deliver"] as const;
export type FileRight = (typeof FILE_RIGHTS)[number];

export const FILE_OPERATIONS = ["limits", "begin", "begin_result", "restart", "cancel", "status", "finalize", "list", "versions", "stat", "share", "grants", "revoke", "delete", "usage"] as const;
export type FileOperation = (typeof FILE_OPERATIONS)[number];

export const FILE_STATUSES = ["uploading", "cancelled", "expired", "verifying", "committed"] as const;
export type FileStatus = (typeof FILE_STATUSES)[number];

export const FILE_ERROR_CODES = ["invalid_request", "invalid_range", "not_found", "conflict", "expired", "too_large", "owner_quota", "total_quota", "integrity", "unavailable", "denied", "unsupported"] as const;
export type FileErrorCode = (typeof FILE_ERROR_CODES)[number];
