//! Enforces workspace dependency rules from `Documentation/Architecture/02_CORE_ARCHITECTURE.md`:
//!
//! * `Adapters -> Application -> Core -> base types`; reverse edges and cycles are forbidden.
//! * Core depends on nothing (no other workspace crates, no external crates in P0).
//! * Test crates may depend on anything, but nothing may depend on test crates in normal
//!   dependencies.
//! * Core source files do not mention adapters/observability and do not use networking/process APIs.
//!
//! The parser is intentionally simple: it understands the subset of Cargo.toml syntax
//! used by this repository's own manifests (section headers and `key = ...` entries).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Layer {
    Core,
    Application,
    Adapter,
    Infrastructure,
    Test,
}

fn layer_of(crate_name: &str) -> Option<Layer> {
    if crate_name == "pixora-core" {
        Some(Layer::Core)
    } else if crate_name == "pixora-app" || crate_name.starts_with("pixora-app-") {
        Some(Layer::Application)
    } else if crate_name == "pixora-mcp"
        || crate_name.starts_with("pixora-mcp-")
        || crate_name == "pixora-desktop"
        || crate_name == "pixora-cli"
        || crate_name.starts_with("pixora-adapter")
    {
        Some(Layer::Adapter)
    } else if crate_name == "pixora-observability"
        || crate_name == "pixora-platform"
        || crate_name.starts_with("pixora-infra")
    {
        Some(Layer::Infrastructure)
    } else if crate_name == "pixora-testkit"
        || crate_name == "pixora-archtests"
        || crate_name.starts_with("pixora-test")
    {
        Some(Layer::Test)
    } else {
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DepKind {
    Normal,
    DevOrBuild,
}

#[derive(Clone, Debug)]
struct Dependency {
    name: String,
    kind: DepKind,
}

#[derive(Clone, Debug)]
struct CrateManifest {
    dir_name: String,
    name: String,
    dependencies: Vec<Dependency>,
    manifest_path: PathBuf,
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root is two levels above crate dir")
        .to_path_buf()
}

fn parse_manifest(dir_name: &str, manifest_path: &Path, text: &str) -> CrateManifest {
    let mut section = String::new();
    let mut name: Option<String> = None;
    let mut dependencies = Vec::new();

    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(header) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            section = header.trim().to_string();
            continue;
        }
        if section == "package" {
            if let Some((key, value)) = line.split_once('=') {
                if key.trim() == "name" {
                    name = Some(value.trim().trim_matches('"').to_string());
                }
            }
        } else if matches!(
            section.as_str(),
            "dependencies" | "dev-dependencies" | "build-dependencies"
        ) {
            // Keys may be quoted or bare; values (version tables, `{ path = ... }`) are ignored.
            if let Some((key, _value)) = line.split_once('=') {
                let dep_name = key.trim().trim_matches('"').to_string();
                if !dep_name.is_empty() {
                    let kind = if section == "dependencies" {
                        DepKind::Normal
                    } else {
                        DepKind::DevOrBuild
                    };
                    dependencies.push(Dependency { name: dep_name, kind });
                }
            }
        }
    }

    CrateManifest {
        dir_name: dir_name.to_string(),
        name: name.unwrap_or_else(|| panic!("manifest {} has no [package] name", manifest_path.display())),
        dependencies,
        manifest_path: manifest_path.to_path_buf(),
    }
}

fn load_workspace_crates() -> Vec<CrateManifest> {
    let root = workspace_root();
    let crates_dir = root.join("crates");
    let mut manifests = Vec::new();
    let entries =
        fs::read_dir(&crates_dir).unwrap_or_else(|e| panic!("cannot read {}: {e}", crates_dir.display()));
    for entry in entries {
        let entry = entry.expect("read crates dir entry");
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let manifest_path = path.join("Cargo.toml");
        if !manifest_path.is_file() {
            continue;
        }
        let text = fs::read_to_string(&manifest_path)
            .unwrap_or_else(|e| panic!("cannot read {}: {e}", manifest_path.display()));
        let dir_name = path
            .file_name()
            .expect("crate dir has a name")
            .to_string_lossy()
            .into_owned();
        manifests.push(parse_manifest(&dir_name, &manifest_path, &text));
    }
    manifests.sort_by(|a, b| a.name.cmp(&b.name));
    manifests
}

fn dependency_graph(manifests: &[CrateManifest]) -> BTreeMap<String, BTreeSet<String>> {
    let names: BTreeSet<&str> = manifests.iter().map(|m| m.name.as_str()).collect();
    let mut graph: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for manifest in manifests {
        let entry = graph.entry(manifest.name.clone()).or_default();
        for dep in &manifest.dependencies {
            if names.contains(dep.name.as_str()) {
                entry.insert(dep.name.clone());
            }
        }
    }
    graph
}

#[test]
fn workspace_contains_expected_foundation_crates() {
    let manifests = load_workspace_crates();
    let names: BTreeSet<&str> = manifests.iter().map(|m| m.name.as_str()).collect();
    for required in [
        "pixora-core",
        "pixora-app",
        "pixora-mcp",
        "pixora-desktop",
        "pixora-testkit",
        "pixora-observability",
        "pixora-archtests",
    ] {
        assert!(names.contains(required), "missing workspace crate {required}");
    }
    for manifest in &manifests {
        assert!(
            layer_of(&manifest.name).is_some(),
            "crate {} is not mapped to an architecture layer; update the layer table",
            manifest.name
        );
    }
    let root_manifest =
        fs::read_to_string(workspace_root().join("Cargo.toml")).expect("read root Cargo.toml");
    for manifest in &manifests {
        let member = format!("crates/{}", manifest.dir_name);
        assert!(
            root_manifest.contains(&member),
            "crate {} ({}) is not listed in workspace members",
            manifest.name,
            manifest.manifest_path.display()
        );
    }
}

#[test]
fn core_has_no_dependencies() {
    let manifests = load_workspace_crates();
    let core = manifests
        .iter()
        .find(|m| m.name == "pixora-core")
        .expect("pixora-core exists");
    assert!(
        core.dependencies.is_empty(),
        "pixora-core must stay dependency-free in P0, found: {:?}",
        core.dependencies
    );
}

fn is_allowed_edge(from: Layer, kind: DepKind, to: Layer) -> bool {
    match from {
        Layer::Core => to == Layer::Core,
        Layer::Application => match kind {
            DepKind::Normal => matches!(to, Layer::Core | Layer::Application | Layer::Infrastructure),
            DepKind::DevOrBuild => matches!(
                to,
                Layer::Core | Layer::Application | Layer::Infrastructure | Layer::Test
            ),
        },
        Layer::Adapter => match kind {
            DepKind::Normal => matches!(to, Layer::Application | Layer::Adapter | Layer::Infrastructure),
            DepKind::DevOrBuild => matches!(
                to,
                Layer::Application | Layer::Adapter | Layer::Infrastructure | Layer::Test
            ),
        },
        Layer::Infrastructure => match kind {
            DepKind::Normal => matches!(to, Layer::Core | Layer::Infrastructure),
            DepKind::DevOrBuild => matches!(to, Layer::Core | Layer::Infrastructure | Layer::Test),
        },
        Layer::Test => true,
    }
}

#[test]
fn dependency_edges_follow_layering() {
    let manifests = load_workspace_crates();
    let by_name: BTreeMap<&str, &CrateManifest> = manifests.iter().map(|m| (m.name.as_str(), m)).collect();

    for manifest in &manifests {
        let from_layer = layer_of(&manifest.name).expect("known layer");
        for dep in &manifest.dependencies {
            if !dep.name.starts_with("pixora-") {
                // External dependencies are allowed for non-core crates in later stages.
                assert_ne!(
                    from_layer,
                    Layer::Core,
                    "pixora-core must not depend on external crate {}",
                    dep.name
                );
                continue;
            }
            let Some(dep_manifest) = by_name.get(dep.name.as_str()) else {
                panic!(
                    "{} depends on workspace crate {} which is not part of the workspace",
                    manifest.name, dep.name
                );
            };
            let to_layer = layer_of(&dep_manifest.name).expect("known layer");
            assert!(
                is_allowed_edge(from_layer, dep.kind, to_layer),
                "forbidden dependency edge: {} ({:?}) -> {} ({:?}, {:?})",
                manifest.name,
                from_layer,
                dep.name,
                to_layer,
                dep.kind
            );
        }
    }
}

#[test]
fn no_dependency_cycles() {
    let manifests = load_workspace_crates();
    let graph = dependency_graph(&manifests);

    fn dfs(
        node: &str,
        graph: &BTreeMap<String, BTreeSet<String>>,
        visiting: &mut BTreeSet<String>,
        visited: &mut BTreeSet<String>,
        stack: &mut Vec<String>,
    ) {
        if visited.contains(node) {
            return;
        }
        if !visiting.insert(node.to_string()) {
            stack.push(node.to_string());
            panic!("dependency cycle detected: {}", stack.join(" -> "));
        }
        stack.push(node.to_string());
        if let Some(neighbors) = graph.get(node) {
            for next in neighbors {
                dfs(next, graph, visiting, visited, stack);
            }
        }
        stack.pop();
        visiting.remove(node);
        visited.insert(node.to_string());
    }

    let mut visited = BTreeSet::new();
    for node in graph.keys() {
        let mut visiting = BTreeSet::new();
        let mut stack = Vec::new();
        dfs(node, &graph, &mut visiting, &mut visited, &mut stack);
    }
    assert!(!graph.is_empty());
}

#[test]
fn core_sources_do_not_reference_adapters_or_network() {
    let root = workspace_root();
    let core_src = root.join("crates").join("pixora-core").join("src");
    let forbidden = [
        "pixora_app",
        "pixora_mcp",
        "pixora_desktop",
        "pixora_cli",
        "pixora_testkit",
        "pixora_observability",
        "std::net",
        "std::process::Command",
    ];
    let mut files = Vec::new();
    collect_rs_files(&core_src, &mut files);
    assert!(!files.is_empty(), "no core source files found");
    for file in files {
        let text = fs::read_to_string(&file).unwrap_or_else(|e| panic!("read {}: {e}", file.display()));
        for needle in forbidden {
            // Test modules inside core may mention forbidden names only in negative assertions; none do today.
            assert!(
                !text.contains(needle),
                "core source {} must not reference {needle}",
                file.display()
            );
        }
    }
}

#[test]
fn application_crate_depends_only_on_core_and_testkit() {
    let manifests = load_workspace_crates();
    let app = manifests
        .iter()
        .find(|m| m.name == "pixora-app")
        .expect("pixora-app exists");
    let normal: BTreeSet<&str> = app
        .dependencies
        .iter()
        .filter(|d| d.kind == DepKind::Normal)
        .map(|d| d.name.as_str())
        .collect();
    let dev: BTreeSet<&str> = app
        .dependencies
        .iter()
        .filter(|d| d.kind == DepKind::DevOrBuild)
        .map(|d| d.name.as_str())
        .collect();
    assert_eq!(
        normal,
        BTreeSet::from(["pixora-core"]),
        "pixora-app normal dependencies must be exactly pixora-core"
    );
    for dep in &app.dependencies {
        assert!(
            dep.name.starts_with("pixora-"),
            "pixora-app must not depend on external crate {}",
            dep.name
        );
    }
    assert_eq!(
        dev,
        BTreeSet::from(["pixora-testkit"]),
        "pixora-app dev dependencies must be exactly pixora-testkit"
    );
}

#[test]
fn application_sources_do_not_reference_adapters_or_network() {
    let root = workspace_root();
    let app_src = root.join("crates").join("pixora-app").join("src");
    let forbidden = [
        "pixora_mcp",
        "pixora_desktop",
        "pixora_cli",
        "pixora_testkit",
        "pixora_observability",
        "std::net",
        "std::process::Command",
    ];
    let mut files = Vec::new();
    collect_rs_files(&app_src, &mut files);
    assert!(!files.is_empty(), "no application source files found");
    for file in files {
        let text = fs::read_to_string(&file).unwrap_or_else(|e| panic!("read {}: {e}", file.display()));
        for needle in forbidden {
            assert!(
                !text.contains(needle),
                "application source {} must not reference {needle}",
                file.display()
            );
        }
    }
}

#[test]
fn desktop_crate_depends_only_on_app_observability_and_testkit() {
    let manifests = load_workspace_crates();
    let desktop = manifests
        .iter()
        .find(|m| m.name == "pixora-desktop")
        .expect("pixora-desktop exists");
    let normal: BTreeSet<&str> = desktop
        .dependencies
        .iter()
        .filter(|d| d.kind == DepKind::Normal)
        .map(|d| d.name.as_str())
        .collect();
    let dev: BTreeSet<&str> = desktop
        .dependencies
        .iter()
        .filter(|d| d.kind == DepKind::DevOrBuild)
        .map(|d| d.name.as_str())
        .collect();
    assert_eq!(
        normal,
        BTreeSet::from(["pixora-app", "pixora-observability", "pixora-platform"]),
        "pixora-desktop normal dependencies must be exactly pixora-app, pixora-observability and pixora-platform"
    );
    for dep in &desktop.dependencies {
        assert!(
            dep.name.starts_with("pixora-"),
            "pixora-desktop must not depend on external crate {}",
            dep.name
        );
        assert_ne!(
            dep.name, "pixora-core",
            "pixora-desktop must use the Application API facade, not pixora-core directly"
        );
    }
    assert_eq!(
        dev,
        BTreeSet::from(["pixora-testkit"]),
        "pixora-desktop dev dependencies must be exactly pixora-testkit"
    );
}

#[test]
fn desktop_sources_use_application_api_only() {
    let root = workspace_root();
    let desktop_src = root.join("crates").join("pixora-desktop").join("src");
    let always_forbidden = ["pixora_core", "pixora_mcp", "pixora_testkit"];
    let process_forbidden = [
        "std::process::Command",
        "process::Command",
        "process::{",
        "Command::new",
    ];
    let mut files = Vec::new();
    collect_rs_files(&desktop_src, &mut files);
    assert!(!files.is_empty(), "no desktop source files found");
    for file in files {
        let text = fs::read_to_string(&file).unwrap_or_else(|e| panic!("read {}: {e}", file.display()));
        for needle in always_forbidden {
            assert!(
                !text.contains(needle),
                "desktop source {} must not reference {needle}",
                file.display()
            );
        }
        // Only the P10 app-window launcher may spawn an external process
        // (the local Chromium browser executable with the loopback UI URL).
        let allow_app_window_process =
            file.file_name().and_then(|name| name.to_str()) == Some("app_window.rs");
        if !allow_app_window_process {
            for needle in process_forbidden {
                assert!(
                    !text.contains(needle),
                    "desktop source {} must not reference {needle}",
                    file.display()
                );
            }
        }
    }
}

#[test]
fn mcp_crate_depends_only_on_app_observability_and_testkit() {
    let manifests = load_workspace_crates();
    let mcp = manifests
        .iter()
        .find(|m| m.name == "pixora-mcp")
        .expect("pixora-mcp exists");
    let normal: BTreeSet<&str> = mcp
        .dependencies
        .iter()
        .filter(|d| d.kind == DepKind::Normal)
        .map(|d| d.name.as_str())
        .collect();
    let dev: BTreeSet<&str> = mcp
        .dependencies
        .iter()
        .filter(|d| d.kind == DepKind::DevOrBuild)
        .map(|d| d.name.as_str())
        .collect();
    assert_eq!(
        normal,
        BTreeSet::from(["pixora-app", "pixora-observability", "pixora-platform"]),
        "pixora-mcp normal dependencies must be exactly pixora-app, pixora-observability and pixora-platform"
    );
    for dep in &mcp.dependencies {
        assert!(
            dep.name.starts_with("pixora-"),
            "pixora-mcp must not depend on external crate {}",
            dep.name
        );
        assert_ne!(
            dep.name, "pixora-core",
            "pixora-mcp must use the Application API facade, not pixora-core directly"
        );
    }
    assert_eq!(
        dev,
        BTreeSet::from(["pixora-testkit"]),
        "pixora-mcp dev dependencies must be exactly pixora-testkit"
    );
}

#[test]
fn mcp_sources_stay_a_thin_adapter_without_core_or_file_io() {
    let root = workspace_root();
    let mcp_src = root.join("crates").join("pixora-mcp").join("src");
    let forbidden = [
        "pixora_core",
        "pixora_desktop",
        "pixora_cli",
        "pixora_testkit",
        "std::net",
        "std::process::Command",
        "std::fs",
    ];
    let mut files = Vec::new();
    collect_rs_files(&mcp_src, &mut files);
    assert!(!files.is_empty(), "no MCP adapter source files found");
    for file in files {
        let text = fs::read_to_string(&file).unwrap_or_else(|e| panic!("read {}: {e}", file.display()));
        // Loopback transports may touch std::net: the Streamable HTTP transport
        // (http.rs) and the attached AppHost client (attached.rs). Only the
        // attached client may read the per-run discovery file (std::fs); all
        // other adapter modules stay free of filesystem/process/core access.
        let file_name = file.file_name().and_then(|name| name.to_str());
        let allow_loopback_net = matches!(file_name, Some("http.rs") | Some("attached.rs"));
        let allow_discovery_file = file_name == Some("attached.rs");
        for needle in forbidden {
            if needle == "std::net" && allow_loopback_net {
                continue;
            }
            if needle == "std::fs" && allow_discovery_file {
                continue;
            }
            assert!(
                !text.contains(needle),
                "MCP adapter source {} must not reference {needle}",
                file.display()
            );
        }
    }
}

#[test]
fn native_crate_isolates_external_window_deps_and_stays_safe() {
    let manifests = load_workspace_crates();
    let native = manifests
        .iter()
        .find(|m| m.name == "pixora-adapter-native")
        .expect("pixora-adapter-native exists");
    let normal: BTreeSet<&str> = native
        .dependencies
        .iter()
        .filter(|d| d.kind == DepKind::Normal)
        .map(|d| d.name.as_str())
        .collect();
    assert_eq!(
        normal,
        BTreeSet::from(["pixora-app", "pixora-desktop", "tao", "wry"]),
        "pixora-adapter-native normal dependencies must be exactly pixora-app, pixora-desktop, tao and wry"
    );
    for dep in &native.dependencies {
        assert!(
            dep.name.starts_with("pixora-") || matches!(dep.name.as_str(), "tao" | "wry"),
            "pixora-adapter-native must not add unexpected external dependency {}",
            dep.name
        );
        assert_ne!(
            dep.name, "pixora-core",
            "pixora-adapter-native must use the Application API facade, not pixora-core directly"
        );
        assert_ne!(
            dep.name, "pixora-mcp",
            "pixora-adapter-native must not depend on the MCP adapter"
        );
    }
    let root = workspace_root();
    let native_src = root.join("crates").join("pixora-adapter-native").join("src");
    let main = native_src.join("main.rs");
    let main_text = fs::read_to_string(&main).unwrap_or_else(|e| panic!("read {}: {e}", main.display()));
    assert!(
        main_text.contains("#![forbid(unsafe_code)]"),
        "native adapter crate must keep #![forbid(unsafe_code)]"
    );
    let mut files = Vec::new();
    collect_rs_files(&native_src, &mut files);
    assert!(!files.is_empty(), "no native adapter sources found");
    for file in files {
        let text = fs::read_to_string(&file).unwrap_or_else(|e| panic!("read {}: {e}", file.display()));
        for needle in ["pixora_core", "pixora_mcp", "pixora_testkit"] {
            assert!(
                !text.contains(needle),
                "native adapter source {} must not reference {needle}",
                file.display()
            );
        }
    }
}

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap_or_else(|e| panic!("read {}: {e}", dir.display())) {
        let entry = entry.expect("read src dir entry");
        let path = entry.path();
        if path.is_dir() {
            collect_rs_files(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}
