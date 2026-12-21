//! moxml._native — the Python runtime of the moxml processing model.
//!
//! A thin PyO3 shell over the [`moxml`] crate (moxml-rs, published on
//! crates.io): the model itself — document order, namespaces,
//! serialization contracts, C14N + canonical digest, the XSD builtin
//! lexical table, wildcard admission, the entity registry, strict
//! wildcard admission — lives in Rust and is bound here, never
//! re-ported. Every conversion is Python-object shaping; every
//! failure is the model's typed error raised as `ValueError`.

use pyo3::exceptions::{PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyBytes, PyDict, PyList, PyString};

use moxml::c14n::{
    canonical_digest_xml as rs_canonical_digest_xml, canonicalize_xml as rs_canonicalize_xml,
    CanonicalizeOptions,
};
use moxml::document::{
    Attribute, Child, ContentRow, Document as RsDocument, ElementRow, Error as DocError,
    ParserPolicy, QName, SerializeOptions,
};
use moxml::entity_registry::EntityRegistry as RsEntityRegistry;
use moxml::strict_admission;
use moxml::wildcard::{Exclusion, Namespace, Wildcard as RsWildcard};
use moxml::{lexical, xsd_regex};

fn doc_err(e: DocError) -> PyErr {
    PyValueError::new_err(e.to_string())
}

/// XML input as bytes: accepts `str` (UTF-8) or `bytes`.
fn xml_bytes(xml: &Bound<'_, PyAny>) -> PyResult<Vec<u8>> {
    if let Ok(s) = xml.cast::<PyString>() {
        return Ok(s.to_str()?.as_bytes().to_vec());
    }
    if let Ok(b) = xml.cast::<PyBytes>() {
        return Ok(b.as_bytes().to_vec());
    }
    Err(PyTypeError::new_err("xml must be str or bytes"))
}

/// `prefix:local` → QName with no bound namespace (the writer resolves
/// the prefix through the in-scope declarations).
fn qname(name: &str) -> QName {
    match name.split_once(':') {
        Some((prefix, local)) => QName {
            prefix: Some(prefix.to_string()),
            local: local.to_string(),
            namespace: None,
        },
        None => QName::local(name),
    }
}

/// The nearest in-scope declaration of `prefix` (None = default
/// namespace) walking from `node` to the root.
fn lookup_namespace(
    doc: &RsDocument,
    mut node: moxml::document::NodeId,
    prefix: Option<&str>,
) -> Result<Option<String>, DocError> {
    loop {
        for decl in doc.namespace_declarations(node)? {
            if decl.prefix.as_deref() == prefix {
                return Ok(Some(decl.uri));
            }
        }
        match doc.parent(node)? {
            Some(parent) => node = parent,
            None => return Ok(None),
        }
    }
}

/// Resolves a written name (`local`, `prefix:local`) against the
/// in-scope declarations around `node`. Prefixed names must be bound;
/// unprefixed element names take the default namespace when one is
/// declared; unprefixed attributes are in no namespace.
fn resolve_qname(
    doc: &RsDocument,
    node: moxml::document::NodeId,
    name: &str,
    element: bool,
) -> Result<QName, DocError> {
    match name.split_once(':') {
        Some((prefix, local)) => {
            let uri = lookup_namespace(doc, node, Some(prefix))?
                .ok_or_else(|| DocError::InvalidName(name.to_string()))?;
            Ok(QName {
                prefix: Some(prefix.to_string()),
                local: local.to_string(),
                namespace: Some(uri.into()),
            })
        }
        None => {
            if element {
                if let Some(uri) = lookup_namespace(doc, node, None)? {
                    if !uri.is_empty() {
                        return Ok(QName {
                            prefix: None,
                            local: name.to_string(),
                            namespace: Some(uri.into()),
                        });
                    }
                }
            }
            Ok(QName::local(name))
        }
    }
}

fn policy(
    allow_doctype: bool,
    max_entity_expansion: Option<usize>,
    max_depth: Option<usize>,
) -> ParserPolicy {
    let mut p = ParserPolicy::default();
    if allow_doctype {
        p.allow_doctype = true;
    }
    if let Some(v) = max_entity_expansion {
        p.max_entity_expansion = v;
    }
    if let Some(v) = max_depth {
        p.max_depth = v;
    }
    p
}

fn attribute_to_py<'py>(py: Python<'py>, attr: &Attribute) -> PyResult<Bound<'py, PyAny>> {
    let d = PyDict::new(py);
    d.set_item("name", attr.name.qualified())?;
    d.set_item("prefix", attr.name.prefix.as_deref())?;
    d.set_item("local", &attr.name.local)?;
    d.set_item("namespace", attr.name.namespace.as_deref())?;
    d.set_item("value", &attr.value)?;
    Ok(d.into_any())
}

fn content_to_py<'py>(py: Python<'py>, content: &ContentRow) -> PyResult<Bound<'py, PyAny>> {
    let d = PyDict::new(py);
    match content {
        ContentRow::Text(t) => {
            d.set_item("kind", "text")?;
            d.set_item("text", t)?;
        }
        ContentRow::CData(t) => {
            d.set_item("kind", "cdata")?;
            d.set_item("text", t)?;
        }
        ContentRow::Comment(t) => {
            d.set_item("kind", "comment")?;
            d.set_item("text", t)?;
        }
        ContentRow::ProcessingInstruction { target, data } => {
            d.set_item("kind", "pi")?;
            d.set_item("target", target)?;
            d.set_item("data", data)?;
        }
        ContentRow::Element(ordinal) => {
            d.set_item("kind", "element")?;
            d.set_item("ordinal", *ordinal)?;
        }
    }
    Ok(d.into_any())
}

fn row_to_py<'py>(py: Python<'py>, row: &ElementRow) -> PyResult<Bound<'py, PyAny>> {
    let d = PyDict::new(py);
    d.set_item("ordinal", row.ordinal)?;
    d.set_item("parent", row.parent)?;
    d.set_item("depth", row.depth)?;
    d.set_item("name", row.name.qualified())?;
    d.set_item("prefix", row.name.prefix.as_deref())?;
    d.set_item("local", &row.name.local)?;
    d.set_item("namespace", row.name.namespace.as_deref())?;
    let namespaces = PyList::empty(py);
    for decl in &row.namespaces {
        let entry = PyDict::new(py);
        entry.set_item("prefix", decl.prefix.as_deref())?;
        entry.set_item("uri", &decl.uri)?;
        namespaces.append(entry)?;
    }
    d.set_item("namespaces", namespaces)?;
    let attributes = PyList::empty(py);
    for attr in &row.attributes {
        attributes.append(attribute_to_py(py, attr)?)?;
    }
    d.set_item("attributes", attributes)?;
    let content = PyList::empty(py);
    for item in &row.content {
        content.append(content_to_py(py, item)?)?;
    }
    d.set_item("content", content)?;
    Ok(d.into_any())
}

/// A node handle in a [`Document`] (opaque; pass it back to the
/// document's methods).
#[pyclass(name = "Node")]
pub struct Node {
    id: moxml::document::NodeId,
}

#[pymethods]
impl Node {
    fn __eq__(&self, other: &Node) -> bool {
        self.id == other.id
    }

    fn __repr__(&self) -> String {
        "<moxml.Node>".into()
    }
}

/// A parsed or built moxml document.
#[pyclass(name = "Document")]
pub struct Document {
    inner: RsDocument,
}

#[pymethods]
impl Document {
    /// Parses XML under the safe default policy (DOCTYPE rejected).
    #[staticmethod]
    #[pyo3(signature = (xml, *, allow_doctype=false, max_entity_expansion=None, max_depth=None))]
    fn parse(
        xml: &Bound<'_, PyAny>,
        allow_doctype: bool,
        max_entity_expansion: Option<usize>,
        max_depth: Option<usize>,
    ) -> PyResult<Document> {
        let bytes = xml_bytes(xml)?;
        let policy = policy(allow_doctype, max_entity_expansion, max_depth);
        RsDocument::parse_with(&bytes, &policy)
            .map(|inner| Document { inner })
            .map_err(doc_err)
    }

    /// A new document whose root is an empty element.
    #[staticmethod]
    fn with_root(name: &str) -> PyResult<Document> {
        RsDocument::with_root(qname(name))
            .map(|inner| Document { inner })
            .map_err(doc_err)
    }

    /// Serializes deterministically.
    #[pyo3(signature = (*, xml_declaration=false, indent=None, expand_empty=true))]
    fn to_xml(
        &self,
        xml_declaration: bool,
        indent: Option<usize>,
        expand_empty: bool,
    ) -> PyResult<String> {
        self.inner
            .to_xml_with(&SerializeOptions {
                xml_declaration,
                indent,
                expand_empty,
            })
            .map_err(doc_err)
    }

    /// The whole tree as flat rows in document order, one pass.
    fn element_rows<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyList>> {
        let rows = self.inner.element_rows();
        let items = PyList::empty(py);
        for row in &rows {
            items.append(row_to_py(py, row)?)?;
        }
        Ok(items)
    }

    /// Inclusive C14N serialization (comments dropped unless asked).
    #[pyo3(signature = (*, with_comments=false))]
    fn canonicalize(&self, with_comments: bool) -> PyResult<String> {
        self.inner
            .canonicalize_with(&CanonicalizeOptions { with_comments })
            .map_err(doc_err)
    }

    /// Lowercase SHA-256 hex digest of the canonical form (the
    /// `Canon.digest_xml` shape).
    #[pyo3(signature = (*, with_comments=false))]
    fn canonical_digest(&self, with_comments: bool) -> PyResult<String> {
        self.inner
            .canonical_digest_with(&CanonicalizeOptions { with_comments })
            .map_err(doc_err)
    }

    // -- the node handle layer -----------------------------------

    /// The document's root element handle.
    fn root(&self) -> Node {
        Node {
            id: self.inner.root(),
        }
    }

    /// The element's qualified name (`prefix:local` or `local`).
    fn name(&self, node: &Node) -> PyResult<String> {
        self.inner
            .name(node.id)
            .map(QName::qualified)
            .map_err(doc_err)
    }

    /// The element's attributes (namespace declarations excluded).
    fn attributes<'py>(&self, py: Python<'py>, node: &Node) -> PyResult<Bound<'py, PyList>> {
        let attrs = self.inner.attributes(node.id).map_err(doc_err)?;
        let items = PyList::empty(py);
        for attr in attrs {
            items.append(attribute_to_py(py, attr)?)?;
        }
        Ok(items)
    }

    /// The namespace declarations written on the element.
    fn namespace_declarations<'py>(
        &self,
        py: Python<'py>,
        node: &Node,
    ) -> PyResult<Bound<'py, PyList>> {
        let decls = self
            .inner
            .namespace_declarations(node.id)
            .map_err(doc_err)?;
        let items = PyList::empty(py);
        for decl in &decls {
            let entry = PyDict::new(py);
            entry.set_item("prefix", decl.prefix.as_deref())?;
            entry.set_item("uri", &decl.uri)?;
            items.append(entry)?;
        }
        Ok(items)
    }

    /// The parent element handle, or None at the root.
    fn parent(&self, node: &Node) -> PyResult<Option<Node>> {
        self.inner
            .parent(node.id)
            .map(|parent| parent.map(|id| Node { id }))
            .map_err(doc_err)
    }

    /// The element's ordered children as typed dicts.
    fn children<'py>(&self, py: Python<'py>, node: &Node) -> PyResult<Bound<'py, PyList>> {
        let kids = self.inner.children(node.id).map_err(doc_err)?;
        let items = PyList::empty(py);
        for kid in kids {
            let entry = PyDict::new(py);
            match kid {
                Child::Element(id) => {
                    entry.set_item("kind", "element")?;
                    entry.set_item("node", Node { id })?;
                }
                Child::Text(t) => {
                    entry.set_item("kind", "text")?;
                    entry.set_item("text", t)?;
                }
                Child::CData(t) => {
                    entry.set_item("kind", "cdata")?;
                    entry.set_item("text", t)?;
                }
                Child::Comment(t) => {
                    entry.set_item("kind", "comment")?;
                    entry.set_item("text", t)?;
                }
                Child::ProcessingInstruction { target, data } => {
                    entry.set_item("kind", "pi")?;
                    entry.set_item("target", target)?;
                    entry.set_item("data", data)?;
                }
            }
            items.append(entry)?;
        }
        Ok(items)
    }

    /// The element's character data (text + CDATA).
    fn text(&self, node: &Node) -> PyResult<String> {
        self.inner.text(node.id).map_err(doc_err)
    }

    /// Appends a new empty element child.
    fn append_element(&mut self, parent: &Node, name: &str) -> PyResult<Node> {
        let name = resolve_qname(&self.inner, parent.id, name, true).map_err(doc_err)?;
        self.inner
            .append_element(parent.id, name)
            .map(|id| Node { id })
            .map_err(doc_err)
    }

    /// Appends a text node.
    fn append_text(&mut self, parent: &Node, text: &str) -> PyResult<Node> {
        self.inner
            .append_text(parent.id, text)
            .map(|id| Node { id })
            .map_err(doc_err)
    }

    /// Appends a CDATA section.
    fn append_cdata(&mut self, parent: &Node, text: &str) -> PyResult<Node> {
        self.inner
            .append_cdata(parent.id, text)
            .map(|id| Node { id })
            .map_err(doc_err)
    }

    /// Sets (or replaces) an attribute on an element.
    fn set_attribute(&mut self, node: &Node, name: &str, value: &str) -> PyResult<()> {
        let name = resolve_qname(&self.inner, node.id, name, false).map_err(doc_err)?;
        self.inner
            .set_attribute(node.id, name, value)
            .map_err(doc_err)
    }

    /// Declares `xmlns[:prefix]="uri"` on an element.
    #[pyo3(signature = (node, prefix, uri))]
    fn declare_namespace(&mut self, node: &Node, prefix: Option<&str>, uri: &str) -> PyResult<()> {
        self.inner
            .declare_namespace(node.id, prefix, uri)
            .map_err(doc_err)
    }
}

/// Parses XML under the safe default policy (DOCTYPE rejected).
#[pyfunction]
#[pyo3(signature = (xml, *, allow_doctype=false, max_entity_expansion=None, max_depth=None))]
fn parse(
    xml: &Bound<'_, PyAny>,
    allow_doctype: bool,
    max_entity_expansion: Option<usize>,
    max_depth: Option<usize>,
) -> PyResult<Document> {
    Document::parse(xml, allow_doctype, max_entity_expansion, max_depth)
}

/// Canonicalizes XML (inclusive C14N; comments drop unless asked) in
/// one call.
#[pyfunction]
#[pyo3(signature = (xml, *, with_comments=false))]
fn canonicalize_xml(xml: &Bound<'_, PyAny>, with_comments: bool) -> PyResult<String> {
    let bytes = xml_bytes(xml)?;
    rs_canonicalize_xml(&bytes, &CanonicalizeOptions { with_comments }).map_err(doc_err)
}

/// Lowercase SHA-256 hex digest of the canonical form of XML.
#[pyfunction]
#[pyo3(signature = (xml, *, with_comments=false))]
fn canonical_digest_xml(xml: &Bound<'_, PyAny>, with_comments: bool) -> PyResult<String> {
    let bytes = xml_bytes(xml)?;
    rs_canonical_digest_xml(&bytes, &CanonicalizeOptions { with_comments }).map_err(doc_err)
}

/// Whether a lexical value is valid for a built-in XSD type. Raises
/// ValueError for a type outside the table (loud, never a silent
/// answer).
#[pyfunction]
fn valid_lexical(builtin: &str, value: &str) -> PyResult<bool> {
    lexical::valid(builtin, value).map_err(|e| PyValueError::new_err(e.0))
}

/// Every built-in type name the lexical table serves.
#[pyfunction]
fn lexical_names() -> Vec<String> {
    lexical::names().into_iter().map(String::from).collect()
}

/// Translates an XSD pattern to the JavaScript RegExp dialect (the
/// cross-language translation the dataset pins). None when the
/// pattern uses a construct outside the translated subset.
#[pyfunction]
fn translate_regex_js(pattern: &str) -> Option<String> {
    xsd_regex::translate_to_js(pattern)
}

/// The wildcard face: namespace admission and match-level negative
/// exclusion.
#[pyclass(name = "Wildcard")]
pub struct Wildcard {
    inner: RsWildcard,
}

#[pymethods]
impl Wildcard {
    #[new]
    #[pyo3(signature = (constraint=None, process="strict", not_namespace=None, not_qname=None))]
    fn new(
        constraint: Option<&str>,
        process: &str,
        not_namespace: Option<&str>,
        not_qname: Option<Vec<String>>,
    ) -> Self {
        let tokens = not_qname.unwrap_or_default();
        let refs: Vec<&str> = tokens.iter().map(String::as_str).collect();
        Wildcard {
            inner: RsWildcard::new(constraint, process, not_namespace, &refs),
        }
    }

    /// Whether the wildcard admits the namespace (`"local"`, `"tns"`,
    /// or a URI).
    fn covers(&self, namespace: &str) -> bool {
        self.inner.covers(&Namespace::parse(namespace))
    }

    /// Why the wildcard refuses an item outright: `"not_qname"` /
    /// `"not_namespace"`, or None.
    #[pyo3(signature = (qname, namespace, defined, sibling_names=None))]
    fn negative_exclusion(
        &self,
        qname: &str,
        namespace: &str,
        defined: bool,
        sibling_names: Option<Vec<String>>,
    ) -> Option<String> {
        let siblings = sibling_names.unwrap_or_default();
        match self
            .inner
            .negative_exclusion(qname, &Namespace::parse(namespace), defined, &siblings)
        {
            Some(Exclusion::NotQName) => Some("not_qname".into()),
            Some(Exclusion::NotNamespace) => Some("not_namespace".into()),
            None => None,
        }
    }
}

/// The entity-registry face: bidirectional lookup, primary-name
/// preference, and the restoration policy.
#[pyclass(name = "EntityRegistry")]
pub struct EntityRegistry {
    inner: RsEntityRegistry,
}

#[pymethods]
impl EntityRegistry {
    #[new]
    fn new(names: Vec<String>, lexicals: Vec<String>) -> PyResult<Self> {
        if names.len() != lexicals.len() {
            return Err(PyValueError::new_err(
                "names and lexicals must have the same length",
            ));
        }
        let pairs = names
            .iter()
            .map(String::as_str)
            .zip(lexicals.iter().map(String::as_str));
        Ok(EntityRegistry {
            inner: RsEntityRegistry::from_provider(pairs),
        })
    }

    fn declared(&self, name: &str) -> bool {
        self.inner.declared(name)
    }

    fn codepoint_for_name(&self, name: &str) -> Option<u32> {
        self.inner.codepoint_for_name(name)
    }

    fn names_for_codepoint(&self, codepoint: u32) -> Vec<String> {
        self.inner
            .names_for_codepoint(codepoint)
            .into_iter()
            .map(String::from)
            .collect()
    }

    fn primary_name_for_codepoint(&self, codepoint: u32) -> Option<String> {
        self.inner
            .primary_name_for_codepoint(codepoint)
            .map(String::from)
    }

    /// Whether a codepoint is one of the five XML predefined entities.
    #[staticmethod]
    fn standard_entity(codepoint: u32) -> bool {
        RsEntityRegistry::standard_entity(codepoint)
    }

    /// The restoration policy: standard entities restore regardless of
    /// config; other known codepoints restore only with
    /// `restore_entities`.
    fn should_restore(
        &self,
        codepoint: u32,
        restore_entities: bool,
        restoration_mode: &str,
    ) -> bool {
        self.inner
            .should_restore(codepoint, restore_entities, restoration_mode)
    }
}

/// The strict wildcard admission face: findings the raw engine tier
/// misses, over the schema source and the instance. Each finding is a
/// dict `{"kind", "name", "namespace", "message"}`.
#[pyfunction]
fn strict_admission_findings<'py>(
    py: Python<'py>,
    schema_xml: &str,
    instance_xml: &str,
) -> PyResult<Bound<'py, PyList>> {
    let index = strict_admission::index_schema(schema_xml);
    let findings = strict_admission::check(&index, instance_xml);
    let items = PyList::empty(py);
    for finding in findings {
        let entry = PyDict::new(py);
        entry.set_item("kind", finding.kind)?;
        entry.set_item("name", &finding.name)?;
        entry.set_item("namespace", &finding.namespace)?;
        entry.set_item("message", finding.message())?;
        items.append(entry)?;
    }
    Ok(items)
}

/// The extension's version string.
#[pyfunction]
fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[pymodule]
fn _native(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<Document>()?;
    m.add_class::<Node>()?;
    m.add_class::<Wildcard>()?;
    m.add_class::<EntityRegistry>()?;
    m.add_function(wrap_pyfunction!(parse, m)?)?;
    m.add_function(wrap_pyfunction!(canonicalize_xml, m)?)?;
    m.add_function(wrap_pyfunction!(canonical_digest_xml, m)?)?;
    m.add_function(wrap_pyfunction!(valid_lexical, m)?)?;
    m.add_function(wrap_pyfunction!(lexical_names, m)?)?;
    m.add_function(wrap_pyfunction!(translate_regex_js, m)?)?;
    m.add_function(wrap_pyfunction!(strict_admission_findings, m)?)?;
    m.add_function(wrap_pyfunction!(version, m)?)?;
    Ok(())
}
