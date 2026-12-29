//! An arena DOM for the Cardigann engine.
//!
//! Prowlarr parses search pages with AngleSharp's `HtmlParser` (or `XmlParser`
//! for XML responses) and then queries and edits the tree. This module keeps
//! the parts of that DOM the engine relies on: element names, attributes in
//! source order, text and comment nodes, sibling navigation, `TextContent`,
//! HTML serialization and the two mutations the engine performs (removing
//! nodes and moving child nodes into another row).
//!
//! HTML goes through html5ever, which implements the same WHATWG tree
//! construction as AngleSharp (implied `tbody`, `html`/`head`/`body`, misnested
//! tags). XML goes through roxmltree. Like AngleSharp.Xml, an element written
//! `prefix:local` gets `local` as its local name; the qualified name is kept
//! for serialization and for the `*-of-type` pseudo-classes, which compare
//! qualified names. Attributes keep the name as written (`prefix:local`).

use std::borrow::Cow;
use std::cell::Cell;
use std::fmt::Write as _;
use std::rc::Rc;

use html5ever::interface::{ElementFlags, NodeOrText, QuirksMode, TreeSink};
use html5ever::tendril::{StrTendril, TendrilSink};
use html5ever::{Attribute, ExpandedName, QualName};
use markup5ever_rcdom::{Handle, NodeData, RcDom};

/// Index of a node in a [`Document`]. Ids stay valid for the life of the
/// document, also for nodes that have been detached.
pub type NodeId = usize;

/// An attribute, with its name and value as the parser produced them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attr {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone)]
struct ElementData {
    /// Local name: lowercased by the parser for HTML, as written for XML.
    local: String,
    /// Qualified name (`prefix:local` when a prefix was written).
    qname: String,
    attrs: Vec<Attr>,
}

#[derive(Debug, Clone)]
enum NodeKind {
    Document,
    Element(ElementData),
    Text(String),
    Comment(String),
}

#[derive(Debug, Clone)]
struct Node {
    parent: Option<NodeId>,
    /// Position in the parent's child list, kept up to date on mutation.
    index: usize,
    children: Vec<NodeId>,
    kind: NodeKind,
}

/// A parsed HTML or XML document.
#[derive(Debug, Clone)]
pub struct Document {
    nodes: Vec<Node>,
    is_html: bool,
}

const ROOT: NodeId = 0;

/// `RcDom` without its `selectedcontent` support, the tree the parser
/// builds the document in.
///
/// On each `</option>`, html5ever asks the sink to "maybe clone an option
/// into selectedcontent" (customizable `<select>`, 2025), and RcDom walks
/// the whole of the option's `<select>` looking for one: on a page whose
/// select holds thousands of options, or the rest of the page, that is a
/// walk per option and parsing takes minutes to hours (issue #12: Il
/// Corsaro Blu's pages kept a core busy for good). AngleSharp, which the
/// original parses with, has no `selectedcontent`, and no definition reads
/// one: the clone is left out, and the walk with it.
///
/// It also counts what it makes ([`MAX_NODES`]), and leaves out the parse
/// errors, which nothing reads.
struct Sink(RcDom, Rc<Cell<usize>>);

impl Sink {
    fn count(&self, made: usize) {
        self.1.set(self.1.get() + made);
    }
}

impl TreeSink for Sink {
    type Handle = Handle;
    type Output = Self;
    type ElemName<'a>
        = ExpandedName<'a>
    where
        Self: 'a;

    fn finish(self) -> Self {
        self
    }
    fn parse_error(&self, _msg: Cow<'static, str>) {}
    fn get_document(&self) -> Handle {
        self.0.get_document()
    }
    fn elem_name<'a>(&'a self, target: &'a Handle) -> ExpandedName<'a> {
        self.0.elem_name(target)
    }
    fn create_element(&self, name: QualName, attrs: Vec<Attribute>, flags: ElementFlags) -> Handle {
        self.count(1 + attrs.len());
        self.0.create_element(name, attrs, flags)
    }
    fn create_comment(&self, text: StrTendril) -> Handle {
        self.count(1);
        self.0.create_comment(text)
    }
    fn create_pi(&self, target: StrTendril, data: StrTendril) -> Handle {
        self.0.create_pi(target, data)
    }
    fn append(&self, parent: &Handle, child: NodeOrText<Handle>) {
        self.0.append(parent, child)
    }
    fn append_based_on_parent_node(
        &self,
        element: &Handle,
        prev_element: &Handle,
        child: NodeOrText<Handle>,
    ) {
        self.0.append_based_on_parent_node(element, prev_element, child)
    }
    fn append_doctype_to_document(&self, name: StrTendril, public_id: StrTendril, system_id: StrTendril) {
        self.0.append_doctype_to_document(name, public_id, system_id)
    }
    fn mark_script_already_started(&self, node: &Handle) {
        self.0.mark_script_already_started(node)
    }
    fn pop(&self, node: &Handle) {
        self.0.pop(node)
    }
    fn get_template_contents(&self, target: &Handle) -> Handle {
        self.0.get_template_contents(target)
    }
    fn same_node(&self, x: &Handle, y: &Handle) -> bool {
        self.0.same_node(x, y)
    }
    fn set_quirks_mode(&self, mode: QuirksMode) {
        self.0.set_quirks_mode(mode)
    }
    fn append_before_sibling(&self, sibling: &Handle, new_node: NodeOrText<Handle>) {
        self.0.append_before_sibling(sibling, new_node)
    }
    fn add_attrs_if_missing(&self, target: &Handle, attrs: Vec<Attribute>) {
        self.count(attrs.len());
        self.0.add_attrs_if_missing(target, attrs)
    }
    fn associate_with_form(&self, target: &Handle, form: &Handle, nodes: (&Handle, Option<&Handle>)) {
        self.0.associate_with_form(target, form, nodes)
    }
    fn remove_from_parent(&self, target: &Handle) {
        self.0.remove_from_parent(target)
    }
    fn reparent_children(&self, node: &Handle, new_parent: &Handle) {
        self.0.reparent_children(node, new_parent)
    }
    fn is_mathml_annotation_xml_integration_point(&self, handle: &Handle) -> bool {
        self.0.is_mathml_annotation_xml_integration_point(handle)
    }
    fn set_current_line(&self, line_number: u64) {
        self.0.set_current_line(line_number)
    }
    fn allow_declarative_shadow_roots(&self, intended_parent: &Handle) -> bool {
        self.0.allow_declarative_shadow_roots(intended_parent)
    }
    fn attach_declarative_shadow(&self, location: &Handle, template: &Handle, attrs: &[Attribute]) -> bool {
        self.0.attach_declarative_shadow(location, template, attrs)
    }
    fn maybe_clone_an_option_into_selectedcontent(&self, _option: &Handle) {}
}

/// The largest page read. A tracker's listing has some hundreds of KiB;
/// the largest known, all of a tracker's torrents, 7.3 MB (issue #12).
const MAX_PAGE_BYTES: usize = 16 * 1024 * 1024;

/// The most elements, comments and attributes a page may have. A listing
/// of a hundred releases has some thousands, the page of issue #12 about
/// 200,000.
const MAX_NODES: usize = 400_000;

/// The most namespace declarations an XML page may have: each is kept
/// again for the elements under it.
const MAX_NAMESPACES: usize = 2_000;

/// The most bytes of a page the parser is given at a time, between two
/// looks at the limits.
const PARSE_CHUNK: usize = 4 * 1024;

/// Elements whose text children are serialized without escaping.
const RAW_TEXT: &[&str] = &[
    "style",
    "script",
    "xmp",
    "iframe",
    "noembed",
    "noframes",
    "plaintext",
];

/// Elements serialized without an end tag.
const VOID: &[&str] = &[
    "area", "base", "basefont", "bgsound", "br", "col", "embed", "frame", "hr", "img", "input", "keygen",
    "link", "meta", "param", "source", "track", "wbr",
];

impl Document {
    fn empty(is_html: bool) -> Self {
        Document {
            nodes: vec![Node {
                parent: None,
                index: 0,
                children: Vec::new(),
                kind: NodeKind::Document,
            }],
            is_html,
        }
    }

    fn push(&mut self, parent: NodeId, kind: NodeKind) -> NodeId {
        let id = self.nodes.len();
        let index = self.nodes[parent].children.len();
        self.nodes.push(Node {
            parent: Some(parent),
            index,
            children: Vec::new(),
            kind,
        });
        self.nodes[parent].children.push(id);
        id
    }

    /// Parses an HTML document the way a browser (and AngleSharp) does.
    /// Scripting is off, as in AngleSharp's default `HtmlParser`, so the
    /// content of `<noscript>` is parsed as markup.
    ///
    /// A page past [`MAX_PAGE_BYTES`] or [`MAX_NODES`] ends the step it is
    /// read in ([`super::budget::refuse`]).
    pub fn parse_html(html: &str) -> Document {
        let opts = html5ever::ParseOpts {
            tree_builder: html5ever::tree_builder::TreeBuilderOpts {
                scripting_enabled: false,
                ..Default::default()
            },
            ..Default::default()
        };
        if html.len() > MAX_PAGE_BYTES {
            super::budget::refuse();
            return Document::empty(true);
        }
        // Fed a tag at a time, the step's deadline and the page's nodes
        // checked between them (one tag can make many nodes: the open
        // formatting elements again): a page the tree builder is slow on
        // stops being parsed when its request has timed out (see
        // `budget`), what is left unread.
        let nodes = Rc::new(Cell::new(0));
        let mut parser = html5ever::parse_document(Sink(RcDom::default(), nodes.clone()), opts);
        let mut rest = html;
        while !rest.is_empty() {
            if super::budget::passed() {
                break;
            }
            let most = rest.len().min(PARSE_CHUNK);
            let mut end = rest.as_bytes()[..most]
                .iter()
                .position(|b| *b == b'>')
                .map_or(most, |i| i + 1);
            while !rest.is_char_boundary(end) {
                end += 1;
            }
            parser.process(StrTendril::from_slice(&rest[..end]));
            rest = &rest[end..];
            if nodes.get() > MAX_NODES {
                super::budget::refuse();
                return Document::empty(true);
            }
        }
        let dom = parser.finish().0;
        let mut doc = Document::empty(true);
        // Each parsed node is freed once copied: the two trees are never
        // whole in memory together.
        let children = |h: &Handle| std::mem::take(&mut *h.children.borrow_mut()).into_iter().rev();
        let mut stack: Vec<(Handle, NodeId)> = children(&dom.document).map(|h| (h, ROOT)).collect();
        while let Some((handle, parent)) = stack.pop() {
            if super::budget::expired() {
                break;
            }
            let kind = match &handle.data {
                NodeData::Element { name, attrs, .. } => {
                    let local = name.local.to_string();
                    let qname = match &name.prefix {
                        Some(p) => format!("{}:{}", p, local),
                        None => local.clone(),
                    };
                    let attrs = attrs
                        .borrow()
                        .iter()
                        .map(|a| Attr {
                            name: match &a.name.prefix {
                                Some(p) => format!("{}:{}", p, a.name.local),
                                None => a.name.local.to_string(),
                            },
                            value: a.value.to_string(),
                        })
                        .collect();
                    NodeKind::Element(ElementData { local, qname, attrs })
                }
                NodeData::Text { contents } => NodeKind::Text(contents.borrow().to_string()),
                NodeData::Comment { contents } => NodeKind::Comment(contents.to_string()),
                // Doctypes and processing instructions play no part in queries.
                _ => continue,
            };
            let id = doc.push(parent, kind);
            stack.extend(children(&handle).map(|child| (child, id)));
        }
        doc
    }

    /// Parses an XML document. Element and attribute names are case-sensitive
    /// here, as they are in AngleSharp.Xml, which also trims attribute values.
    /// Malformed XML is an error, as AngleSharp.Xml throws on it; so is one
    /// past the limits of a page or with entity declarations, which can make
    /// a text many times its size.
    pub fn parse_xml(xml: &str) -> Result<Document, String> {
        let opts = roxmltree::ParsingOptions {
            allow_dtd: true,
            nodes_limit: MAX_NODES as u32,
            ..Default::default()
        };
        let xml = xml.strip_prefix('\u{feff}').unwrap_or(xml);
        if xml.contains("<!ENTITY") {
            return Err("Entity declarations are not allowed.".into());
        }
        // The attributes are bounded by their `=`.
        if xml.len() > MAX_PAGE_BYTES
            || xml.bytes().filter(|b| *b == b'=').count() > MAX_NODES
            || xml.matches("xmlns").count() > MAX_NAMESPACES
        {
            return Err(super::budget::TOO_LARGE.into());
        }
        let tree = roxmltree::Document::parse_with_options(xml, opts).map_err(|e| match e {
            roxmltree::Error::NodesLimitReached => super::budget::TOO_LARGE.to_string(),
            e => e.to_string(),
        })?;
        let mut doc = Document::empty(false);
        let mut stack: Vec<(roxmltree::Node, NodeId)> =
            tree.root().children().rev().map(|n| (n, ROOT)).collect();
        while let Some((node, parent)) = stack.pop() {
            if super::budget::expired() {
                return Err(super::budget::EXPIRED.into());
            }
            let kind = if node.is_element() {
                let tag = node.tag_name();
                let local = tag.name().to_string();
                let qname = match tag.namespace().and_then(|ns| node.lookup_prefix(ns)) {
                    Some(p) if !p.is_empty() => format!("{}:{}", p, local),
                    _ => local.clone(),
                };
                let mut attrs: Vec<Attr> = node
                    .namespaces()
                    .filter(|ns| {
                        // Only the declarations written on this element.
                        node.parent_element().is_none_or(|p| {
                            p.namespaces()
                                .all(|pn| pn.name() != ns.name() || pn.uri() != ns.uri())
                        })
                    })
                    .map(|ns| Attr {
                        name: match ns.name() {
                            Some(p) => format!("xmlns:{}", p),
                            None => "xmlns".to_string(),
                        },
                        value: ns.uri().trim().to_string(),
                    })
                    .filter(|a| a.name != "xmlns:xml")
                    .collect();
                for a in node.attributes() {
                    let name = match a.namespace().and_then(|ns| node.lookup_prefix(ns)) {
                        Some(p) if !p.is_empty() => format!("{}:{}", p, a.name()),
                        _ => a.name().to_string(),
                    };
                    attrs.push(Attr {
                        name,
                        value: a.value().trim().to_string(),
                    });
                }
                NodeKind::Element(ElementData { local, qname, attrs })
            } else if node.is_text() {
                NodeKind::Text(node.text().unwrap_or_default().to_string())
            } else if node.is_comment() {
                NodeKind::Comment(node.text().unwrap_or_default().to_string())
            } else {
                continue;
            };
            let id = doc.push(parent, kind);
            for child in node.children().rev() {
                stack.push((child, id));
            }
        }
        Ok(doc)
    }

    /// True for a document parsed from HTML.
    pub fn is_html(&self) -> bool {
        self.is_html
    }

    /// The document node.
    pub fn root(&self) -> NodeId {
        ROOT
    }

    /// The first element child of the document node (AngleSharp
    /// `FirstElementChild` / `DocumentElement`).
    pub fn document_element(&self) -> Option<NodeId> {
        self.element_children(ROOT).next()
    }

    pub fn children(&self, id: NodeId) -> &[NodeId] {
        &self.nodes[id].children
    }

    pub fn parent(&self, id: NodeId) -> Option<NodeId> {
        self.nodes[id].parent
    }

    /// The parent when it is an element (the document element has none).
    pub fn parent_element(&self, id: NodeId) -> Option<NodeId> {
        self.nodes[id].parent.filter(|&p| self.is_element(p))
    }

    pub fn element_children(&self, id: NodeId) -> impl DoubleEndedIterator<Item = NodeId> + '_ {
        self.nodes[id]
            .children
            .iter()
            .copied()
            .filter(|&c| self.is_element(c))
    }

    pub fn previous_element_sibling(&self, id: NodeId) -> Option<NodeId> {
        let node = &self.nodes[id];
        let siblings = &self.nodes[node.parent?].children;
        siblings[..node.index]
            .iter()
            .rev()
            .copied()
            .find(|&s| self.is_element(s))
    }

    pub fn next_element_sibling(&self, id: NodeId) -> Option<NodeId> {
        let node = &self.nodes[id];
        let siblings = &self.nodes[node.parent?].children;
        siblings[node.index + 1..]
            .iter()
            .copied()
            .find(|&s| self.is_element(s))
    }

    pub fn is_element(&self, id: NodeId) -> bool {
        matches!(self.nodes[id].kind, NodeKind::Element(_))
    }

    pub fn is_text(&self, id: NodeId) -> bool {
        matches!(self.nodes[id].kind, NodeKind::Text(_))
    }

    pub fn is_comment(&self, id: NodeId) -> bool {
        matches!(self.nodes[id].kind, NodeKind::Comment(_))
    }

    fn element(&self, id: NodeId) -> Option<&ElementData> {
        match &self.nodes[id].kind {
            NodeKind::Element(e) => Some(e),
            _ => None,
        }
    }

    /// The local name of an element, `""` for other nodes.
    pub fn local_name(&self, id: NodeId) -> &str {
        self.element(id).map_or("", |e| &e.local)
    }

    /// The qualified name (`prefix:local`) of an element, `""` for other nodes.
    pub fn qualified_name(&self, id: NodeId) -> &str {
        self.element(id).map_or("", |e| &e.qname)
    }

    /// An attribute value. Names are case-insensitive in HTML documents, as
    /// AngleSharp lowercases the name for HTML elements; exact in XML.
    pub fn attr(&self, id: NodeId, name: &str) -> Option<&str> {
        let e = self.element(id)?;
        let found = if self.is_html {
            e.attrs.iter().find(|a| a.name.eq_ignore_ascii_case(name))
        } else {
            e.attrs.iter().find(|a| a.name == name)
        };
        found.map(|a| a.value.as_str())
    }

    pub fn has_attr(&self, id: NodeId, name: &str) -> bool {
        self.attr(id, name).is_some()
    }

    /// All attributes of an element, in source order.
    pub fn attributes(&self, id: NodeId) -> &[Attr] {
        self.element(id).map_or(&[], |e| &e.attrs)
    }

    /// Visits the text nodes under `id` in document order until `f` returns
    /// true; returns whether it did.
    pub(crate) fn any_text(&self, id: NodeId, mut f: impl FnMut(&str) -> bool) -> bool {
        let mut stack: Vec<NodeId> = self.nodes[id].children.iter().rev().copied().collect();
        while let Some(n) = stack.pop() {
            if super::budget::expired() {
                return false;
            }
            match &self.nodes[n].kind {
                NodeKind::Text(t) => {
                    if f(t) {
                        return true;
                    }
                }
                NodeKind::Element(_) => stack.extend(self.nodes[n].children.iter().rev()),
                _ => {}
            }
        }
        false
    }

    /// The DOM `TextContent`: all descendant text, comments excluded. For the
    /// document node, AngleSharp returns null; the engine then reads the
    /// document element, so that is what this returns.
    pub fn text_content(&self, id: NodeId) -> String {
        match &self.nodes[id].kind {
            NodeKind::Text(t) | NodeKind::Comment(t) => t.clone(),
            NodeKind::Document => self
                .document_element()
                .map(|e| self.text_content(e))
                .unwrap_or_default(),
            NodeKind::Element(_) => {
                let mut out = String::new();
                self.any_text(id, |t| {
                    out.push_str(t);
                    false
                });
                out
            }
        }
    }

    /// True when the element is `id` or one of its descendants.
    pub fn is_inclusive_ancestor(&self, ancestor: NodeId, mut id: NodeId) -> bool {
        loop {
            if id == ancestor {
                return true;
            }
            match self.nodes[id].parent {
                Some(p) => id = p,
                None => return false,
            }
        }
    }

    /// Detaches a node from its parent, as DOM `Remove()` does.
    pub fn remove(&mut self, id: NodeId) {
        let Some(parent) = self.nodes[id].parent.take() else {
            return;
        };
        let index = self.nodes[id].index;
        self.nodes[parent].children.remove(index);
        for i in index..self.nodes[parent].children.len() {
            let c = self.nodes[parent].children[i];
            self.nodes[c].index = i;
        }
    }

    /// Moves the nodes, in order, to the end of `target`'s children, as DOM
    /// `Append` does. A node that contains `target` cannot be moved into it
    /// (the DOM throws); such nodes are skipped.
    pub fn append_children(&mut self, target: NodeId, ids: &[NodeId]) {
        for &id in ids {
            if id == ROOT || self.is_inclusive_ancestor(id, target) {
                continue;
            }
            self.remove(id);
            let index = self.nodes[target].children.len();
            self.nodes[target].children.push(id);
            let node = &mut self.nodes[id];
            node.parent = Some(target);
            node.index = index;
        }
    }

    fn is_html_element(&self, id: NodeId, names: &[&str]) -> bool {
        self.is_html && names.contains(&self.local_name(id))
    }

    /// The `type` of an `<input>`, lowercased, `"text"` when missing.
    pub fn input_type(&self, id: NodeId) -> String {
        match self.attr(id, "type") {
            Some(t) if !t.is_empty() => t.to_ascii_lowercase(),
            _ => "text".to_string(),
        }
    }

    /// AngleSharp's `IsDisabled()`: form controls are disabled by their own
    /// `disabled` attribute or by a disabled ancestor `<fieldset>` (unless they
    /// sit in its first `<legend>`); options by their attribute; `optgroup`,
    /// `menuitem` and `fieldset` only by a non-empty `disabled` attribute.
    pub fn is_disabled(&self, id: NodeId) -> bool {
        if self.is_html_element(id, &["button", "input", "select", "textarea"]) {
            self.has_attr(id, "disabled") || self.is_fieldset_disabled(id)
        } else if self.is_html_element(id, &["option"]) {
            self.has_attr(id, "disabled")
        } else if self.is_html_element(id, &["optgroup", "menuitem", "fieldset"]) {
            self.attr(id, "disabled").is_some_and(|v| !v.is_empty())
        } else {
            false
        }
    }

    fn fieldset_property_disabled(&self, id: NodeId) -> bool {
        self.has_attr(id, "disabled") || self.is_fieldset_disabled(id)
    }

    fn is_fieldset_disabled(&self, id: NodeId) -> bool {
        let mut cur = self.parent_element(id);
        while let Some(f) = cur {
            if self.is_html_element(f, &["fieldset"]) && self.fieldset_property_disabled(f) {
                let legend = self
                    .children(f)
                    .iter()
                    .copied()
                    .find(|&c| self.is_html_element(c, &["legend"]));
                return legend.is_none_or(|l| !self.is_inclusive_ancestor(l, id));
            }
            cur = self.parent_element(f);
        }
        false
    }

    /// AngleSharp's `IsEnabled()`, the counterpart of [`Self::is_disabled`]
    /// for the elements that can be disabled; false for every other element.
    pub fn is_enabled(&self, id: NodeId) -> bool {
        if self.is_html_element(
            id,
            &[
                "button", "input", "select", "textarea", "option", "optgroup", "menuitem", "fieldset",
            ],
        ) {
            !self.is_disabled(id)
        } else {
            false
        }
    }

    /// AngleSharp's `IsChecked()`: a checkbox or radio `<input>` with a
    /// `checked` attribute, or an `<option>` with a `selected` attribute.
    pub fn is_checked(&self, id: NodeId) -> bool {
        if self.is_html_element(id, &["input"]) {
            let t = self.input_type(id);
            (t == "checkbox" || t == "radio") && self.has_attr(id, "checked")
        } else if self.is_html_element(id, &["option"]) {
            self.has_attr(id, "selected")
        } else {
            false
        }
    }

    /// HTML serialization of the node and its subtree.
    pub fn outer_html(&self, id: NodeId) -> String {
        let mut out = String::new();
        self.serialize(id, true, &mut out);
        out
    }

    /// The markup used in error messages (AngleSharp `ToHtmlPretty`); this
    /// port does not re-indent it.
    pub fn to_html_pretty(&self, id: NodeId) -> String {
        self.outer_html(id)
    }

    fn serialize(&self, id: NodeId, include_self: bool, out: &mut String) {
        enum Step {
            Open(NodeId),
            Close(NodeId),
        }
        let mut stack = Vec::new();
        if include_self {
            stack.push(Step::Open(id));
        } else {
            stack.extend(self.nodes[id].children.iter().rev().map(|&c| Step::Open(c)));
        }
        while let Some(step) = stack.pop() {
            match step {
                Step::Close(n) => {
                    let _ = write!(out, "</{}>", self.element(n).map_or("", |e| e.qname.as_str()));
                }
                Step::Open(n) => match &self.nodes[n].kind {
                    NodeKind::Document => {
                        stack.extend(self.nodes[n].children.iter().rev().map(|&c| Step::Open(c)));
                    }
                    NodeKind::Comment(t) => {
                        let _ = write!(out, "<!--{}-->", t);
                    }
                    NodeKind::Text(t) => {
                        let raw = self.is_html
                            && self.nodes[n]
                                .parent
                                .is_some_and(|p| self.is_html_element(p, RAW_TEXT));
                        if raw {
                            out.push_str(t);
                        } else {
                            escape(t, false, out);
                        }
                    }
                    NodeKind::Element(e) => {
                        out.push('<');
                        out.push_str(&e.qname);
                        for a in &e.attrs {
                            out.push(' ');
                            out.push_str(&a.name);
                            out.push_str("=\"");
                            escape(&a.value, true, out);
                            out.push('"');
                        }
                        let children = &self.nodes[n].children;
                        if self.is_html && VOID.contains(&e.local.as_str()) {
                            out.push('>');
                        } else if !self.is_html && children.is_empty() {
                            out.push_str(" />");
                        } else {
                            out.push('>');
                            stack.push(Step::Close(n));
                            stack.extend(children.iter().rev().map(|&c| Step::Open(c)));
                        }
                    }
                },
            }
        }
    }
}

fn escape(text: &str, attribute: bool, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '\u{a0}' => out.push_str("&nbsp;"),
            '"' if attribute => out.push_str("&quot;"),
            '<' if !attribute => out.push_str("&lt;"),
            '>' if !attribute => out.push_str("&gt;"),
            _ => out.push(c),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn first(doc: &Document, name: &str) -> NodeId {
        (0..doc.nodes.len()).find(|&i| doc.local_name(i) == name).unwrap()
    }

    #[test]
    fn html_tree_has_implied_elements() {
        let doc = Document::parse_html("<table><tr><td>a</td><td>b</td></tr></table>");
        let html = doc.document_element().unwrap();
        assert_eq!(doc.local_name(html), "html");
        let tr = first(&doc, "tr");
        assert_eq!(doc.local_name(doc.parent_element(tr).unwrap()), "tbody");
        assert_eq!(doc.text_content(tr), "ab");
        assert_eq!(doc.text_content(doc.root()), "ab");
        assert!(doc.parent_element(html).is_none());
        assert_eq!(doc.parent(html), Some(doc.root()));
    }

    #[test]
    fn siblings_and_attributes() {
        let doc = Document::parse_html("<div><a HREF='x' class=c>1</a> text <b>2</b><!--c--></div>");
        let a = first(&doc, "a");
        let b = first(&doc, "b");
        assert_eq!(doc.next_element_sibling(a), Some(b));
        assert_eq!(doc.previous_element_sibling(b), Some(a));
        assert_eq!(doc.previous_element_sibling(a), None);
        assert_eq!(doc.attr(a, "href"), Some("x"));
        assert_eq!(doc.attr(a, "HREF"), Some("x"));
        assert_eq!(
            doc.attributes(a)[1],
            Attr {
                name: "class".into(),
                value: "c".into()
            }
        );
        let div = first(&doc, "div");
        assert_eq!(doc.text_content(div), "1 text 2");
        assert_eq!(doc.element_children(div).count(), 2);
    }

    #[test]
    fn serialization() {
        let doc =
            Document::parse_html("<p id=\"a&amp;b\">x &lt; y<br>&nbsp;<script>if (a<b) {}</script></p>");
        let p = first(&doc, "p");
        assert_eq!(
            doc.outer_html(p),
            "<p id=\"a&amp;b\">x &lt; y<br>&nbsp;<script>if (a<b) {}</script></p>"
        );
    }

    #[test]
    fn remove_and_append() {
        let mut doc =
            Document::parse_html("<table><tr id=1><td>a</td></tr><tr id=2><td>b</td><td>c</td></tr></table>");
        let trs: Vec<_> = (0..doc.nodes.len())
            .filter(|&i| doc.local_name(i) == "tr")
            .collect();
        let moved = doc.children(trs[1]).to_vec();
        doc.append_children(trs[0], &moved);
        assert_eq!(doc.text_content(trs[0]), "abc");
        assert_eq!(doc.children(trs[1]).len(), 0);
        let last = *doc.children(trs[0]).last().unwrap();
        assert_eq!(doc.previous_element_sibling(last), Some(moved[0]));
        doc.remove(moved[0]);
        assert_eq!(doc.text_content(trs[0]), "ac");
        assert_eq!(doc.parent(moved[0]), None);
        assert_eq!(doc.previous_element_sibling(last), Some(doc.children(trs[0])[0]));
    }

    /// A select of thousands of options parses in linear time (issue
    /// #12: RcDom walked the whole select on each `</option>`), every
    /// option kept, and a `selectedcontent` gets no clone, as AngleSharp
    /// has none.
    #[test]
    fn a_select_of_thousands_of_options_parses_in_linear_time() {
        let mut html = String::from("<body><form><select name=category>");
        for i in 0..8000 {
            html.push_str(&format!("<option value={i}>Category {i}</option><div>{i}</div>"));
        }
        html.push_str("</select></form></body>");
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let started = std::time::Instant::now();
            let doc = Document::parse_html(&html);
            let options = crate::prowlarr::cardigann::css::select_all(&doc, doc.root(), "option")
                .unwrap()
                .len();
            let _ = tx.send((options, started.elapsed()));
        });
        let (options, took) = rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("parsed in seconds, not minutes");
        assert_eq!(options, 8000);
        assert!(took < std::time::Duration::from_secs(5), "{took:?}");

        let doc = Document::parse_html(
            "<select><button><selectedcontent></selectedcontent></button>\
             <option selected>Movies</option></select>",
        );
        let content = first(&doc, "selectedcontent");
        assert!(doc.children(content).is_empty());
    }

    #[test]
    fn form_helpers() {
        let doc = Document::parse_html(
            "<form><input name=a disabled><input name=b type=CHECKBOX checked>\
             <fieldset disabled><legend><input name=c></legend><input name=d></fieldset>\
             <input name=e></form>",
        );
        let input = |n: &str| {
            (0..doc.nodes.len())
                .find(|&i| doc.attr(i, "name") == Some(n))
                .unwrap()
        };
        assert!(doc.is_disabled(input("a")));
        assert!(!doc.is_disabled(input("b")));
        assert!(doc.is_checked(input("b")));
        assert_eq!(doc.input_type(input("b")), "checkbox");
        assert_eq!(doc.input_type(input("a")), "text");
        assert!(!doc.is_disabled(input("c")));
        assert!(doc.is_disabled(input("d")));
        assert!(doc.is_enabled(input("e")));
        assert!(!doc.is_checked(input("e")));
    }

    #[test]
    fn xml_names() {
        let doc = Document::parse_xml(
            "<?xml version=\"1.0\"?><rss xmlns:torznab=\"http://torznab.com/schemas/2015/feed\">\
             <channel><item><title>T</title><torznab:attr name=\" seeders \" value=\"5\"/></item>\
             </channel></rss>",
        )
        .unwrap();
        let rss = doc.document_element().unwrap();
        assert_eq!(doc.local_name(rss), "rss");
        let attr = first(&doc, "attr");
        assert_eq!(doc.qualified_name(attr), "torznab:attr");
        assert_eq!(doc.attr(attr, "name"), Some("seeders"));
        assert_eq!(doc.attr(attr, "NAME"), None);
        assert_eq!(doc.text_content(first(&doc, "item")), "T");
        assert!(Document::parse_xml("<a><b></a>").is_err());
    }

    #[test]
    fn a_page_past_the_limits_ends_its_step() {
        use crate::prowlarr::cardigann::budget;
        let refused = |html: String| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
            budget::within(deadline, || {
                let doc = Document::parse_html(&html);
                (budget::refused(), doc.document_element().is_some())
            })
        };
        assert_eq!(refused("<i>".repeat(MAX_NODES + 1)), (true, false));
        assert_eq!(refused(" ".repeat(MAX_PAGE_BYTES + 1)), (true, false));
        let row = "<tr><td class=a><a href=/t>Name</a></td><td>1 GB</td></tr>";
        assert_eq!(
            refused(format!("<table>{}</table>", row.repeat(1000))),
            (false, true)
        );
    }

    #[test]
    fn an_xml_page_has_the_same_limits_and_no_entities() {
        let doc = Document::parse_xml("<!DOCTYPE rss><rss><a>1</a></rss>").unwrap();
        assert_eq!(doc.text_content(first(&doc, "a")), "1");
        let entity = "<!DOCTYPE rss [<!ENTITY a \"1\">]><rss><a>&a;</a></rss>";
        assert!(Document::parse_xml(entity).unwrap_err().contains("Entity"));
        let nodes = format!("<a>{}</a>", "<b/>".repeat(MAX_NODES));
        assert_eq!(
            Document::parse_xml(&nodes).unwrap_err(),
            crate::prowlarr::cardigann::budget::TOO_LARGE
        );
    }
}
