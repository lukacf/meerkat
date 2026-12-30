/**
 * The Console's MCP door as the SDK names it: the launch option, the
 * feature capability of a gateway that serves the door, and the address the
 * runtime gives for it. console-mcp-real-gateway.test.ts runs the same
 * names against a built gateway.
 */
import { describe, it } from "node:test";
import assert from "node:assert/strict";

import * as sdk from "../dist/index.js";
import { Meta, MetaRuntime } from "../dist/index.js";
import { runtimeConfig } from "./runtime-config.js";

/** The runtime options a launch with `config` sends. */
function options(config: ConstructorParameters<typeof MetaRuntime>[0]): Record<string, unknown> {
  return (new MetaRuntime(config) as any)._buildInitParams().runtime_options ?? {};
}

const capabilities = (features: string[]) =>
  sdk.parseCapabilitiesResult({
    contract_version: "0.9.22",
    methods: [],
    loaded_modules: [],
    feature_capabilities: features,
  });

describe("the Console's MCP door", () => {
  it("the builder asks for the door", () => {
    const builder = Meta.builder();
    assert.equal(builder.consoleMcp(), builder);
    assert.equal(builder._config.consoleMcp, true);
    assert.equal(options(builder._config).console_mcp, true);
    assert.equal(options(Meta.builder().consoleMcp(true)._config).console_mcp, true);
  });

  it("the builder can say that there is no door", () => {
    assert.equal(options(Meta.builder().consoleMcp(false)._config).console_mcp, false);
  });

  it("a launch that does not name the door sends nothing about it", () => {
    assert.equal("console_mcp" in options(Meta.builder()._config), false);
    assert.equal("console_mcp" in options(runtimeConfig()), false);
  });

  it("the capability is read from an answer or from its feature list", () => {
    assert.equal(sdk.CONSOLE_MCP, "console_mcp");
    assert.equal(sdk.supportsConsoleMcp(capabilities(["hosted_mobs"])), false);
    assert.equal(sdk.supportsConsoleMcp(capabilities(["hosted_mobs", "console_mcp"])), true);
    assert.equal(sdk.supportsConsoleMcp([]), false);
    assert.equal(sdk.supportsConsoleMcp(["console_mcp"]), true);
  });

  it("the door's address is the address clients are given", () => {
    const runtime = new MetaRuntime(runtimeConfig());
    // No gateway is started yet: there is no address to give.
    assert.equal(runtime.consoleMcpUrl, null);

    runtime.setRustHttpBase("http://127.0.0.1:4100");
    assert.equal(runtime.consoleMcpUrl, "http://127.0.0.1:4100/console/mcp");

    // A launch that advertised a public address: clients outside this
    // process reach the door there.
    (runtime as any)._rustHttpPublicBase = "https://agents.example.test/meta";
    assert.equal(runtime.consoleMcpUrl, "https://agents.example.test/meta/console/mcp");
  });

  it("the door's address has one slash before its path", () => {
    const runtime = new MetaRuntime(runtimeConfig());
    runtime.setRustHttpBase("http://127.0.0.1:4100/");
    assert.equal(runtime.consoleMcpUrl, "http://127.0.0.1:4100/console/mcp");
  });
});
