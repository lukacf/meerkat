/**
 * Read the one binary out of a release archive, and nothing else.
 *
 * A release publishes each binary in an archive of its own: a `tar.gz` on
 * Linux and macOS, a `zip` on Windows. The SDK takes exactly one shape of each
 * and refuses every other, so that what it installs is the file the release
 * names and so that a reader never has to decide what an unusual archive
 * means:
 *
 * - `tar.gz`: one gzip member and nothing after it, holding one plain ustar
 *   header for a regular file named exactly as the binary (no directory, no
 *   `prefix` field), its data, then only zero bytes. A pax or GNU long-name
 *   header, a link, a second member, a nested name, or data after the end of
 *   the archive is refused.
 * - `zip`: one stored or deflated entry named exactly as the binary, starting
 *   at offset 0 and followed directly by its central directory entry and an
 *   end record without a comment; the entry's local header and its directory
 *   entry state the same sizes and checksum. Encryption, data descriptors,
 *   zip64, any second entry and any byte the entry does not account for are
 *   refused.
 *
 * The archive is read once, front to back, from a file on disk, with no
 * program other than this one. The binary is copied in pieces under a size
 * cap while its sha256 is taken, so neither the archive nor the binary is
 * ever held whole in memory. The Python SDK reads the same way
 * (`sdks/python/meerkat/_release_archive.py`), the release's digest stamp
 * refuses what these readers refuse, and all three are run over the same
 * archives (`sdks/test-fixtures/release-archives`).
 */

import { createHash, type Hash } from "node:crypto";
import { once } from "node:events";
import { closeSync, createReadStream, fstatSync, openSync, readSync, writeSync } from "node:fs";
import { crc32, createInflateRaw } from "node:zlib";

const BLOCK = 512;
const PIECE = 1 << 16;
// Zero bytes after the binary: its padding to a block, the two end-of-archive
// blocks and the padding of the last record (10240 bytes with GNU tar).
const TAR_TRAILER_MAX_BYTES = 1 << 20;
const GZIP_TRAILER_BYTES = 8;
const ZIP_END_RECORD_BYTES = 22;
const ZIP_DIRECTORY_ENTRY_BYTES = 46;
// One directory entry with the longest name, extra field and comment it can state.
const ZIP_DIRECTORY_MAX_BYTES = ZIP_DIRECTORY_ENTRY_BYTES + 3 * 0xffff;
const ZIP_LOCAL_HEADER_BYTES = 30;
// Encrypted, data descriptor, patched data, strong encryption, masked headers.
const ZIP_REFUSED_FLAGS = 0x0001 | 0x0008 | 0x0020 | 0x0040 | 0x2000;
const ZIP_STORED = 0;
const ZIP_DEFLATED = 8;

/** The archive is not the one shape the SDK installs from. */
export class ReleaseArchiveError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "ReleaseArchiveError";
  }
}

/**
 * The binary could not be written to its destination. The archive is not at
 * fault: the destination could not be opened, took no more bytes (a full
 * disk) or could not be closed.
 */
export class ReleaseBinaryWriteError extends Error {
  readonly destination: string;
  readonly reason: string;

  constructor(destination: string, cause: unknown) {
    const reason = cause instanceof Error ? cause.message : String(cause);
    super(`${destination}: ${reason}`);
    this.name = "ReleaseBinaryWriteError";
    this.destination = destination;
    this.reason = reason;
  }
}

/**
 * Copy the archive's one binary to `destination`; resolve to its sha256.
 *
 * Rejects with `ReleaseArchiveError` for an archive of any other shape, and
 * for one that cannot be read; with `ReleaseBinaryWriteError` when the
 * archive is read and `destination` cannot be written. `destination` may
 * then hold a partial file; the caller owns its directory and removes it.
 */
export async function extractReleaseBinary(
  archivePath: string,
  archiveExt: string,
  binaryName: string,
  destination: string,
  maxBytes: number,
): Promise<string> {
  if (archiveExt !== "tar.gz" && archiveExt !== "zip") {
    throw new ReleaseArchiveError(`'${archiveExt}' is not an archive kind the SDK reads`);
  }
  let archive: number | undefined;
  let out: number | undefined;
  try {
    archive = openSync(archivePath, "r");
    const length = fstatSync(archive).size;
    try {
      out = openSync(destination, "w");
    } catch (error) {
      throw new ReleaseBinaryWriteError(destination, error);
    }
    const copy = new BinaryCopy(out, destination, binaryName, maxBytes);
    if (archiveExt === "tar.gz") {
      await readTarGz(archivePath, archive, length, copy);
    } else {
      await readZip(archivePath, archive, length, copy);
    }
    const written = out;
    out = undefined;
    try {
      closeSync(written);
    } catch (error) {
      throw new ReleaseBinaryWriteError(destination, error);
    }
    return copy.hash.digest("hex");
  } catch (error) {
    if (error instanceof ReleaseArchiveError || error instanceof ReleaseBinaryWriteError) throw error;
    const why = error instanceof Error ? error.message : String(error);
    throw new ReleaseArchiveError(`it could not be read (${why})`);
  } finally {
    if (archive !== undefined) closeSync(archive);
    if (out !== undefined) {
      try {
        closeSync(out);
      } catch {
        // A refusal is already on its way out and says more than a failed close.
      }
    }
  }
}

/** The binary on its way to disk: its bytes counted, hashed and written. */
class BinaryCopy {
  readonly hash: Hash = createHash("sha256");
  written = 0;

  constructor(
    private readonly out: number,
    private readonly destination: string,
    readonly binaryName: string,
    readonly maxBytes: number,
  ) {}

  write(piece: Buffer): void {
    this.hash.update(piece);
    this.written += piece.length;
    let offset = 0;
    while (offset < piece.length) {
      try {
        offset += writeSync(this.out, piece, offset, piece.length - offset);
      } catch (error) {
        throw new ReleaseBinaryWriteError(this.destination, error);
      }
    }
  }
}

const refuse = (why: string): ReleaseArchiveError => new ReleaseArchiveError(why);

function readAt(archive: number, position: number, length: number): Buffer {
  const buffer = Buffer.alloc(length);
  let filled = 0;
  while (filled < length) {
    const count = readSync(archive, buffer, filled, length - filled, position + filled);
    if (count === 0) throw refuse("it ends before its contents do");
    filled += count;
  }
  return buffer;
}

/**
 * The bytes of `archivePath` from `start` to `end`, inflated as raw deflate
 * and yielded piece by piece. When the deflate stream ends, `consumed.bytes`
 * is how many bytes of the range it took. The file is closed before the
 * generator returns or throws, so the caller can remove it at once, on
 * Windows too.
 */
async function* inflateRange(
  archivePath: string,
  start: number,
  end: number,
  consumed: { bytes: number },
): AsyncGenerator<Buffer> {
  if (start >= end) throw refuse("it ends before its contents do");
  const source = createReadStream(archivePath, { start, end: end - 1, highWaterMark: PIECE });
  const inflate = createInflateRaw();
  source.on("error", (error) => inflate.destroy(error));
  source.pipe(inflate);
  try {
    for await (const chunk of inflate) yield chunk as Buffer;
    consumed.bytes = inflate.bytesWritten;
  } finally {
    source.destroy();
    inflate.destroy();
    if (!source.closed) await once(source, "close");
  }
}

function octal(field: Buffer): number {
  let end = field.length;
  while (end > 0 && (field[end - 1] === 0x20 || field[end - 1] === 0)) end -= 1;
  let value = 0;
  for (let index = 0; index < end; index += 1) {
    const digit = field[index]! - 0x30;
    if (digit < 0 || digit > 7) throw refuse("its tar header holds a number that is not plain octal");
    value = value * 8 + digit;
  }
  if (end === 0) throw refuse("its tar header holds a number that is not plain octal");
  return value;
}

function untilNul(field: Buffer): Buffer {
  const end = field.indexOf(0);
  return end === -1 ? field : field.subarray(0, end);
}

/** The size of the binary a first tar header declares; refuses any other header. */
function tarMemberSize(header: Buffer, copy: BinaryCopy): number {
  let sum = 8 * 0x20;
  for (let index = 0; index < BLOCK; index += 1) {
    if (index < 148 || index >= 156) sum += header[index]!;
  }
  if (octal(header.subarray(148, 156)) !== sum) {
    throw refuse("its first tar header does not match its checksum");
  }
  if (header.subarray(257, 262).toString("latin1") !== "ustar") {
    throw refuse("its first tar header is not a ustar header");
  }
  const typeflag = header[156];
  if (typeflag !== 0x30 && typeflag !== 0) {
    throw refuse(
      "its first member is not a plain regular file (an extension header, a link or a directory comes first)",
    );
  }
  const name = untilNul(header.subarray(0, 100));
  const prefix = untilNul(header.subarray(345, 500));
  if (prefix.length > 0 || !name.equals(Buffer.from(copy.binaryName))) {
    throw refuse(`its first member is not '${copy.binaryName}' at the root`);
  }
  const size = octal(header.subarray(124, 136));
  if (size === 0) throw refuse(`its '${copy.binaryName}' is empty`);
  if (size > copy.maxBytes) {
    throw refuse(`its '${copy.binaryName}' is larger than ${copy.maxBytes} bytes`);
  }
  return size;
}

/**
 * Where the deflate stream of a gzip member starts; refuses any other file.
 * The header is read as zlib reads it: ten fixed bytes, then the optional
 * extra field, name and comment, then the optional header checksum, which
 * must match the bytes before it.
 */
function gzipHeaderLength(archive: number, length: number): number {
  if (length < 10) throw refuse("it could not be read (not a gzip file)");
  const fixed = readAt(archive, 0, 10);
  const flags = fixed[3]!;
  if (fixed[0] !== 0x1f || fixed[1] !== 0x8b || fixed[2] !== 8 || flags & 0xe0) {
    throw refuse("it could not be read (not a gzip file)");
  }
  let offset = 10;
  let checksum = crc32(fixed);
  const take = (count: number): Buffer => {
    if (offset + count > length) throw refuse("it ends before its contents do");
    const bytes = readAt(archive, offset, count);
    offset += count;
    checksum = crc32(bytes, checksum);
    return bytes;
  };
  if (flags & 0x04) {
    let extra = take(2).readUInt16LE(0);
    while (extra > 0) extra -= take(Math.min(extra, PIECE)).length;
  }
  // A name, then a comment: each is the bytes up to and including a zero.
  for (const flag of [0x08, 0x10]) {
    if (!(flags & flag)) continue;
    for (let ended = false; !ended; ) {
      if (offset >= length) throw refuse("it ends before its contents do");
      const piece = readAt(archive, offset, Math.min(PIECE, length - offset));
      const zero = piece.indexOf(0);
      const used = zero === -1 ? piece : piece.subarray(0, zero + 1);
      checksum = crc32(used, checksum);
      offset += used.length;
      ended = zero !== -1;
    }
  }
  if (flags & 0x02) {
    const expected = checksum & 0xffff;
    if (take(2).readUInt16LE(0) !== expected) {
      throw refuse("it could not be read (its gzip header does not match its checksum)");
    }
  }
  return offset;
}

async function readTarGz(
  archivePath: string,
  archive: number,
  length: number,
  copy: BinaryCopy,
): Promise<void> {
  const start = gzipHeaderLength(archive, length);
  const consumed = { bytes: 0 };
  let header = Buffer.alloc(0);
  let size = -1;
  let trailer = 0;
  let checksum = 0;
  let plainBytes = 0;
  for await (let piece of inflateRange(archivePath, start, length, consumed)) {
    checksum = crc32(piece, checksum);
    plainBytes += piece.length;
    if (size < 0) {
      const taken = piece.subarray(0, BLOCK - header.length);
      header = Buffer.concat([header, taken]);
      piece = piece.subarray(taken.length);
      if (header.length < BLOCK) continue;
      size = tarMemberSize(header, copy);
    }
    if (copy.written < size) {
      const data = piece.subarray(0, size - copy.written);
      copy.write(data);
      piece = piece.subarray(data.length);
    }
    if (piece.length === 0) continue;
    trailer += piece.length;
    if (piece.some((byte) => byte !== 0)) {
      throw refuse(`it holds more than the one '${copy.binaryName}'`);
    }
    if (trailer > TAR_TRAILER_MAX_BYTES) {
      throw refuse("it carries more padding than a tar archive has");
    }
  }
  if (size < 0 || copy.written < size) throw refuse("it ends before its contents do");
  const padding = (BLOCK - (size % BLOCK)) % BLOCK;
  if (trailer < padding + 2 * BLOCK || (size + trailer) % BLOCK !== 0) {
    throw refuse("it ends before its end-of-archive blocks");
  }
  // One gzip member and nothing after it: the deflate stream, then the
  // member's checksum and length, then the end of the file.
  const end = start + consumed.bytes;
  if (end + GZIP_TRAILER_BYTES < length) throw refuse("it holds data after its gzip stream");
  if (end + GZIP_TRAILER_BYTES > length) throw refuse("it ends before its contents do");
  const footer = readAt(archive, end, GZIP_TRAILER_BYTES);
  if (footer.readUInt32LE(0) !== checksum || footer.readUInt32LE(4) !== plainBytes % 2 ** 32) {
    throw refuse("it could not be read (its gzip checksum does not match)");
  }
}

async function readZip(
  archivePath: string,
  archive: number,
  length: number,
  copy: BinaryCopy,
): Promise<void> {
  const refusal = refuse(`it is not a zip archive of the one '${copy.binaryName}'`);
  if (length < ZIP_END_RECORD_BYTES) throw refusal;
  const end = readAt(archive, length - ZIP_END_RECORD_BYTES, ZIP_END_RECORD_BYTES);
  const directorySize = end.readUInt32LE(12);
  const directoryOffset = end.readUInt32LE(16);
  if (
    end.readUInt32LE(0) !== 0x06054b50 ||
    end.readUInt16LE(20) !== 0 || // comment
    end.readUInt16LE(4) !== 0 || // this disk
    end.readUInt16LE(6) !== 0 || // the directory's disk
    end.readUInt16LE(8) !== 1 || // entries on this disk
    end.readUInt16LE(10) !== 1 || // entries in all
    directorySize < ZIP_DIRECTORY_ENTRY_BYTES ||
    directorySize > ZIP_DIRECTORY_MAX_BYTES ||
    directoryOffset + directorySize !== length - ZIP_END_RECORD_BYTES
  ) {
    throw refusal;
  }
  const directory = readAt(archive, directoryOffset, directorySize);
  const flags = directory.readUInt16LE(8);
  const method = directory.readUInt16LE(10);
  const crc = directory.readUInt32LE(16);
  const packed = directory.readUInt32LE(20);
  const size = directory.readUInt32LE(24);
  const nameSize = directory.readUInt16LE(28);
  const name = directory.subarray(ZIP_DIRECTORY_ENTRY_BYTES, ZIP_DIRECTORY_ENTRY_BYTES + nameSize);
  if (
    directory.readUInt32LE(0) !== 0x02014b50 ||
    ZIP_DIRECTORY_ENTRY_BYTES + nameSize + directory.readUInt16LE(30) + directory.readUInt16LE(32) !==
      directorySize ||
    !name.equals(Buffer.from(copy.binaryName)) ||
    (flags & ZIP_REFUSED_FLAGS) !== 0 ||
    (method !== ZIP_STORED && method !== ZIP_DEFLATED) ||
    directory.readUInt16LE(34) !== 0 || // the entry's disk
    directory.readUInt32LE(42) !== 0 || // the entry's offset
    packed === 0xffffffff ||
    size === 0xffffffff
  ) {
    throw refusal;
  }
  if (size === 0) throw refuse(`its '${copy.binaryName}' is empty`);
  if (size > copy.maxBytes) {
    throw refuse(`its '${copy.binaryName}' is larger than ${copy.maxBytes} bytes`);
  }
  const local = readAt(archive, 0, ZIP_LOCAL_HEADER_BYTES);
  const localNameSize = local.readUInt16LE(26);
  const data = ZIP_LOCAL_HEADER_BYTES + localNameSize + local.readUInt16LE(28);
  if (
    local.readUInt32LE(0) !== 0x04034b50 ||
    local.readUInt16LE(6) !== flags ||
    local.readUInt16LE(8) !== method ||
    local.readUInt32LE(14) !== crc ||
    local.readUInt32LE(18) !== packed ||
    local.readUInt32LE(22) !== size ||
    !readAt(archive, ZIP_LOCAL_HEADER_BYTES, localNameSize).equals(name) ||
    data + packed !== directoryOffset ||
    (method === ZIP_STORED && packed !== size)
  ) {
    throw refusal;
  }
  let checksum = 0;
  const take = (plain: Buffer): void => {
    if (copy.written + plain.length > size) {
      throw refuse(`its '${copy.binaryName}' is larger than the archive declares`);
    }
    checksum = crc32(plain, checksum);
    copy.write(plain);
  };
  if (method === ZIP_STORED) {
    for (let offset = 0; offset < packed; offset += PIECE) {
      take(readAt(archive, data + offset, Math.min(PIECE, packed - offset)));
    }
  } else {
    const consumed = { bytes: 0 };
    for await (const plain of inflateRange(archivePath, data, data + packed, consumed)) take(plain);
    if (consumed.bytes !== packed) {
      throw refuse("its entry is followed by data the archive does not declare");
    }
  }
  if (copy.written !== size || checksum !== crc) {
    throw refuse(
      `its '${copy.binaryName}' does not match the size and checksum the archive declares`,
    );
  }
}
