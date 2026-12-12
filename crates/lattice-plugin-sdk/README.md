# lattice-plugin-sdk

Helpers for writing [lattice](https://github.com/dhruvasagar/lattice) plugins as
WebAssembly components: typed config shapes, event payloads, options, and
assistant-tool inputs.

This is a convenience layer, not the API. The API is WIT — see
[`lattice-wit`](https://crates.io/crates/lattice-wit). You can write a plugin
without this crate; you will just hand-build the value trees that
`#[derive(ConfigShape)]` builds for you.

## Use

```toml
[dependencies]
lattice-plugin-sdk = "0.10"
```

```rust
use lattice_plugin_sdk::ConfigShape;

/// A plugin's options, declared as a Rust struct rather than assembled as a
/// nested value tree by hand.
#[derive(ConfigShape)]
struct Options {
    enabled: bool,
    max_results: i64,
    separator: String,
}
```

The derive produces both the *schema* the editor reads to type-check and
document your options, and the flattening into the arena representation the
config seam takes across the component boundary.

### Events and options

```rust
use lattice_plugin_sdk::{PluginEvent, PluginOption};
```

- `#[derive(PluginEvent)]` turns a serde struct into a typed event: `NAME` (the
  wire name, set with `#[event(name = "plugin.event")]`), `DOC`, and
  MessagePack `encode` / `decode`. `try_decode::<E>(name, payload)` is the
  subscriber side: `None` when the event is not an `E`, otherwise the decoded
  value or a `DecodeError`.
- `#[derive(PluginOption)]` turns a struct into one registered option: `NAME`,
  `DOC`, `DEFAULT` and `KIND`. `parse_option::<O>(s)` parses a `get-option`
  string into the option's Rust value, or an `OptionParseError`.

### Assistant tools: `llm`

`lattice_plugin_sdk::llm::input_schema::<T>()` writes a `ConfigShape` struct as
the JSON Schema an `llm-tools` plugin declares for a tool, and
`llm::parse_args::<T>(args)` reads the model's JSON arguments back into the
struct, with an error that names the field. One struct is both the schema and
the parse, so they cannot drift.

### One file: `manifest!`

```rust
lattice_plugin_sdk::manifest!(
    r#"
    id = "my-plugin"
    provides = ["config"]
    capabilities = ["fs:write:{my-plugin.directory|~/notes}"]
    min_lattice = "0.9.11"
    "#
);
```

The manifest — the same TOML a `plugin.toml` holds — is embedded in the
component as the `lattice-manifest` custom section, so the `.wasm` is the
whole plugin. It builds under `#![deny(unsafe_code)]`. Embedded manifests are
read by lattice 0.9.11 and later; declare `min_lattice` so an older editor
refuses the plugin by name rather than not finding it.

## The version is the ABI generation

This crate shares one version with `lattice-wit` and
`lattice-plugin-sdk-derive`, and its `major.minor` is always the WIT package's:

```
lattice-plugin-sdk = "0.10"   ⟺   package lattice:plugin-host@0.10.x
```

It carries the number even though it has no `lattice-wit` dependency and is
WIT-agnostic Rust. The coupling is real but semantic rather than structural —
`ConfigShape` flattens into exactly the shape the config seam consumes — and a
semantic coupling with independent version lines is the worst case, because
nothing says the two are related until something is subtly wrong at runtime.

## Stability

Pre-1.0. SemVer applies only post-1.0; a `0.1 → 0.2` bump may break.

## More

- [Plugin authoring guide](https://github.com/dhruvasagar/lattice/blob/main/docs/dev/guides/plugin-authoring.md)
- [`lattice-org-plugin`](https://github.com/dhruvasagar/lattice-org-plugin) —
  a complete worked example: org-mode as a component, across more than a dozen
  seams.

## License

MIT
