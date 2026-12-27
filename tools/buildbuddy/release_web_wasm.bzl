"""An offline Cargo release link, separate from wasm-pack's packaging tools."""

# Bazel fetches the exact crates Cargo.lock names and checks their digests on
# the submitter. The executor sees only these archives, not the submitter's
# Cargo home, credentials, registry index or any cached compilation products.
def _archives_impl(repo):
    pending = []
    for block in repo.read(repo.attr.lock).split("[[package]]")[1:]:
        fields = {}
        for line in block.strip().splitlines():
            if line.startswith("dependencies = "):
                break
            key, _, value = line.partition(" = ")
            if key in ("name", "version", "source", "checksum"):
                fields[key] = json.decode(value)
        if "source" not in fields:
            continue
        if fields["source"] != "registry+https://github.com/rust-lang/crates.io-index":
            fail("unsupported Cargo registry for " + fields["name"])
        name = fields["name"]
        archive = name + "-" + fields["version"] + ".crate"
        if "/" in archive or not fields.get("checksum"):
            fail("invalid or unpinned Cargo archive " + archive)
        pending.append(repo.download(
            url = "https://static.crates.io/crates/" + name + "/" + archive,
            output = archive,
            sha256 = fields["checksum"],
            block = False,
        ))
    for download in pending:
        download.wait()
    repo.file("BUILD.bazel", """
filegroup(name = "archives", srcs = glob(["*.crate"]), visibility = ["//visibility:public"])
""")

web_wasm_archives = repository_rule(
    implementation = _archives_impl,
    attrs = {"lock": attr.label(mandatory = True, allow_single_file = True)},
)

# Cargo discovers workspace targets before selecting the runtime. Keep every
# member's manifests and Rust targets, plus embedded files from Core. No other
# checkout, build directory, SDK installation or root-level dotfiles.
def _is_source(path):
    if path in [
        ".cargo/config.toml",
        "Cargo.toml",
        "Cargo.lock",
        "rust-toolchain.toml",
        "scripts/release-web-sdk-rustc-wrapper",
        "sdks/web/scripts/wasm-rustflags.mjs",
        "sdks/web/scripts/wasm-stack.mjs",
    ]:
        return True
    if "/." in path or "/target/" in path or "/node_modules/" in path:
        return False
    # The facade embeds these tracked symlinks by their crate-local names.
    if path.startswith("crates/meerkat/embedded_skills/"):
        return path.endswith(".md")
    if path.startswith("crates/") and ("/skills/" in path or "/src/" in path):
        return path.endswith((".rs", ".md", ".toml", ".fragment", ".json", ".template"))
    if path.startswith(("crates/", "meta/crates/", "connect/crates/", "tests/integration/", "tests/fixtures/")):
        return path.endswith(("/Cargo.toml", ".rs"))
    return False

def _release_web_wasm_impl(ctx):
    wasm = ctx.actions.declare_file("meerkat_web_runtime.wasm")
    metrics = ctx.actions.declare_file("meerkat_web_runtime.metrics.json")
    sources = [f for f in ctx.files.workspace if _is_source(f.short_path)]
    # rules_rust declares the host's gcc-ld/ld.lld in :rust-lld's data,
    # alongside the primary executable. Cargo uses it to link build scripts.
    tools = depset(
        direct = ctx.files.tools,
        transitive = [t[DefaultInfo].default_runfiles.files for t in ctx.attr.tools],
    ).to_list()
    cargo = [f for f in tools if f.basename == "cargo"][0]
    std = [f for f in tools if "/wasm32-unknown-unknown/lib/libcore-" in f.path and f.path.endswith(".rlib")][0]
    ctx.actions.run(
        mnemonic = "ReleaseWebWasm",
        progress_message = "Linking the Web SDK release module for wasm32-unknown-unknown",
        executable = ctx.file.python,
        inputs = sources + ctx.files.archives + [ctx.file.builder],
        tools = tools + [ctx.file.node, ctx.file.python],
        arguments = [
            "-I",
            "-B",
            ctx.file.builder.path,
            cargo.path,
            std.dirname,
            ctx.file.node.path,
            ctx.files.archives[0].dirname,
            wasm.path,
            metrics.path,
        ],
        outputs = [wasm, metrics],
        execution_requirements = {"block-network": "1"},
    )
    return [DefaultInfo(files = depset([wasm, metrics]))]

release_web_wasm = rule(
    implementation = _release_web_wasm_impl,
    attrs = {
        "archives": attr.label(mandatory = True),
        "builder": attr.label(allow_single_file = True, mandatory = True),
        "node": attr.label(allow_single_file = True, cfg = "exec", mandatory = True),
        "python": attr.label(allow_single_file = True, cfg = "exec", mandatory = True),
        "tools": attr.label_list(cfg = "exec", mandatory = True),
        "workspace": attr.label(mandatory = True),
    },
)
