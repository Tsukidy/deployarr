//! The add-on API under `wit/`: every package parses, `wit/levels.toml` names
//! what the packages hold, and the lists that WIT repeats from this crate match
//! it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use deployarr_core::lookup::IdentityKind;
use deployarr_core::sequence::SCHEMA_VERSION;
use serde::Deserialize;
use serde::de::{self, Deserializer, Visitor};
use wit_parser::{Function, Interface, Resolve, Type, TypeDefKind, World, WorldItem};

fn wit_folder() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../wit")
}

fn parse() -> Resolve {
    let mut resolve = Resolve::default();
    if let Err(error) = resolve.push_dir(wit_folder()) {
        panic!("wit/ does not parse: {error:?}");
    }
    resolve
}

/// `wit/levels.toml`, in the format that "API levels and the support window"
/// in `docs/architecture/add-ons.md` describes.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Levels {
    level: Vec<Level>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Level {
    level: u32,
    world: String,
    task_sequence_schema_versions: Vec<u32>,
    manifest_features: Vec<String>,
    packages: BTreeMap<String, String>,
}

/// The one row of `wit/levels.toml`.
fn level_0() -> Level {
    let text = std::fs::read_to_string(wit_folder().join("levels.toml")).expect("levels.toml");
    let levels: Levels = toml::from_str(&text).expect("levels.toml parses");
    let [level] = <[Level; 1]>::try_from(levels.level)
        .unwrap_or_else(|rows| panic!("expected one row, found {}", rows.len()));
    assert_eq!(level.level, 0);
    level
}

/// The interface `name` of the package `deployarr:<package>`.
fn interface<'a>(resolve: &'a Resolve, package: &str, name: &str) -> &'a Interface {
    let (_, package) = resolve
        .packages
        .iter()
        .find(|(_, found)| found.name.namespace == "deployarr" && found.name.name == package)
        .unwrap_or_else(|| panic!("no package deployarr:{package}"));
    &resolve.interfaces[package.interfaces[name]]
}

/// Follows `use` and type aliases to the type that they name.
fn definition(resolve: &Resolve, ty: Type) -> &TypeDefKind {
    let Type::Id(id) = ty else {
        panic!("{ty:?} is a primitive type");
    };
    match &resolve.types[id].kind {
        TypeDefKind::Type(inner @ Type::Id(_)) => definition(resolve, *inner),
        kind => kind,
    }
}

#[test]
fn the_level_0_row_names_every_package_and_its_version() {
    let resolve = parse();
    let parsed: BTreeMap<String, String> = resolve
        .packages
        .iter()
        .map(|(_, package)| {
            let name = &package.name;
            let version = name.version.as_ref().expect("each package has a version");
            (
                format!("{}:{}", name.namespace, name.name),
                version.to_string(),
            )
        })
        .collect();
    assert_eq!(level_0().packages, parsed);

    let names: Vec<&str> = parsed.keys().map(String::as_str).collect();
    assert_eq!(
        names,
        [
            "deployarr:addon",
            "deployarr:http",
            "deployarr:jobs",
            "deployarr:log",
            "deployarr:settings",
            "deployarr:sql",
            "deployarr:store",
            "deployarr:types",
        ]
    );
}

/// The export world that the level 0 row names.
fn level_0_world(resolve: &Resolve) -> &World {
    let level = level_0();
    let (package, name) = level.world.split_once('/').expect("<package>/<world>");
    assert_eq!(name, "addon-level-0");
    let (_, world) = resolve
        .worlds
        .iter()
        .find(|(_, world)| world.name == name)
        .unwrap_or_else(|| panic!("no world {name}"));
    let owner = &resolve.packages[world.package.expect("a world has a package")].name;
    assert_eq!(package, format!("{}:{}", owner.namespace, owner.name));
    world
}

/// The names of a world's imports or exports, as `<package>/<interface>`.
fn interface_names<'a>(
    resolve: &Resolve,
    items: impl Iterator<Item = &'a WorldItem>,
) -> BTreeSet<String> {
    items
        .map(|item| {
            let WorldItem::Interface { id, .. } = item else {
                panic!("the world holds something that is not an interface: {item:?}");
            };
            let interface = &resolve.interfaces[*id];
            let package = &resolve.packages[interface.package.expect("a package")].name;
            let name = interface.name.as_deref().expect("a name");
            format!("{}:{}/{name}", package.namespace, package.name)
        })
        .collect()
}

#[test]
fn the_level_0_world_exports_the_eight_interfaces() {
    let resolve = parse();
    assert_eq!(
        interface_names(&resolve, level_0_world(&resolve).exports.values()),
        [
            "actions",
            "describe",
            "events",
            "importer",
            "jobs-handler",
            "migrate",
            "resolver",
            "steps",
        ]
        .map(|name| format!("deployarr:addon/{name}"))
        .into()
    );
}

/// The six host interfaces are the only ways out of the sandbox. The exports
/// use `types`, which holds no function.
#[test]
fn the_level_0_world_imports_the_six_host_interfaces_and_the_types() {
    let resolve = parse();
    assert_eq!(
        interface_names(&resolve, level_0_world(&resolve).imports.values()),
        ["http", "jobs", "log", "settings", "sql", "store", "types"]
            .map(|name| format!("deployarr:{name}/{name}"))
            .into()
    );
    assert!(interface(&resolve, "types", "types").functions.is_empty());
}

#[test]
fn the_level_0_row_reads_the_task_sequence_format_of_this_build() {
    assert_eq!(level_0().task_sequence_schema_versions, [SCHEMA_VERSION]);
}

#[test]
fn the_level_0_row_lists_each_manifest_feature_once() {
    let features = level_0().manifest_features;
    let unique: BTreeSet<&String> = features.iter().collect();
    assert_eq!(unique.len(), features.len(), "{features:?}");
    for feature in &features {
        assert!(
            feature.starts_with("table:") || feature.starts_with("field:"),
            "{feature}"
        );
    }
}

/// The answer of a `ServerCall` marks each variable plain or secret.
#[test]
fn steps_call_marks_each_variable_plain_or_secret() {
    let resolve = parse();
    let call: &Function = &interface(&resolve, "addon", "steps").functions["call"];
    let TypeDefKind::Result(answer) = definition(&resolve, call.result.expect("a result")) else {
        panic!("steps.call returns no result");
    };
    let TypeDefKind::List(variable) = definition(&resolve, answer.ok.expect("an ok type")) else {
        panic!("steps.call returns no list");
    };
    let TypeDefKind::Record(variable) = definition(&resolve, *variable) else {
        panic!("steps.call returns no list of records");
    };
    let mark = variable
        .fields
        .iter()
        .find(|field| field.name == "sensitivity")
        .expect("each variable has a mark");
    assert_eq!(enum_cases(&resolve, mark.ty), ["plain", "secret"]);
}

fn enum_cases(resolve: &Resolve, ty: Type) -> Vec<&str> {
    let TypeDefKind::Enum(cases) = definition(resolve, ty) else {
        panic!("{ty:?} is no enum");
    };
    cases.cases.iter().map(|case| case.name.as_str()).collect()
}

/// `identity-kind` repeats `IdentityKind`, so each variant has a case and each
/// case has a variant.
#[test]
fn identity_kind_has_the_variants_of_the_core_type() {
    let resolve = parse();
    let id = interface(&resolve, "addon", "resolver").types["identity-kind"];
    let cases: BTreeSet<String> = enum_cases(&resolve, Type::Id(id))
        .into_iter()
        .map(|case| case.replace('-', "_"))
        .collect();
    let variants: BTreeSet<String> = variant_names::<IdentityKind>()
        .iter()
        .map(|&name| name.to_owned())
        .collect();
    assert_eq!(cases, variants);
}

/// The JSON names of every variant of an enum that derives `Deserialize`. The
/// derive passes the whole list to the deserializer, so a new variant is in it
/// with no list to keep here.
fn variant_names<T: de::DeserializeOwned>() -> &'static [&'static str] {
    struct Names<'a>(&'a mut &'static [&'static str]);

    impl<'de> Deserializer<'de> for Names<'_> {
        type Error = de::value::Error;

        fn deserialize_any<V: Visitor<'de>>(self, _: V) -> Result<V::Value, Self::Error> {
            Err(de::Error::custom("not an enum"))
        }

        fn deserialize_enum<V: Visitor<'de>>(
            self,
            _: &'static str,
            variants: &'static [&'static str],
            _: V,
        ) -> Result<V::Value, Self::Error> {
            *self.0 = variants;
            Err(de::Error::custom("the names are all that is read"))
        }

        serde::forward_to_deserialize_any! {
            bool i8 i16 i32 i64 u8 u16 u32 u64 f32 f64 char str string bytes
            byte_buf option unit unit_struct newtype_struct seq tuple
            tuple_struct map struct identifier ignored_any
        }
    }

    let mut names: &'static [&'static str] = &[];
    let _ = T::deserialize(Names(&mut names));
    assert!(!names.is_empty(), "the type is no enum");
    names
}
