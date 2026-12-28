//! The Marketplace catalog in the repository root installs this Plugin.
//!
//! `scripts/package.sh` regenerates `marketplace.toml` from `plugin.toml` and the packed
//! archive. The end-to-end install test (e2e.rs) runs that script with a throwaway key and
//! installs `wincrust@wincrust` from the signed result.

use std::io::Write;
use std::path::Path;

use crustcomp_sdk::marketplace::{
    CatalogPluginEntry, MarketplaceCatalog, sha256_hex, validate_identifier,
};

fn catalog() -> MarketplaceCatalog {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("marketplace.toml");
    let raw = std::fs::read_to_string(&path).unwrap();
    MarketplaceCatalog::from_toml_str(&path, &raw).unwrap()
}

fn manifest() -> toml::Table {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("plugin.toml"))
        .unwrap()
        .parse()
        .unwrap()
}

fn field(entry: &CatalogPluginEntry, key: &str) -> String {
    match key {
        "version" => entry.version.clone(),
        "description" => entry.description.clone().unwrap_or_default(),
        "crustcomp_api" => entry.crustcomp_api.clone(),
        "ipc_proto" => entry.ipc_proto.clone(),
        "os" => entry.os.clone(),
        "arch" => entry.arch.clone(),
        other => panic!("unhandled key {other}"),
    }
}

#[test]
fn catalog_publishes_wincrust_matching_plugin_toml() {
    let catalog = catalog();
    assert_eq!(catalog.marketplace.name, "wincrust");
    validate_identifier("marketplace", &catalog.marketplace.name).unwrap();
    assert!(catalog.marketplace.public_key.is_none());

    let manifest = manifest();
    let [entry] = catalog.plugins.as_slice() else {
        panic!("expected one Plugin entry, got {}", catalog.plugins.len());
    };
    assert_eq!(entry.name, manifest["name"].as_str().unwrap());
    validate_identifier("plugin", &entry.name).unwrap();
    for key in [
        "version",
        "description",
        "crustcomp_api",
        "ipc_proto",
        "os",
        "arch",
    ] {
        assert_eq!(field(entry, key), manifest[key].as_str().unwrap(), "{key}");
    }
    let deps: Vec<&str> = entry.dependencies.iter().map(String::as_str).collect();
    assert_eq!(deps, ["seedcrust"]);
    assert!(entry.archive == format!("dist/wincrust-{}.tar.zst", entry.version));
    assert_eq!(entry.sha256.len(), 64);
}

#[test]
fn archive_sha256_matches_the_catalog() {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let catalog = catalog();
    let [entry] = catalog.plugins.as_slice() else {
        panic!("expected one Plugin entry");
    };
    let archive = here.join(&entry.archive);
    let Ok(bytes) = std::fs::read(&archive) else {
        // dist/ is ignored and absent until `scripts/package.sh` runs. Written to stderr
        // directly, because the test harness hides `eprintln!` of a passing test.
        writeln!(
            std::io::stderr(),
            "SKIPPED archive_sha256_matches_the_catalog: {} is missing, nothing was checked; \
             run scripts/package.sh",
            archive.display()
        )
        .unwrap();
        return;
    };
    assert_eq!(
        entry.sha256,
        sha256_hex(&bytes),
        "{} is stale; rerun scripts/package.sh",
        archive.display()
    );
}
