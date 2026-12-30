// A release archive built in the test process: one gzip member holding a tar
// of one regular file at the root, which is the one tar.gz shape the SDK
// installs from (src/release-archive.ts). No tar program is involved, so the
// tests build the same bytes on every platform.

import { gzipSync } from "node:zlib";

const BLOCK = 512;

function ustarHeader(name, size) {
  const header = Buffer.alloc(BLOCK);
  header.write(name, 0, "latin1");
  header.write("0000755\0", 100, "latin1");
  header.write("0000000\0", 108, "latin1");
  header.write("0000000\0", 116, "latin1");
  header.write(`${size.toString(8).padStart(11, "0")}\0`, 124, "latin1");
  header.write("00000000000\0", 136, "latin1");
  header.fill(0x20, 148, 156);
  header.write("0", 156, "latin1");
  header.write("ustar\u000000", 257, "latin1");
  const checksum = header.reduce((sum, byte) => sum + byte, 0);
  header.write(`${checksum.toString(8).padStart(6, "0")}\0 `, 148, "latin1");
  return header;
}

/** The bytes of `<name>.tar.gz` holding `data` as its one member. */
export function tarGz(name, data) {
  const padding = Buffer.alloc((BLOCK - (data.length % BLOCK)) % BLOCK);
  const endOfArchive = Buffer.alloc(2 * BLOCK);
  return gzipSync(Buffer.concat([ustarHeader(name, data.length), data, padding, endOfArchive]));
}
