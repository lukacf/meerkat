"""Link the real bridge build scripts across two worktrees sharing one Cargo target."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[1]
AUTHORITY = "MEERKAT_GENERATED_AUTHORITY_BRIDGE_SYMBOL_SUFFIX"
FACTORY = "MEERKAT_AGENT_FACTORY_POLICY_BRIDGE_SYMBOL_SUFFIX"
CORE = "meerkat-core"
CLIENTS = {
    "meerkat": FACTORY,
    "meerkat-live": AUTHORITY,
    "meerkat-mob": AUTHORITY,
    "meerkat-runtime": AUTHORITY,
    "meerkat-session": AUTHORITY,
}


def fixture(tree):
    """Use minimal crate bodies so the link check needs no registry or application build."""
    def write(name, contents):
        path = tree / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(contents, encoding="utf-8")

    for name in (".cargo/config.toml", "scripts/repo-cargo", "rust-toolchain.toml"):
        (tree / name).parent.mkdir(exist_ok=True)
        shutil.copy2(ROOT / name, tree / name)
    write("Cargo.toml", '[workspace]\nmembers = ["crates/*", "probe"]\nresolver = "3"\n')
    for name in [CORE, *CLIENTS]:
        prefix = f"crates/{name}"
        dependency = "" if name == CORE else '[dependencies]\nmeerkat-core = { path = "../meerkat-core" }\n'
        write(f"{prefix}/Cargo.toml", f"""[package]
name = "{name}"
version = "1.0.0"
edition = "2024"
[features]
default = ["__meerkat_facade_agent_factory_build", "__meerkat_generated_authority_bridge"]
__meerkat_facade_agent_factory_build = []
__meerkat_generated_authority_bridge = []
{dependency}""")
        shutil.copy2(ROOT / prefix / "build.rs", tree / prefix / "build.rs")
        if name == CORE:
            body = "pub fn linked() {}\n"
            for symbol in (AUTHORITY, FACTORY):
                body += f'''#[unsafe(export_name=concat!("{symbol}_",env!("{symbol}")))]
pub extern "C" fn {symbol.lower()}() -> i32 {{ 7 }}
'''
        else:
            symbol = CLIENTS[name]
            body = f'''unsafe extern "C" {{
    #[link_name=concat!("{symbol}_",env!("{symbol}"))]
    fn bridge() -> i32;
}}
pub fn check() {{
    meerkat_core::linked();
    assert_eq!(unsafe {{ bridge() }}, 7);
}}
'''
        write(f"{prefix}/src/lib.rs", body)

    deps = "".join(f'{name} = {{ path = "../crates/{name}" }}\n' for name in CLIENTS)
    write("probe/Cargo.toml", '[package]\nname="probe"\nversion="1.0.0"\nedition="2024"\n[dependencies]\n' + deps)
    checks = "".join(name.replace("-", "_") + "::check();\n" for name in CLIENTS)
    write("probe/src/main.rs", "fn main() {\n" + checks + "}\n")


class BridgeWorktrees(unittest.TestCase):
    def test_shared_target(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            first, second = root / "first", root / "second"
            first.mkdir()
            fixture(first)

            def git(*args):
                subprocess.run(["git", "-c", "core.hooksPath=/dev/null", *args], cwd=first, check=True)

            git("init", "-q")
            git("add", "-f", ".")
            git("-c", "user.name=Fixture", "-c", "user.email=fixture@localhost",
                "-c", "commit.gpgsign=false", "commit", "-qm", "Bridge fixture")
            git("worktree", "add", "--detach", "-q", str(second))
            env = {**os.environ, "CARGO_TARGET_DIR": str(root / "target"),
                   "CARGO_HOME": str(root / "cargo"), "RUST_LANE_ID": "bridge-test",
                   "CARGO_INCREMENTAL": "0", "CARGO_NET_OFFLINE": "true"}

            def build(tree, package):
                cmd = ["./scripts/repo-cargo", "build", "--offline", "-j1", "-p", package,
                       "--message-format=json"]
                output = subprocess.check_output(cmd, cwd=tree, env=env, text=True)
                data = [json.loads(line) for line in output.splitlines()]
                exports = [dict(row["env"]) for row in data if row["reason"] == "build-script-executed"]
                producer, = [e for e in exports if AUTHORITY in e and FACTORY in e]
                if package == "probe":
                    artifact, = [row for row in data if row["reason"] == "compiler-artifact"
                                 and row["target"]["name"] == "probe"]
                    subprocess.run([artifact["executable"]], cwd=tree, check=True)
                return producer, [row["fresh"] for row in data if row["reason"] == "compiler-artifact"]

            # Leave only the producer cached. The second checkout introduces all consumers.
            before, _ = build(first, CORE)
            after, _ = build(second, "probe")
            for symbol in (AUTHORITY, FACTORY):
                self.assertNotEqual(before[symbol], after[symbol])
            same, freshness = build(second, "probe")
            self.assertEqual(after, same)
            self.assertTrue(freshness and all(freshness))
            restored, _ = build(first, "probe")
            self.assertEqual(before, restored)


if __name__ == "__main__":
    unittest.main()
