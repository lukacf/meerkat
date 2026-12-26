#!/usr/bin/env python3
"""002 — Hello Meerkat (Python SDK)

The simplest Python agent: connect to the Meerkat runtime, create a session,
and print the response. The Python SDK communicates with the `rkat-rpc` binary
via JSON-RPC over stdio — no HTTP server needed.

What you'll learn:
- Connecting to the Meerkat runtime
- Creating a session with a prompt
- Reading the Session result

Run:
    python3 main.py --check  # No provider call
    python3 main.py          # Uses ANTHROPIC_API_KEY; provider charges may apply
"""

import argparse
import asyncio
import sys
from meerkat import MeerkatClient


async def main():
    parser = argparse.ArgumentParser(allow_abbrev=False)
    parser.add_argument("--check", action="store_true", help="Connect without calling a model")
    args = parser.parse_args()
    client = MeerkatClient()
    try:
        await client.connect()
        if args.check:
            print(f"Connected to rkat-rpc. Capabilities: {len(client.capabilities)}. No model called.")
            return

        session = await client.create_session(
            prompt="What makes Rust's ownership model unique? Answer in two sentences.",
            model="claude-sonnet-5-6",
        )
        print(session.text)
        print(f"\n--- Stats ---")
        print(f"Session:  {session.id}")
        print(f"Turns:    {session.turns}")
        print(f"Tokens:   {session.usage.input_tokens + session.usage.output_tokens}")
    except Exception:
        print("If connection failed, check network access and any rkat-rpc override on PATH or MEERKAT_BIN_PATH.", file=sys.stderr)
        if not args.check:
            print("For a live answer, check ANTHROPIC_API_KEY and Sonnet 5.6 access.", file=sys.stderr)
        raise
    finally:
        await client.close()


if __name__ == "__main__":
    asyncio.run(main())
