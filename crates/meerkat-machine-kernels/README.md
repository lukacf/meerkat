# meerkat-machine-kernels

Generated execution kernels and contract helpers for Meerkat state machines.

Run the package tests with their verification features enabled:

```sh
cargo test --features test-oracle,transition-exclusivity-checks,typed-records
```

`transition-exclusivity-checks` is off by default. When enabled, generated
Rust dispatch in builds with debug assertions checks for overlapping arms
before updating state or emitting effects. Release dispatch is unchanged.
The checks supplement the generated TLA+ models and bounded TLC verification.
