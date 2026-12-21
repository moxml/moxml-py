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
```

## Surface

- `parse(xml, *, allow_doctype=False, max_entity_expansion=None, max_depth=None)`
  — parses under the safe default policy (DOCTYPE rejected); the
  defaults are the processing model's safety limits.
- `Document` — `to_xml(xml_declaration=False, indent=None, expand_empty=True)`,
  `element_rows()` (one row per element in document order: ordinal,
  parent, depth, name, namespaces, attributes, ordered content),
  `canonicalize(with_comments=False)`, `canonical_digest(with_comments=False)`,
  and the node handle layer (`root()`, `name(node)`, `attributes(node)`,
  `namespace_declarations(node)`, `parent(node)`, `children(node)`,
  `text(node)`, `append_element`, `append_text`, `append_cdata`,
  `set_attribute`, `declare_namespace`) plus `Document.with_root(name)`.
- `canonicalize_xml` / `canonical_digest_xml` — inclusive C14N and the
  lowercase SHA-256 canonical digest (the `Canon.digest_xml` shape).
- Model faces: `valid_lexical` / `lexical_names` (the XSD builtin
  lexical table), `Wildcard` (namespace admission + negative exclusion),
  `EntityRegistry` (bidirectional entity lookup + restoration policy),
  `strict_admission_findings` (the strict wildcard re-check),
  `translate_regex_js` (XSD-regex → JS-dialect translation).

## Conformance

`tests/test_moxml.py` drives every row of the four model families the
Python tier serves (`builtin_lexical`, `schema_wildcards`,
`entity_registry`, `c14n`) against the vendored conformance dataset
(snapshot of `moxml/moxml-rs` `tests/data/moxml-conformance.json` at
v0.1.10) — 0 divergences; missing rows are failures.

## Development

```
python -m venv .venv
.venv/bin/pip install maturin pytest
.venv/bin/maturin develop --release
.venv/bin/python -m pytest
```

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
