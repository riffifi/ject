//! Project discovery, local dependency installation, locking, and native builds.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;
use semver::{Version, VersionReq};
use sha2::{Digest, Sha256};
use tar::{Archive, Builder};

pub const MANIFEST_FILE: &str = "Ject.toml";
pub const LOCK_FILE: &str = "Ject.lock";

#[derive(Debug, Clone)]
pub struct Project {
    pub root: PathBuf,
    pub name: String,
    pub version: String,
    pub entry: PathBuf,
    pub native: Option<NativeConfig>,
    /// When present, only dependency packages named here may build or load a
    /// native plugin. The root package's own native implementation is trusted.
    pub trusted_native: Option<HashSet<String>>,
    pub dependencies: HashMap<String, PathBuf>,
    pub registry_dependencies: HashMap<String, RegistryDependency>,
    pub git_dependencies: HashMap<String, GitDependency>,
    pub registry_source: Option<RegistrySource>,
    pub git_source: Option<GitSource>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistryDependency {
    pub version: String,
    pub requirement: Option<String>,
    pub registry: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitDependency {
    pub url: String,
    pub revision: String,
    pub reference: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyUpdate {
    pub name: String,
    pub previous: String,
    pub current: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistrySource {
    pub registry: String,
    pub archive_checksum: String,
    pub content_checksum: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitSource {
    pub url: String,
    pub revision: String,
    pub content_checksum: String,
}

#[derive(Debug, Clone)]
pub struct NativeConfig {
    pub path: PathBuf,
    pub library: String,
    pub abi: String,
}

pub fn discover(start: &Path) -> Result<Project, String> {
    discover_optional(start)?
        .ok_or_else(|| format!("no {MANIFEST_FILE} found in this directory or its parents"))
}

pub fn discover_optional(start: &Path) -> Result<Option<Project>, String> {
    let absolute;
    let start = if start.is_absolute() {
        start
    } else {
        absolute = std::env::current_dir()
            .map_err(|error| format!("cannot determine current directory: {error}"))?
            .join(start);
        &absolute
    };
    let start = if start.is_file() {
        start.parent().unwrap_or(start)
    } else {
        start
    };
    start
        .ancestors()
        .find(|dir| dir.join(MANIFEST_FILE).is_file())
        .map(load)
        .transpose()
}

pub fn load(root: &Path) -> Result<Project, String> {
    let root = if root.as_os_str().is_empty() {
        Path::new(".")
    } else {
        root
    };
    let manifest_path = root.join(MANIFEST_FILE);
    let source = fs::read_to_string(&manifest_path)
        .map_err(|e| format!("failed to read {}: {e}", manifest_path.display()))?;
    let manifest: toml::Value = toml::from_str(&source)
        .map_err(|error| format!("invalid {}: {error}", manifest_path.display()))?;
    let package = manifest
        .get("package")
        .and_then(toml::Value::as_table)
        .ok_or_else(|| "Ject.toml is missing [package]".to_string())?;
    let name = required_toml_string(package, "name", "[package]")?;
    validate_package_name(&name)?;
    let version = optional_toml_string(package, "version", "[package]")?
        .unwrap_or_else(|| "0.0.0".to_string());
    validate_version(&version)?;
    let entry = optional_toml_string(package, "entry", "[package]")?
        .or(match manifest.get("lib") {
            Some(toml::Value::Table(table)) => optional_toml_string(table, "entry", "[lib]")?,
            Some(_) => return Err("[lib] must be a table".to_string()),
            None => None,
        })
        .unwrap_or_else(|| "src/main.ject".to_string());
    let native = match manifest.get("native") {
        Some(toml::Value::Table(table)) => Some({
            let path = required_toml_string(table, "path", "[native]")?;
            let library = optional_toml_string(table, "library", "[native]")?
                .unwrap_or_else(|| name.replace('-', "_"));
            let abi = optional_toml_string(table, "abi", "[native]")?
                .unwrap_or_else(|| "ject-native-1".to_string());
            if !matches!(abi.as_str(), "ject-native-1" | "ject-native-2") {
                return Err(format!("unsupported native ABI '{abi}'"));
            }
            NativeConfig {
                path: root.join(path),
                library,
                abi,
            }
        }),
        Some(_) => return Err("[native] must be a table".to_string()),
        None => None,
    };
    let trusted_native = match manifest.get("security") {
        Some(toml::Value::Table(table)) => {
            if let Some(field) = table.keys().find(|key| key.as_str() != "trusted-native") {
                return Err(format!("[security] has unsupported field `{field}`"));
            }
            match table.get("trusted-native") {
                Some(toml::Value::Array(values)) => {
                    let mut names = HashSet::new();
                    for value in values {
                        let name = value
                            .as_str()
                            .ok_or("[security].trusted-native must contain only package names")?;
                        validate_package_name(name)?;
                        if !names.insert(name.to_string()) {
                            return Err(format!(
                                "[security].trusted-native contains duplicate package '{name}'"
                            ));
                        }
                    }
                    Some(names)
                }
                Some(_) => return Err("[security].trusted-native must be an array".to_string()),
                None => return Err("[security] is missing `trusted-native`".to_string()),
            }
        }
        Some(_) => return Err("[security] must be a table".to_string()),
        None => None,
    };
    let mut dependencies = HashMap::new();
    let mut registry_dependencies = HashMap::new();
    let mut git_dependencies = HashMap::new();
    let dependency_table = match manifest.get("dependencies") {
        Some(toml::Value::Table(table)) => Some(table),
        Some(_) => return Err("[dependencies] must be a table".to_string()),
        None => None,
    };
    if let Some(table) = dependency_table {
        for (dependency, value) in table {
            validate_package_name(dependency)?;
            parse_dependency(
                root,
                dependency,
                value,
                &mut dependencies,
                &mut registry_dependencies,
                &mut git_dependencies,
            )?;
        }
    }
    let registry_source = read_registry_source(root)?;
    let git_source = read_git_source(root)?;
    Ok(Project {
        root: root.to_path_buf(),
        name,
        version,
        entry: root.join(entry),
        native,
        trusted_native,
        dependencies,
        registry_dependencies,
        git_dependencies,
        registry_source,
        git_source,
    })
}

fn required_toml_string(
    table: &toml::map::Map<String, toml::Value>,
    key: &str,
    section: &str,
) -> Result<String, String> {
    optional_toml_string(table, key, section)?
        .ok_or_else(|| format!("{section} is missing `{key}`"))
}

fn optional_toml_string(
    table: &toml::map::Map<String, toml::Value>,
    key: &str,
    section: &str,
) -> Result<Option<String>, String> {
    match table.get(key) {
        Some(toml::Value::String(value)) => Ok(Some(value.clone())),
        Some(_) => Err(format!("{section}.{key} must be a string")),
        None => Ok(None),
    }
}

fn reject_dependency_fields(
    name: &str,
    table: &toml::map::Map<String, toml::Value>,
    allowed: &[&str],
) -> Result<(), String> {
    if let Some(field) = table
        .keys()
        .find(|field| !allowed.contains(&field.as_str()))
    {
        return Err(format!(
            "dependency '{name}' has unsupported field `{field}`"
        ));
    }
    Ok(())
}

fn parse_dependency(
    root: &Path,
    name: &str,
    value: &toml::Value,
    dependencies: &mut HashMap<String, PathBuf>,
    registry_dependencies: &mut HashMap<String, RegistryDependency>,
    git_dependencies: &mut HashMap<String, GitDependency>,
) -> Result<(), String> {
    if let Some(version) = value.as_str() {
        validate_version(version)?;
        let registry = std::env::var("JECT_REGISTRY")
            .unwrap_or_else(|_| "https://packages.ject.dev".to_string());
        dependencies.insert(
            name.to_string(),
            registry_cache_root()?.join(name).join(version),
        );
        registry_dependencies.insert(
            name.to_string(),
            RegistryDependency {
                version: version.to_string(),
                requirement: None,
                registry,
            },
        );
        return Ok(());
    }
    let table = value
        .as_table()
        .ok_or_else(|| format!("dependency '{name}' must be a version string or inline table"))?;
    let source_fields = ["path", "git", "version"]
        .into_iter()
        .filter(|field| table.contains_key(*field))
        .collect::<Vec<_>>();
    if source_fields.len() != 1 {
        return Err(format!(
            "dependency '{name}' must specify exactly one of `path`, `git`, or `version`"
        ));
    }
    match source_fields[0] {
        "path" => {
            reject_dependency_fields(name, table, &["path"])?;
            let path = required_toml_string(table, "path", &format!("dependency '{name}'"))?;
            dependencies.insert(name.to_string(), root.join(path));
        }
        "git" => {
            reject_dependency_fields(name, table, &["git", "rev", "branch", "tag", "head"])?;
            let url = required_toml_string(table, "git", &format!("dependency '{name}'"))?;
            let revision = required_toml_string(table, "rev", &format!("dependency '{name}'"))?;
            if !is_full_git_revision(&revision) {
                return Err(format!(
                    "git dependency '{name}' must use a full 40-character rev"
                ));
            }
            let branch = optional_toml_string(table, "branch", &format!("dependency '{name}'"))?;
            let tag = optional_toml_string(table, "tag", &format!("dependency '{name}'"))?;
            let head = match table.get("head") {
                Some(toml::Value::Boolean(value)) => *value,
                Some(toml::Value::String(value)) if value == "true" => true,
                Some(_) => return Err(format!("dependency '{name}'.head must be true or false")),
                None => false,
            };
            if usize::from(branch.is_some()) + usize::from(tag.is_some()) + usize::from(head) > 1 {
                return Err(format!(
                    "git dependency '{name}' may track only one of branch, tag, or HEAD"
                ));
            }
            let reference = branch
                .map(|value| format!("branch:{value}"))
                .or_else(|| tag.map(|value| format!("tag:{value}")))
                .or_else(|| head.then(|| "HEAD".to_string()));
            dependencies.insert(
                name.to_string(),
                git_cache_root()?
                    .join(repository_hash(&url))
                    .join(&revision),
            );
            git_dependencies.insert(
                name.to_string(),
                GitDependency {
                    url,
                    revision,
                    reference,
                },
            );
        }
        "version" => {
            reject_dependency_fields(name, table, &["version", "requirement", "registry"])?;
            let version = required_toml_string(table, "version", &format!("dependency '{name}'"))?;
            validate_version(&version)?;
            let requirement =
                optional_toml_string(table, "requirement", &format!("dependency '{name}'"))?;
            if let Some(requirement) = &requirement {
                let parsed = VersionReq::parse(requirement).map_err(|error| {
                    format!("dependency '{name}' has invalid requirement '{requirement}': {error}")
                })?;
                let selected = Version::parse(&version).expect("validated semantic version");
                if !parsed.matches(&selected) {
                    return Err(format!(
                        "dependency '{name}' selects {version}, which does not match requirement '{requirement}'"
                    ));
                }
            }
            let registry =
                optional_toml_string(table, "registry", &format!("dependency '{name}'"))?
                    .or_else(|| std::env::var("JECT_REGISTRY").ok())
                    .unwrap_or_else(|| "https://packages.ject.dev".to_string());
            dependencies.insert(
                name.to_string(),
                registry_cache_root()?.join(name).join(&version),
            );
            registry_dependencies.insert(
                name.to_string(),
                RegistryDependency {
                    version,
                    requirement,
                    registry,
                },
            );
        }
        _ => unreachable!(),
    }
    Ok(())
}

/// Add or replace a local path dependency in Ject.toml.
pub fn add_path_dependency(project: &Project, name: &str, path: &Path) -> Result<Project, String> {
    validate_package_name(name)?;
    let dependency_root = if path.is_absolute() {
        path.to_path_buf()
    } else {
        project.root.join(path)
    };
    let project_canonical = project.root.canonicalize().map_err(|e| {
        format!(
            "failed to resolve current package {}: {e}",
            project.root.display()
        )
    })?;
    let dependency_canonical = dependency_root.canonicalize().map_err(|e| {
        format!(
            "failed to resolve dependency path {}: {e}",
            dependency_root.display()
        )
    })?;
    if project_canonical == dependency_canonical {
        return Err(format!(
            "package '{}' cannot depend on itself; '{}' resolves to the current package",
            project.name,
            path.display()
        ));
    }
    let dependency = load(&dependency_canonical).map_err(|e| {
        format!(
            "invalid dependency '{name}' at {}: {e}",
            dependency_root.display()
        )
    })?;
    if dependency.name != name {
        return Err(format!(
            "dependency is named '{}' but was added as '{name}'",
            dependency.name
        ));
    }
    update_dependency_value(
        &project.root.join(MANIFEST_FILE),
        name,
        Some(dependency_line(path)),
    )?;
    load(&project.root)
}

pub fn add_registry_dependency(
    project: &Project,
    name: &str,
    version: &str,
    registry: Option<&str>,
) -> Result<Project, String> {
    validate_package_name(name)?;
    let registry = registry
        .map(str::to_string)
        .or_else(|| std::env::var("JECT_REGISTRY").ok())
        .unwrap_or_else(|| "https://packages.ject.dev".to_string());
    let resolved_version = resolve_registry_version(name, version, &registry)?;
    let dependency = RegistryDependency {
        version: resolved_version.clone(),
        requirement: (resolved_version != version).then(|| version.to_string()),
        registry: registry.clone(),
    };
    let destination = registry_cache_root()?.join(name).join(&resolved_version);
    if !destination.join(MANIFEST_FILE).is_file() {
        download_registry_package(name, &dependency, &destination)?;
    }
    let installed = load(&destination)?;
    if installed.name != name || installed.version != resolved_version {
        return Err(format!(
            "registry package {name}@{resolved_version} identifies itself as {}@{}",
            installed.name, installed.version
        ));
    }
    let registry = registry.replace('\\', "\\\\").replace('"', "\\\"");
    let value = if resolved_version == version {
        format!("{{ version = \"{resolved_version}\", registry = \"{registry}\" }}")
    } else {
        format!("{{ version = \"{resolved_version}\", requirement = \"{version}\", registry = \"{registry}\" }}")
    };
    update_dependency_value(&project.root.join(MANIFEST_FILE), name, Some(value))?;
    load(&project.root)
}

pub fn add_git_dependency(
    project: &Project,
    name: &str,
    url: &str,
    reference: Option<&str>,
) -> Result<Project, String> {
    validate_package_name(name)?;
    let reference = reference.unwrap_or("HEAD");
    let revision = resolve_git_revision(url, reference)?;
    let tracked = (!reference.starts_with("rev:")).then(|| reference.to_string());
    let dependency = GitDependency {
        url: url.to_string(),
        revision: revision.clone(),
        reference: tracked.clone(),
    };
    let destination = git_cache_root()?.join(repository_hash(url)).join(&revision);
    materialize_git_dependency(name, &dependency, &destination)?;
    let installed = load(&destination)?;
    validate_git_install(name, &dependency, &installed)?;
    if installed.name != name {
        return Err(format!(
            "git package at {url} identifies itself as '{}' instead of '{name}'",
            installed.name
        ));
    }
    let url = escape_manifest_string(url);
    let selector = match tracked.as_deref() {
        Some("HEAD") => ", head = true".to_string(),
        Some(reference) if reference.starts_with("branch:") => {
            format!(", branch = \"{}\"", escape_manifest_string(&reference[7..]))
        }
        Some(reference) if reference.starts_with("tag:") => {
            format!(", tag = \"{}\"", escape_manifest_string(&reference[4..]))
        }
        _ => String::new(),
    };
    let value = format!("{{ git = \"{url}\", rev = \"{revision}\"{selector} }}");
    update_dependency_value(&project.root.join(MANIFEST_FILE), name, Some(value))?;
    load(&project.root)
}

pub fn remove_dependency(project: &Project, name: &str) -> Result<Project, String> {
    if !project.dependencies.contains_key(name) {
        return Err(format!("package '{name}' is not a dependency"));
    }
    update_dependency_value(&project.root.join(MANIFEST_FILE), name, None)?;
    load(&project.root)
}

pub fn update_dependencies(
    project: &Project,
    selected: Option<&str>,
) -> Result<(Project, Vec<DependencyUpdate>), String> {
    if let Some(name) = selected {
        if !project.dependencies.contains_key(name) {
            return Err(format!("package '{name}' is not a dependency"));
        }
        if !project.registry_dependencies.contains_key(name)
            && !project.git_dependencies.contains_key(name)
        {
            return Err(format!(
                "package '{name}' is a path dependency and cannot be updated"
            ));
        }
    }
    let mut names: Vec<_> = project.registry_dependencies.keys().cloned().collect();
    names.sort();
    let mut changes = Vec::new();
    for name in names {
        if selected.is_some_and(|selected| selected != name) {
            continue;
        }
        let dependency = &project.registry_dependencies[&name];
        let Some(requirement) = dependency.requirement.as_deref() else {
            continue;
        };
        let resolved = resolve_registry_version(&name, requirement, &dependency.registry)?;
        if resolved == dependency.version {
            continue;
        }
        let registry = dependency
            .registry
            .replace('\\', "\\\\")
            .replace('"', "\\\"");
        let value = format!(
            "{{ version = \"{resolved}\", requirement = \"{requirement}\", registry = \"{registry}\" }}"
        );
        update_dependency_value(&project.root.join(MANIFEST_FILE), &name, Some(value))?;
        changes.push(DependencyUpdate {
            name,
            previous: dependency.version.clone(),
            current: resolved,
        });
    }
    let mut names: Vec<_> = project.git_dependencies.keys().cloned().collect();
    names.sort();
    for name in names {
        if selected.is_some_and(|selected| selected != name) {
            continue;
        }
        let dependency = &project.git_dependencies[&name];
        let Some(reference) = dependency.reference.as_deref() else {
            continue;
        };
        let resolved = resolve_git_revision(&dependency.url, reference)?;
        if resolved == dependency.revision {
            continue;
        }
        let selector = if reference == "HEAD" {
            ", head = true".to_string()
        } else if let Some(branch) = reference.strip_prefix("branch:") {
            format!(", branch = \"{}\"", escape_manifest_string(branch))
        } else if let Some(tag) = reference.strip_prefix("tag:") {
            format!(", tag = \"{}\"", escape_manifest_string(tag))
        } else {
            return Err(format!("invalid git reference '{reference}'"));
        };
        let url = escape_manifest_string(&dependency.url);
        let value = format!("{{ git = \"{url}\", rev = \"{resolved}\"{selector} }}");
        update_dependency_value(&project.root.join(MANIFEST_FILE), &name, Some(value))?;
        changes.push(DependencyUpdate {
            name,
            previous: dependency.revision.clone(),
            current: resolved,
        });
    }
    Ok((load(&project.root)?, changes))
}

fn escape_manifest_string(value: &str) -> String {
    value.replace('\\', "\\\\").replace('"', "\\\"")
}

fn validate_package_name(name: &str) -> Result<(), String> {
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(format!(
            "invalid package name '{name}'; use letters, digits, '-' or '_'"
        ));
    }
    Ok(())
}

fn update_dependency_value(
    manifest: &Path,
    name: &str,
    value: Option<String>,
) -> Result<(), String> {
    let source = fs::read_to_string(manifest)
        .map_err(|e| format!("failed to read {}: {e}", manifest.display()))?;
    let mut document = source
        .parse::<toml_edit::DocumentMut>()
        .map_err(|error| format!("invalid {}: {error}", manifest.display()))?;
    if !document.contains_key("dependencies") {
        document["dependencies"] = toml_edit::Item::Table(toml_edit::Table::new());
    }
    let dependencies = document["dependencies"]
        .as_table_mut()
        .ok_or_else(|| format!("[dependencies] in {} must be a table", manifest.display()))?;
    if let Some(value) = value {
        let parsed = value
            .parse::<toml_edit::Value>()
            .map_err(|error| format!("failed to encode dependency '{name}': {error}"))?;
        dependencies[name] = toml_edit::Item::Value(parsed);
    } else {
        dependencies.remove(name);
    }
    let updated = document.to_string();
    let temporary = manifest.with_extension("toml.tmp");
    fs::write(&temporary, updated)
        .map_err(|e| format!("failed to write {}: {e}", temporary.display()))?;
    fs::rename(&temporary, manifest)
        .map_err(|e| format!("failed to replace {}: {e}", manifest.display()))
}

pub fn set_native_dependency_trust(
    project: &Project,
    name: &str,
    trusted: bool,
) -> Result<Project, String> {
    validate_package_name(name)?;
    let dependencies = dependency_projects(project)?;
    let dependency = dependencies
        .iter()
        .find(|dependency| dependency.name == name)
        .ok_or_else(|| format!("package '{name}' is not in the dependency graph"))?;
    if dependency.native.is_none() {
        return Err(format!("dependency '{name}' has no native plugin"));
    }

    let mut names = match &project.trusted_native {
        Some(names) => names.clone(),
        None if trusted => HashSet::new(),
        None => dependencies
            .iter()
            .filter(|dependency| dependency.native.is_some())
            .map(|dependency| dependency.name.clone())
            .collect(),
    };
    if trusted {
        names.insert(name.to_string());
    } else {
        names.remove(name);
    }
    let mut sorted = names.into_iter().collect::<Vec<_>>();
    sorted.sort();

    let manifest = project.root.join(MANIFEST_FILE);
    let source = fs::read_to_string(&manifest)
        .map_err(|error| format!("failed to read {}: {error}", manifest.display()))?;
    let mut document = source
        .parse::<toml_edit::DocumentMut>()
        .map_err(|error| format!("invalid {}: {error}", manifest.display()))?;
    if !document.contains_key("security") {
        document["security"] = toml_edit::Item::Table(toml_edit::Table::new());
    }
    let security = document["security"]
        .as_table_mut()
        .ok_or_else(|| format!("[security] in {} must be a table", manifest.display()))?;
    let mut array = toml_edit::Array::new();
    for name in sorted {
        array.push(name);
    }
    security["trusted-native"] = toml_edit::value(array);

    let temporary = manifest.with_extension("toml.tmp");
    fs::write(&temporary, document.to_string())
        .map_err(|error| format!("failed to write {}: {error}", temporary.display()))?;
    fs::rename(&temporary, &manifest)
        .map_err(|error| format!("failed to replace {}: {error}", manifest.display()))?;
    load(&project.root)
}

fn dependency_line(path: &Path) -> String {
    let escaped = path
        .to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    format!("{{ path = \"{escaped}\" }}")
}

/// Resolve every dependency and write a deterministic, content-verified lockfile.
pub fn install(project: &Project) -> Result<Vec<Project>, String> {
    materialize_dependencies(project)?;
    let project = load(&project.root)?;
    let dependencies = dependency_projects(&project)?;
    let lock = render_lockfile(&project, &dependencies, false)?;
    write_lockfile(&project, &lock)?;
    Ok(dependencies)
}

/// Verify that the existing lockfile exactly describes the current dependency graph.
/// This never changes the lockfile and is intended for reproducible CI builds.
pub fn verify_lockfile(project: &Project) -> Result<Vec<Project>, String> {
    materialize_dependencies(project)?;
    let project = load(&project.root)?;
    let dependencies = dependency_projects(&project)?;
    let path = project.root.join(LOCK_FILE);
    let actual = fs::read_to_string(&path).map_err(|error| {
        format!(
            "locked install requires {}; run `ject install` to create it: {error}",
            path.display()
        )
    })?;
    let actual = actual.replace("\r\n", "\n");
    let legacy = actual.lines().nth(1) == Some("version = 2");
    let expected = render_lockfile(&project, &dependencies, legacy)?;
    if actual != expected {
        return Err(format!(
            "{} is out of date; run `ject install` and commit the result",
            path.display()
        ));
    }
    Ok(dependencies)
}

fn render_lockfile(
    project: &Project,
    dependencies: &[Project],
    legacy: bool,
) -> Result<String, String> {
    let mut locked = dependencies.to_vec();
    locked.push(project.clone());
    locked.sort_by(|a, b| a.name.cmp(&b.name).then(a.root.cmp(&b.root)));
    let format_version = if legacy { 2 } else { 3 };
    let mut lock =
        format!("# Generated by Ject. Do not edit by hand.\nversion = {format_version}\n");
    for package in &locked {
        let is_root = package.name == project.name;
        lock.push_str("\n[[package]]\n");
        lock.push_str(&format!("name = \"{}\"\n", package.name));
        lock.push_str(&format!("version = \"{}\"\n", package.version));
        if is_root && !legacy {
            lock.push_str("source = \"root\"\n");
        } else if let Some(source) = &package.registry_source {
            lock.push_str(&format!(
                "source = {}\n",
                toml_edit::Value::from(format!("registry+{}", source.registry))
            ));
            lock.push_str(&format!(
                "archive-checksum = \"{}\"\n",
                source.archive_checksum
            ));
        } else if let Some(source) = &package.git_source {
            lock.push_str(&format!(
                "source = {}\n",
                toml_edit::Value::from(format!("git+{}#{}", source.url, source.revision))
            ));
        } else if legacy {
            let canonical = package
                .root
                .canonicalize()
                .map_err(|e| format!("failed to lock {}: {e}", package.root.display()))?;
            lock.push_str(&format!("source = \"path+{}\"\n", canonical.display()));
        } else {
            lock.push_str("source = \"path\"\n");
        }
        if !is_root || legacy {
            lock.push_str(&format!("checksum = \"{}\"\n", package_checksum(package)?));
        }
        if !legacy {
            let mut names = package.dependencies.keys().collect::<Vec<_>>();
            names.sort_unstable();
            let dependencies: toml_edit::Array = names.into_iter().map(String::as_str).collect();
            lock.push_str(&format!("dependencies = {dependencies}\n"));
        }
        lock.push_str(&format!("native = {}\n", package.native.is_some()));
    }
    Ok(lock)
}

fn write_lockfile(project: &Project, lock: &str) -> Result<(), String> {
    let destination = project.root.join(LOCK_FILE);
    let temporary = project.root.join("Ject.lock.tmp");
    fs::write(&temporary, lock)
        .map_err(|e| format!("failed to write {}: {e}", temporary.display()))?;
    fs::rename(&temporary, &destination)
        .map_err(|e| format!("failed to replace {}: {e}", destination.display()))
}

/// Hash all package inputs that affect its Ject or native implementation.
pub fn package_checksum(project: &Project) -> Result<String, String> {
    package_checksum_root(&project.root)
}

fn package_checksum_root(root: &Path) -> Result<String, String> {
    fn collect(root: &Path, directory: &Path, files: &mut Vec<PathBuf>) -> Result<(), String> {
        let entries = fs::read_dir(directory)
            .map_err(|error| format!("failed to read {}: {error}", directory.display()))?;
        for entry in entries {
            let path = entry
                .map_err(|error| format!("failed to read {}: {error}", directory.display()))?
                .path();
            let relative = path.strip_prefix(root).unwrap_or(&path);
            if path.is_dir() {
                if matches!(
                    relative.file_name().and_then(|name| name.to_str()),
                    Some("target" | ".git")
                ) {
                    continue;
                }
                collect(root, &path, files)?;
            } else if !matches!(
                relative.file_name().and_then(|name| name.to_str()),
                Some(LOCK_FILE | "Ject.lock.tmp" | ".ject-source" | ".ject-git-source")
            ) {
                files.push(path);
            }
        }
        Ok(())
    }

    let root = root
        .canonicalize()
        .map_err(|error| format!("failed to checksum package {}: {error}", root.display()))?;
    let mut files = Vec::new();
    collect(&root, &root, &mut files)?;
    files.sort();
    let mut digest = Sha256::new();
    for path in files {
        let relative = path.strip_prefix(&root).unwrap_or(&path);
        let bytes = fs::read(&path)
            .map_err(|error| format!("failed to checksum {}: {error}", path.display()))?;
        let relative = relative
            .components()
            .map(|part| part.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        digest.update((relative.len() as u64).to_le_bytes());
        digest.update(relative.as_bytes());
        digest.update((bytes.len() as u64).to_le_bytes());
        digest.update(bytes);
    }
    Ok(format!("{:x}", digest.finalize()))
}

fn registry_cache_root() -> Result<PathBuf, String> {
    Ok(cache_root()?.join("registry/src"))
}

fn git_cache_root() -> Result<PathBuf, String> {
    Ok(cache_root()?.join("git/checkouts"))
}

fn cache_root() -> Result<PathBuf, String> {
    if let Some(root) = std::env::var_os("JECT_HOME") {
        return Ok(PathBuf::from(root));
    }
    std::env::var_os("HOME")
        .or_else(|| {
            cfg!(windows)
                .then(|| std::env::var_os("USERPROFILE"))
                .flatten()
        })
        .map(PathBuf::from)
        .map(|root| root.join(".ject"))
        .ok_or_else(|| "cannot locate Ject cache; set JECT_HOME".to_string())
}

fn repository_hash(url: &str) -> String {
    format!("{:x}", Sha256::digest(url.as_bytes()))
}

fn read_registry_source(root: &Path) -> Result<Option<RegistrySource>, String> {
    let path = root.join(".ject-source");
    if !path.is_file() {
        return Ok(None);
    }
    let source = fs::read_to_string(&path)
        .map_err(|error| format!("failed to read {}: {error}", path.display()))?;
    let mut lines = source.lines();
    let registry = lines.next().unwrap_or("").to_string();
    let archive_checksum = lines.next().unwrap_or("").to_string();
    let content_checksum = lines.next().map(str::to_string);
    if registry.is_empty() || archive_checksum.len() != 64 {
        return Err(format!("invalid registry metadata in {}", path.display()));
    }
    if let Some(expected) = &content_checksum {
        let actual = package_checksum_root(root)?;
        if expected != &actual {
            return Err(format!(
                "cached registry package at {} was modified: expected {expected}, got {actual}; remove it and run `ject install`",
                root.display()
            ));
        }
    }
    Ok(Some(RegistrySource {
        registry,
        archive_checksum,
        content_checksum,
    }))
}

fn read_git_source(root: &Path) -> Result<Option<GitSource>, String> {
    let path = root.join(".ject-git-source");
    if !path.is_file() {
        return Ok(None);
    }
    let source = fs::read_to_string(&path)
        .map_err(|error| format!("failed to read {}: {error}", path.display()))?;
    let mut lines = source.lines();
    let url = lines.next().unwrap_or("").to_string();
    let revision = lines.next().unwrap_or("").to_string();
    let content_checksum = lines.next().unwrap_or("").to_string();
    if url.is_empty() || !is_full_git_revision(&revision) || content_checksum.len() != 64 {
        return Err(format!("invalid git metadata in {}", path.display()));
    }
    let actual = package_checksum_root(root)?;
    if actual != content_checksum {
        return Err(format!(
            "cached git package at {} was modified: expected {content_checksum}, got {actual}; remove it and run `ject install`",
            root.display()
        ));
    }
    Ok(Some(GitSource {
        url,
        revision,
        content_checksum,
    }))
}

fn is_full_git_revision(revision: &str) -> bool {
    revision.len() == 40 && revision.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn resolve_git_revision(url: &str, reference: &str) -> Result<String, String> {
    if let Some(revision) = reference.strip_prefix("rev:") {
        if is_full_git_revision(revision) {
            return Ok(revision.to_ascii_lowercase());
        }
        return Err("--rev requires a full 40-character commit ID".to_string());
    }
    let remote_reference = if reference == "HEAD" {
        "HEAD".to_string()
    } else if let Some(branch) = reference.strip_prefix("branch:") {
        format!("refs/heads/{branch}")
    } else if let Some(tag) = reference.strip_prefix("tag:") {
        format!("refs/tags/{tag}")
    } else {
        return Err(format!("invalid git reference '{reference}'"));
    };
    let output = Command::new("git")
        .arg("ls-remote")
        .arg(url)
        .arg(&remote_reference)
        .arg(format!("{remote_reference}^{{}}"))
        .output()
        .map_err(|error| format!("failed to start git: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "git could not resolve {reference} from {url}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    stdout
        .lines()
        .rev()
        .filter_map(|line| line.split_whitespace().next())
        .find(|revision| is_full_git_revision(revision))
        .map(str::to_ascii_lowercase)
        .ok_or_else(|| format!("git reference '{reference}' was not found at {url}"))
}

fn validate_version(version: &str) -> Result<(), String> {
    Version::parse(version)
        .map(|_| ())
        .map_err(|error| format!("invalid semantic version '{version}': {error}"))
}

fn registry_url(registry: &str, name: &str, version: &str, suffix: &str) -> String {
    format!(
        "{}/{name}/{version}.tar.gz{suffix}",
        registry.trim_end_matches('/')
    )
}

fn registry_index_url(registry: &str, name: &str) -> String {
    format!("{}/{name}/index.json", registry.trim_end_matches('/'))
}

fn registry_versions(registry: &str, name: &str) -> Result<Vec<Version>, String> {
    let url = registry_index_url(registry, name);
    let bytes = read_registry_object(&url)?;
    let value: serde_json::Value = serde_json::from_slice(&bytes)
        .map_err(|error| format!("invalid registry index {url}: {error}"))?;
    let versions = value
        .get("versions")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| format!("registry index {url} has no versions array"))?;
    let mut parsed = versions
        .iter()
        .filter_map(serde_json::Value::as_str)
        .map(|version| {
            Version::parse(version)
                .map_err(|error| format!("invalid version '{version}' in {url}: {error}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    parsed.sort();
    parsed.dedup();
    Ok(parsed)
}

fn resolve_registry_version(
    name: &str,
    requirement: &str,
    registry: &str,
) -> Result<String, String> {
    if let Ok(version) = Version::parse(requirement) {
        return Ok(version.to_string());
    }
    let requirement = VersionReq::parse(requirement)
        .map_err(|error| format!("invalid version requirement '{requirement}': {error}"))?;
    registry_versions(registry, name)?
        .into_iter()
        .rev()
        .find(|version| requirement.matches(version))
        .map(|version| version.to_string())
        .ok_or_else(|| format!("no version of '{name}' matches '{requirement}' in {registry}"))
}

fn read_registry_object(url: &str) -> Result<Vec<u8>, String> {
    read_optional_registry_object(url)?.ok_or_else(|| format!("registry object not found: {url}"))
}

fn read_optional_registry_object(url: &str) -> Result<Option<Vec<u8>>, String> {
    if let Some(path) = url.strip_prefix("file://") {
        return match fs::read(path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(format!("failed to read {url}: {error}")),
        };
    }
    let response = match ureq::get(url).call() {
        Ok(response) => response,
        Err(ureq::Error::Status(404, _)) => return Ok(None),
        Err(error) => return Err(format!("failed to download {url}: {error}")),
    };
    let mut bytes = Vec::new();
    response
        .into_reader()
        .read_to_end(&mut bytes)
        .map_err(|error| format!("failed to read response from {url}: {error}"))?;
    Ok(Some(bytes))
}

fn write_registry_object(url: &str, bytes: &[u8], token: Option<&str>) -> Result<(), String> {
    if let Some(path) = url.strip_prefix("file://") {
        let path = Path::new(path);
        if path.exists() {
            if fs::read(path).map_err(|error| format!("failed to read {url}: {error}"))? == bytes {
                return Ok(());
            }
            return Err(format!(
                "registry object {url} already exists; published versions are immutable"
            ));
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("failed to create {}: {error}", parent.display()))?;
        }
        let temporary = path.with_extension("tmp");
        fs::write(&temporary, bytes)
            .map_err(|error| format!("failed to write {}: {error}", temporary.display()))?;
        return fs::rename(&temporary, path)
            .map_err(|error| format!("failed to publish {}: {error}", path.display()));
    }
    let mut request = ureq::put(url)
        .set("Content-Type", "application/octet-stream")
        .set("If-None-Match", "*");
    if let Some(token) = token {
        request = request.set("Authorization", &format!("Bearer {token}"));
    }
    match request.send_bytes(bytes) {
        Ok(_) => Ok(()),
        Err(ureq::Error::Status(409 | 412, _)) => {
            if read_optional_registry_object(url)?.as_deref() == Some(bytes) {
                Ok(())
            } else {
                Err(format!(
                    "registry object {url} already exists; published versions are immutable"
                ))
            }
        }
        Err(error) => Err(format!("failed to publish {url}: {error}")),
    }
}

fn replace_registry_object(url: &str, bytes: &[u8], token: Option<&str>) -> Result<(), String> {
    if let Some(path) = url.strip_prefix("file://") {
        let path = Path::new(path);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("failed to create {}: {error}", parent.display()))?;
        }
        let temporary = path.with_extension("tmp");
        fs::write(&temporary, bytes)
            .map_err(|error| format!("failed to write {}: {error}", temporary.display()))?;
        return fs::rename(&temporary, path)
            .map_err(|error| format!("failed to replace {}: {error}", path.display()));
    }
    let mut request = ureq::put(url).set("Content-Type", "application/json");
    if let Some(token) = token {
        request = request.set("Authorization", &format!("Bearer {token}"));
    }
    request
        .send_bytes(bytes)
        .map_err(|error| format!("failed to update {url}: {error}"))?;
    Ok(())
}

fn publish_registry_index(
    registry: &str,
    name: &str,
    version: &str,
    token: Option<&str>,
) -> Result<(), String> {
    let url = registry_index_url(registry, name);
    let mut versions = match read_optional_registry_object(&url)? {
        Some(bytes) => serde_json::from_slice::<serde_json::Value>(&bytes)
            .map_err(|error| format!("invalid registry index {url}: {error}"))?
            .get("versions")
            .and_then(serde_json::Value::as_array)
            .cloned()
            .ok_or_else(|| format!("registry index {url} has no versions array"))?,
        None => Vec::new(),
    };
    if !versions.iter().any(|value| value.as_str() == Some(version)) {
        versions.push(serde_json::Value::String(version.to_string()));
    }
    versions.sort_by(|left, right| {
        let left = left.as_str().and_then(|value| Version::parse(value).ok());
        let right = right.as_str().and_then(|value| Version::parse(value).ok());
        left.cmp(&right)
    });
    let bytes = serde_json::to_vec_pretty(&serde_json::json!({ "versions": versions }))
        .map_err(|error| format!("failed to encode registry index: {error}"))?;
    replace_registry_object(&url, &bytes, token)
}

/// Publish an immutable package archive and checksum to an HTTP(S) or file registry.
pub fn publish(project: &Project, registry: &str, token: Option<&str>) -> Result<String, String> {
    validate_package_name(&project.name)?;
    validate_version(&project.version)?;
    if project.version == "0.0.0" {
        return Err("set [package].version before publishing".to_string());
    }
    if project.dependencies.len()
        != project.registry_dependencies.len() + project.git_dependencies.len()
    {
        return Err(
            "published packages cannot contain path dependencies; use registry or git sources"
                .to_string(),
        );
    }
    if !project.entry.is_file() {
        return Err(format!(
            "package entry does not exist: {}",
            project.entry.display()
        ));
    }
    if let Some(native) = &project.native {
        let cargo_lock = native.path.join("Cargo.lock");
        if !cargo_lock.is_file() {
            return Err(format!(
                "native packages require a committed {} before publishing; run `cargo generate-lockfile --manifest-path {}`",
                cargo_lock.display(),
                native.path.join("Cargo.toml").display()
            ));
        }
    }
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    {
        let mut archive = Builder::new(&mut encoder);
        append_package_directory(&mut archive, &project.root, &project.root)?;
        archive
            .finish()
            .map_err(|error| format!("failed to finish package archive: {error}"))?;
    }
    let bytes = encoder
        .finish()
        .map_err(|error| format!("failed to compress package archive: {error}"))?;
    let checksum = format!("{:x}", Sha256::digest(&bytes));
    let archive_url = registry_url(registry, &project.name, &project.version, "");
    let checksum_url = registry_url(registry, &project.name, &project.version, ".sha256");
    write_registry_object(&archive_url, &bytes, token)?;
    write_registry_object(&checksum_url, format!("{checksum}\n").as_bytes(), token)?;
    publish_registry_index(registry, &project.name, &project.version, token)?;
    Ok(checksum)
}

fn append_package_directory<W: Write>(
    archive: &mut Builder<W>,
    root: &Path,
    directory: &Path,
) -> Result<(), String> {
    let mut entries = fs::read_dir(directory)
        .map_err(|error| format!("failed to read {}: {error}", directory.display()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| format!("failed to read {}: {error}", directory.display()))?;
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        let name = entry.file_name();
        if matches!(
            name.to_str(),
            Some(
                "target"
                    | ".git"
                    | LOCK_FILE
                    | "Ject.lock.tmp"
                    | ".ject-source"
                    | ".ject-git-source"
            )
        ) {
            continue;
        }
        if path.is_dir() {
            append_package_directory(archive, root, &path)?;
        } else if path.is_file() {
            let relative = path.strip_prefix(root).unwrap_or(&path);
            archive
                .append_path_with_name(&path, relative)
                .map_err(|error| format!("failed to archive {}: {error}", path.display()))?;
        }
    }
    Ok(())
}

fn materialize_dependencies(project: &Project) -> Result<(), String> {
    for (name, dependency) in &project.registry_dependencies {
        validate_package_name(name)?;
        validate_version(&dependency.version)?;
        let destination = project
            .dependencies
            .get(name)
            .ok_or_else(|| format!("registry dependency '{name}' has no cache destination"))?;
        if !destination.join(MANIFEST_FILE).is_file() {
            download_registry_package(name, dependency, destination)?;
        }
        let installed = load(destination)?;
        if installed.name != *name || installed.version != dependency.version {
            return Err(format!(
                "registry package {name}@{} identifies itself as {}@{}",
                dependency.version, installed.name, installed.version
            ));
        }
        materialize_dependencies(&installed)?;
    }
    for (name, dependency) in &project.git_dependencies {
        validate_package_name(name)?;
        if !is_full_git_revision(&dependency.revision) {
            return Err(format!(
                "git dependency '{name}' must use a full 40-character rev"
            ));
        }
        let destination = project
            .dependencies
            .get(name)
            .ok_or_else(|| format!("git dependency '{name}' has no cache destination"))?;
        materialize_git_dependency(name, dependency, destination)?;
        let installed = load(destination)?;
        validate_git_install(name, dependency, &installed)?;
        if installed.name != *name {
            return Err(format!(
                "git package at {} identifies itself as '{}' instead of '{name}'",
                dependency.url, installed.name
            ));
        }
        materialize_dependencies(&installed)?;
    }
    Ok(())
}

fn validate_git_install(
    name: &str,
    dependency: &GitDependency,
    installed: &Project,
) -> Result<(), String> {
    let source = installed.git_source.as_ref().ok_or_else(|| {
        format!(
            "cached git package '{name}' at {} has no source metadata; remove it and run `ject install`",
            installed.root.display()
        )
    })?;
    if source.url != dependency.url || source.revision != dependency.revision {
        return Err(format!(
            "cached git package '{name}' has source {}#{}, expected {}#{}; remove it and run `ject install`",
            source.url, source.revision, dependency.url, dependency.revision
        ));
    }
    Ok(())
}

fn materialize_git_dependency(
    name: &str,
    dependency: &GitDependency,
    destination: &Path,
) -> Result<(), String> {
    if destination.join(MANIFEST_FILE).is_file() {
        return Ok(());
    }
    let parent = destination
        .parent()
        .ok_or_else(|| format!("invalid git cache path {}", destination.display()))?;
    fs::create_dir_all(parent)
        .map_err(|error| format!("failed to create {}: {error}", parent.display()))?;
    let temporary = parent.join(format!(".{name}-{}.tmp", std::process::id()));
    if temporary.exists() {
        fs::remove_dir_all(&temporary)
            .map_err(|error| format!("failed to clear {}: {error}", temporary.display()))?;
    }
    let clone = Command::new("git")
        .arg("clone")
        .arg("--quiet")
        .arg("--no-checkout")
        .arg(&dependency.url)
        .arg(&temporary)
        .status()
        .map_err(|error| format!("failed to start git: {error}"))?;
    if !clone.success() {
        let _ = fs::remove_dir_all(&temporary);
        return Err(format!("failed to clone git dependency '{name}'"));
    }
    let checkout = Command::new("git")
        .args(["-c", "core.autocrlf=false"])
        .arg("-C")
        .arg(&temporary)
        .arg("checkout")
        .arg("--quiet")
        .arg("--detach")
        .arg(&dependency.revision)
        .status()
        .map_err(|error| format!("failed to start git: {error}"))?;
    if !checkout.success() {
        let _ = fs::remove_dir_all(&temporary);
        return Err(format!(
            "git dependency '{name}' does not contain revision {}",
            dependency.revision
        ));
    }
    fs::remove_dir_all(temporary.join(".git"))
        .map_err(|error| format!("failed to finalize git dependency '{name}': {error}"))?;
    let content_checksum = package_checksum_root(&temporary)?;
    fs::write(
        temporary.join(".ject-git-source"),
        format!(
            "{}\n{}\n{}\n",
            dependency.url, dependency.revision, content_checksum
        ),
    )
    .map_err(|error| format!("failed to write git metadata: {error}"))?;
    publish_git_checkout(&temporary, destination)
}

fn publish_git_checkout(temporary: &Path, destination: &Path) -> Result<(), String> {
    match fs::rename(temporary, destination) {
        Ok(()) => Ok(()),
        // Another process may have published this URL and revision while we
        // cloned it. The caller still loads and validates the winning checkout.
        Err(_)
            if destination.join(MANIFEST_FILE).is_file()
                && destination.join(".ject-git-source").is_file() =>
        {
            fs::remove_dir_all(temporary)
                .map_err(|error| format!("failed to remove {}: {error}", temporary.display()))
        }
        Err(error) => Err(format!(
            "failed to install {}: {error}",
            destination.display()
        )),
    }
}

fn download_registry_package(
    name: &str,
    dependency: &RegistryDependency,
    destination: &Path,
) -> Result<(), String> {
    let archive_url = registry_url(&dependency.registry, name, &dependency.version, "");
    let checksum_url = registry_url(&dependency.registry, name, &dependency.version, ".sha256");
    let expected = String::from_utf8(read_registry_object(&checksum_url)?)
        .map_err(|_| format!("registry checksum for {name} is not UTF-8"))?;
    let expected = expected.split_whitespace().next().unwrap_or("");
    let bytes = read_registry_object(&archive_url)?;
    let actual = format!("{:x}", Sha256::digest(&bytes));
    if actual != expected {
        return Err(format!(
            "checksum mismatch for {name}@{}: expected {expected}, got {actual}",
            dependency.version
        ));
    }
    let parent = destination
        .parent()
        .ok_or_else(|| format!("invalid cache path {}", destination.display()))?;
    fs::create_dir_all(parent)
        .map_err(|error| format!("failed to create {}: {error}", parent.display()))?;
    let temporary = parent.join(format!(".{}-{}.tmp", name, std::process::id()));
    if temporary.exists() {
        fs::remove_dir_all(&temporary)
            .map_err(|error| format!("failed to clear {}: {error}", temporary.display()))?;
    }
    fs::create_dir(&temporary)
        .map_err(|error| format!("failed to create {}: {error}", temporary.display()))?;
    let extraction = (|| {
        let mut archive = Archive::new(GzDecoder::new(bytes.as_slice()));
        archive
            .unpack(&temporary)
            .map_err(|error| format!("failed to unpack {archive_url}: {error}"))?;
        let content_checksum = package_checksum_root(&temporary)?;
        fs::write(
            temporary.join(".ject-source"),
            format!("{}\n{actual}\n{content_checksum}\n", dependency.registry),
        )
        .map_err(|error| format!("failed to write registry metadata: {error}"))
    })();
    if let Err(error) = extraction {
        let _ = fs::remove_dir_all(&temporary);
        return Err(error);
    }
    fs::rename(&temporary, destination)
        .map_err(|error| format!("failed to install {}: {error}", destination.display()))
}

pub fn dependency_projects(project: &Project) -> Result<Vec<Project>, String> {
    fn visit(
        project: &Project,
        seen: &mut HashSet<PathBuf>,
        active: &mut Vec<(String, PathBuf)>,
        names: &mut HashMap<String, PathBuf>,
        output: &mut Vec<Project>,
    ) -> Result<(), String> {
        let mut dependencies: Vec<_> = project.dependencies.iter().collect();
        dependencies.sort_by_key(|(name, _)| *name);
        for (declared_name, root) in dependencies {
            let canonical = root.canonicalize().map_err(|e| {
                format!("failed to resolve dependency path {}: {e}", root.display())
            })?;
            if let Some(position) = active.iter().position(|(_, path)| path == &canonical) {
                let mut chain: Vec<_> = active[position..]
                    .iter()
                    .map(|(name, _)| name.as_str())
                    .collect();
                chain.push(declared_name);
                return Err(format!("dependency cycle detected: {}", chain.join(" -> ")));
            }
            let dependency = load(&canonical)?;
            if dependency.name != *declared_name {
                return Err(format!(
                    "dependency is named '{}' but is declared as '{}' in package '{}'",
                    dependency.name, declared_name, project.name
                ));
            }
            if let Some(existing) = names.get(&dependency.name) {
                if existing != &canonical {
                    return Err(format!(
                        "package '{}' resolves to both {} and {}",
                        dependency.name,
                        existing.display(),
                        canonical.display()
                    ));
                }
            } else {
                names.insert(dependency.name.clone(), canonical.clone());
            }
            if !seen.insert(canonical.clone()) {
                continue;
            }
            active.push((dependency.name.clone(), canonical));
            visit(&dependency, seen, active, names, output)?;
            active.pop();
            output.push(dependency);
        }
        Ok(())
    }

    let mut output = Vec::new();
    let mut seen = HashSet::new();
    let root = project.root.canonicalize().map_err(|error| {
        format!(
            "failed to resolve package path {}: {error}",
            project.root.display()
        )
    })?;
    seen.insert(root.clone());
    let mut active = vec![(project.name.clone(), root.clone())];
    let mut names = HashMap::from([(project.name.clone(), root)]);
    visit(project, &mut seen, &mut active, &mut names, &mut output)?;
    Ok(output)
}

/// Return every Ject source owned by a package in deterministic order.
/// The configured entry is included even when it lives outside `src/`.
pub fn source_files(project: &Project) -> Result<Vec<PathBuf>, String> {
    fn visit(directory: &Path, files: &mut Vec<PathBuf>) -> Result<(), String> {
        if !directory.is_dir() {
            return Ok(());
        }
        let entries = fs::read_dir(directory)
            .map_err(|error| format!("failed to read {}: {error}", directory.display()))?;
        for entry in entries {
            let path = entry
                .map_err(|error| format!("failed to read {}: {error}", directory.display()))?
                .path();
            if path.is_dir() {
                visit(&path, files)?;
            } else if path.extension().and_then(|value| value.to_str()) == Some("ject") {
                files.push(path);
            }
        }
        Ok(())
    }

    let mut files = Vec::new();
    visit(&project.root.join("src"), &mut files)?;
    if project.entry.is_file() && !files.contains(&project.entry) {
        files.push(project.entry.clone());
    }
    files.sort();
    files.dedup();
    Ok(files)
}

pub fn build_native(project: &Project, release: bool) -> Result<Option<PathBuf>, String> {
    let Some(native) = &project.native else {
        return Ok(None);
    };
    let manifest = native.path.join("Cargo.toml");
    if !manifest.is_file() {
        return Err(format!(
            "native Cargo manifest not found: {}",
            manifest.display()
        ));
    }
    let target = native.path.join("target");
    let mut command = Command::new("cargo");
    command
        .arg("build")
        .arg("--manifest-path")
        .arg(&manifest)
        .arg("--target-dir")
        .arg(&target);
    if project.registry_source.is_some() || project.git_source.is_some() {
        command.arg("--locked");
    }
    if release {
        command.arg("--release");
    }
    let status = command
        .status()
        .map_err(|e| format!("failed to start Cargo for native package: {e}"))?;
    if !status.success() {
        return Err(format!("native build failed with status {status}"));
    }
    let profile = if release { "release" } else { "debug" };
    let artifact = target
        .join(profile)
        .join(dynamic_library_name(&native.library));
    if !artifact.is_file() {
        return Err(format!(
            "native build succeeded but artifact was not found: {}",
            artifact.display()
        ));
    }
    Ok(Some(artifact))
}

pub fn build_native_graph(project: &Project, release: bool) -> Result<Vec<PathBuf>, String> {
    let dependencies = dependency_projects(project)?;
    validate_native_trust(project, &dependencies)?;
    let mut artifacts = Vec::new();
    for dependency in dependencies {
        if let Some(artifact) = build_native(&dependency, release)? {
            artifacts.push(artifact);
        }
    }
    if let Some(artifact) = build_native(project, release)? {
        artifacts.push(artifact);
    }
    Ok(artifacts)
}

pub fn validate_native_trust(project: &Project, dependencies: &[Project]) -> Result<(), String> {
    let Some(trusted) = &project.trusted_native else {
        return Ok(());
    };
    let mut denied = dependencies
        .iter()
        .filter(|dependency| dependency.native.is_some() && !trusted.contains(&dependency.name))
        .map(|dependency| dependency.name.as_str())
        .collect::<Vec<_>>();
    denied.sort_unstable();
    if denied.is_empty() {
        return Ok(());
    }
    Err(format!(
        "native dependency {} not trusted by package '{}'; add {} to [security].trusted-native only after reviewing its Rust code",
        denied
            .iter()
            .map(|name| format!("'{name}'"))
            .collect::<Vec<_>>()
            .join(", "),
        project.name,
        if denied.len() == 1 { "it" } else { "them" }
    ))
}

pub fn find_native_artifact(project: &Project) -> Result<Option<PathBuf>, String> {
    let Some(native) = &project.native else {
        return Ok(None);
    };
    for profile in ["debug", "release"] {
        let artifact = native
            .path
            .join("target")
            .join(profile)
            .join(dynamic_library_name(&native.library));
        if artifact.is_file() {
            return Ok(Some(artifact));
        }
    }
    Err(format!(
        "native artifact for '{}' is missing; run `ject build`",
        project.name
    ))
}

fn dynamic_library_name(name: &str) -> String {
    if cfg!(target_os = "windows") {
        format!("{name}.dll")
    } else if cfg!(target_os = "macos") {
        format!("lib{name}.dylib")
    } else {
        format!("lib{name}.so")
    }
}

pub fn init(root: &Path, name: &str, library: bool, native: bool) -> Result<Project, String> {
    let manifest = root.join(MANIFEST_FILE);
    if manifest.exists() {
        return Err(format!("{} already exists", manifest.display()));
    }
    let source_dir = root.join("src");
    fs::create_dir_all(&source_dir)
        .map_err(|e| format!("failed to create {}: {e}", source_dir.display()))?;
    let library = library || native;
    let entry_name = if library { "lib.ject" } else { "main.ject" };
    let entry_rel = format!("src/{entry_name}");
    let native_manifest = if native {
        format!(
            "\n[native]\nlanguage = \"rust\"\npath = \"native\"\nabi = \"ject-native-1\"\nlibrary = \"{}\"\n",
            name.replace('-', "_")
        )
    } else {
        String::new()
    };
    let manifest_source = format!(
        "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2026\"\nentry = \"{entry_rel}\"\n{native_manifest}\n[dependencies]\n"
    );
    fs::write(&manifest, manifest_source)
        .map_err(|e| format!("failed to write {}: {e}", manifest.display()))?;
    let entry = source_dir.join(entry_name);
    let starter = if native {
        format!(
            "import \"@native/{name}\" as native\n\nexport fn hello(name)\n    assert(type_of(name) == \"string\", \"hello requires a string\")\n    return native.hello(name)\nend\n"
        )
    } else if library {
        "export fn hello(name)\n    return \"Hello, $name!\"\nend\n".to_string()
    } else {
        "print \"Hello from Ject!\"\n".to_string()
    };
    fs::write(&entry, starter).map_err(|e| format!("failed to write {}: {e}", entry.display()))?;
    if native {
        scaffold_native(root, name)?;
    }
    load(root)
}

fn scaffold_native(root: &Path, name: &str) -> Result<(), String> {
    let native_src = root.join("native/src");
    fs::create_dir_all(&native_src)
        .map_err(|e| format!("failed to create {}: {e}", native_src.display()))?;
    let sdk_root = root.join("native/ject-native");
    let sdk_src = sdk_root.join("src");
    fs::create_dir_all(&sdk_src)
        .map_err(|e| format!("failed to create {}: {e}", sdk_src.display()))?;
    fs::write(
        sdk_root.join("Cargo.toml"),
        include_str!("../crates/ject-native/Cargo.toml"),
    )
    .map_err(|e| format!("failed to write native/ject-native/Cargo.toml: {e}"))?;
    fs::write(
        sdk_src.join("lib.rs"),
        include_str!("../crates/ject-native/src/lib.rs"),
    )
    .map_err(|e| format!("failed to write native/ject-native/src/lib.rs: {e}"))?;
    let cargo = format!(
        "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[lib]\ncrate-type = [\"cdylib\"]\n\n[dependencies]\nject-native = {{ path = \"ject-native\" }}\nserde_json = \"1.0\"\n\n[workspace]\n"
    );
    fs::write(root.join("native/Cargo.toml"), cargo)
        .map_err(|e| format!("failed to write native/Cargo.toml: {e}"))?;
    let rust = format!(
        "use serde_json::{{json, Value}};\n\nfn call(function: &str, args: Vec<Value>) -> Result<Value, String> {{\n    match function {{\n        \"hello\" => {{\n            let name = args.first().and_then(Value::as_str).ok_or_else(|| \"hello expects a string\".to_string())?;\n            Ok(json!(format!(\"Hello, {{name}}!\")))\n        }}\n        _ => Err(format!(\"unknown function '{{function}}'\")),\n    }}\n}}\n\nject_native::ject_plugin!(\"{name}\", [\"hello\"], call);\n"
    );
    fs::write(native_src.join("lib.rs"), rust)
        .map_err(|e| format!("failed to write native/src/lib.rs: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn published_git_checkout_wins_and_losing_staging_is_removed() {
        let root = std::env::temp_dir().join(format!(
            "ject-git-cache-publish-test-{}", std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        let destination = root.join("destination");
        let winner = root.join("winner");
        let loser = root.join("loser");
        for (stage, value) in [(&winner, "winner"), (&loser, "loser")] {
            fs::create_dir_all(stage).unwrap();
            fs::write(stage.join(MANIFEST_FILE), value).unwrap();
            fs::write(stage.join(".ject-git-source"), value).unwrap();
        }
        publish_git_checkout(&winner, &destination).unwrap();
        publish_git_checkout(&loser, &destination).unwrap();
        assert_eq!(
            fs::read_to_string(destination.join(MANIFEST_FILE)).unwrap(),
            "winner"
        );
        assert!(!loser.exists());

        // An incomplete destination is not accepted as a racing winner.
        fs::remove_file(destination.join(".ject-git-source")).unwrap();
        fs::create_dir_all(&loser).unwrap();
        fs::write(loser.join(MANIFEST_FILE), "rejected").unwrap();
        assert!(publish_git_checkout(&loser, &destination).is_err());
        assert_eq!(
            fs::read_to_string(destination.join(MANIFEST_FILE)).unwrap(),
            "winner"
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn loads_manifest_defaults() {
        let root = std::env::temp_dir().join(format!("ject-package-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("src/deep")).unwrap();
        fs::write(root.join(MANIFEST_FILE), "[package]\nname = \"demo\"\n").unwrap();
        let project = discover(&root.join("src/deep")).unwrap();
        assert_eq!(project.name, "demo");
        assert_eq!(project.entry, root.join("src/main.ject"));
        assert!(project.native.is_none());
        assert!(project.dependencies.is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn loads_native_and_path_dependencies() {
        let root =
            std::env::temp_dir().join(format!("ject-native-manifest-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        fs::write(
            root.join(MANIFEST_FILE),
            "[package]\nname = \"mixed\"\n[native]\npath = \"native\"\nlibrary = \"mixed_impl\"\n[dependencies]\nhelper = { path = \"../helper\" }\n",
        )
        .unwrap();
        let project = load(&root).unwrap();
        let native = project.native.unwrap();
        assert_eq!(native.library, "mixed_impl");
        assert_eq!(native.abi, "ject-native-1");
        assert_eq!(project.dependencies["helper"], root.join("../helper"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn native_dependency_trust_is_explicit_when_security_policy_is_present() {
        let root = std::env::temp_dir().join(format!(
            "ject-native-trust-test-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&root);
        let app = root.join("app");
        let native = root.join("native_tools");
        fs::create_dir_all(&app).unwrap();
        fs::create_dir_all(&native).unwrap();
        fs::write(
            native.join(MANIFEST_FILE),
            "[package]\nname = \"native_tools\"\n[native]\npath = \"native\"\n",
        )
        .unwrap();
        fs::write(
            app.join(MANIFEST_FILE),
            "# keep this comment\n[package]\nname = \"app\"\n[security]\ntrusted-native = []\n[dependencies]\nnative_tools = { path = \"../native_tools\" }\n",
        )
        .unwrap();

        let project = load(&app).unwrap();
        let dependencies = dependency_projects(&project).unwrap();
        let error = validate_native_trust(&project, &dependencies).unwrap_err();
        assert!(error.contains("native dependency 'native_tools' not trusted"));
        assert!(error.contains("reviewing its Rust code"));
        let build_error = build_native_graph(&project, false).unwrap_err();
        assert!(build_error.contains("native dependency 'native_tools' not trusted"));
        assert!(!build_error.contains("Cargo manifest"));

        let project = set_native_dependency_trust(&project, "native_tools", true).unwrap();
        let updated_manifest = fs::read_to_string(app.join(MANIFEST_FILE)).unwrap();
        assert!(updated_manifest.contains("# keep this comment"));
        assert!(updated_manifest.contains("trusted-native = [\"native_tools\"]"));
        let dependencies = dependency_projects(&project).unwrap();
        validate_native_trust(&project, &dependencies).unwrap();

        let project = set_native_dependency_trust(&project, "native_tools", false).unwrap();
        let dependencies = dependency_projects(&project).unwrap();
        assert!(validate_native_trust(&project, &dependencies).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rejects_malformed_native_trust_policies() {
        let root = std::env::temp_dir().join(format!(
            "ject-native-policy-test-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        for (policy, expected) in [
            ("trusted-native = \"jgui\"", "must be an array"),
            ("trusted-native = [\"jgui\", 2]", "only package names"),
            ("trusted-native = [\"jgui\", \"jgui\"]", "duplicate package"),
            ("allow-native = true", "unsupported field"),
        ] {
            fs::write(
                root.join(MANIFEST_FILE),
                format!("[package]\nname = \"app\"\n[security]\n{policy}\n"),
            )
            .unwrap();
            let error = load(&root).unwrap_err();
            assert!(error.contains(expected), "{policy}: {error}");
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn parses_toml_dependencies_without_confusing_comments_or_commas() {
        let root = std::env::temp_dir().join(format!(
            "ject-toml-manifest-test-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        fs::write(
            root.join(MANIFEST_FILE),
            "[package]\nname = \"manifest_test\" # a real TOML comment\n[dependencies]\ndemo = { version = \"1.4.0\", requirement = \">=1.0, <2.0\", registry = \"https://example.test/a#b\" }\n",
        )
        .unwrap();
        let project = load(&root).unwrap();
        let dependency = &project.registry_dependencies["demo"];
        assert_eq!(dependency.version, "1.4.0");
        assert_eq!(dependency.requirement.as_deref(), Some(">=1.0, <2.0"));
        assert_eq!(dependency.registry, "https://example.test/a#b");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rejects_ambiguous_and_mistyped_dependency_sources() {
        let root = std::env::temp_dir().join(format!(
            "ject-invalid-manifest-test-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        fs::write(
            root.join(MANIFEST_FILE),
            "[package]\nname = \"invalid\"\n[dependencies]\ndemo = { path = \"../demo\", version = \"1.0.0\" }\n",
        )
        .unwrap();
        assert!(load(&root).unwrap_err().contains("exactly one"));
        fs::write(
            root.join(MANIFEST_FILE),
            "[package]\nname = \"invalid\"\n[dependencies]\ndemo = { version = \"1.0.0\", requirment = \"^1\" }\n",
        )
        .unwrap();
        assert!(load(&root)
            .unwrap_err()
            .contains("unsupported field `requirment`"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn dependency_edits_preserve_manifest_comments_and_multiline_values() {
        let root = std::env::temp_dir().join(format!(
            "ject-manifest-edit-test-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let manifest = root.join(MANIFEST_FILE);
        fs::write(
            &manifest,
            "# keep this comment\n[package]\nname = \"edit_test\"\n\n[metadata]\nvalues = [\n    \"one\",\n    \"two\",\n]\n",
        )
        .unwrap();
        update_dependency_value(
            &manifest,
            "demo",
            Some("{ path = \"../demo\" }".to_string()),
        )
        .unwrap();
        let edited = fs::read_to_string(&manifest).unwrap();
        assert!(edited.contains("# keep this comment"));
        assert!(edited.contains("values = [\n    \"one\",\n    \"two\",\n]"));
        assert!(edited.contains("demo = { path = \"../demo\" }"));
        update_dependency_value(&manifest, "demo", None).unwrap();
        assert!(!fs::read_to_string(&manifest).unwrap().contains("demo ="));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn source_files_include_nested_modules_and_external_entry() {
        let root = std::env::temp_dir().join(format!(
            "ject-package-sources-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        fs::create_dir_all(root.join("src/nested")).unwrap();
        fs::create_dir_all(root.join("app")).unwrap();
        fs::write(
            root.join(MANIFEST_FILE),
            "[package]\nname = \"sources\"\nentry = \"app/start.ject\"\n",
        )
        .unwrap();
        fs::write(root.join("src/lib.ject"), "export value = 1").unwrap();
        fs::write(root.join("src/nested/tool.ject"), "export value = 2").unwrap();
        fs::write(root.join("src/ignored.txt"), "not Ject").unwrap();
        fs::write(root.join("app/start.ject"), "print \"start\"").unwrap();

        let files = source_files(&load(&root).unwrap()).unwrap();
        assert_eq!(files.len(), 3);
        assert!(files.iter().any(|path| path.ends_with("app/start.ject")));
        assert!(files
            .iter()
            .any(|path| path.ends_with("src/nested/tool.ject")));
        assert!(!files.iter().any(|path| path.ends_with("ignored.txt")));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn scaffolds_a_mixed_package() {
        let root =
            std::env::temp_dir().join(format!("ject-native-scaffold-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();

        let project = init(&root, "hello_native", false, true).unwrap();
        assert_eq!(project.entry, root.join("src/lib.ject"));
        assert_eq!(project.native.as_ref().unwrap().library, "hello_native");
        assert!(root.join("native/Cargo.toml").is_file());
        assert!(root.join("native/ject-native/Cargo.toml").is_file());
        assert!(root.join("native/ject-native/src/lib.rs").is_file());
        let native_manifest = fs::read_to_string(root.join("native/Cargo.toml")).unwrap();
        assert!(native_manifest.contains("path = \"ject-native\""));
        assert!(!native_manifest.contains(env!("CARGO_MANIFEST_DIR")));
        let facade = fs::read_to_string(root.join("src/lib.ject")).unwrap();
        assert!(facade.contains("@native/hello_native"));
        let rust = fs::read_to_string(root.join("native/src/lib.rs")).unwrap();
        assert!(rust.contains("ject_native::ject_plugin!"));
        let registry = format!("file://{}", root.join("registry").display());
        let error = publish(&project, &registry, None).unwrap_err();
        assert!(error.contains("native packages require a committed"));

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn adds_installs_and_removes_local_dependency() {
        let base = std::env::temp_dir().join(format!("ject-install-test-{}", std::process::id()));
        let app = base.join("app");
        let library = base.join("helper");
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&app).unwrap();
        fs::create_dir_all(&library).unwrap();
        init(&app, "app", false, false).unwrap();
        init(&library, "helper", true, false).unwrap();

        let project = load(&app).unwrap();
        let updated = add_path_dependency(&project, "helper", Path::new("../helper")).unwrap();
        assert!(updated.dependencies.contains_key("helper"));
        let dependencies = dependency_projects(&updated).unwrap();
        let legacy_lock = render_lockfile(&updated, &dependencies, true).unwrap();
        write_lockfile(&updated, &legacy_lock).unwrap();
        verify_lockfile(&updated).unwrap();
        let installed = install(&updated).unwrap();
        assert_eq!(installed.len(), 1);
        let lock = fs::read_to_string(app.join(LOCK_FILE)).unwrap();
        assert!(lock.contains("name = \"app\""));
        assert!(lock.contains("name = \"helper\""));
        assert!(lock.contains("source = \"path\""));
        assert!(lock.contains("version = 3"));
        assert!(lock.contains("dependencies = [\"helper\"]"));
        assert!(lock.contains("checksum = \""));
        verify_lockfile(&updated).unwrap();

        fs::write(app.join("src/main.ject"), "print(\"updated source\")\n").unwrap();
        verify_lockfile(&updated).unwrap();
        let relocated = base.join("relocated");
        fs::create_dir_all(&relocated).unwrap();
        let relocated_app = relocated.join("app");
        let relocated_library = relocated.join("helper");
        fs::rename(&app, &relocated_app).unwrap();
        fs::rename(&library, &relocated_library).unwrap();
        verify_lockfile(&load(&relocated_app).unwrap()).unwrap();
        fs::rename(relocated_app, &app).unwrap();
        fs::rename(relocated_library, &library).unwrap();

        fs::write(library.join("src/lib.ject"), "export changed = true\n").unwrap();
        let error = verify_lockfile(&updated).unwrap_err();
        assert!(error.contains("out of date"));
        install(&updated).unwrap();
        verify_lockfile(&updated).unwrap();

        let updated = remove_dependency(&updated, "helper").unwrap();
        assert!(!updated.dependencies.contains_key("helper"));
        install(&updated).unwrap();
        let lock = fs::read_to_string(app.join(LOCK_FILE)).unwrap();
        assert!(!lock.contains("name = \"helper\""));
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn package_checksum_is_stable_and_ignores_build_output() {
        let root = std::env::temp_dir().join(format!(
            "ject-checksum-test-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let project = init(&root, "checksummed", true, false).unwrap();
        let original = package_checksum(&project).unwrap();
        assert_eq!(original, package_checksum(&project).unwrap());

        fs::create_dir_all(root.join("target/debug")).unwrap();
        fs::write(root.join("target/debug/artifact"), "ignored").unwrap();
        assert_eq!(original, package_checksum(&project).unwrap());

        fs::write(root.join("src/lib.ject"), "export value = 2\n").unwrap();
        assert_ne!(original, package_checksum(&project).unwrap());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn package_checksum_uses_forward_slashes() {
        let root = std::env::temp_dir().join(format!(
            "ject-checksum-path-test-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        fs::create_dir_all(root.join("src")).unwrap();
        let relative = b"src/main.ject";
        let content = b"print(1)\n";
        fs::write(root.join("src/main.ject"), content).unwrap();

        let mut expected = Sha256::new();
        expected.update((relative.len() as u64).to_le_bytes());
        expected.update(relative);
        expected.update((content.len() as u64).to_le_bytes());
        expected.update(content);
        assert_eq!(
            package_checksum_root(&root).unwrap(),
            format!("{:x}", expected.finalize())
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn publishes_and_installs_a_checksummed_registry_archive() {
        let base = std::env::temp_dir().join(format!(
            "ject-registry-test-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let source = base.join("source");
        let registry = base.join("registry");
        let destination = base.join("cache/demo/0.1.0");
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&source).unwrap();
        let project = init(&source, "demo", true, false).unwrap();
        fs::create_dir_all(source.join("target")).unwrap();
        fs::write(source.join("target/ignored"), "build output").unwrap();
        let registry_url = format!("file://{}", registry.display());

        let checksum = publish(&project, &registry_url, None).unwrap();
        assert!(registry.join("demo/0.1.0.tar.gz").is_file());
        let index = fs::read_to_string(registry.join("demo/index.json")).unwrap();
        assert!(index.contains("0.1.0"));
        let dependency = RegistryDependency {
            version: "0.1.0".to_string(),
            requirement: None,
            registry: registry_url.clone(),
        };
        download_registry_package("demo", &dependency, &destination).unwrap();
        assert!(destination.join("src/lib.ject").is_file());
        assert!(!destination.join("target").exists());
        let installed = load(&destination).unwrap();
        assert_eq!(
            installed.registry_source.as_ref().unwrap().archive_checksum,
            checksum
        );
        let consumer_root = base.join("consumer");
        fs::create_dir(&consumer_root).unwrap();
        let consumer = init(&consumer_root, "consumer", false, false).unwrap();
        let lock = render_lockfile(&consumer, &[installed], false).unwrap();
        let locked_source = toml_edit::Value::from(format!("registry+{registry_url}"));
        assert!(lock.contains(&format!("source = {locked_source}")));
        assert!(lock.contains(&format!("archive-checksum = \"{checksum}\"")));
        assert_eq!(publish(&project, &registry_url, None).unwrap(), checksum);
        fs::write(source.join("src/lib.ject"), "export changed = true\n").unwrap();
        let error = publish(&project, &registry_url, None).unwrap_err();
        assert!(error.contains("published versions are immutable"));

        fs::write(destination.join("src/lib.ject"), "export tampered = true\n").unwrap();
        let error = load(&destination).unwrap_err();
        assert!(error.contains("cached registry package") && error.contains("was modified"));

        fs::write(registry.join("demo/0.1.0.tar.gz.sha256"), "00\n").unwrap();
        let error = download_registry_package("demo", &dependency, &base.join("bad")).unwrap_err();
        assert!(error.contains("checksum mismatch"));
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn resolves_ranges_and_updates_exact_manifest_selections() {
        let base = std::env::temp_dir().join(format!(
            "ject-version-range-test-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let registry = base.join("registry");
        let registry_url = format!("file://{}", registry.display());
        let _ = fs::remove_dir_all(&base);
        for version in ["1.0.0", "1.4.0", "2.0.0"] {
            let root = base.join(format!("source-{version}"));
            fs::create_dir_all(&root).unwrap();
            init(&root, "demo", true, false).unwrap();
            let manifest = root.join(MANIFEST_FILE);
            let source = fs::read_to_string(&manifest)
                .unwrap()
                .replace("version = \"0.1.0\"", &format!("version = \"{version}\""));
            fs::write(&manifest, source).unwrap();
            publish(&load(&root).unwrap(), &registry_url, None).unwrap();
        }
        assert_eq!(
            resolve_registry_version("demo", "^1.0", &registry_url).unwrap(),
            "1.4.0"
        );
        assert_eq!(
            resolve_registry_version("demo", ">=1.0, <2.0", &registry_url).unwrap(),
            "1.4.0"
        );

        let app = base.join("app");
        fs::create_dir_all(&app).unwrap();
        init(&app, "app", false, false).unwrap();
        let manifest = app.join(MANIFEST_FILE);
        fs::write(
            &manifest,
            format!(
                "[package]\nname = \"app\"\nversion = \"0.1.0\"\n[dependencies]\ndemo = {{ version = \"1.0.0\", requirement = \"^1.0\", registry = {} }}\n",
                toml_edit::Value::from(registry_url.as_str())
            ),
        )
        .unwrap();
        let (updated, changes) = update_dependencies(&load(&app).unwrap(), None).unwrap();
        assert_eq!(
            changes,
            vec![DependencyUpdate {
                name: "demo".to_string(),
                previous: "1.0.0".to_string(),
                current: "1.4.0".to_string(),
            }]
        );
        assert_eq!(updated.registry_dependencies["demo"].version, "1.4.0");
        assert_eq!(
            updated.registry_dependencies["demo"].requirement.as_deref(),
            Some("^1.0")
        );
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn installs_locks_and_updates_git_dependencies() {
        let base = std::env::temp_dir().join(format!(
            "ject-git-dependency-test-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let repository = base.join("repository");
        let app = base.join("app");
        let cache = base.join("home");
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&repository).unwrap();
        init(&repository, "demo", true, false).unwrap();
        let git = |arguments: &[&str]| {
            let status = Command::new("git")
                .arg("-C")
                .arg(&repository)
                .args(arguments)
                .status()
                .unwrap();
            assert!(status.success(), "git {arguments:?} failed");
        };
        git(&["init", "--quiet"]);
        git(&["config", "user.name", "Ject Tests"]);
        git(&["config", "user.email", "tests@ject.invalid"]);
        git(&["add", "."]);
        git(&["commit", "--quiet", "-m", "first"]);

        fs::create_dir_all(&app).unwrap();
        let project = init(&app, "app", false, false).unwrap();
        let previous_home = std::env::var_os("JECT_HOME");
        std::env::set_var("JECT_HOME", &cache);
        let result = (|| {
            let dependency =
                add_git_dependency(&project, "demo", repository.to_str().unwrap(), None)?;
            assert_eq!(
                dependency.git_dependencies["demo"].reference.as_deref(),
                Some("HEAD")
            );
            install(&dependency)?;
            let lock = fs::read_to_string(app.join(LOCK_FILE)).unwrap();
            let parsed: toml::Value = toml::from_str(&lock).unwrap();
            let packages = parsed["package"].as_array().unwrap();
            let git_source = packages
                .iter()
                .find(|package| package["name"].as_str() == Some("demo"))
                .and_then(|package| package["source"].as_str())
                .unwrap();
            assert!(git_source.starts_with("git+") && git_source.contains('#'));

            fs::write(repository.join("src/lib.ject"), "export value = 2\n").unwrap();
            git(&["add", "."]);
            git(&["commit", "--quiet", "-m", "second"]);
            let (updated, changes) = update_dependencies(&dependency, Some("demo"))?;
            assert_eq!(changes.len(), 1);
            assert_ne!(changes[0].previous, changes[0].current);
            install(&updated)?;
            let installed = load(&updated.dependencies["demo"])?;
            let source = installed.git_source.as_ref().unwrap();
            fs::write(
                installed.root.join(".ject-git-source"),
                format!(
                    "different-url\n{}\n{}\n",
                    source.revision, source.content_checksum
                ),
            )
            .unwrap();
            let error = install(&updated).unwrap_err();
            assert!(error.contains("has source") && error.contains("expected"));
            fs::write(
                installed.root.join(".ject-git-source"),
                format!(
                    "{}\n{}\n{}\n",
                    source.url, source.revision, source.content_checksum
                ),
            )
            .unwrap();
            fs::write(installed.root.join("src/lib.ject"), "tampered\n").unwrap();
            let error = load(&installed.root).unwrap_err();
            assert!(error.contains("cached git package") && error.contains("was modified"));
            Ok::<(), String>(())
        })();
        if let Some(home) = previous_home {
            std::env::set_var("JECT_HOME", home);
        } else {
            std::env::remove_var("JECT_HOME");
        }
        result.unwrap();
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn rejects_dependency_alias_that_hides_package_name() {
        let base = std::env::temp_dir().join(format!("ject-alias-test-{}", std::process::id()));
        let app = base.join("app");
        let library = base.join("helper");
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&app).unwrap();
        fs::create_dir_all(&library).unwrap();
        init(&app, "app", false, false).unwrap();
        init(&library, "helper", true, false).unwrap();
        let error =
            add_path_dependency(&load(&app).unwrap(), "wrong", Path::new("../helper")).unwrap_err();
        assert!(error.contains("named 'helper'"));
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn rejects_self_dependency_even_through_parent_path() {
        let base =
            std::env::temp_dir().join(format!("ject-self-dependency-test-{}", std::process::id()));
        let app = base.join("hi");
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&app).unwrap();
        let project = init(&app, "hi", false, false).unwrap();
        let error = add_path_dependency(&project, "hi", Path::new("../hi")).unwrap_err();
        assert!(error.contains("cannot depend on itself"));
        assert!(!load(&app).unwrap().dependencies.contains_key("hi"));
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn rejects_dependency_cycles_from_manually_edited_manifests() {
        let base = std::env::temp_dir().join(format!(
            "ject-cycle-test-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let app = base.join("app");
        let helper = base.join("helper");
        fs::create_dir_all(&app).unwrap();
        fs::create_dir_all(&helper).unwrap();
        init(&app, "app", true, false).unwrap();
        init(&helper, "helper", true, false).unwrap();
        fs::write(
            app.join(MANIFEST_FILE),
            "[package]\nname = \"app\"\n[dependencies]\nhelper = { path = \"../helper\" }\n",
        )
        .unwrap();
        fs::write(
            helper.join(MANIFEST_FILE),
            "[package]\nname = \"helper\"\n[dependencies]\napp = { path = \"../app\" }\n",
        )
        .unwrap();

        let error = dependency_projects(&load(&app).unwrap()).unwrap_err();
        assert!(error.contains("dependency cycle detected: app -> helper -> app"));
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn rejects_dependency_aliases_in_manually_edited_manifests() {
        let base = std::env::temp_dir().join(format!(
            "ject-manifest-alias-test-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let app = base.join("app");
        let helper = base.join("helper");
        fs::create_dir_all(&app).unwrap();
        fs::create_dir_all(&helper).unwrap();
        init(&app, "app", true, false).unwrap();
        init(&helper, "helper", true, false).unwrap();
        fs::write(
            app.join(MANIFEST_FILE),
            "[package]\nname = \"app\"\n[dependencies]\nwrong = { path = \"../helper\" }\n",
        )
        .unwrap();

        let error = dependency_projects(&load(&app).unwrap()).unwrap_err();
        assert!(error.contains("named 'helper' but is declared as 'wrong'"));
        fs::remove_dir_all(base).unwrap();
    }
}
