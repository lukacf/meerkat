import type { Transport, JSONRPCMessage } from "@modelcontextprotocol/client";
import { JSONRPCMessageSchema } from "@modelcontextprotocol/core";

// Import this module only for an interactive result. Constructing the SDK's
// schemas eagerly would put that cost on every ordinary Console startup.
export { AppBridge, getToolUiResourceUri, RESOURCE_MIME_TYPE } from "@modelcontextprotocol/ext-apps/app-bridge";
export { ReadResourceResultSchema, CallToolResultSchema, ToolSchema } from "@modelcontextprotocol/core";

/** Source and origin are both checked, including after an unexpected navigation. */
export class McpAppTransport implements Transport {
  onmessage?: Transport["onmessage"];
  onerror?: Transport["onerror"];
  onclose?: Transport["onclose"];
  private phase: "open" | "closing" | "closed" = "open";
  private readonly receive = (event: MessageEvent) => {
    if (this.phase === "closed" || event.source !== this.target || event.origin !== this.origin) return;
    if (event.data?.type === "console-mcp-app-retired") {
      this.beginTeardown();
      this.retired?.();
      return;
    }
    const parsed = JSONRPCMessageSchema.safeParse(event.data);
    if (parsed.success && (this.phase === "open" || !("method" in parsed.data))) this.onmessage?.(parsed.data);
  };
  constructor(private readonly target: Window, private readonly origin: string, private readonly retired?: () => void) {}
  async start() { window.addEventListener("message", this.receive); }
  async send(message: JSONRPCMessage) {
    if (this.phase === "closed" || (this.phase === "closing" && !("method" in message && message.method === "ui/resource-teardown"))) return;
    this.target.postMessage(message, this.origin);
  }
  /** Retain only teardown responses. Retired views cannot initiate more host work. */
  beginTeardown() { if (this.phase === "open") this.phase = "closing"; }
  async close() {
    if (this.phase === "closed") return;
    this.phase = "closed";
    window.removeEventListener("message", this.receive);
    this.onclose?.();
  }
}
