//! The "hello" fixture add-on builds, and its component has the shape of API
//! level 0.

use std::collections::BTreeSet;
use std::path::Path;

use wit_parser::decoding::{DecodedWasm, decode};
use wit_parser::{Resolve, WorldId, WorldItem, WorldKey};

/// The names of a world's imports and of its exports, such as
/// `deployarr:log/log@1.0.0`.
fn names(resolve: &Resolve, world: WorldId) -> [BTreeSet<String>; 2] {
    let world = &resolve.worlds[world];
    [&world.imports, &world.exports].map(|items| {
        items
            .iter()
            .map(|(key, item)| {
                assert!(
                    matches!(
                        (key, item),
                        (WorldKey::Interface(_), WorldItem::Interface { .. })
                    ),
                    "{key:?} is no interface of a package"
                );
                resolve.name_world_key(key)
            })
            .collect()
    })
}

#[test]
fn the_component_has_the_imports_and_exports_of_level_0() {
    let wasm = deployarr_addon_fixtures::component("fixture-hello");
    let decoded = decode(&wasm).expect("the build is a component");
    let DecodedWasm::Component(resolve, world) = decoded else {
        panic!("the build is a WIT package");
    };
    let [imports, exports] = names(&resolve, world);

    let mut level_0 = Resolve::default();
    let (package, _) = level_0
        .push_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../wit"))
        .expect("wit/ parses");
    let world = level_0.packages[package].worlds["addon-level-0"];
    let [level_imports, level_exports] = names(&level_0, world);

    assert_eq!(exports, level_exports);
    let (wasi, others): (BTreeSet<_>, BTreeSet<_>) = imports
        .into_iter()
        .partition(|name| name.starts_with("wasi:"));
    assert!(
        others.is_subset(&level_imports),
        "{others:?} holds an interface that level 0 lacks"
    );
    assert!(others.contains("deployarr:log/log@1.0.0"), "{others:?}");
    // The host links the WASI 0.2 interfaces that `std` needs, and no others.
    for name in wasi {
        let package = name.split('/').next().expect("a name has a package");
        assert!(
            [
                "wasi:cli",
                "wasi:clocks",
                "wasi:filesystem",
                "wasi:io",
                "wasi:random",
                "wasi:sockets"
            ]
            .contains(&package),
            "{name}"
        );
    }
}
