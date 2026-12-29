//! Prowlarr's Cardigann indexer definitions: the YAML files of
//! github.com/Prowlarr/Indexers, read as `IndexerDefinitionUpdateService`
//! reads them, down to what the read endpoints show of an indexer.
//!
//! The original deserializes with YamlDotNet (`IgnoreUnmatchedProperties`,
//! camelCase property names). Two of its habits matter here and are kept:
//! a scalar given to a text property is read as the text written in the
//! file (`default: true` is `"true"`, an option key `01` stays `01`), and
//! a mapping read into a dictionary keeps the order of the file.
//!
//! Nothing keeps all the definitions in memory: a definition is parsed
//! when asked for, and [`Definitions::get`] shares one parsed copy only as
//! long as a caller holds it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use yaml_rust2::parser::{Event, MarkedEventReceiver, Parser};
use yaml_rust2::scanner::{Marker, TScalarStyle};

/// Why a definition could not be read.
#[derive(Debug, thiserror::Error)]
pub enum DefinitionError {
    #[error("indexer definition '{0}' does not exist")]
    NotFound(String),
    #[error("indexer definition '{file}': {message}")]
    Invalid { file: String, message: String },
}

/// A dictionary of the file, in its order: key and value (`null` as `None`).
pub type Pairs = Vec<(String, Option<String>)>;

/// Search modes and their parameters, in the file's order.
pub type Modes = Vec<(String, Option<Vec<Option<String>>>)>;

/// A setting of a definition (`SettingsField`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SettingsField {
    pub name: Option<String>,
    pub kind: Option<String>,
    pub label: Option<String>,
    pub default: Option<String>,
    /// `options`, in the file's order; a value may be empty (`null`).
    pub options: Option<Pairs>,
}

/// A line of `caps.categorymappings` (`CategorymappingBlock`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CategoryMapping {
    pub id: Option<String>,
    pub cat: Option<String>,
    pub desc: Option<String>,
    pub default: bool,
}

/// `caps` (`CapabilitiesBlock`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Caps {
    pub categories: Option<Pairs>,
    pub categorymappings: Option<Vec<CategoryMapping>>,
    /// Search modes and their parameters, in the file's order.
    pub modes: Option<Modes>,
    pub allowrawsearch: bool,
}

/// `login` (`LoginBlock`), as much of it as the read endpoints need.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Login {
    pub method: Option<String>,
    /// Whether the definition declares a `captcha` block.
    pub captcha: bool,
}

/// A definition, as far as the read endpoints go.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CardigannDefinition {
    /// The file's name without `.yml`: the key stored indexers refer to.
    pub file: String,
    pub id: Option<String>,
    pub name: Option<String>,
    pub description: Option<String>,
    pub kind: Option<String>,
    pub language: Option<String>,
    pub encoding: Option<String>,
    pub links: Option<Vec<Option<String>>>,
    pub legacylinks: Option<Vec<Option<String>>>,
    pub settings: Option<Vec<SettingsField>>,
    pub login: Option<Login>,
    pub caps: Option<Caps>,
    /// Whether the definition has a `search` block (the original's
    /// clean-up step fails without one).
    pub has_search: bool,
}

impl CardigannDefinition {
    /// Parse a definition file's text.
    pub fn parse(file: &str, text: &str) -> Result<CardigannDefinition, DefinitionError> {
        let invalid = |message: String| DefinitionError::Invalid {
            file: file.to_string(),
            message,
        };
        // File.ReadAllText drops a byte order mark.
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let root = load_yaml(text).map_err(invalid)?;
        let mut def = from_node(&root).map_err(invalid)?;
        def.file = file.to_string();
        Ok(def)
    }

    /// The settings a definition without any is given: a username and a
    /// password.
    pub fn default_settings() -> Vec<SettingsField> {
        vec![
            SettingsField {
                name: Some("username".into()),
                kind: Some("text".into()),
                label: Some("Username".into()),
                ..Default::default()
            },
            SettingsField {
                name: Some("password".into()),
                kind: Some("password".into()),
                label: Some("Password".into()),
                ..Default::default()
            },
        ]
    }

    /// `CleanIndexerDefinition`: the defaults the original fills in when it
    /// loads a definition for a stored indexer.
    fn clean(mut self) -> Result<CardigannDefinition, DefinitionError> {
        if self.settings.is_none() {
            self.settings = Some(Self::default_settings());
        }
        if self.encoding.is_none() {
            self.encoding = Some("UTF-8".into());
        }
        if let Some(login) = self.login.as_mut() {
            login.method.get_or_insert_with(|| "form".into());
        }
        if !self.has_search {
            return Err(DefinitionError::Invalid {
                file: self.file.clone(),
                message: "no search block".into(),
            });
        }
        Ok(self)
    }
}

/// The definitions embedded in the binary at build time
/// (`crates/unarr-core/definitions/prowlarr`, filled by
/// `scripts/prowlarr-fixture.sh definitions`).
#[derive(rust_embed::RustEmbed)]
#[folder = "definitions/prowlarr/"]
#[include = "*.yml"]
#[allow_missing = true]
struct Embedded;

#[derive(Debug, Clone)]
enum Source {
    Dir(PathBuf),
    Embedded,
}

/// Where the definitions come from.
#[derive(Debug)]
pub struct Definitions {
    source: Source,
}

impl Definitions {
    /// The definitions in a folder, as the original reads its
    /// `Definitions` folder: the `.yml` files at its top level, then those
    /// of its `Custom` folder; a definition the folder lacks is the built-in
    /// copy's, as the original fetches from its server a definition its
    /// folder lacks. A folder an import left half-copied, or one the
    /// original never filled, does not lose an indexer.
    pub fn from_dir(dir: impl Into<PathBuf>) -> Definitions {
        Definitions {
            source: Source::Dir(dir.into()),
        }
    }

    /// The definitions compiled into the binary.
    pub fn embedded() -> Definitions {
        Definitions {
            source: Source::Embedded,
        }
    }

    /// The definition files, by key (file name without `.yml`), each
    /// once: those the server listed at the last update or, before any, the
    /// main folder's with the built-in ones it lacks, sorted by name, then
    /// `Custom`'s. The
    /// original lists them in the order the file system gives; a file
    /// whose key is already listed is left out, as the original leaves out
    /// a duplicate (a duplicate indexer name is left out by
    /// [`Definitions::all`], which reads the files).
    pub fn files(&self) -> Vec<String> {
        match &self.source {
            Source::Dir(dir) => {
                let mut keys = match std::fs::read_to_string(dir.join(super::source::LISTED)) {
                    Ok(listed) => listed.lines().map(str::to_string).collect(),
                    Err(_) => {
                        let mut keys = yml_keys(dir);
                        keys.extend(embedded_keys());
                        keys
                    }
                };
                keys.sort();
                keys.dedup();
                for key in yml_keys(&dir.join("Custom")) {
                    if !keys.contains(&key) {
                        keys.push(key);
                    }
                }
                keys
            }
            Source::Embedded => embedded_keys(),
        }
    }

    /// Every definition, parsed one at a time (`IndexerDefinitionUpdateService.All`
    /// reading from disk): `f` sees each in the order of [`Definitions::files`];
    /// a file that does not parse, or whose indexer name an earlier file
    /// already has, is skipped.
    pub fn all(&self, mut f: impl FnMut(CardigannDefinition)) {
        let mut names: Vec<Option<String>> = Vec::new();
        for key in self.files() {
            let def = match self.read(&key) {
                Ok(def) => def,
                Err(err) => {
                    tracing::warn!("skipping Prowlarr definition {key}: {err}");
                    continue;
                }
            };
            if names.contains(&def.name) {
                tracing::warn!("definition {key} does not have a unique indexer name");
                continue;
            }
            names.push(def.name.clone());
            f(def);
        }
    }

    /// `GetCachedDefinition`: the definition a stored indexer names,
    /// cleaned as the original cleans it. Parsed on each call: the
    /// original's cache is what Unarr's memory target forbids, and a
    /// definition parses in well under a millisecond.
    pub fn load(&self, file: &str) -> Result<CardigannDefinition, DefinitionError> {
        if file.trim().is_empty() {
            return Err(DefinitionError::NotFound(file.to_string()));
        }
        self.read(file)?.clean()
    }

    /// Read and parse one definition, not cleaned.
    pub fn read(&self, file: &str) -> Result<CardigannDefinition, DefinitionError> {
        let text = self.text(file)?;
        CardigannDefinition::parse(file, &text)
    }

    /// A definition file's text.
    pub fn text(&self, file: &str) -> Result<String, DefinitionError> {
        let name = format!("{file}.yml");
        let not_found = || DefinitionError::NotFound(file.to_string());
        if file.contains('/') || file.contains('\\') || file.contains("..") {
            return Err(not_found());
        }
        match &self.source {
            Source::Dir(dir) => match find_file(dir, &name) {
                Some(path) => std::fs::read_to_string(&path).map_err(|err| DefinitionError::Invalid {
                    file: file.to_string(),
                    message: err.to_string(),
                }),
                None => embedded_text(file, &name)?.ok_or_else(not_found),
            },
            Source::Embedded => embedded_text(file, &name)?.ok_or_else(not_found),
        }
    }
}

/// The keys of the built-in definitions, sorted.
fn embedded_keys() -> Vec<String> {
    let mut keys: Vec<String> = Embedded::iter()
        .filter_map(|p| {
            p.strip_suffix(".yml")
                .filter(|k| !k.contains('/'))
                .map(str::to_string)
        })
        .collect();
    keys.sort();
    keys
}

/// A built-in definition's text, `None` when there is none of that name.
fn embedded_text(file: &str, name: &str) -> Result<Option<String>, DefinitionError> {
    match Embedded::get(name) {
        None => Ok(None),
        Some(data) => String::from_utf8(data.data.into_owned())
            .map(Some)
            .map_err(|err| DefinitionError::Invalid {
                file: file.to_string(),
                message: err.to_string(),
            }),
    }
}

/// The keys of the `.yml` files directly in a folder, sorted.
fn yml_keys(folder: &Path) -> Vec<String> {
    let mut keys: Vec<String> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| {
            e.file_name()
                .to_str()
                .and_then(|n| n.strip_suffix(".yml"))
                .map(str::to_string)
        })
        .collect();
    keys.sort();
    keys
}

/// A file by name in a folder or any folder below it, the top level first
/// (`GetFiles(name, AllDirectories).First()`).
fn find_file(dir: &Path, name: &str) -> Option<PathBuf> {
    let path = dir.join(name);
    if path.is_file() {
        return Some(path);
    }
    let mut subdirs: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path())
        .collect();
    subdirs.sort();
    subdirs.iter().find_map(|d| find_file(d, name))
}

// ---------------------------------------------------------------------------
// YAML, as a tree of scalars kept as written.

#[derive(Debug, Clone)]
pub(crate) enum Node {
    /// A scalar's text, and whether it reads as null (`~`, `null`, empty).
    Scalar(String, bool),
    Seq(Vec<Node>),
    Map(Vec<(String, Node)>),
}

impl Node {
    pub(crate) fn is_null(&self) -> bool {
        matches!(self, Node::Scalar(_, true))
    }
}

#[derive(Default)]
struct Builder {
    stack: Vec<(Node, Option<String>, usize)>,
    anchors: HashMap<usize, Node>,
    root: Option<Node>,
    error: Option<String>,
}

impl Builder {
    fn push_value(&mut self, node: Node, anchor: usize) {
        if anchor > 0 {
            self.anchors.insert(anchor, node.clone());
        }
        match self.stack.last_mut() {
            None => {
                if self.root.is_none() {
                    self.root = Some(node);
                }
            }
            Some((Node::Seq(items), _, _)) => items.push(node),
            Some((Node::Map(entries), pending, _)) => match pending.take() {
                None => match node {
                    Node::Scalar(text, _) => *pending = Some(text),
                    _ => {
                        // A complex key: YamlDotNet would fail on it for
                        // the properties read here.
                        self.error.get_or_insert_with(|| "unsupported mapping key".into());
                        *pending = Some(String::new());
                    }
                },
                // Every entry is kept, a repeated key included: `fields`
                // keeps them all (`KeyValuePairList`), the other mappings
                // read them through `mapping`.
                Some(key) => entries.push((key, node)),
            },
            Some((Node::Scalar(..), _, _)) => {}
        }
    }
}

impl MarkedEventReceiver for Builder {
    fn on_event(&mut self, ev: Event, _mark: Marker) {
        match ev {
            Event::Scalar(text, style, anchor, tag) => {
                let null_tag = tag
                    .as_ref()
                    .is_some_and(|t| t.handle == "tag:yaml.org,2002:" && t.suffix == "null");
                let null = null_tag
                    || (style == TScalarStyle::Plain
                        && matches!(text.as_str(), "" | "~" | "null" | "Null" | "NULL"));
                self.push_value(Node::Scalar(text, null), anchor);
            }
            Event::SequenceStart(anchor, _) => self.stack.push((Node::Seq(Vec::new()), None, anchor)),
            Event::MappingStart(anchor, _) => self.stack.push((Node::Map(Vec::new()), None, anchor)),
            Event::SequenceEnd | Event::MappingEnd => {
                if let Some((node, _, anchor)) = self.stack.pop() {
                    self.push_value(node, anchor);
                }
            }
            Event::Alias(id) => {
                let node = self
                    .anchors
                    .get(&id)
                    .cloned()
                    .unwrap_or(Node::Scalar(String::new(), true));
                self.push_value(node, 0);
            }
            _ => {}
        }
    }
}

pub(crate) fn load_yaml(text: &str) -> Result<Node, String> {
    let mut builder = Builder::default();
    let mut parser = Parser::new_from_str(text);
    parser.load(&mut builder, false).map_err(|e| e.to_string())?;
    if let Some(err) = builder.error {
        return Err(err);
    }
    Ok(builder.root.unwrap_or(Node::Scalar(String::new(), true)))
}

// ---------------------------------------------------------------------------
// From the tree to the model, as YamlDotNet would fill the C# classes.

pub(crate) type R<T> = Result<T, String>;

/// A mapping as a dictionary or a class reads it: a repeated key keeps
/// its first place and takes the last value (the dictionary's indexer, or
/// a property set twice).
pub(crate) fn mapping<'a>(node: &'a Node, what: &str) -> R<Option<Vec<(&'a String, &'a Node)>>> {
    match node {
        Node::Map(entries) => {
            let mut out: Vec<(&String, &Node)> = Vec::with_capacity(entries.len());
            for (k, v) in entries {
                match out.iter_mut().find(|(key, _)| *key == k) {
                    Some(slot) => slot.1 = v,
                    None => out.push((k, v)),
                }
            }
            Ok(Some(out))
        }
        n if n.is_null() => Ok(None),
        _ => Err(format!("{what}: expected a mapping")),
    }
}

pub(crate) fn string(node: &Node, what: &str) -> R<Option<String>> {
    match node {
        Node::Scalar(_, true) => Ok(None),
        Node::Scalar(text, false) => Ok(Some(text.clone())),
        _ => Err(format!("{what}: expected a scalar")),
    }
}

pub(crate) fn boolean(node: &Node, what: &str) -> R<bool> {
    match node {
        Node::Scalar(_, true) => Ok(false),
        Node::Scalar(text, false) => match text.trim().to_ascii_lowercase().as_str() {
            "true" | "y" | "yes" | "on" => Ok(true),
            "false" | "n" | "no" | "off" => Ok(false),
            _ => Err(format!("{what}: '{text}' is not a boolean")),
        },
        _ => Err(format!("{what}: expected a scalar")),
    }
}

pub(crate) fn strings(node: &Node, what: &str) -> R<Option<Vec<Option<String>>>> {
    match node {
        Node::Seq(items) => items
            .iter()
            .map(|n| string(n, what))
            .collect::<R<Vec<_>>>()
            .map(Some),
        n if n.is_null() => Ok(None),
        _ => Err(format!("{what}: expected a sequence")),
    }
}

pub(crate) fn string_map(node: &Node, what: &str) -> R<Option<Pairs>> {
    let Some(entries) = mapping(node, what)? else {
        return Ok(None);
    };
    entries
        .iter()
        .map(|(k, v)| Ok(((*k).clone(), string(v, what)?)))
        .collect::<R<Vec<_>>>()
        .map(Some)
}

fn from_node(root: &Node) -> R<CardigannDefinition> {
    let mut def = CardigannDefinition::default();
    let Some(entries) = mapping(root, "definition")? else {
        return Err("empty definition".into());
    };
    for (key, value) in &entries {
        match key.as_str() {
            "id" => def.id = string(value, key)?,
            "name" => def.name = string(value, key)?,
            "description" => def.description = string(value, key)?,
            "type" => def.kind = string(value, key)?,
            "language" => def.language = string(value, key)?,
            "encoding" => def.encoding = string(value, key)?,
            "links" => def.links = strings(value, key)?,
            // The original starts with an empty list and keeps the file's
            // when there is one.
            "legacylinks" => def.legacylinks = strings(value, key)?,
            "settings" => def.settings = settings(value)?,
            "login" => def.login = login(value)?,
            "caps" => def.caps = caps(value)?,
            "search" => def.has_search = !value.is_null(),
            _ => {}
        }
    }
    if def.legacylinks.is_none() && !entries.iter().any(|(k, _)| *k == "legacylinks") {
        def.legacylinks = Some(Vec::new());
    }
    Ok(def)
}

fn settings(node: &Node) -> R<Option<Vec<SettingsField>>> {
    let items = match node {
        Node::Seq(items) => items,
        n if n.is_null() => return Ok(None),
        _ => return Err("settings: expected a sequence".into()),
    };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let Some(entries) = mapping(item, "settings")? else {
            // A null element of a list of objects stays null in C#, and
            // mapping it would fail; there is none in practice.
            return Err("settings: empty element".into());
        };
        let mut field = SettingsField::default();
        for (key, value) in entries {
            match key.as_str() {
                "name" => field.name = string(value, key)?,
                "type" => field.kind = string(value, key)?,
                "label" => field.label = string(value, key)?,
                "default" => field.default = string(value, key)?,
                "options" => field.options = string_map(value, key)?,
                _ => {}
            }
        }
        out.push(field);
    }
    Ok(Some(out))
}

fn login(node: &Node) -> R<Option<Login>> {
    let Some(entries) = mapping(node, "login")? else {
        return Ok(None);
    };
    let mut login = Login::default();
    for (key, value) in entries {
        match key.as_str() {
            "method" => login.method = string(value, key)?,
            "captcha" => {
                if let Some(captcha) = mapping(value, key)? {
                    // CaptchaBlock.Image throws when YamlDotNet sets it.
                    if captcha.iter().any(|(k, _)| *k == "image") {
                        return Err("login/captcha/image is deprecated".into());
                    }
                    login.captcha = true;
                }
            }
            _ => {}
        }
    }
    Ok(Some(login))
}

fn caps(node: &Node) -> R<Option<Caps>> {
    let Some(entries) = mapping(node, "caps")? else {
        return Ok(None);
    };
    let mut caps = Caps::default();
    for (key, value) in entries {
        match key.as_str() {
            "categories" => caps.categories = string_map(value, key)?,
            "categorymappings" => {
                caps.categorymappings = match value {
                    Node::Seq(items) => {
                        let mut out = Vec::with_capacity(items.len());
                        for item in items {
                            let Some(fields) = mapping(item, key)? else {
                                return Err("categorymappings: empty element".into());
                            };
                            let mut mapping = CategoryMapping::default();
                            for (k, v) in fields {
                                match k.as_str() {
                                    "id" => mapping.id = string(v, k)?,
                                    "cat" => mapping.cat = string(v, k)?,
                                    "desc" => mapping.desc = string(v, k)?,
                                    "default" => mapping.default = boolean(v, k)?,
                                    _ => {}
                                }
                            }
                            out.push(mapping);
                        }
                        Some(out)
                    }
                    n if n.is_null() => None,
                    _ => return Err("categorymappings: expected a sequence".into()),
                }
            }
            "modes" => {
                caps.modes = match mapping(value, key)? {
                    None => None,
                    Some(modes) => Some(
                        modes
                            .iter()
                            .map(|(k, v)| Ok(((*k).clone(), strings(v, k)?)))
                            .collect::<R<Vec<_>>>()?,
                    ),
                }
            }
            "allowrawsearch" => caps.allowrawsearch = boolean(value, key)?,
            _ => {}
        }
    }
    Ok(Some(caps))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scalars_keep_their_text_and_dictionaries_their_order() {
        let def = CardigannDefinition::parse(
            "x",
            "id: x\nname: X\nlinks: [a]\nsettings:\n  - name: s\n    type: select\n    default: 01\n    options:\n      10: ten\n      01: one\n      2:\n  - name: c\n    type: checkbox\n    default: true\ncaps:\n  modes:\n    search: [q]\n  allowrawsearch: yes\nsearch:\n  path: /\n",
        )
        .unwrap();
        let settings = def.settings.unwrap();
        assert_eq!(settings[0].default.as_deref(), Some("01"));
        assert_eq!(
            settings[0].options.as_ref().unwrap(),
            &vec![
                ("10".to_string(), Some("ten".to_string())),
                ("01".to_string(), Some("one".to_string())),
                ("2".to_string(), None)
            ]
        );
        assert_eq!(settings[1].default.as_deref(), Some("true"));
        assert!(def.caps.unwrap().allowrawsearch);
        assert_eq!(def.legacylinks, Some(vec![]));
        assert!(def.has_search);
    }

    #[test]
    fn clean_fills_the_originals_defaults() {
        let def = CardigannDefinition::parse("x", "name: X\nlogin:\n  path: /\nsearch:\n  path: /\n")
            .unwrap()
            .clean()
            .unwrap();
        assert_eq!(def.encoding.as_deref(), Some("UTF-8"));
        assert_eq!(def.login.unwrap().method.as_deref(), Some("form"));
        assert_eq!(def.settings.unwrap().len(), 2);
    }
}
