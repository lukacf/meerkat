# meerkat-authorization

Process-local generated grant authority for Meerkat.

## Testing

The standalone tests enable the non-shipping transition diagnostics:

```sh
cargo test --features transition-exclusivity-checks
```

Workspace tests additionally require `workspace-tests`; use the repository’s
`./scripts/repo-cargo` wrapper and metadata-derived test selection there.
