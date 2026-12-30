#!/usr/bin/env node
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readdirSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { dirname, relative, resolve, sep } from "node:path";
import { loadNonRustReaders, WHOLE_CHECKOUT } from "./ci-non-rust-readers.mjs";
import { testFeaturesOf } from "./ci-products.mjs";
import { namesRepoScripts } from "./rust-source-text.mjs";
import { testSourcePaths as sharedTestSourcePaths } from "./rust-test-selector.mjs";

const checkOnly = process.argv.includes("--check");

// Rust source text by path, read once: every target of a crate scans the
// same files again.
const rustSourceCache = new Map();
function readRustSource(path) {
  let text = rustSourceCache.get(path);
  if (text === undefined) {
    text = readFileSync(path, "utf8");
    rustSourceCache.set(path, text);
  }
  return text;
}

// Every test of a crate that dev-depends on the mcp-test-server fixture crate
// gets the fixture binary in its runfiles and MEERKAT_MCP_TEST_SERVER naming
// it: those tests fail, never skip, when the fixture cannot be resolved.
const MCP_TEST_SERVER_CRATE = "mcp-test-server";
const MCP_TEST_SERVER_BIN = "//tests/fixtures/mcp-test-server:mcp_test_server_bin";
const MCP_TEST_SERVER_ENV = "MEERKAT_MCP_TEST_SERVER";
const mcpFixtureViolations = [];

function devDependsOnMcpTestServer(pkg) {
  return pkg.dependencies.some(
    (dep) => dep.name === MCP_TEST_SERVER_CRATE && dep.kind === "dev" && dep.source === null,
  );
}

// Structural invariant over the rendered rules: a fixture-dependent crate's
// every rust_test (including generated variants) carries the fixture env.
function checkMcpFixtureEnv(pkg, rules) {
  if (!devDependsOnMcpTestServer(pkg)) return;
  for (const rule of rules) {
    if (!rule.startsWith("rust_test(")) continue;
    const name = /\n    name = "([^"]+)"/.exec(rule)?.[1] ?? "<unnamed>";
    if (!rule.includes(`"${MCP_TEST_SERVER_ENV}": "$(rootpath ${MCP_TEST_SERVER_BIN})"`)) {
      mcpFixtureViolations.push(`${packageKey(pkg)}:${name}`);
    }
  }
}

const root = execFileSync("git", ["rev-parse", "--show-toplevel"], {
  encoding: "utf8",
}).trim();
const metadata = JSON.parse(
  execFileSync("./scripts/repo-cargo", ["metadata", "--format-version=1"], {
    cwd: root,
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
  }),
);
// Cargo's default workspace resolve omits optional external dependencies whose
// features are enabled only by a generated Bazel feature union. Keep the
// default resolve below as the authority for `all_crate_deps`, but use an
// all-features metadata view to resolve exact labels for those extra deps.
const allFeaturesMetadata = JSON.parse(
  execFileSync("./scripts/repo-cargo", ["metadata", "--format-version=1", "--all-features"], {
    cwd: root,
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
  }),
);

const workspaceMembers = new Set(metadata.workspace_members);
// The products other than Core (ci/products.json) build with Cargo only: no
// Bazel target builds their crates, so their members get a BUILD file that
// only exports the manifest crate_universe reads (productBuild below), and
// every rule, feature union and check here covers Core's members alone.
const productRoots = JSON.parse(readFileSync(resolve(root, "ci/products.json"), "utf8"))
  .products.filter((product) => product.root)
  .map((product) => product.root);
const isProductPackage = (pkg) => {
  const dir = relative(root, dirname(pkg.manifest_path)).split(sep).join("/");
  return productRoots.some((productRoot) => dir === productRoot || dir.startsWith(`${productRoot}/`));
};
const productPackages = metadata.packages.filter(
  (pkg) => pkg.source === null && workspaceMembers.has(pkg.id) && isProductPackage(pkg),
);
const localPackages = new Map(
  metadata.packages
    .filter((pkg) => pkg.source === null && workspaceMembers.has(pkg.id) && !isProductPackage(pkg))
    .map((pkg) => [pkg.id, pkg]),
);
const inTreePathPackages = metadata.packages.filter((pkg) => {
  if (pkg.source !== null || workspaceMembers.has(pkg.id)) return false;
  const rel = relative(root, dirname(pkg.manifest_path));
  return rel !== "" && rel !== ".." && !rel.startsWith(`..${sep}`);
});
const byName = new Map(
  [...localPackages.values()].map((pkg) => [pkg.name, pkg]),
);
const externalByName = new Map();
for (const pkg of allFeaturesMetadata.packages.filter((pkg) => pkg.source !== null)) {
  if (!externalByName.has(pkg.name)) externalByName.set(pkg.name, []);
  externalByName.get(pkg.name).push(pkg);
}
const packageDir = (pkg) => dirname(pkg.manifest_path);
// Workspace crates live under crates/<name>; their key is the bare
// directory name (== crate name) so the per-crate rules below stay stable.
// Test crates keep their tests/... path as key.
const CRATES_DIR = "crates";
const packageKey = (pkg) => {
  const dir = relative(root, packageDir(pkg));
  if (dir.startsWith(`${CRATES_DIR}/`)) return dir.slice(CRATES_DIR.length + 1);
  return dir.includes("/") || dir !== pkg.name ? dir : pkg.name;
};
const packageDirForKey = (key) => {
  const pkg = byKeyRef.get(key);
  return pkg ? relative(root, packageDir(pkg)) : key;
};
const byKeyRef = new Map();
const packageLabel = (pkg) => `//${relative(root, packageDir(pkg))}:${crateName(pkg.name)}`;
const crateName = (name) => name.replaceAll("-", "_");
const byKey = new Map([...localPackages.values()].map((pkg) => [packageKey(pkg), pkg]));
for (const [k, v] of byKey) byKeyRef.set(k, v);
const q = (value) => JSON.stringify(value);
const cargoPackageVersionEnv = (pkg) => `        "CARGO_PKG_VERSION": ${q(pkg.version)},`;
const generatedAuthorityBridgeSymbolSuffix = "bazel_private_generated_authority_bridge";
const generatedAuthorityBridgePackageKeys = new Set([
  "meerkat-core",
  "meerkat-live",
  "meerkat-session",
  "meerkat-runtime",
  "meerkat-mob",
]);
const bazelOnlyExternalRepositoryByPackage = new Map([
  ["bytes", "meerkat_live_crates"],
  ["opus", "meerkat_live_crates"],
  ["rubato", "meerkat_live_crates"],
  ["webrtc", "meerkat_live_crates"],
  ["webrtc-media", "meerkat_live_crates"],
]);

function defaultFeatures(pkg) {
  return pkg.features?.default ?? [];
}

const activeFeatures = new Map(
  [...localPackages.values()].map((pkg) => [pkg.id, new Set(defaultFeatures(pkg))]),
);
const requiredTargetFeatures = new Map(
  [...localPackages.values()].map((pkg) => [pkg.id, new Set()]),
);
const resolvedFeatures = new Map(
  (metadata.resolve?.nodes ?? []).map((node) => [node.id, new Set(node.features ?? [])]),
);
const resolvedDependencyPackageIds = new Map(
  (metadata.resolve?.nodes ?? []).map((node) => [
    node.id,
    new Set((node.deps ?? []).map((dep) => dep.pkg)),
  ]),
);
// The same, for the dependencies a library or binary gets: those Cargo's
// default resolve links as normal dependencies. A dependency that is optional
// for the library and also a dev-dependency is in the set above (through its
// dev edge) but not in this one.
const resolvedNormalDependencyPackageIds = new Map(
  (metadata.resolve?.nodes ?? []).map((node) => [
    node.id,
    new Set(
      (node.deps ?? [])
        .filter((dep) => (dep.dep_kinds ?? [{ kind: null }]).some((kind) => (kind.kind ?? null) === null))
        .map((dep) => dep.pkg),
    ),
  ]),
);

function addFeature(pkg, feature) {
  if (!feature || feature.startsWith("dep:")) return false;
  const features = activeFeatures.get(pkg.id);
  const previousSize = features.size;
  features.add(feature);
  return features.size !== previousSize;
}

function localPackageForDependency(pkg, depName) {
  const dep = pkg.dependencies.find((candidate) => candidate.name === depName && candidate.source === null);
  return dep ? byName.get(dep.name) : null;
}

for (const pkg of localPackages.values()) {
  for (const target of pkg.targets) {
    if (target.kind.includes("bench") || target.kind.includes("example")) continue;
    for (const feature of target["required-features"] ?? []) {
      requiredTargetFeatures.get(pkg.id).add(feature);
      addFeature(pkg, feature);
    }
  }
}

// Close a per-package feature union over every workspace dependency edge
// (normal, build and dev) and every feature expansion, as one Bazel target
// per crate must carry the union of what all its consumers enable.
function closeFeatureUnion(features, add) {
  let changed = true;
  while (changed) {
    changed = false;
    for (const pkg of localPackages.values()) {
      for (const dep of pkg.dependencies) {
        if (dep.source !== null) continue;
        const local = byName.get(dep.name);
        if (!local) continue;
        for (const feature of dep.features ?? []) {
          changed = add(local, feature) || changed;
        }
        if (dep.uses_default_features) {
          for (const feature of defaultFeatures(local)) {
            changed = add(local, feature) || changed;
          }
        }
      }

      for (const feature of [...features.get(pkg.id)]) {
        for (const expansion of pkg.features?.[feature] ?? []) {
          const [depName, depFeature] = expansion.split("/", 2);
          const local = depFeature ? localPackageForDependency(pkg, depName) : null;
          if (local) {
            changed = add(local, depFeature) || changed;
          } else {
            changed = add(pkg, expansion) || changed;
          }
        }
      }
    }
  }
}

// Each crate's own test features (scripts/ci-products.mjs testFeaturesOf:
// its [package.metadata.meerkat.standalone-tests] features, and
// `workspace-tests` when it declares that feature) join its union as a
// consumer's request does: every Cargo test build of the crate passes them
// (no dev-dependency turns them on), so its Bazel test targets build with
// them, and its other targets with the union, as before.
for (const pkg of localPackages.values()) {
  for (const feature of testFeaturesOf(pkg)) addFeature(pkg, feature);
}

closeFeatureUnion(activeFeatures, addFeature);

// The one list of test-only Cargo features: fixture hooks, fault seams,
// oracles and harnesses. A feature string is non-shipping when it names one
// of them or forwards one to a dependency (`dep/feature`, `dep?/feature`).
const NON_SHIPPING_FEATURES_FILE = "scripts/non-shipping-features.json";
const nonShippingFeatures = new Set(
  JSON.parse(readFileSync(resolve(root, NON_SHIPPING_FEATURES_FILE), "utf8")).features ?? [],
);

function isNonShippingFeature(feature) {
  const slash = feature.indexOf("/");
  return nonShippingFeatures.has(slash === -1 ? feature : feature.slice(slash + 1));
}

function isPublishable(pkg) {
  return pkg.publish === null || pkg.publish === undefined || pkg.publish.length > 0;
}

{
  const declared = new Set(
    [...localPackages.values()].flatMap((pkg) => Object.keys(pkg.features ?? {})),
  );
  const unknown = [...nonShippingFeatures].filter((feature) => !declared.has(feature));
  if (nonShippingFeatures.size === 0 || unknown.length) {
    throw new Error(
      `${NON_SHIPPING_FEATURES_FILE} must list features some workspace crate declares; `
        + `unknown: ${unknown.join(", ") || "(empty list)"}`,
    );
  }
  // A new test-only feature must not ship by missing the list: a feature whose
  // name says it is test code is listed, or renamed.
  const testNamed = /(^|-)(tests?|fixtures?|harness|oracle|mocks?|fakes?)(-|$)/;
  const unlisted = [...declared].filter((feature) => testNamed.test(feature) && !nonShippingFeatures.has(feature));
  if (unlisted.length) {
    throw new Error(
      `features named as test code are missing from ${NON_SHIPPING_FEATURES_FILE}: ${unlisted.sort().join(", ")}`,
    );
  }
  // Cargo's own release builds (`cargo build -p <surface> --release`) never
  // activate dev-dependencies, so a published crate reaches a non-shipping
  // feature only through a normal or build dependency or through one of its
  // ordinary features forwarding one. Either would also ship it from Cargo.
  const violations = [];
  for (const pkg of localPackages.values()) {
    if (!isPublishable(pkg)) continue;
    for (const [feature, expansions] of Object.entries(pkg.features ?? {})) {
      if (isNonShippingFeature(feature)) continue;
      for (const expansion of expansions) {
        if (isNonShippingFeature(expansion)) {
          violations.push(`${pkg.name} feature ${q(feature)} forwards ${q(expansion)}`);
        }
      }
    }
    for (const dep of pkg.dependencies) {
      if (dep.kind === "dev") continue;
      for (const feature of dep.features ?? []) {
        if (isNonShippingFeature(feature)) {
          violations.push(
            `${pkg.name} enables ${dep.name}/${feature} through a ${dep.kind ?? "normal"} dependency`,
          );
        }
      }
    }
  }
  if (violations.length) {
    throw new Error(
      `published crates must reach non-shipping features only through [dev-dependencies]:\n  `
        + violations.join("\n  "),
    );
  }
}

// Workspace-only unit tests. A published crate whose unit tests need a
// crate its package cannot depend on (a cyclic or unpublished dev-dependency)
// gates those test modules on its own `workspace-tests` feature, which only
// the workspace's test builds pass: the published package compiles them out,
// while the workspace and this graph (whose union holds every crate's test
// features, above) compile them in. Fail generation when a crate declares the
// feature but the union does not carry it: its Bazel test targets would
// otherwise drop those tests without a word.
const WORKSPACE_TESTS_FEATURE = "workspace-tests";
for (const pkg of localPackages.values()) {
  if (!Object.hasOwn(pkg.features ?? {}, WORKSPACE_TESTS_FEATURE)) continue;
  if (!activeFeatures.get(pkg.id).has(WORKSPACE_TESTS_FEATURE)) {
    throw new Error(
      `${pkg.name} declares ${WORKSPACE_TESTS_FEATURE}, but its feature union does not carry it; `
        + "its workspace-only tests would compile out of every Bazel test target",
    );
  }
}

// Production feature union: the same closure without the non-shipping
// features, so nothing they forward is enabled unless an ordinary feature
// enables it too. Production rust_library and rust_binary targets build with
// it in the release configuration (see productionCrateFeaturesExpr); the
// default configuration, which the test lanes build, keeps the full union.
const productionActiveFeatures = new Map(
  [...localPackages.values()].map((pkg) => [pkg.id, new Set()]),
);

function addProductionFeature(pkg, feature) {
  if (!feature || feature.startsWith("dep:") || isNonShippingFeature(feature)) return false;
  const features = productionActiveFeatures.get(pkg.id);
  const previousSize = features.size;
  features.add(feature);
  return features.size !== previousSize;
}

for (const pkg of localPackages.values()) {
  for (const feature of defaultFeatures(pkg)) addProductionFeature(pkg, feature);
  for (const feature of requiredTargetFeatures.get(pkg.id)) addProductionFeature(pkg, feature);
  for (const feature of testFeaturesOf(pkg)) addProductionFeature(pkg, feature);
}
closeFeatureUnion(productionActiveFeatures, addProductionFeature);

// Packages whose normal dependencies enable a non-shipping feature on a
// workspace crate (the integration-test and DSL-test crates; published crates
// cannot, see above). They exist only for tests and never reach a release
// binary (scripts/check-bazel-release-features.py), so their targets keep one
// feature set in every configuration.
const testOnlyConsumerKeys = new Set(
  [...localPackages.values()]
    .filter((pkg) =>
      pkg.dependencies.some((dep) =>
        dep.source === null
        && dep.kind !== "dev"
        && byName.has(dep.name)
        && (dep.features ?? []).some(isNonShippingFeature)
      )
    )
    .map((pkg) => packageKey(pkg)),
);

function targetRule(target) {
  if (target.kind.includes("proc-macro")) return "rust_proc_macro";
  if (target.kind.includes("test")) return "rust_test";
  if (target.kind.includes("bin")) return "rust_binary";
  if (target.kind.includes("lib") || target.kind.includes("rlib") || target.kind.includes("cdylib")) return "rust_library";
  return null;
}

function localDependencyLabel(consumerKey, depPackage) {
  return packageLabel(depPackage);
}

function optionalDependencyNamesEnabledByFeatures(pkg, features) {
  if (features === null || features === undefined) return null;

  const optionalNames = new Set(
    pkg.dependencies
      .filter((dep) => dep.optional)
      .map((dep) => dep.name),
  );
  const enabled = new Set();
  const seenFeatures = new Set();

  const visit = (feature) => {
    if (!feature) return;
    if (feature.startsWith("dep:")) {
      const depName = feature.slice(4);
      if (optionalNames.has(depName)) enabled.add(depName);
      return;
    }

    const slashIndex = feature.indexOf("/");
    if (slashIndex !== -1) {
      const depName = feature.slice(0, slashIndex);
      if (optionalNames.has(depName)) enabled.add(depName);
      return;
    }

    if (optionalNames.has(feature)) enabled.add(feature);
    if (seenFeatures.has(feature)) return;
    seenFeatures.add(feature);
    for (const expansion of pkg.features?.[feature] ?? []) {
      visit(expansion);
    }
  };

  for (const feature of features) {
    visit(feature);
  }
  return enabled;
}

function localDeps(
  pkg,
  procMacroOnly,
  includeDev = false,
  consumerKey = packageKey(pkg),
  enabledFeatures = null,
) {
  const enabledOptionalDeps = optionalDependencyNamesEnabledByFeatures(pkg, enabledFeatures);
  const labels = [];
  for (const dep of pkg.dependencies) {
    if (!includeDev && dep.kind === "dev") continue;
    if (dep.optional && enabledOptionalDeps && !enabledOptionalDeps.has(dep.name)) continue;
    if (dep.source !== null) continue;
    const local = byName.get(dep.name);
    if (!local) continue;
    const target = local.targets.find((candidate) =>
      candidate.kind.includes("proc-macro") || candidate.kind.includes("lib")
    );
    const isProc = target?.kind.includes("proc-macro") ?? false;
    if (isProc === procMacroOnly) labels.push(localDependencyLabel(consumerKey, local));
  }
  return [...new Set(labels)].sort();
}

function crateFeatureSet(key, base, extra = []) {
  const features = new Set(base);
  if (key === "meerkat-mcp-server") {
    features.add("mob");
  }
  if (key === "meerkat-schedule") {
    features.delete("machine-schema-exports");
  }
  for (const feature of extra) {
    features.add(feature);
  }
  return [...features].sort();
}

// The full feature union: what the crate's tests and its *_test_support
// variants build with.
function crateFeaturesFor(key, pkg, extra = []) {
  return crateFeatureSet(key, activeFeatures.get(pkg.id), extra);
}

// The union without the non-shipping features: what a release build compiles.
function productionCrateFeaturesFor(key, pkg) {
  return crateFeatureSet(key, productionActiveFeatures.get(pkg.id));
}

function publicCoreCrateFeatures(key, features) {
  const result = new Set(features);
  if (key === "meerkat-core") {
    result.delete("standalone-agent-builder");
    result.delete("__meerkat-facade-agent-factory-build");
  }
  return [...result].sort();
}

// Crates whose production rust_library targets strip the `test-support`
// feature in every configuration. Cargo enables it only through
// dev-dependencies, so a release build never compiles its test-only hooks;
// the unified feature set here would otherwise compile them into every
// production target. Their generated test variants keep the full feature set
// (see `testVariantCrateFeaturesFor`).
const productionTestSupportStrippedKeys = new Set(["meerkat-runtime", "meerkat-mcp", "meerkat-mob"]);

// A production rust_library's features in the default configuration, which
// the test lanes build and the tests outside the variant closure link.
function rustLibraryCrateFeaturesFor(key, pkg) {
  const features = new Set(publicCoreCrateFeatures(key, crateFeaturesFor(key, pkg)));
  if (productionTestSupportStrippedKeys.has(key)) {
    features.delete("test-support");
  }
  return [...features].sort();
}

// Its features in the release configuration: no non-shipping feature.
function releaseRustLibraryCrateFeaturesFor(key, pkg) {
  return publicCoreCrateFeatures(key, productionCrateFeaturesFor(key, pkg));
}

// Features of a generated `_test_support` / `_with_runtime_test_support`
// library variant: the full set for a crate whose production library strips
// `test-support`, the production set otherwise.
function testVariantCrateFeaturesFor(key, pkg) {
  return testSupportSeedKeys.has(key) || productionTestSupportStrippedKeys.has(key)
    ? crateFeaturesFor(key, pkg)
    : rustLibraryCrateFeaturesFor(key, pkg);
}

// Release builds of the shipped binaries pass
// --define=meerkat_release_build=1 (scripts/buildbuddy-bazel-poc
// release-build-*), which selects this config_setting.
const RELEASE_BUILD_SETTING = "//tools/bazel:release_build";

// crate_features of a production rust_library or rust_binary: the default
// configuration keeps the set the test lanes have always built with, and the
// release configuration drops every non-shipping feature and what only they
// forward. A test-only consumer never ships and keeps one set.
function productionCrateFeaturesExpr(key, defaultFeatures, releaseFeatures) {
  const defaults = new Set(defaultFeatures);
  const extra = releaseFeatures.filter((feature) => !defaults.has(feature));
  if (extra.length) {
    throw new Error(`${key}: release features ${extra.join(", ")} are missing from the default configuration`);
  }
  if (testOnlyConsumerKeys.has(key) || releaseFeatures.length === defaultFeatures.length) {
    return listExpr(defaultFeatures);
  }
  return [
    `select({`,
    `        ${q(RELEASE_BUILD_SETTING)}: ${listExpr(releaseFeatures, 12)},`,
    `        "//conditions:default": ${listExpr(defaultFeatures, 12)},`,
    `    })`,
  ].join("\n");
}

const runtimePackage = byName.get("meerkat-runtime") ?? null;
const runtimePackageKey = runtimePackage ? packageKey(runtimePackage) : null;

// Crates whose production rust_library targets strip the `test-support`
// feature and therefore need generated `_test_support` variants for the
// test graph. Consumers in any seed's reverse-dependency closure get
// `_with_runtime_test_support` variants whose deps are rewritten onto the
// seed variants.
const testSupportSeedPackageNames = ["meerkat-runtime", "meerkat-mcp"];
const testSupportSeedKeys = new Set(
  testSupportSeedPackageNames
    .map((name) => byName.get(name))
    .filter(Boolean)
    .map((pkg) => packageKey(pkg)),
);

function runtimeTestSupportVariantNameFor(pkg) {
  return testSupportSeedKeys.has(packageKey(pkg))
    ? `${crateName(pkg.name)}_test_support`
    : `${crateName(pkg.name)}_with_runtime_test_support`;
}

function runtimeTestSupportVariantLabel(pkg) {
  return `//${relative(root, packageDir(pkg))}:${runtimeTestSupportVariantNameFor(pkg)}`;
}

function runtimeAgentFactoryTestSupportVariantNameFor(pkg) {
  return testSupportSeedKeys.has(packageKey(pkg))
    ? `${agentFactoryVariantName(pkg)}_test_support`
    : `${agentFactoryVariantName(pkg)}_with_runtime_test_support`;
}

function runtimeAgentFactoryTestSupportActualLabel(pkg) {
  return `//${relative(root, packageDir(pkg))}:${runtimeAgentFactoryTestSupportVariantNameFor(pkg)}`;
}

function runtimeAgentFactoryTestSupportFacadeLabel(pkg) {
  return `//crates/meerkat:${runtimeAgentFactoryTestSupportVariantNameFor(pkg)}`;
}

function rewriteRuntimeTestSupportDeps(deps, useAgentFactoryDeps) {
  return deps.map((dep) => {
    const runtimeTestSupportVariant = runtimeTestSupportVariantByPublicLabel.get(dep);
    if (runtimeTestSupportVariant) return runtimeTestSupportVariant;
    const runtimeAgentFactoryTestSupportVariant = useAgentFactoryDeps
      ? runtimeAgentFactoryTestSupportVariantByFacadeLabel.get(dep)
      : null;
    if (runtimeAgentFactoryTestSupportVariant) return runtimeAgentFactoryTestSupportVariant;
    return dep;
  });
}

function externalCratePackage(dep) {
  const candidates = externalByName.get(dep.name) ?? [];
  let pkg = candidates.length === 1 ? candidates[0] : null;
  if (!pkg && dep.req?.startsWith("^")) {
    const requested = dep.req.slice(1).split(".");
    pkg = candidates.find((candidate) => {
      const version = candidate.version.split("+", 1)[0].split(".");
      if (requested[0] === "0" && requested[1]) {
        return version[0] === requested[0] && version[1] === requested[1];
      }
      return version[0] === requested[0];
    }) ?? null;
  }
  return pkg;
}

function externalCrateLabel(dep) {
  const pkg = externalCratePackage(dep);
  if (!pkg) return null;
  const repository = bazelOnlyExternalRepositoryByPackage.get(pkg.name) ?? "crates";
  return `@${repository}//:${pkg.name}-${pkg.version}`;
}

// `forTest` says which `all_crate_deps` the target takes: a test takes the
// normal and the dev dependencies, a library or binary the normal ones only.
function optionalExternalDeps(
  pkg,
  features = requiredTargetFeatures.get(pkg.id) ?? new Set(),
  forTest = false,
) {
  const labels = new Set();
  const alreadyResolved = resolvedFeatures.get(pkg.id) ?? new Set();
  const alreadyResolvedDependencyIds =
    (forTest ? resolvedDependencyPackageIds : resolvedNormalDependencyPackageIds).get(pkg.id) ?? new Set();
  for (const feature of features) {
    if (alreadyResolved.has(feature)) continue;
    for (const expansion of pkg.features?.[feature] ?? []) {
      const depName = expansion.startsWith("dep:") ? expansion.slice(4) : null;
      if (!depName) continue;
      const dep = pkg.dependencies.find((candidate) => candidate.name === depName && candidate.source !== null);
      const externalPkg = dep ? externalCratePackage(dep) : null;
      // The target's `all_crate_deps` already owns every dependency Cargo's
      // default resolve gives a target of its kind, even when a second
      // feature also expands to it. Add an explicit label only for a package
      // absent from that set; otherwise the same label appears twice once
      // the second feature is selected. A package the default resolve links
      // as a dev-dependency only is absent for a library and present for a
      // test.
      if (!dep || !externalPkg || alreadyResolvedDependencyIds.has(externalPkg.id)) continue;
      const label = externalCrateLabel(dep);
      if (label) labels.add(label);
    }
  }
  return [...labels].sort();
}

function listExpr(values, indent = 8) {
  if (values.length === 0) return "[]";
  const pad = " ".repeat(indent);
  return `[\n${values.map((v) => `${pad}${q(v)},`).join("\n")}\n${" ".repeat(indent - 4)}]`;
}

function generatedAuthorityBridgeRustcEnv(key) {
  if (!generatedAuthorityBridgePackageKeys.has(key)) return [];
  return [
    `        "MEERKAT_GENERATED_AUTHORITY_BRIDGE_SYMBOL_SUFFIX": ${q(generatedAuthorityBridgeSymbolSuffix)},`,
  ];
}

function generatedAuthorityBridgeRustcFlags(key) {
  return key === "meerkat-core" || key === "meerkat-live"
    ? ["--cfg=meerkat_internal_generated_authority_bridge"]
    : [];
}

function rustTargetVisibility(key) {
  if (key === "meerkat-agent-build-authority") {
    return listExpr([
      "//:__pkg__",
      "//crates/meerkat-core:__pkg__",
      "//crates/meerkat-mob:__pkg__",
      "//crates/meerkat-session:__pkg__",
      "//crates/meerkat:__pkg__",
    ]);
  }
  return `["//visibility:public"]`;
}

function localNormalDependencyPackages(pkg) {
  return pkg.dependencies
    .filter((dep) => dep.source === null && dep.kind !== "dev")
    .map((dep) => byName.get(dep.name))
    .filter(Boolean);
}

function hasRustLibraryTarget(pkg) {
  return pkg.targets.some((target) =>
    target.kind.includes("lib") || target.kind.includes("rlib") || target.kind.includes("cdylib")
  );
}

const agentFactoryGraphKeys = new Set();
const agentFactoryStack = byName.has("meerkat") ? [byName.get("meerkat")] : [];
while (agentFactoryStack.length) {
  const pkg = agentFactoryStack.pop();
  const key = packageKey(pkg);
  if (agentFactoryGraphKeys.has(key)) continue;
  agentFactoryGraphKeys.add(key);
  for (const dep of localNormalDependencyPackages(pkg)) {
    agentFactoryStack.push(dep);
  }
}

function reverseDependencyKeys(includeDev) {
  const reverse = new Map(
    [...localPackages.values()].map((pkg) => [packageKey(pkg), new Set()]),
  );
  for (const pkg of localPackages.values()) {
    const key = packageKey(pkg);
    for (const dep of pkg.dependencies) {
      if (dep.source !== null) continue;
      if (!includeDev && dep.kind === "dev") continue;
      const local = byName.get(dep.name);
      if (!local) continue;
      reverse.get(packageKey(local))?.add(key);
    }
  }
  return reverse;
}

const localNormalReverseDependencyKeys = reverseDependencyKeys(false);
const localAllReverseDependencyKeys = reverseDependencyKeys(true);
const publicDownstreamFixtureKeys = new Set([
  "tests/fixtures/surface-build-fixtures",
]);

const runtimeTestSupportPackageKeys = new Set();
{
  const stack = [...testSupportSeedKeys];
  while (stack.length) {
    const key = stack.pop();
    if (runtimeTestSupportPackageKeys.has(key)) continue;
    runtimeTestSupportPackageKeys.add(key);
    for (const consumerKey of localNormalReverseDependencyKeys.get(key) ?? []) {
      if (byKey.has(consumerKey)) stack.push(consumerKey);
    }
  }
}

function packageVisibilityLabel(key) {
  return key === "." ? "//:__pkg__" : `//${packageDirForKey(key)}:__pkg__`;
}

function shouldGenerateRuntimeTestSupportVariantForKey(key) {
  const pkg = byKey.get(key);
  return Boolean(pkg)
    && runtimeTestSupportPackageKeys.has(key)
    && hasRustLibraryTarget(pkg);
}

function runtimeTestSupportVisibilityFor(pkg) {
  const key = packageKey(pkg);
  const visibilityKeys = new Set([key]);
  for (const consumerKey of localAllReverseDependencyKeys.get(key) ?? []) {
    if (byKey.has(consumerKey)) visibilityKeys.add(consumerKey);
  }
  return listExpr([...visibilityKeys].sort().map(packageVisibilityLabel));
}

const agentFactoryConsumerKeys = new Set();
const agentFactoryConsumerStack = ["meerkat"];
while (agentFactoryConsumerStack.length) {
  const key = agentFactoryConsumerStack.pop();
  if (agentFactoryConsumerKeys.has(key)) continue;
  agentFactoryConsumerKeys.add(key);
  for (const consumerKey of localNormalReverseDependencyKeys.get(key) ?? []) {
    if (publicDownstreamFixtureKeys.has(consumerKey)) continue;
    agentFactoryConsumerStack.push(consumerKey);
  }
}

const agentFactoryDevTestConsumerKeys = new Set();
for (const pkg of localPackages.values()) {
  const key = packageKey(pkg);
  for (const dep of pkg.dependencies) {
    if (dep.source !== null || dep.kind !== "dev") continue;
    const local = byName.get(dep.name);
    if (local && agentFactoryConsumerKeys.has(packageKey(local))) {
      agentFactoryDevTestConsumerKeys.add(key);
    }
  }
}

const agentFactoryTestConsumerKeys = new Set([
  ...agentFactoryConsumerKeys,
  ...agentFactoryDevTestConsumerKeys,
]);

const agentFactoryConsumerDependencyKeys = new Set();
const agentFactoryConsumerDependencyStack = [];
for (const pkg of localPackages.values()) {
  if (!agentFactoryConsumerKeys.has(packageKey(pkg))) continue;
  agentFactoryConsumerDependencyStack.push(...localNormalDependencyPackages(pkg));
}
while (agentFactoryConsumerDependencyStack.length) {
  const pkg = agentFactoryConsumerDependencyStack.pop();
  const key = packageKey(pkg);
  if (agentFactoryConsumerDependencyKeys.has(key)) continue;
  agentFactoryConsumerDependencyKeys.add(key);
  agentFactoryConsumerDependencyStack.push(...localNormalDependencyPackages(pkg));
}

// A test links one copy of every crate. The tests of a package that links
// the agent factory variants reach its local dev-dependencies too, and what
// those build on: a dev-dependency left on its public label would bring the
// public meerkat-core with it, next to the variant the test already links
// (meerkat-mob's tests and meerkat-store-conformance: "multiple different
// versions of crate `meerkat_core`"). Such a dev-dependency gets a variant
// when it builds on a crate that has one.
const agentFactoryTestDevDependencyKeys = new Set();
{
  const variantBaseKeys = new Set([
    ...agentFactoryGraphKeys,
    ...agentFactoryConsumerDependencyKeys,
  ]);
  const buildsOnVariant = (pkg, seen = new Set()) => {
    const key = packageKey(pkg);
    if (seen.has(key)) return false;
    seen.add(key);
    return localNormalDependencyPackages(pkg).some((dep) =>
      variantBaseKeys.has(packageKey(dep)) || buildsOnVariant(dep, seen)
    );
  };
  const stack = [];
  for (const pkg of localPackages.values()) {
    if (!agentFactoryTestConsumerKeys.has(packageKey(pkg))) continue;
    for (const dep of pkg.dependencies) {
      if (dep.source !== null || dep.kind !== "dev") continue;
      const local = byName.get(dep.name);
      if (local) stack.push(local);
    }
  }
  while (stack.length) {
    const pkg = stack.pop();
    const key = packageKey(pkg);
    if (agentFactoryTestDevDependencyKeys.has(key)) continue;
    if (!buildsOnVariant(pkg)) continue;
    agentFactoryTestDevDependencyKeys.add(key);
    stack.push(...localNormalDependencyPackages(pkg));
  }
}

const agentFactoryVariantKeys = new Set([
  ...agentFactoryGraphKeys,
  ...agentFactoryConsumerDependencyKeys,
  ...agentFactoryDevTestConsumerKeys,
  ...agentFactoryTestDevDependencyKeys,
]);

function shouldGenerateAgentFactoryVariantForKey(key) {
  return key !== "meerkat"
    && !agentFactoryConsumerKeys.has(key)
    && agentFactoryVariantKeys.has(key);
}

function agentFactoryVariantName(pkg) {
  return `${crateName(pkg.name)}_agent_factory_build`;
}

function agentFactoryActualVariantLabel(pkg) {
  return `//${relative(root, packageDir(pkg))}:${agentFactoryVariantName(pkg)}`;
}

function agentFactoryFacadeVariantAliasLabel(pkg) {
  return `//crates/meerkat:${agentFactoryVariantName(pkg)}`;
}

const agentFactoryVariantPackages = [...localPackages.values()]
  .filter((pkg) =>
    shouldGenerateAgentFactoryVariantForKey(packageKey(pkg))
    && hasRustLibraryTarget(pkg)
  );

const agentFactoryVariantByPublicLabel = new Map(
  agentFactoryVariantPackages
    .map((pkg) => [packageLabel(pkg), agentFactoryFacadeVariantAliasLabel(pkg)]),
);

const runtimeTestSupportVariantPackages = [...localPackages.values()]
  .filter((pkg) => shouldGenerateRuntimeTestSupportVariantForKey(packageKey(pkg)));

const runtimeTestSupportVariantByPublicLabel = new Map(
  runtimeTestSupportVariantPackages
    .map((pkg) => [packageLabel(pkg), runtimeTestSupportVariantLabel(pkg)]),
);

const runtimeAgentFactoryTestSupportVariantPackages = agentFactoryVariantPackages
  .filter((pkg) => shouldGenerateRuntimeTestSupportVariantForKey(packageKey(pkg)));

const runtimeAgentFactoryTestSupportVariantByFacadeLabel = new Map(
  runtimeAgentFactoryTestSupportVariantPackages
    .map((pkg) => [
      agentFactoryFacadeVariantAliasLabel(pkg),
      runtimeAgentFactoryTestSupportFacadeLabel(pkg),
    ]),
);

function shouldGenerateRuntimeAgentFactoryTestSupportVariantForKey(key) {
  return runtimeAgentFactoryTestSupportVariantPackages.some((pkg) => packageKey(pkg) === key);
}

const agentFactoryActualVariantVisibility = listExpr(["//crates/meerkat:__pkg__"]);

const agentFactoryFacadeVariantAliasVisibility = listExpr(
  [...new Set([
    ...agentFactoryGraphKeys,
    ...agentFactoryConsumerKeys,
    ...agentFactoryConsumerDependencyKeys,
    ...agentFactoryTestConsumerKeys,
    ...agentFactoryTestDevDependencyKeys,
  ])]
    .filter((key) => key !== ".")
    .map((key) => `//${packageDirForKey(key)}:__pkg__`)
    .sort(),
);

function rewriteAgentFactoryDeps(deps) {
  return deps.map((dep) => agentFactoryVariantByPublicLabel.get(dep) ?? dep);
}

function shouldRewriteAgentFactoryDepsFor(key, testOnlyDeps = false) {
  if (publicDownstreamFixtureKeys.has(key)) return false;
  return agentFactoryConsumerKeys.has(key)
    || (testOnlyDeps && agentFactoryTestConsumerKeys.has(key));
}

const nativeE2eSystemTests = [
  {
    packageKey: "meerkat-cli",
    cargoTestTarget: "live_smoke_cli",
    name: "e2e_system_cli_capabilities_and_config_bazel_test",
    testName: "e2e_scenario_28_cli_capabilities_and_config",
  },
  {
    packageKey: "meerkat-cli",
    cargoTestTarget: "system_cli_init",
    name: "e2e_system_cli_init_snapshot_bazel_test",
    testName: "integration_real_rkat_init_snapshot",
  },
  {
    packageKey: "meerkat-cli",
    cargoTestTarget: "system_cli_resume",
    name: "e2e_system_cli_resume_tools_bazel_test",
    testName: "integration_real_cli_resume_tools",
  },
  {
    packageKey: "meerkat-cli",
    cargoTestTarget: "system_cli_mcp_pending",
    name: "e2e_system_cli_mcp_pending_resume_bazel_test",
    testName: "integration_real_cli_mcp_pending_resume_journey",
  },
  {
    packageKey: "meerkat-cli",
    cargoTestTarget: "system_cli_realm_mcp",
    name: "e2e_system_cli_realm_mcp_servers_bazel_test",
    testName: "integration_real_cli_realm_mcp_servers",
  },
  {
    packageKey: "meerkat-cli",
    cargoTestTarget: "system_cli_realm_mcp",
    name: "e2e_system_cli_realm_mcp_access_ceiling_bazel_test",
    testName: "integration_real_cli_realm_mcp_access_ceiling",
  },
  {
    packageKey: "meerkat-cli",
    cargoTestTarget: "system_cli_realm_mcp",
    name: "e2e_system_cli_realm_mcp_ceiling_refuses_invocation_bazel_test",
    testName: "integration_real_cli_realm_mcp_ceiling_refuses_invocation",
  },
  {
    packageKey: "meerkat-cli",
    cargoTestTarget: "system_cli_realm_mcp",
    name: "e2e_system_cli_realm_mcp_original_session_across_restart_bazel_test",
    testName: "integration_real_cli_realm_mcp_original_session_across_restart",
  },
  {
    packageKey: "meerkat-cli",
    cargoTestTarget: "system_cli_realm_mcp",
    name: "e2e_system_cli_realm_mcp_installation_does_not_grant_every_agent_bazel_test",
    testName: "integration_real_cli_realm_mcp_installation_does_not_grant_every_agent",
  },
  {
    packageKey: "meerkat-cli",
    cargoTestTarget: "system_cli_realm_mcp",
    name: "e2e_system_cli_realm_mcp_missing_tool_call_local_bazel_test",
    testName: "integration_real_cli_realm_mcp_refused_write_is_call_local_feedback",
  },
  {
    packageKey: "meerkat-cli",
    cargoTestTarget: "system_cli_realm_mcp",
    name: "e2e_system_cli_realm_mcp_review_rule_bazel_test",
    testName: "integration_real_cli_realm_mcp_review_rule_refuses_above_r1",
  },
  {
    packageKey: "meerkat-cli",
    cargoTestTarget: "system_cli_export_atif",
    name: "e2e_system_cli_export_atif_bazel_test",
    testName: "integration_real_cli_export_atif",
  },
  {
    packageKey: "meerkat-cli",
    cargoTestTarget: "system_cli_export_atif",
    name: "e2e_system_cli_run_output_fidelity_bazel_test",
    testName: "integration_real_cli_run_output_fidelity",
  },
  {
    packageKey: "meerkat-cli",
    cargoTestTarget: "system_mob_host_daemon",
    name: "e2e_system_mob_host_daemon_lifecycle_bazel_test",
    testName: "integration_real_mob_host_daemon_lifecycle",
  },
  {
    packageKey: "meerkat-cli",
    cargoTestTarget: "system_mob_cli_verbs",
    name: "e2e_system_mob_cli_verbs_over_tcp_bazel_test",
    testName: "integration_real_mob_cli_verbs_over_tcp",
  },
  {
    packageKey: "meerkat-cli",
    cargoTestTarget: "system_mob_run_custody",
    name: "e2e_system_mob_run_pack_sigterm_custody_bazel_test",
    testName: "integration_real_mob_run_pack_sigterm_converges_to_durable_canceled",
  },
  {
    packageKey: "meerkat-cli",
    cargoTestTarget: "system_mob_run_custody",
    name: "e2e_system_mob_run_detach_custody_lost_bazel_test",
    testName: "integration_real_mob_run_detach_converges_execution_custody_lost",
  },
  {
    packageKey: "meerkat-cli",
    cargoTestTarget: "cli_mobpack_live_smoke",
    name: "e2e_system_cli_mobpack_pack_inspect_validate_bazel_test",
    testName: "e2e_smoke_mobpack_pack_inspect_validate",
  },
  {
    packageKey: "meerkat-cli",
    cargoTestTarget: "cli_mobpack_live_smoke",
    name: "e2e_system_cli_wasm_surface_gate_bazel_test",
    testName: "e2e_smoke_wasm_surface_gate",
  },
  {
    packageKey: "meerkat-cli",
    cargoTestTarget: "cli_mobpack_live_smoke",
    name: "e2e_system_cli_wasm_forbidden_capability_bazel_test",
    testName: "e2e_smoke_wasm_forbidden_capability_rejected",
  },
  {
    packageKey: "meerkat-rest",
    cargoTestTarget: "system_rest_resume",
    name: "e2e_system_rest_resume_metadata_bazel_test",
    testName: "integration_real_rest_resume_metadata",
  },
  {
    packageKey: "tests/integration",
    cargoTestTarget: "system_shared_realm",
    name: "e2e_system_sqlite_shared_realm_rpc_rest_rpc_bazel_test",
    testName: "rpc_rest_rpc_default_sqlite_shared_realm_roundtrip",
    data: ["//crates/meerkat-rpc:rkat_rpc_bin", "//crates/meerkat-rest:rkat_rest_bin"],
    env: [
      `        "RKAT_TEST_BIN_RKAT_RPC": "$(rootpath //crates/meerkat-rpc:rkat_rpc_bin)",`,
      `        "RKAT_TEST_BIN_RKAT_REST": "$(rootpath //crates/meerkat-rest:rkat_rest_bin)",`,
    ],
  },
  {
    packageKey: "tests/integration",
    cargoTestTarget: "system_shared_realm",
    name: "e2e_system_sqlite_shared_realm_cli_rpc_cli_bazel_test",
    testName: "cli_rpc_cli_default_sqlite_shared_realm_roundtrip",
    data: ["//crates/meerkat-cli:rkat", "//crates/meerkat-rpc:rkat_rpc_bin"],
    env: [
      `        "RKAT_TEST_BIN_RKAT": "$(rootpath //crates/meerkat-cli:rkat)",`,
      `        "RKAT_TEST_BIN_RKAT_RPC": "$(rootpath //crates/meerkat-rpc:rkat_rpc_bin)",`,
    ],
  },
  {
    packageKey: "tests/integration",
    cargoTestTarget: "system_shared_realm",
    name: "e2e_system_sqlite_shared_realm_cli_rest_cli_bazel_test",
    testName: "cli_rest_cli_default_sqlite_shared_realm_roundtrip",
    data: ["//crates/meerkat-cli:rkat", "//crates/meerkat-rest:rkat_rest_bin"],
    env: [
      `        "RKAT_TEST_BIN_RKAT": "$(rootpath //crates/meerkat-cli:rkat)",`,
      `        "RKAT_TEST_BIN_RKAT_REST": "$(rootpath //crates/meerkat-rest:rkat_rest_bin)",`,
    ],
  },
];

function nativeE2eSystemSpecsFor(pkg, target) {
  const key = packageKey(pkg);
  return nativeE2eSystemTests.filter((spec) =>
    spec.packageKey === key && spec.cargoTestTarget === target.name
  );
}

function assertNativeE2eSystemCoverage() {
  const ignorePattern = /#\s*\[\s*ignore\s*=\s*"lane:e2e-system"\s*\]\s*(?:#\s*\[[^\]]*\]\s*)*(?:async\s+)?fn\s+([A-Za-z_][A-Za-z0-9_]*)/gu;
  for (const pkg of localPackages.values()) {
    for (const target of pkg.targets) {
      // `e2e_*` suites may be selected through the shared Rust lane harness;
      // standalone `system_*` Cargo targets require an explicit native Bazel
      // wrapper so their ignored tests actually execute.
      if (
        !target.kind.includes("test")
        || packageKey(pkg) !== "meerkat-cli"
        || !target.name.startsWith("system_")
        || !existsSync(target.src_path)
      ) continue;
      const source = readRustSource(target.src_path);
      const ignoredTests = [...source.matchAll(ignorePattern)].map((match) => match[1]);
      if (!ignoredTests.length) continue;
      const specs = nativeE2eSystemSpecsFor(pkg, target);
      const covered = new Set(specs.map((spec) => spec.testName));
      const missing = ignoredTests.filter((testName) => !covered.has(testName));
      if (missing.length) {
        throw new Error(
          `${packageKey(pkg)} test target ${target.name} has lane:e2e-system tests without `
            + `Bazel-native coverage: ${missing.join(", ")}`,
        );
      }
    }
  }
}

assertNativeE2eSystemCoverage();

let staleFileCount = 0;

function writeGenerated(path, contents) {
  contents = contents.replace(/\n+$/u, "") + "\n";
  if (!checkOnly) {
    writeFileSync(path, contents);
    return;
  }
  const existing = existsSync(path) ? readFileSync(path, "utf8") : null;
  if (existing !== contents) {
    staleFileCount += 1;
    console.error(`stale generated Bazel file: ${relative(root, path)}`);
  }
}

function ensureGeneratedBlock(path, marker, block) {
  block = block.replace(/\n+$/u, "") + "\n";
  const existing = existsSync(path) ? readFileSync(path, "utf8") : "";
  if (existing.includes(marker)) return;
  if (checkOnly) {
    staleFileCount += 1;
    console.error(`stale generated Bazel file: ${relative(root, path)}`);
    return;
  }
  const separator = existing.endsWith("\n") ? "\n" : "\n\n";
  writeFileSync(path, `${existing}${separator}${block}`);
}

function needsWorkspaceRunfiles(target) {
  const source = readRustSource(target.src_path);
  return [
    "workspace_root",
    "rev-parse",
    ".github/",
    "tests/fixtures",
    "scan_for_manual_input_schema_literals",
    "meerkat-runtime/",
    "meerkat-machine-schema/",
    "meerkat-core/",
    "target-codex",
  ].some((needle) => source.includes(needle));
}

function needsPackageRunfiles(target) {
  const source = readRustSource(target.src_path);
  return [
    "CARGO_MANIFEST_DIR",
    "WORKSPACE_ROOT",
    "workspace_root",
    "rev-parse",
    "read_to_string",
    "read_dir",
    "tokio::fs::read",
    "std::fs::read",
    "fs::read",
    "SKILL.md",
    "AGENTS.md",
    "Cargo.toml",
    "tests/fixtures",
    ".github/",
    "scripts/",
    "docs/",
    "target-codex",
    "walk_rust_sources",
    "scan_for_manual_input_schema_literals",
  ].some((needle) => source.includes(needle));
}

const PATH_INCLUDED_MODULE = /#\[path\s*=\s*"([^"]+)"\]\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+\w+\s*;/g;

// Source text of a target's crate root plus the shared fixture modules it
// includes through explicit `#[path = "..."]` attributes, so runfile needs
// that live in a shared module still reach the including target's `data`.
// Plain `mod name;` modules are not followed: they are package-local by
// construction and the crate root already names their runfile needs.
function targetScanSource(target) {
  const rootSource = readRustSource(target.src_path);
  const sources = [rootSource];
  for (const match of rootSource.matchAll(PATH_INCLUDED_MODULE)) {
    const included = resolve(dirname(target.src_path), match[1]);
    if (existsSync(included)) sources.push(readRustSource(included));
  }
  return sources.join("\n");
}

// Every source file of a library crate. A unit test compiles the whole
// crate, so a `#[cfg(test)]` module anywhere in `src/**` (meerkat-store's
// sqlite_store tests copy meerkat-runtime's released-corpus fixture) can name
// runfiles the crate root never mentions; the crate root alone missed them on
// the first real unit lane.
function crateScanSource(target, packageRoot) {
  const sources = [targetScanSource(target)];
  for (const file of rustSourceFiles(packageRoot, false)) {
    if (file === target.src_path) continue;
    sources.push(readRustSource(file));
  }
  return sources.join("\n");
}

function workspaceDataLabels(target, source = targetScanSource(target)) {
  const labels = new Set();
  if (
    source.includes("workspace_root") ||
    source.includes("rev-parse") ||
    // scripts/repo-cargo exports this for every Cargo run; a test that reads
    // it falls back to a cwd holding the root Cargo.toml when it is unset,
    // which is the runfiles root once workspace_metadata is in its data.
    source.includes("MEERKAT_WORKSPACE_ROOT")
  ) {
    labels.add("//:workspace_metadata");
    labels.add("//:workspace_cargo_manifests");
  }
  if (source.includes(".github/")) {
    labels.add("//:github_workflows");
  }
  // A comment that mentions a script is not a read of it.
  if (namesRepoScripts(source)) {
    labels.add("//:repo_governance_files");
  }
  if (source.includes('"clippy.toml"')) {
    labels.add("//:clippy_config");
  }
  // ci/ holds the product list, the release-candidate declaration and the CI
  // tables. The readers inventory's guard does not scan for it (ROOT_DIRS of
  // scripts/ci-non-rust-readers-guard.mjs has no "ci"), so a test that names
  // a path under it is found here.
  if (source.includes('"ci/')) {
    labels.add(rootReaderDirLabel("ci/"));
  }
  if (source.includes("tools/buildbuddy/")) {
    labels.add("//tools/buildbuddy:lane_scripts");
  }
  if (source.includes("tests/live_smoke/browser")) {
    labels.add("//:live_smoke_browser_fixtures");
  }
  if (source.includes("tests/fixtures")) {
    labels.add("//:test_fixtures");
    labels.add("//tests/fixtures/machine-dsl-tests:package_runfiles");
    labels.add("//tests/fixtures/mcp-test-server:package_runfiles");
    labels.add("//tests/fixtures/surface-build-fixtures:package_runfiles");
  }
  // A test that scans the workspace's Rust sources (the process launch site
  // inventory) reads every package's sources: the root glob cannot see
  // inside a Bazel package.
  if (target.name === "protocol_codegen_drift" || source.includes("walk_rust_sources(&root)")) {
    for (const label of packageRunfileLabels) labels.add(label);
  }
  if (source.includes("scan_for_manual_input_schema_literals")) {
    labels.add("//:workspace_rust_sources");
  }
  for (const pkg of localPackages.values()) {
    const dir = relative(root, packageDir(pkg));
    // Every needle below contains the directory itself.
    if (!dir || !source.includes(dir)) continue;
    const quotedDir = source.includes(q(dir)) || source.includes(`'${dir}'`) || source.includes(`\`${dir}\``);
    const pathLikeDir =
      source.includes(`${dir}/`) ||
      source.includes(`./${dir}`) ||
      source.includes(`join(${q(dir)})`);
    if (source.includes("Cargo.toml") && (quotedDir || pathLikeDir)) {
      labels.add(`//${dir}:cargo_manifest`);
    }
    if (pathLikeDir) {
      labels.add(`//${dir}:package_runfiles`);
    }
  }
  return [...labels].sort();
}

function rustSourceFiles(packageRoot, includeTests) {
  const roots = [resolve(packageRoot, "src")];
  if (includeTests) roots.push(resolve(packageRoot, "tests"));
  const files = [];
  for (const start of roots) {
    try {
      const stack = [start];
      while (stack.length) {
        const current = stack.pop();
        const stat = statSync(current);
        if (stat.isDirectory()) {
          for (const entry of readdirSync(current)) stack.push(resolve(current, entry));
        } else if (current.endsWith(".rs")) {
          files.push(current);
        }
      }
    } catch {
      // Not every package has every source root.
    }
  }
  return files.sort();
}

const localPackageRoots = [...localPackages.values()]
  .map((pkg) => ({ pkg, root: packageDir(pkg) }))
  .sort((a, b) => b.root.length - a.root.length);

function pathIsWithin(path, directory) {
  return path === directory || path.startsWith(`${directory}${sep}`);
}

function localPackageOwningSource(path) {
  return localPackageRoots.find((candidate) => pathIsWithin(path, candidate.root))?.pkg ?? null;
}

function externalTestSourceLabel(path) {
  const owner = localPackageOwningSource(path);
  if (owner) {
    const ownerRoot = packageDir(owner);
    const source = relative(ownerRoot, path).replaceAll("\\", "/");
    return `//${relative(root, ownerRoot).replaceAll("\\", "/")}:${source}`;
  }

  const workspacePath = relative(root, path).replaceAll("\\", "/");
  if (workspacePath === "tests/fixtures/live_smoke/support.rs") {
    return "//:live_smoke_support";
  }
  throw new Error(`test source ${workspacePath} is outside its Cargo package without a Bazel input owner`);
}

function testSourceInputs(target, pkg, packageRoot) {
  const paths = [];
  const compileDataLabels = new Set();
  for (const path of sharedTestSourcePaths(target, pkg)) {
    const absolute = resolve(root, path);
    if (pathIsWithin(absolute, packageRoot)) {
      paths.push(relative(packageRoot, absolute).replaceAll("\\", "/"));
    } else {
      compileDataLabels.add(externalTestSourceLabel(absolute));
    }
  }
  return {
    compileDataLabels: [...compileDataLabels].sort(),
    paths: paths.sort(),
  };
}

const externalTestSourcesByOwner = new Map();
function registerExternalInput(owner, consumer, absolute) {
  let entry = externalTestSourcesByOwner.get(owner.id);
  if (!entry) {
    entry = { paths: new Set(), visibility: new Set() };
    externalTestSourcesByOwner.set(owner.id, entry);
  }
  entry.paths.add(relative(packageDir(owner), absolute).replaceAll("\\", "/"));
  entry.visibility.add(`//${packageDirForKey(packageKey(consumer))}:__pkg__`);
}
const includeMacroRe = /\binclude_(?:str|bytes)!\(\s*"([^"]+)"\s*\)|\binclude!\(\s*"([^"]+)"\s*\)/g;
for (const consumer of localPackages.values()) {
  const consumerRoot = packageDir(consumer);
  for (const target of consumer.targets) {
    if (!target.kind.includes("test")) continue;
    for (const path of sharedTestSourcePaths(target, consumer)) {
      const absolute = resolve(root, path);
      if (pathIsWithin(absolute, consumerRoot)) continue;
      const owner = localPackageOwningSource(absolute);
      if (!owner) continue;
      registerExternalInput(owner, consumer, absolute);
    }
  }
  // A crate that include_str!/include_bytes! a file of another workspace
  // member (meerkat-contracts embeds meerkat-core's tool-policy fixtures)
  // needs that member to export the file: Bazel sandboxes each package.
  const sourceFiles = new Set([
    ...consumer.targets.map((target) => target.src_path),
    ...rustSourceFiles(consumerRoot, true),
  ]);
  for (const sourceFile of sourceFiles) {
    const source = readRustSource(sourceFile);
    for (const match of source.matchAll(includeMacroRe)) {
      const includePath = match[1] ?? match[2];
      if (!includePath) continue;
      const absolute = resolve(dirname(sourceFile), includePath);
      if (!existsSync(absolute) || pathIsWithin(absolute, consumerRoot)) continue;
      const owner = localPackageOwningSource(absolute);
      if (!owner || owner.id === consumer.id) continue;
      registerExternalInput(owner, consumer, absolute);
    }
  }
}

// Files of the root Bazel package that a crate reaches through an include
// macro (meerkat-cli's help contract embeds docs/**). The root BUILD exports
// them so the including target can name them in compile_data.
const rootIncludedFiles = new Set();

function bazelPackageDirOwning(absolute) {
  let dir = dirname(absolute);
  while (dir.startsWith(root) && dir !== root) {
    // On case-insensitive volumes a Rust module directory named build
    // also matches BUILD. Only a file can define a Bazel package.
    if (
      statSync(resolve(dir, "BUILD.bazel"), { throwIfNoEntry: false })?.isFile() ||
      statSync(resolve(dir, "BUILD"), { throwIfNoEntry: false })?.isFile()
    ) return dir;
    dir = dirname(dir);
  }
  return root;
}

// The paths a Rust source's include!/include_str!/include_bytes! name, in
// order, read once per file.
const INCLUDE_MACRO = /\binclude_(?:str|bytes)!\(\s*"([^"]+)"\s*\)|\binclude!\(\s*"([^"]+)"\s*\)/g;
const includedPathsCache = new Map();
function includedPaths(sourceFile) {
  let paths = includedPathsCache.get(sourceFile);
  if (paths === undefined) {
    paths = [...readRustSource(sourceFile).matchAll(INCLUDE_MACRO)].map((match) => match[1] ?? match[2]);
    includedPathsCache.set(sourceFile, paths);
  }
  return paths;
}

function compileData(target, packageRoot, includeTests) {
  const paths = new Set(["Cargo.toml"]);
  const labels = new Set();
  const sourceFiles = new Set([target.src_path, ...rustSourceFiles(packageRoot, includeTests)]);
  const embeddedHelpSkillRoots = [
    resolve(root, ".claude/skills/meerkat-cli-reference"),
    resolve(root, ".claude/skills/meerkat-platform"),
  ];
  for (const sourceFile of sourceFiles) {
    const source = readRustSource(sourceFile);
    for (const includePath of includedPaths(sourceFile)) {
      if (!includePath) continue;
      const absolute = resolve(dirname(sourceFile), includePath);
      // Doc comments and test fixtures may contain include!("...") text
      // naming files that do not exist (e.g. the ambient-gate's bypass
      // fixtures); compile_data labels must be real files.
      if (!existsSync(absolute)) continue;
      if (absolute.startsWith(`${packageRoot}/`)) {
        const rel = relative(packageRoot, absolute);
        if (rel && !rel.startsWith("..")) paths.add(rel);
      } else if (
        embeddedHelpSkillRoots.some(
          (skillRoot) => absolute === skillRoot || absolute.startsWith(`${skillRoot}/`),
        )
      ) {
        labels.add("//:meerkat_platform_skill_files");
      } else if (
        target.name === "runtime_schema_parity" &&
        absolute.startsWith(`${root}/crates/meerkat-machine-kernels/src/generated/`)
      ) {
        const rel = relative(resolve(root, "crates/meerkat-machine-kernels"), absolute).replaceAll("\\", "/");
        labels.add(`//crates/meerkat-machine-kernels:${rel}`);
      } else {
        // Cross-package include: the owner exports the file (see the
        // externalTestSourcesByOwner pre-pass) and this target names it.
        const owner = localPackageOwningSource(absolute);
        if (owner) {
          const rel = relative(packageDir(owner), absolute).replaceAll("\\", "/");
          labels.add(`//${packageDirForKey(packageKey(owner))}:${rel}`);
        } else if (absolute.startsWith(`${root}/`)) {
          // Not a workspace member's file. If the root package owns it, the
          // root BUILD exports it; a file under some other BUILD has no owner
          // on this path and must fail generation instead of rustc on the
          // executor ("couldn't read ..." was the first real Prebuild lane's
          // second failure, for docs/** in meerkat-cli's help contract test).
          const bazelPackage = bazelPackageDirOwning(absolute);
          if (bazelPackage !== root) {
            throw new Error(
              `${relative(root, sourceFile)} includes ${relative(root, absolute)}, owned by Bazel package //${relative(root, bazelPackage)} which does not export it`,
            );
          }
          const rel = relative(root, absolute).replaceAll("\\", "/");
          rootIncludedFiles.add(rel);
          labels.add(`//:${rel}`);
        }
      }
    }
    if (source.includes("../../../tests/fixtures/live_smoke/support.rs")) {
      labels.add("//:live_smoke_support");
    }
  }
  return {
    labels: [...labels].sort(),
    paths: [...paths].sort(),
  };
}

// Repository files a test reads at run time, by the readers inventory
// (scripts/ci-non-rust-readers.json; scripts/ci-non-rust-readers-guard.mjs
// regenerates it from the sources and fails on any difference). The scans of
// workspaceDataLabels and needsPackageRunfiles find a test's runfiles by
// needles in its source text, and a test that spells a path another way gets
// no runfile: tests written while no Bazel lane ran read ci/products.json,
// .github/actions/**, another crate's sources and artifacts/schemas without
// one. The inventory names every repository path a Rust target reads outside
// its own crate, so a test target takes the labels of its rows as well.
const nonRustReaderPaths = new Map();
for (const entry of loadNonRustReaders().entries) {
  // A `package` row of a library is a read of its shipped code (a document
  // an include macro compiles in, which compileData() carries, or a path a
  // command walks when run for real); its unit tests read the `target` rows.
  if (entry.target === "lib" && entry.scope !== "target") continue;
  const key = `${entry.package}\u0000${entry.target}`;
  if (!nonRustReaderPaths.has(key)) nonRustReaderPaths.set(key, new Set());
  nonRustReaderPaths.get(key).add(entry.path);
}

// Bazel packages that are no workspace member and still own files a test
// reads: the label that carries each of their files.
const nonMemberPackageFileLabels = new Map([
  ["tools/buildbuddy", (file) => (file === "BUILD.bazel" ? "//tools/buildbuddy:build_file" : "//tools/buildbuddy:lane_scripts")],
]);

// Directories of the root package that a test reads whole: the root BUILD
// declares one filegroup for each (writeRootBuild).
const rootReaderDirs = new Map();
function rootReaderDirLabel(dir) {
  let name = rootReaderDirs.get(dir);
  if (!name) {
    name = `reader_dir_${dir.replace(/[^A-Za-z0-9]+/g, "_").replace(/^_+|_+$/g, "")}`;
    if ([...rootReaderDirs.values()].includes(name)) {
      throw new Error(`two reader directories map to the filegroup name ${name}; one is ${dir}`);
    }
    rootReaderDirs.set(dir, name);
  }
  return `//:${name}`;
}

// The data labels of a target's inventory rows. `targetKey` is the
// inventory's target name: `test:NAME` for an integration test, `lib` for
// the unit tests of the library.
function readerDataLabels(pkg, targetKey) {
  const labels = new Set();
  for (const path of nonRustReaderPaths.get(`${pkg.name}\u0000${targetKey}`) ?? []) {
    if (path === WHOLE_CHECKOUT) {
      labels.add("//:workspace_runfiles");
      continue;
    }
    const isDirectory = path.endsWith("/");
    const absolute = resolve(root, path);
    // A row whose path is gone names nothing to read; the guard fails on it.
    if (!existsSync(absolute)) continue;
    const bazelPackage = bazelPackageDirOwning(isDirectory ? resolve(absolute, "_") : absolute);
    if (bazelPackage === root) {
      if (isDirectory) {
        labels.add(rootReaderDirLabel(path));
      } else {
        rootIncludedFiles.add(path);
        labels.add(`//:${path}`);
      }
      continue;
    }
    const bazelPackageDir = relative(root, bazelPackage).replaceAll("\\", "/");
    const file = isDirectory ? "" : relative(bazelPackage, absolute).replaceAll("\\", "/");
    const nonMember = nonMemberPackageFileLabels.get(bazelPackageDir);
    if (nonMember) {
      labels.add(nonMember(file));
    } else if (memberPackageDirs.has(bazelPackageDir)) {
      labels.add(
        file === "BUILD.bazel" || file === "BUILD"
          ? `//${bazelPackageDir}:build_file`
          : `//${bazelPackageDir}:package_runfiles`,
      );
    } else {
      throw new Error(
        `${pkg.name} ${targetKey} reads ${path}, owned by Bazel package //${bazelPackageDir}, which has no label for it; add one to nonMemberPackageFileLabels`,
      );
    }
  }
  return [...labels].sort();
}

// The `live` tag marks tests that need a real provider (keys, network). Every
// Bazel CI lane filters it out; the live lanes name their targets
// explicitly. It is an explicit opt-in: a test is live when it requires the
// openai-live-e2e feature or is listed below. It used to be any target whose
// package, name or path contained "live", which hid 15 provider-free targets
// from every Bazel lane (GPT Live region tests, and "delivery" matching
// "live"); each of those passed with every provider key unset, an
// unreachable proxy and no --ignored (2026-10-01). A new real-provider test
// joins this list; one that is not listed runs in the Bazel lanes and fails
// there without keys, which is the visible failure mode.
const LIVE_PROVIDER_FEATURES = new Set(["openai-live-e2e"]);
const LIVE_PROVIDER_TESTS = new Set([
  "meerkat-cli:cli_mobpack_live_smoke",
  "meerkat-cli:live_smoke_cli",
  "meerkat-client:live_client_provider_matrix",
  "meerkat-gemini:live_video_uri_smoke",
  "meerkat-mcp-server:live_mcp_matrix",
  "meerkat-rest:live_continue_tmp",
  "meerkat-rest:live_rest_matrix",
  "meerkat-rest:live_rest_regression",
  "meerkat-rpc:live_rpc_regression",
  "meerkat-rpc:live_smoke_rpc",
  "meerkat:live_meerkat_regression",
  "meerkat:live_meerkat_user_flows",
  "meerkat:live_video_uri_surface_smoke",
  "tests/fixtures/surface-build-fixtures:live_roundtrip",
  "tests/integration:copilot_live_e2e",
  "tests/integration:e2e_live_lane",
  "tests/integration:live_mob_tools",
]);

function isLiveProviderTest(pkg, target) {
  return (
    LIVE_PROVIDER_TESTS.has(`${packageKey(pkg)}:${target.name}`) ||
    (target["required-features"] ?? []).some((feature) => LIVE_PROVIDER_FEATURES.has(feature))
  );
}

function testTags(pkg, target) {
  const named = testTagsFromName(pkg, target);
  if (isLiveProviderTest(pkg, target)) {
    return [...new Set([...named.filter((tag) => tag !== "fast"), "live"])].sort();
  }
  if (!named.includes("live")) return named;
  const kept = named.filter((tag) => tag !== "live");
  return kept.length ? kept : ["fast"];
}

function testTagsFromName(pkg, target) {
  const haystack = [
    packageKey(pkg),
    target.name,
    relative(root, target.src_path),
    ...(target["required-features"] ?? []),
  ].join(" ").toLowerCase();
  const tags = [];
  for (const tag of ["e2e", "system", "live", "integration", "trybuild", "snapshot", "fixture", "slow"]) {
    if (haystack.includes(tag)) tags.push(tag);
  }
  if (target["required-features"]?.length) tags.push("required-feature");
  if (!tags.length) tags.push("fast");
  if (packageKey(pkg) === "meerkat" && target.name === "agent_builder_policy_canary") {
    tags.push("unit");
  }
  return [...new Set(tags)].sort();
}

// The product crates' files ride along too: no Bazel rule builds them, but
// the cargo-equivalent lanes run Cargo in the workspace copy, and Cargo reads
// every workspace member (a member glob such as meta/crates/* that matches
// nothing fails the whole workspace).
// The directories of the workspace's member packages: each is a Bazel
// package that declares `package_runfiles` and `build_file`.
const memberPackageDirs = new Set(
  [...localPackages.values(), ...inTreePathPackages, ...productPackages]
    .map((pkg) => relative(root, packageDir(pkg)).replaceAll("\\", "/"))
    .filter((dir) => dir !== ""),
);

const packageRunfileLabels = [
  ...new Set(
    [...localPackages.values(), ...inTreePathPackages, ...productPackages]
      .map((pkg) => relative(root, packageDir(pkg)))
      .filter((dir) => dir !== "")
      .map((dir) => `//${dir}:package_runfiles`),
  ),
].sort();

// The workspace runfiles the cargo-equivalent lanes copy must carry every
// package's BUILD.bazel and the tools/buildbuddy scripts too: the root glob
// cannot see inside Bazel packages and excludes BUILD files, but the xtask
// static-lane tests and the facade policy canary read
// `<crate>/BUILD.bazel`, `tools/buildbuddy/BUILD.bazel` and
// `tools/buildbuddy/*_lane_test.sh` through the workspace root (release
// lane 35928492478 failed on exactly those reads). Each generated package
// exports its BUILD file as `:build_file`; tools/buildbuddy declares its own.
const workspaceBuildFileLabels = [
  ...new Set(
    [...localPackages.values(), ...inTreePathPackages, ...productPackages]
      .map((pkg) => relative(root, packageDir(pkg)))
      .filter((dir) => dir !== "")
      .map((dir) => `//${dir}:build_file`),
  ),
  "//tools/buildbuddy:build_file",
  "//tools/buildbuddy:lane_scripts",
].sort();

// The root Cargo.toml `[workspace.lints]` table as rustc lint flags, in
// Cargo's order (lower `priority` first, so later flags override). Cargo
// passes exactly these to rustc for every member that declares
// `[lints] workspace = true`; rules_rust never reads the table, so the Bazel
// clippy lanes used to judge `-Dwarnings` alone: laxer than `make lint` (no
// `pedantic`, no `unwrap_used = deny`) and stricter at once (the allows were
// ignored; the first real lane failed on `large_enum_variant`). Plain rustc
// accepts `clippy::` tool lints silently, so the same flags ride on builds
// too, as they do under Cargo.
//
// Not forwarded, and named in the generated file: the `cargo` lint group
// (its lints call `cargo metadata`, absent inside a Bazel action) and rust
// lints carrying extra configuration such as `check-cfg` (the Bazel build
// declares its cfgs itself).
const LINT_LEVEL_FLAGS = { allow: "A", warn: "W", deny: "D", forbid: "F" };
const LINT_SIMPLE = /^([A-Za-z0-9_]+)\s*=\s*"(allow|warn|deny|forbid)"\s*$/;
const LINT_TABLE =
  /^([A-Za-z0-9_]+)\s*=\s*\{\s*level\s*=\s*"(allow|warn|deny|forbid)"(?:\s*,\s*priority\s*=\s*(-?\d+))?\s*(?:,\s*(.*?))?\s*\}\s*$/;

function parseWorkspaceLintTable(cargoTomlLines, header) {
  const entries = [];
  let inTable = false;
  for (const raw of cargoTomlLines) {
    const line = raw.split("#", 1)[0].trimEnd();
    if (!line.trim()) continue;
    if (line.startsWith("[")) {
      inTable = line.trim() === header;
      continue;
    }
    if (!inTable) continue;
    const simple = line.match(LINT_SIMPLE);
    if (simple) {
      entries.push({ priority: 0, name: simple[1], level: simple[2], extra: null });
      continue;
    }
    const table = line.match(LINT_TABLE);
    if (table) {
      entries.push({
        priority: table[3] === undefined ? 0 : Number(table[3]),
        name: table[1],
        level: table[2],
        extra: table[4] || null,
      });
      continue;
    }
    throw new Error(`cannot parse ${header} entry in Cargo.toml: ${line}`);
  }
  return entries.sort((a, b) => a.priority - b.priority);
}

function workspaceLintRustcFlags() {
  const lines = readFileSync(resolve(root, "Cargo.toml"), "utf8").split(/\r?\n/);
  const flags = [];
  const skipped = [];
  for (const entry of parseWorkspaceLintTable(lines, "[workspace.lints.rust]")) {
    if (entry.extra) {
      skipped.push(`rust lint ${entry.name} (carries ${entry.extra.split("=")[0].trim()})`);
      continue;
    }
    flags.push(`-${LINT_LEVEL_FLAGS[entry.level]}${entry.name}`);
  }
  for (const entry of parseWorkspaceLintTable(lines, "[workspace.lints.clippy]")) {
    if (entry.name === "cargo") {
      skipped.push("clippy::cargo group (needs `cargo metadata`, absent under Bazel)");
      continue;
    }
    if (entry.extra) throw new Error(`unsupported clippy lint options on ${entry.name}: ${entry.extra}`);
    flags.push(`-${LINT_LEVEL_FLAGS[entry.level]}clippy::${entry.name}`);
  }
  if (!flags.length) throw new Error("Cargo.toml [workspace.lints] produced no lint flags");
  return { flags, skipped };
}

// Cargo's unit and integration lanes run under nextest: one process per test.
// A Bazel rust_test runs a whole binary in one process on every core, and
// the first real unit lane failed dozens of tests on state that is
// process-global by design (inproc participant names, the realtime open
// projection memory budget, observability counters). Running each binary
// single-threaded is the nearest libtest equivalent of that isolation; the
// binaries still run in parallel with each other on the executors.
const SINGLE_THREADED_TEST_ENV = [`        "RUST_TEST_THREADS": "1",`];
// The test-thread stack: the workspace floor of .cargo/config.toml
// (RUST_MIN_STACK), and more for the unit tests of a package whose feature
// union here needs it. The facade's union carries the GPT Live features, and
// 22 of its GPT Live tests overflow 8 MiB in a debug build and pass at
// 32 MiB: GPT_LIVE_TEST_STACK of scripts/ci-cargo-lanes.mjs, under which the
// Cargo suites that compile those features run (and `make test-all`).
const WORKSPACE_TEST_STACK_BYTES = 8 * 1024 * 1024;
const UNIT_TEST_STACK_BYTES = new Map([["meerkat", 32 * 1024 * 1024]]);
// Unit binaries with hundreds of tokio tests, measured serially, and
// meerkat-machine-codegen's, whose tests render whole TLA models one after
// another (612 s on an n2d-standard-64 executor on 2026-12-07).
const LARGE_UNIT_TEST_PACKAGES = new Set([
  "meerkat",
  "meerkat-core",
  "meerkat-live",
  "meerkat-machine-codegen",
  "meerkat-mcp-server",
  "meerkat-mob",
  "meerkat-mob-mcp",
  "meerkat-rest",
  "meerkat-rpc",
  "meerkat-runtime",
  "xtask",
]);
// The time budgets of the single-threaded native tests. A size's own timeout
// ("medium" 300 s, "large" 900 s) fitted smaller binaries. On 2026-12-07, on
// n2d-standard-64 executors, seven targets ran past it: the unit tests of
// meerkat-runtime (3,880 tests; 874 s on a 192-core host) and of meerkat-mob
// and the facade's policy canary past 900 s, and meerkat's job_composition,
// meerkat-mob-mcp's delegate_owns_its_wait (393 s), meerkat-machine-codegen's
// unit tests and its render_contracts past 300 s; the unit tests of meerkat
// and xtask took 754 s and 743 s. A timeout only bounds a hang, and a budget
// that a test outgrows by a few rows fails the lane for no defect. So a fast
// test takes the timeout one class above its size, and the large unit
// binaries, with the tests named where their size is set, the class above
// that; the size stays the test's resource class.
const FAST_TEST_TIMEOUT = "long";
const LARGE_TEST_TIMEOUT = "eternal";

// Shards of the test targets that run for minutes on their one test thread.
// A shard is a run of the same binary over every Nth test of its listing
// (tools/bazel/test_launcher.sh), on an executor of its own, so the target's
// wall time is its slowest shard's and no test runs twice. The counts aim at
// shards of three to five minutes from each target's whole time on
// n2d-standard-64 executors on 2026-12-07 (seconds, the sum of its shards):
// unit tests of meerkat-mob 1,892 (5,337 tests), meerkat-runtime 1,483
// (3,880), meerkat 755, xtask 730, meerkat-machine-codegen 602, meerkat-rpc
// 409, meerkat-mob-mcp 295; the facade's policy canary 1,038 (two of its
// three nested Cargo builds take 480 each, and neighbours in the listing go
// to different shards) and job_composition 684; meerkat-machine-codegen's
// render_contracts 607; meerkat-mob-mcp's delegate_owns_its_wait 394;
// meerkat-mob's long_run_conformance 396 (nine tests); xtask's
// machines_contracts 700, measured beside the TLC rows. Every count is a
// prime: families of tests named alike repeat with a period, and six shards
// gathered the slow member of meerkat-runtime's families of three on two of
// them (526 s and 429 s against 84 s). A target that one test dominates
// gains nothing from shards and has none (xtask's rmat_strict, 391 s).
const UNIT_TEST_SHARDS = new Map([
  ["meerkat", 5],
  ["meerkat-machine-codegen", 5],
  ["meerkat-mob", 7],
  ["meerkat-mob-mcp", 2],
  ["meerkat-rpc", 3],
  ["meerkat-runtime", 7],
  ["xtask", 5],
]);
const INTEGRATION_TEST_SHARDS = new Map([
  ["meerkat:agent_builder_policy_canary", 5],
  ["meerkat:job_composition", 5],
  ["meerkat-machine-codegen:render_contracts", 5],
  ["meerkat-mob:long_run_conformance", 3],
  ["meerkat-mob-mcp:delegate_owns_its_wait", 2],
  ["xtask:machines_contracts", 5],
]);

// Modules of a unit test binary that run as a test target of their own, on
// that same binary (no second compile): the unit target skips them, so each
// gets its own test budget. The facade's host store fence rows run on real
// time, their store fence gaps and dispatch waits at the host store
// contract's floors, so with the rest of the facade's unit tests run
// single-threaded they would leave the unit target too little of its 900 s.
// meerkat-mob's failed-cleanup rows need a process of their own for another
// reason: they find the spawn they hold back in a registry of the whole
// process (SPAWN_PROVISIONED_COMPLETIONS_HELD), which holds the sessions of
// every earlier test of the binary too. nextest gives each test a process;
// after the other unit tests, in one process, the cancelled-respawn row took
// an earlier test's session for its own and failed ("a Stop whose pending
// spawn cleanup did not settle does not answer Ok", 2026-12-07).
// `filter` is the libtest filter both targets pass: the module's path.
const UNIT_TEST_MODULE_TARGETS = new Map([
  [
    "meerkat",
    [
      {
        name: "meerkat_host_store_fence_unit_test",
        filter: "service_factory::host_store_fence_tests::",
      },
    ],
  ],
  [
    "meerkat-mob",
    [
      {
        name: "meerkat_mob_failed_cleanup_unit_test",
        filter: "runtime::tests::member_wake_rows::socket_listener_rows::failed_cleanup_rows::",
      },
    ],
  ],
]);
// Runs a unit test binary under the libtest arguments it is given.
const UNIT_TEST_MODULE_RUNNER = "//tools/bazel:run_rust_test_module.sh";

const WORKSPACE_LINTS_BZL = "tools/bazel/workspace_lints.bzl";
const WORKSPACE_LINTS_LOAD = `load("//tools/bazel:workspace_lints.bzl", "WORKSPACE_LINT_RUSTC_FLAGS")`;

function writeWorkspaceLintsBzl() {
  const { flags, skipped } = workspaceLintRustcFlags();
  writeGenerated(
    resolve(root, WORKSPACE_LINTS_BZL),
    [
      `"""Root Cargo.toml [workspace.lints] as rustc flags. Generated by`,
      `scripts/generate-bazel-rust-builds.mjs; do not edit."""`,
      ``,
      ...skipped.map((entry) => `# Not forwarded: ${entry}.`),
      `WORKSPACE_LINT_RUSTC_FLAGS = ${listExpr(flags)}`,
      ``,
    ].join("\n"),
  );
}

// Whether a member declares `[lints] workspace = true`; only those members
// get the workspace lint flags, exactly as under Cargo. tests/integration and
// meerkat-live declare no `[lints]` and are linted at default levels.
function packageInheritsWorkspaceLints(pkg) {
  const manifest = readFileSync(pkg.manifest_path, "utf8").split(/\r?\n/);
  let inLints = false;
  for (const raw of manifest) {
    const line = raw.split("#", 1)[0].trim();
    if (!line) continue;
    if (line.startsWith("[")) {
      inLints = line === "[lints]";
      continue;
    }
    if (inLints && /^workspace\s*=\s*true$/.test(line)) return true;
  }
  return false;
}

const RUST_RULE_HEAD = /^rust_[a-z_]+\($/m;

function withWorkspaceLintFlags(rule) {
  if (!RUST_RULE_HEAD.test(rule.split("\n", 1)[0])) return rule;
  if (rule.includes("\n    rustc_flags = ")) {
    return rule.replace("\n    rustc_flags = ", "\n    rustc_flags = WORKSPACE_LINT_RUSTC_FLAGS + ");
  }
  const editionLine = '\n    edition = "2024",';
  if (!rule.includes(editionLine)) {
    throw new Error(`rust rule without an edition line cannot take workspace lint flags:\n${rule}`);
  }
  return rule.replace(editionLine, `${editionLine}\n    rustc_flags = WORKSPACE_LINT_RUSTC_FLAGS,`);
}

function writeRootBuild(fastTestLabels, e2eSystemTestLabels, surfaceFeatureMatrixLabels) {
  const lines = [
    `load("@rules_shell//shell:sh_binary.bzl", "sh_binary")`,
    `load("@rules_shell//shell:sh_test.bzl", "sh_test")`,
    ``,
    `# Root package marker for Bazel module extension labels.`,
    ``,
    `filegroup(`,
    `    name = "workspace_metadata",`,
    `    srcs = [`,
    `        "Cargo.lock",`,
    `        "Cargo.toml",`,
    `        "MODULE.bazel",`,
    `        "MODULE.bazel.lock",`,
    `    ],`,
    `    visibility = ["//visibility:public"],`,
    `)`,
    ``,
    `filegroup(`,
    `    name = "workspace_cargo_manifests",`,
    `    srcs = glob(["Cargo.toml", "*/Cargo.toml", "*/*/Cargo.toml", "*/*/*/Cargo.toml"], allow_empty = True),`,
    `    visibility = ["//visibility:public"],`,
    `)`,
    ``,
    `filegroup(`,
    `    name = "github_workflows",`,
    `    srcs = glob([".github/workflows/*"], allow_empty = True),`,
    `    visibility = ["//visibility:public"],`,
    `)`,
    ``,
    `filegroup(`,
    `    name = "workspace_rust_sources",`,
    `    srcs = glob(`,
    `        ["**/*.rs"],`,
    `        exclude = [`,
    `            ".git/**",`,
    `            "bazel-*",`,
    `            "bazel-*/**",`,
    `            "target/**",`,
    `        ],`,
    `        allow_empty = True,`,
    `    ),`,
    `    visibility = ["//visibility:public"],`,
    `)`,
    ``,
    `filegroup(`,
    `    name = "live_smoke_support",`,
    `    srcs = ["tests/fixtures/live_smoke/support.rs"],`,
    `    visibility = ["//visibility:public"],`,
    `)`,
    ``,
    `filegroup(`,
    `    name = "test_fixtures",`,
    `    srcs = glob(`,
    `        ["tests/fixtures/**"],`,
    `        exclude = [`,
    `            "tests/fixtures/**/BUILD",`,
    `            "tests/fixtures/**/BUILD.bazel",`,
    `        ],`,
    `        allow_empty = True,`,
    `    ),`,
    `    visibility = ["//visibility:public"],`,
    `)`,
    ``,
    `# Committed browser-peer voice fixtures and their manifest, for tests that`,
    `# read them (tests/live_smoke/browser is not a Bazel package).`,
    `filegroup(`,
    `    name = "live_smoke_browser_fixtures",`,
    `    srcs = glob(["tests/live_smoke/browser/fixtures/**"]),`,
    `    visibility = ["//visibility:public"],`,
    `)`,
    ``,
    `filegroup(`,
    `    name = "meerkat_platform_skill_files",`,
    `    srcs = [`,
    `        ".claude/skills/meerkat-cli-reference/SKILL.md",`,
    `        ".claude/skills/meerkat-platform/SKILL.md",`,
    `        ".claude/skills/meerkat-platform/references/api_reference.md",`,
    `        ".claude/skills/meerkat-platform/references/hooks_models_hooks.md",`,
    `        ".claude/skills/meerkat-platform/references/hooks_models_model_operations.md",`,
    `        ".claude/skills/meerkat-platform/references/hooks_models_turn_control.md",`,
    `        ".claude/skills/meerkat-platform/references/live_comms_mobs_comms.md",`,
    `        ".claude/skills/meerkat-platform/references/live_comms_mobs_live.md",`,
    `        ".claude/skills/meerkat-platform/references/live_comms_mobs_mobs.md",`,
    `        ".claude/skills/meerkat-platform/references/mcp_tools_skills_mcp.md",`,
    `        ".claude/skills/meerkat-platform/references/mcp_tools_skills_skills.md",`,
    `        ".claude/skills/meerkat-platform/references/mcp_tools_skills_tools.md",`,
    `        ".claude/skills/meerkat-platform/references/migration_0_5.md",`,
    `        ".claude/skills/meerkat-platform/references/migration_0_9.md",`,
    `        ".claude/skills/meerkat-platform/references/mobs.md",`,
    `        ".claude/skills/meerkat-platform/references/providers_and_auth_credentials.md",`,
    `        ".claude/skills/meerkat-platform/references/providers_and_auth_models.md",`,
    `        ".claude/skills/meerkat-platform/references/security.md",`,
    `        ".claude/skills/meerkat-platform/references/security_governance.md",`,
    `        ".claude/skills/meerkat-platform/references/sessions_runtime_surfaces_api_changes.md",`,
    `        ".claude/skills/meerkat-platform/references/sessions_runtime_surfaces_sessions.md",`,
    `        ".claude/skills/meerkat-platform/references/sessions_runtime_surfaces_storage_config.md",`,
    `    ],`,
    `    visibility = ["//visibility:public"],`,
    `)`,
    ``,
    ...(rootIncludedFiles.size
      ? [
          `# Root-package files that crates embed through include macros (see`,
          `# compileData() in scripts/generate-bazel-rust-builds.mjs) or that a`,
          `# test reads (readerDataLabels(), from scripts/ci-non-rust-readers.json).`,
          `exports_files(`,
          `    [`,
          ...[...rootIncludedFiles].sort().map((file) => `        ${q(file)},`),
          `    ],`,
          `    visibility = ["//visibility:public"],`,
          `)`,
          ``,
        ]
      : []),
    ...(rootReaderDirs.size
      ? [
          `# Directories of the root package that a test reads whole, by the`,
          `# readers inventory (scripts/ci-non-rust-readers.json).`,
          ...[...rootReaderDirs].sort(([a], [b]) => a.localeCompare(b)).flatMap(([dir, name]) => [
            `filegroup(`,
            `    name = ${q(name)},`,
            `    srcs = glob(`,
            `        [${q(`${dir}**`)}],`,
            `        exclude = [`,
            `            "**/node_modules/**",`,
            `            "**/*.log",`,
            `            "**/secrets.env",`,
            `            "**/*credential*.json",`,
            `            "**/*credentials*.json",`,
            `            "**/*service-account*.json",`,
            `            "**/*service_account*.json",`,
            `            "**/BUILD",`,
            `            "**/BUILD.bazel",`,
            `        ],`,
            `        allow_empty = True,`,
            `    ),`,
            `    visibility = ["//visibility:public"],`,
            `)`,
            ``,
          ]),
        ]
      : []),
    `filegroup(`,
    `    name = "repo_governance_files",`,
    `    srcs = glob(["Makefile", "scripts/*"], allow_empty = True),`,
    `    visibility = ["//visibility:public"],`,
    `)`,
    ``,
    `# The workspace Clippy configuration, for tests that read what it`,
    `# disallows (the process launch site inventory).`,
    `filegroup(`,
    `    name = "clippy_config",`,
    `    srcs = ["clippy.toml"],`,
    `    visibility = ["//visibility:public"],`,
    `)`,
    ``,
    `filegroup(`,
    `    name = "workspace_runfiles",`,
    `    srcs = ["BUILD.bazel"] + glob(`,
    `        [`,
    `            ".github/workflows/*",`,
    `            "**/*",`,
    `        ],`,
    `        exclude = [`,
    `            ".git/**",`,
    `            "bazel-*",`,
    `            "bazel-*/**",`,
    `            "**/node_modules/**",`,
    `            "target/**",`,
    `            # Stray logs (a CI step's tee) are never inputs: one growing`,
    `            # while Bazel hashes it fails the upload.`,
    `            "*.log",`,
    `            "**/*.log",`,
    `            "secrets.env",`,
    `            "**/secrets.env",`,
    `            "*credential*.json",`,
    `            "**/*credential*.json",`,
    `            "*credentials*.json",`,
    `            "**/*credentials*.json",`,
    `            "*service-account*.json",`,
    `            "**/*service-account*.json",`,
    `            "*service_account*.json",`,
    `            "**/*service_account*.json",`,
    `            "**/BUILD",`,
    `            "**/BUILD.bazel",`,
    `        ],`,
    `        allow_empty = True,`,
    `    ) + ${listExpr([...packageRunfileLabels, ...workspaceBuildFileLabels].sort(), 8)},`,
    `    visibility = ["//visibility:public"],`,
    `)`,
    ``,
    `sh_test(`,
    `    name = "bazel_path_patch_runfiles_test",`,
    `    srcs = ["scripts/buildbuddy-path-patch-runfiles-test"],`,
    `    data = [":workspace_runfiles"],`,
    `    size = "small",`,
    `    tags = ["buildbuddy", "fast"],`,
    `)`,
    ``,
    `# Browser tooling the web WASM runtime build needs. The builder runs the e2e`,
    `# remote wrapper in its builder mode, so the bundle is produced by exactly the`,
    `# toolchain setup the in-test materialization used.`,
    `E2E_WEB_WASM_BUNDLE_TOOLS = [`,
    `    "@node_darwin_arm64//:bin/node",`,
    `    "@node_darwin_arm64//:lib/node_modules/npm/bin/npm-cli.js",`,
    `    "@node_darwin_arm64//:lib/node_modules/npm/bin/npx-cli.js",`,
    `    "@node_linux_x86_64//:bin/node",`,
    `    "@node_linux_x86_64//:lib/node_modules/npm/bin/npm-cli.js",`,
    `    "@node_linux_x86_64//:lib/node_modules/npm/bin/npx-cli.js",`,
    `    "@wasm_pack_darwin_arm64//:wasm-pack",`,
    `    "@wasm_pack_linux_x86_64//:wasm-pack",`,
    `]`,
    ``,
    `sh_binary(`,
    `    name = "e2e_web_wasm_bundle_builder",`,
    `    srcs = ["scripts/buildbuddy-e2e-smoke-remote-test"],`,
    `    data = E2E_WEB_WASM_BUNDLE_TOOLS + [`,
    `        ":workspace_runfiles",`,
    `        "@node_darwin_arm64//:node",`,
    `        "@node_darwin_arm64//:npm_runtime",`,
    `        "@node_linux_x86_64//:node",`,
    `        "@node_linux_x86_64//:npm_runtime",`,
    `        "@rules_rust//rust/toolchain:current_cargo_files",`,
    `        "@rules_rust//rust/toolchain:current_rust_stdlib_files",`,
    `        "@rules_rust//rust/toolchain:current_rust_toolchain",`,
    `        "@rules_rust//rust/toolchain:current_rustc_files",`,
    `        "@rules_rust//rust/toolchain:current_rustc_lib_files",`,
    `        "@rust_std_wasm32_unknown_unknown_1_97_0//:rust_std",`,
    `    ],`,
    `)`,
    ``,
    `# The browser raw-session and mobpack scenarios serve the web WASM runtime.`,
    `# Building it is one action whose output those scenarios take as data: it runs`,
    `# once per invocation instead of once per test attempt, the remote cache serves`,
    `# it while its inputs (the workspace sources and toolchains) are unchanged, and`,
    `# any input change rebuilds it.`,
    `genrule(`,
    `    name = "e2e_web_wasm_bundle",`,
    `    outs = ["e2e_web_wasm_bundle.tar"],`,
    `    cmd = " ".join([`,
    `        "TEST_TMPDIR=$$(mktemp -d)",`,
    `        "RUNFILES_DIR=$$PWD/$(execpath :e2e_web_wasm_bundle_builder).runfiles",`,
    `        "MEERKAT_E2E_WEB_WASM_BUNDLE_OUT=$$PWD/$@",`,
    `        "MEERKAT_E2E_DARWIN_NODE_BIN=$(rootpath @node_darwin_arm64//:bin/node)",`,
    `        "MEERKAT_E2E_DARWIN_NPM_CLI=$(rootpath @node_darwin_arm64//:lib/node_modules/npm/bin/npm-cli.js)",`,
    `        "MEERKAT_E2E_DARWIN_NPX_CLI=$(rootpath @node_darwin_arm64//:lib/node_modules/npm/bin/npx-cli.js)",`,
    `        "MEERKAT_E2E_DARWIN_WASM_PACK_BIN=$(rootpath @wasm_pack_darwin_arm64//:wasm-pack)",`,
    `        "MEERKAT_E2E_LINUX_NODE_BIN=$(rootpath @node_linux_x86_64//:bin/node)",`,
    `        "MEERKAT_E2E_LINUX_NPM_CLI=$(rootpath @node_linux_x86_64//:lib/node_modules/npm/bin/npm-cli.js)",`,
    `        "MEERKAT_E2E_LINUX_NPX_CLI=$(rootpath @node_linux_x86_64//:lib/node_modules/npm/bin/npx-cli.js)",`,
    `        "MEERKAT_E2E_LINUX_WASM_PACK_BIN=$(rootpath @wasm_pack_linux_x86_64//:wasm-pack)",`,
    `        "$(execpath :e2e_web_wasm_bundle_builder)",`,
    `    ]),`,
    `    tags = [`,
    `        "buildbuddy",`,
    `        "requires-network",`,
    `    ],`,
    `    tools = [":e2e_web_wasm_bundle_builder"] + E2E_WEB_WASM_BUNDLE_TOOLS,`,
    `)`,
    ``,
    `# Scenarios whose specs declare the web SDK and WASM runtime setup`,
    `# (NodeSetup::WebRuntime in tests/integration/src/e2e_lanes.rs).`,
    `E2E_WEB_WASM_SCENARIOS = (45, 46, 47, 48)`,
    ``,
    `E2E_WEB_WASM_BUNDLE_DATA = [":e2e_web_wasm_bundle"]`,
    ``,
    `E2E_WEB_WASM_BUNDLE_ENV = {`,
    `    "MEERKAT_E2E_WEB_WASM_BUNDLE": "$(rootpath :e2e_web_wasm_bundle)",`,
    `}`,
    ``,
    `sh_test(`,
    `    name = "e2e_smoke_remote_test",`,
    `    srcs = ["scripts/buildbuddy-e2e-smoke-remote-test"],`,
    `    data = [`,
    `        ":workspace_runfiles",`,
    `        "@node_darwin_arm64//:bin/node",`,
    `        "@node_darwin_arm64//:lib/node_modules/npm/bin/npm-cli.js",`,
    `        "@node_darwin_arm64//:lib/node_modules/npm/bin/npx-cli.js",`,
    `        "@node_darwin_arm64//:node",`,
    `        "@node_darwin_arm64//:npm_runtime",`,
    `        "@node_linux_x86_64//:bin/node",`,
    `        "@node_linux_x86_64//:lib/node_modules/npm/bin/npm-cli.js",`,
    `        "@node_linux_x86_64//:lib/node_modules/npm/bin/npx-cli.js",`,
    `        "@node_linux_x86_64//:node",`,
    `        "@node_linux_x86_64//:npm_runtime",`,
    `        "@python_darwin_arm64//:python/bin/python3",`,
    `        "@python_darwin_arm64//:python",`,
    `        "@python_linux_x86_64//:python/bin/python3",`,
    `        "@python_linux_x86_64//:python",`,
    `        "@rules_rust//rust/toolchain:current_cargo_files",`,
    `        "@rules_rust//rust/toolchain:current_rust_stdlib_files",`,
    `        "@rules_rust//rust/toolchain:current_rust_toolchain",`,
    `        "@rules_rust//rust/toolchain:current_rustc_files",`,
    `        "@rules_rust//rust/toolchain:current_rustc_lib_files",`,
    `        "@rust_std_wasm32_unknown_unknown_1_97_0//:rust_std",`,
    `        "@wasm_pack_darwin_arm64//:wasm-pack",`,
    `        "@wasm_pack_linux_x86_64//:wasm-pack",`,
    `        "//crates/meerkat-cli:cli_mobpack_live_smoke_test",`,
    `        "//crates/meerkat-cli:live_smoke_cli_test",`,
    `        "//crates/meerkat-cli:rkat",`,
    `        "//crates/meerkat-comms:e2e_test",`,
    `        "//crates/meerkat-mcp-server:rkat_mcp_bin",`,
    `        "//crates/meerkat-mob:smoke_mob_flow_runtime_test",`,
    `        "//crates/meerkat-mob:smoke_mob_generated_image_comms_test",`,
    `        "//crates/meerkat-mob:smoke_mob_idle_burn_test",`,
    `        "//crates/meerkat-mob:smoke_mob_turn_latency_test",`,
    `        "//crates/meerkat-mob:smoke_mob_resume_test",`,
    `        "//crates/meerkat-rest:rkat_rest_bin",`,
    `        "//crates/meerkat-rpc:live_smoke_rpc_test",`,
    `        "//crates/meerkat-rpc:rkat_rpc_bin",`,
    `        "//tests/integration:e2e_artifacts_bin",`,
    `        "//tests/integration:e2e_smoke_lane_test",`,
    `        "//crates/meerkat-authorization:native_governed_loop_test",`,
    `        "//tests/integration:smoke_shared_realm_test",`,
    `        "//tests/integration:smoke_model_fallback_test",`,
    `    ] + E2E_WEB_WASM_BUNDLE_DATA,`,
    `    env = {`,
    `        "MEERKAT_E2E_ARTIFACTS_BIN": "$(rootpath //tests/integration:e2e_artifacts_bin)",`,
    `        "MEERKAT_E2E_DARWIN_NODE_BIN": "$(rootpath @node_darwin_arm64//:bin/node)",`,
    `        "MEERKAT_E2E_DARWIN_NPM_CLI": "$(rootpath @node_darwin_arm64//:lib/node_modules/npm/bin/npm-cli.js)",`,
    `        "MEERKAT_E2E_DARWIN_NPX_CLI": "$(rootpath @node_darwin_arm64//:lib/node_modules/npm/bin/npx-cli.js)",`,
    `        "MEERKAT_E2E_DARWIN_PYTHON_BIN": "$(rootpath @python_darwin_arm64//:python/bin/python3)",`,
    `        "MEERKAT_E2E_DARWIN_WASM_PACK_BIN": "$(rootpath @wasm_pack_darwin_arm64//:wasm-pack)",`,
    `        "MEERKAT_E2E_LINUX_NODE_BIN": "$(rootpath @node_linux_x86_64//:bin/node)",`,
    `        "MEERKAT_E2E_LINUX_NPM_CLI": "$(rootpath @node_linux_x86_64//:lib/node_modules/npm/bin/npm-cli.js)",`,
    `        "MEERKAT_E2E_LINUX_NPX_CLI": "$(rootpath @node_linux_x86_64//:lib/node_modules/npm/bin/npx-cli.js)",`,
    `        "MEERKAT_E2E_LINUX_PYTHON_BIN": "$(rootpath @python_linux_x86_64//:python/bin/python3)",`,
    `        "MEERKAT_E2E_LINUX_WASM_PACK_BIN": "$(rootpath @wasm_pack_linux_x86_64//:wasm-pack)",`,
    `    } | E2E_WEB_WASM_BUNDLE_ENV,`,
    `    size = "enormous",`,
    `    tags = [`,
    `        "buildbuddy",`,
    `        "e2e",`,
    `        "integration",`,
    `        "live",`,
    `    ],`,
    `    timeout = "eternal",`,
    `)`,
    ``,
    `E2E_SMOKE_REMOTE_DATA = [`,
    `    "//crates/meerkat-authorization:native_governed_loop_test",`,
    `    ":workspace_runfiles",`,
    `    "@node_darwin_arm64//:bin/node",`,
    `    "@node_darwin_arm64//:lib/node_modules/npm/bin/npm-cli.js",`,
    `    "@node_darwin_arm64//:lib/node_modules/npm/bin/npx-cli.js",`,
    `    "@node_darwin_arm64//:node",`,
    `    "@node_darwin_arm64//:npm_runtime",`,
    `    "@node_linux_x86_64//:bin/node",`,
    `    "@node_linux_x86_64//:lib/node_modules/npm/bin/npm-cli.js",`,
    `    "@node_linux_x86_64//:lib/node_modules/npm/bin/npx-cli.js",`,
    `    "@node_linux_x86_64//:node",`,
    `    "@node_linux_x86_64//:npm_runtime",`,
    `    "@python_darwin_arm64//:python/bin/python3",`,
    `    "@python_darwin_arm64//:python",`,
    `    "@python_linux_x86_64//:python/bin/python3",`,
    `    "@python_linux_x86_64//:python",`,
    `    "@rules_rust//rust/toolchain:current_cargo_files",`,
    `    "@rules_rust//rust/toolchain:current_rust_stdlib_files",`,
    `    "@rules_rust//rust/toolchain:current_rust_toolchain",`,
    `    "@rules_rust//rust/toolchain:current_rustc_files",`,
    `    "@rules_rust//rust/toolchain:current_rustc_lib_files",`,
    `    "@rust_std_wasm32_unknown_unknown_1_97_0//:rust_std",`,
    `    "@wasm_pack_darwin_arm64//:wasm-pack",`,
    `    "@wasm_pack_linux_x86_64//:wasm-pack",`,
    `    "//crates/meerkat-cli:cli_mobpack_live_smoke_test",`,
    `    "//crates/meerkat-cli:live_smoke_cli_test",`,
    `    "//crates/meerkat-cli:rkat",`,
    `    "//crates/meerkat-cli:storage_migrate_test",`,
    `    "//crates/meerkat-cli:system_mob_host_daemon_test",`,
    `    "//crates/meerkat-comms:e2e_test",`,
    `    "//crates/meerkat:live_meerkat_regression_test",`,
    `    "//crates/meerkat:smoke_meerkat_sdk_test",`,
    `    "//crates/meerkat-mcp-server:live_mcp_matrix_test",`,
    `    "//crates/meerkat-mcp-server:rkat_mcp_bin",`,
    `    "//crates/meerkat-mob:smoke_mob_flow_runtime_test",`,
    `    "//crates/meerkat-mob:smoke_mob_generated_image_comms_test",`,
    `    "//crates/meerkat-mob:smoke_mob_idle_burn_test",`,
    `    "//crates/meerkat-mob:smoke_mob_turn_latency_test",`,
    `    "//crates/meerkat-mob:smoke_mob_resume_test",`,
    `    "//crates/meerkat-rest:rkat_rest_bin",`,
    `    "//crates/meerkat-rest:live_rest_matrix_test",`,
    `    "//crates/meerkat-rpc:live_smoke_rpc_test",`,
    `    "//crates/meerkat-rpc:rkat_rpc_bin",`,
    `    "//tests/integration:e2e_artifacts_bin",`,
    `    "//tests/integration:e2e_smoke_lane_test",`,
    `    "//tests/integration:smoke_shared_realm_test",`,
    `    "//tests/integration:smoke_model_fallback_test",`,
    `    "//tests/integration:smoke_mob_fork_off_test",`,
    `]`,
    ``,
    `E2E_SMOKE_REMOTE_ENV = {`,
    `    "MEERKAT_E2E_ARTIFACTS_BIN": "$(rootpath //tests/integration:e2e_artifacts_bin)",`,
    `    "MEERKAT_E2E_DARWIN_NODE_BIN": "$(rootpath @node_darwin_arm64//:bin/node)",`,
    `    "MEERKAT_E2E_DARWIN_NPM_CLI": "$(rootpath @node_darwin_arm64//:lib/node_modules/npm/bin/npm-cli.js)",`,
    `    "MEERKAT_E2E_DARWIN_NPX_CLI": "$(rootpath @node_darwin_arm64//:lib/node_modules/npm/bin/npx-cli.js)",`,
    `    "MEERKAT_E2E_DARWIN_PYTHON_BIN": "$(rootpath @python_darwin_arm64//:python/bin/python3)",`,
    `    "MEERKAT_E2E_DARWIN_WASM_PACK_BIN": "$(rootpath @wasm_pack_darwin_arm64//:wasm-pack)",`,
    `    "MEERKAT_E2E_LINUX_NODE_BIN": "$(rootpath @node_linux_x86_64//:bin/node)",`,
    `    "MEERKAT_E2E_LINUX_NPM_CLI": "$(rootpath @node_linux_x86_64//:lib/node_modules/npm/bin/npm-cli.js)",`,
    `    "MEERKAT_E2E_LINUX_NPX_CLI": "$(rootpath @node_linux_x86_64//:lib/node_modules/npm/bin/npx-cli.js)",`,
    `    "MEERKAT_E2E_LINUX_PYTHON_BIN": "$(rootpath @python_linux_x86_64//:python/bin/python3)",`,
    `    "MEERKAT_E2E_LINUX_WASM_PACK_BIN": "$(rootpath @wasm_pack_linux_x86_64//:wasm-pack)",`,
    `}`,
    ``,
    `E2E_SMOKE_TURBO_S_SCENARIOS = [`,
    `    16, 21, 22, 23, 25, 26, 27, 28, 30, 31, 38, 39,`,
    `    43, 44, 47, 48, 49, 50, 51, 52, 53, 54, 71, 72,`,
    `    74, 76, 77, 79, 80, 82, 83, 84, 85, 86, 87, 88,`,
    `    89, 90, 92, 93, 94, 96, 97, 98, 99, 100, 101, 102, 103, 104, 105, 106, 107,`,
    `]`,
    ``,
    `E2E_SMOKE_TURBO_S_SUITES = [`,
    `    ("adr_infrastructure_policy_control", "adr-infrastructure-policy-control"),`,
    `    ("rpc_dynamic_tool_pickup", "rpc-dynamic-tool-pickup"),`,
    `    ("rpc_deferred_catalog_session", "rpc-deferred-catalog-session"),`,
    `    ("cli_background_job_active_turn", "cli-background-job-active-turn"),`,
    `    ("cli_background_job_idle_keepalive", "cli-background-job-idle-keepalive"),`,
    `    ("durable_jobs_workgraph_feed", "durable-jobs-workgraph-feed"),`,
    `    ("durable_jobs_workgraph_recovery", "durable-jobs-workgraph-recovery"),`,
    `    ("work_order_evidence_and_register", "work-order-evidence-and-register"),`,
    `    ("instruction_edit_fresh_run", "instruction-edit-fresh-run"),`,
    `    ("mob_live_smoke", "mob-live-smoke"),`,
    `    ("mob_external_tcp_production_drain", "mob-external-tcp-production-drain"),`,
    `    ("rust_sdk_persist_resume", "rust-sdk-persist-resume"),`,
    `    ("rust_sdk_hooks", "rust-sdk-hooks"),`,
    `    ("cli_storage_split_brain", "cli-storage-split-brain"),`,
    `    ("mob_idle_burn", "mob-idle-burn"),`,
    `    ("mob_turn_latency", "mob-turn-latency"),`,
    `    ("model_fallback_boundaries", "model-fallback-boundaries"),`,
    `    ("model_fallback_context", "model-fallback-context"),`,
    `]`,
    ``,
    `E2E_SMOKE_TURBO_S_FLOW_RUNTIME_TESTS = [`,
    `    ("adaptive_layer_marquee", "e2e_flow_runtime_adaptive_layer_marquee_smoke"),`,
    `    ("fanout_parallel_review_loop", "e2e_flow_runtime_fanout_parallel_review_loop_smoke"),`,
    `    ("dual_sibling_loops_join", "e2e_flow_runtime_dual_sibling_loops_join_smoke"),`,
    `    ("branch_then_review_loop", "e2e_flow_runtime_branch_then_review_loop_smoke"),`,
    `    ("parallel_body_siblings_join", "e2e_flow_runtime_parallel_body_siblings_join_smoke"),`,
    `    ("nested_outer_inner_loop", "e2e_flow_runtime_nested_outer_inner_loop_smoke"),`,
    `    ("fanin_after_parallel_loops", "e2e_flow_runtime_fanin_after_parallel_loops_smoke"),`,
    `    ("persisted_branch_dual_loops_audit", "e2e_flow_runtime_persisted_branch_dual_loops_audit_smoke"),`,
    `]`,
    ``,
    `[`,
    `    sh_test(`,
    `        name = "e2e_smoke_turbo_s_s%s" % scenario,`,
    `        srcs = ["scripts/buildbuddy-e2e-smoke-remote-test"],`,
    `        data = E2E_SMOKE_REMOTE_DATA + (`,
    `            ["//tests/integration:gpt_live_public_e2e_test"] if scenario in (97, 98, 99, 100, 101, 102, 103, 104, 105, 106, 107) else []`,
    `        ) + (`,
    `            E2E_WEB_WASM_BUNDLE_DATA if scenario in E2E_WEB_WASM_SCENARIOS else []`,
    `        ),`,
    `        env = dict(`,
    `            E2E_SMOKE_REMOTE_ENV,`,
    `            SCENARIO = str(scenario),`,
    `            MEERKAT_E2E_SMOKE_TURBO_DEFAULTS = "1",`,
    `        ) | (E2E_WEB_WASM_BUNDLE_ENV if scenario in E2E_WEB_WASM_SCENARIOS else {}),`,
    `        size = "enormous",`,
    `        tags = ["buildbuddy", "e2e", "integration", "live", "turbo-s"],`,
    `        timeout = "eternal",`,
    `    )`,
    `    for scenario in E2E_SMOKE_TURBO_S_SCENARIOS`,
    `]`,
    ``,
    `[`,
    `    sh_test(`,
    `        name = "e2e_smoke_turbo_s_%s" % name,`,
    `        srcs = ["scripts/buildbuddy-e2e-smoke-remote-test"],`,
    `        data = E2E_SMOKE_REMOTE_DATA,`,
    `        env = dict(`,
    `            E2E_SMOKE_REMOTE_ENV,`,
    `            SUITE = suite,`,
    `            MEERKAT_E2E_SMOKE_TURBO_DEFAULTS = "1",`,
    `        ),`,
    `        size = "enormous",`,
    `        tags = ["buildbuddy", "e2e", "integration", "live", "turbo-s"],`,
    `        timeout = "eternal",`,
    `    )`,
    `    for name, suite in E2E_SMOKE_TURBO_S_SUITES`,
    `]`,
    ``,
    `[`,
    `    sh_test(`,
    `        name = "e2e_smoke_turbo_s_flow_%s" % name,`,
    `        srcs = ["scripts/buildbuddy-e2e-smoke-flow-runtime-shard-test"],`,
    `        data = ["//crates/meerkat-mob:smoke_mob_flow_runtime_test"],`,
    `        env = {`,
    `            "FLOW_RUNTIME_TEST_BIN": "$(rootpath //crates/meerkat-mob:smoke_mob_flow_runtime_test)",`,
    `            "FLOW_RUNTIME_TEST_NAME": test_name,`,
    `        },`,
    `        size = "enormous",`,
    `        tags = ["buildbuddy", "e2e", "integration", "live", "turbo-s"],`,
    `        timeout = "eternal",`,
    `    )`,
    `    for name, test_name in E2E_SMOKE_TURBO_S_FLOW_RUNTIME_TESTS`,
    `]`,
    ``,
    `test_suite(`,
    `    name = "e2e_smoke_turbo_s",`,
    `    tests = (`,
    `        [":e2e_smoke_turbo_s_s%s" % scenario for scenario in E2E_SMOKE_TURBO_S_SCENARIOS] +`,
    `        [":e2e_smoke_turbo_s_%s" % name for name, _ in E2E_SMOKE_TURBO_S_SUITES] +`,
    `        [":e2e_smoke_turbo_s_flow_%s" % name for name, _ in E2E_SMOKE_TURBO_S_FLOW_RUNTIME_TESTS]`,
    `    ),`,
    `    tags = ["buildbuddy", "e2e", "integration", "live", "turbo-s"],`,
    `)`,
    ``,
  ];
  if (fastTestLabels.length) {
    lines.push(
      `test_suite(`,
      `    name = "fast_tests",`,
      `    tests = ${listExpr(fastTestLabels, 8)},`,
      `)`,
      ``,
    );
  }
  if (e2eSystemTestLabels.length) {
    lines.push(
      `test_suite(`,
      `    name = "e2e_system_tests",`,
      `    tests = ${listExpr(e2eSystemTestLabels, 8)},`,
      `)`,
      ``,
    );
  }
  if (surfaceFeatureMatrixLabels.length) {
    lines.push(
      `filegroup(`,
      `    name = "surface_feature_matrix_builds",`,
      `    srcs = ${listExpr(surfaceFeatureMatrixLabels, 8)},`,
      `    visibility = ["//visibility:public"],`,
      `)`,
      ``,
    );
  }
  writeGenerated(resolve(root, "BUILD.bazel"), lines.join("\n"));
}

const surfaceFeatureVariantSpecs = [
  { name: "surface_min", packageKey: "meerkat-rpc", features: [], targetNames: null },
  { name: "surface_comms_mcp", packageKey: "meerkat-rpc", features: ["comms", "mcp", "workgraph"], targetNames: null },
  { name: "surface_min", packageKey: "meerkat-rest", features: [], targetNames: null },
  { name: "surface_comms", packageKey: "meerkat-rest", features: ["comms", "workgraph"], targetNames: null },
  { name: "surface_min", packageKey: "meerkat-mcp-server", features: [], targetNames: null },
  { name: "surface_comms", packageKey: "meerkat-mcp-server", features: ["comms", "workgraph"], targetNames: null },
  { name: "surface_session_store", packageKey: "meerkat-cli", features: ["session-store"], targetNames: null },
  { name: "surface_session_store_mcp", packageKey: "meerkat-cli", features: ["session-store", "mcp"], targetNames: null },
  { name: "surface_session_store_comms_mcp", packageKey: "meerkat-cli", features: ["session-store", "comms", "mcp", "workgraph"], targetNames: null },
];

const fastTestLabels = [];
const e2eSystemTestLabels = [];
const surfaceFeatureMatrixLabels = [];
const agentFactoryBridgeSymbolSuffix = "bazel_private_agent_factory_build";

for (const pkg of localPackages.values()) {
  const dir = packageDir(pkg);
  if (!dir.startsWith(root)) continue;

  const rules = [];
  const packageFastTests = [];
  const loads = new Set(["rust_binary", "rust_library", "rust_proc_macro", "rust_test"]);
  let needsShellTestLoad = false;
  const libOrMacro = pkg.targets.find((target) =>
    target.kind.includes("proc-macro") || target.kind.includes("lib")
  );
  const key = packageKey(pkg);

  if (key === "meerkat") {
    for (const variantPkg of agentFactoryVariantPackages) {
      rules.push(`alias(
    name = ${q(agentFactoryVariantName(variantPkg))},
    actual = ${q(agentFactoryActualVariantLabel(variantPkg))},
    visibility = ${agentFactoryFacadeVariantAliasVisibility},
)`);
      if (shouldGenerateRuntimeAgentFactoryTestSupportVariantForKey(packageKey(variantPkg))) {
        rules.push(`alias(
    name = ${q(runtimeAgentFactoryTestSupportVariantNameFor(variantPkg))},
    actual = ${q(runtimeAgentFactoryTestSupportActualLabel(variantPkg))},
    visibility = ${agentFactoryFacadeVariantAliasVisibility},
)`);
      }
    }
  }

  for (const target of pkg.targets) {
    const rule = targetRule(target);
    if (!rule) continue;
    if (target.kind.includes("bench") || target.kind.includes("example")) {
      continue;
    }

    const isTest = target.kind.includes("test");
    const hasLibrary = Boolean(libOrMacro);
    const name =
      isTest
        ? `${crateName(target.name)}_test`
        :
      target.kind.includes("bin") && (target.name !== pkg.name || hasLibrary)
        ? `${crateName(target.name)}_bin`
        : crateName(pkg.name);
    const targetCrateFeatures = rule === "rust_library"
      ? rustLibraryCrateFeaturesFor(key, pkg)
      : crateFeaturesFor(key, pkg);
    const crateFeaturesExpr = rule === "rust_library"
      ? productionCrateFeaturesExpr(key, targetCrateFeatures, releaseRustLibraryCrateFeaturesFor(key, pkg))
      : rule === "rust_binary" || rule === "rust_proc_macro"
      ? productionCrateFeaturesExpr(key, targetCrateFeatures, productionCrateFeaturesFor(key, pkg))
      : listExpr(targetCrateFeatures);
    const optionalExternal = optionalExternalDeps(pkg, targetCrateFeatures, isTest);
    const selfLibraryLabel = packageLabel(pkg);
    // A binary links its own library and normal dependencies only: Cargo never
    // gives a bin target its package's dev-dependencies.
    const rawDeps = isTest
      ? [...new Set([...(libOrMacro ? [selfLibraryLabel] : []), ...localDeps(pkg, false, true)])].sort()
      : target.kind.includes("bin") && libOrMacro
      ? [...new Set([selfLibraryLabel, ...localDeps(pkg, false)])].sort()
      : localDeps(pkg, false);
    const deps = shouldRewriteAgentFactoryDepsFor(key, isTest)
      ? rewriteAgentFactoryDeps(rawDeps)
      : rawDeps;
    const procMacroDeps = localDeps(pkg, true, isTest);
    const targetSourceText = isTest ? readRustSource(target.src_path) : "";
    let targetDeps = deps;
    if (key === "meerkat-machine-codegen" && target.name === "runtime_schema_parity") {
      const scheduleMachineSchemaExports = shouldRewriteAgentFactoryDepsFor(key, isTest)
        ? "//crates/meerkat-schedule:meerkat_schedule_machine_schema_exports_agent_factory_build"
        : "//crates/meerkat-schedule:meerkat_schedule_machine_schema_exports";
      targetDeps = deps
        .filter((dep) => dep !== "//crates/meerkat-schedule:meerkat_schedule")
        .filter((dep) => dep !== "//crates/meerkat-schedule:meerkat_schedule_agent_factory_build")
        .filter((dep) => dep !== "//crates/meerkat:meerkat_schedule_agent_factory_build")
        .concat(scheduleMachineSchemaExports)
        .sort();
    }
    if (isTest) {
      targetDeps = rewriteRuntimeTestSupportDeps(
        targetDeps,
        shouldRewriteAgentFactoryDepsFor(key, true),
      );
    }
    const externalNormal = `all_crate_deps(\n        package_name = ${q(packageDirForKey(key))},\n        normal = True,\n    )`;
    const externalNormalWithDev = `all_crate_deps(\n        package_name = ${q(packageDirForKey(key))},\n        normal = True,\n        normal_dev = True,\n    )`;
    const externalProc = `all_crate_deps(\n        package_name = ${q(packageDirForKey(key))},\n        proc_macro = True,\n    )`;
    const externalProcWithDev = `all_crate_deps(\n        package_name = ${q(packageDirForKey(key))},\n        proc_macro = True,\n        proc_macro_dev = True,\n    )`;

    const depsWithOptionalExternal = [...new Set([...targetDeps, ...optionalExternal])].sort();
    const depsExpr = depsWithOptionalExternal.length
      ? `${listExpr(depsWithOptionalExternal)} + ${isTest ? externalNormalWithDev : externalNormal}`
      : isTest ? externalNormalWithDev : externalNormal;
    const procExpr = procMacroDeps.length
      ? `${listExpr(procMacroDeps)} + ${isTest ? externalProcWithDev : externalProc}`
      : isTest ? externalProcWithDev : externalProc;
    const aliasesExpr = isTest
      ? `aliases(\n        package_name = ${q(packageDirForKey(key))},\n        normal = True,\n        normal_dev = True,\n        proc_macro = True,\n        proc_macro_dev = True,\n    )`
      : `aliases(package_name = ${q(packageDirForKey(key))})`;
    const extraData = isTest ? workspaceDataLabels(target) : [];
    const usesTrybuild = targetSourceText.includes("trybuild::");
    const scansWorkspaceRustSources = targetSourceText.includes("walk_rust_sources(&root)");
    const needsLiveWorkspaceRunfiles = targetSourceText.includes("LIVE_WORKSPACE_RUNFILES");
    const isE2eLaneHarness = target.name.startsWith("e2e_") && target.name.endsWith("_lane");
    const targetSourceInputs = isTest ? testSourceInputs(target, pkg, dir) : null;
    const targetCompileData = compileData(target, dir, isTest);
    const targetCompileDataLabels = [
      ...new Set([
        ...targetCompileData.labels,
        ...(targetSourceInputs?.compileDataLabels ?? []),
      ]),
    ].sort();
    const compileDataExpr = `${listExpr(targetCompileData.paths, 8)}${
      targetCompileDataLabels.length ? ` + ${listExpr(targetCompileDataLabels, 8)}` : ""
    }`;
    const srcsExpr = isTest
      ? listExpr(targetSourceInputs.paths, 8)
      : `glob(["src/**/*.rs"])`;

    const attrs = [
      `    name = ${q(name)},`,
      `    aliases = ${aliasesExpr},`,
      `    crate_name = ${q(crateName(target.name))},`,
      `    crate_root = ${q(relative(dir, target.src_path))},`,
      `    crate_features = ${crateFeaturesExpr},`,
      `    edition = "2024",`,
      `    compile_data = ${compileDataExpr},`,
      `    srcs = ${srcsExpr},`,
      `    visibility = ${rustTargetVisibility(key)},`,
      `    deps = ${depsExpr},`,
    ];
    const bridgeRustcFlags = generatedAuthorityBridgeRustcFlags(key);
    const extraRustcFlags = [...bridgeRustcFlags];
    // meerkat-mob is large; its `-opt` LLVM codegen OOM'd the smaller-memory
    // Windows release executor (rustc-LLVM out of memory failed the
    // 0.7.9/0.7.10 Windows binary builds). Split codegen into many units so
    // peak rustc memory stays bounded. opt-only (fastbuild/dev already split),
    // preserves -O optimization, applied to the main library the release
    // binary links.
    const windowsOnlyRustcFlags = [];
    if (key === "meerkat-mob" && rule === "rust_library") {
      extraRustcFlags.push("-Ccodegen-units=256");
      // Even at 256 codegen units, the crate's `-opt` local ThinLTO pass
      // exhausted the Windows release executor's memory at 0.7.12 (rustc-LLVM
      // out of memory, deterministic across retries incl. --jobs=1). Disable
      // the local ThinLTO combine for this crate on Windows only; other
      // platforms keep full optimization.
      windowsOnlyRustcFlags.push("-Clto=off");
    }
    if (extraRustcFlags.length || windowsOnlyRustcFlags.length) {
      const editionIndex = attrs.indexOf(`    edition = "2024",`);
      let rustcFlagsExpr = listExpr(extraRustcFlags);
      if (windowsOnlyRustcFlags.length) {
        const windowsList = `[${windowsOnlyRustcFlags.map((v) => q(v)).join(", ")}]`;
        rustcFlagsExpr = `${rustcFlagsExpr} + select({\n        "@platforms//os:windows": ${windowsList},\n        "//conditions:default": [],\n    })`;
      }
      attrs.splice(editionIndex + 1, 0, `    rustc_flags = ${rustcFlagsExpr},`);
    }
    if (rule === "rust_binary" || rule === "rust_test") {
      const packageRunfilesDir = relative(root, dir) || ".";
      const cargoManifestDir = isTest && packageRunfilesDir !== "."
        ? `./${packageRunfilesDir}`
        : packageRunfilesDir;
      const rustcEnv = [
        cargoPackageVersionEnv(pkg),
        `        "CARGO_BIN_NAME": ${q(target.name)},`,
        `        "CARGO_MANIFEST_DIR": ${q(cargoManifestDir)},`,
        ...generatedAuthorityBridgeRustcEnv(key),
      ];
      if (rule === "rust_test" && key === "meerkat-rpc") {
        rustcEnv.push(`        "CARGO_BIN_EXE_rkat-rpc": "$(rootpath //crates/meerkat-rpc:rkat_rpc_bin)",`);
      }
      attrs.splice(attrs.length - 1, 0, `    rustc_env = {\n${rustcEnv.join("\n")}\n    },`);
    }
    if (rule === "rust_library") {
      const packageRunfilesDir = relative(root, dir) || ".";
      const cargoManifestDir = packageRunfilesDir !== "."
        ? `./${packageRunfilesDir}`
        : packageRunfilesDir;
      const rustcEnv = [
        cargoPackageVersionEnv(pkg),
        `        "CARGO_MANIFEST_DIR": ${q(cargoManifestDir)},`,
        ...generatedAuthorityBridgeRustcEnv(key),
      ];
      if (key === "meerkat") {
        rustcEnv.push(
          `        "MEERKAT_AGENT_FACTORY_POLICY_BRIDGE_SYMBOL_SUFFIX": ${q(agentFactoryBridgeSymbolSuffix)},`,
        );
      }
      attrs.splice(
        attrs.length - 1,
        0,
        `    rustc_env = {\n${rustcEnv.join("\n")}\n    },`,
      );
    }
    if (rule === "rust_library" && key === "meerkat") {
      attrs.splice(attrs.length - 1, 0, `    data = [":package_runfiles"],`);
    }
    let rustTestBaseAttrs = null;
    let filteredNativeTests = [];
    if (rule === "rust_test") {
      rustTestBaseAttrs = [...attrs];
      const tags = testTags(pkg, target);
      if (usesTrybuild) tags.push("local");
      if (tags.includes("fast")) {
        fastTestLabels.push(`//${relative(root, dir)}:${name}`);
        packageFastTests.push(`:${name}`);
      }
      const currentPackageRunfiles = `//${relative(root, dir)}:package_runfiles`;
      const data = [
        ...extraData.filter((label) => label !== currentPackageRunfiles),
      ];
      if (needsPackageRunfiles(target) || extraData.includes(currentPackageRunfiles) || usesTrybuild) {
        data.unshift(":package_runfiles");
      }
      const env = [`        "RUST_MIN_STACK": "${WORKSPACE_TEST_STACK_BYTES}",`, ...SINGLE_THREADED_TEST_ENV];
      if (devDependsOnMcpTestServer(pkg)) {
        data.push(MCP_TEST_SERVER_BIN);
        env.push(`        "${MCP_TEST_SERVER_ENV}": "$(rootpath ${MCP_TEST_SERVER_BIN})",`);
      }
      if (key === "meerkat-mcp" && target.name === "form_elicitation") {
        attrs.splice(attrs.length - 1, 0, `    exec_properties = {"test.network": "external"},`);
      }
      attrs.splice(attrs.length - 1, 0, `    tags = ${listExpr([...new Set(tags)].sort())},`);
      // The size (resource class, and a default timeout) and, where that
      // default no longer fits, the timeout itself (FAST_TEST_TIMEOUT).
      let testSize = null;
      let testTimeout = null;
      if (key === "meerkat" && target.name === "agent_builder_policy_canary") {
        // The canary rows are cold nested Cargo builds of a downstream
        // crate, one after another on the one test thread: 687 s on a
        // 192-core host and past the 900 s of "large" on an n2d-standard-64
        // executor (2026-12-07).
        testSize = "large";
        testTimeout = LARGE_TEST_TIMEOUT;
      } else if (key === "xtask" && target.name === "machines_contracts") {
        // Checks every machine and composition contract. Fresh remote runs
        // took 264-274s against the 300s "medium" budget and timed out at
        // 300s in the 2026-09-27 nightly; a release tag always runs it fresh
        // (the version bump changes every rustc_env). On 2026-12-07 it took
        // 700 s on an n2d-standard-64 executor.
        testSize = "large";
        testTimeout = LARGE_TEST_TIMEOUT;
      } else if (key === "xtask" && target.name === "rmat_strict") {
        // Strict RMAT walks every workspace source through syn and resolves
        // ownership anchors against a full workspace type index, in one
        // test on one thread. It outgrew the 300s "medium" budget on the
        // remote executors: 417 s on an n2d-standard-64 executor on
        // 2026-12-07.
        testSize = "large";
      } else if (key === "xtask" && target.name === "rmat_audit") {
        // Walks every workspace source through syn; the 60s "small" budget
        // times out on remote executors.
        testSize = "medium";
      } else if (key === "meerkat-mob" && target.name === "long_run_conformance") {
        // The long run, compacted long run and durable worker conformance
        // chapters run every row over a fresh store, a killed child process
        // and a restart per row: minutes per test, and nine tests.
        testSize = "enormous";
      } else if (key === "meerkat-machine-codegen" && target.name === "render_contracts") {
        // Renders the full canonical machine and composition catalog (the
        // mob seam model alone is ~100k TLA lines) once per contract, 36
        // times over: 52s on a 192-core host, past the 60s "small" budget on
        // the remote executors. By 2026-12-07 it held 64 tests and took
        // 574 s on an n2d-standard-64 executor.
        testSize = "medium";
        testTimeout = LARGE_TEST_TIMEOUT;
      } else if (key === "meerkat" && target.name === "job_composition") {
        // 103 rows of job ends, wake turns and archives on one test thread:
        // 676 s on an n2d-standard-64 executor on 2026-12-07.
        testSize = "medium";
        testTimeout = LARGE_TEST_TIMEOUT;
      } else if (tags.includes("fast")) {
        // Single-threaded (see SINGLE_THREADED_TEST_ENV): the 60s "small"
        // budget no longer fits a binary that used to spread over 30 cores,
        // and "medium"'s own 300s no longer fits every one of them.
        testSize = "medium";
        testTimeout = FAST_TEST_TIMEOUT;
      }
      if (testSize) attrs.splice(attrs.length - 1, 0, `    size = ${q(testSize)},`);
      if (testTimeout) attrs.splice(attrs.length - 1, 0, `    timeout = ${q(testTimeout)},`);
      const testShards = INTEGRATION_TEST_SHARDS.get(`${key}:${target.name}`);
      if (testShards) attrs.splice(attrs.length - 1, 0, `    shard_count = ${testShards},`);
      if (usesTrybuild) {
        data.push("//:workspace_runfiles");
        data.push("@rules_rust//rust/toolchain:current_cargo_files");
        data.push("@rules_rust//rust/toolchain:current_rust_stdlib_files");
        data.push("@rules_rust//rust/toolchain:current_rustc_files");
        data.push("@rules_rust//rust/toolchain:current_rustc_lib_files");
        env.push(`        "CARGO_TARGET_DIR": "trybuild-target",`);
      }
      if (scansWorkspaceRustSources) {
        data.push("//:workspace_rust_sources");
      }
      if (key === "meerkat" && target.name === "agent_builder_policy_canary") {
        data.push(
          "//:workspace_runfiles",
          "//crates/meerkat-rest:package_runfiles",
          "//crates/meerkat-rpc:package_runfiles",
          "//crates/meerkat-runtime:package_runfiles",
          "@rules_rust//rust/toolchain:current_cargo_files",
          "@rules_rust//rust/toolchain:current_rust_stdlib_files",
          "@rules_rust//rust/toolchain:current_rustc_files",
          "@rules_rust//rust/toolchain:current_rustc_lib_files",
        );
      }
      if (key === "meerkat-machine-codegen" && target.name === "runtime_schema_parity") {
        data.push("//:workspace_runfiles");
        env.push(`        "WORKSPACE_ROOT": ".",`);
      }
      if (key === "meerkat-machine-schema" && target.name === "docs_machine_authority_alignment") {
        data.push("//:workspace_runfiles");
        env.push(`        "WORKSPACE_ROOT": ".",`);
      }
      if (key === "xtask" && target.name === "buildbuddy_static_lanes") {
        data.push("BUILD.bazel");
        data.push("//tools/buildbuddy:build_file");
      }
      if (needsLiveWorkspaceRunfiles || isE2eLaneHarness) {
        data.push("//:workspace_runfiles");
        env.push(`        "WORKSPACE_ROOT": ".",`);
      }
      if (key === "meerkat-cli") {
        data.push("//crates/meerkat-cli:rkat");
        env.push(`        "CARGO_BIN_EXE_rkat": "$(rootpath //crates/meerkat-cli:rkat)",`);
      }
      if (key === "meerkat-rpc") {
        data.push("//crates/meerkat-rpc:rkat_rpc_bin");
        env.push(`        "CARGO_BIN_EXE_rkat-rpc": "$(rootpath //crates/meerkat-rpc:rkat_rpc_bin)",`);
      }
      if (key === "meerkat-mcp-server") {
        data.push("//crates/meerkat-mcp-server:rkat_mcp_bin");
        env.push(`        "CARGO_BIN_EXE_rkat-mcp": "$(rootpath //crates/meerkat-mcp-server:rkat_mcp_bin)",`);
      }
      if (key === "meerkat-rest") {
        data.push("//crates/meerkat-rest:rkat_rest_bin");
        env.push(`        "CARGO_BIN_EXE_rkat-rest": "$(rootpath //crates/meerkat-rest:rkat_rest_bin)",`);
      }
      if (key === "meerkat-mob-mcp") {
        data.push("//crates/meerkat-mob-mcp:rkat_mob_mcp_bin");
        env.push(`        "CARGO_BIN_EXE_rkat-mob-mcp": "$(rootpath //crates/meerkat-mob-mcp:rkat_mob_mcp_bin)",`);
      }
      if (key === "xtask") {
        const rustfmt = "@@rules_rust++rust+rustfmt_nightly-2026-04-16__aarch64-apple-darwin_tools//:rustfmt_bin";
        const rustfmtLib = "@@rules_rust++rust+rustfmt_nightly-2026-04-16__aarch64-apple-darwin_tools//:rustc_lib";
        const rustfmtLinux = "@@rules_rust++rust+rustfmt_nightly-2026-04-16__x86_64-unknown-linux-gnu_tools//:rustfmt_bin";
        const rustfmtLinuxLib = "@@rules_rust++rust+rustfmt_nightly-2026-04-16__x86_64-unknown-linux-gnu_tools//:rustc_lib";
        data.push("tests/rustfmt_host.sh");
        data.push(rustfmt);
        data.push(rustfmtLib);
        data.push(rustfmtLinux);
        data.push(rustfmtLinuxLib);
        env.push(`        "RUSTFMT": "$(rootpath tests/rustfmt_host.sh)",`);
        env.push(`        "RUSTFMT_DARWIN": "$(rootpath ${rustfmt})",`);
        env.push(`        "RUSTFMT_LINUX": "$(rootpath ${rustfmtLinux})",`);
        if (readRustSource(target.src_path).includes("rev-parse")) {
          env.push(`        "WORKSPACE_ROOT": ".",`);
        }
      }
      // The repository files the readers inventory says this test reads.
      for (const label of readerDataLabels(pkg, `test:${target.name}`)) {
        data.push(label === currentPackageRunfiles ? ":package_runfiles" : label);
      }
      attrs.splice(attrs.length - 1, 0, `    data = ${listExpr([...new Set(data)])},`);
      if (env.length) {
        attrs.splice(attrs.length - 1, 0, `    env = {\n${env.join("\n")}\n    },`);
      }
      filteredNativeTests = nativeE2eSystemSpecsFor(pkg, target).map((spec) => ({
        ...spec,
        data: [...new Set([...data, ...(spec.data ?? [])])].sort(),
        env: [...env, ...(spec.env ?? [])],
        tags: [...new Set([...tags, "e2e", "integration", "system"])].sort(),
      }));
    }
    attrs.splice(attrs.length - 1, 0, `    proc_macro_deps = ${procExpr},`);
    rules.push(`${rule}(\n${attrs.join("\n")}\n)`);
    if (rule === "rust_library" && shouldGenerateRuntimeTestSupportVariantForKey(key)) {
      const testSupportDepsWithOptionalExternal = [
        ...new Set([
          ...rewriteRuntimeTestSupportDeps(
            targetDeps,
            shouldRewriteAgentFactoryDepsFor(key, false),
          ),
          ...optionalExternal,
        ]),
      ].sort();
      const testSupportDepsExpr = testSupportDepsWithOptionalExternal.length
        ? `${listExpr(testSupportDepsWithOptionalExternal)} + ${externalNormal}`
        : externalNormal;
      const testSupportAttrs = attrs.map((line) => {
        if (line === `    name = ${q(name)},`) {
          return `    name = ${q(runtimeTestSupportVariantNameFor(pkg))},`;
        }
        if (line.startsWith("    crate_features = ")) {
          return `    crate_features = ${
            listExpr(testVariantCrateFeaturesFor(key, pkg))
          },`;
        }
        if (line === `    visibility = ${rustTargetVisibility(key)},`) {
          return `    visibility = ${runtimeTestSupportVisibilityFor(pkg)},`;
        }
        if (line === `    deps = ${depsExpr},`) {
          return `    deps = ${testSupportDepsExpr},`;
        }
        return line;
      });
      rules.push(`rust_library(\n${testSupportAttrs.join("\n")}\n)`);
    }
    const shouldGenerateAgentFactoryVariant =
      rule === "rust_library"
      && shouldGenerateAgentFactoryVariantForKey(key)
      && hasRustLibraryTarget(pkg);
    if (shouldGenerateAgentFactoryVariant) {
      const internalDepsWithOptionalExternal = [
        ...new Set([...rewriteAgentFactoryDeps(targetDeps), ...optionalExternal]),
      ].sort();
      const internalDepsExpr = internalDepsWithOptionalExternal.length
        ? `${listExpr(internalDepsWithOptionalExternal)} + ${externalNormal}`
        : externalNormal;
      const internalAttrs = attrs.map((line) => {
        if (line === `    name = ${q(name)},`) {
          return `    name = ${q(agentFactoryVariantName(pkg))},`;
        }
        if (line === `    visibility = ${rustTargetVisibility(key)},`) {
          return `    visibility = ${agentFactoryActualVariantVisibility},`;
        }
        if (line === `    deps = ${depsExpr},`) {
          return `    deps = ${internalDepsExpr},`;
        }
        return line;
      });
      if (key === "meerkat-core") {
        const rustcFlags = [
          "--cfg=meerkat_internal_agent_factory_build",
          ...generatedAuthorityBridgeRustcFlags(key),
        ];
        const rustcFlagsIndex = internalAttrs.findIndex((line) => line.startsWith("    rustc_flags = "));
        if (rustcFlagsIndex >= 0) {
          internalAttrs[rustcFlagsIndex] = `    rustc_flags = ${listExpr(rustcFlags)},`;
        } else {
          const editionIndex = internalAttrs.indexOf(`    edition = "2024",`);
          internalAttrs.splice(
            editionIndex + 1,
            0,
            `    rustc_flags = ${listExpr(rustcFlags)},`,
          );
        }
        const rustcEnvIndex = internalAttrs.findIndex((line) => line.startsWith("    rustc_env = {"));
        if (rustcEnvIndex >= 0) {
          const rustcEnv = [
            cargoPackageVersionEnv(pkg),
            `        "CARGO_MANIFEST_DIR": "./meerkat-core",`,
            ...generatedAuthorityBridgeRustcEnv(key),
            `        "MEERKAT_AGENT_FACTORY_POLICY_BRIDGE_SYMBOL_SUFFIX": ${q(agentFactoryBridgeSymbolSuffix)},`,
          ];
          internalAttrs[rustcEnvIndex] = `    rustc_env = {\n${rustcEnv.join("\n")}\n    },`;
        }
      }
      rules.push(`rust_library(\n${internalAttrs.join("\n")}\n)`);
      if (shouldGenerateRuntimeAgentFactoryTestSupportVariantForKey(key)) {
        const internalTestSupportDepsWithOptionalExternal = rewriteRuntimeTestSupportDeps(
          internalDepsWithOptionalExternal,
          true,
        );
        const internalTestSupportDepsExpr = internalTestSupportDepsWithOptionalExternal.length
          ? `${listExpr(internalTestSupportDepsWithOptionalExternal)} + ${externalNormal}`
          : externalNormal;
        const internalTestSupportAttrs = internalAttrs.map((line) => {
          if (line === `    name = ${q(agentFactoryVariantName(pkg))},`) {
            return `    name = ${q(runtimeAgentFactoryTestSupportVariantNameFor(pkg))},`;
          }
          if (line.startsWith("    crate_features = ")) {
            return `    crate_features = ${
              listExpr(testVariantCrateFeaturesFor(key, pkg))
            },`;
          }
          if (line === `    deps = ${internalDepsExpr},`) {
            return `    deps = ${internalTestSupportDepsExpr},`;
          }
          return line;
        });
        rules.push(`rust_library(\n${internalTestSupportAttrs.join("\n")}\n)`);
      }
    }
    if (rule === "rust_library") {
      const unitName = `${crateName(target.name)}_unit_test`;
      const packageRunfilesDir = relative(root, dir) || ".";
      const cargoManifestDir = packageRunfilesDir !== "."
        ? `./${packageRunfilesDir}`
        : packageRunfilesDir;
      const unitLocalDeps = shouldRewriteAgentFactoryDepsFor(key, true)
        ? rewriteAgentFactoryDeps(localDeps(pkg, false, true))
        : localDeps(pkg, false, true);
      // The unit test takes the dev-dependencies too (externalNormalWithDev),
      // so its explicit optional labels are the ones absent from that wider
      // set; the library's own list would name a dev-dependency twice.
      const unitOwnDeps = [
        ...new Set([...targetDeps, ...optionalExternalDeps(pkg, targetCrateFeatures, true)]),
      ].sort();
      const unitBaseDeps = shouldRewriteAgentFactoryDepsFor(key, true)
        ? rewriteAgentFactoryDeps(unitOwnDeps)
        : unitOwnDeps;
      const unitDeps = [
        ...new Set([
          ...unitBaseDeps,
          ...unitLocalDeps,
        ]),
      ].sort();
      const unitDepsWithTestSupport = rewriteRuntimeTestSupportDeps(
        unitDeps,
        shouldRewriteAgentFactoryDepsFor(key, true),
      );
      const unitProcDeps = [...new Set([...procMacroDeps, ...localDeps(pkg, true, true)])].sort();
      const unitDepsExpr = unitDepsWithTestSupport.length
        ? `${listExpr(unitDepsWithTestSupport)} + ${externalNormalWithDev}`
        : externalNormalWithDev;
      const unitProcExpr = unitProcDeps.length
        ? `${listExpr(unitProcDeps)} + ${externalProcWithDev}`
        : externalProcWithDev;
      const currentPackageRunfiles = `//${relative(root, dir)}:package_runfiles`;
      const unitData = [
        ":package_runfiles",
        ...workspaceDataLabels(target, crateScanSource(target, dir)).filter(
          (label) => label !== currentPackageRunfiles,
        ),
        // The repository files the readers inventory says the library's own
        // tests read.
        ...readerDataLabels(pkg, "lib").filter((label) => label !== currentPackageRunfiles),
      ];
      const unitEnv = [
        `        "RUST_MIN_STACK": "${UNIT_TEST_STACK_BYTES.get(key) ?? WORKSPACE_TEST_STACK_BYTES}",`,
        ...SINGLE_THREADED_TEST_ENV,
      ];
      // Single-threaded, so the heavy binaries need the 900s budget: the
      // first real unit lane timed the facade and live crates out at 60s
      // while their tests hung behind sandbox failures, and mob/rpc/rest run
      // hundreds of tokio tests each.
      const unitSize = LARGE_UNIT_TEST_PACKAGES.has(key) ? "large" : "medium";
      const unitTimeout = LARGE_UNIT_TEST_PACKAGES.has(key) ? LARGE_TEST_TIMEOUT : FAST_TEST_TIMEOUT;
      const unitFeatures = crateFeaturesFor(key, pkg);
      // WebRTC tests bind UDP sockets and run ICE over loopback; the unit
      // lane's default sandbox has no network at all, so they failed and the
      // binary hung until the timeout (2026-09-23 unit lane, meerkat and
      // meerkat-live). Give exactly those binaries the network the
      // cargo-equivalent tests already have.
      const unitNeedsNetwork = unitFeatures.some((feature) => /(^|-)webrtc$/.test(feature));
      if (devDependsOnMcpTestServer(pkg)) {
        unitData.push(MCP_TEST_SERVER_BIN);
        unitEnv.push(`        "${MCP_TEST_SERVER_ENV}": "$(rootpath ${MCP_TEST_SERVER_BIN})",`);
      }
      if (key === "xtask") {
        const rustfmt = "@@rules_rust++rust+rustfmt_nightly-2026-04-16__aarch64-apple-darwin_tools//:rustfmt_bin";
        const rustfmtLib = "@@rules_rust++rust+rustfmt_nightly-2026-04-16__aarch64-apple-darwin_tools//:rustc_lib";
        const rustfmtLinux = "@@rules_rust++rust+rustfmt_nightly-2026-04-16__x86_64-unknown-linux-gnu_tools//:rustfmt_bin";
        const rustfmtLinuxLib = "@@rules_rust++rust+rustfmt_nightly-2026-04-16__x86_64-unknown-linux-gnu_tools//:rustc_lib";
        unitData.push("//:workspace_runfiles");
        unitData.push(rustfmtLib);
        unitData.push(rustfmt);
        unitData.push("tests/rustfmt_host.sh");
        unitData.push(rustfmtLinuxLib);
        unitData.push(rustfmtLinux);
        unitEnv.push(`        "RUSTFMT": "$(rootpath tests/rustfmt_host.sh)",`);
        unitEnv.push(`        "RUSTFMT_DARWIN": "$(rootpath ${rustfmt})",`);
        unitEnv.push(`        "RUSTFMT_LINUX": "$(rootpath ${rustfmtLinux})",`);
        unitEnv.push(`        "WORKSPACE_ROOT": ".",`);
      }
      const unitRustcEnv = [
        cargoPackageVersionEnv(pkg),
        `        "CARGO_MANIFEST_DIR": ${q(cargoManifestDir)},`,
        ...generatedAuthorityBridgeRustcEnv(key),
      ];
      if (key === "meerkat") {
        unitRustcEnv.push(
          `        "MEERKAT_AGENT_FACTORY_POLICY_BRIDGE_SYMBOL_SUFFIX": ${q(agentFactoryBridgeSymbolSuffix)},`,
        );
      }
      // A `#[path = "../../tests/..."]` module reached from `src/` (meerkat-mob's
      // runtime tests include the shared placement fixture) compiles into the
      // unit test but lives outside the `src/**` glob. Follow the module graph
      // from the crate root and name every in-package source the glob misses.
      // An include that leaves the package has no Bazel owner on this path and
      // fails generation loudly instead of failing rustc on the executor.
      const unitExtraSrcs = testSourceInputs(target, pkg, dir).paths.filter(
        (path) => !path.startsWith("src/"),
      );
      const unitSrcsExpr = unitExtraSrcs.length
        ? `glob(["src/**/*.rs"]) + ${listExpr(unitExtraSrcs, 8)}`
        : srcsExpr;
      const unitAttrs = [
        `    name = ${q(unitName)},`,
        `    aliases = ${aliasesExpr.replace(`aliases(package_name = ${q(packageDirForKey(key))})`, `aliases(\n        package_name = ${q(packageDirForKey(key))},\n        normal = True,\n        normal_dev = True,\n        proc_macro = True,\n        proc_macro_dev = True,\n    )`)},`,
        `    crate_name = ${q(crateName(target.name))},`,
        `    crate_root = ${q(relative(dir, target.src_path))},`,
        `    crate_features = ${listExpr(crateFeaturesFor(key, pkg))},`,
        `    edition = "2024",`,
        `    compile_data = ${compileDataExpr},`,
        `    srcs = ${unitSrcsExpr},`,
        `    visibility = ${rustTargetVisibility(key)},`,
        `    rustc_env = {\n${unitRustcEnv.join("\n")}\n    },`,
        `    tags = ${listExpr(["fast", "unit"])},`,
        `    size = ${q(unitSize)},`,
        `    timeout = ${q(unitTimeout)},`,
        ...(UNIT_TEST_SHARDS.has(key) ? [`    shard_count = ${UNIT_TEST_SHARDS.get(key)},`] : []),
        ...(unitNeedsNetwork ? [`    exec_properties = {"test.network": "external"},`] : []),
        `    data = ${listExpr([...new Set(unitData)].sort())},`,
        `    env = {\n${unitEnv.join("\n")}\n    },`,
        `    proc_macro_deps = ${unitProcExpr},`,
        `    deps = ${unitDepsExpr},`,
      ];
      const unitBridgeRustcFlags = generatedAuthorityBridgeRustcFlags(key);
      if (unitBridgeRustcFlags.length) {
        const editionIndex = unitAttrs.indexOf(`    edition = "2024",`);
        unitAttrs.splice(
          editionIndex + 1,
          0,
          `    rustc_flags = ${listExpr(unitBridgeRustcFlags)},`,
        );
      }
      const moduleTargets = UNIT_TEST_MODULE_TARGETS.get(key) ?? [];
      if (moduleTargets.length) {
        const sizeIndex = unitAttrs.indexOf(`    size = ${q(unitSize)},`);
        unitAttrs.splice(
          sizeIndex + 1,
          0,
          `    args = ${listExpr(moduleTargets.flatMap((spec) => ["--skip", spec.filter]))},`,
        );
      }
      rules.push(`rust_test(\n${unitAttrs.join("\n")}\n)`);
      fastTestLabels.push(`//${relative(root, dir)}:${unitName}`);
      packageFastTests.push(`:${unitName}`);
      for (const spec of moduleTargets) {
        needsShellTestLoad = true;
        // A module target runs the unit binary from a shell script, not as a
        // rust_test, so it names the manifest directory itself, as rules_rust
        // does in a rust_test's run environment: rows that read their
        // crate's sources look them up under CARGO_MANIFEST_DIR.
        const moduleEnv = [
          ...unitEnv,
          `        "CARGO_MANIFEST_DIR": ${q(relative(root, dir).replaceAll("\\", "/"))},`,
        ];
        const moduleAttrs = [
          `    name = ${q(spec.name)},`,
          `    srcs = ${listExpr([UNIT_TEST_MODULE_RUNNER])},`,
          `    args = ${listExpr([`$(rootpath :${unitName})`, spec.filter])},`,
          `    tags = ${listExpr(["fast", "unit"])},`,
          `    size = ${q(unitSize)},`,
          `    timeout = ${q(unitTimeout)},`,
          `    data = ${listExpr([`:${unitName}`, ...[...new Set(unitData)].sort()])},`,
          `    env = {\n${moduleEnv.join("\n")}\n    },`,
        ];
        rules.push(`sh_test(\n${moduleAttrs.join("\n")}\n)`);
        fastTestLabels.push(`//${relative(root, dir)}:${spec.name}`);
        packageFastTests.push(`:${spec.name}`);
      }
    }
    for (const spec of filteredNativeTests) {
      const filteredAttrs = [...rustTestBaseAttrs];
      filteredAttrs[0] = `    name = ${q(spec.name)},`;
      filteredAttrs.splice(
        filteredAttrs.length - 1,
        0,
        `    args = ${listExpr(["--exact", spec.testName, "--ignored", "--nocapture"])},`,
        `    tags = ${listExpr(spec.tags)},`,
        `    size = "large",`,
        `    data = ${listExpr(spec.data)},`,
        `    env = {\n${spec.env.join("\n")}\n    },`,
        `    proc_macro_deps = ${procExpr},`,
      );
      rules.push(`${rule}(\n${filteredAttrs.join("\n")}\n)`);
      e2eSystemTestLabels.push(`//${relative(root, dir)}:${spec.name}`);
    }
  }

  const packageSurfaceSpecs = surfaceFeatureVariantSpecs.filter((spec) => spec.packageKey === key);
  if (packageSurfaceSpecs.length) {
    const externalNormal = `all_crate_deps(\n        package_name = ${q(packageDirForKey(key))},\n        normal = True,\n    )`;
    const externalProc = `all_crate_deps(\n        package_name = ${q(packageDirForKey(key))},\n        proc_macro = True,\n    )`;
    const procMacroDeps = localDeps(pkg, true);
    const procExpr = procMacroDeps.length
      ? `${listExpr(procMacroDeps)} + ${externalProc}`
      : externalProc;
    const aliasesExpr = `aliases(package_name = ${q(packageDirForKey(key))})`;
    const packageBuildTargets = pkg.targets.filter((target) => {
      const rule = targetRule(target);
      return (rule === "rust_library" || rule === "rust_binary") &&
        !target.kind.includes("bench") &&
        !target.kind.includes("example");
    });
    for (const spec of packageSurfaceSpecs) {
      const optionalExternal = optionalExternalDeps(pkg, spec.features);
      const explicitNames = spec.targetNames ? new Set(spec.targetNames) : null;
      const selectedTargets = packageBuildTargets.filter((target) =>
        explicitNames ? explicitNames.has(target.name) : true
      );
      if (explicitNames && libOrMacro && !selectedTargets.some((target) => target.name === libOrMacro.name)) {
        selectedTargets.unshift(libOrMacro);
      }
      const libVariantNames = new Map();
      for (const target of selectedTargets) {
        if (target.kind.includes("proc-macro") || target.kind.includes("lib")) {
          libVariantNames.set(target.name, `${crateName(target.name)}_${spec.name}`);
        }
      }
      const primaryLibVariantName = libOrMacro ? libVariantNames.get(libOrMacro.name) : null;
      for (const target of selectedTargets) {
        const rule = targetRule(target);
        if (rule !== "rust_library" && rule !== "rust_binary") continue;
        const targetCompileData = compileData(target, dir, false);
        const compileDataExpr = `${listExpr(targetCompileData.paths, 8)}${
          targetCompileData.labels.length ? ` + ${listExpr(targetCompileData.labels, 8)}` : ""
        }`;
        const name = target.kind.includes("proc-macro") || target.kind.includes("lib")
          ? `${crateName(target.name)}_${spec.name}`
          : `${crateName(target.name)}_${spec.name}_bin`;
        const localDependencyLabels = target.kind.includes("bin") && primaryLibVariantName
          ? [...new Set([`:${primaryLibVariantName}`, ...localDeps(pkg, false, true, key, spec.features)])]
          : target.kind.includes("bin")
          ? localDeps(pkg, false, true, key, spec.features)
          : localDeps(pkg, false, false, key, spec.features);
        const targetDeps = shouldRewriteAgentFactoryDepsFor(key, false)
          ? rewriteAgentFactoryDeps(localDependencyLabels)
          : localDependencyLabels;
        const depsWithOptionalExternal = [...new Set([...targetDeps, ...optionalExternal])].sort();
        const depsExpr = depsWithOptionalExternal.length
          ? `${listExpr(depsWithOptionalExternal)} + ${externalNormal}`
          : externalNormal;
        const attrs = [
          `    name = ${q(name)},`,
          `    aliases = ${aliasesExpr},`,
          `    crate_name = ${q(crateName(target.name))},`,
          `    crate_root = ${q(relative(dir, target.src_path))},`,
          `    crate_features = ${listExpr(spec.features)},`,
          `    edition = "2024",`,
          `    compile_data = ${compileDataExpr},`,
          `    srcs = glob(["src/**/*.rs"]),`,
          `    visibility = ${rustTargetVisibility(key)},`,
        ];
        if (rule === "rust_binary") {
          const rustcEnv = [
            cargoPackageVersionEnv(pkg),
            `        "CARGO_BIN_NAME": ${q(target.name)},`,
            `        "CARGO_MANIFEST_DIR": ${q(relative(root, dir) || ".")},`,
          ];
          if (key === "meerkat") {
            rustcEnv.push(
              `        "MEERKAT_AGENT_FACTORY_POLICY_BRIDGE_SYMBOL_SUFFIX": ${q(agentFactoryBridgeSymbolSuffix)},`,
            );
          }
          attrs.push(
            `    rustc_env = {\n${rustcEnv.join("\n")}\n    },`,
          );
        } else {
          const rustcEnv = [
            cargoPackageVersionEnv(pkg),
            `        "CARGO_MANIFEST_DIR": ${q(relative(root, dir) || ".")},`,
          ];
          if (key === "meerkat") {
            rustcEnv.push(
              `        "MEERKAT_AGENT_FACTORY_POLICY_BRIDGE_SYMBOL_SUFFIX": ${q(agentFactoryBridgeSymbolSuffix)},`,
            );
          }
          attrs.push(`    rustc_env = {\n${rustcEnv.join("\n")}\n    },`);
        }
        attrs.push(
          `    tags = ${listExpr(["buildbuddy", "feature-matrix", "surface"])},`,
          `    proc_macro_deps = ${procExpr},`,
          `    deps = ${depsExpr},`,
        );
        rules.push(`${rule}(\n${attrs.join("\n")}\n)`);
        surfaceFeatureMatrixLabels.push(`//${relative(root, dir)}:${name}`);
      }
    }
  }

  if (key === "meerkat-schedule" && libOrMacro) {
    const scheduleMachineSchemaCompileData = compileData(libOrMacro, dir, false);
    const scheduleMachineSchemaCompileDataExpr = `${listExpr(scheduleMachineSchemaCompileData.paths, 8)}${
      scheduleMachineSchemaCompileData.labels.length
        ? ` + ${listExpr(scheduleMachineSchemaCompileData.labels, 8)}`
        : ""
    }`;
    rules.push(`rust_library(
    name = "meerkat_schedule_machine_schema_exports",
    aliases = aliases(package_name = "crates/meerkat-schedule"),
    crate_name = "meerkat_schedule",
    crate_root = "src/lib.rs",
    crate_features = ${listExpr(crateFeaturesFor(key, pkg, ["machine-schema-exports"]))},
    edition = "2024",
    compile_data = ${scheduleMachineSchemaCompileDataExpr},
    srcs = glob(["src/**/*.rs"]),
    visibility = ["//crates/meerkat-machine-codegen:__pkg__"],
    proc_macro_deps = [
        "//crates/meerkat-machine-dsl:meerkat_machine_dsl",
    ] + all_crate_deps(
        package_name = "crates/meerkat-schedule",
        proc_macro = True,
    ),
    deps = [
        "//crates/meerkat-capabilities:meerkat_capabilities",
        "${packageLabel(byName.get("meerkat-core"))}",
        "//crates/meerkat-machine-schema:meerkat_machine_schema",
        "//crates/meerkat-skills:meerkat_skills",
    ] + all_crate_deps(
        package_name = "crates/meerkat-schedule",
        normal = True,
    ),
)`);
    rules.push(`rust_library(
    name = "meerkat_schedule_machine_schema_exports_agent_factory_build",
    aliases = aliases(package_name = "crates/meerkat-schedule"),
    crate_name = "meerkat_schedule",
    crate_root = "src/lib.rs",
    crate_features = ${listExpr(crateFeaturesFor(key, pkg, ["machine-schema-exports"]))},
    edition = "2024",
    compile_data = ${scheduleMachineSchemaCompileDataExpr},
    srcs = glob(["src/**/*.rs"]),
    visibility = ["//crates/meerkat-machine-codegen:__pkg__"],
    proc_macro_deps = [
        "//crates/meerkat-machine-dsl:meerkat_machine_dsl",
    ] + all_crate_deps(
        package_name = "crates/meerkat-schedule",
        proc_macro = True,
    ),
    deps = [
        "//crates/meerkat:meerkat_capabilities_agent_factory_build",
        "//crates/meerkat:meerkat_core_agent_factory_build",
        "//crates/meerkat:meerkat_machine_schema_agent_factory_build",
        "//crates/meerkat:meerkat_skills_agent_factory_build",
    ] + all_crate_deps(
        package_name = "crates/meerkat-schedule",
        normal = True,
    ),
)`);
  }

  if (key === "xtask") {
    needsShellTestLoad = true;
    const rustfmt = "@@rules_rust++rust+rustfmt_nightly-2026-04-16__aarch64-apple-darwin_tools//:rustfmt_bin";
    const rustfmtLib = "@@rules_rust++rust+rustfmt_nightly-2026-04-16__aarch64-apple-darwin_tools//:rustc_lib";
    const rustfmtLinux = "@@rules_rust++rust+rustfmt_nightly-2026-04-16__x86_64-unknown-linux-gnu_tools//:rustfmt_bin";
    const rustfmtLinuxLib = "@@rules_rust++rust+rustfmt_nightly-2026-04-16__x86_64-unknown-linux-gnu_tools//:rustc_lib";
    // The canonical TLC lane runs as fifty-four parts, so each fits a CI job
    // limit and the machine-authority lane runs them in parallel: the
    // machine-verify sweep plus adaptive witness, and fifty-three hand-written
    // audit shards. `make machine-verify` runs all of them (`--part all`).
    // Each part reserves its share of a c3d-standard-30 executor, so the
    // BuildBuddy pool does not pack it with a heavy cargo-equivalent action,
    // and sizes TLC to that reservation (workers, heap) rather than to the
    // whole machine it may share.
    // The sweep's per-run cap is nightly.yml's (machine-verify job,
    // TLC_RUN_CAP_SECS), for the reason given there: SessionDocumentMachine's
    // ci.cfg generates about 156 million states and does not fit the
    // checker's default 900 s on every runner. With four workers it took
    // 551 s on a 192-core host and was killed at 900 s on an n2d-standard-64
    // executor (115.8 of 156.2 million states generated, beside three other
    // runs of the sweep: about 1,215 s projected). A run that reaches the cap
    // still fails as TLC INCOMPLETE.
    for (const [name, part, cpu, memory, tlcEnv] of [
      ["machine_verify_all_tlc_test", "machine-verify", "16", "48GB",
        `"TLC_WORKERS": "16",
        "TLC_HEAP_BUDGET_MB": "40000",
        "TLC_RUN_CAP_SECS": "1800",`],
      ["machine_verify_audits_a_tlc_test", "audits-a", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_b_tlc_test", "audits-b", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_c_tlc_test", "audits-c", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_d_tlc_test", "audits-d", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_e_tlc_test", "audits-e", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_f_tlc_test", "audits-f", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_g_tlc_test", "audits-g", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_h_tlc_test", "audits-h", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_i_tlc_test", "audits-i", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_j_tlc_test", "audits-j", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_k_tlc_test", "audits-k", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_l_tlc_test", "audits-l", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_m_tlc_test", "audits-m", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_n_tlc_test", "audits-n", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_o_tlc_test", "audits-o", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_q_tlc_test", "audits-q", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_r_tlc_test", "audits-r", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_s_tlc_test", "audits-s", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_t_tlc_test", "audits-t", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_u_tlc_test", "audits-u", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_v_tlc_test", "audits-v", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_w_tlc_test", "audits-w", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_x_tlc_test", "audits-x", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_y_tlc_test", "audits-y", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_z_tlc_test", "audits-z", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_aa_tlc_test", "audits-aa", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_ab_tlc_test", "audits-ab", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_ac_tlc_test", "audits-ac", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_ad_tlc_test", "audits-ad", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_ae_tlc_test", "audits-ae", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_af_tlc_test", "audits-af", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_ag_tlc_test", "audits-ag", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_ah_tlc_test", "audits-ah", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_ai_tlc_test", "audits-ai", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_aj_tlc_test", "audits-aj", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_ak_tlc_test", "audits-ak", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_al_tlc_test", "audits-al", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_am_tlc_test", "audits-am", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_an_tlc_test", "audits-an", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_ao_tlc_test", "audits-ao", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_ap_tlc_test", "audits-ap", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_aq_tlc_test", "audits-aq", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_as_tlc_test", "audits-as", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_at_tlc_test", "audits-at", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_au_tlc_test", "audits-au", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_av_tlc_test", "audits-av", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_ax_tlc_test", "audits-ax", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_ay_tlc_test", "audits-ay", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_az_tlc_test", "audits-az", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_ba_tlc_test", "audits-ba", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_bb_tlc_test", "audits-bb", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_bc_tlc_test", "audits-bc", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
      ["machine_verify_audits_bd_tlc_test", "audits-bd", "8", "24GB",
        `"TLC_WORKERS": "8",
        "JAVA_TOOL_OPTIONS": "-Xmx16g",`],
    ]) {
      rules.push(`sh_test(
    name = "${name}",
    srcs = ["tests/machine_verify_all_tlc_test.sh"],
    args = ["$(rootpath :xtask_bin)", "--part", "${part}"],
    data = [
        ":xtask_bin",
        "//:workspace_runfiles",
        "tests/rustfmt_host.sh",
        "${rustfmtLib}",
        "${rustfmt}",
        "${rustfmtLinuxLib}",
        "${rustfmtLinux}",
    ],
    env = {
        "RUSTFMT": "$(rootpath tests/rustfmt_host.sh)",
        "RUSTFMT_DARWIN": "$(rootpath ${rustfmt})",
        "RUSTFMT_LINUX": "$(rootpath ${rustfmtLinux})",
        ${tlcEnv}
    },
    exec_properties = {
        "EstimatedCPU": "${cpu}",
        "EstimatedMemory": "${memory}",
    },
    size = "enormous",
    timeout = "eternal",
    tags = [
        "buildbuddy",
        "required-feature",
    ],
)`);
    }
  }

  if (rules.length === 0) continue;
  checkMcpFixtureEnv(pkg, rules);
  if (packageFastTests.length) {
    rules.push(`test_suite(\n    name = "fast_tests",\n    tests = ${listExpr(packageFastTests.sort())},\n)`);
  }
  if (!checkOnly) mkdirSync(dir, { recursive: true });
  const externalTestSources = externalTestSourcesByOwner.get(pkg.id);
  const inheritsWorkspaceLints = packageInheritsWorkspaceLints(pkg);
  const packageRules = inheritsWorkspaceLints ? rules.map(withWorkspaceLintFlags) : rules;
  writeGenerated(
    resolve(dir, "BUILD.bazel"),
    [
      `load("@crates//:defs.bzl", "aliases", "all_crate_deps")`,
      `load("@rules_rust//rust:defs.bzl", ${[...loads].sort().map(q).join(", ")})`,
      ...(needsShellTestLoad ? [`load("@rules_shell//shell:sh_test.bzl", "sh_test")`] : []),
      ...(inheritsWorkspaceLints ? [WORKSPACE_LINTS_LOAD] : []),
      "",
      `filegroup(`,
      `    name = "cargo_manifest",`,
      `    srcs = ["Cargo.toml"],`,
      `    visibility = ["//visibility:public"],`,
      `)`,
      "",
      `filegroup(`,
      `    name = "package_runfiles",`,
      `    srcs = glob(["Cargo.toml", "**/*"], exclude = ["BUILD", "BUILD.bazel"], allow_empty = True),`,
      `    visibility = ["//visibility:public"],`,
      `)`,
      "",
      `# This package's BUILD file, for the cargo-equivalent lanes' workspace copy.`,
      `filegroup(`,
      `    name = "build_file",`,
      `    srcs = ["BUILD.bazel"],`,
      `    visibility = ["//visibility:public"],`,
      `)`,
      "",
      ...(externalTestSources
        ? [
            `exports_files(`,
            `    ${listExpr([...externalTestSources.paths].sort(), 8)},`,
            `    visibility = ${listExpr([...externalTestSources.visibility].sort(), 8)},`,
            `)`,
            "",
          ]
        : []),
      ...packageRules,
      "",
    ].join("\n\n"),
  );
}

// A product crate's BUILD file: its manifest as a source of the package, so
// crate_universe can read the workspace member, its files for the
// cargo-equivalent lanes' workspace copy, and no rule.
for (const pkg of productPackages) {
  const product = productRoots.find((productRoot) =>
    relative(root, dirname(pkg.manifest_path)).split(sep).join("/").startsWith(`${productRoot}/`),
  );
  writeGenerated(
    resolve(dirname(pkg.manifest_path), "BUILD.bazel"),
    [
      `# ${pkg.name} belongs to ${product}/, which builds with Cargo only: no Bazel`,
      "# target builds it. Its manifest is a workspace member manifest that",
      "# crate_universe reads (MODULE.bazel crate.from_cargo), and the",
      "# cargo-equivalent lanes copy its files with the workspace (Cargo reads",
      "# every member).",
      'exports_files(["Cargo.toml"])',
      "",
      "filegroup(",
      '    name = "package_runfiles",',
      '    srcs = glob(["Cargo.toml", "**/*"], exclude = ["BUILD", "BUILD.bazel"], allow_empty = True),',
      '    visibility = ["//visibility:public"],',
      ")",
      "",
      "# This package's BUILD file, for the cargo-equivalent lanes' workspace copy.",
      "filegroup(",
      '    name = "build_file",',
      '    srcs = ["BUILD.bazel"],',
      '    visibility = ["//visibility:public"],',
      ")",
    ].join("\n"),
  );
}

writeWorkspaceLintsBzl();
writeRootBuild(
  [...new Set(fastTestLabels)].sort(),
  [...new Set(e2eSystemTestLabels)].sort(),
  [...new Set(surfaceFeatureMatrixLabels)].sort(),
);
if (mcpFixtureViolations.length) {
  console.error(
    `rust_test targets of crates that dev-depend on ${MCP_TEST_SERVER_CRATE} lack ${MCP_TEST_SERVER_ENV}: ${mcpFixtureViolations.join(", ")}`,
  );
  process.exit(1);
}
if (checkOnly && staleFileCount > 0) {
  console.error(`${staleFileCount} generated Bazel file(s) are stale; run node scripts/generate-bazel-rust-builds.mjs`);
  process.exit(1);
}
