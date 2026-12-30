#!/usr/bin/env node
// Prints the integration test targets of Core's test selection, one argument
// per line: `--test` and a name for every target of kind `test` that a test
// build of the selection (scripts/core-workspace-args.mjs --tests) compiles.
//
// Cargo builds a target that declares required-features only when the
// invocation enables them, and refuses such a target when it is named without
// them. The names printed here are therefore those of the targets whose
// required features the selection enables: `cargo tree`'s roots for exactly
// the selection's arguments (rust-test-selector.mjs readSelectionFeatures,
// the features scripts/ci-hook-coverage.mjs credits the deterministic hook's
// build with). A name that one selected package can build and another cannot
// is an error: Cargo would refuse it.
//
// A lane that runs only integration tests passes these after the selection.
// Cargo then compiles the selection's own units for exactly those targets
// and no library's unit test binary, which the bare selection also builds.
//
// usage: core-test-target-args.mjs

import { CORE, coreWorkspaceArgs, loadProducts, testFeatureArgs, workspaceMembersByProduct } from "./ci-products.mjs";
import { readMetadata, readSelectionFeatures, workspacePackages } from "./rust-test-selector.mjs";

function main(argv) {
  if (argv.length > 0) throw new Error("usage: core-test-target-args.mjs");
  const metadata = readMetadata();
  const byProduct = workspaceMembersByProduct(metadata, loadProducts());
  const byName = new Map(workspacePackages(metadata).map((pkg) => [pkg.name, pkg]));
  const members = byProduct.get(CORE).map((name) => byName.get(name));
  const selection = [...coreWorkspaceArgs(byProduct), ...testFeatureArgs(members)];
  const enabled = readSelectionFeatures(selection);
  const built = new Map();
  const refused = new Map();
  for (const pkg of members) {
    const features = enabled.get(pkg.name);
    if (!features) throw new Error(`cargo tree printed no features for ${pkg.name}`);
    for (const target of pkg.targets) {
      if (!target.kind.includes("test") || target.test === false) continue;
      const missing = (target["required-features"] ?? []).filter((feature) => !features.has(feature));
      const into = missing.length === 0 ? built : refused;
      if (!into.has(target.name)) into.set(target.name, []);
      into.get(target.name).push(pkg.name);
    }
  }
  const both = [...built.keys()].filter((name) => refused.has(name));
  if (both.length > 0) {
    throw new Error(
      `Cargo would refuse ${both.map((name) => `--test ${name} (${refused.get(name).join(", ")} lacks its required features)`).join("; ")}`,
    );
  }
  if (built.size === 0) throw new Error("the selection builds no integration test target");
  process.stdout.write(`${[...built.keys()].sort().flatMap((name) => ["--test", name]).join("\n")}\n`);
}

try {
  main(process.argv.slice(2));
} catch (error) {
  console.error(`core-test-target-args: ${error.message}`);
  process.exit(1);
}
