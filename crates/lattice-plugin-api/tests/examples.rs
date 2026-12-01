//! AD.3: the reference's examples are real, current code.
//!
//! Examples are regions of guest source (`// @example <target>: <caption>` …
//! `// @end-example`; see `src/examples.rs`). These tests are what make an
//! example trustworthy enough to copy: it is well-formed, it names something
//! that exists in the API, and it lives in a guest that CI compiles against
//! the current `wit/`.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use lattice_plugin_api::catalog;
use lattice_plugin_api::examples::{Examples, scan};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn examples() -> Examples {
    scan(&repo_root())
}

#[test]
fn every_example_region_is_well_formed() {
    let ex = examples();
    assert!(
        ex.problems.is_empty(),
        "malformed example regions:\n  {}",
        ex.problems.join("\n  ")
    );
}

/// An example whose target does not exist would be rendered nowhere — or,
/// after a rename, keep illustrating a function that is gone. The target
/// grammar: `<interface>`, `<interface>.<function>` (a method as
/// `<resource>.<method>`, the reference's spelling), or `<interface>.<type>`.
#[test]
fn every_example_targets_something_in_the_api() {
    let cat = catalog();
    let mut dangling = Vec::new();
    for e in &examples().items {
        let Some(iface) = cat.interface(e.interface()) else {
            dangling.push(format!(
                "{} ({}): no interface `{}`",
                e.id,
                e.source,
                e.interface()
            ));
            continue;
        };
        let Some(item) = e.item() else { continue };
        let is_function = iface.functions.iter().any(|f| f.display_name() == item);
        let is_type = iface.types.iter().any(|t| t.name == item);
        if !is_function && !is_type {
            let mut names: Vec<String> = iface.functions.iter().map(|f| f.display_name()).collect();
            names.extend(iface.types.iter().map(|t| t.name.clone()));
            dangling.push(format!(
                "{} ({}): `{}` has no function or type `{item}` (it has: {})",
                e.id,
                e.source,
                iface.name,
                names.join(", ")
            ));
        }
    }
    assert!(
        dangling.is_empty(),
        "examples naming something the API does not have:\n  {}",
        dangling.join("\n  ")
    );
}

/// The guests `lattice-plugin-host`'s build script compiles, by name — the
/// `"<name>"` argument of every `build_guest(<path>, "<name>", "<ENV>")`
/// call. That script fails the build when a guest does not compile and the
/// wasm target is installed (as it is in CI), so these are exactly the guests
/// CI proves compile.
fn guests_built_in_ci() -> BTreeSet<String> {
    let build_rs = std::fs::read_to_string(repo_root().join("crates/lattice-plugin-host/build.rs"))
        .expect("read lattice-plugin-host/build.rs");
    build_rs
        .split("build_guest(")
        .skip(1)
        .filter_map(|rest| {
            // Up to the statement's end, whether the call ends `);` or
            // propagates with `)?;`.
            let call = rest.split(';').next()?;
            let quoted: Vec<&str> = call.split('"').skip(1).step_by(2).collect();
            let [.., name, env] = quoted.as_slice() else {
                return None;
            };
            // The last argument is an ENV_VAR name; anything else is the
            // function's own definition, not a call.
            env.chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
                .then(|| name.to_string())
        })
        .collect()
}

#[test]
fn every_example_lives_in_a_guest_ci_compiles() {
    let built = guests_built_in_ci();
    assert!(
        built.len() > 20,
        "parsed suspiciously few build_guest calls from lattice-plugin-host/build.rs: {built:?}"
    );
    let unbuilt: Vec<String> = examples()
        .items
        .iter()
        .filter(|e| !built.contains(e.id.split(':').next().unwrap_or("")))
        .map(|e| format!("{} ({})", e.id, e.source))
        .collect();
    assert!(
        unbuilt.is_empty(),
        "examples in guests lattice-plugin-host/build.rs does not build — add a \
         `build_guest` call for the guest, or move the example:\n  {}",
        unbuilt.join("\n  ")
    );
}

/// Every core plugin is compiled in CI — the property the test above relies
/// on for `plugins/*`, asserted directly so a new plugin cannot land
/// uncompiled even before it carries an example. (`plugins/comment` was
/// compiled only by the release workflow until AD.3.)
#[test]
fn every_core_plugin_is_compiled_in_ci() {
    let built = guests_built_in_ci();
    let unbuilt: Vec<String> = std::fs::read_dir(repo_root().join("plugins"))
        .expect("read plugins/")
        .flatten()
        .filter(|e| e.path().join("Cargo.toml").exists())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|name| !built.contains(name))
        .collect();
    assert!(
        unbuilt.is_empty(),
        "plugins/ crates lattice-plugin-host/build.rs does not build, so CI never \
         compiles them: {unbuilt:?}"
    );
}

/// The part of a version that semver-compatible versions share: the first
/// non-zero number and everything before it.
fn compatible_line(version: &str) -> String {
    let numbers: Vec<&str> = version
        .split(['+', '-'])
        .next()
        .unwrap_or(version)
        .split('.')
        .collect();
    let first_non_zero = numbers
        .iter()
        .position(|n| *n != "0")
        .unwrap_or(numbers.len() - 1);
    numbers[..=first_non_zero].join(".")
}

/// The registry packages in a lockfile, as (name, version). A local package
/// has no `source` line. Pre-releases are left out: they are not compatible
/// with each other.
fn locked_packages(lockfile: &str) -> Vec<(&str, &str)> {
    let field = |package: &'_ str, key: &str| -> Option<(usize, usize)> {
        let start = package.find(&format!("\n{key} = \""))? + key.len() + 5;
        Some((start, start + package[start..].find('"')?))
    };
    lockfile
        .split("[[package]]")
        .skip(1)
        .filter(|package| field(package, "source").is_some())
        .filter_map(|package| {
            let (a, b) = field(package, "name")?;
            let (c, d) = field(package, "version")?;
            Some((&package[a..b], &package[c..d]))
        })
        .filter(|(_, version)| !version.split('+').next().unwrap_or("").contains('-'))
        .collect()
}

#[test]
fn compatible_versions_share_a_line() {
    assert_eq!(compatible_line("2.0.119"), compatible_line("2.1.0"));
    assert_ne!(compatible_line("2.0.119"), compatible_line("3.0.7"));
    assert_eq!(compatible_line("0.58.0"), compatible_line("0.58.3"));
    assert_ne!(compatible_line("0.58.0"), compatible_line("0.59.0"));
    assert_ne!(compatible_line("0.0.1"), compatible_line("0.0.2"));
    assert_eq!(
        compatible_line("0.3.1+wasi-0.2.4"),
        compatible_line("0.3.2")
    );
}

/// The guests share one build directory, where cargo reuses a dependency only
/// when its version matches. Lockfiles that differ still build, but every
/// guest recompiles what it could have reused, so nothing else would notice.
#[test]
fn guest_lockfiles_agree() {
    let root = repo_root();
    let lockfiles: Vec<PathBuf> = ["crates/lattice-plugin-host/tests/fixtures", "plugins"]
        .iter()
        .flat_map(|dir| std::fs::read_dir(root.join(dir)).expect("read a guest directory"))
        .flatten()
        .map(|entry| entry.path().join("Cargo.lock"))
        .filter(|lock| lock.is_file())
        .collect();
    assert!(
        lockfiles.len() > 20,
        "found suspiciously few guest lockfiles: {lockfiles:?}"
    );

    let mut locked: BTreeMap<(String, String), BTreeSet<String>> = BTreeMap::new();
    for path in &lockfiles {
        let text = std::fs::read_to_string(path).expect("read a guest lockfile");
        let packages = locked_packages(&text);
        assert!(
            packages.iter().any(|(name, _)| *name == "wit-bindgen"),
            "{} should lock wit-bindgen, as every guest does: {packages:?}",
            path.display()
        );
        for (name, version) in packages {
            locked
                .entry((name.to_string(), compatible_line(version)))
                .or_default()
                .insert(version.to_string());
        }
    }
    let differing: Vec<String> = locked
        .iter()
        .filter(|(_, versions)| versions.len() > 1)
        .map(|((name, _), versions)| format!("{name}: {versions:?}"))
        .collect();
    assert!(
        differing.is_empty(),
        "guest lockfiles lock different versions of the same crate; run \
         `scripts/align-guest-locks.py`:\n  {}",
        differing.join("\n  ")
    );
}
