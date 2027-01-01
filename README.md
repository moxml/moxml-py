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

# YAML, JSON and TOML format faces
print(moxml.parse_yaml("name: Ada\nitems: [one, two]\n"))
print(moxml.serialize_json({"name": "Ada"}))          # {"name":"Ada"}
print(moxml.parse_toml('name = "Ada"\n[server]\nport = 8080\n'))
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

- `xpath(xml_or_doc, expression, *, namespaces=None, variables=None, functions=None, ...)`
  and `Document.xpath(expression, *, namespaces=None, variables=None, functions=None)` —
  evaluate against the document node; `Document.xpath_from(node, ...)`
  scopes to a context node; `Document.xpath_elements(expression, ...)`
  returns element `Node` handles; `Document.at_xpath(expression, ...)`
  returns the first element `Node` or `None`. `functions` registers
  custom extension functions for that one evaluation (the same mapping
  and `ExtensionFunction` contract as XSLT; see below).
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

### ISO Schematron

- `SchematronSchema(schema_source)` / `SchematronSchema.from_file(path)` —
  compiles an ISO/IEC 19757-3 schema (native moxml-rs validator: XPath 1.0
  rules, patterns, phases, `let` variables, `assert`/`report`). Exposes
  `query_binding`, `title`, `schema_id`, `default_phase`, `namespaces`,
  `patterns` and `phases`.
- `validate(xml_or_doc, *, phase=None, ...)` returns the findings as dicts
  `{"kind", "pattern_id", "pattern_title", "rule_id", "rule_context",
  "assertion_id", "role", "flag", "test", "message", "path", "span",
  "line", "column"}` (empty when no `assert` failed); `valid(...)` returns
  a bool; `check(...)` returns `{"valid", "failed_assertions", "reports",
  "total"}`. `schematron_validate(xml_or_doc, schema, *, phase=None, ...)`
  is the one-call form (`schema` is a source string or a compiled
  `SchematronSchema`).

### XSLT

- `Stylesheet(source)` / `Stylesheet.from_file(path)` — compiles an XSLT
  stylesheet. `apply_to_string(xml_or_doc, *, params=None, functions=None,
  ...)` returns the engine-serialized output (fragments and text output
  preserved); `apply_to(xml_or_doc, *, params=None, functions=None, ...)`
  parses the output into a `Document` (non-XML output raises
  `ValueError`). `params` are top-level stylesheet string parameters.
- `xslt_transform(xml_or_doc, stylesheet, *, params=None, functions=None,
  ...)` — the one-call form (`stylesheet` is a source string or a
  compiled `Stylesheet`); returns the serialized output string.
- **Extension functions**: `functions` is a mapping of function name to
  callable `(args: list[str]) -> str`, or to an explicit
  `ExtensionFunction(name, callback, *, arity=None)` declaration
  (`arity`: an int for an exact count, a `(min, max)` tuple, or `None`
  for any 0-32). Functions are registered for that one transform only
  and never leak into another transform or document. Arguments arrive as
  strings (XPath node-sets flatten to their string value). Arity
  mismatches, Python exceptions and non-`str` returns surface as
  `MoxmlError` (a `ValueError`); names must be an XML NCName or
  `prefix:local` QName and may not shadow a standard XPath 1.0
  function.
- **Record-window streaming**:
  `xslt_stream_records(source, stylesheet, record, *, params=None,
  functions=None, sink=None, prolog=None, epilog=None, separator=None,
  max_record_bytes=None, omit_xml_declaration=True, chunk_size=None)`
  splits `source` (`str`, `bytes` or a file-like object with `read`)
  at elements matching the streaming selector `record` (for example
  `"//record"`), transforms each record fragment in bounded memory and
  returns a `RecordStreamResult` (`records`, `bytes_written`,
  `largest_record_bytes`, `bytes_in`, `peak_buffered_bytes`, and
  `output` — the serialized string when no `sink` is given, `None` when
  written to a file-like `sink` with `write`). Records must be
  independently transformable (no whole-document lookahead).
- **Capabilities**: `xslt_capabilities()` delegates to
  `moxml::xslt::capabilities()` and reports `transform`, `params`,
  `extension_functions`, `result_streaming`,
  `record_window_streaming` and, since moxml-rs 0.1.30, `schema_aware`
  (`True`; the schema-aware compile/apply surface is not yet wrapped by
  this binding).
- **Tracking (SOTA 2027)**: refs moxml/moxml-py#31 and
  moxml/moxml-rs#111. Engine-side acceptance items still landing in
  leptris: leptris/leptris#2693 (typed XPath values/sequences,
  expanded-QName + arity, focus/context/params, xsl:try-catchable
  errors, extension instructions, Xalan/EXSLT aliases, wasm/native),
  leptris/leptris#2691 (XSLT 3.0 streaming mode, event/result sink,
  virtual result-document output) and leptris/leptris#2692
  (schema-aware XSLT). The Python binding wraps what exists now
  (string-valued per-transform callbacks, record-window streaming,
  capability report) and reports the rest unsupported.

### Streaming C14N and digest

- `Streaming.canonicalize(source, *, with_comments=False, chunk_size=None,
  max_buffer_bytes=None, max_depth=None)` — bounded-memory Inclusive C14N
  1.0 over the incremental event pipeline; returns the same committed
  bytes as `canonicalize_xml`.
- `Streaming.digest(source, *, ...)` — the lowercase SHA-256 hex digest of
  the streaming canonical form.
- `source` is `str`, `bytes`, or a file-like object whose `read(size)`
  returns `bytes` or `str`; chunks are pulled on demand (never the whole
  document). The untrusted-document profile applies: DOCTYPE is rejected,
  nesting is capped (`max_depth`, default 256) and pipeline-owned
  buffering is bounded (`max_buffer_bytes`, default 1 MiB).

### Recover-mode diagnostics and unified documents

`moxml.parse(..., recover=True)` (or `moxml.parse_recover(xml)`) parses
malformed XML in recover mode and keeps diagnostics on the document;
`Document.parse_diagnostics()` returns a list of dicts with `kind`,
`message`, `offset`, `line` and `column` (empty for strict parses).

```python
doc = moxml.parse_recover("<a>\n  <b>\n</a>")
for diagnostic in doc.parse_diagnostics():
    print(diagnostic["kind"], diagnostic["message"], diagnostic["offset"])
```

`moxml.UnifiedDocument` is the five-format (XML, HTML, JSON, YAML, TOML)
unified model over the same value tree: `parse(format, input)`,
`parse_auto(input)`, `project(target)`, `serialize()`, `to_xml/html/
json/yaml/toml()`, `to_value()`, `pointer()`, `jsonpath()`, `xpath()`,
`query()`, `canonicalize()`, `canonical_digest()`, `diff()` and
`as_document()` (for XML/HTML).

```python
doc = moxml.UnifiedDocument.parse("json", '{"root":{"item":["a","b"]}}')
print(doc.pointer("/root/item/1"))      # b
print(doc.project("xml").to_xml())
print(doc.diff(moxml.UnifiedDocument.parse("json", '{"root":{"item":["a","c"]}}')))
```

### Format faces: YAML, JSON and TOML

The engine-family serializer faces (moxml-rs `yaml`, `json` and `toml`
over yeptris and teptris):

- `parse_yaml(input)` — parses a YAML 1.2 document into Python values
  (dict, list, str, int, float, bool, None). Typing is the YAML 1.2
  core schema (`yes`/`no` stay strings; `0x10`/`0o17` are ints;
  `.inf`/`.nan` are floats); timestamps stay ISO strings and explicit
  tags resolve to their inner value. A multi-document stream answers
  its first document; an empty or comment-only stream raises
  `MoxmlError`.
- `parse_yaml_all(input)` — every document of a YAML stream as a list
  (one entry per `---` document; an empty document is `None`; an empty
  stream is `[]`).
- `serialize_yaml(value)` — YAML text (`yeptris::to_string`).
  datetime/date/time values serialize as ISO 8601 strings (they parse
  back as strings).
- `parse_json(input)` / `serialize_json(value)` — JSON over
  `yeptris::json`. `serialize_json` is the engine's byte-minimal form
  (a container root closes with a trailing newline); JSON object keys
  must be `str`, and datetime/date/time are rejected (`TypeError`, JSON
  has no date type).
- `parse_toml(input, *, strict_toml_1_0=False)` / `serialize_toml(value)`
  — TOML over `moxml::toml`. `strict_toml_1_0=True` selects the strict
  TOML 1.0 grammar (rejecting TOML 1.1-only constructs such as `\e`
  escapes). The four TOML datetime shapes map to
  `datetime.datetime` (aware/naive), `datetime.date` and
  `datetime.time` (sub-microsecond digits truncate to microseconds);
  `serialize_toml` takes a top-level dict and accepts the same datetime
  objects. TOML has no null: `None` raises `TypeError`, as do non-str
  table keys. A TOML datetime outside Python's datetime range (year
  0000, a leap second) raises `MoxmlError`.
- Conversions accept dict, list/tuple (as sequences/arrays), str, int
  (64-bit range; wider integers raise `MoxmlError`), float, bool and
  None (YAML/JSON). Other Python types raise `TypeError` naming the
  type. YAML mapping keys may be any scalar; sequence or mapping keys
  have no Python dict equivalent and raise `TypeError` on parse.
- Engine errors raise `MoxmlError` with the same positional attributes
  as XML parse failures: YAML and TOML failures carry 1-based
  `line`/`column` when the engine reports a position; JSON parse
  failures carry `offset` (the engine's byte position) plus the derived
  `line`/`column`. `offset` is `None` for YAML/TOML failures (those
  engines report line/column only).

### Format faces: strict JSON, JSON Lines, YAML/TOML document models, CBOR, JSON Schema, introspection, DTD and engine registry

The moxml-py#30 faces over **moxml-rs 0.1.30** (`moxml::formats`
(`moxml::json` / `moxml::yaml` / `moxml::toml`), `moxml::cbor`,
`moxml::jsonschema`, `moxml::toml_schema`, `moxml::introspection`,
`moxml::dtd`, `moxml::engine_registry`); the engines own the format
algorithms, the binding only shapes values and errors.

- **Strict JSON** — `parse_json(input, *, reject_duplicate_keys=False,
  non_finite="reject", max_depth=None)` over `moxml::json`. The default
  folds duplicate keys to the last value (engine semantics);
  `reject_duplicate_keys=True` runs `moxml::json::parse_document`
  (`DuplicateKeys::Reject`) and raises `MoxmlError` with
  `line`/`column`/`offset`, `key`, `path` and a `duplicate` dict
  (`key`, `path`, `first`/`second` spans `{start, end, line, column,
  end_line, end_column}`). `non_finite="allow"` takes the JSON5 route
  (`NaN`, `Infinity`); `max_depth` caps nesting.
  `serialize_json(value, *, non_finite="allow")` keeps the engine's
  `.nan`/`.inf` spelling by default; `non_finite="reject"` refuses
  non-finite numbers with `MoxmlError` (`path` = JSON Pointer).
- **JSON documents and raw tokens** — `JsonDocument.parse(input, *,
  reject_duplicate_keys=True, non_finite="reject", raw_tokens=False,
  max_depth=None)` returns `.value` and `.tokens` (each
  `{"kind": "string"|"number", "raw", "path", "key", "span"}`, the raw
  lexeme with its source span and JSON Pointer).
- **JSON Lines** — `parse_json_lines(input, *, reject_duplicate_keys=True,
  non_finite="reject", raw_tokens=False, blank_lines="skip"|"reject",
  max_line_bytes=None, max_documents=None, max_depth=None)` returns a
  list of `{"line", "span", "value", "tokens"}` over
  `moxml::json::parse_lines_with`.
- **CBOR (RFC 8949)** — `parse_cbor(bytes, *, strict=False)`,
  `serialize_cbor(value, *, canonical=True)` (canonical = RFC 8949
  §4.2.1 core deterministic profile: minimal lengths, definite lengths,
  preferred floats, map keys sorted on their encoded bytes; the default),
  `cbor_diagnostic(bytes, *, ascii_only=False)` (RFC 8949 §8 diagnostic
  notation) and `cbor_from_diagnostic(text)` over `moxml::cbor`.
  Errors carry the engine's byte `offset`.
- **JSON Schema 2020-12** — `JsonSchema(schema)` accepts JSON/YAML text
  or a Python dict; `validate(instance)` returns violation dicts
  `{"code", "keyword", "path", "schema_path", "message", "line", "col",
  "offset"}` (`[]` = valid) and `is_valid(instance)` the boolean form;
  `json_schema_validate(instance, schema)` is the one-call form
  (`moxml::jsonschema`).
- **YAML document model** — `YamlDocument.parse(input, *,
  schema="core12"|"compat11", max_documents=None, max_depth=None)` over
  `moxml::yaml::parse_documents_with`: every document's
  `explicit_start`/`explicit_end`, source `span` and node tree
  (`.document(index)` → `{"index", "explicit_start", "explicit_end",
  "span", "root"}`; `.root(index=0)`/`.roots()` return `YamlNode`
  with `.kind`, `.value`, `.tag`, `.tag_id`, `.anchor`, `.style`,
  `.flow`, `.span`, `.is_merge_key`, `.merge_value`, `.alias_target`,
  `.items()`, `.entries()`). Merge keys (`<<`) are exposed, not
  auto-merged. `serialize_yaml_all(values)` writes a multi-document
  stream with explicit `---` markers (`moxml::yaml::write_documents`).
- **YAML event stream** — `yaml_events(text)` returns the engine's
  event list in stream order (document markers with `explicit`, anchors
  and aliases, tags, scalar styles, 1-based start/end marks).
- **TOML document model** — `TomlDocument.parse(source,
  strict_toml_1_0=False)` over `moxml::toml`: `.value()`,
  `.root_table()`, `.get(path)` (`"server.port"`, `"items.0.sku"`),
  `.sourcemap()` (key/value, table header and comment spans),
  `.span(path)`, `.diagnostics()` (multi-error recovery rows),
  `.to_toml_string(string_style="literal"|"basic")`,
  `.to_json_string()`, `.to_json_natural_string()`,
  `.emit_preserving()`, and the format-preserving edits `.set_value`,
  `.table_set`, `.table_remove`, `.array_append`, `.rename_key`,
  `.remove_table`. `validate_toml(input, *, strict_toml_1_0=False)`
  returns the diagnostics list (`status`, `line`, `column`, `message`,
  `span`).
- **TOML ↔ JSON Schema 2020-12** — `TomlSchema(schema)` compiles a
  JSON Schema (tables→objects, arrays-of-tables→arrays,
  datetimes→RFC 3339 strings with `x-toml-datetime`) and
  `.validate(toml)` returns violation dicts `{"path", "schema_path",
  "message"}` where `path` is the JSON Pointer inside the projected
  JSON (e.g. `/port`) and `schema_path` the keyword location
  (`/type`); `.is_valid(toml)` is the boolean form.
  `infer_toml_schema(input)` derives a JSON Schema 2020-12 document
  from TOML text (`moxml::toml_schema::infer_schema_from_text`).
- **XSD introspection** — `XsdSchema` exposes `.root_elements()`,
  `.target_namespace`, `.element_info(local)`, `.element_model(local)`,
  `.element_model_at_path(path)`, `.enumerations(type_name)`
  (`moxml::xsd::Schema` introspection).
- **Versioned schema introspection** — `introspect_xsd(xsd)`,
  `introspect_json_schema(schema)`, `introspect_toml(toml_text)` and
  `introspect_schematron(xml)` return the structured
  `moxml.schema-introspection/1` description as a dict:
  XSD elements/types/attributes with `occurrence` cardinality, `facets`,
  content-model particles and `source` locations; JSON Schema
  `json_schema.root` (`types`, `properties`, `required`, facets);
  TOML `toml.inferred_schema` (the mapped JSON Schema 2020-12);
  Schematron `schematron.patterns`/`phases`. An optional `source`
  keyword records the schema path/URI. `schema_introspection_json_schema()`
  is the JSON Schema 2020-12 document describing the introspection
  document itself.
- **DTD** — `Dtd(content)` compiles a DTD declaration set and
  `.validate(xml)` validates XML text against it (DOCTYPE allowed;
  external entities never resolved; validation failures carry
  `line`/`column` and `element`); `validate_internal_subset(xml)`
  validates against a document's own DOCTYPE internal subset;
  `introspect_dtd(content)` returns the versioned description.
- **Engine registry** — `engines()` returns the cross-runtime
  `moxml.engine-report/1` document (`moxml::engine_registry::engines()`:
  every registered engine's manifest, runtime and SPI/ABI status, and
  per-format selection with `MOXML_ENGINE_<FORMAT>` overrides);
  `select_engine(format)` returns the selected engine for one format
  (`{"format", "engine", "implementation", "priority", "reason"}`) and
  raises `MoxmlError` on an unknown format, unavailable engine or bad
  override (no silent fallback).
- **Face inventory** — `format_faces()` is the machine-readable
  inventory of served and blocked faces with the owning issue;
  `rdf_capability()`, `jsonld_capability()`, `shacl_capability()`,
  `shex_capability()` and `package_capability()` report the blocked
  engines and their tracked blockers from the moxml-rs capability
  functions.

#### Explicit blockers (recorded in `format_faces()`, never shimmed)

| Face | Blocker |
|---|---|
| JSON-LD 1.1/1.2 processor | `leptris/reptirs#2` (moxml-rs 0.1.28 lands the models and capability; engine not implemented) |
| RDF dataset face | `leptris/reptirs#1` (models and capability only) |
| SHACL / ShEx | `leptris/reptirs#3` |
| Package face (ZIP/OOXML/ODF/EPUB) | `leptris/leptris#2689` (OPC/OOXML/ODF/EPUB models only; no package engine) |
| Conformance corpus pin + report | `moxml/conformance#1–#2` (no format-face vectors or corpus tag yet) |

### Runtime capability report

- `capabilities()` — the faces this binding serves, under the model's
  capability names (`parse`, `dom`, `xpath`, `xpath2`, `css`, `xsd`,
  `xsd_set`, `relaxng`, `schematron`, `xslt`, `c14n`, `streaming`,
  `digest`, `html`, `signature`, `source_spans`, `parse_error_positions`,
  `recover_diagnostics`, `untrusted_profile`, `data_plane_rows`,
  `unified`, `yaml`, `json`, `toml`). The same key set is reported by
  every runtime.

  The report delegates to moxml-rs's `capabilities::capabilities()`, so
  the binding never keeps a second, divergent copy of the answers.
  `engines()` returns the `moxml.engine-report/1` registry report,
  `select_engine(format)` selects one engine, and `format_faces()` is
  the format-face inventory (served + blocked with the owning issue).

### XSD files and schema sets

- `XsdSchema.from_file(path)` compiles an XSD file (relative imports
  resolve against the file's directory); `XsdSchema.from_set(paths)`
  compiles a schema set whose documents merge into one schema.
- `XsdSchema` introspection (moxml-rs `xsd::Schema`):
  `.root_elements()`, `.target_namespace`, `.element_info(local)`,
  `.element_model(local)`, `.element_model_at_path(path)`,
  `.enumerations(type_name)`, `.declarations`, `.version`,
  `.simple_valid(type_name, value)`.
- `RelaxNgSchema.from_file(path)` compiles a RELAX NG schema file.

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
| Validation findings | XSD `line`/`column`/`path`/`span`; Schematron `location`; RELAX NG `line`/`column` | XSD/RELAX NG/Schematron dicts `line`/`column`/`path` | XSD `line`/`column`/`path` where engine reports | `Schema.validate` returns string rows only |

Cross-runtime feature matrix (moxml#922):

| Face | moxml-rs | moxml-py | moxml-ruby | moxml-ts |
|---|---|---|---|---|
| XPath 1.0 evaluation | `Document::xpath` / `XPathEvaluator` | `Document.xpath` / `xpath()` | `Document#xpath` | `Document.xpath` / `xpathTyped` |
| XPath 2.0 / 3.1 lane | gap | gap | `Moxml::XPath2` (#897) | gap |
| CSS selectors | `at_css` / `css` | `Document.css` / `css_to_xpath` | `Moxml::Css` / `#at_css` | `cssToXPath` / `querySelector` |
| XSD validation | `xsd::Schema` | `XsdSchema` / `xsd_validate` | `Context#xsd` / `Moxml::XSD` | `compileXsd` / `Schema` |
| XSD schema sets | `Schema::compile_set` | `XsdSchema.from_set` / `from_file` | `Context#xsd_set` / `xsd_file` | `compileXsdSet` |
| RELAX NG | `relaxng::Schema` | `RelaxNgSchema` / `relaxng_validate` / `from_file` | `Context#relaxng` | gap (wasm export) |
| ISO Schematron | `schematron::SchematronSchema` | `SchematronSchema` / `schematron_validate` | gap | gap |
| Streaming C14N + digest | `pipeline::Pipeline` | `Streaming.canonicalize` / `Streaming.digest` | `Moxml::Streaming` (#894) | gap |
| HTML5 parse | `Document::parse_html` | `parse_html` | `Context#parse_html` | `parseHtml` (engine tier) |
| YAML / JSON / TOML faces | `yaml::parse` / `json::parse` / `toml::parse` + serialize | `parse_yaml` / `parse_yaml_all` / `serialize_yaml`, `parse_json` / `serialize_json`, `parse_toml` / `serialize_toml` | gap | `parseYaml` / `parseYamlAll` / `serializeYaml`, `parseJson` / `serializeJson`, `parseToml` / `serializeToml` |
| Format diagnostics | engine validate door (moxml-rs#107) | gap (moxml-rs#107) | gap | `validateFormat` / `isValidFormat` |
| Strict JSON policy | `json::{parse_document, ParseOptions}` | `parse_json(..., reject_duplicate_keys=..., non_finite=...)`, `JsonDocument` | gap | `parseJson(..., {rejectDuplicateKeys})`, `validateFormat` |
| JSON Lines | `json::{parse_lines_with, JsonLinesOptions}` | `parse_json_lines` | gap | gap (moxml-rs#107 native-only) |
| CBOR (RFC 8949) | `moxml::cbor` | `parse_cbor` / `serialize_cbor` / `cbor_diagnostic` / `cbor_from_diagnostic` | gap | `parseCbor` / `parseCborAll` / `serializeCbor` / `serializeCborAll` |
| JSON Schema 2020-12 | `moxml::jsonschema` | `JsonSchema` / `json_schema_validate` | gap | `compileJsonSchema` / `JsonSchema` / `validateJsonSchema` |
| YAML document model + events | `moxml::yaml` document model; `yeptris::event::Puller` | `YamlDocument` / `YamlNode` / `yaml_events` / `serialize_yaml_all` | gap | `parseYamlEvents`; `eachYamlDocument` / `parseYamlAllAsync` |
| TOML document model | `moxml::toml` (`sourcemap` / `span` / diagnostics / edits) | `TomlDocument` / `validate_toml` | gap | `parseTomlDocument` / `TomlDocument` / `validateToml` |
| TOML ↔ JSON Schema | `moxml::toml_schema` | `TomlSchema` / `infer_toml_schema` | gap | `compileTomlSchema` / `TomlSchema` |
| Schema introspection | `moxml::introspection` (`moxml.schema-introspection/1`) | `introspect_xsd` / `introspect_json_schema` / `introspect_toml` / `introspect_schematron` | gap | gap (native-only) |
| DTD | `moxml::dtd` | `Dtd` / `validate_internal_subset` / `introspect_dtd` | gap | gap (native-only) |
| Engine registry | `moxml::engine_registry::engines()` | `engines()` / `select_engine()` | `Adapter.capabilities` | `engineVersions()` / `formatFaces()` |
| Blocked-face capabilities | `rdf`/`jsonld`/`shacl`/`package` capability fns | `*_capability()` | gap | `formatFaces()` notes |
| XSD introspection | `xsd::Schema::{root_elements, element_info, element_model, enumerations}` | same on `XsdSchema` | gap | gap |
| Source spans | `Document::node_span` etc. | `Document.node_span` etc. | gap (`source_spans: false`) | gap |
| Parse error positions | `Error::line_column` | `MoxmlError.line` / `.column` / `.offset` | `ParseError#line` etc. | `ParseError.line` / `.column` / `.offset` |
| Recover diagnostics | `ParseDiagnostic` | gap | `parse_diagnostics` | gap |
| Untrusted-document profile | `ParserPolicy` | `parse(..., allow_doctype, max_entity_expansion, max_depth)` | `ParsePolicy` (#896) | `parse(xml, options)` (#64/#68) |
| XML Signature | `signature::*` (#72) | `sign_xml` / `verify_signature` / `Key` | `Moxml::Signature` | gap |
| XSLT | `xslt::Stylesheet` + `ExtensionFunctions` + `RecordStreamer` | `Stylesheet` / `xslt_transform` / `ExtensionFunction` / `xslt_stream_records` | `Context#xslt` | API surface only (`XsltUnsupportedError`; wasm layer has no XSLT export) |
| Runtime capability report | `moxml::capabilities()` | `moxml.capabilities()` | `Adapter.capabilities` (#493) | `capabilities()` |
| Data plane rows | `Document::element_rows` | `Document.element_rows()` | row contract / `lazy_bulk_rows` | `Document.elementRows()` |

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
v0.1.10) — 0 divergences; missing rows are failures. The SOTA 2.0/3.0
faces (XPath, CSS, XSD files/sets, RELAX NG, Schematron, XSLT, streaming
C14N/digest, HTML, SAX, Reader, iterparse, XML Signature, recover-mode
diagnostics, the unified five-format document model, the runtime
capability report) are covered by behavioral tests in the same suite.
The YAML/JSON/TOML format faces (parse/serialize round trips,
multi-document YAML streams, TOML datetime/table/array shapes, the
error taxonomy, capability keys, unsupported-value conversion errors)
are covered by behavioral tests there too.
XML Signature's OR13 classical vector baseline (16/24 on moxml-rs 0.1.23;
24/24 once fixed RSA-PSS SHA-2/SHA-3 URIs land) and unsupported encryption
faces are recorded in [docs/signature.md](docs/signature.md).

`tests/test_identity.py` runs the cross-runtime identity corpus
(moxml/moxml-testsuite `tests/identity-corpus.json`), including the
`yaml`, `json` and `toml` data-format families (parse values,
multi-document YAML streams, rejections and the semantic
serialize/re-parse round-trip), reporting `unsupported` for families
this tier does not serve.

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
