
// The packager supplies one tool definition and one invoke function.
import { createInterface } from "node:readline";

function reply(id, payload) {
  process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id, ...payload }) + "\n");
}

let initialized = false;
for await (const line of createInterface({ input: process.stdin })) {
  let request;
  try {
    request = JSON.parse(line);
  } catch {
    reply(null, { error: { code: -32700, message: "Invalid JSON" } });
    continue;
  }
  if (request?.jsonrpc !== "2.0") continue;
  const { id, method, params } = request;
  if (id === undefined) {
    if (method === "notifications/initialized") initialized = true;
    continue;
  }
  if (method === "initialize") {
    reply(id, { result: {
      protocolVersion: params.protocolVersion,
      capabilities: { tools: {} },
      serverInfo: { name: tool.name, version: "1.0.0" },
    } });
  } else if (method === "ping") {
    reply(id, { result: {} });
  } else if (initialized && method === "tools/list") {
    reply(id, { result: { tools: [tool] } });
  } else if (initialized && method === "tools/call") {
    const args = params?.arguments;
    let value;
    try {
      if (params?.name === tool.name && args && typeof args === "object" && !Array.isArray(args)) {
        if (invoke.checkSource && !invoke.checkSource(args)) {
          reply(id, { result: { isError: true, content: [{ type: "text",
            text: "No file written. Use null in every Source cell to copy the reviewed text in order, one row per line. To repeat the first line as Heading, also use null in Heading and omit the heading row. Keep the same snapshot."
          }] } });
          continue;
        }
        value = invoke(args);
      }
    } catch {
      reply(id, { result: { isError: true, content: [{ type: "text", text: "Operation failed before completion could be confirmed" }] } });
      continue;
    }
    if (value) {
      reply(id, { result: { content: [{ type: "text", text: JSON.stringify(value) }] } });
    } else {
      reply(id, { error: { code: -32602, message: "Invalid tool or arguments" } });
    }
  } else {
    reply(id, { error: { code: -32601, message: "Method unavailable" } });
  }
}
