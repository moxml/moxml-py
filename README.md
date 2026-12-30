# moxml-py

The moxml Python runtime — the serializer engine for XML, JSON, TOML and
YAML, and the moxml processing model, bound through **PyO3**.

The Python runtime is a binding over [moxml-rs](https://github.com/moxml/moxml-rs)
(the one Rust implementation of the model): the same committed answers as
every other moxml runtime — not a Python-specific dialect.

## Install

```
pip install moxml
```

Python 3.10+ (abi3 wheels).

## Use

```python
import moxml

doc = moxml.parse('<record id="1042"><name>Ada</name></record>')
print(doc.to_xml())

for row in doc.element_rows():
    print(row["ordinal"], row["name"], row["attributes"], row["content"])

print(moxml.canonicalize_xml('<r b="2" a="1"/>'))   # <r a="1" b="2"></r>
print(moxml.canonical_digest_xml('<r b="2" a="1"/>'))
print(moxml.valid_lexical("xs:boolean", "true"))

# XPath 1.0 and CSS
hits = doc.xpath("//name")                 # XPathResult(kind="nodeset")
print(hits.kind, len(hits), [n.value for n in hits.nodes])
print(doc.xpath("count(//name)").number)   # 1.0
print(doc.css("record > name"))            # [Node, ...]

# XSD and RELAX NG
schema = moxml.XsdSchema(xsd_source)
print(schema.validate("<note><to>x</to></note>"))    # [] = valid
print(moxml.xsd_validate("<note><to>x</to></note>", schema))
rng = moxml.RelaxNgSchema(rng_source)
print(rng.valid(doc), moxml.relaxng_validate(doc, rng))

# HTML
html = moxml.parse_html("<p>hi<br></p>")
print(html.to_html())                      # <html><head></head><body><p>hi<br></p></body></html>
print(html.to_html(html.xpath_elements("//p")[0]))   # <p>hi<br></p>

# SAX and pull streaming
print(moxml.sax_events("<r><a>t</a></r>"))  # [{"event": "start_document", ...}, ...]
reader = moxml.Reader("<r><a x='1'>t</a></r>")
while reader.read():
    print(reader.node_type, reader.name, reader.node_depth, reader.attributes())
for entry in moxml.iterparse("<r><a/><b/></r>", mode="top_level"):
    print(entry["name"], entry["depth"], entry["outer_xml"])

# XML Signature (xmldsig-core)
key = moxml.Key.hmac(b"secret")
signed = moxml.sign_xml(
    "<r><a>1</a></r>",
    key,
    signature_method="http://www.w3.org/2001/04/xmldsig-more#hmac-sha256",
)
print(moxml.verify_signature(signed, key)["valid"])   # True
rsa_key = moxml.Key.from_pem(open("key.pem").read())  # RSA-SHA256 is the default
```

## Surface

- `parse(xml, *, allow_doctype=False, max_entity_expansion=None, max_depth=None)`
  — parses under the safe default policy (DOCTYPE rejected); the
  defaults are the processing model's safety limits. Every new XML
  parse path below (XPath, XSD/RELAX NG validation, SAX, reader,
  iterparse, signature sign/verify) takes XML through this same safe
  default policy and accepts the same keyword overrides.
- `Document` — `to_xml(xml_declaration=False, indent=None, expand_empty=True)`,
  `element_rows()` (one row per element in document order: ordinal,
  parent, depth, name, namespaces, attributes, ordered content, plus
  source `span` and `attribute_spans` when parsed),
  `canonicalize(with_comments=False)`, `canonical_digest(with_comments=False)`,
  and the node handle layer (`root()`, `name(node)`, `attributes(node)`,
  `namespace_declarations(node)`, `parent(node)`, `children(node)`,
  `text(node)`, `append_element`, `append_text`, `append_cdata`,
  `set_attribute`, `declare_namespace`) plus `Document.with_root(name)`.
- `MoxmlError` — the base for every model failure (a `ValueError`
  subclass). Parse failures carry 1-based `line`/`column` and the byte
  `offset` of the problem (`None` when the failure is not positional).
  All new XML parse paths raise it with the same attributes.
- `canonicalize_xml` / `canonical_digest_xml` — inclusive C14N and the
  lowercase SHA-256 canonical digest (the `Canon.digest_xml` shape).
- Model faces: `valid_lexical` / `lexical_names` (the XSD builtin
  lexical table), `Wildcard` (namespace admission + negative exclusion),
  `EntityRegistry` (bidirectional entity lookup + restoration policy),
  `strict_admission_findings` (the strict wildcard re-check),
  `translate_regex_js` (XSD-regex → JS-dialect translation).

### Parse policy (untrusted-document profile)

`parse(xml, *, allow_doctype=False, max_entity_expansion=None, max_depth=None)`
(and `Document.parse`, and every XML-accepting entry point) applies the
untrusted-document profile: DOCTYPE rejected, entity expansion capped at
1,048,576 bytes (`1 << 20`) and nesting at 256 levels by default.
Failures carry stable typed `ValueError` subclasses (the same names as
moxml-ruby):

| reason code | exception |
|---|---|
| `doctype_forbidden` | `DoctypeForbiddenError` |
| `external_entity` | `ExternalEntityError` |
| `entity_limit` | `EntityLimitError` |
| `depth_limit` | `DepthLimitError` |
| `invalid_encoding` | `InvalidEncodingError` |
| `undefined_entity` | `UndefinedEntityError` |
| `unbound_prefix` | `UnboundPrefixError` |
| `duplicate_attribute` | `DuplicateAttributeError` |
| `namespace_violation` | `NamespaceViolationError` (the reserved `xml` prefix/namespace binding and namespace-declaration violations) |

Every class subclasses `ValueError`, so `except ValueError` keeps
catching every model failure; ordinary invalid-name errors from the
builder stay plain `ValueError`. `tests/test_attack_corpus.py` drives
every row of the vendored attack corpus (`tests/data/attack-corpus.json`,
mirrored from `moxml/moxml-testsuite`) through the policy options and
asserts the required decision and reason code.

### XPath 1.0 and CSS

- `xpath(xml_or_doc, expression, *, namespaces=None, variables=None, ...)`
  and `Document.xpath(expression, *, namespaces=None, variables=None)` —
  evaluate against the document node; `Document.xpath_from(node, ...)`
  scopes to a context node; `Document.xpath_elements(expression, ...)`
  returns element `Node` handles; `Document.at_xpath(expression, ...)`
  returns the first element `Node` or `None`.
- `XPathResult` mirrors the moxml-rs `XPathValue` model: `kind` is
  `"nodeset"`, `"boolean"`, `"number"` or `"string"`; `value` is the
  native Python value (`list[XPathNode]`, `bool`, `float`, `str`);
  `nodes`, `boolean`, `number`, `string` expose the typed payload;
  `bool_value()`, `number_value()`, `string_value()` apply the XPath 1.0
  conversions; node sets support `len()`, iteration and truthiness.
- `XPathNode` — `kind` (`"element"`, `"attribute"`, `"text"`,
  `"namespace"`, `"other"`), `node` (arena handle; `None` for synthetic
  attribute/namespace nodes), `owner` (owning element for synthetic
  nodes), `name`, `value`.
- `Document.css(selector)`, `Document.at_css(selector)`,
  `Document.css_from(node, selector)`, `Document.at_css_from(node,
  selector)`, `Document.css_value(selector)` (an `XPathResult`), and
  `css_to_xpath(selector, *, absolute=True)`.

### XSD and RELAX NG

- `XsdSchema(xsd_source)` — compiles (raises `ValueError` on a malformed
  schema), `validate(xml_or_doc, *, allow_doctype=False, ...)` returns
  findings as dicts `{"message", "line", "column", "path"}` (empty list =
  valid), `valid(xml_or_doc, ...)` returns a bool, `declarations`,
  `version`, `simple_valid(type_name, value)`.
- `xsd_validate(xml_or_doc, schema, *, ...)` — one-call validation where
  `schema` is either a source string or a compiled `XsdSchema`.
- `RelaxNgSchema(rng_source)` — `validate(xml_or_doc, ...)` returns
  dicts `{"line", "column", "message", "formatted"}`, `valid(...)`
  returns a bool. `relaxng_validate(xml_or_doc, schema, ...)` is the
  one-call form (`schema` is a string or a compiled `RelaxNgSchema`).

### HTML

- `parse_html(html, *, mode="whatwg")` / `Document.parse_html(...)` —
  parses through the moxml HTML face (`mode="html4"` selects the
  libxml2/Nokogiri lane). HTML is tolerant by contract; the XML parser
  policy does not apply to HTML input.
- `Document.to_html(node=None, *, indent=None, xhtml=False)` and
  `to_html(doc, *, indent=None, xhtml=False)` — HTML-method
  serialization (void elements unclosed, raw `script`/`style` text, no
  XML declaration). Passing a `Node` to `Document.to_html` serializes
  just that subtree (`indent`/`xhtml` are document-level options).

### SAX and pull streaming

- `sax_events(xml_or_doc, *, ...)` — the complete SAX event stream as
  dicts: `start_document`, `end_document`, `start_element` (`name`,
  `attributes`, `namespaces`), `end_element`, `characters`, `cdata`,
  `comment`, `pi`, `start_prefix_mapping`, `end_prefix_mapping`.
- `Reader(xml_or_doc, *, ...)` / `Document.reader()` — pull reader:
  `read()` advances (False at end), then `node_type` (`TYPE_ELEMENT=1`,
  `TYPE_TEXT=3`, `TYPE_END_ELEMENT=15`), `name`, `value`, `node_depth`,
  `empty_element`, `element()`, `end_element()`, `text()`,
  `attributes()` / `attribute_pairs()` / `attribute(name)`,
  `outer_xml()`, `is_done()`.
- `iterparse(xml_or_doc, *, mode="top_level")` / `Document.iterparse(mode=...)`
  — iterator over completed elements: `top_level` yields the root's
  children, `full_document` yields every element in completion
  (post-order) order. Entries are dicts `{"name", "qname", "depth",
  "outer_xml", "node"}` (depth counts the root as 0).

### XML Signature

- `Key.hmac(secret)` / `Key.from_pem(pem)` — HMAC shared secret, or a
  PEM-encoded RSA/ECDSA/DSA key.
- `sign_xml(xml_or_doc, key, *, attach=True, signature_id=None,
  reference_uri=None, canonicalization_method=None, signature_method=None,
  digest_method=None, transforms=None, ...)` — signs XML and returns the
  serialized result: with `attach=True` the enveloped `ds:Signature` is
  attached to the root (the signed document); with `attach=False` the
  standalone `ds:Signature` element. Defaults follow moxml-rs (exclusive
  C14N, RSA-SHA256, SHA-256 digest, enveloped-signature transform);
  select HMAC and other methods by URI.
- `verify_signature(xml_or_doc, key=None, *, ...)` — verifies every
  `ds:Signature` and returns `{"valid", "signature_count", "signatures":
  [{"id", "valid", "signature_valid", "error", "references": [{"uri",
  "digest_method", "expected", "computed", "valid"}]}]}`. `valid` requires
  at least one signature and every signature valid (moxml-rs 0.1.20:
  a document with no signature verifies as invalid, `signature_count` 0).
- `Document.sign(key, ...)`, `Document.sign_and_attach(key, ...)` and
  `Document.verify_signature(key=None)` are the document-scoped forms
  (`Document.sign` returns the signature model summary: `id`,
  `signature_method`, `canonicalization_method`, `references` with
  `digest_value` and `transforms`, and `signature_value` bytes).

## Source spans and diagnostics

Positions are 1-based: `line` splits on `\n` and `column` counts
Unicode scalar values from the line start; byte offsets and spans are
half-open ranges into the bytes passed to `parse` (a leading UTF-8 BOM
counts as input bytes).

```python
import moxml

try:
    moxml.parse("<a>\n  <b>\n</a>")
except moxml.MoxmlError as exc:
    assert (exc.line, exc.column, exc.offset) == (3, 4, 13)

xml = '<r xmlns:p="urn:p" a="1"><p:b>hi</p:b><c/></r>'
doc = moxml.parse(xml)
root = doc.root()
doc.node_span(root)                  # (0, len(xml))
doc.node_source_span(root)           # {"full": ..., "start_tag": ..., "end_tag": ..., "self_closing": False}
doc.start_tag_span(root)             # (0, ...)
doc.attribute_value_span(root, "a")  # byte range of the attribute value
doc.attribute_spans(root)            # [(start, end)] aligned with attributes()
row = doc.element_rows()[0]
row["span"], row["attribute_spans"]  # source ranges on the row contract
```

- `Document.node_span(node)` → `(start, end)` or `None`;
  `node_source_span(node)` → `{"full", "start_tag", "end_tag",
  "self_closing"}` or `None`; `start_tag_span`, `end_tag_span`,
  `attribute_spans`, `attribute_value_span` mirror the moxml-rs
  `Document` span API (tuple ranges).
- `element_rows()` rows include `span` (full byte range or `None` for
  built documents) and `attribute_spans` (aligned with `attributes`).
- Parse-error positions are computed in the binding to the same
  contract as `moxml::document::line_column`; the values match moxml-rs.

Cross-runtime capability matrix (1-based line/column; byte spans are
half-open ranges into the bytes passed to the parser):

| Location face | moxml-rs | moxml-py | moxml-ruby | moxml-ts |
|---|---|---|---|---|
| Parse error line/column | `Error::line_column(source)` | `MoxmlError.line` / `.column` | `ParseError#line` / `#column` where engine reports | `ParseError.line` / `.column` |
| Parse error byte offset | `Error::offset()` | `MoxmlError.offset` | `ParseError#offset` where engine reports | `ParseError.offset` |
| Recover diagnostics | `ParseDiagnostic.line` / `.column` | — | `parse_diagnostics` entries with `:line` / `:column` where engine reports | — |
| Node full byte spans | `Document::node_span` / `node_source_span` / `attribute_spans`; `ElementRow.span` | `Document.node_span` / `node_source_span` / `attribute_spans`; `element_rows()` `span` / `attribute_spans` | `Node#source_span` nil (`source_spans: false` capability gate) | not exposed |
| Node start byte offset | `Document::start_tag_span` | `Document.start_tag_span` | `Node#byte_offset` (leptris only) | not exposed |
| Validation findings | XSD `line`/`column`/`path`/`span`; Schematron `location`; RELAX NG `line`/`column` | XSD/RELAX NG dicts `line`/`column`/`path` | XSD `line`/`column`/`path` where engine reports | `Schema.validate` returns string rows only |

## Compatibility layer: lxml.etree

An opt-in, `lxml.etree`-compatible facade lives at `moxml.compat.lxml`:
`fromstring`/`XML`/`parse`/`tostring`/`XMLParser`, `Element`/`SubElement`/
`ElementTree`/`_Element`, `xpath`/`XPath`, `XSD`/`XMLSchema`, `RelaxNG`,
`Schematron` (loudly unsupported: moxml-py exposes no Schematron face),
`iterparse`, `CDATA`/`Comment`/`ProcessingInstruction`, `QName`, and
`moxml.compat.lxml.html.fromstring` — over the public moxml-py API.

```python
import moxml.compat.lxml as etree

root = etree.fromstring('<record id="1042"><name>Ada</name></record>')
print(root.xpath("//name")[0].text)                       # Ada
print(etree.tostring(root, encoding="unicode"))
```

See [docs/compat/lxml.md](docs/compat/lxml.md) for the covered API, the
migration guide and differences.

## Conformance

`tests/test_moxml.py` drives every row of the four model families the
Python tier serves (`builtin_lexical`, `schema_wildcards`,
`entity_registry`, `c14n`) against the vendored conformance dataset
(snapshot of `moxml/moxml-rs` `tests/data/moxml-conformance.json` at
v0.1.10) — 0 divergences; missing rows are failures. The SOTA 2.0 faces
(XPath, CSS, XSD, RELAX NG, HTML, SAX, Reader, iterparse, XML
Signature) are covered by behavioral tests in the same suite.

## Development

```
python -m venv .venv
.venv/bin/pip install maturin pytest
.venv/bin/maturin develop --release
.venv/bin/python -m pytest
```

## Supply chain

- Releases publish to PyPI through Trusted Publishing (OIDC) with `pypa/gh-action-pypi-publish@release/v1` in `.github/workflows/release.yml`; no PyPI token is stored.
- `.github/workflows/sbom.yml` generates a CycloneDX SBOM (`sbom.cdx.json`, Syft) weekly, on demand and on releases, uploads it as the `sbom-cyclonedx` workflow artifact and attaches it to GitHub releases.
- `.github/workflows/scorecard.yml` runs OpenSSF Scorecard weekly and on default-branch pushes, publishes results to [api.scorecard.dev](https://scorecard.dev/viewer/?uri=github.com/moxml/moxml-py) and uploads SARIF to GitHub code scanning.
- The full supply-chain story and reporting policy are in [moxml/moxml-ruby SECURITY.md](https://github.com/moxml/moxml-ruby/blob/main/SECURITY.md).

## The family

- Rust: [moxml/moxml-rs](https://github.com/moxml/moxml-rs)
- Ruby: [moxml/moxml-ruby](https://github.com/moxml/moxml-ruby)
- TypeScript: [moxml/moxml-ts](https://github.com/moxml/moxml-ts)
- C: [moxml/moxml-c](https://github.com/moxml/moxml-c)
- Conformance suite: [moxml/moxml-testsuite](https://github.com/moxml/moxml-testsuite)
- Website and guides: https://www.moxml.org/docs/python

## Team

Permissions mirror the moxml org (staff admin; developers/ci/editors push).
All changes via PRs.
