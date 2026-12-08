#!/usr/bin/env python3
"""PROBE ONLY. Holds memory and keeps touching it.

Usage: probe-memory-hog.py GIB SECONDS
Allocates GIB of anonymous memory in 64 MiB blocks, writes to every page
once, then for SECONDS keeps writing to one page in each 4 KiB of randomly
chosen blocks, so the whole allocation stays in use. Prints a line when the
memory is held and one at the end.
"""
import os
import random
import sys
import time

gib = float(sys.argv[1])
seconds = int(sys.argv[2])
block = 64 * 1024 * 1024
count = int(gib * 1024 * 1024 * 1024 // block)
blocks = []
started = time.time()
for _ in range(count):
    data = bytearray(block)
    for offset in range(0, block, 4096):
        data[offset] = 1
    blocks.append(data)
print(f"hog {os.getpid()}: holds {count * 64 / 1024:.1f} GiB after {time.time() - started:.0f} s", flush=True)
end = time.time() + seconds
touched = 0
while time.time() < end:
    data = blocks[random.randrange(count)]
    for offset in range(0, block, 4096):
        data[offset] = (data[offset] + 1) & 0xFF
    touched += 1
print(f"hog {os.getpid()}: done, {touched} blocks rewritten", flush=True)
