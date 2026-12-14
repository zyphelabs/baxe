## 0.2.0 (2026-12-14)

### Breaking Changes

#### Improve compile-time and runtime performance of generated errors and trim core dependencies.

- Emit `f.write_str` for literal-only messages and local shared formatting helpers for common simple format strings, reducing rustc expansion and release codegen work while preserving outer formatter flags.
- Use wildcard patterns (`Self::Variant(..)` / `Self::Variant { .. }`) for provably binding-independent metadata expressions in `BackendError` implementations.
- Avoid duplicate message formatting when `logMessageWith` is enabled, skip eager string allocation when combined with `hideMessage`, and delegate `IntoResponse` directly to `BaxeError`.
- Reuse owned `String` error tags in `BaxeError::new` without re-allocating via `FromStr`, while preserving `FromStr` parsing for custom tag types.
- Reduce intermediate allocations in `baxe-derive` macro expansion.
- Trim `axum` features to `json` only, move `serde_json` to `dev-dependencies`, and enable Cargo workspace `resolver = "2"`.

## 0.1.7 (2026-09-22)

### Fixes

#### Speed up Baxe macro expansion.

Reuse field bindings, preallocate output collections, and parse attribute options
directly from tokens. Generate direct
`write!` calls instead of allocating intermediate formatted strings.

Correctly parse `logMessageWith` with or without spaces around `=` and report
malformed macro inputs as compiler diagnostics. The documented macro syntax and
public API remain unchanged.
