/**
 * 003 — Hello Meerkat (TypeScript SDK)
 *
 * The simplest TypeScript agent: connect to the Meerkat runtime, create a
 * session, and print the response. Like the Python SDK, the TypeScript SDK
 * spawns `rkat-rpc` as a child process using JSON-RPC over stdio.
 *
 * What you'll learn:
 * - Connecting to the Meerkat runtime from Node.js
 * - Creating a session with typed options
 * - Reading the Session result
 *
 * Run:
 *   npx tsx main.ts --check  // No provider call
 *   npx tsx main.ts          // Uses ANTHROPIC_API_KEY; provider charges may apply
 */

import { MeerkatClient } from "@rkat/sdk";

async function main() {
  const args = process.argv.slice(2);
  if (args.length > 1 || (args.length === 1 && args[0] !== "--check")) {
    throw new Error("Usage: npx tsx main.ts [--check]");
  }
  const client = new MeerkatClient();

  try {
    await client.connect();
    if (args[0] === "--check") {
      console.log(`Connected to rkat-rpc. Capabilities: ${client.capabilities.length}. No model called.`);
      return;
    }
    const session = await client.createSession(
      "What makes Rust's ownership model unique? Answer in two sentences.",
      { model: "claude-sonnet-5-6" },
    );

    console.log(session.text);
    console.log("\n--- Stats ---");
    console.log(`Session:  ${session.id}`);
    console.log(`Turns:    ${session.turns}`);
    console.log(`Tokens:   ${session.usage.inputTokens + session.usage.outputTokens}`);
  } catch (error) {
    console.error("If connection failed, check network access and any rkat-rpc override on PATH or MEERKAT_BIN_PATH.");
    if (!args.length) console.error("For a live answer, check ANTHROPIC_API_KEY and Sonnet 5.6 access.");
    throw error;
  } finally {
    await client.close();
  }
}

main().catch((error: unknown) => {
  console.error(error);
  process.exitCode = 1;
});
