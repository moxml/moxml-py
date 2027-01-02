//! moxml._native — the Python runtime of the moxml processing model.
//!
//! A thin PyO3 shell over the [`moxml`] crate (moxml-rs, published on
//! crates.io): the model itself — document order, namespaces,
//! serialization contracts, C14N + canonical digest, the XSD builtin
//! lexical table, wildcard admission, the entity registry, strict
//! wildcard admission — lives in Rust and is bound here, never
//! re-ported. Every conversion is Python-object shaping; every
//! failure is the model's typed error raised as `MoxmlError` (a
//! `ValueError` subclass carrying `line`, `column` and byte `offset`
//! for parse failures).

use std::collections::HashMap;

use pyo3::create_exception;
use pyo3::exceptions::{PyStopIteration, PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{
    PyBool, PyByteArray, PyByteArrayMethods, PyBytes, PyDate, PyDateAccess, PyDateTime, PyDelta,
    PyDict, PyFloat, PyInt, PyIterator, PyList, PyString, PyTime, PyTimeAccess, PyTuple, PyTzInfo,
    PyTzInfoAccess,
};
use pyo3::IntoPyObjectExt;

use moxml::c14n::{
    canonical_digest_xml as rs_canonical_digest_xml, canonicalize_xml as rs_canonicalize_xml,
    CanonicalizeOptions,
};
use moxml::document::{
    Attribute, Child, ContentRow, Document as RsDocument, ElementRow, Error as DocError,
    HtmlParseMode, HtmlParseOptions, HtmlSerializeOptions, NodeId, ParseConfig as RsParseConfig,
    ParserPolicy, QName, SerializeOptions,
};
use moxml::entity_registry::EntityRegistry as RsEntityRegistry;
use moxml::extension::{
    Arity as RsArity, ExtensionError, ExtensionFunction as RsExtensionFunction,
    ExtensionFunctions as RsExtensionFunctions,
};
use moxml::json as fmt_json;
use moxml::pipeline::{Pipeline, PipelineError, Selector as RsSelector};
use moxml::reader::{self, IterparseMode, Reader as RsReader};
use moxml::relaxng;
use moxml::sax::{self, SaxEvent};
use moxml::schematron::{
    Finding as SchemaFinding, FindingKind, SchematronSchema as RsSchematronSchema,
    ValidateOptions as SchematronOptions, ValidationSummary,
};
use moxml::signature::{self, Key as RsKey, SignOptions, SignatureError, VerificationResult};
use moxml::strict_admission;
use moxml::toml as fmt_toml;
use moxml::unified::{
    self as rs_unified, Change as RsUnifiedChange, ChangeKind as RsUnifiedChangeKind,
    Format as RsUnifiedFormat, QueryResult as RsUnifiedQueryResult,
    UnifiedDocument as RsUnifiedDocument, UnifiedValue as RsUnifiedValue,
};
use moxml::wildcard::{Exclusion, Namespace, Wildcard as RsWildcard};
use moxml::xpath::{self, XPathNodeKind, XPathValue, XPathVariable};
use moxml::xslt::{
    self, RecordStreamError as RsRecordStreamError, RecordStreamResult as RsRecordStreamResult,
    RecordStreamer as RsRecordStreamer, Stylesheet as RsStylesheet,
    TransformOptions as RsTransformOptions,
};
use moxml::yaml as fmt_yaml;
use moxml::yeptris;
use moxml::{css, lexical, xsd, xsd_regex};

create_exception!(
    moxml,
    MoxmlError,
    PyValueError,
    "A moxml model error. Parse failures carry 1-based `line`/`column` and the byte `offset` of the problem; other errors leave them None."
);

/// The typed exception for a model error that carries one of the stable
/// untrusted-document reason classes (the same names moxml-ruby raises);
/// `None` for ordinary model errors, which stay `MoxmlError`. Every
/// typed class subclasses `MoxmlError` (hence `ValueError`), so
/// `except MoxmlError` and `except ValueError` keep catching every model
/// failure.
fn typed_err(e: &DocError) -> Option<PyErr> {
    let message = e.to_string();
    match e {
        DocError::DoctypeForbidden => Some(DoctypeForbiddenError::new_err(message)),
        DocError::ExternalEntity => Some(ExternalEntityError::new_err(message)),
        DocError::EntityLimit => Some(EntityLimitError::new_err(message)),
        DocError::DepthLimit => Some(DepthLimitError::new_err(message)),
        DocError::Encoding => Some(InvalidEncodingError::new_err(message)),
        DocError::UndefinedEntity(_) => Some(UndefinedEntityError::new_err(message)),
        DocError::UnboundPrefix(_) => Some(UnboundPrefixError::new_err(message)),
        DocError::DuplicateAttribute(_) => Some(DuplicateAttributeError::new_err(message)),
        DocError::InvalidName(name) if is_namespace_violation(name) => {
            Some(NamespaceViolationError::new_err(message))
        }
        DocError::Malformed {
            message: detail, ..
        } if is_namespace_violation(detail) => Some(NamespaceViolationError::new_err(message)),
        _ => None,
    }
}

fn doc_err(e: DocError) -> PyErr {
    typed_err(&e).unwrap_or_else(|| MoxmlError::new_err(e.to_string()))
}

/// Whether an invalid-name payload or malformed-input message is a
/// namespace-binding violation: the reserved `xml` prefix/namespace and
/// the other `xmlns` declaration rules the XML reader rejects (the
/// corpus's `namespace_violation` reason). Ordinary invalid names from
/// the builder stay plain `MoxmlError`.
fn is_namespace_violation(message: &str) -> bool {
    const VIOLATIONS: [&str; 4] = [
        "the xml prefix and namespace are reserved",
        "a reserved namespace cannot be the default namespace",
        "invalid namespace declaration",
        "the xmlns namespace cannot be declared",
    ];
    VIOLATIONS
        .iter()
        .any(|violation| message.contains(violation))
        || message == "xmlns"
        || message.starts_with("xmlns:")
}

create_exception!(moxml, DoctypeForbiddenError, MoxmlError);
create_exception!(moxml, ExternalEntityError, MoxmlError);
create_exception!(moxml, EntityLimitError, MoxmlError);
create_exception!(moxml, DepthLimitError, MoxmlError);
create_exception!(moxml, InvalidEncodingError, MoxmlError);
create_exception!(moxml, UndefinedEntityError, MoxmlError);
create_exception!(moxml, UnboundPrefixError, MoxmlError);
create_exception!(moxml, DuplicateAttributeError, MoxmlError);
create_exception!(moxml, NamespaceViolationError, MoxmlError);

fn sig_err(e: SignatureError) -> PyErr {
    MoxmlError::new_err(e.to_string())
}

/// 1-based line and character column of a byte `offset` in `source`,
/// matching the moxml-rs `document::line_column` contract (lines split
/// on `\n`, columns count Unicode scalar values, offsets clamp).
fn line_column(source: &[u8], offset: usize) -> (usize, usize) {
    let offset = offset.min(source.len());
    let prefix = &source[..offset];
    let line = prefix.iter().filter(|&&b| b == b'\n').count() + 1;
    let line_start = prefix
        .iter()
        .rposition(|&b| b == b'\n')
        .map(|index| index + 1)
        .unwrap_or(0);
    let column = String::from_utf8_lossy(&prefix[line_start..])
        .chars()
        .count()
        + 1;
    (line, column)
}

/// A parse failure as a typed `MoxmlError` (or the reason-class
/// subclass) with 1-based `line`/`column` and the byte `offset` attached
/// when the model error carries a positional offset into `source` (all
/// three are None otherwise).
fn parse_err(py: Python<'_>, e: DocError, source: &[u8]) -> PyErr {
    let err = typed_err(&e).unwrap_or_else(|| MoxmlError::new_err(e.to_string()));
    let offset = match &e {
        DocError::Malformed { at, .. } => Some(*at),
        _ => None,
    };
    let (line, column) = match offset {
        Some(at) => {
            let (line, column) = line_column(source, at);
            (Some(line), Some(column))
        }
        None => (None, None),
    };
    let value = err.value(py);
    let _ = value.setattr("offset", offset);
    let _ = value.setattr("line", line);
    let _ = value.setattr("column", column);
    err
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

/// XML input as bytes: accepts `str` or `bytes` (not a Document).
fn xml_source_bytes(xml: &Bound<'_, PyAny>) -> PyResult<Vec<u8>> {
    if let Ok(s) = xml.cast::<PyString>() {
        return Ok(s.to_str()?.as_bytes().to_vec());
    }
    if let Ok(b) = xml.cast::<PyBytes>() {
        return Ok(b.as_bytes().to_vec());
    }
    Err(PyTypeError::new_err(
        "xml must be str, bytes, or moxml.Document",
    ))
}

/// Runs `f` over the document: an existing [`Document`] is borrowed as
/// is (its parse policy already decided); `str`/`bytes` are parsed
/// under `p` — the safe default policy unless the caller opened it.
fn with_document<T>(
    py: Python<'_>,
    xml: &Bound<'_, PyAny>,
    p: &ParserPolicy,
    f: impl FnOnce(&RsDocument) -> PyResult<T>,
) -> PyResult<T> {
    if let Ok(doc) = xml.cast::<Document>() {
        let borrowed = doc.borrow();
        return f(&borrowed.inner);
    }
    let bytes = xml_source_bytes(xml)?;
    let doc = RsDocument::parse_with(&bytes, p).map_err(|e| parse_err(py, e, &bytes))?;
    f(&doc)
}

/// Owns the document behind an XML-or-Document argument: an existing
/// [`Document`] is cloned (arena identity is preserved), `str`/`bytes`
/// are parsed under `p`.
fn owned_document(
    py: Python<'_>,
    xml: &Bound<'_, PyAny>,
    p: &ParserPolicy,
) -> PyResult<RsDocument> {
    if let Ok(doc) = xml.cast::<Document>() {
        return Ok(doc.borrow().inner.clone());
    }
    let bytes = xml_source_bytes(xml)?;
    RsDocument::parse_with(&bytes, p).map_err(|e| parse_err(py, e, &bytes))
}

/// Namespace bindings from a Python `{prefix: uri}` mapping.
fn namespaces_map(ns: Option<&Bound<'_, PyDict>>) -> PyResult<HashMap<String, String>> {
    let mut map = HashMap::new();
    if let Some(dict) = ns {
        for (key, value) in dict.iter() {
            map.insert(key.extract::<String>()?, value.extract::<String>()?);
        }
    }
    Ok(map)
}

/// XPath variables from a Python mapping (bool, str, int or float).
fn variables_map(vars: Option<&Bound<'_, PyDict>>) -> PyResult<HashMap<String, XPathVariable>> {
    let mut map = HashMap::new();
    if let Some(dict) = vars {
        for (key, value) in dict.iter() {
            let name = key.extract::<String>()?;
            let var = if let Ok(b) = value.extract::<bool>() {
                XPathVariable::Boolean(b)
            } else if let Ok(s) = value.extract::<String>() {
                XPathVariable::String(s)
            } else if let Ok(n) = value.extract::<f64>() {
                XPathVariable::Number(n)
            } else {
                return Err(PyTypeError::new_err(
                    "XPath variables must be bool, str, int or float",
                ));
            };
            map.insert(name, var);
        }
    }
    Ok(map)
}

/// Python list of [`Node`] handles for arena node ids.
fn node_list(py: Python<'_>, ids: Vec<NodeId>) -> PyResult<Bound<'_, PyList>> {
    let items = PyList::empty(py);
    for id in ids {
        items.append(Py::new(py, Node { id })?)?;
    }
    Ok(items)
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
        ContentRow::EntityReference(name) => {
            d.set_item("kind", "entity_reference")?;
            d.set_item("name", name)?;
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
    d.set_item("span", row.span.as_ref().map(|r| (r.start, r.end)))?;
    let attribute_spans = PyList::empty(py);
    for span in &row.attribute_spans {
        match span {
            Some(range) => attribute_spans.append((range.start, range.end))?,
            None => attribute_spans.append(py.None())?,
        }
    }
    d.set_item("attribute_spans", attribute_spans)?;
    Ok(d.into_any())
}

/// A node handle in a [`Document`] (opaque; pass it back to the
/// document's methods).
#[pyclass(name = "Node")]
#[derive(Clone)]
pub struct Node {
    id: NodeId,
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
    /// With `recover=true`, malformed input recovers and records
    /// diagnostics returned by `parse_diagnostics()`.
    #[staticmethod]
    #[pyo3(signature = (xml, *, allow_doctype=false, max_entity_expansion=None, max_depth=None, recover=false))]
    fn parse(
        py: Python<'_>,
        xml: &Bound<'_, PyAny>,
        allow_doctype: bool,
        max_entity_expansion: Option<usize>,
        max_depth: Option<usize>,
        recover: bool,
    ) -> PyResult<Document> {
        let bytes = xml_bytes(xml)?;
        let policy = policy(allow_doctype, max_entity_expansion, max_depth);
        let inner = if recover {
            let mut config = RsParseConfig::from_policy(&policy);
            config.strict = false;
            RsDocument::parse_with_config(&bytes, &config).map_err(|e| parse_err(py, e, &bytes))?
        } else {
            RsDocument::parse_with(&bytes, &policy).map_err(|e| parse_err(py, e, &bytes))?
        };
        Ok(Document { inner })
    }

    /// Recover-mode parse diagnostics (empty for a strict parse). Each
    /// entry is a dict with kind, message, offset, line and column.
    fn parse_diagnostics<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyList>> {
        let list = PyList::empty(py);
        for diagnostic in self.inner.parse_diagnostics() {
            let dict = PyDict::new(py);
            dict.set_item("kind", &diagnostic.kind)?;
            dict.set_item("message", &diagnostic.message)?;
            dict.set_item("offset", diagnostic.at)?;
            dict.set_item("line", diagnostic.line)?;
            dict.set_item("column", diagnostic.column)?;
            list.append(dict)?;
        }
        Ok(list)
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
                // Keep the pre-0.1.19 moxml-py to_xml contract: only
                // the root tree is written unless asked (no parsed
                // declaration, prolog, epilog or DOCTYPE re-emission).
                preserve_declaration: false,
                indent,
                expand_empty,
                include_prolog: false,
                include_epilog: false,
                include_doctype: false,
                ..SerializeOptions::default()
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
                Child::EntityReference(name) => {
                    entry.set_item("kind", "entity_reference")?;
                    entry.set_item("name", name)?;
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

    // -- source spans ----------------------------------------------

    /// Source byte range `(start, end)` of a parsed element (half-open,
    /// indexing the bytes passed to `parse`; a leading UTF-8 BOM counts
    /// as input bytes), or None for a built element or non-element handle.
    fn node_span(&self, node: &Node) -> Option<(usize, usize)> {
        self.inner.node_span(node.id).map(|r| (r.start, r.end))
    }

    /// Complete source byte ranges of a parsed element:
    /// `{"full": (start, end), "start_tag": (start, end), "end_tag":
    /// (start, end) | None, "self_closing": bool}`, or None for a built
    /// element or non-element handle.
    fn node_source_span<'py>(
        &self,
        py: Python<'py>,
        node: &Node,
    ) -> PyResult<Option<Bound<'py, PyDict>>> {
        let Some(span) = self.inner.node_source_span(node.id) else {
            return Ok(None);
        };
        let entry = PyDict::new(py);
        entry.set_item("full", (span.full.start, span.full.end))?;
        entry.set_item("start_tag", (span.start_tag.start, span.start_tag.end))?;
        match &span.end_tag {
            Some(end) => entry.set_item("end_tag", (end.start, end.end))?,
            None => entry.set_item("end_tag", py.None())?,
        }
        entry.set_item("self_closing", span.self_closing)?;
        Ok(Some(entry))
    }

    /// Source byte range `(start, end)` of a parsed element's start tag
    /// (`<a ...>` or `<a .../>`), or None.
    fn start_tag_span(&self, node: &Node) -> Option<(usize, usize)> {
        self.inner.start_tag_span(node.id).map(|r| (r.start, r.end))
    }

    /// Source byte range `(start, end)` of a parsed element's end tag
    /// (`</a>`), or None for a self-closing or built element.
    fn end_tag_span(&self, node: &Node) -> Option<(usize, usize)> {
        self.inner.end_tag_span(node.id).map(|r| (r.start, r.end))
    }

    /// Source byte ranges `(start, end)` of each attribute's literal
    /// value content (between the quotes), aligned with
    /// `attributes(node)`; None entries are values not taken verbatim
    /// from source (such as attributes set on the handle layer).
    fn attribute_spans<'py>(&self, py: Python<'py>, node: &Node) -> PyResult<Bound<'py, PyList>> {
        let spans = self.inner.attribute_spans(node.id).map_err(doc_err)?;
        let items = PyList::empty(py);
        for span in spans {
            match span {
                Some(range) => items.append((range.start, range.end))?,
                None => items.append(py.None())?,
            }
        }
        Ok(items)
    }

    /// Source byte range `(start, end)` of one attribute's literal value
    /// content by qualified name (`r:id` or `plain`), or None.
    fn attribute_value_span(&self, node: &Node, name: &str) -> Option<(usize, usize)> {
        self.inner
            .attribute_value_span(node.id, name)
            .map(|r| (r.start, r.end))
    }

    // -- HTML face -------------------------------------------------

    /// Parses HTML through the moxml HTML face (WHATWG lane by default;
    /// `mode="html4"` selects the libxml2/Nokogiri lane). Malformed
    /// HTML degrades tolerantly by contract; the XML parser policy does
    /// not apply to HTML input.
    #[staticmethod]
    #[pyo3(signature = (html, *, mode="whatwg"))]
    fn parse_html(html: &Bound<'_, PyAny>, mode: &str) -> PyResult<Document> {
        let bytes = xml_source_bytes(html)?;
        RsDocument::parse_html_with(
            &bytes,
            &HtmlParseOptions {
                mode: html_mode(mode)?,
                ..HtmlParseOptions::default()
            },
        )
        .map(|inner| Document { inner })
        .map_err(doc_err)
    }

    /// Serializes with the HTML method (void elements unclosed, raw
    /// `script`/`style` text, no XML declaration). With `node`, the
    /// subtree is serialized through the HTML face instead of the whole
    /// document.
    #[pyo3(signature = (node=None, *, indent=None, xhtml=false))]
    fn to_html(&self, node: Option<&Node>, indent: Option<usize>, xhtml: bool) -> PyResult<String> {
        if let Some(node) = node {
            if indent.is_some() || xhtml {
                return Err(PyValueError::new_err(
                    "indent and xhtml are only supported for document serialization",
                ));
            }
            return html_node_xml(&self.inner, node);
        }
        self.inner
            .to_html_with(&HtmlSerializeOptions { indent, xhtml })
            .map_err(doc_err)
    }

    // -- XPath / CSS -----------------------------------------------

    /// Evaluates an XPath 1.0 expression against the document node.
    /// `namespaces` binds prefixes (`{"p": "uri"}`); `variables` binds
    /// XPath variables (bool, str, number); `functions` is a mapping of
    /// custom extension function name to callable or `ExtensionFunction`
    /// (registered for this evaluation only). Raises ValueError on a
    /// malformed expression.
    #[pyo3(signature = (expression, *, namespaces=None, variables=None, functions=None))]
    fn xpath<'py>(
        &self,
        py: Python<'py>,
        expression: &str,
        namespaces: Option<&Bound<'_, PyDict>>,
        variables: Option<&Bound<'_, PyDict>>,
        functions: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<Py<XPathResult>> {
        eval_xpath(
            py,
            &self.inner,
            None,
            expression,
            namespaces,
            variables,
            functions,
        )
    }

    /// Evaluates an XPath 1.0 expression with `node` as context node.
    #[pyo3(signature = (node, expression, *, namespaces=None, variables=None, functions=None))]
    fn xpath_from<'py>(
        &self,
        py: Python<'py>,
        node: &Node,
        expression: &str,
        namespaces: Option<&Bound<'_, PyDict>>,
        variables: Option<&Bound<'_, PyDict>>,
        functions: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<Py<XPathResult>> {
        eval_xpath(
            py,
            &self.inner,
            Some(node.id),
            expression,
            namespaces,
            variables,
            functions,
        )
    }

    /// All element handles matched by an XPath expression.
    #[pyo3(signature = (expression, *, namespaces=None))]
    fn xpath_elements<'py>(
        &self,
        py: Python<'py>,
        expression: &str,
        namespaces: Option<&Bound<'_, PyDict>>,
    ) -> PyResult<Bound<'py, PyList>> {
        let ns = namespaces_map(namespaces)?;
        let ids = self
            .inner
            .xpath_elements(expression, &ns)
            .map_err(doc_err)?;
        node_list(py, ids)
    }

    /// First element handle matched by an XPath expression, or None.
    #[pyo3(signature = (expression, *, namespaces=None))]
    fn at_xpath(
        &self,
        expression: &str,
        namespaces: Option<&Bound<'_, PyDict>>,
    ) -> PyResult<Option<Node>> {
        let ns = namespaces_map(namespaces)?;
        self.inner
            .at_xpath(expression, &ns)
            .map(|id| id.map(|id| Node { id }))
            .map_err(doc_err)
    }

    /// All element handles matched by a CSS selector.
    fn css<'py>(&self, py: Python<'py>, selector: &str) -> PyResult<Bound<'py, PyList>> {
        let ids = self.inner.css(selector).map_err(doc_err)?;
        node_list(py, ids)
    }

    /// Element handles matching a CSS selector under `node`.
    fn css_from<'py>(
        &self,
        py: Python<'py>,
        node: &Node,
        selector: &str,
    ) -> PyResult<Bound<'py, PyList>> {
        let ids = self.inner.css_from(node.id, selector).map_err(doc_err)?;
        node_list(py, ids)
    }

    /// First element handle matching a CSS selector, or None.
    fn at_css(&self, selector: &str) -> PyResult<Option<Node>> {
        self.inner
            .at_css(selector)
            .map(|id| id.map(|id| Node { id }))
            .map_err(doc_err)
    }

    /// First element handle matching a CSS selector under `node`, or None.
    fn at_css_from(&self, node: &Node, selector: &str) -> PyResult<Option<Node>> {
        self.inner
            .at_css_from(node.id, selector)
            .map(|id| id.map(|id| Node { id }))
            .map_err(doc_err)
    }

    /// Evaluates a CSS selector as an [`XPathResult`] (the XPath 1.0
    /// expression the selector compiles to).
    fn css_value<'py>(&self, py: Python<'py>, selector: &str) -> PyResult<Py<XPathResult>> {
        let value = self.inner.css_value(selector).map_err(doc_err)?;
        xpath_result_to_py(py, value)
    }

    // -- streaming -------------------------------------------------

    /// A pull reader over this document.
    fn reader(&self) -> PyResult<Reader> {
        RsReader::from_document(self.inner.clone())
            .map(|inner| Reader { inner })
            .map_err(doc_err)
    }

    /// An iterator over completed elements (`mode="top_level"` yields
    /// the root's children; `mode="full_document"` yields every element
    /// in completion order).
    #[pyo3(signature = (*, mode="top_level"))]
    fn iterparse(&self, mode: &str) -> PyResult<IterParse> {
        IterParse::from_document(self.inner.clone(), mode)
    }

    // -- XML Signature ---------------------------------------------

    /// Builds the `ds:Signature` model for this document without
    /// attaching it.
    #[pyo3(signature = (key, *, signature_id=None, reference_uri=None, canonicalization_method=None, signature_method=None, digest_method=None, transforms=None))]
    #[allow(clippy::too_many_arguments)]
    fn sign<'py>(
        &self,
        py: Python<'py>,
        key: PyRef<'py, Key>,
        signature_id: Option<String>,
        reference_uri: Option<String>,
        canonicalization_method: Option<String>,
        signature_method: Option<String>,
        digest_method: Option<String>,
        transforms: Option<Vec<String>>,
    ) -> PyResult<Bound<'py, PyDict>> {
        let opts = sign_options(
            signature_id,
            reference_uri,
            canonicalization_method,
            signature_method,
            digest_method,
            transforms,
        );
        let sig = signature::sign(&self.inner, &key.inner, &opts).map_err(sig_err)?;
        signature_to_py(py, &sig)
    }

    /// Signs this document and attaches the serialized `ds:Signature`
    /// to its root element.
    #[pyo3(signature = (key, *, signature_id=None, reference_uri=None, canonicalization_method=None, signature_method=None, digest_method=None, transforms=None))]
    #[allow(clippy::too_many_arguments)]
    fn sign_and_attach<'py>(
        &mut self,
        py: Python<'py>,
        key: PyRef<'py, Key>,
        signature_id: Option<String>,
        reference_uri: Option<String>,
        canonicalization_method: Option<String>,
        signature_method: Option<String>,
        digest_method: Option<String>,
        transforms: Option<Vec<String>>,
    ) -> PyResult<Bound<'py, PyDict>> {
        let opts = sign_options(
            signature_id,
            reference_uri,
            canonicalization_method,
            signature_method,
            digest_method,
            transforms,
        );
        let sig =
            signature::sign_and_attach(&mut self.inner, &key.inner, &opts).map_err(sig_err)?;
        signature_to_py(py, &sig)
    }

    /// Verifies every `ds:Signature` in this document. `key` is the
    /// verification key; when omitted it is taken from `ds:KeyInfo`.
    #[pyo3(signature = (key=None))]
    fn verify_signature<'py>(
        &self,
        py: Python<'py>,
        key: Option<PyRef<'py, Key>>,
    ) -> PyResult<Bound<'py, PyDict>> {
        let result =
            signature::verify(&self.inner, key.as_ref().map(|k| &k.inner)).map_err(sig_err)?;
        verification_to_py(py, &result)
    }
}

/// Parses XML under the safe default policy (DOCTYPE rejected).
/// With `recover=true`, malformed input recovers with diagnostics.
#[pyfunction]
#[pyo3(signature = (xml, *, allow_doctype=false, max_entity_expansion=None, max_depth=None, recover=false))]
fn parse(
    py: Python<'_>,
    xml: &Bound<'_, PyAny>,
    allow_doctype: bool,
    max_entity_expansion: Option<usize>,
    max_depth: Option<usize>,
    recover: bool,
) -> PyResult<Document> {
    Document::parse(
        py,
        xml,
        allow_doctype,
        max_entity_expansion,
        max_depth,
        recover,
    )
}

/// Parses XML in recover mode and returns the recovered document with
/// diagnostics (`Document.parse_diagnostics()`).
#[pyfunction]
#[pyo3(signature = (xml, *, allow_doctype=false, max_entity_expansion=None, max_depth=None))]
fn parse_recover(
    py: Python<'_>,
    xml: &Bound<'_, PyAny>,
    allow_doctype: bool,
    max_entity_expansion: Option<usize>,
    max_depth: Option<usize>,
) -> PyResult<Document> {
    Document::parse(
        py,
        xml,
        allow_doctype,
        max_entity_expansion,
        max_depth,
        true,
    )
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

// -- HTML face ---------------------------------------------------------

fn html_mode(mode: &str) -> PyResult<HtmlParseMode> {
    match mode {
        "whatwg" => Ok(HtmlParseMode::Whatwg),
        "html4" => Ok(HtmlParseMode::Html4),
        other => Err(PyValueError::new_err(format!(
            "unknown HTML parse mode {other:?} (expected \"whatwg\" or \"html4\")"
        ))),
    }
}

/// Serializes one element subtree through the HTML face: the subtree
/// XML (short empty elements, so void elements stay single) is reparsed
/// as an HTML fragment and written back with the HTML method (void
/// elements unclosed, raw text preserved).
fn html_node_xml(doc: &RsDocument, node: &Node) -> PyResult<String> {
    let xml = doc
        .to_xml_node_with(
            node.id,
            &SerializeOptions {
                expand_empty: false,
                ..SerializeOptions::default()
            },
        )
        .map_err(doc_err)?;
    let fragment = RsDocument::parse_html_fragment_with(xml.as_bytes(), "div").map_err(doc_err)?;
    fragment.to_html().map_err(doc_err)
}

/// Parses HTML through the moxml HTML face (WHATWG lane by default;
/// `mode="html4"` selects the libxml2/Nokogiri lane).
#[pyfunction]
#[pyo3(name = "parse_html", signature = (html, *, mode="whatwg"))]
fn py_parse_html(html: &Bound<'_, PyAny>, mode: &str) -> PyResult<Document> {
    Document::parse_html(html, mode)
}

/// Serializes a Document with the HTML method (void elements unclosed,
/// raw `script`/`style` text, no XML declaration). For a subtree, call
/// `doc.to_html(node)`.
#[pyfunction]
#[pyo3(name = "to_html", signature = (doc, *, indent=None, xhtml=false))]
fn py_to_html(doc: &Bound<'_, PyAny>, indent: Option<usize>, xhtml: bool) -> PyResult<String> {
    let document = doc.cast::<Document>().map_err(|_| {
        PyTypeError::new_err(
            "to_html expects a moxml.Document; serialize a node with doc.to_html(node)",
        )
    })?;
    let borrowed = document.borrow();
    borrowed
        .inner
        .to_html_with(&HtmlSerializeOptions { indent, xhtml })
        .map_err(doc_err)
}

// -- XPath / CSS -------------------------------------------------------

/// One node in an XPath node-set result. `node` is the arena handle
/// for element/text/comment nodes; attribute and namespace nodes are
/// synthetic (`node=None`, `owner` = the owning element). `name` and
/// `value` carry the node's name (when it has one) and string value.
#[pyclass(name = "XPathNode")]
#[derive(Clone)]
pub struct XPathNode {
    #[pyo3(get)]
    kind: String,
    #[pyo3(get)]
    node: Option<Node>,
    #[pyo3(get)]
    owner: Option<Node>,
    #[pyo3(get)]
    name: Option<String>,
    #[pyo3(get)]
    value: Option<String>,
}

#[pymethods]
impl XPathNode {
    fn __repr__(&self) -> String {
        match (&self.name, &self.value) {
            (Some(name), Some(value)) => {
                format!("<moxml.XPathNode {} {name}={value:?}>", self.kind)
            }
            (Some(name), None) => format!("<moxml.XPathNode {} {name}>", self.kind),
            _ => format!("<moxml.XPathNode {}>", self.kind),
        }
    }
}

/// An XPath 1.0 evaluation result, mirroring the moxml-rs `XPathValue`
/// model: a node set, boolean, number or string. `kind` names the
/// result type; `value` returns the Python value; `bool_value()`,
/// `number_value()` and `string_value()` apply the XPath 1.0
/// conversions.
#[pyclass(name = "XPathResult")]
pub struct XPathResult {
    kind: &'static str,
    nodes: Vec<Py<XPathNode>>,
    boolean: Option<bool>,
    number: Option<f64>,
    string: Option<String>,
    bool_value: bool,
    number_value: f64,
    string_value: String,
}

#[pymethods]
impl XPathResult {
    /// The result type: "nodeset", "boolean", "number" or "string".
    #[getter]
    fn kind(&self) -> &'static str {
        self.kind
    }

    /// The node set entries (empty for scalar results).
    #[getter]
    fn nodes<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyList>> {
        let list = PyList::empty(py);
        for node in &self.nodes {
            list.append(node.clone_ref(py))?;
        }
        Ok(list)
    }

    /// The boolean value (None unless `kind == "boolean"`).
    #[getter]
    fn boolean(&self) -> Option<bool> {
        self.boolean
    }

    /// The number value (None unless `kind == "number"`).
    #[getter]
    fn number(&self) -> Option<f64> {
        self.number
    }

    /// The string value (None unless `kind == "string"`).
    #[getter]
    fn string(&self) -> Option<String> {
        self.string.clone()
    }

    /// The result as a native Python value: a list of `XPathNode`, a
    /// bool, a float, or a str.
    #[getter]
    fn value<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        match self.kind {
            "nodeset" => Ok(self.nodes(py)?.into_any()),
            "boolean" => Ok(PyBool::new(py, self.boolean.unwrap_or(false))
                .to_owned()
                .into_any()),
            "number" => Ok(PyFloat::new(py, self.number.unwrap_or(f64::NAN)).into_any()),
            _ => Ok(PyString::new(py, self.string.as_deref().unwrap_or("")).into_any()),
        }
    }

    /// Whether this result is a node set.
    fn is_nodeset(&self) -> bool {
        self.kind == "nodeset"
    }

    /// XPath 1.0 boolean conversion.
    fn bool_value(&self) -> bool {
        self.bool_value
    }

    /// XPath 1.0 number conversion.
    fn number_value(&self) -> f64 {
        self.number_value
    }

    /// XPath 1.0 string conversion.
    fn string_value(&self) -> String {
        self.string_value.clone()
    }

    fn __bool__(&self) -> bool {
        self.bool_value
    }

    fn __len__(&self) -> PyResult<usize> {
        if self.kind == "nodeset" {
            Ok(self.nodes.len())
        } else {
            Err(PyTypeError::new_err(format!(
                "scalar XPathResult ({}) has no length",
                self.kind
            )))
        }
    }

    fn __iter__<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyIterator>> {
        if self.kind != "nodeset" {
            return Err(PyTypeError::new_err(format!(
                "scalar XPathResult ({}) is not iterable; use .value",
                self.kind
            )));
        }
        let list = self.nodes(py)?;
        PyIterator::from_object(&list)
    }

    fn __repr__(&self) -> String {
        match self.kind {
            "nodeset" => format!("<moxml.XPathResult nodeset len={}>", self.nodes.len()),
            "boolean" => format!("<moxml.XPathResult boolean {}>", self.bool_value),
            "number" => format!("<moxml.XPathResult number {}>", self.number_value),
            _ => format!("<moxml.XPathResult string {:?}>", self.string_value),
        }
    }
}

fn xpath_node_kind(kind: XPathNodeKind) -> &'static str {
    match kind {
        XPathNodeKind::Element => "element",
        XPathNodeKind::Attribute => "attribute",
        XPathNodeKind::Text => "text",
        XPathNodeKind::Namespace => "namespace",
        XPathNodeKind::Other => "other",
    }
}

fn xpath_result_to_py(py: Python<'_>, value: XPathValue) -> PyResult<Py<XPathResult>> {
    let bool_value = value.to_bool();
    let number_value = value.to_number();
    let string_value = value.to_string_value();
    match value {
        XPathValue::NodeSet(nodes) => {
            let mut items = Vec::with_capacity(nodes.len());
            for node in &nodes {
                items.push(Py::new(
                    py,
                    XPathNode {
                        kind: xpath_node_kind(node.kind).to_string(),
                        node: node.node.map(|id| Node { id }),
                        owner: node.owner.map(|id| Node { id }),
                        name: node.name.clone(),
                        value: node.value.clone(),
                    },
                )?);
            }
            Py::new(
                py,
                XPathResult {
                    kind: "nodeset",
                    nodes: items,
                    boolean: None,
                    number: None,
                    string: None,
                    bool_value,
                    number_value,
                    string_value,
                },
            )
        }
        XPathValue::Boolean(b) => Py::new(
            py,
            XPathResult {
                kind: "boolean",
                nodes: Vec::new(),
                boolean: Some(b),
                number: None,
                string: None,
                bool_value,
                number_value,
                string_value,
            },
        ),
        XPathValue::Number(n) => Py::new(
            py,
            XPathResult {
                kind: "number",
                nodes: Vec::new(),
                boolean: None,
                number: Some(n),
                string: None,
                bool_value,
                number_value,
                string_value,
            },
        ),
        XPathValue::String(s) => Py::new(
            py,
            XPathResult {
                kind: "string",
                nodes: Vec::new(),
                boolean: None,
                number: None,
                string: Some(s),
                bool_value,
                number_value,
                string_value,
            },
        ),
    }
}

fn eval_xpath(
    py: Python<'_>,
    doc: &RsDocument,
    context: Option<NodeId>,
    expression: &str,
    namespaces: Option<&Bound<'_, PyDict>>,
    variables: Option<&Bound<'_, PyDict>>,
    functions: Option<&Bound<'_, PyAny>>,
) -> PyResult<Py<XPathResult>> {
    let ns = namespaces_map(namespaces)?;
    let vars = variables_map(variables)?;
    let functions = parse_extension_functions(py, functions)?;
    let value = xpath::evaluate_with_functions(doc, context, expression, &ns, &vars, &functions)
        .map_err(doc_err)?;
    xpath_result_to_py(py, value)
}

/// Evaluates an XPath 1.0 expression against XML (`str`/`bytes`, parsed
/// under the safe default policy) or a `Document`.
#[pyfunction]
#[pyo3(name = "xpath", signature = (xml, expression, *, namespaces=None, variables=None, functions=None, allow_doctype=false, max_entity_expansion=None, max_depth=None))]
#[allow(clippy::too_many_arguments)]
fn py_xpath<'py>(
    py: Python<'py>,
    xml: &Bound<'py, PyAny>,
    expression: &str,
    namespaces: Option<&Bound<'py, PyDict>>,
    variables: Option<&Bound<'py, PyDict>>,
    functions: Option<&Bound<'py, PyAny>>,
    allow_doctype: bool,
    max_entity_expansion: Option<usize>,
    max_depth: Option<usize>,
) -> PyResult<Py<XPathResult>> {
    let p = policy(allow_doctype, max_entity_expansion, max_depth);
    with_document(py, xml, &p, |doc| {
        eval_xpath(py, doc, None, expression, namespaces, variables, functions)
    })
}

/// Translates a CSS selector to an XPath 1.0 union expression.
#[pyfunction]
#[pyo3(name = "css_to_xpath", signature = (selector, *, absolute=true))]
fn py_css_to_xpath(selector: &str, absolute: bool) -> PyResult<String> {
    css::to_xpath(selector, absolute).map_err(doc_err)
}

// -- XSD face ----------------------------------------------------------

fn validation_errors_to_py<'py>(
    py: Python<'py>,
    errors: &[xsd::ValidationError],
) -> PyResult<Bound<'py, PyList>> {
    let items = PyList::empty(py);
    for error in errors {
        let entry = PyDict::new(py);
        entry.set_item("message", &error.message)?;
        entry.set_item("line", error.line)?;
        entry.set_item("column", error.column)?;
        entry.set_item("path", error.path.as_deref())?;
        items.append(entry)?;
    }
    Ok(items)
}

/// A compiled XSD schema (moxml-rs `xsd::Schema`). `validate` returns
/// structured findings as dicts `{"message", "line", "column", "path"}`
/// (an empty list means valid).
#[pyclass(name = "XsdSchema")]
pub struct XsdSchema {
    inner: xsd::Schema,
}

#[pymethods]
impl XsdSchema {
    /// Compiles an XSD schema source; raises ValueError when the
    /// schema is malformed or its root is not `xs:schema`.
    #[new]
    fn new(xsd: &str) -> PyResult<Self> {
        xsd::Schema::compile(xsd)
            .map(|inner| XsdSchema { inner })
            .map_err(doc_err)
    }

    /// Compiles an XSD schema from a file path (relative imports and
    /// includes resolve against the file's directory).
    #[staticmethod]
    fn from_file(path: &str) -> PyResult<Self> {
        xsd::Schema::from_file(path)
            .map(|inner| XsdSchema { inner })
            .map_err(doc_err)
    }

    /// Compiles a schema set: every listed file's declarations merge
    /// into one schema (cross-document imports resolve across the set).
    #[staticmethod]
    fn from_set(paths: Vec<String>) -> PyResult<Self> {
        xsd::Schema::compile_set(&paths)
            .map(|inner| XsdSchema { inner })
            .map_err(doc_err)
    }

    /// Validates a `Document` or XML source (parsed under the safe
    /// default policy; kwargs open the policy) against this schema.
    #[pyo3(signature = (xml, *, allow_doctype=false, max_entity_expansion=None, max_depth=None))]
    fn validate<'py>(
        &self,
        py: Python<'py>,
        xml: &Bound<'py, PyAny>,
        allow_doctype: bool,
        max_entity_expansion: Option<usize>,
        max_depth: Option<usize>,
    ) -> PyResult<Bound<'py, PyList>> {
        let p = policy(allow_doctype, max_entity_expansion, max_depth);
        with_document(py, xml, &p, |doc| {
            let errors = self.inner.validate(doc);
            validation_errors_to_py(py, &errors)
        })
    }

    /// Whether the document is valid against this schema.
    #[pyo3(signature = (xml, *, allow_doctype=false, max_entity_expansion=None, max_depth=None))]
    fn valid(
        &self,
        py: Python<'_>,
        xml: &Bound<'_, PyAny>,
        allow_doctype: bool,
        max_entity_expansion: Option<usize>,
        max_depth: Option<usize>,
    ) -> PyResult<bool> {
        let p = policy(allow_doctype, max_entity_expansion, max_depth);
        with_document(py, xml, &p, |doc| Ok(self.inner.is_valid(doc)))
    }

    /// Number of schema component declarations indexed.
    #[getter]
    fn declarations(&self) -> usize {
        self.inner.declarations()
    }

    /// The XSD version the schema source declares.
    #[getter]
    fn version(&self) -> String {
        self.inner.version().to_string()
    }

    /// Validates a lexical value against a named simple type.
    fn simple_valid(&self, type_name: &str, value: &str) -> bool {
        self.inner.simple_valid(type_name, value)
    }

    /// Local names of the globally declared elements, sorted.
    fn root_elements(&self) -> Vec<String> {
        self.inner.root_elements()
    }

    /// The schema's `targetNamespace`, when declared.
    #[getter]
    fn target_namespace(&self) -> Option<String> {
        self.inner.target_namespace().map(str::to_string)
    }

    /// Completion/hover description of an element declaration as a
    /// dict `{"name", "namespace", "type_name", "documentation",
    /// "children", "attributes", "enumerations"}`, or None when no
    /// declaration matches `local`.
    fn element_info<'py>(
        &self,
        py: Python<'py>,
        local: &str,
    ) -> PyResult<Option<Bound<'py, PyDict>>> {
        self.inner
            .element_info(local)
            .map(|info| xsd_element_info_to_py(py, &info))
            .transpose()
    }

    /// The rich element model for the first declaration matching
    /// `local`: `{"element", "content", "any_attribute", "nillable",
    /// "abstract"}` with the ordered content-model particle tree, or
    /// None when no declaration matches.
    fn element_model<'py>(
        &self,
        py: Python<'py>,
        local: &str,
    ) -> PyResult<Option<Bound<'py, PyDict>>> {
        self.inner
            .element_model(local)
            .map(|model| xsd_element_model_to_py(py, &model))
            .transpose()
    }

    /// The rich element model following a path of element names from a
    /// global declaration (`["invoice", "line"]`).
    fn element_model_at_path<'py>(
        &self,
        py: Python<'py>,
        path: Vec<String>,
    ) -> PyResult<Option<Bound<'py, PyDict>>> {
        self.inner
            .element_model_at_path(&path)
            .map(|model| xsd_element_model_to_py(py, &model))
            .transpose()
    }

    /// Enumeration facet values declared by the named simple type (a
    /// schema simple type or `xs:NAME` builtin).
    fn enumerations(&self, type_name: &str) -> Vec<String> {
        self.inner.enumerations(type_name)
    }
}

fn xsd_attribute_info_to_py<'py>(
    py: Python<'py>,
    attribute: &xsd::AttributeInfo,
) -> PyResult<Bound<'py, PyDict>> {
    let entry = PyDict::new(py);
    entry.set_item("name", &attribute.name)?;
    entry.set_item("namespace", attribute.namespace.as_deref())?;
    entry.set_item("required", attribute.required)?;
    entry.set_item("type_name", attribute.type_name.as_deref())?;
    entry.set_item("documentation", attribute.documentation.as_deref())?;
    entry.set_item("enumerations", &attribute.enumerations)?;
    Ok(entry)
}

fn xsd_element_info_to_py<'py>(
    py: Python<'py>,
    info: &xsd::ElementInfo,
) -> PyResult<Bound<'py, PyDict>> {
    let entry = PyDict::new(py);
    entry.set_item("name", &info.name)?;
    entry.set_item("namespace", info.namespace.as_deref())?;
    entry.set_item("type_name", info.type_name.as_deref())?;
    entry.set_item("documentation", info.documentation.as_deref())?;
    entry.set_item("children", &info.children)?;
    let attributes = PyList::empty(py);
    for attribute in &info.attributes {
        attributes.append(xsd_attribute_info_to_py(py, attribute)?)?;
    }
    entry.set_item("attributes", attributes)?;
    entry.set_item("enumerations", &info.enumerations)?;
    Ok(entry)
}

fn xsd_particle_info_to_py<'py>(
    py: Python<'py>,
    particle: &xsd::ParticleInfo,
) -> PyResult<Bound<'py, PyDict>> {
    let entry = PyDict::new(py);
    entry.set_item("kind", &particle.kind)?;
    entry.set_item("name", particle.name.as_deref())?;
    entry.set_item("namespace", particle.namespace.as_deref())?;
    entry.set_item("type_name", particle.type_name.as_deref())?;
    entry.set_item("documentation", particle.documentation.as_deref())?;
    entry.set_item("min_occurs", particle.min_occurs)?;
    entry.set_item("max_occurs", particle.max_occurs)?;
    entry.set_item("process_contents", particle.process_contents.as_deref())?;
    let children = PyList::empty(py);
    for child in &particle.children {
        children.append(xsd_particle_info_to_py(py, child)?)?;
    }
    entry.set_item("children", children)?;
    Ok(entry)
}

fn xsd_element_model_to_py<'py>(
    py: Python<'py>,
    model: &xsd::ElementModel,
) -> PyResult<Bound<'py, PyDict>> {
    let entry = PyDict::new(py);
    entry.set_item("element", xsd_element_info_to_py(py, &model.element)?)?;
    match &model.content {
        Some(particle) => entry.set_item("content", xsd_particle_info_to_py(py, particle)?)?,
        None => entry.set_item("content", py.None())?,
    }
    match &model.any_attribute {
        Some(wildcard) => {
            let dict = PyDict::new(py);
            dict.set_item("process_contents", &wildcard.process_contents)?;
            entry.set_item("any_attribute", dict)?;
        }
        None => entry.set_item("any_attribute", py.None())?,
    }
    entry.set_item("nillable", model.nillable)?;
    entry.set_item("abstract", model.abstract_)?;
    Ok(entry)
}

fn with_xsd_schema<T>(
    schema: &Bound<'_, PyAny>,
    f: impl FnOnce(&xsd::Schema) -> PyResult<T>,
) -> PyResult<T> {
    if let Ok(compiled) = schema.cast::<XsdSchema>() {
        let borrowed = compiled.borrow();
        return f(&borrowed.inner);
    }
    let source: String = schema
        .extract()
        .map_err(|_| PyTypeError::new_err("schema must be a str or XsdSchema"))?;
    let compiled = xsd::Schema::compile(&source).map_err(doc_err)?;
    f(&compiled)
}

/// Compiles `schema` (XSD source or `XsdSchema`) and validates XML /
/// a Document; returns the structured findings list (empty = valid).
#[pyfunction]
#[pyo3(name = "xsd_validate", signature = (xml, schema, *, allow_doctype=false, max_entity_expansion=None, max_depth=None))]
fn py_xsd_validate<'py>(
    py: Python<'py>,
    xml: &Bound<'py, PyAny>,
    schema: &Bound<'py, PyAny>,
    allow_doctype: bool,
    max_entity_expansion: Option<usize>,
    max_depth: Option<usize>,
) -> PyResult<Bound<'py, PyList>> {
    let p = policy(allow_doctype, max_entity_expansion, max_depth);
    with_xsd_schema(schema, |compiled| {
        with_document(py, xml, &p, |doc| {
            let errors = compiled.validate(doc);
            validation_errors_to_py(py, &errors)
        })
    })
}

// -- RELAX NG face -----------------------------------------------------

fn relaxng_errors_to_py<'py>(
    py: Python<'py>,
    errors: &[relaxng::RelaxNgError],
) -> PyResult<Bound<'py, PyList>> {
    let items = PyList::empty(py);
    for error in errors {
        let entry = PyDict::new(py);
        entry.set_item("line", error.line)?;
        entry.set_item("column", error.column)?;
        entry.set_item("message", &error.message)?;
        entry.set_item("formatted", error.formatted())?;
        items.append(entry)?;
    }
    Ok(items)
}

/// A compiled RELAX NG schema (moxml-rs `relaxng::Schema`).
#[pyclass(name = "RelaxNgSchema", unsendable)]
pub struct RelaxNgSchema {
    inner: relaxng::Schema,
}

#[pymethods]
impl RelaxNgSchema {
    /// Compiles a RELAX NG schema (XML syntax).
    #[new]
    fn new(schema: &str) -> PyResult<Self> {
        relaxng::Schema::compile(schema)
            .map(|inner| RelaxNgSchema { inner })
            .map_err(doc_err)
    }

    /// Compiles a RELAX NG schema from a file path (relative includes
    /// resolve against the file's directory).
    #[staticmethod]
    fn from_file(path: &str) -> PyResult<Self> {
        relaxng::Schema::compile_file(path)
            .map(|inner| RelaxNgSchema { inner })
            .map_err(doc_err)
    }

    /// Validates a `Document` or XML source (parsed under the safe
    /// default policy) and returns findings as dicts
    /// `{"line", "column", "message", "formatted"}`.
    #[pyo3(signature = (xml, *, allow_doctype=false, max_entity_expansion=None, max_depth=None))]
    fn validate<'py>(
        &self,
        py: Python<'py>,
        xml: &Bound<'py, PyAny>,
        allow_doctype: bool,
        max_entity_expansion: Option<usize>,
        max_depth: Option<usize>,
    ) -> PyResult<Bound<'py, PyList>> {
        let p = policy(allow_doctype, max_entity_expansion, max_depth);
        with_document(py, xml, &p, |doc| {
            let errors = self.inner.validate_errors(doc).map_err(doc_err)?;
            relaxng_errors_to_py(py, &errors)
        })
    }

    /// Whether the document is valid against this schema.
    #[pyo3(signature = (xml, *, allow_doctype=false, max_entity_expansion=None, max_depth=None))]
    fn valid(
        &self,
        py: Python<'_>,
        xml: &Bound<'_, PyAny>,
        allow_doctype: bool,
        max_entity_expansion: Option<usize>,
        max_depth: Option<usize>,
    ) -> PyResult<bool> {
        let p = policy(allow_doctype, max_entity_expansion, max_depth);
        with_document(py, xml, &p, |doc| self.inner.valid(doc).map_err(doc_err))
    }
}

fn with_relaxng_schema<T>(
    schema: &Bound<'_, PyAny>,
    f: impl FnOnce(&relaxng::Schema) -> PyResult<T>,
) -> PyResult<T> {
    if let Ok(compiled) = schema.cast::<RelaxNgSchema>() {
        let borrowed = compiled.borrow();
        return f(&borrowed.inner);
    }
    let source: String = schema
        .extract()
        .map_err(|_| PyTypeError::new_err("schema must be a str or RelaxNgSchema"))?;
    let compiled = relaxng::Schema::compile(&source).map_err(doc_err)?;
    f(&compiled)
}

/// Compiles `schema` (RELAX NG source or `RelaxNgSchema`) and validates
/// XML / a Document; returns the structured findings list.
#[pyfunction]
#[pyo3(name = "relaxng_validate", signature = (xml, schema, *, allow_doctype=false, max_entity_expansion=None, max_depth=None))]
fn py_relaxng_validate<'py>(
    py: Python<'py>,
    xml: &Bound<'py, PyAny>,
    schema: &Bound<'py, PyAny>,
    allow_doctype: bool,
    max_entity_expansion: Option<usize>,
    max_depth: Option<usize>,
) -> PyResult<Bound<'py, PyList>> {
    let p = policy(allow_doctype, max_entity_expansion, max_depth);
    with_relaxng_schema(schema, |compiled| {
        with_document(py, xml, &p, |doc| {
            let errors = compiled.validate_errors(doc).map_err(doc_err)?;
            relaxng_errors_to_py(py, &errors)
        })
    })
}

// -- SAX / pull streaming ----------------------------------------------

fn sax_event_to_py<'py>(py: Python<'py>, event: &SaxEvent) -> PyResult<Bound<'py, PyDict>> {
    let entry = PyDict::new(py);
    match event {
        SaxEvent::StartDocument => entry.set_item("event", "start_document")?,
        SaxEvent::EndDocument => entry.set_item("event", "end_document")?,
        SaxEvent::StartElement {
            name,
            attributes,
            namespaces,
        } => {
            entry.set_item("event", "start_element")?;
            entry.set_item("name", name)?;
            let attrs = PyList::empty(py);
            for (attr_name, value) in attributes {
                let attr = PyDict::new(py);
                attr.set_item("name", attr_name)?;
                attr.set_item("value", value)?;
                attrs.append(attr)?;
            }
            entry.set_item("attributes", attrs)?;
            let ns = PyList::empty(py);
            for binding in namespaces {
                let decl = PyDict::new(py);
                decl.set_item("prefix", binding.prefix.as_deref())?;
                decl.set_item("uri", &binding.uri)?;
                ns.append(decl)?;
            }
            entry.set_item("namespaces", ns)?;
        }
        SaxEvent::EndElement(name) => {
            entry.set_item("event", "end_element")?;
            entry.set_item("name", name)?;
        }
        SaxEvent::Characters(text) => {
            entry.set_item("event", "characters")?;
            entry.set_item("text", text)?;
        }
        SaxEvent::CData(text) => {
            entry.set_item("event", "cdata")?;
            entry.set_item("text", text)?;
        }
        SaxEvent::Comment(text) => {
            entry.set_item("event", "comment")?;
            entry.set_item("text", text)?;
        }
        SaxEvent::ProcessingInstruction { target, data } => {
            entry.set_item("event", "pi")?;
            entry.set_item("target", target)?;
            entry.set_item("data", data)?;
        }
        SaxEvent::StartPrefixMapping { prefix, uri } => {
            entry.set_item("event", "start_prefix_mapping")?;
            entry.set_item("prefix", prefix)?;
            entry.set_item("uri", uri)?;
        }
        SaxEvent::EndPrefixMapping(prefix) => {
            entry.set_item("event", "end_prefix_mapping")?;
            entry.set_item("prefix", prefix)?;
        }
    }
    Ok(entry)
}

/// The complete SAX event stream for XML (or a Document serialized back
/// to XML). `str`/`bytes` input is first parsed under the safe default
/// policy, so DOCTYPE and the parser limits apply here as everywhere.
#[pyfunction]
#[pyo3(name = "sax_events", signature = (xml, *, allow_doctype=false, max_entity_expansion=None, max_depth=None))]
fn py_sax_events<'py>(
    py: Python<'py>,
    xml: &Bound<'py, PyAny>,
    allow_doctype: bool,
    max_entity_expansion: Option<usize>,
    max_depth: Option<usize>,
) -> PyResult<Bound<'py, PyList>> {
    let p = policy(allow_doctype, max_entity_expansion, max_depth);
    let bytes = if let Ok(doc) = xml.cast::<Document>() {
        doc.borrow().inner.to_xml().map_err(doc_err)?.into_bytes()
    } else {
        let source = xml_source_bytes(xml)?;
        RsDocument::parse_with(&source, &p).map_err(|e| parse_err(py, e, &source))?;
        source
    };
    let events = sax::parse_events(&bytes).map_err(doc_err)?;
    let items = PyList::empty(py);
    for event in &events {
        items.append(sax_event_to_py(py, event)?)?;
    }
    Ok(items)
}

/// Pull reader over an XML document (Nokogiri-shaped): `read()`
/// advances; the current node's `node_type`, `name`, `value`,
/// `node_depth`, `empty_element`, `attributes()` and `outer_xml()` are
/// read between advances. `str`/`bytes` input is parsed under the safe
/// default policy.
#[pyclass(name = "Reader")]
pub struct Reader {
    inner: RsReader,
}

#[pymethods]
impl Reader {
    #[classattr]
    const TYPE_ELEMENT: u8 = reader::TYPE_ELEMENT;
    #[classattr]
    const TYPE_TEXT: u8 = reader::TYPE_TEXT;
    #[classattr]
    const TYPE_END_ELEMENT: u8 = reader::TYPE_END_ELEMENT;

    #[new]
    #[pyo3(signature = (xml, *, allow_doctype=false, max_entity_expansion=None, max_depth=None))]
    fn new(
        py: Python<'_>,
        xml: &Bound<'_, PyAny>,
        allow_doctype: bool,
        max_entity_expansion: Option<usize>,
        max_depth: Option<usize>,
    ) -> PyResult<Reader> {
        if let Ok(doc) = xml.cast::<Document>() {
            let inner = doc.borrow().inner.reader().map_err(doc_err)?;
            return Ok(Reader { inner });
        }
        let p = policy(allow_doctype, max_entity_expansion, max_depth);
        let bytes = xml_source_bytes(xml)?;
        let doc = RsDocument::parse_with(&bytes, &p).map_err(|e| parse_err(py, e, &bytes))?;
        RsReader::from_document(doc)
            .map(|inner| Reader { inner })
            .map_err(doc_err)
    }

    /// Advances to the next node; False at end of stream.
    fn read(&mut self) -> bool {
        self.inner.read()
    }

    fn is_done(&self) -> bool {
        self.inner.is_done()
    }

    #[getter]
    fn node_type(&self) -> Option<u8> {
        self.inner.node_type()
    }

    #[getter]
    fn name(&self) -> Option<String> {
        self.inner.name().map(str::to_string)
    }

    #[getter]
    fn value(&self) -> Option<String> {
        self.inner.value().map(str::to_string)
    }

    #[getter]
    fn node_depth(&self) -> usize {
        self.inner.node_depth()
    }

    #[getter]
    fn empty_element(&self) -> bool {
        self.inner.empty_element()
    }

    fn element(&self) -> bool {
        self.inner.element()
    }

    fn end_element(&self) -> bool {
        self.inner.end_element()
    }

    fn text(&self) -> bool {
        self.inner.text()
    }

    /// The current element's attributes as `(qualified name, value)`.
    fn attribute_pairs(&self) -> Vec<(String, String)> {
        self.inner.attribute_pairs()
    }

    /// The current element's attributes as dicts `{"name", "value"}`.
    fn attributes<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyList>> {
        let items = PyList::empty(py);
        for (name, value) in self.inner.attribute_pairs() {
            let entry = PyDict::new(py);
            entry.set_item("name", name)?;
            entry.set_item("value", value)?;
            items.append(entry)?;
        }
        Ok(items)
    }

    /// Current element attribute by qualified name (local-name fallback).
    fn attribute(&self, name: &str) -> Option<String> {
        self.inner.attribute(name)
    }

    /// Serialized subtree of the current element, or None.
    fn outer_xml(&self) -> Option<String> {
        self.inner.outer_xml()
    }
}

/// Iterator over completed elements: `mode="top_level"` yields the
/// root's children; `mode="full_document"` yields every element in
/// completion (post-order) order. Each entry is a dict
/// `{"name", "qname", "depth", "outer_xml", "node"}` (depth counts the
/// root as 0).
#[pyclass(name = "IterParse")]
pub struct IterParse {
    doc: RsDocument,
    items: Vec<(NodeId, usize)>,
    index: usize,
    mode: &'static str,
}

impl IterParse {
    fn from_document(doc: RsDocument, mode: &str) -> PyResult<IterParse> {
        let iter_mode = match mode {
            "top_level" => IterparseMode::TopLevel,
            "full_document" => IterparseMode::FullDocument,
            other => {
                return Err(PyValueError::new_err(format!(
                    "unknown iterparse mode {other:?} (expected \"top_level\" or \"full_document\")"
                )))
            }
        };
        let root = doc.root();
        let mut ids = Vec::new();
        match iter_mode {
            IterparseMode::TopLevel => {
                ids = doc.child_elements(root).map_err(doc_err)?;
            }
            IterparseMode::FullDocument => {
                let mut stack = vec![(root, false)];
                while let Some((node, expanded)) = stack.pop() {
                    if expanded {
                        ids.push(node);
                        continue;
                    }
                    stack.push((node, true));
                    let children = doc.child_elements(node).map_err(doc_err)?;
                    for child in children.into_iter().rev() {
                        stack.push((child, false));
                    }
                }
            }
        }
        let mut items = Vec::with_capacity(ids.len());
        for id in ids {
            let depth = doc.ancestors(id).map_err(doc_err)?.len();
            items.push((id, depth));
        }
        Ok(IterParse {
            doc,
            items,
            index: 0,
            mode: match iter_mode {
                IterparseMode::TopLevel => "top_level",
                IterparseMode::FullDocument => "full_document",
            },
        })
    }
}

#[pymethods]
impl IterParse {
    #[getter]
    fn mode(&self) -> &'static str {
        self.mode
    }

    fn __iter__(slf: PyRef<'_, Self>) -> PyRef<'_, Self> {
        slf
    }

    fn __next__<'py>(&mut self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        if self.index >= self.items.len() {
            return Err(PyStopIteration::new_err(()));
        }
        let (id, depth) = self.items[self.index];
        self.index += 1;
        let name = self.doc.name(id).map_err(doc_err)?;
        let entry = PyDict::new(py);
        entry.set_item("name", &name.local)?;
        entry.set_item("qname", name.qualified())?;
        entry.set_item("depth", depth)?;
        entry.set_item("outer_xml", self.doc.to_xml_node(id).map_err(doc_err)?)?;
        entry.set_item("node", Py::new(py, Node { id })?)?;
        Ok(entry.into_any())
    }
}

/// Streams completed elements from XML (`str`/`bytes`, parsed under the
/// safe default policy) or a `Document`.
#[pyfunction]
#[pyo3(name = "iterparse", signature = (xml, *, mode="top_level", allow_doctype=false, max_entity_expansion=None, max_depth=None))]
fn py_iterparse(
    py: Python<'_>,
    xml: &Bound<'_, PyAny>,
    mode: &str,
    allow_doctype: bool,
    max_entity_expansion: Option<usize>,
    max_depth: Option<usize>,
) -> PyResult<IterParse> {
    let p = policy(allow_doctype, max_entity_expansion, max_depth);
    let doc = owned_document(py, xml, &p)?;
    IterParse::from_document(doc, mode)
}

// -- XML Signature -----------------------------------------------------

/// A signing or verification key (HMAC secret, or PEM-encoded RSA,
/// ECDSA or DSA key material).
#[pyclass(name = "Key")]
pub struct Key {
    inner: RsKey,
}

#[pymethods]
impl Key {
    /// An HMAC shared secret (`str` or `bytes`).
    #[staticmethod]
    fn hmac(secret: &Bound<'_, PyAny>) -> PyResult<Key> {
        let bytes = if let Ok(s) = secret.cast::<PyString>() {
            s.to_str()?.as_bytes().to_vec()
        } else if let Ok(b) = secret.cast::<PyBytes>() {
            b.as_bytes().to_vec()
        } else {
            return Err(PyTypeError::new_err("secret must be str or bytes"));
        };
        Ok(Key {
            inner: RsKey::hmac(bytes),
        })
    }

    /// Parses a PEM-encoded RSA, ECDSA or DSA key (private or public).
    #[staticmethod]
    fn from_pem(pem: &str) -> PyResult<Key> {
        RsKey::from_pem(pem)
            .map(|inner| Key { inner })
            .map_err(sig_err)
    }
}

fn sign_options(
    signature_id: Option<String>,
    reference_uri: Option<String>,
    canonicalization_method: Option<String>,
    signature_method: Option<String>,
    digest_method: Option<String>,
    transforms: Option<Vec<String>>,
) -> SignOptions {
    let mut opts = SignOptions::default();
    if let Some(v) = signature_id {
        opts.signature_id = Some(v);
    }
    if let Some(v) = reference_uri {
        opts.reference_uri = Some(v);
    }
    if let Some(v) = canonicalization_method {
        opts.canonicalization_method = v;
    }
    if let Some(v) = signature_method {
        opts.signature_method = v;
    }
    if let Some(v) = digest_method {
        opts.digest_method = v;
    }
    if let Some(v) = transforms {
        opts.transforms = v;
    }
    opts
}

fn signature_to_py<'py>(
    py: Python<'py>,
    sig: &signature::Signature,
) -> PyResult<Bound<'py, PyDict>> {
    let out = PyDict::new(py);
    out.set_item("id", sig.id.as_deref())?;
    let signed_info = sig.signed_info.as_ref();
    out.set_item(
        "canonicalization_method",
        signed_info
            .and_then(|si| si.canonicalization_method.as_ref())
            .map(|m| m.algorithm.as_str()),
    )?;
    out.set_item(
        "signature_method",
        signed_info
            .and_then(|si| si.signature_method.as_ref())
            .map(|m| m.algorithm.as_str()),
    )?;
    let references = PyList::empty(py);
    if let Some(si) = signed_info {
        for reference in &si.references {
            let entry = PyDict::new(py);
            entry.set_item("id", reference.id.as_deref())?;
            entry.set_item("uri", reference.uri.as_deref())?;
            entry.set_item(
                "digest_method",
                reference
                    .digest_method
                    .as_ref()
                    .map(|m| m.algorithm.as_str()),
            )?;
            entry.set_item("digest_value", &reference.digest_value)?;
            let transforms = PyList::empty(py);
            if let Some(ts) = &reference.transforms {
                for transform in &ts.transforms {
                    transforms.append(&transform.algorithm)?;
                }
            }
            entry.set_item("transforms", transforms)?;
            references.append(entry)?;
        }
    }
    out.set_item("references", references)?;
    match sig
        .signature_value
        .as_ref()
        .and_then(|value| value.value.as_ref())
    {
        Some(bytes) => out.set_item("signature_value", PyBytes::new(py, bytes))?,
        None => out.set_item("signature_value", py.None())?,
    }
    Ok(out)
}

fn verification_to_py<'py>(
    py: Python<'py>,
    result: &VerificationResult,
) -> PyResult<Bound<'py, PyDict>> {
    let out = PyDict::new(py);
    out.set_item("valid", result.is_valid())?;
    out.set_item("signature_count", result.signature_count())?;
    let signatures = PyList::empty(py);
    for single in &result.results {
        let entry = PyDict::new(py);
        entry.set_item("id", single.signature_id.as_deref())?;
        entry.set_item("valid", single.is_valid())?;
        entry.set_item("signature_valid", single.signature_valid)?;
        entry.set_item("error", single.error.as_ref().map(|e| e.to_string()))?;
        let references = PyList::empty(py);
        for reference in &single.references {
            let entry = PyDict::new(py);
            entry.set_item("uri", reference.uri.as_deref())?;
            entry.set_item("digest_method", &reference.digest_method)?;
            entry.set_item("expected", &reference.expected)?;
            entry.set_item("computed", &reference.computed)?;
            entry.set_item("valid", reference.is_valid())?;
            references.append(entry)?;
        }
        entry.set_item("references", references)?;
        signatures.append(entry)?;
    }
    out.set_item("signatures", signatures)?;
    Ok(out)
}

/// Verifies every `ds:Signature` in XML (`str`/`bytes`, parsed under
/// the safe default policy) or a `Document`. Returns a structured
/// dict: `{"valid", "signature_count", "signatures": [{"id",
/// "valid", "signature_valid", "error", "references": [{"uri",
/// "digest_method", "expected", "computed", "valid"}]}]}`. `key` is the
/// verification key; when omitted it is taken from `ds:KeyInfo`.
#[pyfunction]
#[pyo3(name = "verify_signature", signature = (xml, key=None, *, allow_doctype=false, max_entity_expansion=None, max_depth=None))]
fn py_verify_signature<'py>(
    py: Python<'py>,
    xml: &Bound<'py, PyAny>,
    key: Option<PyRef<'py, Key>>,
    allow_doctype: bool,
    max_entity_expansion: Option<usize>,
    max_depth: Option<usize>,
) -> PyResult<Bound<'py, PyDict>> {
    let p = policy(allow_doctype, max_entity_expansion, max_depth);
    with_document(py, xml, &p, |doc| {
        let result = signature::verify(doc, key.as_ref().map(|k| &k.inner)).map_err(sig_err)?;
        verification_to_py(py, &result)
    })
}

/// Signs XML (`str`/`bytes`, parsed under the safe default policy) or a
/// `Document` and returns serialized XML. With `attach=True` (default)
/// the enveloped `ds:Signature` is attached to the root and the signed
/// document is returned; with `attach=False` the standalone
/// `ds:Signature` element is returned. Defaults follow moxml-rs
/// (exclusive C14N, RSA-SHA256, SHA-256 digest, enveloped-signature
/// transform); HMAC and other methods are selected by URI.
#[pyfunction]
#[pyo3(name = "sign_xml", signature = (xml, key, *, attach=true, signature_id=None, reference_uri=None, canonicalization_method=None, signature_method=None, digest_method=None, transforms=None, allow_doctype=false, max_entity_expansion=None, max_depth=None))]
#[allow(clippy::too_many_arguments)]
fn py_sign_xml(
    py: Python<'_>,
    xml: &Bound<'_, PyAny>,
    key: PyRef<'_, Key>,
    attach: bool,
    signature_id: Option<String>,
    reference_uri: Option<String>,
    canonicalization_method: Option<String>,
    signature_method: Option<String>,
    digest_method: Option<String>,
    transforms: Option<Vec<String>>,
    allow_doctype: bool,
    max_entity_expansion: Option<usize>,
    max_depth: Option<usize>,
) -> PyResult<String> {
    let p = policy(allow_doctype, max_entity_expansion, max_depth);
    let opts = sign_options(
        signature_id,
        reference_uri,
        canonicalization_method,
        signature_method,
        digest_method,
        transforms,
    );
    let mut doc = owned_document(py, xml, &p)?;
    if attach {
        signature::sign_and_attach(&mut doc, &key.inner, &opts).map_err(sig_err)?;
        doc.to_xml().map_err(doc_err)
    } else {
        let sig = signature::sign(&doc, &key.inner, &opts).map_err(sig_err)?;
        let sig_doc = signature::serialize_signature(&sig).map_err(sig_err)?;
        sig_doc.to_xml().map_err(doc_err)
    }
}

// -- ISO Schematron face ------------------------------------------------

fn schematron_finding_to_py<'py>(
    py: Python<'py>,
    finding: &SchemaFinding,
    source: Option<&[u8]>,
) -> PyResult<Bound<'py, PyDict>> {
    let entry = PyDict::new(py);
    entry.set_item(
        "kind",
        match finding.kind {
            FindingKind::Assert => "assert",
            FindingKind::Report => "report",
        },
    )?;
    entry.set_item("pattern_id", finding.pattern_id.as_deref())?;
    entry.set_item("pattern_title", finding.pattern_title.as_deref())?;
    entry.set_item("rule_id", finding.rule_id.as_deref())?;
    entry.set_item("rule_context", &finding.rule_context)?;
    entry.set_item("assertion_id", finding.assertion_id.as_deref())?;
    entry.set_item("role", finding.role.as_deref())?;
    entry.set_item("flag", finding.flag.as_deref())?;
    entry.set_item("test", &finding.test)?;
    entry.set_item("message", &finding.message)?;
    entry.set_item("path", &finding.location.path)?;
    entry.set_item(
        "span",
        finding
            .location
            .span
            .as_ref()
            .map(|range| (range.start, range.end)),
    )?;
    let (line, column) = match (
        finding.location.line,
        finding.location.column,
        source,
        finding.location.span.as_ref(),
    ) {
        (Some(line), Some(column), _, _) => (Some(line), Some(column)),
        (_, _, Some(bytes), Some(span)) => {
            let (line, column) = line_column(bytes, span.start);
            (Some(line), Some(column))
        }
        _ => (None, None),
    };
    entry.set_item("line", line)?;
    entry.set_item("column", column)?;
    Ok(entry)
}

fn schematron_findings_to_py<'py>(
    py: Python<'py>,
    findings: &[SchemaFinding],
    source: Option<&[u8]>,
) -> PyResult<Bound<'py, PyList>> {
    let items = PyList::empty(py);
    for finding in findings {
        items.append(schematron_finding_to_py(py, finding, source)?)?;
    }
    Ok(items)
}

fn schematron_summary_to_py<'py>(
    py: Python<'py>,
    summary: &ValidationSummary,
) -> PyResult<Bound<'py, PyDict>> {
    let entry = PyDict::new(py);
    entry.set_item("valid", summary.valid)?;
    entry.set_item("failed_assertions", summary.failed_assertions)?;
    entry.set_item("reports", summary.reports)?;
    entry.set_item("total", summary.total)?;
    Ok(entry)
}

/// A compiled ISO/IEC 19757-3 Schematron schema (moxml-rs
/// `schematron::SchematronSchema`).
#[pyclass(name = "SchematronSchema")]
pub struct SchematronSchema {
    inner: RsSchematronSchema,
}

impl SchematronSchema {
    fn evaluate(
        &self,
        py: Python<'_>,
        xml: &Bound<'_, PyAny>,
        phase: Option<String>,
        allow_doctype: bool,
        max_entity_expansion: Option<usize>,
        max_depth: Option<usize>,
    ) -> PyResult<(Vec<SchemaFinding>, Option<Vec<u8>>)> {
        let options = match phase {
            Some(phase) => SchematronOptions::with_phase(phase),
            None => SchematronOptions::new(),
        };
        if let Ok(doc) = xml.cast::<Document>() {
            let borrowed = doc.borrow();
            let findings = self
                .inner
                .validate_with_options(&borrowed.inner, &options)
                .map_err(doc_err)?;
            return Ok((findings, None));
        }
        let p = policy(allow_doctype, max_entity_expansion, max_depth);
        let bytes = xml_source_bytes(xml)?;
        let doc = RsDocument::parse_with(&bytes, &p).map_err(|e| parse_err(py, e, &bytes))?;
        let findings = self
            .inner
            .validate_with_options(&doc, &options)
            .map_err(doc_err)?;
        Ok((findings, Some(bytes)))
    }
}

#[pymethods]
impl SchematronSchema {
    /// Compiles a Schematron schema source.
    #[new]
    fn new(schema: &str) -> PyResult<Self> {
        RsSchematronSchema::parse(schema.as_bytes())
            .map(|inner| SchematronSchema { inner })
            .map_err(doc_err)
    }

    /// Compiles a Schematron schema from a file path (local
    /// `sch:include` / `sch:extends href` fragments resolve against the
    /// file's directory).
    #[staticmethod]
    fn from_file(path: &str) -> PyResult<Self> {
        RsSchematronSchema::parse_file(path)
            .map(|inner| SchematronSchema { inner })
            .map_err(doc_err)
    }

    /// Validates a `Document` or XML source and returns the findings as
    /// dicts (empty = valid when no `assert` failed). `phase` selects an
    /// explicit `sch:phase` (default: the schema's `defaultPhase` or
    /// every pattern).
    #[pyo3(signature = (xml, *, phase=None, allow_doctype=false, max_entity_expansion=None, max_depth=None))]
    fn validate<'py>(
        &self,
        py: Python<'py>,
        xml: &Bound<'py, PyAny>,
        phase: Option<String>,
        allow_doctype: bool,
        max_entity_expansion: Option<usize>,
        max_depth: Option<usize>,
    ) -> PyResult<Bound<'py, PyList>> {
        let (findings, source) = self.evaluate(
            py,
            xml,
            phase,
            allow_doctype,
            max_entity_expansion,
            max_depth,
        )?;
        schematron_findings_to_py(py, &findings, source.as_deref())
    }

    /// Whether the document is valid (no failed `sch:assert`).
    #[pyo3(signature = (xml, *, phase=None, allow_doctype=false, max_entity_expansion=None, max_depth=None))]
    fn valid(
        &self,
        py: Python<'_>,
        xml: &Bound<'_, PyAny>,
        phase: Option<String>,
        allow_doctype: bool,
        max_entity_expansion: Option<usize>,
        max_depth: Option<usize>,
    ) -> PyResult<bool> {
        let (findings, _source) = self.evaluate(
            py,
            xml,
            phase,
            allow_doctype,
            max_entity_expansion,
            max_depth,
        )?;
        Ok(ValidationSummary::from_findings(&findings).valid)
    }

    /// Validates and returns the summary dict `{"valid",
    /// "failed_assertions", "reports", "total"}`.
    #[pyo3(signature = (xml, *, phase=None, allow_doctype=false, max_entity_expansion=None, max_depth=None))]
    fn check<'py>(
        &self,
        py: Python<'py>,
        xml: &Bound<'py, PyAny>,
        phase: Option<String>,
        allow_doctype: bool,
        max_entity_expansion: Option<usize>,
        max_depth: Option<usize>,
    ) -> PyResult<Bound<'py, PyDict>> {
        let (findings, _source) = self.evaluate(
            py,
            xml,
            phase,
            allow_doctype,
            max_entity_expansion,
            max_depth,
        )?;
        let summary = ValidationSummary::from_findings(&findings);
        schematron_summary_to_py(py, &summary)
    }

    /// The query binding the schema declares (`"xpath1"`).
    #[getter]
    fn query_binding(&self) -> String {
        self.inner.query_binding().as_str().to_string()
    }

    #[getter]
    fn title(&self) -> Option<String> {
        self.inner.title().map(str::to_string)
    }

    #[getter]
    fn schema_id(&self) -> Option<String> {
        self.inner.schema_id().map(str::to_string)
    }

    #[getter]
    fn default_phase(&self) -> Option<String> {
        self.inner.default_phase().map(str::to_string)
    }

    #[getter]
    fn namespaces<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        let dict = PyDict::new(py);
        for (prefix, uri) in self.inner.namespaces() {
            dict.set_item(prefix, uri)?;
        }
        Ok(dict)
    }

    #[getter]
    fn patterns<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyList>> {
        let items = PyList::empty(py);
        for pattern in self.inner.patterns() {
            let entry = PyDict::new(py);
            entry.set_item("id", pattern.id.as_deref())?;
            entry.set_item("title", pattern.title.as_deref())?;
            entry.set_item("documents", pattern.documents.as_deref())?;
            entry.set_item("active", pattern.active)?;
            entry.set_item("is_a", pattern.is_a.as_deref())?;
            entry.set_item("rule_count", pattern.rule_count)?;
            items.append(entry)?;
        }
        Ok(items)
    }

    #[getter]
    fn phases<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyList>> {
        let items = PyList::empty(py);
        for phase in self.inner.phases() {
            let entry = PyDict::new(py);
            entry.set_item("id", &phase.id)?;
            entry.set_item("active_patterns", &phase.active_patterns)?;
            entry.set_item("let_count", phase.let_count)?;
            items.append(entry)?;
        }
        Ok(items)
    }
}

fn with_schematron_schema<T>(
    schema: &Bound<'_, PyAny>,
    f: impl FnOnce(&SchematronSchema) -> PyResult<T>,
) -> PyResult<T> {
    if let Ok(compiled) = schema.cast::<SchematronSchema>() {
        let borrowed = compiled.borrow();
        return f(&borrowed);
    }
    let source: String = schema
        .extract()
        .map_err(|_| PyTypeError::new_err("schema must be a str or SchematronSchema"))?;
    let compiled = SchematronSchema::new(&source)?;
    f(&compiled)
}

/// Compiles `schema` (Schematron source or `SchematronSchema`) and
/// validates XML / a Document; returns the findings list.
#[pyfunction]
#[pyo3(name = "schematron_validate", signature = (xml, schema, *, phase=None, allow_doctype=false, max_entity_expansion=None, max_depth=None))]
fn py_schematron_validate<'py>(
    py: Python<'py>,
    xml: &Bound<'py, PyAny>,
    schema: &Bound<'py, PyAny>,
    phase: Option<String>,
    allow_doctype: bool,
    max_entity_expansion: Option<usize>,
    max_depth: Option<usize>,
) -> PyResult<Bound<'py, PyList>> {
    with_schematron_schema(schema, |compiled| {
        compiled.validate(
            py,
            xml,
            phase,
            allow_doctype,
            max_entity_expansion,
            max_depth,
        )
    })
}

// -- XSLT face ----------------------------------------------------------

fn string_map(params: Option<&Bound<'_, PyDict>>) -> PyResult<HashMap<String, String>> {
    let mut map = HashMap::new();
    if let Some(dict) = params {
        for (key, value) in dict.iter() {
            map.insert(key.extract::<String>()?, value.extract::<String>()?);
        }
    }
    Ok(map)
}

fn parse_xslt_arity(arity: Option<&Bound<'_, PyAny>>) -> PyResult<RsArity> {
    let Some(obj) = arity else {
        return Ok(RsArity::Any);
    };
    if obj.is_none() {
        return Ok(RsArity::Any);
    }
    let spec = if let Ok(exact) = obj.extract::<usize>() {
        RsArity::Exact(exact)
    } else if let Ok((min, max)) = obj.extract::<(usize, usize)>() {
        RsArity::Range { min, max }
    } else {
        return Err(PyTypeError::new_err(
            "arity must be None, an int (exact count), or a (min, max) tuple",
        ));
    };
    spec.validate()
        .map_err(|err| PyValueError::new_err(err.to_string()))?;
    Ok(spec)
}

fn validate_extension_declaration(name: &str, arity: RsArity) -> PyResult<()> {
    RsExtensionFunction::new(name.to_string(), |_| Ok(String::new()))
        .with_arity(arity)
        .validate()
        .map_err(|err| PyValueError::new_err(err.to_string()))
}

/// A custom XPath/XSLT extension function declaration: a name, an
/// optional arity, and a Python callable `(args: list[str]) -> str`.
#[pyclass(name = "ExtensionFunction")]
pub struct ExtensionFunction {
    name: String,
    arity: RsArity,
    callback: Py<PyAny>,
}

impl ExtensionFunction {
    fn to_rust(&self, py: Python<'_>) -> PyResult<RsExtensionFunction> {
        let name = self.name.clone();
        let callback = self.callback.clone_ref(py);
        let error_name = name.clone();
        let function = RsExtensionFunction::new(
            name,
            move |args: &[String]| -> Result<String, ExtensionError> {
                Python::attach(|py| {
                    let py_args = PyList::empty(py);
                    for arg in args {
                        py_args.append(arg.as_str()).map_err(|err| {
                            ExtensionError::new(format!("extension function `{error_name}`: {err}"))
                        })?;
                    }
                    let result = callback.call1(py, (py_args,)).map_err(|err| {
                        ExtensionError::new(format!("extension function `{error_name}`: {err}"))
                    })?;
                    result.extract::<String>(py).map_err(|_| {
                        ExtensionError::new(format!(
                            "extension function `{error_name}` must return a str"
                        ))
                    })
                })
            },
        )
        .with_arity(self.arity);
        Ok(function)
    }
}

#[pymethods]
impl ExtensionFunction {
    /// Declares an extension function. `arity` is None (any 0-32),
    /// an int (exact count), or a `(min, max)` tuple.
    #[new]
    #[pyo3(signature = (name, callback, *, arity=None))]
    fn new(
        py: Python<'_>,
        name: String,
        callback: Py<PyAny>,
        arity: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<Self> {
        let arity = parse_xslt_arity(arity)?;
        validate_extension_declaration(&name, arity)?;
        if !callback.bind(py).is_callable() {
            return Err(PyTypeError::new_err("callback must be callable"));
        }
        Ok(ExtensionFunction {
            name,
            arity,
            callback,
        })
    }

    /// The function name as written in XPath expressions.
    #[getter]
    fn name(&self) -> String {
        self.name.clone()
    }

    /// The declared arity: None (any), an int, or a `(min, max)` tuple.
    #[getter]
    fn arity(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        match self.arity {
            RsArity::Any => Ok(py.None()),
            RsArity::Exact(n) => n.into_py_any(py),
            RsArity::Range { min, max } => (min, max).into_py_any(py),
        }
    }

    fn __repr__(&self) -> String {
        format!(
            "ExtensionFunction(name={:?}, arity={})",
            self.name,
            self.arity.describe()
        )
    }
}

/// Builds the extension-function set from a Python mapping `name ->
/// callable | ExtensionFunction`.
fn parse_extension_functions(
    py: Python<'_>,
    functions: Option<&Bound<'_, PyAny>>,
) -> PyResult<RsExtensionFunctions> {
    let mut set = RsExtensionFunctions::new();
    let Some(obj) = functions else {
        return Ok(set);
    };
    if obj.is_none() {
        return Ok(set);
    }
    let dict = obj.cast::<PyDict>().map_err(|_| {
        PyTypeError::new_err(
            "functions must be a mapping of function name to callable or ExtensionFunction",
        )
    })?;
    for (key, value) in dict.iter() {
        let name: String = key
            .extract()
            .map_err(|_| PyTypeError::new_err("function name must be a str"))?;
        if let Ok(declared) = value.cast::<ExtensionFunction>() {
            let borrowed = declared.borrow();
            if borrowed.name != name {
                return Err(PyValueError::new_err(format!(
                    "functions mapping key `{name}` does not match ExtensionFunction name `{}`",
                    borrowed.name
                )));
            }
            let function = borrowed.to_rust(py)?;
            drop(borrowed);
            set.insert(function);
        } else {
            let callback = value.clone().unbind();
            if !value.is_callable() {
                return Err(PyTypeError::new_err(format!(
                    "extension function `{name}` must be callable or an ExtensionFunction"
                )));
            }
            validate_extension_declaration(&name, RsArity::Any)?;
            let declared = ExtensionFunction {
                name,
                arity: RsArity::Any,
                callback,
            };
            set.insert(declared.to_rust(py)?);
        }
    }
    Ok(set)
}

fn xslt_options(
    py: Python<'_>,
    params: Option<&Bound<'_, PyDict>>,
    functions: Option<&Bound<'_, PyAny>>,
) -> PyResult<RsTransformOptions> {
    let params = string_map(params)?;
    let functions = parse_extension_functions(py, functions)?;
    Ok(RsTransformOptions::new()
        .with_params(&params)
        .with_functions(&functions))
}

/// A compiled XSLT stylesheet (moxml-rs `xslt::Stylesheet`).
#[pyclass(name = "Stylesheet", unsendable)]
pub struct Stylesheet {
    inner: RsStylesheet,
}

#[pymethods]
impl Stylesheet {
    /// Compiles an XSLT stylesheet from XML source.
    #[new]
    fn new(source: &str) -> PyResult<Self> {
        xslt::Stylesheet::compile(source)
            .map(|inner| Stylesheet { inner })
            .map_err(doc_err)
    }

    /// Compiles an XSLT stylesheet from a file path.
    #[staticmethod]
    fn from_file(path: &str) -> PyResult<Self> {
        xslt::Stylesheet::compile_file(path)
            .map(|inner| Stylesheet { inner })
            .map_err(doc_err)
    }

    /// Transforms a `Document` or XML source and returns the
    /// engine-serialized output (preserves fragments and text output).
    /// `params` are top-level stylesheet string parameters; `functions`
    /// is a mapping of extension function name to callable or
    /// `ExtensionFunction` (registered for this transform only).
    #[pyo3(signature = (xml, *, params=None, functions=None, allow_doctype=false, max_entity_expansion=None, max_depth=None))]
    #[allow(clippy::too_many_arguments)]
    fn apply_to_string(
        &self,
        py: Python<'_>,
        xml: &Bound<'_, PyAny>,
        params: Option<&Bound<'_, PyDict>>,
        functions: Option<&Bound<'_, PyAny>>,
        allow_doctype: bool,
        max_entity_expansion: Option<usize>,
        max_depth: Option<usize>,
    ) -> PyResult<String> {
        let p = policy(allow_doctype, max_entity_expansion, max_depth);
        let options = xslt_options(py, params, functions)?;
        with_document(py, xml, &p, |doc| {
            self.inner
                .apply_to_string_with_options(doc, &options)
                .map_err(doc_err)
        })
    }

    /// Transforms a `Document` or XML source and parses the result into
    /// a `Document`. Non-XML output (output method text) raises
    /// `ValueError`; use `apply_to_string` for non-XML output.
    #[pyo3(signature = (xml, *, params=None, functions=None, allow_doctype=false, max_entity_expansion=None, max_depth=None))]
    #[allow(clippy::too_many_arguments)]
    fn apply_to(
        &self,
        py: Python<'_>,
        xml: &Bound<'_, PyAny>,
        params: Option<&Bound<'_, PyDict>>,
        functions: Option<&Bound<'_, PyAny>>,
        allow_doctype: bool,
        max_entity_expansion: Option<usize>,
        max_depth: Option<usize>,
    ) -> PyResult<Document> {
        let p = policy(allow_doctype, max_entity_expansion, max_depth);
        let options = xslt_options(py, params, functions)?;
        with_document(py, xml, &p, |doc| {
            self.inner
                .apply_to_with_options(doc, &options)
                .map(|inner| Document { inner })
                .map_err(doc_err)
        })
    }
}

fn with_stylesheet<T>(
    stylesheet: &Bound<'_, PyAny>,
    f: impl FnOnce(&RsStylesheet) -> PyResult<T>,
) -> PyResult<T> {
    if let Ok(sheet) = stylesheet.cast::<Stylesheet>() {
        let borrowed = sheet.borrow();
        return f(&borrowed.inner);
    }
    let source: String = stylesheet
        .extract()
        .map_err(|_| PyTypeError::new_err("stylesheet must be a str or Stylesheet"))?;
    let compiled = xslt::Stylesheet::compile(&source).map_err(doc_err)?;
    f(&compiled)
}

/// Compiles `stylesheet` (XSLT source or `Stylesheet`) and transforms
/// XML / a Document; returns the serialized output string.
#[pyfunction]
#[pyo3(name = "xslt_transform", signature = (xml, stylesheet, *, params=None, functions=None, allow_doctype=false, max_entity_expansion=None, max_depth=None))]
#[allow(clippy::too_many_arguments)]
fn py_xslt_transform(
    py: Python<'_>,
    xml: &Bound<'_, PyAny>,
    stylesheet: &Bound<'_, PyAny>,
    params: Option<&Bound<'_, PyDict>>,
    functions: Option<&Bound<'_, PyAny>>,
    allow_doctype: bool,
    max_entity_expansion: Option<usize>,
    max_depth: Option<usize>,
) -> PyResult<String> {
    let p = policy(allow_doctype, max_entity_expansion, max_depth);
    let options = xslt_options(py, params, functions)?;
    with_stylesheet(stylesheet, |compiled| {
        with_document(py, xml, &p, |doc| {
            compiled
                .apply_to_string_with_options(doc, &options)
                .map_err(doc_err)
        })
    })
}

/// The detailed XSLT capability report for this runtime, delegated to
/// `moxml::xslt::capabilities()`. As of moxml-rs 0.1.30 all six faces
/// report `true`, including `schema_aware` (XSLT 3.0 schema-aware
/// compile/apply); this binding wraps the transform, extension-function
/// and record-streaming faces.
#[pyfunction]
#[pyo3(name = "xslt_capabilities")]
fn py_xslt_capabilities(py: Python<'_>) -> PyResult<Bound<'_, PyDict>> {
    let caps = xslt::capabilities();
    let report = PyDict::new(py);
    report.set_item("transform", caps.transform)?;
    report.set_item("params", caps.params)?;
    report.set_item("extension_functions", caps.extension_functions)?;
    report.set_item("result_streaming", caps.result_streaming)?;
    report.set_item("record_window_streaming", caps.record_window_streaming)?;
    report.set_item("schema_aware", caps.schema_aware)?;
    Ok(report)
}

fn record_stream_err(error: RsRecordStreamError) -> PyErr {
    MoxmlError::new_err(error.to_string())
}

/// Outcome of a record-window streaming XSLT transform.
#[pyclass(name = "RecordStreamResult")]
pub struct RecordStreamResult {
    #[pyo3(get)]
    records: u64,
    #[pyo3(get)]
    bytes_written: u64,
    #[pyo3(get)]
    largest_record_bytes: usize,
    #[pyo3(get)]
    bytes_in: u64,
    #[pyo3(get)]
    peak_buffered_bytes: usize,
    /// The serialized output when no `sink` was supplied; `None` when
    /// the output was written to `sink`.
    #[pyo3(get)]
    output: Option<String>,
}

impl RecordStreamResult {
    fn from_rust(result: RsRecordStreamResult, output: Option<String>) -> Self {
        RecordStreamResult {
            records: result.records,
            bytes_written: result.bytes_written,
            largest_record_bytes: result.largest_record_bytes,
            bytes_in: result.bytes_in,
            peak_buffered_bytes: result.peak_buffered_bytes,
            output,
        }
    }
}

/// Python file-like output sink for record-window streaming.
struct PyWriter {
    obj: Py<PyAny>,
}

impl std::io::Write for PyWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let result = Python::attach(|py| -> PyResult<()> {
            let sink = self.obj.bind(py);
            let bytes = PyBytes::new(py, buf);
            match sink.call_method1("write", (bytes,)) {
                Ok(_) => Ok(()),
                Err(err) if err.is_instance_of::<PyTypeError>(py) => {
                    let text = std::str::from_utf8(buf).map_err(|e| {
                        PyValueError::new_err(format!("sink output is not UTF-8: {e}"))
                    })?;
                    sink.call_method1("write", (text,))?;
                    Ok(())
                }
                Err(err) => Err(err),
            }
        });
        match result {
            Ok(()) => Ok(buf.len()),
            Err(err) => Err(std::io::Error::other(err.to_string())),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        let result = Python::attach(|py| -> PyResult<()> {
            let sink = self.obj.bind(py);
            if sink.hasattr("flush")? {
                sink.call_method0("flush")?;
            }
            Ok(())
        });
        result.map_err(|err| std::io::Error::other(err.to_string()))
    }
}

/// Record-window streaming XSLT: splits `source` at elements matching
/// the streaming `record` selector (e.g. `"//record"`), transforms each
/// record fragment in bounded memory, and either writes the output to
/// `sink` (a file-like object with `write`) or returns it in
/// `RecordStreamResult.output`. `source` is `str`, `bytes` or a
/// file-like object with `read(size)`.
#[pyfunction]
#[pyo3(name = "xslt_stream_records", signature = (source, stylesheet, record, *, params=None, functions=None, sink=None, prolog=None, epilog=None, separator=None, max_record_bytes=None, omit_xml_declaration=true, chunk_size=None))]
#[allow(clippy::too_many_arguments)]
fn py_xslt_stream_records(
    py: Python<'_>,
    source: &Bound<'_, PyAny>,
    stylesheet: &Bound<'_, PyAny>,
    record: &str,
    params: Option<&Bound<'_, PyDict>>,
    functions: Option<&Bound<'_, PyAny>>,
    sink: Option<&Bound<'_, PyAny>>,
    prolog: Option<String>,
    epilog: Option<String>,
    separator: Option<String>,
    max_record_bytes: Option<usize>,
    omit_xml_declaration: bool,
    chunk_size: Option<usize>,
) -> PyResult<RecordStreamResult> {
    let selector = RsSelector::parse(record).map_err(|err| MoxmlError::new_err(err.to_string()))?;
    let params = string_map(params)?;
    let functions = parse_extension_functions(py, functions)?;
    let chunk = chunk_size.unwrap_or(64 * 1024);
    with_stylesheet(stylesheet, |compiled| {
        let mut streamer = RsRecordStreamer::new(compiled, selector)
            .with_params(&params)
            .with_functions(&functions)
            .with_omit_xml_declaration(omit_xml_declaration);
        if let Some(prolog) = prolog {
            streamer = streamer.with_prolog(prolog);
        }
        if let Some(epilog) = epilog {
            streamer = streamer.with_epilog(epilog);
        }
        if let Some(separator) = separator {
            streamer = streamer.with_separator(separator);
        }
        if let Some(max_bytes) = max_record_bytes {
            streamer = streamer.with_max_record_bytes(max_bytes);
        }
        with_stream_source(source, chunk, |reader| {
            let use_sink = match sink {
                Some(obj) if !obj.is_none() => {
                    if !obj.hasattr("write")? {
                        return Err(PyTypeError::new_err(
                            "sink must be a file-like object with write()",
                        ));
                    }
                    Some(obj)
                }
                _ => None,
            };
            if let Some(target) = use_sink {
                let mut writer = PyWriter {
                    obj: target.clone().unbind(),
                };
                let result = streamer
                    .run(reader, &mut writer)
                    .map_err(record_stream_err)?;
                Ok(RecordStreamResult::from_rust(result, None))
            } else {
                let mut output: Vec<u8> = Vec::new();
                let result = streamer
                    .run(reader, &mut output)
                    .map_err(record_stream_err)?;
                let text = String::from_utf8(output).map_err(|err| {
                    MoxmlError::new_err(format!("stream output is not UTF-8: {err}"))
                })?;
                Ok(RecordStreamResult::from_rust(result, Some(text)))
            }
        })
    })
}

// -- Streaming C14N / digest face ---------------------------------------

fn pipeline_config(
    with_comments: bool,
    chunk_size: Option<usize>,
    max_buffer_bytes: Option<usize>,
    max_depth: Option<usize>,
) -> Pipeline {
    let mut pipeline = Pipeline::new().with_comments(with_comments);
    if let Some(bytes) = chunk_size {
        pipeline = pipeline.with_chunk_size(bytes);
    }
    if let Some(bytes) = max_buffer_bytes {
        pipeline = pipeline.with_max_buffer_bytes(bytes);
    }
    if let Some(depth) = max_depth {
        pipeline = pipeline.with_max_depth(depth);
    }
    pipeline
}

fn pipeline_err(error: PipelineError) -> PyErr {
    match error {
        PipelineError::Xml(inner) => doc_err(inner),
        other => MoxmlError::new_err(other.to_string()),
    }
}

/// A bounded-memory source reader over a Python file-like object:
/// calls `read(chunk_size)` (bytes or str) and hands the model one
/// chunk at a time.
struct PyReader {
    obj: Py<PyAny>,
    chunk_size: usize,
    pending: Vec<u8>,
    pos: usize,
    eof: bool,
}

impl PyReader {
    fn new(obj: Py<PyAny>, chunk_size: usize) -> Self {
        PyReader {
            obj,
            chunk_size: chunk_size.max(1),
            pending: Vec::new(),
            pos: 0,
            eof: false,
        }
    }

    fn fill(&mut self) -> std::io::Result<bool> {
        let read = Python::attach(|py| -> PyResult<Vec<u8>> {
            let result = self.obj.call_method1(py, "read", (self.chunk_size,))?;
            let bound = result.bind(py);
            if bound.is_none() {
                return Ok(Vec::new());
            }
            if let Ok(bytes) = bound.cast::<PyBytes>() {
                return Ok(bytes.as_bytes().to_vec());
            }
            if let Ok(text) = bound.cast::<PyString>() {
                return Ok(text.to_str()?.as_bytes().to_vec());
            }
            Err(PyTypeError::new_err(
                "stream source read() must return bytes or str",
            ))
        });
        match read {
            Ok(chunk) if chunk.is_empty() => {
                self.eof = true;
                self.pending.clear();
                self.pos = 0;
                Ok(false)
            }
            Ok(chunk) => {
                self.pending = chunk;
                self.pos = 0;
                Ok(true)
            }
            Err(err) => Err(std::io::Error::other(err.to_string())),
        }
    }
}

impl std::io::Read for PyReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.pos >= self.pending.len() && (self.eof || !self.fill()?) {
            return Ok(0);
        }
        let count = buf.len().min(self.pending.len() - self.pos);
        buf[..count].copy_from_slice(&self.pending[self.pos..self.pos + count]);
        self.pos += count;
        Ok(count)
    }
}

fn with_stream_source<T>(
    source: &Bound<'_, PyAny>,
    chunk_size: usize,
    f: impl FnOnce(&mut dyn std::io::Read) -> PyResult<T>,
) -> PyResult<T> {
    if let Ok(text) = source.cast::<PyString>() {
        let mut cursor = std::io::Cursor::new(text.to_str()?.as_bytes().to_vec());
        return f(&mut cursor);
    }
    if let Ok(bytes) = source.cast::<PyBytes>() {
        let mut cursor = std::io::Cursor::new(bytes.as_bytes().to_vec());
        return f(&mut cursor);
    }
    if source.hasattr("read")? {
        let mut reader = PyReader::new(source.clone().unbind(), chunk_size);
        return f(&mut reader);
    }
    Err(PyTypeError::new_err(
        "source must be str, bytes, or a file-like object with read()",
    ))
}

/// The bounded-memory streaming face: Inclusive C14N 1.0 and its
/// SHA-256 digest over the incremental event pipeline (the same
/// committed bytes as `canonicalize_xml` / `canonical_digest_xml`).
/// A `source` is `str`, `bytes`, or a file-like object whose
/// `read(size)` returns `bytes` or `str`; chunks are pulled on demand.
#[pyclass(name = "Streaming")]
pub struct Streaming;

#[pymethods]
impl Streaming {
    /// Streams the Canonical form of `source`. Comments are dropped
    /// unless `with_comments=True`.
    #[staticmethod]
    #[pyo3(signature = (source, *, with_comments=false, chunk_size=None, max_buffer_bytes=None, max_depth=None))]
    fn canonicalize(
        source: &Bound<'_, PyAny>,
        with_comments: bool,
        chunk_size: Option<usize>,
        max_buffer_bytes: Option<usize>,
        max_depth: Option<usize>,
    ) -> PyResult<String> {
        let pipeline = pipeline_config(with_comments, chunk_size, max_buffer_bytes, max_depth);
        let chunk = chunk_size.unwrap_or(64 * 1024);
        with_stream_source(source, chunk, |reader| {
            let mut output: Vec<u8> = Vec::new();
            pipeline
                .canonicalize(reader, &mut output)
                .map_err(pipeline_err)?;
            String::from_utf8(output)
                .map_err(|e| MoxmlError::new_err(format!("canonical output is not UTF-8: {e}")))
        })
    }

    /// Streams the Canonical form of `source` into an incremental
    /// SHA-256 digest (lowercase hex).
    #[staticmethod]
    #[pyo3(signature = (source, *, with_comments=false, chunk_size=None, max_buffer_bytes=None, max_depth=None))]
    fn digest(
        source: &Bound<'_, PyAny>,
        with_comments: bool,
        chunk_size: Option<usize>,
        max_buffer_bytes: Option<usize>,
        max_depth: Option<usize>,
    ) -> PyResult<String> {
        let pipeline = pipeline_config(with_comments, chunk_size, max_buffer_bytes, max_depth);
        let chunk = chunk_size.unwrap_or(64 * 1024);
        with_stream_source(source, chunk, |reader| {
            let (digest, _stats) = pipeline.digest(reader).map_err(pipeline_err)?;
            Ok(digest)
        })
    }
}

// -- Format faces: YAML, JSON and TOML ----------------------------------
//
// The engine-family faces of moxml-rs (`moxml::yaml`, `moxml::json`,
// `moxml::toml` over yeptris and teptris). Every conversion here is
// Python-object shaping; the engines own parsing and serialization.
// YAML/JSON values share the `yeptris::Value` tree; TOML is a
// `teptris::Value` with native datetimes.

/// The engine's positional report folded into a yeptris error message
/// (`"(line L, column C)"`). `(None, None)` when the message carries
/// no position.
fn engine_line_column(message: &str) -> (Option<usize>, Option<usize>) {
    let Some(body) = message.strip_suffix(')') else {
        return (None, None);
    };
    let Some((_, position)) = body.rsplit_once(" (line ") else {
        return (None, None);
    };
    let Some((line, column)) = position.split_once(", column ") else {
        return (None, None);
    };
    match (line.parse::<usize>(), column.parse::<usize>()) {
        (Ok(line), Ok(column)) => (Some(line), Some(column)),
        _ => (None, None),
    }
}

/// A format-engine failure as `MoxmlError`, with 1-based `line`/`column`
/// attached when the engine reported a position (`offset` stays None:
/// these engines report line/column only).
fn format_err(
    py: Python<'_>,
    message: String,
    line: Option<usize>,
    column: Option<usize>,
) -> PyErr {
    position_err(py, message, None, line, column)
}

/// A parse failure as `MoxmlError` with the positional attributes
/// (`line`/`column` 1-based, `offset` in input bytes) the XML error
/// contract carries.
fn position_err(
    py: Python<'_>,
    message: String,
    offset: Option<usize>,
    line: Option<usize>,
    column: Option<usize>,
) -> PyErr {
    let err = MoxmlError::new_err(message);
    let value = err.value(py);
    let _ = value.setattr("offset", offset);
    let _ = value.setattr("line", line);
    let _ = value.setattr("column", column);
    err
}

/// A yeptris (YAML/JSON) engine failure as `MoxmlError`.
fn engine_err(py: Python<'_>, e: yeptris::Error) -> PyErr {
    let message = e.to_string();
    let (line, column) = engine_line_column(&message);
    format_err(py, message, line, column)
}

/// A yeptris JSON parse failure as `MoxmlError`. The engine reports a
/// byte offset (`"not strict JSON at byte N"`); the binding turns it
/// into the same 1-based `line`/`column` and byte `offset` the XML
/// parse errors carry.
fn json_err(py: Python<'_>, e: yeptris::Error, source: &str) -> PyErr {
    let message = e.to_string();
    if let Some(offset) = message
        .strip_prefix("not strict JSON at byte ")
        .and_then(|byte| byte.trim_end().parse::<usize>().ok())
    {
        let (line, column) = line_column(source.as_bytes(), offset);
        return position_err(py, message, Some(offset), Some(line), Some(column));
    }
    let (line, column) = engine_line_column(&message);
    format_err(py, message, line, column)
}

/// A teptris (TOML) engine failure as `MoxmlError`.
fn toml_err(py: Python<'_>, e: fmt_toml::Error) -> PyErr {
    match e {
        fmt_toml::Error::Parse(parse) => {
            let line = (parse.line != 0).then_some(parse.line);
            let column = (parse.column != 0).then_some(parse.column);
            format_err(py, parse.to_string(), line, column)
        }
        fmt_toml::Error::Engine(error) => {
            let message = error.to_string();
            let (line, column) = engine_line_column(&message);
            format_err(py, message, line, column)
        }
    }
}

/// The Python type name for conversion diagnostics.
fn py_type_name(obj: &Bound<'_, PyAny>) -> String {
    obj.get_type()
        .name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "object".to_string())
}

fn unsupported_value(format: &str, obj: &Bound<'_, PyAny>) -> PyErr {
    PyTypeError::new_err(format!(
        "{format} cannot serialize a value of type {}",
        py_type_name(obj)
    ))
}

/// The maximum container nesting accepted when converting Python
/// values to engine values (the engines' own writer depth cap is 1000).
const MAX_VALUE_DEPTH: usize = 1000;

/// Whether a YAML mapping key converts to a Python hashable (a
/// sequence or mapping key has no Python dict key equivalent).
fn is_hashable_key(value: &yeptris::Value) -> bool {
    match value {
        yeptris::Value::Sequence(_) | yeptris::Value::Mapping(_) => false,
        yeptris::Value::Tagged(tagged) => is_hashable_key(&tagged.value),
        _ => true,
    }
}

/// A `yeptris::Value` (YAML/JSON) as Python objects: dict, list, str,
/// int, float, bool, None. A tagged node resolves to its inner value
/// (Python values carry no YAML tag).
fn engine_value_to_py<'py>(py: Python<'py>, value: &yeptris::Value) -> PyResult<Bound<'py, PyAny>> {
    match value {
        yeptris::Value::Null => Ok(py.None().into_bound(py)),
        yeptris::Value::Bool(flag) => Ok(PyBool::new(py, *flag).to_owned().into_any()),
        yeptris::Value::Number(yeptris::Number::I64(number)) => {
            Ok((*number).into_bound_py_any(py)?)
        }
        yeptris::Value::Number(yeptris::Number::U64(number)) => {
            Ok((*number).into_bound_py_any(py)?)
        }
        yeptris::Value::Number(yeptris::Number::F64(number)) => {
            Ok(PyFloat::new(py, *number).into_any())
        }
        yeptris::Value::String(text) => Ok(PyString::new(py, text).into_any()),
        yeptris::Value::Sequence(items) => {
            let list = PyList::empty(py);
            for item in items {
                list.append(engine_value_to_py(py, item)?)?;
            }
            Ok(list.into_any())
        }
        yeptris::Value::Mapping(mapping) => {
            let dict = PyDict::new(py);
            for (key, item) in &mapping.0 {
                if !is_hashable_key(key) {
                    return Err(PyTypeError::new_err(
                        "YAML mapping key is a sequence or mapping, which is not hashable in Python",
                    ));
                }
                dict.set_item(engine_value_to_py(py, key)?, engine_value_to_py(py, item)?)?;
            }
            Ok(dict.into_any())
        }
        yeptris::Value::Tagged(tagged) => engine_value_to_py(py, &tagged.value),
    }
}

#[derive(Clone, Copy)]
enum TextFormat {
    Yaml,
    Json,
    Cbor,
}

impl TextFormat {
    fn name(self) -> &'static str {
        match self {
            TextFormat::Yaml => "YAML",
            TextFormat::Json => "JSON",
            TextFormat::Cbor => "CBOR",
        }
    }
}

/// A Python mapping key as an engine value: YAML takes any scalar key
/// (str, int, float, bool, None); JSON and CBOR object keys are
/// strings only.
fn py_to_engine_key(key: &Bound<'_, PyAny>, format: TextFormat) -> PyResult<yeptris::Value> {
    if matches!(format, TextFormat::Json | TextFormat::Cbor) {
        let Ok(text) = key.cast::<PyString>() else {
            return Err(PyTypeError::new_err(format!(
                "{} object keys must be str (got {})",
                format.name(),
                py_type_name(key)
            )));
        };
        return Ok(yeptris::Value::String(text.to_str()?.to_owned()));
    }
    if key.is_none() {
        return Ok(yeptris::Value::Null);
    }
    if let Ok(flag) = key.cast::<PyBool>() {
        return Ok(yeptris::Value::Bool(flag.is_true()));
    }
    if let Ok(number) = key.cast::<PyInt>() {
        if let Ok(value) = number.extract::<i64>() {
            return Ok(yeptris::Value::Number(yeptris::Number::I64(value)));
        }
        if let Ok(value) = number.extract::<u64>() {
            return Ok(yeptris::Value::Number(yeptris::Number::U64(value)));
        }
        return Err(MoxmlError::new_err(format!(
            "{} mapping keys must fit in 64 bits",
            format.name()
        )));
    }
    if let Ok(number) = key.cast::<PyFloat>() {
        return Ok(yeptris::Value::Number(yeptris::Number::F64(number.value())));
    }
    if let Ok(text) = key.cast::<PyString>() {
        return Ok(yeptris::Value::String(text.to_str()?.to_owned()));
    }
    Err(PyTypeError::new_err(format!(
        "{} mapping keys must be str, int, float, bool or None (got {})",
        format.name(),
        py_type_name(key)
    )))
}

/// A Python value as a `yeptris::Value` (YAML/JSON). YAML accepts
/// datetime/date/time as ISO 8601 strings; JSON rejects them (JSON has
/// no date type).
fn py_to_engine_value(
    obj: &Bound<'_, PyAny>,
    format: TextFormat,
    depth: usize,
) -> PyResult<yeptris::Value> {
    if depth > MAX_VALUE_DEPTH {
        return Err(MoxmlError::new_err(format!(
            "{} value nesting exceeds {MAX_VALUE_DEPTH} levels",
            format.name()
        )));
    }
    if obj.is_none() {
        return Ok(yeptris::Value::Null);
    }
    if let Ok(flag) = obj.cast::<PyBool>() {
        return Ok(yeptris::Value::Bool(flag.is_true()));
    }
    if let Ok(number) = obj.cast::<PyInt>() {
        if let Ok(value) = number.extract::<i64>() {
            return Ok(yeptris::Value::Number(yeptris::Number::I64(value)));
        }
        if let Ok(value) = number.extract::<u64>() {
            return Ok(yeptris::Value::Number(yeptris::Number::U64(value)));
        }
        return Err(MoxmlError::new_err(format!(
            "{} integers must fit in 64 bits",
            format.name()
        )));
    }
    if let Ok(number) = obj.cast::<PyFloat>() {
        return Ok(yeptris::Value::Number(yeptris::Number::F64(number.value())));
    }
    if let Ok(text) = obj.cast::<PyString>() {
        return Ok(yeptris::Value::String(text.to_str()?.to_owned()));
    }
    if matches!(format, TextFormat::Yaml)
        && (obj.is_instance_of::<PyDateTime>()
            || obj.is_instance_of::<PyDate>()
            || obj.is_instance_of::<PyTime>())
    {
        let text = obj.call_method0("isoformat")?.extract::<String>()?;
        return Ok(yeptris::Value::String(text));
    }
    if let Ok(list) = obj.cast::<PyList>() {
        let mut items = Vec::with_capacity(list.len());
        for item in list.iter() {
            items.push(py_to_engine_value(&item, format, depth + 1)?);
        }
        return Ok(yeptris::Value::Sequence(items));
    }
    if let Ok(tuple) = obj.cast::<PyTuple>() {
        let mut items = Vec::with_capacity(tuple.len());
        for item in tuple.iter() {
            items.push(py_to_engine_value(&item, format, depth + 1)?);
        }
        return Ok(yeptris::Value::Sequence(items));
    }
    if let Ok(dict) = obj.cast::<PyDict>() {
        let mut mapping = yeptris::Mapping(Vec::with_capacity(dict.len()));
        for (key, item) in dict.iter() {
            mapping.insert(
                py_to_engine_key(&key, format)?,
                py_to_engine_value(&item, format, depth + 1)?,
            );
        }
        return Ok(yeptris::Value::Mapping(mapping));
    }
    Err(unsupported_value(format.name(), obj))
}

/// A `teptris::Value` as Python objects: dict, list, str, int, float,
/// bool, and datetime.datetime / datetime.date / datetime.time for the
/// four TOML datetime shapes (sub-microsecond nanoseconds truncate to
/// microseconds, as Python datetime has no finer resolution).
fn toml_value_to_py<'py>(py: Python<'py>, value: &fmt_toml::Value) -> PyResult<Bound<'py, PyAny>> {
    match value {
        fmt_toml::Value::String(text) => Ok(PyString::new(py, text).into_any()),
        fmt_toml::Value::Integer(number) => Ok((*number).into_bound_py_any(py)?),
        fmt_toml::Value::Float(number) => Ok(PyFloat::new(py, *number).into_any()),
        // teptris 0.4.13 carries arbitrary-precision and BigDecimal numbers
        // as a verbatim lexeme (teptris-rs#127; parsing never yields it).
        // Project like moxml-rs's unified model: i64/u64 as int, then f64,
        // otherwise the lexeme as str.
        fmt_toml::Value::RawNumber(lexeme) => {
            let cleaned = lexeme.replace('_', "");
            if let Ok(number) = cleaned.parse::<i64>() {
                Ok(number.into_bound_py_any(py)?)
            } else if let Ok(number) = cleaned.parse::<u64>() {
                Ok(number.into_bound_py_any(py)?)
            } else if let Ok(number) = cleaned.parse::<f64>() {
                Ok(PyFloat::new(py, number).into_any())
            } else {
                Ok(PyString::new(py, lexeme).into_any())
            }
        }
        fmt_toml::Value::Boolean(flag) => Ok(PyBool::new(py, *flag).to_owned().into_any()),
        fmt_toml::Value::Datetime(datetime) => toml_datetime_to_py(py, datetime),
        fmt_toml::Value::Array(items) => {
            let list = PyList::empty(py);
            for item in items {
                list.append(toml_value_to_py(py, item)?)?;
            }
            Ok(list.into_any())
        }
        fmt_toml::Value::Table(table) => {
            let dict = PyDict::new(py);
            for (key, item) in table.iter() {
                dict.set_item(key, toml_value_to_py(py, item)?)?;
            }
            Ok(dict.into_any())
        }
    }
}

/// A Python datetime constructor rejection (a TOML datetime outside
/// Python's datetime range, e.g. year 0000 or a leap second) as
/// `MoxmlError`.
fn unrepresentable_toml_datetime(error: PyErr) -> PyErr {
    MoxmlError::new_err(format!(
        "TOML datetime is not representable as a Python datetime: {error}"
    ))
}

fn toml_datetime_to_py<'py>(
    py: Python<'py>,
    datetime: &fmt_toml::Datetime,
) -> PyResult<Bound<'py, PyAny>> {
    let microsecond = datetime.nanosecond / 1000;
    match datetime.kind {
        fmt_toml::DatetimeKind::Offset => {
            let offset = datetime.offset_seconds.unwrap_or(0);
            let delta =
                PyDelta::new(py, 0, offset, 0, true).map_err(unrepresentable_toml_datetime)?;
            let tz = PyTzInfo::fixed_offset(py, delta).map_err(unrepresentable_toml_datetime)?;
            let value = PyDateTime::new(
                py,
                datetime.year,
                datetime.month,
                datetime.day,
                datetime.hour,
                datetime.minute,
                datetime.second,
                microsecond,
                Some(&tz),
            )
            .map_err(unrepresentable_toml_datetime)?;
            Ok(value.into_any())
        }
        fmt_toml::DatetimeKind::LocalDateTime => {
            let value = PyDateTime::new(
                py,
                datetime.year,
                datetime.month,
                datetime.day,
                datetime.hour,
                datetime.minute,
                datetime.second,
                microsecond,
                None,
            )
            .map_err(unrepresentable_toml_datetime)?;
            Ok(value.into_any())
        }
        fmt_toml::DatetimeKind::Date => {
            let value = PyDate::new(py, datetime.year, datetime.month, datetime.day)
                .map_err(unrepresentable_toml_datetime)?;
            Ok(value.into_any())
        }
        fmt_toml::DatetimeKind::Time => {
            let value = PyTime::new(
                py,
                datetime.hour,
                datetime.minute,
                datetime.second,
                microsecond,
                None,
            )
            .map_err(unrepresentable_toml_datetime)?;
            Ok(value.into_any())
        }
    }
}

fn datetime_to_toml(datetime: &Bound<'_, PyDateTime>) -> PyResult<fmt_toml::Datetime> {
    let offset = datetime.call_method0("utcoffset")?;
    let (kind, offset_seconds) = if offset.is_none() {
        (fmt_toml::DatetimeKind::LocalDateTime, None)
    } else {
        let total: f64 = offset.call_method0("total_seconds")?.extract()?;
        if !total.is_finite() || total.fract() != 0.0 || (total as i64) % 60 != 0 {
            return Err(MoxmlError::new_err(
                "TOML datetime offsets must be whole minutes",
            ));
        }
        if total.abs() > 23.0 * 3600.0 + 59.0 * 60.0 {
            return Err(MoxmlError::new_err(
                "TOML datetime offsets must be within -23:59 and +23:59",
            ));
        }
        (fmt_toml::DatetimeKind::Offset, Some(total as i32))
    };
    Ok(fmt_toml::Datetime {
        kind,
        year: datetime.get_year(),
        month: datetime.get_month(),
        day: datetime.get_day(),
        hour: datetime.get_hour(),
        minute: datetime.get_minute(),
        second: datetime.get_second(),
        nanosecond: datetime.get_microsecond() * 1000,
        offset_seconds,
    })
}

fn py_to_toml_table(dict: &Bound<'_, PyDict>, depth: usize) -> PyResult<fmt_toml::Table> {
    let mut entries = Vec::with_capacity(dict.len());
    for (key, item) in dict.iter() {
        let Ok(py_key) = key.cast::<PyString>() else {
            return Err(PyTypeError::new_err(format!(
                "TOML table keys must be str (got {})",
                py_type_name(&key)
            )));
        };
        entries.push((
            py_key.to_str()?.to_owned(),
            py_to_toml_value(&item, depth + 1)?,
        ));
    }
    Ok(fmt_toml::Table::from_entries(entries))
}

/// A Python value as a `teptris::Value`. TOML has no null: `None`
/// raises `TypeError`; integers must fit in i64; mapping keys must be
/// str; datetimes map to the four TOML datetime shapes.
fn py_to_toml_value(obj: &Bound<'_, PyAny>, depth: usize) -> PyResult<fmt_toml::Value> {
    if depth > MAX_VALUE_DEPTH {
        return Err(MoxmlError::new_err(format!(
            "TOML value nesting exceeds {MAX_VALUE_DEPTH} levels"
        )));
    }
    if obj.is_none() {
        return Err(PyTypeError::new_err(
            "TOML has no null value; None is not representable",
        ));
    }
    if let Ok(flag) = obj.cast::<PyBool>() {
        return Ok(fmt_toml::Value::Boolean(flag.is_true()));
    }
    if let Ok(number) = obj.cast::<PyInt>() {
        return match number.extract::<i64>() {
            Ok(value) => Ok(fmt_toml::Value::Integer(value)),
            Err(_) => Err(MoxmlError::new_err(
                "TOML integers must fit in a signed 64-bit range",
            )),
        };
    }
    if let Ok(number) = obj.cast::<PyFloat>() {
        return Ok(fmt_toml::Value::Float(number.value()));
    }
    if let Ok(text) = obj.cast::<PyString>() {
        return Ok(fmt_toml::Value::String(text.to_str()?.to_owned()));
    }
    if let Ok(datetime) = obj.cast::<PyDateTime>() {
        return Ok(fmt_toml::Value::Datetime(datetime_to_toml(datetime)?));
    }
    if let Ok(date) = obj.cast::<PyDate>() {
        return Ok(fmt_toml::Value::Datetime(fmt_toml::Datetime {
            kind: fmt_toml::DatetimeKind::Date,
            year: date.get_year(),
            month: date.get_month(),
            day: date.get_day(),
            hour: 0,
            minute: 0,
            second: 0,
            nanosecond: 0,
            offset_seconds: None,
        }));
    }
    if let Ok(time) = obj.cast::<PyTime>() {
        if time.get_tzinfo().is_some() {
            return Err(MoxmlError::new_err(
                "TOML local times cannot carry a timezone offset",
            ));
        }
        return Ok(fmt_toml::Value::Datetime(fmt_toml::Datetime {
            kind: fmt_toml::DatetimeKind::Time,
            year: 0,
            month: 0,
            day: 0,
            hour: time.get_hour(),
            minute: time.get_minute(),
            second: time.get_second(),
            nanosecond: time.get_microsecond() * 1000,
            offset_seconds: None,
        }));
    }
    if let Ok(list) = obj.cast::<PyList>() {
        let mut items = Vec::with_capacity(list.len());
        for item in list.iter() {
            items.push(py_to_toml_value(&item, depth + 1)?);
        }
        return Ok(fmt_toml::Value::Array(items));
    }
    if let Ok(tuple) = obj.cast::<PyTuple>() {
        let mut items = Vec::with_capacity(tuple.len());
        for item in tuple.iter() {
            items.push(py_to_toml_value(&item, depth + 1)?);
        }
        return Ok(fmt_toml::Value::Array(items));
    }
    if let Ok(dict) = obj.cast::<PyDict>() {
        return Ok(fmt_toml::Value::Table(py_to_toml_table(dict, depth)?));
    }
    Err(unsupported_value("TOML", obj))
}

/// A TOML document is a table at the top level.
fn py_to_toml_root(obj: &Bound<'_, PyAny>) -> PyResult<fmt_toml::Value> {
    let Some(dict) = obj.cast::<PyDict>().ok() else {
        return Err(PyTypeError::new_err(format!(
            "TOML documents are tables at the top level; got {}",
            py_type_name(obj)
        )));
    };
    Ok(fmt_toml::Value::Table(py_to_toml_table(dict, 0)?))
}

/// Parses a YAML 1.2 document into Python values (dict, list, str,
/// int, float, bool, None). Timestamps stay ISO strings (the YAML 1.2
/// core schema types no timestamps) and explicit tags resolve to their
/// inner value. An empty or comment-only stream (no document at all)
/// raises `MoxmlError`; a multi-document stream answers its first
/// document (use `parse_yaml_all` for the whole stream).
#[pyfunction]
fn parse_yaml<'py>(py: Python<'py>, input: &str) -> PyResult<Bound<'py, PyAny>> {
    match fmt_yaml::parse(input) {
        Ok(value) => engine_value_to_py(py, &value),
        Err(error) => {
            // The empty-stream verdict (NULL document, OK status)
            // reaches the single-document face as a status-less error;
            // name it instead of surfacing the engine's bare code.
            if matches!(fmt_yaml::parse_stream(input), Ok(documents) if documents.is_empty()) {
                return Err(MoxmlError::new_err("empty YAML stream: no document"));
            }
            Err(engine_err(py, error))
        }
    }
}

/// Parses a multi-document YAML stream into a list of documents (one
/// entry per `---` document; an empty document is None).
#[pyfunction]
fn parse_yaml_all<'py>(py: Python<'py>, input: &str) -> PyResult<Bound<'py, PyList>> {
    let values = fmt_yaml::parse_stream(input).map_err(|e| engine_err(py, e))?;
    let documents = PyList::empty(py);
    for value in &values {
        documents.append(engine_value_to_py(py, value)?)?;
    }
    Ok(documents)
}

/// Serializes a Python value to YAML (`yeptris::to_string`).
/// datetime/date/time values serialize as ISO 8601 strings.
#[pyfunction]
fn serialize_yaml(py: Python<'_>, value: &Bound<'_, PyAny>) -> PyResult<String> {
    let value = py_to_engine_value(value, TextFormat::Yaml, 0)?;
    fmt_yaml::serialize(&value).map_err(|e| engine_err(py, e))
}

/// Serializes a list of Python values as a multi-document YAML stream
/// (`moxml::yaml::write_documents`): every document carries an explicit
/// `---` start marker and the stream ends with a newline.
#[pyfunction]
fn serialize_yaml_all(py: Python<'_>, values: &Bound<'_, PyAny>) -> PyResult<String> {
    let list = values
        .cast::<PyList>()
        .map_err(|_| PyTypeError::new_err("serialize_yaml_all expects a list of documents"))?;
    let mut documents = Vec::with_capacity(list.len());
    for item in list.iter() {
        documents.push(py_to_engine_value(&item, TextFormat::Yaml, 0)?);
    }
    fmt_yaml::write_documents(&documents, &fmt_yaml::EmitOptions::new())
        .map_err(|e| engine_err(py, e))
}

// -- JSON face (moxml::json): strict policy, raw tokens, JSON Lines --------

fn json_span_to_py<'py>(py: Python<'py>, span: &moxml::json::Span) -> PyResult<Bound<'py, PyDict>> {
    let entry = PyDict::new(py);
    entry.set_item("start", span.start)?;
    entry.set_item("end", span.end)?;
    entry.set_item("line", span.line)?;
    entry.set_item("column", span.column)?;
    entry.set_item("end_line", span.end_line)?;
    entry.set_item("end_column", span.end_column)?;
    Ok(entry)
}

fn json_token_kind_name(kind: moxml::json::RawTokenKind) -> &'static str {
    match kind {
        moxml::json::RawTokenKind::String => "string",
        moxml::json::RawTokenKind::Number => "number",
    }
}

fn json_token_to_py<'py>(
    py: Python<'py>,
    token: &moxml::json::RawToken,
) -> PyResult<Bound<'py, PyDict>> {
    let entry = PyDict::new(py);
    entry.set_item("kind", json_token_kind_name(token.kind))?;
    entry.set_item("raw", &token.raw)?;
    entry.set_item("path", &token.path)?;
    entry.set_item("key", token.key)?;
    entry.set_item("span", json_span_to_py(py, &token.span)?)?;
    Ok(entry)
}

fn json_tokens_to_py<'py>(
    py: Python<'py>,
    tokens: &[moxml::json::RawToken],
) -> PyResult<Bound<'py, PyList>> {
    let list = PyList::empty(py);
    for token in tokens {
        list.append(json_token_to_py(py, token)?)?;
    }
    Ok(list)
}

fn json_strict_err(py: Python<'_>, error: moxml::json::JsonError) -> PyErr {
    let line = (error.line > 0).then_some(error.line);
    let column = (error.column > 0).then_some(error.column);
    let err = position_err(py, error.message.clone(), error.offset, line, column);
    let value = err.value(py);
    if let Some(path) = &error.path {
        let _ = value.setattr("path", path);
    }
    if let Some(duplicate) = &error.duplicate {
        let _ = value.setattr("key", &duplicate.key);
        let dict = PyDict::new(py);
        let _ = dict.set_item("key", &duplicate.key);
        let _ = dict.set_item("path", &duplicate.path);
        if let Ok(span) = json_span_to_py(py, &duplicate.first) {
            let _ = dict.set_item("first", span);
        }
        if let Ok(span) = json_span_to_py(py, &duplicate.second) {
            let _ = dict.set_item("second", span);
        }
        let _ = value.setattr("duplicate", dict);
    }
    err
}

fn json_lines_err(py: Python<'_>, error: moxml::json::JsonLinesError) -> PyErr {
    use moxml::json::JsonLinesError::*;
    match error {
        Json { line, error } => {
            let err = json_strict_err(py, error);
            let _ = err.value(py).setattr("line", line);
            err
        }
        BlankLine { line, span } => position_err(
            py,
            format!("blank line {line} is not allowed in the JSON Lines stream"),
            Some(span.start),
            Some(line),
            None,
        ),
        LineTooLong { line, limit } => position_err(
            py,
            format!("JSON Lines line {line} exceeds the {limit}-byte limit"),
            None,
            Some(line),
            None,
        ),
        DocumentLimit { limit } => MoxmlError::new_err(format!(
            "JSON Lines stream exceeds the {limit}-document limit"
        )),
    }
}

fn json_non_finite_policy(name: &str) -> PyResult<moxml::json::NonFinitePolicy> {
    match name {
        "reject" => Ok(moxml::json::NonFinitePolicy::Reject),
        "allow" => Ok(moxml::json::NonFinitePolicy::Allow),
        other => Err(PyValueError::new_err(format!(
            "non_finite must be 'reject' or 'allow' (got {other:?})"
        ))),
    }
}

/// Parses strict RFC 8259 JSON into Python values (`moxml::json`). By
/// default duplicate object keys fold to the last value (the engine's
/// mapping semantics, unchanged). Keyword options:
/// - `reject_duplicate_keys=True` runs the strict policy
///   (`moxml::json::parse_document`, `DuplicateKeys::Reject`): a repeated
///   key raises `MoxmlError` with `line`/`column`/`offset`, `path`,
///   `key` and a `duplicate` dict (`key`, `path`, `first`, `second`
///   spans);
/// - `non_finite="allow"` accepts the engine's JSON5 spellings
///   (`NaN`, `Infinity`, ...), the default `"reject"` keeps RFC 8259;
/// - `max_depth` caps container nesting.
#[pyfunction]
#[pyo3(signature = (input, *, reject_duplicate_keys=false, non_finite="reject", max_depth=None))]
fn parse_json<'py>(
    py: Python<'py>,
    input: &str,
    reject_duplicate_keys: bool,
    non_finite: &str,
    max_depth: Option<usize>,
) -> PyResult<Bound<'py, PyAny>> {
    let policy = json_non_finite_policy(non_finite)?;
    if !reject_duplicate_keys
        && policy == moxml::json::NonFinitePolicy::Reject
        && max_depth.is_none()
    {
        let value = fmt_json::parse(input).map_err(|e| json_err(py, e, input))?;
        return engine_value_to_py(py, &value);
    }
    let mut options = moxml::json::ParseOptions::new()
        .with_duplicate_keys(if reject_duplicate_keys {
            moxml::json::DuplicateKeys::Reject
        } else {
            moxml::json::DuplicateKeys::LastWins
        })
        .with_non_finite(policy);
    if let Some(depth) = max_depth {
        options = options.with_max_depth(depth);
    }
    let document =
        moxml::json::parse_document(input, &options).map_err(|e| json_strict_err(py, e))?;
    engine_value_to_py(py, &document.value)
}

/// Serializes a Python value to JSON (`moxml::json::serialize`; the
/// engine's byte-minimal form, with a trailing newline after a
/// container root). `non_finite="reject"` refuses `NaN`/`Infinity`
/// (RFC 8259 has no spelling for them); the default `"allow"` keeps the
/// engine's `.nan`/`.inf` string spelling.
#[pyfunction]
#[pyo3(signature = (value, *, non_finite="allow"))]
fn serialize_json(py: Python<'_>, value: &Bound<'_, PyAny>, non_finite: &str) -> PyResult<String> {
    let value = py_to_engine_value(value, TextFormat::Json, 0)?;
    match non_finite {
        "allow" => fmt_json::serialize(&value).map_err(|e| engine_err(py, e)),
        "reject" => fmt_json::serialize_strict(&value).map_err(|e| json_strict_err(py, e)),
        other => Err(PyValueError::new_err(format!(
            "non_finite must be 'reject' or 'allow' (got {other:?})"
        ))),
    }
}

#[derive(Clone)]
struct JsonTokenData {
    kind: &'static str,
    raw: String,
    path: String,
    key: bool,
    span: moxml::json::Span,
}

/// One parsed JSON document: the value plus the raw number/string
/// tokens (exact source lexeme, span, JSON Pointer path, key flag) when
/// requested. A snapshot owned by Python.
#[pyclass(name = "JsonDocument")]
pub struct JsonDocument {
    value: yeptris::Value,
    tokens: Vec<JsonTokenData>,
}

#[pymethods]
impl JsonDocument {
    /// Parses one JSON document with the strict policy. Duplicate keys
    /// are rejected by default (`reject_duplicate_keys=True`, the
    /// moxml::json default); `raw_tokens=True` captures every string and
    /// number lexeme.
    #[staticmethod]
    #[pyo3(signature = (input, *, reject_duplicate_keys=true, non_finite="reject", raw_tokens=false, max_depth=None))]
    fn parse(
        py: Python<'_>,
        input: &str,
        reject_duplicate_keys: bool,
        non_finite: &str,
        raw_tokens: bool,
        max_depth: Option<usize>,
    ) -> PyResult<Self> {
        let policy = json_non_finite_policy(non_finite)?;
        let mut options = moxml::json::ParseOptions::new()
            .with_duplicate_keys(if reject_duplicate_keys {
                moxml::json::DuplicateKeys::Reject
            } else {
                moxml::json::DuplicateKeys::LastWins
            })
            .with_non_finite(policy)
            .with_raw_tokens(raw_tokens);
        if let Some(depth) = max_depth {
            options = options.with_max_depth(depth);
        }
        let document =
            moxml::json::parse_document(input, &options).map_err(|e| json_strict_err(py, e))?;
        let tokens = document
            .tokens
            .iter()
            .map(|token| JsonTokenData {
                kind: json_token_kind_name(token.kind),
                raw: token.raw.clone(),
                path: token.path.clone(),
                key: token.key,
                span: token.span,
            })
            .collect();
        Ok(JsonDocument {
            value: document.value,
            tokens,
        })
    }

    /// The parsed value as Python objects.
    #[getter]
    fn value<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        engine_value_to_py(py, &self.value)
    }

    /// The captured raw tokens (empty unless `raw_tokens=True`).
    #[getter]
    fn tokens<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyList>> {
        let list = PyList::empty(py);
        for token in &self.tokens {
            let entry = PyDict::new(py);
            entry.set_item("kind", token.kind)?;
            entry.set_item("raw", &token.raw)?;
            entry.set_item("path", &token.path)?;
            entry.set_item("key", token.key)?;
            entry.set_item("span", json_span_to_py(py, &token.span)?)?;
            list.append(entry)?;
        }
        Ok(list)
    }

    fn __repr__(&self) -> String {
        format!("<moxml.JsonDocument tokens={}>", self.tokens.len())
    }
}

/// Parses a JSON Lines stream (one JSON document per line) into a list
/// of dicts `{"line", "span", "value", "tokens"}` over
/// `moxml::json::parse_lines_with`. Duplicate keys are rejected by
/// default (the moxml::json default); `blank_lines="skip"|"reject"`,
/// `max_line_bytes` and `max_documents` carry the stream limits.
#[pyfunction]
#[pyo3(signature = (input, *, reject_duplicate_keys=true, non_finite="reject", raw_tokens=false, blank_lines="skip", max_line_bytes=None, max_documents=None, max_depth=None))]
#[allow(clippy::too_many_arguments)]
fn parse_json_lines<'py>(
    py: Python<'py>,
    input: &str,
    reject_duplicate_keys: bool,
    non_finite: &str,
    raw_tokens: bool,
    blank_lines: &str,
    max_line_bytes: Option<usize>,
    max_documents: Option<usize>,
    max_depth: Option<usize>,
) -> PyResult<Bound<'py, PyList>> {
    let policy = json_non_finite_policy(non_finite)?;
    let blank = match blank_lines {
        "skip" => moxml::json::BlankLines::Skip,
        "reject" => moxml::json::BlankLines::Reject,
        other => {
            return Err(PyValueError::new_err(format!(
                "blank_lines must be 'skip' or 'reject' (got {other:?})"
            )))
        }
    };
    let mut parse = moxml::json::ParseOptions::new()
        .with_duplicate_keys(if reject_duplicate_keys {
            moxml::json::DuplicateKeys::Reject
        } else {
            moxml::json::DuplicateKeys::LastWins
        })
        .with_non_finite(policy)
        .with_raw_tokens(raw_tokens);
    if let Some(depth) = max_depth {
        parse = parse.with_max_depth(depth);
    }
    let options = moxml::json::JsonLinesOptions {
        parse,
        blank_lines: blank,
        max_line_bytes,
        max_documents,
    };
    let lines =
        moxml::json::parse_lines_with(input, &options).map_err(|e| json_lines_err(py, e))?;
    let list = PyList::empty(py);
    for line in &lines {
        let entry = PyDict::new(py);
        entry.set_item("line", line.line)?;
        entry.set_item("span", json_span_to_py(py, &line.span)?)?;
        entry.set_item("value", engine_value_to_py(py, &line.value)?)?;
        entry.set_item("tokens", json_tokens_to_py(py, &line.tokens)?)?;
        list.append(entry)?;
    }
    Ok(list)
}

/// Parses a TOML document into a Python dict (`moxml::toml` over
/// teptris); the four datetime shapes become datetime.datetime /
/// datetime.date / datetime.time objects. `strict_toml_1_0=True`
/// selects the strict TOML 1.0 grammar (rejecting TOML 1.1-only
/// constructs); the default is the TOML 1.1 superset.
#[pyfunction]
#[pyo3(signature = (input, *, strict_toml_1_0=false))]
fn parse_toml<'py>(
    py: Python<'py>,
    input: &str,
    strict_toml_1_0: bool,
) -> PyResult<Bound<'py, PyAny>> {
    let options = fmt_toml::LoadOptions::strict_toml_1_0(strict_toml_1_0);
    let value = fmt_toml::parse_with(input, &options).map_err(|e| toml_err(py, e))?;
    toml_value_to_py(py, &value)
}

/// Serializes a top-level Python dict to TOML (`moxml::toml::serialize`).
/// Datetimes map to the four TOML datetime shapes; `None` and non-str
/// table keys raise TypeError (TOML has neither null nor non-string
/// keys).
#[pyfunction]
fn serialize_toml(py: Python<'_>, value: &Bound<'_, PyAny>) -> PyResult<String> {
    let value = py_to_toml_root(value)?;
    fmt_toml::serialize(&value).map_err(|e| toml_err(py, e))
}

/// Multi-error TOML diagnostics (`moxml::toml::diagnostics_with`): every
/// error the statement-recovery pass confirms, in source order (`[]`
/// for a valid document). Each dict carries `status`, 1-based
/// `line`/`column`, `message` and the byte `span` `(start, end)`.
#[pyfunction]
#[pyo3(signature = (input, *, strict_toml_1_0=false))]
fn validate_toml<'py>(
    py: Python<'py>,
    input: &str,
    strict_toml_1_0: bool,
) -> PyResult<Bound<'py, PyList>> {
    let options = fmt_toml::LoadOptions::strict_toml_1_0(strict_toml_1_0);
    let diagnostics = fmt_toml::diagnostics_with(input.as_bytes(), &options);
    let list = PyList::empty(py);
    for diagnostic in &diagnostics {
        let entry = PyDict::new(py);
        entry.set_item("status", diagnostic.status)?;
        entry.set_item("line", diagnostic.line)?;
        entry.set_item("column", diagnostic.column)?;
        entry.set_item("message", &diagnostic.message)?;
        entry.set_item("span", (diagnostic.span.0, diagnostic.span.1))?;
        list.append(entry)?;
    }
    Ok(list)
}

/// Infers a JSON Schema 2020-12 document from TOML text
/// (`moxml::toml_schema::infer_schema_from_text`): tables become
/// objects, arrays of tables merge into an array of objects, datetimes
/// map to `{"type": "string", "x-toml-datetime": ...}`.
#[pyfunction]
fn infer_toml_schema<'py>(py: Python<'py>, input: &str) -> PyResult<Bound<'py, PyAny>> {
    let schema = moxml::toml_schema::infer_schema_from_text(input)
        .map_err(|error| MoxmlError::new_err(error.to_string()))?;
    json_value_to_py(py, &schema)
}

/// The runtime capability report: the faces this binding serves, under
/// the model's capability names (the same key set on every runtime).
/// Delegates to moxml-rs's `capabilities::capabilities()` so the
/// binding never keeps a second, divergent copy of the answers.
#[pyfunction]
fn capabilities<'py>(py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
    let report = PyDict::new(py);
    for (key, served) in moxml::capabilities::capabilities() {
        report.set_item(key, served)?;
    }
    Ok(report)
}

fn unified_err(error: rs_unified::Error) -> PyErr {
    MoxmlError::new_err(error.to_string())
}

fn unified_format(name: &str) -> PyResult<RsUnifiedFormat> {
    RsUnifiedFormat::parse(name).ok_or_else(|| {
        PyValueError::new_err(format!(
            "unknown unified format {name:?}; expected xml, html, json, yaml or toml"
        ))
    })
}

fn unified_input_str(input: &Bound<'_, PyAny>) -> PyResult<String> {
    if let Ok(text) = input.cast::<PyString>() {
        return Ok(text.to_str()?.to_string());
    }
    if let Ok(bytes) = input.cast::<PyBytes>() {
        return String::from_utf8(bytes.as_bytes().to_vec())
            .map_err(|_| PyValueError::new_err("unified input bytes must be valid UTF-8"));
    }
    Err(PyTypeError::new_err("input must be str or bytes"))
}

fn unified_value_to_py(py: Python<'_>, value: &RsUnifiedValue) -> PyResult<Py<PyAny>> {
    Ok(match value {
        RsUnifiedValue::Null => py.None(),
        RsUnifiedValue::Bool(b) => (*b).into_py_any(py)?,
        RsUnifiedValue::Integer(i) => (*i).into_py_any(py)?,
        RsUnifiedValue::Unsigned(u) => (*u).into_py_any(py)?,
        RsUnifiedValue::Float(f) => (*f).into_py_any(py)?,
        RsUnifiedValue::String(text) => text.as_str().into_py_any(py)?,
        RsUnifiedValue::Array(items) => {
            let list = PyList::empty(py);
            for item in items {
                list.append(unified_value_to_py(py, item)?)?;
            }
            list.into_any().unbind()
        }
        RsUnifiedValue::Object(entries) => {
            let dict = PyDict::new(py);
            for (key, item) in entries {
                dict.set_item(key, unified_value_to_py(py, item)?)?;
            }
            dict.into_any().unbind()
        }
    })
}

fn unified_query_to_py(py: Python<'_>, result: RsUnifiedQueryResult) -> PyResult<Py<PyAny>> {
    match result {
        RsUnifiedQueryResult::XPath(value) => Ok(xpath_result_to_py(py, value)?.into_any()),
        RsUnifiedQueryResult::Pointer(value) => match value {
            Some(value) => unified_value_to_py(py, &value),
            None => Ok(py.None()),
        },
        RsUnifiedQueryResult::JsonPath(values) => {
            let list = PyList::empty(py);
            for value in &values {
                list.append(unified_value_to_py(py, value)?)?;
            }
            Ok(list.into_any().unbind())
        }
    }
}

/// A document in any of the five moxml formats (XML, HTML, JSON, YAML,
/// TOML) over the unified value model. Projections, queries, canonical
/// forms, digests and structured diffs work across formats.
#[pyclass(name = "UnifiedDocument")]
pub struct UnifiedDocument {
    inner: RsUnifiedDocument,
}

#[pymethods]
impl UnifiedDocument {
    /// Parses input of an explicit unified format ("xml", "html", "json",
    /// "yaml" or "toml").
    #[staticmethod]
    fn parse(format: &str, input: &Bound<'_, PyAny>) -> PyResult<UnifiedDocument> {
        let fmt = unified_format(format)?;
        let inner = if let Ok(text) = input.cast::<PyString>() {
            RsUnifiedDocument::parse(fmt, text.to_str()?).map_err(unified_err)?
        } else if let Ok(bytes) = input.cast::<PyBytes>() {
            RsUnifiedDocument::parse_bytes(fmt, bytes.as_bytes()).map_err(unified_err)?
        } else {
            return Err(PyTypeError::new_err("input must be str or bytes"));
        };
        Ok(UnifiedDocument { inner })
    }

    /// Detects the format and parses the input.
    #[staticmethod]
    fn parse_auto(input: &Bound<'_, PyAny>) -> PyResult<UnifiedDocument> {
        let text = unified_input_str(input)?;
        let inner = RsUnifiedDocument::parse_auto(&text).map_err(unified_err)?;
        Ok(UnifiedDocument { inner })
    }

    /// The document's format name.
    #[getter]
    fn format(&self) -> &'static str {
        self.inner.format().as_str()
    }

    /// Serializes in the document's own format.
    fn serialize(&self) -> PyResult<String> {
        self.inner.serialize().map_err(unified_err)
    }

    fn to_xml(&self) -> PyResult<String> {
        self.inner.to_xml().map_err(unified_err)
    }

    fn to_html(&self) -> PyResult<String> {
        self.inner.to_html().map_err(unified_err)
    }

    fn to_json(&self) -> PyResult<String> {
        self.inner.to_json().map_err(unified_err)
    }

    fn to_yaml(&self) -> PyResult<String> {
        self.inner.to_yaml().map_err(unified_err)
    }

    fn to_toml(&self) -> PyResult<String> {
        self.inner.to_toml().map_err(unified_err)
    }

    /// Projects the document into another unified format.
    fn project(&self, target: &str) -> PyResult<UnifiedDocument> {
        let fmt = unified_format(target)?;
        let inner = self.inner.project(fmt).map_err(unified_err)?;
        Ok(UnifiedDocument { inner })
    }

    /// The document as a Python value (None/bool/int/float/str/list/dict).
    fn to_value(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        let value = self.inner.to_value().map_err(unified_err)?;
        unified_value_to_py(py, &value)
    }

    /// Returns the XML/HTML arena document when this is an XML/HTML
    /// document.
    fn as_document(&self) -> PyResult<Document> {
        self.inner
            .as_document()
            .cloned()
            .map(|inner| Document { inner })
            .ok_or_else(|| {
                PyValueError::new_err(format!(
                    "document is {} not XML/HTML",
                    self.inner.format().as_str()
                ))
            })
    }

    /// RFC 6901 JSON Pointer query over the unified value tree.
    fn pointer(&self, py: Python<'_>, pointer: &str) -> PyResult<Py<PyAny>> {
        let value = self.inner.pointer(pointer).map_err(unified_err)?;
        match value {
            Some(value) => unified_value_to_py(py, &value),
            None => Ok(py.None()),
        }
    }

    /// Documented JSONPath subset query over the unified value tree.
    fn jsonpath(&self, py: Python<'_>, expression: &str) -> PyResult<Py<PyAny>> {
        let values = self.inner.jsonpath(expression).map_err(unified_err)?;
        let list = PyList::empty(py);
        for value in &values {
            list.append(unified_value_to_py(py, value)?)?;
        }
        Ok(list.into_any().unbind())
    }

    /// XPath over XML/HTML documents (returns XPathResult).
    #[pyo3(signature = (expression, *, namespaces=None))]
    fn xpath(
        &self,
        py: Python<'_>,
        expression: &str,
        namespaces: Option<&Bound<'_, PyDict>>,
    ) -> PyResult<Py<XPathResult>> {
        let map = namespaces_map(namespaces)?;
        let value = self.inner.xpath(expression, &map).map_err(unified_err)?;
        xpath_result_to_py(py, value)
    }

    /// Unified query dispatch ($... JSONPath; XPath for XML/HTML; JSON
    /// Pointer otherwise).
    fn query(&self, py: Python<'_>, expression: &str) -> PyResult<Py<PyAny>> {
        let result = self.inner.query(expression).map_err(unified_err)?;
        unified_query_to_py(py, result)
    }

    /// Canonical form in the document's format.
    fn canonicalize(&self) -> PyResult<String> {
        self.inner.canonicalize().map_err(unified_err)
    }

    /// Lowercase SHA-256 digest of the canonical form.
    fn canonical_digest(&self) -> PyResult<String> {
        self.inner.canonical_digest().map_err(unified_err)
    }

    /// Structured diff against another unified document: list of
    /// {path, kind: "added"|"removed"|"changed", old, new} dicts.
    fn diff(&self, py: Python<'_>, other: &UnifiedDocument) -> PyResult<Py<PyAny>> {
        let changes: Vec<RsUnifiedChange> = self.inner.diff(&other.inner).map_err(unified_err)?;
        let list = PyList::empty(py);
        for change in changes {
            let dict = PyDict::new(py);
            dict.set_item("path", &change.path)?;
            let kind = match change.kind {
                RsUnifiedChangeKind::Added => "added",
                RsUnifiedChangeKind::Removed => "removed",
                RsUnifiedChangeKind::Changed => "changed",
            };
            dict.set_item("kind", kind)?;
            match &change.old {
                Some(value) => dict.set_item("old", unified_value_to_py(py, value)?)?,
                None => dict.set_item("old", py.None())?,
            }
            match &change.new {
                Some(value) => dict.set_item("new", unified_value_to_py(py, value)?)?,
                None => dict.set_item("new", py.None())?,
            }
            list.append(dict)?;
        }
        Ok(list.into_any().unbind())
    }

    fn __repr__(&self) -> String {
        format!(
            "<moxml.UnifiedDocument format={}>",
            self.inner.format().as_str()
        )
    }
}

// -- Engine registry and format-face introspection -----------------------
//
// moxml-rs 0.1.28 lands the engine registry (moxml::engine_registry)
// and the engine-owned capability descriptors; the report below is the
// cross-runtime `moxml.engine-report/1` document.

fn json_value_to_py<'py>(
    py: Python<'py>,
    value: &serde_json::Value,
) -> PyResult<Bound<'py, PyAny>> {
    Ok(match value {
        serde_json::Value::Null => py.None().into_bound(py),
        serde_json::Value::Bool(flag) => PyBool::new(py, *flag).to_owned().into_any(),
        serde_json::Value::Number(number) => {
            if let Some(value) = number.as_i64() {
                value.into_bound_py_any(py)?
            } else if let Some(value) = number.as_u64() {
                value.into_bound_py_any(py)?
            } else {
                number.as_f64().unwrap_or(f64::NAN).into_bound_py_any(py)?
            }
        }
        serde_json::Value::String(text) => PyString::new(py, text).into_any(),
        serde_json::Value::Array(items) => {
            let list = PyList::empty(py);
            for item in items {
                list.append(json_value_to_py(py, item)?)?;
            }
            list.into_any()
        }
        serde_json::Value::Object(map) => {
            let dict = PyDict::new(py);
            for (key, item) in map {
                dict.set_item(key, json_value_to_py(py, item)?)?;
            }
            dict.into_any()
        }
    })
}

fn json_text_to_py<'py>(py: Python<'py>, text: &str) -> PyResult<Bound<'py, PyAny>> {
    let value: serde_json::Value = serde_json::from_str(text)
        .map_err(|error| MoxmlError::new_err(format!("engine JSON document: {error}")))?;
    json_value_to_py(py, &value)
}

/// The engine-registry capability-discovery report
/// (`moxml::engine_registry::engines()`, schema `moxml.engine-report/1`):
/// every registered engine's manifest, runtime and ABI status, and the
/// engine selected for each format with the `MOXML_ENGINE_<FORMAT>`
/// override applied.
#[pyfunction]
fn engines<'py>(py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
    let report = moxml::engines();
    json_text_to_py(py, &report.to_json())
}

/// Selects the engine for one format through the builtin registry
/// (`EngineRegistry::builtin().select`), honouring
/// `MOXML_ENGINE_<FORMAT>`: returns `{"format", "engine",
/// "implementation", "priority", "reason"}`. An unknown format, an
/// unavailable engine, or an override naming no available candidate
/// raises `MoxmlError` (no silent fallback).
#[pyfunction]
fn select_engine<'py>(py: Python<'py>, format: &str) -> PyResult<Bound<'py, PyAny>> {
    let registry = moxml::engine_registry::EngineRegistry::builtin();
    match registry.select(format) {
        Ok(selection) => {
            let value = serde_json::to_value(&selection)
                .map_err(|error| MoxmlError::new_err(error.to_string()))?;
            json_value_to_py(py, &value)
        }
        Err(error) => Err(MoxmlError::new_err(error.to_string())),
    }
}

fn face_entry<'py>(
    py: Python<'py>,
    served: bool,
    blocker: Option<&str>,
    note: Option<&str>,
) -> PyResult<Bound<'py, PyDict>> {
    let entry = PyDict::new(py);
    entry.set_item("served", served)?;
    entry.set_item("blocker", blocker)?;
    entry.set_item("note", note)?;
    Ok(entry)
}

fn capability_dict<'py>(
    py: Python<'py>,
    face: &str,
    engine: &str,
    supported: bool,
    blockers: &[&str],
) -> PyResult<Bound<'py, PyDict>> {
    let entry = PyDict::new(py);
    entry.set_item("face", face)?;
    entry.set_item("engine", engine)?;
    entry.set_item("supported", supported)?;
    entry.set_item("blockers", blockers.to_vec())?;
    Ok(entry)
}

/// The RDF face capability (`moxml::rdf::capability`): the engine name,
/// whether the face is served (false until leptris/reptirs lands) and
/// the tracked blockers.
#[pyfunction]
fn rdf_capability<'py>(py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
    let capability = moxml::rdf::capability();
    capability_dict(
        py,
        capability.face,
        capability.engine,
        capability.supported,
        capability.blockers,
    )
}

/// The JSON-LD face capability (`moxml::jsonld::capability`).
#[pyfunction]
fn jsonld_capability<'py>(py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
    let capability = moxml::jsonld::capability();
    capability_dict(
        py,
        capability.face,
        capability.engine,
        capability.supported,
        capability.blockers,
    )
}

/// The SHACL face capability (`moxml::shacl::capability`).
#[pyfunction]
fn shacl_capability<'py>(py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
    let capability = moxml::shacl::capability();
    capability_dict(
        py,
        capability.face,
        capability.engine,
        capability.supported,
        capability.blockers,
    )
}

/// The ShEx face capability (`moxml::shacl::shex_capability`).
#[pyfunction]
fn shex_capability<'py>(py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
    let capability = moxml::shacl::shex_capability();
    capability_dict(
        py,
        capability.face,
        capability.engine,
        capability.supported,
        capability.blockers,
    )
}

/// The package face engine availability (`moxml::package::engine`): the
/// engine name, whether a package engine is linked (false until
/// leptris/leptris#2689 lands) and the tracked blocker.
#[pyfunction]
fn package_capability<'py>(py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
    let availability = moxml::package::engine();
    let entry = PyDict::new(py);
    entry.set_item("face", "package")?;
    entry.set_item("engine", availability.engine)?;
    entry.set_item("supported", availability.supported)?;
    entry.set_item("blocker", availability.blocker)?;
    entry.set_item("blockers", vec![availability.blocker])?;
    Ok(entry)
}

fn blockers_joined(blockers: &[&str]) -> String {
    blockers.join(", ")
}

/// The format-face inventory: served faces and the blocked faces with
/// the owning blockers, read from the moxml-rs 0.1.28 faces themselves
/// (capability functions). A blocked face is never shimmed in Python.
#[pyfunction]
fn format_faces<'py>(py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
    let report = PyDict::new(py);
    report.set_item(
        "json",
        face_entry(
            py,
            true,
            None,
            Some("strict RFC 8259 parse (duplicate-key rejection, raw tokens, non-finite policy), engine JSON writer, JSON Lines"),
        )?,
    )?;
    report.set_item(
        "json_duplicate_key_rejection",
        face_entry(
            py,
            true,
            None,
            Some("parse_json(..., reject_duplicate_keys=True) / JsonDocument.parse over moxml::json::parse_document"),
        )?,
    )?;
    report.set_item(
        "jsonl",
        face_entry(
            py,
            true,
            None,
            Some("parse_json_lines over moxml::json::parse_lines_with: per-line spans, blank-line policy, limits"),
        )?,
    )?;
    report.set_item(
        "yaml",
        face_entry(
            py,
            true,
            None,
            Some("YAML 1.2 parse/serialize and multi-document streams"),
        )?,
    )?;
    report.set_item(
        "yaml_document_model",
        face_entry(
            py,
            true,
            None,
            Some("YamlDocument/YamlNode over moxml::yaml::parse_documents_with: tags, tag_id, anchors/aliases, merge keys, explicit markers, styles, spans, schema, limits"),
        )?,
    )?;
    report.set_item(
        "yaml_events",
        face_entry(
            py,
            true,
            None,
            Some("event stream with document markers, anchors/aliases, tags and marks"),
        )?,
    )?;
    report.set_item(
        "toml",
        face_entry(
            py,
            true,
            None,
            Some("TOML 1.1 parse/serialize with the optional strict TOML 1.0 grammar"),
        )?,
    )?;
    report.set_item(
        "toml_document_model",
        face_entry(
            py,
            true,
            None,
            Some("TomlDocument over moxml::toml: key-path lookup, sourcemap/spans, diagnostics, canonical re-emit, format-preserving edits, string style hook"),
        )?,
    )?;
    report.set_item(
        "toml_schema",
        face_entry(
            py,
            true,
            None,
            Some("JSON Schema 2020-12 over TOML (moxml::toml_schema): validate and infer schema"),
        )?,
    )?;
    report.set_item(
        "cbor",
        face_entry(
            py,
            true,
            None,
            Some("RFC 8949 decode/encode over moxml::cbor: strict decode, canonical encode, diagnostic notation"),
        )?,
    )?;
    report.set_item(
        "cbor_canonical_encode",
        face_entry(
            py,
            true,
            None,
            Some("moxml::cbor::encode_with(EncodeOptions::canonical(true)): RFC 8949 section 4.2.1 by default"),
        )?,
    )?;
    report.set_item(
        "jsonschema",
        face_entry(
            py,
            true,
            None,
            Some("JSON Schema draft 2020-12 compile/validate over moxml::jsonschema"),
        )?,
    )?;
    report.set_item(
        "schema_introspection",
        face_entry(
            py,
            true,
            None,
            Some("moxml::introspection: introspect_xsd/json_schema/toml/schematron and the versioned SchemaDescription (moxml.schema-introspection/1); DTD introspection"),
        )?,
    )?;
    report.set_item(
        "dtd",
        face_entry(
            py,
            true,
            None,
            Some("moxml::dtd: Dtd parse/validate, validate_internal_subset, introspect_dtd"),
        )?,
    )?;
    report.set_item(
        "engine_selection_registry",
        face_entry(
            py,
            true,
            None,
            Some("moxml::engine_registry: capability manifests, per-format selection, MOXML_ENGINE_<FORMAT> override and ABI check (engines(), select_engine())"),
        )?,
    )?;
    let jsonld = moxml::jsonld::capability();
    report.set_item(
        "jsonld",
        face_entry(
            py,
            false,
            Some("leptris/reptirs#2"),
            Some(&format!(
                "blocked: {} (engine {})",
                blockers_joined(jsonld.blockers),
                jsonld.engine
            )),
        )?,
    )?;
    let rdf = moxml::rdf::capability();
    report.set_item(
        "rdf",
        face_entry(
            py,
            false,
            Some("leptris/reptirs#1"),
            Some(&format!(
                "blocked: {} (engine {})",
                blockers_joined(rdf.blockers),
                rdf.engine
            )),
        )?,
    )?;
    let package = moxml::package::engine();
    report.set_item(
        "package",
        face_entry(
            py,
            false,
            Some(package.blocker),
            Some("ZIP/OOXML/ODF/EPUB package engine is not linked yet (moxml::package::supported() == false)"),
        )?,
    )?;
    let shacl = moxml::shacl::capability();
    report.set_item(
        "shacl",
        face_entry(
            py,
            false,
            Some("leptris/reptirs#3"),
            Some(&format!(
                "blocked: {} (engine {})",
                blockers_joined(shacl.blockers),
                shacl.engine
            )),
        )?,
    )?;
    let shex = moxml::shacl::shex_capability();
    report.set_item(
        "shex",
        face_entry(
            py,
            false,
            Some("leptris/reptirs#3"),
            Some(&format!(
                "blocked: {} (engine {})",
                blockers_joined(shex.blockers),
                shex.engine
            )),
        )?,
    )?;
    Ok(report)
}

// -- CBOR face (RFC 8949) ------------------------------------------------

fn buffer_bytes(obj: &Bound<'_, PyAny>) -> PyResult<Vec<u8>> {
    if let Ok(bytes) = obj.cast::<PyBytes>() {
        return Ok(bytes.as_bytes().to_vec());
    }
    if let Ok(bytes) = obj.cast::<PyByteArray>() {
        return Ok(bytes.to_vec());
    }
    Err(PyTypeError::new_err(format!(
        "expected bytes or bytearray (got {})",
        py_type_name(obj)
    )))
}

fn cbor_error(py: Python<'_>, error: moxml::cbor::CborError) -> PyErr {
    let line = (error.line > 0).then_some(error.line as usize);
    let column = (error.column > 0).then_some(error.column as usize);
    position_err(py, error.message, error.offset, line, column)
}

/// Decodes one CBOR data item (RFC 8949) into Python values. Input is
/// `bytes`/`bytearray`. `strict=True` selects the engine's STRICT
/// profile (rejecting non-minimal length arguments and non-text map
/// keys). Malformed input raises `MoxmlError` carrying the engine's
/// byte `offset`.
#[pyfunction]
#[pyo3(signature = (data, *, strict=false))]
fn parse_cbor<'py>(
    py: Python<'py>,
    data: &Bound<'py, PyAny>,
    strict: bool,
) -> PyResult<Bound<'py, PyAny>> {
    let bytes = buffer_bytes(data)?;
    let options = moxml::cbor::DecodeOptions::new().strict(strict);
    let value = moxml::cbor::decode_with(&bytes, &options).map_err(|e| cbor_error(py, e))?;
    engine_value_to_py(py, &value)
}

/// Encodes a JSON-shaped Python value as one CBOR data item
/// (`moxml::cbor::encode_with`). `canonical=True` (the default) is the
/// RFC 8949 section 4.2.1 core deterministic profile: minimal lengths,
/// definite lengths, preferred floats, map keys sorted bytewise on
/// their encoded forms; `canonical=False` keeps insertion order.
#[pyfunction]
#[pyo3(signature = (value, *, canonical=true))]
fn serialize_cbor<'py>(
    py: Python<'py>,
    value: &Bound<'py, PyAny>,
    canonical: bool,
) -> PyResult<Bound<'py, PyBytes>> {
    let value = py_to_engine_value(value, TextFormat::Cbor, 0)?;
    let options = moxml::cbor::EncodeOptions::new().canonical(canonical);
    let bytes = moxml::cbor::encode_with(&value, &options).map_err(|e| cbor_error(py, e))?;
    Ok(PyBytes::new(py, &bytes))
}

/// Renders CBOR bytes in the RFC 8949 section 8 diagnostic notation
/// (`moxml::cbor::diagnostic_with`); `ascii_only=True` escapes
/// non-ASCII code points.
#[pyfunction]
#[pyo3(signature = (data, *, ascii_only=false))]
fn cbor_diagnostic<'py>(
    py: Python<'py>,
    data: &Bound<'py, PyAny>,
    ascii_only: bool,
) -> PyResult<String> {
    let bytes = buffer_bytes(data)?;
    moxml::cbor::diagnostic_with(&bytes, ascii_only).map_err(|e| cbor_error(py, e))
}

/// Parses one CBOR data item written in the RFC 8949 section 8
/// diagnostic notation back into CBOR bytes (`moxml::cbor::from_diagnostic`).
#[pyfunction]
fn cbor_from_diagnostic<'py>(py: Python<'py>, text: &str) -> PyResult<Bound<'py, PyBytes>> {
    let bytes = moxml::cbor::from_diagnostic(text).map_err(|e| cbor_error(py, e))?;
    Ok(PyBytes::new(py, &bytes))
}

// -- JSON Schema 2020-12 face (moxml::jsonschema) ---------------------------

fn json_schema_source(py: Python<'_>, schema: &Bound<'_, PyAny>) -> PyResult<String> {
    if let Ok(text) = schema.cast::<PyString>() {
        return Ok(text.to_str()?.to_string());
    }
    let value = py_to_engine_value(schema, TextFormat::Json, 0)?;
    fmt_json::serialize(&value).map_err(|e| engine_err(py, e))
}

fn json_schema_instance_bytes(py: Python<'_>, instance: &Bound<'_, PyAny>) -> PyResult<Vec<u8>> {
    if let Ok(text) = instance.cast::<PyString>() {
        return Ok(text.to_str()?.as_bytes().to_vec());
    }
    let value = py_to_engine_value(instance, TextFormat::Json, 0)?;
    let text = fmt_json::serialize(&value).map_err(|e| engine_err(py, e))?;
    Ok(text.into_bytes())
}

fn jsonschema_err(py: Python<'_>, error: moxml::jsonschema::JsonSchemaError) -> PyErr {
    let line = (error.line > 0).then_some(error.line as usize);
    let col = (error.col > 0).then_some(error.col as usize);
    position_err(py, error.message, None, line, col)
}

fn schema_violation_to_py<'py>(
    py: Python<'py>,
    violation: &moxml::jsonschema::Violation,
) -> PyResult<Bound<'py, PyDict>> {
    let entry = PyDict::new(py);
    entry.set_item("code", violation.code)?;
    entry.set_item("keyword", violation.keyword)?;
    entry.set_item("path", &violation.path)?;
    entry.set_item("schema_path", &violation.schema_path)?;
    entry.set_item("message", &violation.message)?;
    entry.set_item("line", violation.line)?;
    entry.set_item("col", violation.col)?;
    entry.set_item("offset", violation.offset)?;
    Ok(entry)
}

fn schema_violations_to_py<'py>(
    py: Python<'py>,
    violations: &[moxml::jsonschema::Violation],
) -> PyResult<Bound<'py, PyList>> {
    let items = PyList::empty(py);
    for violation in violations {
        items.append(schema_violation_to_py(py, violation)?)?;
    }
    Ok(items)
}

/// A compiled JSON Schema (draft 2020-12 practical subset) over
/// `moxml::jsonschema`: compile once, validate many. `validate` returns
/// every violation as a dict `{"code", "keyword", "path", "schema_path",
/// "message", "line", "col", "offset"}` (empty = valid; `line`/`col`
/// are 0 when the engine could not attribute a position).
#[pyclass]
pub struct JsonSchema {
    inner: moxml::jsonschema::Schema,
}

#[pymethods]
impl JsonSchema {
    #[new]
    fn new(py: Python<'_>, schema: &Bound<'_, PyAny>) -> PyResult<Self> {
        let source = json_schema_source(py, schema)?;
        moxml::jsonschema::compile(&source)
            .map(|inner| JsonSchema { inner })
            .map_err(|error| MoxmlError::new_err(error.to_string()))
    }

    /// Validates YAML/JSON text or a Python value (dict/list/scalar).
    fn validate<'py>(
        &self,
        py: Python<'py>,
        instance: &Bound<'py, PyAny>,
    ) -> PyResult<Bound<'py, PyList>> {
        let bytes = json_schema_instance_bytes(py, instance)?;
        let violations =
            moxml::jsonschema::validate(&self.inner, &bytes).map_err(|e| jsonschema_err(py, e))?;
        schema_violations_to_py(py, &violations)
    }

    /// True when the instance parses and carries no violation.
    fn is_valid(&self, py: Python<'_>, instance: &Bound<'_, PyAny>) -> PyResult<bool> {
        let bytes = json_schema_instance_bytes(py, instance)?;
        let violations =
            moxml::jsonschema::validate(&self.inner, &bytes).map_err(|e| jsonschema_err(py, e))?;
        Ok(violations.is_empty())
    }

    fn __repr__(&self) -> String {
        "<moxml.JsonSchema>".to_string()
    }
}

/// Compiles `schema` (a JSON/YAML schema string, a Python dict, or a
/// compiled `JsonSchema`) and validates `instance`; returns the
/// violation list.
#[pyfunction]
fn json_schema_validate<'py>(
    py: Python<'py>,
    instance: &Bound<'py, PyAny>,
    schema: &Bound<'py, PyAny>,
) -> PyResult<Bound<'py, PyList>> {
    if let Ok(compiled) = schema.cast::<JsonSchema>() {
        return compiled.borrow().validate(py, instance);
    }
    let source = json_schema_source(py, schema)?;
    let compiled = moxml::jsonschema::compile(&source)
        .map_err(|error| MoxmlError::new_err(error.to_string()))?;
    let bytes = json_schema_instance_bytes(py, instance)?;
    let violations =
        moxml::jsonschema::validate(&compiled, &bytes).map_err(|e| jsonschema_err(py, e))?;
    schema_violations_to_py(py, &violations)
}

// -- TOML <-> JSON Schema 2020-12 face (moxml::toml_schema) ---------------

fn toml_mapping_err(error: moxml::toml_schema::TomlMappingError) -> PyErr {
    MoxmlError::new_err(error.to_string())
}

fn toml_schema_violation_to_py<'py>(
    py: Python<'py>,
    violation: &moxml::jsonschema::Violation,
) -> PyResult<Bound<'py, PyDict>> {
    let entry = PyDict::new(py);
    entry.set_item("path", &violation.path)?;
    entry.set_item("schema_path", &violation.schema_path)?;
    entry.set_item("message", &violation.message)?;
    Ok(entry)
}

/// A compiled JSON Schema over TOML (the documented TOML<->JSON Schema
/// 2020-12 mapping in moxml::toml_schema: tables to objects,
/// arrays-of-tables to arrays, datetimes to RFC 3339 strings).
#[pyclass(name = "TomlSchema")]
pub struct TomlSchema {
    inner: moxml::jsonschema::Schema,
}

#[pymethods]
impl TomlSchema {
    #[new]
    fn new(py: Python<'_>, schema: &Bound<'_, PyAny>) -> PyResult<Self> {
        let source = json_schema_source(py, schema)?;
        moxml::jsonschema::compile(&source)
            .map(|inner| TomlSchema { inner })
            .map_err(|error| MoxmlError::new_err(error.to_string()))
    }

    /// Every violation for raw TOML text (empty = valid): `path` is the
    /// materialized TOML path, `schema_path` the schema position and
    /// `message` the reason.
    fn validate<'py>(&self, py: Python<'py>, toml: &str) -> PyResult<Bound<'py, PyList>> {
        let violations =
            moxml::toml_schema::validate_text(&self.inner, toml).map_err(toml_mapping_err)?;
        let items = PyList::empty(py);
        for violation in &violations {
            items.append(toml_schema_violation_to_py(py, violation)?)?;
        }
        Ok(items)
    }

    /// True when the document parses and carries no violation.
    fn is_valid(&self, toml: &str) -> bool {
        moxml::toml_schema::validate_text(&self.inner, toml)
            .map(|violations| violations.is_empty())
            .unwrap_or(false)
    }

    fn __repr__(&self) -> String {
        "<moxml.TomlSchema>".to_string()
    }
}

// -- YAML document model and event stream --------------------------------

fn yaml_event_kind_name(kind: yeptris::event::EventKind) -> &'static str {
    use yeptris::event::EventKind::*;
    match kind {
        StreamStart => "stream-start",
        StreamEnd => "stream-end",
        DocumentStart => "document-start",
        DocumentEnd => "document-end",
        SequenceStart => "sequence-start",
        SequenceEnd => "sequence-end",
        MappingStart => "mapping-start",
        MappingEnd => "mapping-end",
        Scalar => "scalar",
        Alias => "alias",
    }
}

fn yaml_style_name(style: fmt_yaml::Style) -> Option<&'static str> {
    match style {
        fmt_yaml::Style::Plain => Some("plain"),
        fmt_yaml::Style::SingleQuoted => Some("single"),
        fmt_yaml::Style::DoubleQuoted => Some("double"),
        fmt_yaml::Style::Literal => Some("literal"),
        fmt_yaml::Style::Folded => Some("folded"),
        fmt_yaml::Style::Any => None,
    }
}

fn lossy_utf8(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// The YAML event stream (`yeptris::event::Puller` over
/// `moxml::yeptris`): every event of every document in stream order —
/// document markers, anchors/aliases, tags, scalar styles and 1-based
/// start/end marks. A dict per event `{"type", "line", "column",
/// "end_line", "end_column", "value", "anchor", "tag", "style",
/// "implicit", "flow", "explicit"}`; absent properties are None.
#[pyfunction]
fn yaml_events<'py>(py: Python<'py>, input: &str) -> PyResult<Bound<'py, PyList>> {
    let mut puller =
        yeptris::event::Puller::new(input.as_bytes()).map_err(|e| engine_err(py, e))?;
    let list = PyList::empty(py);
    for event in puller.events() {
        let event = event.map_err(|e| engine_err(py, e))?;
        let entry = PyDict::new(py);
        entry.set_item("type", yaml_event_kind_name(event.kind()))?;
        entry.set_item("line", event.line())?;
        entry.set_item("column", event.col())?;
        entry.set_item("end_line", event.end_line())?;
        entry.set_item("end_column", event.end_col())?;
        entry.set_item("value", event.value_str())?;
        entry.set_item("anchor", event.anchor().map(lossy_utf8))?;
        entry.set_item("tag", event.tag().map(lossy_utf8))?;
        entry.set_item("style", yaml_style_name(event.style()))?;
        entry.set_item("implicit", event.implicit())?;
        entry.set_item("flow", event.flow())?;
        entry.set_item("explicit", event.explicit_marker())?;
        list.append(entry)?;
    }
    puller.status().map_err(|e| engine_err(py, e))?;
    Ok(list)
}

/// The deepest node nesting `YamlDocument` snapshots; deeper levels
/// stop expanding instead of recursing forever.
const YAML_NODE_MAX_DEPTH: usize = 256;

fn yaml_tag_id_name(tag_id: moxml::yaml::TagId) -> &'static str {
    use moxml::yaml::TagId::*;
    match tag_id {
        Str => "str",
        Int => "int",
        Float => "float",
        Bool => "bool",
        Null => "null",
        Timestamp => "timestamp",
        Seq => "seq",
        Map => "map",
        Binary => "binary",
        Merge => "merge",
        Value => "value",
        Custom => "custom",
    }
}

#[derive(Clone)]
struct YamlNodeData {
    kind: &'static str,
    value: Option<String>,
    tag: Option<String>,
    tag_id: Option<&'static str>,
    anchor: Option<String>,
    style: Option<&'static str>,
    flow: bool,
    span: (u32, u32, u32, u32),
    is_merge_key: bool,
    items: Vec<YamlNodeData>,
    entries: Vec<(YamlNodeData, YamlNodeData)>,
    alias_target: Option<Box<YamlNodeData>>,
    merge_value: Option<Box<YamlNodeData>>,
}

fn yaml_node_data(
    node: &moxml::yaml::YamlNode,
    anchors: &mut HashMap<String, YamlNodeData>,
    depth: usize,
) -> YamlNodeData {
    let (kind, value) = match &node.kind {
        moxml::yaml::YamlNodeKind::Scalar(text) => ("scalar", Some(text.clone())),
        moxml::yaml::YamlNodeKind::Sequence(_) => ("sequence", None),
        moxml::yaml::YamlNodeKind::Mapping(_) => ("mapping", None),
        moxml::yaml::YamlNodeKind::Alias(name) => ("alias", Some(name.clone())),
    };
    let mut data = YamlNodeData {
        kind,
        value,
        tag: node.tag.clone(),
        tag_id: node.tag_id.map(yaml_tag_id_name),
        anchor: node.anchor.clone(),
        style: yaml_style_name(node.style),
        flow: node.flow,
        span: (
            node.span.start_line,
            node.span.start_column,
            node.span.end_line,
            node.span.end_column,
        ),
        is_merge_key: node.is_merge_key(),
        items: Vec::new(),
        entries: Vec::new(),
        alias_target: None,
        merge_value: None,
    };
    if depth < YAML_NODE_MAX_DEPTH {
        match &node.kind {
            moxml::yaml::YamlNodeKind::Sequence(items) => {
                for item in items {
                    data.items.push(yaml_node_data(item, anchors, depth + 1));
                }
            }
            moxml::yaml::YamlNodeKind::Mapping(pairs) => {
                for (key, value) in pairs {
                    data.entries.push((
                        yaml_node_data(key, anchors, depth + 1),
                        yaml_node_data(value, anchors, depth + 1),
                    ));
                }
            }
            _ => {}
        }
    }
    if let Some(anchor) = &node.anchor {
        anchors.insert(anchor.clone(), data.clone());
    }
    data
}

fn yaml_resolve_aliases(data: &mut YamlNodeData, anchors: &HashMap<String, YamlNodeData>) {
    match data.kind {
        "alias" => {
            if let Some(name) = &data.value {
                if let Some(target) = anchors.get(name) {
                    data.alias_target = Some(Box::new(target.clone()));
                }
            }
        }
        "sequence" => {
            for item in &mut data.items {
                yaml_resolve_aliases(item, anchors);
            }
        }
        "mapping" => {
            if data.merge_value.is_none() {
                if let Some((_, value)) = data.entries.iter().find(|(key, _)| key.is_merge_key) {
                    data.merge_value = Some(Box::new(value.clone()));
                }
            }
            for (key, value) in &mut data.entries {
                yaml_resolve_aliases(key, anchors);
                yaml_resolve_aliases(value, anchors);
            }
        }
        _ => {}
    }
}

#[derive(Clone)]
struct YamlDocumentData {
    index: usize,
    explicit_start: bool,
    explicit_end: bool,
    span: (u32, u32, u32, u32),
    root: Option<YamlNodeData>,
}

fn yaml_span_dict<'py>(
    py: Python<'py>,
    span: (u32, u32, u32, u32),
) -> PyResult<Bound<'py, PyDict>> {
    let entry = PyDict::new(py);
    entry.set_item("start_line", span.0)?;
    entry.set_item("start_column", span.1)?;
    entry.set_item("end_line", span.2)?;
    entry.set_item("end_column", span.3)?;
    Ok(entry)
}

fn yaml_model_err(py: Python<'_>, error: moxml::yaml::YamlModelError) -> PyErr {
    let line = (error.line > 0).then_some(error.line as usize);
    let column = (error.column > 0).then_some(error.column as usize);
    format_err(py, error.message, line, column)
}

fn yaml_schema(name: &str) -> PyResult<moxml::yaml::YamlSchema> {
    match name {
        "core12" | "core_12" | "core" => Ok(moxml::yaml::YamlSchema::Core12),
        "compat11" | "compat_11" | "yaml11" => Ok(moxml::yaml::YamlSchema::Compat11),
        other => Err(PyValueError::new_err(format!(
            "schema must be 'core12' or 'compat11' (got {other:?})"
        ))),
    }
}

fn yaml_node_py(py: Python<'_>, data: &YamlNodeData) -> PyResult<Py<YamlNode>> {
    Py::new(py, YamlNode { data: data.clone() })
}

/// One YAML node (moxml-rs `moxml::yaml::YamlNode` snapshot): `kind`
/// (`"scalar"`, `"sequence"`, `"mapping"`, `"alias"`), `value`, `tag`,
/// `tag_id`, `anchor`, `style`, `flow`, `span`, `is_merge_key`,
/// `merge_value`, `items`/`entries` and the resolved `alias_target`.
/// Mapping pairs keep document order (including duplicate and merge
/// keys, which are exposed, not auto-merged).
#[pyclass]
#[derive(Clone)]
pub struct YamlNode {
    data: YamlNodeData,
}

#[pymethods]
impl YamlNode {
    #[getter]
    fn kind(&self) -> &'static str {
        self.data.kind
    }

    #[getter]
    fn value(&self) -> Option<&str> {
        self.data.value.as_deref()
    }

    #[getter]
    fn tag(&self) -> Option<&str> {
        self.data.tag.as_deref()
    }

    #[getter]
    fn tag_id(&self) -> Option<&'static str> {
        self.data.tag_id
    }

    #[getter]
    fn anchor(&self) -> Option<&str> {
        self.data.anchor.as_deref()
    }

    #[getter]
    fn style(&self) -> Option<&'static str> {
        self.data.style
    }

    #[getter]
    fn flow(&self) -> bool {
        self.data.flow
    }

    /// The node's source span (`{"start_line", "start_column",
    /// "end_line", "end_column"}`, 1-based; the end column is one past
    /// the last token).
    #[getter]
    fn span<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        yaml_span_dict(py, self.data.span)
    }

    /// Whether this node is a merge key (`<<`): always true for the
    /// literal key under the core-12 schema, or when the merge tag is
    /// present under compat11.
    #[getter]
    fn is_merge_key(&self) -> bool {
        self.data.is_merge_key
    }

    /// The node this alias resolves to, when it resolved.
    #[getter]
    fn alias_target(&self, py: Python<'_>) -> PyResult<Option<Py<YamlNode>>> {
        match &self.data.alias_target {
            Some(target) => Ok(Some(yaml_node_py(py, target)?)),
            None => Ok(None),
        }
    }

    /// The mapping's value for the merge key `<<`, when present.
    #[getter]
    fn merge_value(&self, py: Python<'_>) -> PyResult<Option<Py<YamlNode>>> {
        match &self.data.merge_value {
            Some(value) => Ok(Some(yaml_node_py(py, value)?)),
            None => Ok(None),
        }
    }

    /// The items of a sequence, in order.
    fn items<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyList>> {
        let list = PyList::empty(py);
        for item in &self.data.items {
            list.append(yaml_node_py(py, item)?)?;
        }
        Ok(list)
    }

    /// The `(key, value)` pairs of a mapping, in document order.
    fn entries<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyList>> {
        let list = PyList::empty(py);
        for (key, value) in &self.data.entries {
            let pair = PyTuple::new(py, [yaml_node_py(py, key)?, yaml_node_py(py, value)?])?;
            list.append(pair)?;
        }
        Ok(list)
    }

    fn __repr__(&self) -> String {
        match self.data.value.as_deref() {
            Some(value) => format!("<moxml.YamlNode kind={} value={:?}>", self.data.kind, value),
            None => format!("<moxml.YamlNode kind={}>", self.data.kind),
        }
    }
}

/// A parsed YAML document stream (moxml-rs `moxml::yaml` document
/// model): every document with its explicit `---`/`...` markers, source
/// span and node tree (tags, tag_id, anchors/aliases, merge keys,
/// styles, flow flags and spans preserved).
#[pyclass]
pub struct YamlDocument {
    documents: Vec<YamlDocumentData>,
}

#[pymethods]
impl YamlDocument {
    /// Parses a YAML document stream into the document model.
    /// `schema` is `"core12"` (default: `<<` is a literal key) or
    /// `"compat11"` (libyaml/Psych compatible: `on`/`yes` are booleans,
    /// `<<` carries the merge tag); `max_documents` and `max_depth` are
    /// host limits.
    #[new]
    #[pyo3(signature = (input, *, schema="core12", max_documents=None, max_depth=None))]
    fn new(
        py: Python<'_>,
        input: &str,
        schema: &str,
        max_documents: Option<usize>,
        max_depth: Option<usize>,
    ) -> PyResult<Self> {
        let mut options = moxml::yaml::YamlStreamOptions::new().with_schema(yaml_schema(schema)?);
        if let Some(limit) = max_documents {
            options = options.with_max_documents(limit);
        }
        if let Some(limit) = max_depth {
            options = options.with_max_depth(limit);
        }
        let parsed = moxml::yaml::parse_documents_with(input, &options)
            .map_err(|error| yaml_model_err(py, error))?;
        let mut documents = Vec::with_capacity(parsed.len());
        for document in &parsed {
            let mut anchors = HashMap::new();
            let mut root = document
                .root
                .as_ref()
                .map(|node| yaml_node_data(node, &mut anchors, 0));
            if let Some(root) = &mut root {
                yaml_resolve_aliases(root, &anchors);
            }
            documents.push(YamlDocumentData {
                index: document.index,
                explicit_start: document.explicit_start,
                explicit_end: document.explicit_end,
                span: (
                    document.span.start_line,
                    document.span.start_column,
                    document.span.end_line,
                    document.span.end_column,
                ),
                root,
            });
        }
        Ok(YamlDocument { documents })
    }

    #[staticmethod]
    #[pyo3(signature = (input, *, schema="core12", max_documents=None, max_depth=None))]
    fn parse(
        py: Python<'_>,
        input: &str,
        schema: &str,
        max_documents: Option<usize>,
        max_depth: Option<usize>,
    ) -> PyResult<Self> {
        Self::new(py, input, schema, max_documents, max_depth)
    }

    /// The number of documents in the stream.
    #[getter]
    fn document_count(&self) -> usize {
        self.documents.len()
    }

    /// The root node of document `index` (default 0); None when absent
    /// (or the document is empty).
    #[pyo3(signature = (index=0))]
    fn root(&self, py: Python<'_>, index: usize) -> PyResult<Option<Py<YamlNode>>> {
        match self
            .documents
            .get(index)
            .and_then(|document| document.root.as_ref())
        {
            Some(root) => Ok(Some(yaml_node_py(py, root)?)),
            None => Ok(None),
        }
    }

    /// Every document's root node, in stream order (empty documents are
    /// skipped).
    fn roots<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyList>> {
        let list = PyList::empty(py);
        for document in &self.documents {
            if let Some(root) = &document.root {
                list.append(yaml_node_py(py, root)?)?;
            }
        }
        Ok(list)
    }

    /// One document's metadata: `{"index", "explicit_start",
    /// "explicit_end", "span", "root"}` (root is a YamlNode or None).
    #[pyo3(signature = (index=0))]
    fn document<'py>(&self, py: Python<'py>, index: usize) -> PyResult<Option<Bound<'py, PyDict>>> {
        let Some(document) = self.documents.get(index) else {
            return Ok(None);
        };
        let entry = PyDict::new(py);
        entry.set_item("index", document.index)?;
        entry.set_item("explicit_start", document.explicit_start)?;
        entry.set_item("explicit_end", document.explicit_end)?;
        entry.set_item("span", yaml_span_dict(py, document.span)?)?;
        match &document.root {
            Some(root) => entry.set_item("root", yaml_node_py(py, root)?)?,
            None => entry.set_item("root", py.None())?,
        }
        Ok(Some(entry))
    }

    fn __repr__(&self) -> String {
        format!("<moxml.YamlDocument documents={}>", self.documents.len())
    }
}

// -- TOML document model (moxml::toml) ------------------------------------

fn toml_span_kind_name(kind: fmt_toml::SpanKind) -> &'static str {
    use fmt_toml::SpanKind::*;
    match kind {
        KeyValue => "keyvalue",
        Table => "table",
        TableArray => "table_array",
        Comment => "comment",
    }
}

fn toml_span_to_py<'py>(py: Python<'py>, span: &fmt_toml::Span) -> PyResult<Bound<'py, PyDict>> {
    let entry = PyDict::new(py);
    entry.set_item("kind", toml_span_kind_name(span.kind))?;
    entry.set_item("start", span.start)?;
    entry.set_item("end", span.end)?;
    entry.set_item("line", span.line)?;
    entry.set_item("column", span.column)?;
    entry.set_item("key", span.key.as_deref())?;
    entry.set_item("key_start", span.key_start)?;
    entry.set_item("key_end", span.key_end)?;
    entry.set_item("value_start", span.value_start)?;
    entry.set_item("value_end", span.value_end)?;
    Ok(entry)
}

fn toml_engine_err(py: Python<'_>, error: fmt_toml::EngineError) -> PyErr {
    let message = error.to_string();
    let (line, column) = engine_line_column(&message);
    format_err(py, message, line, column)
}

/// A parsed TOML document (moxml-rs `moxml::toml` over teptris):
/// key-path lookup, statement source spans, multi-error diagnostics,
/// canonical re-emit and format-preserving edits.
#[pyclass(name = "TomlDocument")]
pub struct TomlDocument {
    source: String,
    strict_toml_1_0: bool,
}

impl TomlDocument {
    fn options(&self) -> fmt_toml::LoadOptions {
        fmt_toml::LoadOptions::strict_toml_1_0(self.strict_toml_1_0)
    }

    fn document(&self) -> Result<fmt_toml::Document, fmt_toml::ParseError> {
        fmt_toml::parse_document_with(&self.source, &self.options())
    }

    fn document_err(py: Python<'_>, error: fmt_toml::ParseError) -> PyErr {
        toml_err(py, fmt_toml::Error::Parse(error))
    }

    fn rewrite(&mut self, py: Python<'_>, document: &fmt_toml::Document) -> PyResult<()> {
        self.source =
            fmt_toml::serialize_preserving(document).map_err(|e| toml_engine_err(py, e))?;
        Ok(())
    }
}

#[pymethods]
impl TomlDocument {
    /// Parses TOML into a retained document. `strict_toml_1_0=True`
    /// selects the strict TOML 1.0 grammar (default: the TOML 1.1
    /// superset).
    #[staticmethod]
    #[pyo3(signature = (input, *, strict_toml_1_0=false))]
    fn parse(py: Python<'_>, input: &str, strict_toml_1_0: bool) -> PyResult<Self> {
        let options = fmt_toml::LoadOptions::strict_toml_1_0(strict_toml_1_0);
        fmt_toml::parse_document_with(input, &options)
            .map_err(|error| toml_err(py, fmt_toml::Error::Parse(error)))?;
        Ok(TomlDocument {
            source: input.to_string(),
            strict_toml_1_0,
        })
    }

    /// The current TOML source text (after any applied edits).
    #[getter]
    fn text(&self) -> String {
        self.source.clone()
    }

    /// The document as Python values (dicts, lists, str, int, float,
    /// bool and the four TOML datetime shapes).
    fn value<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let value =
            fmt_toml::parse_with(&self.source, &self.options()).map_err(|e| toml_err(py, e))?;
        toml_value_to_py(py, &value)
    }

    /// The root table as a Python dict.
    fn root_table<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let document = self.document().map_err(|e| Self::document_err(py, e))?;
        let table = document
            .root_table()
            .map_err(|error| toml_engine_err(py, error))?;
        toml_value_to_py(py, &fmt_toml::Value::Table(table))
    }

    /// The value at a TOML key path (`"server.port"`,
    /// `"items.0.sku"`); None when the path does not resolve.
    #[pyo3(signature = (path))]
    fn get<'py>(&self, py: Python<'py>, path: &str) -> PyResult<Option<Bound<'py, PyAny>>> {
        let document = self.document().map_err(|e| Self::document_err(py, e))?;
        match document
            .get(path)
            .map_err(|error| toml_engine_err(py, error))?
        {
            Some(value) => Ok(Some(toml_value_to_py(py, &value)?)),
            None => Ok(None),
        }
    }

    /// The statement source map: one dict per key/value line, `[table]`
    /// / `[[array-of-tables]]` header and comment, in source order
    /// (`{"kind", "start", "end", "line", "column", "key", "key_start",
    /// "key_end", "value_start", "value_end"}`).
    fn sourcemap<'py>(&self, py: Python<'py>) -> PyResult<Option<Bound<'py, PyList>>> {
        let document = self.document().map_err(|e| Self::document_err(py, e))?;
        match fmt_toml::sourcemap(&document) {
            Some(spans) => {
                let list = PyList::empty(py);
                for span in &spans {
                    list.append(toml_span_to_py(py, span)?)?;
                }
                Ok(Some(list))
            }
            None => Ok(None),
        }
    }

    /// The source byte span `(start, end)` of the statement that
    /// defines the node a TOML path resolves to; None when the path
    /// does not resolve or the node has no statement of its own.
    #[pyo3(signature = (path))]
    fn span(&self, py: Python<'_>, path: &str) -> PyResult<Option<(usize, usize)>> {
        let document = self.document().map_err(|e| Self::document_err(py, e))?;
        Ok(fmt_toml::span(&document, path))
    }

    /// Multi-error diagnostics for the document's current source: every
    /// error the statement-recovery pass confirms, in source order
    /// (`[]` for a valid document).
    fn diagnostics<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyList>> {
        let diagnostics = fmt_toml::diagnostics_with(self.source.as_bytes(), &self.options());
        let list = PyList::empty(py);
        for diagnostic in &diagnostics {
            let entry = PyDict::new(py);
            entry.set_item("status", diagnostic.status)?;
            entry.set_item("line", diagnostic.line)?;
            entry.set_item("column", diagnostic.column)?;
            entry.set_item("message", &diagnostic.message)?;
            entry.set_item("span", (diagnostic.span.0, diagnostic.span.1))?;
            list.append(entry)?;
        }
        Ok(list)
    }

    /// Canonical TOML emitted from the retained document.
    /// `string_style="literal"` (default) or `"basic"` selects the
    /// emitter's string spelling (the deterministic option hook).
    #[pyo3(signature = (string_style="literal"))]
    fn to_toml_string(&self, py: Python<'_>, string_style: &str) -> PyResult<String> {
        let style = match string_style {
            "literal" => fmt_toml::StringStyle::Literal,
            "basic" => fmt_toml::StringStyle::Basic,
            other => {
                return Err(PyValueError::new_err(format!(
                    "string_style must be 'literal' or 'basic' (got {other:?})"
                )))
            }
        };
        let document = self.document().map_err(|e| Self::document_err(py, e))?;
        let options = fmt_toml::EmitOptions {
            string_style: style,
            ..fmt_toml::EmitOptions::default()
        };
        fmt_toml::document_to_string(&document, &options).map_err(|e| toml_engine_err(py, e))
    }

    /// The typed JSON spelling of the document.
    fn to_json_string(&self, py: Python<'_>) -> PyResult<String> {
        let document = self.document().map_err(|e| Self::document_err(py, e))?;
        fmt_toml::document_to_json(&document).map_err(|e| toml_engine_err(py, e))
    }

    /// The natural JSON spelling (real numbers, RFC 3339 datetimes,
    /// non-finite floats as null).
    fn to_json_natural_string(&self, py: Python<'_>) -> PyResult<String> {
        let document = self.document().map_err(|e| Self::document_err(py, e))?;
        fmt_toml::document_to_json_natural(&document).map_err(|e| toml_engine_err(py, e))
    }

    /// The source bytes with only the applied edits rewritten (comments,
    /// blank lines and formatting preserved).
    fn emit_preserving(&self) -> String {
        self.source.clone()
    }

    /// Format-preserving edit: replace the value at a TOML key path
    /// with TOML value text (`"42"`, `"\"s\""`, `"[1, 2]"`).
    fn set_value(&mut self, py: Python<'_>, path: &str, text: &str) -> PyResult<()> {
        let mut document = self.document().map_err(|e| Self::document_err(py, e))?;
        document
            .set_value(path, text)
            .map_err(|error| toml_engine_err(py, error))?;
        self.rewrite(py, &document)
    }

    /// Set or insert `key` in the table `path` addresses (`""` = the
    /// root table).
    fn table_set(&mut self, py: Python<'_>, path: &str, key: &str, text: &str) -> PyResult<()> {
        let mut document = self.document().map_err(|e| Self::document_err(py, e))?;
        document
            .table_set(path, key, text)
            .map_err(|error| toml_engine_err(py, error))?;
        self.rewrite(py, &document)
    }

    /// Remove `key` from the table `path` addresses.
    fn table_remove(&mut self, py: Python<'_>, path: &str, key: &str) -> PyResult<()> {
        let mut document = self.document().map_err(|e| Self::document_err(py, e))?;
        document
            .table_remove(path, key)
            .map_err(|error| toml_engine_err(py, error))?;
        self.rewrite(py, &document)
    }

    /// Append one element (TOML value text) to the array at `path`.
    fn array_append(&mut self, py: Python<'_>, path: &str, text: &str) -> PyResult<()> {
        let mut document = self.document().map_err(|e| Self::document_err(py, e))?;
        document
            .array_append(path, text)
            .map_err(|error| toml_engine_err(py, error))?;
        self.rewrite(py, &document)
    }

    /// Rename `key` in place in the table `table_path` addresses.
    fn rename_key(
        &mut self,
        py: Python<'_>,
        table_path: &str,
        key: &str,
        new_key: &str,
    ) -> PyResult<()> {
        let mut document = self.document().map_err(|e| Self::document_err(py, e))?;
        document
            .rename_key(table_path, key, new_key)
            .map_err(|error| toml_engine_err(py, error))?;
        self.rewrite(py, &document)
    }

    /// Remove a `[table]` / `[[array-of-tables]]` section and its
    /// contents.
    fn remove_table(&mut self, py: Python<'_>, path: &str) -> PyResult<()> {
        let mut document = self.document().map_err(|e| Self::document_err(py, e))?;
        document
            .remove_table(path)
            .map_err(|error| toml_engine_err(py, error))?;
        self.rewrite(py, &document)
    }

    fn __repr__(&self) -> String {
        "<moxml.TomlDocument>".to_string()
    }
}

// -- Schema introspection and DTD faces -----------------------------------

fn introspection_err(error: moxml::introspection::IntrospectionError) -> PyErr {
    MoxmlError::new_err(error.to_string())
}

fn schema_description_to_py<'py>(
    py: Python<'py>,
    description: &moxml::introspection::SchemaDescription,
) -> PyResult<Bound<'py, PyAny>> {
    json_text_to_py(py, &description.to_json())
}

/// The versioned structured schema description of an XSD schema
/// (`moxml::introspection::introspect_xsd`, document schema
/// `moxml.schema-introspection/1`): elements, types, attributes,
/// content models, cardinality, facets, keys/uniqueness, defaults,
/// substitution groups, wildcards and source locations.
#[pyfunction]
#[pyo3(signature = (xsd, *, source=None))]
fn introspect_xsd<'py>(
    py: Python<'py>,
    xsd: &str,
    source: Option<&str>,
) -> PyResult<Bound<'py, PyAny>> {
    let description = moxml::introspection::introspect_xsd(xsd).map_err(introspection_err)?;
    let description = match source {
        Some(source) => description.with_source(source),
        None => description,
    };
    schema_description_to_py(py, &description)
}

/// The versioned structured schema description of a JSON Schema
/// 2020-12 document (JSON/YAML text or a Python value).
#[pyfunction]
#[pyo3(signature = (schema, *, source=None))]
fn introspect_json_schema<'py>(
    py: Python<'py>,
    schema: &Bound<'py, PyAny>,
    source: Option<&str>,
) -> PyResult<Bound<'py, PyAny>> {
    let text = json_schema_source(py, schema)?;
    let description =
        moxml::introspection::introspect_json_schema(&text).map_err(introspection_err)?;
    let description = match source {
        Some(source) => description.with_source(source),
        None => description,
    };
    schema_description_to_py(py, &description)
}

/// The versioned structured schema description of TOML (the documented
/// TOML<->JSON Schema 2020-12 mapping: tables to objects,
/// arrays-of-tables to arrays, datetimes to RFC 3339 strings with the
/// x-toml-datetime annotation).
#[pyfunction]
#[pyo3(signature = (toml_text, *, source=None))]
fn introspect_toml<'py>(
    py: Python<'py>,
    toml_text: &str,
    source: Option<&str>,
) -> PyResult<Bound<'py, PyAny>> {
    let description =
        moxml::introspection::introspect_toml(toml_text).map_err(introspection_err)?;
    let description = match source {
        Some(source) => description.with_source(source),
        None => description,
    };
    schema_description_to_py(py, &description)
}

/// The versioned structured schema description of an ISO Schematron
/// schema (patterns, phases, rules).
#[pyfunction]
#[pyo3(signature = (xml, *, source=None))]
fn introspect_schematron<'py>(
    py: Python<'py>,
    xml: &str,
    source: Option<&str>,
) -> PyResult<Bound<'py, PyAny>> {
    let description =
        moxml::introspection::introspect_schematron(xml).map_err(introspection_err)?;
    let description = match source {
        Some(source) => description.with_source(source),
        None => description,
    };
    schema_description_to_py(py, &description)
}

/// The JSON Schema 2020-12 document describing the introspection
/// document itself (`moxml.schema-introspection/1`).
#[pyfunction]
fn schema_introspection_json_schema<'py>(py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
    json_text_to_py(py, moxml::introspection::introspection_json_schema())
}

fn dtd_err(py: Python<'_>, error: moxml::dtd::DtdError) -> PyErr {
    match error {
        moxml::dtd::DtdError::Malformed { message, offset } => {
            position_err(py, format!("malformed DTD: {message}"), offset, None, None)
        }
        moxml::dtd::DtdError::Validation {
            message,
            element,
            line,
            column,
        } => {
            let err = format_err(
                py,
                message,
                (line > 0).then_some(line),
                (column > 0).then_some(column),
            );
            let _ = err.value(py).setattr("element", element);
            err
        }
        moxml::dtd::DtdError::Document(message) => MoxmlError::new_err(message),
    }
}

/// A compiled DTD (libleptris's DTD validator over `moxml::dtd`): parse
/// a DTD declaration set (the content of a DOCTYPE internal subset) and
/// validate documents against it.
#[pyclass]
pub struct Dtd {
    source: String,
}

#[pymethods]
impl Dtd {
    #[new]
    fn new(py: Python<'_>, content: &str) -> PyResult<Self> {
        moxml::dtd::Dtd::parse(content).map_err(|e| dtd_err(py, e))?;
        Ok(Dtd {
            source: content.to_string(),
        })
    }

    /// Validates XML text against this DTD (parsed with DOCTYPE
    /// allowed; external entities are never resolved). Raises
    /// `MoxmlError` (with `line`/`column`/`element` on a validation
    /// failure) when the document is invalid.
    fn validate(&self, py: Python<'_>, xml: &str) -> PyResult<()> {
        let dtd = moxml::dtd::Dtd::parse(&self.source).map_err(|e| dtd_err(py, e))?;
        dtd.validate_xml(xml).map_err(|e| dtd_err(py, e))
    }

    fn __repr__(&self) -> String {
        "<moxml.Dtd>".to_string()
    }
}

/// Validates a document against the DTD in its own DOCTYPE internal
/// subset (`moxml::dtd::validate_internal_subset`).
#[pyfunction]
fn validate_internal_subset(py: Python<'_>, xml: &str) -> PyResult<()> {
    moxml::dtd::validate_internal_subset(xml).map_err(|e| dtd_err(py, e))
}

/// The versioned structured description of a DTD
/// (`moxml::dtd::introspect_dtd`).
#[pyfunction]
fn introspect_dtd<'py>(py: Python<'py>, content: &str) -> PyResult<Bound<'py, PyAny>> {
    let description = moxml::dtd::introspect_dtd(content).map_err(|e| dtd_err(py, e))?;
    schema_description_to_py(py, &description)
}

/// The extension's version string.
#[pyfunction]
fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

#[pymodule]
fn _native(m: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = m.py();
    let moxml_error = py.get_type::<MoxmlError>();
    moxml_error.setattr("line", py.None())?;
    moxml_error.setattr("column", py.None())?;
    moxml_error.setattr("offset", py.None())?;
    m.add("MoxmlError", moxml_error)?;
    m.add_class::<Document>()?;
    m.add_class::<UnifiedDocument>()?;
    m.add_class::<Node>()?;
    m.add_class::<Wildcard>()?;
    m.add_class::<EntityRegistry>()?;
    m.add_class::<XPathNode>()?;
    m.add_class::<XPathResult>()?;
    m.add_class::<XsdSchema>()?;
    m.add_class::<RelaxNgSchema>()?;
    m.add_class::<SchematronSchema>()?;
    m.add_class::<Stylesheet>()?;
    m.add_class::<ExtensionFunction>()?;
    m.add_class::<RecordStreamResult>()?;
    m.add_class::<JsonSchema>()?;
    m.add_class::<TomlSchema>()?;
    m.add_class::<YamlDocument>()?;
    m.add_class::<YamlNode>()?;
    m.add_class::<TomlDocument>()?;
    m.add_class::<Streaming>()?;
    m.add_class::<Reader>()?;
    m.add_class::<IterParse>()?;
    m.add_class::<Key>()?;
    let py = m.py();
    m.add(
        "DoctypeForbiddenError",
        py.get_type::<DoctypeForbiddenError>(),
    )?;
    m.add("ExternalEntityError", py.get_type::<ExternalEntityError>())?;
    m.add("EntityLimitError", py.get_type::<EntityLimitError>())?;
    m.add("DepthLimitError", py.get_type::<DepthLimitError>())?;
    m.add(
        "InvalidEncodingError",
        py.get_type::<InvalidEncodingError>(),
    )?;
    m.add(
        "UndefinedEntityError",
        py.get_type::<UndefinedEntityError>(),
    )?;
    m.add("UnboundPrefixError", py.get_type::<UnboundPrefixError>())?;
    m.add(
        "DuplicateAttributeError",
        py.get_type::<DuplicateAttributeError>(),
    )?;
    m.add(
        "NamespaceViolationError",
        py.get_type::<NamespaceViolationError>(),
    )?;
    m.add_function(wrap_pyfunction!(parse, m)?)?;
    m.add_function(wrap_pyfunction!(parse_recover, m)?)?;
    m.add_function(wrap_pyfunction!(canonicalize_xml, m)?)?;
    m.add_function(wrap_pyfunction!(canonical_digest_xml, m)?)?;
    m.add_function(wrap_pyfunction!(valid_lexical, m)?)?;
    m.add_function(wrap_pyfunction!(lexical_names, m)?)?;
    m.add_function(wrap_pyfunction!(translate_regex_js, m)?)?;
    m.add_function(wrap_pyfunction!(strict_admission_findings, m)?)?;
    m.add_function(wrap_pyfunction!(py_xpath, m)?)?;
    m.add_function(wrap_pyfunction!(py_css_to_xpath, m)?)?;
    m.add_function(wrap_pyfunction!(py_parse_html, m)?)?;
    m.add_function(wrap_pyfunction!(py_to_html, m)?)?;
    m.add_function(wrap_pyfunction!(py_xsd_validate, m)?)?;
    m.add_function(wrap_pyfunction!(py_relaxng_validate, m)?)?;
    m.add_function(wrap_pyfunction!(py_schematron_validate, m)?)?;
    m.add_function(wrap_pyfunction!(py_xslt_transform, m)?)?;
    m.add_function(wrap_pyfunction!(py_xslt_capabilities, m)?)?;
    m.add_function(wrap_pyfunction!(py_xslt_stream_records, m)?)?;
    m.add_function(wrap_pyfunction!(capabilities, m)?)?;
    m.add_function(wrap_pyfunction!(py_sax_events, m)?)?;
    m.add_function(wrap_pyfunction!(py_iterparse, m)?)?;
    m.add_function(wrap_pyfunction!(py_sign_xml, m)?)?;
    m.add_function(wrap_pyfunction!(py_verify_signature, m)?)?;
    m.add_function(wrap_pyfunction!(version, m)?)?;
    m.add_function(wrap_pyfunction!(parse_yaml, m)?)?;
    m.add_function(wrap_pyfunction!(parse_yaml_all, m)?)?;
    m.add_function(wrap_pyfunction!(serialize_yaml, m)?)?;
    m.add_function(wrap_pyfunction!(parse_json, m)?)?;
    m.add_function(wrap_pyfunction!(serialize_json, m)?)?;
    m.add_function(wrap_pyfunction!(parse_toml, m)?)?;
    m.add_function(wrap_pyfunction!(serialize_toml, m)?)?;
    m.add_function(wrap_pyfunction!(engines, m)?)?;
    m.add_function(wrap_pyfunction!(format_faces, m)?)?;
    m.add_function(wrap_pyfunction!(parse_cbor, m)?)?;
    m.add_function(wrap_pyfunction!(serialize_cbor, m)?)?;
    m.add_function(wrap_pyfunction!(json_schema_validate, m)?)?;
    m.add_function(wrap_pyfunction!(yaml_events, m)?)?;
    m.add_class::<JsonDocument>()?;
    m.add_class::<Dtd>()?;
    m.add_function(wrap_pyfunction!(select_engine, m)?)?;
    m.add_function(wrap_pyfunction!(serialize_yaml_all, m)?)?;
    m.add_function(wrap_pyfunction!(parse_json_lines, m)?)?;
    m.add_function(wrap_pyfunction!(validate_toml, m)?)?;
    m.add_function(wrap_pyfunction!(infer_toml_schema, m)?)?;
    m.add_function(wrap_pyfunction!(cbor_diagnostic, m)?)?;
    m.add_function(wrap_pyfunction!(cbor_from_diagnostic, m)?)?;
    m.add_function(wrap_pyfunction!(introspect_xsd, m)?)?;
    m.add_function(wrap_pyfunction!(introspect_json_schema, m)?)?;
    m.add_function(wrap_pyfunction!(introspect_toml, m)?)?;
    m.add_function(wrap_pyfunction!(introspect_schematron, m)?)?;
    m.add_function(wrap_pyfunction!(schema_introspection_json_schema, m)?)?;
    m.add_function(wrap_pyfunction!(validate_internal_subset, m)?)?;
    m.add_function(wrap_pyfunction!(introspect_dtd, m)?)?;
    m.add_function(wrap_pyfunction!(rdf_capability, m)?)?;
    m.add_function(wrap_pyfunction!(jsonld_capability, m)?)?;
    m.add_function(wrap_pyfunction!(shacl_capability, m)?)?;
    m.add_function(wrap_pyfunction!(shex_capability, m)?)?;
    m.add_function(wrap_pyfunction!(package_capability, m)?)?;
    Ok(())
}
