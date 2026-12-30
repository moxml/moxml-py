# lxml compatibility layer

`moxml.compat.lxml` is an opt-in, `lxml.etree`-compatible facade over
the moxml-py runtime. It wraps moxml's node handles and delegates
parsing, XPath, schema validation and serialization to the moxml
model, so code written against `lxml.etree` can move to moxml without
installing `lxml` (and its libxml2 C extension).

The facade is honest about boundaries: behaviour the public moxml-py
API cannot express raises `moxml.compat.lxml.UnsupportedError` rather
than silently returning a different result. Every difference is listed
in [Differences and unsupported behaviour](#differences-and-unsupported-behaviour).

## Importing

```python
import moxml.compat.lxml as etree

root = etree.fromstring('<record id="1042"><name>Ada</name></record>')
print(root.tag, root.get("id"))       # record 1042
print(etree.tostring(root, encoding="unicode"))
```

`import moxml` never loads the facade or changes the moxml API. The
facade is a separate module (`moxml.compat.lxml`); the `html` entry
points live in `moxml.compat.lxml.html`.

## Covered API

### Entry points

| lxml.etree | Facade behaviour |
| --- | --- |
| `fromstring(text, parser=None, base_url=None)` | Parses str/bytes through `moxml.parse` under the safe parser policy; returns the root `_Element`. |
| `XML(text, parser=None, base_url=None)` | Same as `fromstring` (lxml's full-document spelling). |
| `parse(source, parser=None, base_url=None)` | Reads a file path or file-like object and returns an `ElementTree`. |
| `tostring(element_or_tree, encoding=None, method="xml", xml_declaration=None, pretty_print=False, doctype=None)` | Serializes through the model (`Document.to_xml`, or the model's subtree serialization via `iterparse`). Returns bytes by default (ASCII with character references); `encoding="unicode"` returns `str`; `encoding="utf-8"` returns UTF-8 bytes. |
| `XMLParser(...)` | Accepts the harmless lxml options (`no_network`, `huge_tree`, `collect_ids`, `compact`, ...); options the moxml parser cannot honour (`recover`, `remove_blank_text`, `remove_comments`, `remove_pis`, `strip_cdata=False`, `resolve_entities=False`, DTD options, `schema=`, `target=`) raise `UnsupportedError`. `allow_doctype=True` is a facade extension opening the moxml DOCTYPE policy. |
| `iterparse(source, events=("end",), tag=None, parser=None)` | Yields `(event, element)` for `start`/`end` events over a file or file-like object; `tag` filters elements. |
| `XPath(path, namespaces=None)` | Reusable callable evaluated through `Document.xpath_from`. |
| `QName(text_or_uri, tag=None)` | Clark-notation qualified name (`localname`, `namespace`, `text`). |
| `Element(tag, attrib=None, nsmap=None, **extra)` | New element in its own document; supports Clark tags (`{uri}local`) and `nsmap`. |
| `SubElement(parent, tag, attrib=None, nsmap=None, **extra)` | Appends a child in the parent's document. |
| `ElementTree(element=None, file=None, parser=None)` | `getroot()`, `xpath()`, `find()`, `findall()`, `findtext()`, `iterfind()`, `iter()`, `write()`. |
| `Comment(text)`, `ProcessingInstruction(target, text=None)`, `CDATA(text)` | Detached nodes; `CDATA` is the text-assignment marker. |
| `XMLSchema(schema)` / `XSD` | Compiles through `moxml.XsdSchema`; `validate()`, `assertValid()`, `assert_()`, `error_log`, `version`, `declarations`, `simple_valid()`. |
| `RelaxNG(schema)` | Compiles through `moxml.RelaxNgSchema`; `validate()`, `assertValid()`, `assert_()`, `error_log`. |
| `Schematron(...)` | moxml-py exposes no Schematron validator; constructing it raises `UnsupportedError` instead of emulating one. |
| `html.fromstring(html)` / `html.document_fromstring(html)` / `html.tostring(el)` | Parse and serialize through `moxml.parse_html` / `Document.to_html`. |

### Elements

Reads: `tag` (Clark notation), `prefix`, `nsmap`, `attrib` (Clark keys,
mapping protocol with `get`/`set`/`update`/`items`), `text`, `tail`,
`getparent()`, `getroottree()`, `getchildren()`, `getnext()`,
`getprevious()`, `index()`, `iter()`, `iterchildren()`, `itertext()`,
`iterfind()`, `find()`, `findall()`, `findtext()`, `xpath()`, `__iter__`,
`__getitem__`, `__len__`.

Writes the public builder can express: `set()` / `attrib[key] = value`
(replace or add; Clark keys synthesize or reuse a namespace prefix),
`text = ...` on an element with no content (`Document.append_text` /
`append_cdata`), `tail = ...` on a last child with no tail, and
`SubElement(...)`.

Errors: `XMLSyntaxError` (with `line`/`column`/`offset` where the model
reports them), `XPathEvalError` / `XPathError`, `XMLSchemaError`,
`XMLSchemaParseError`, `XMLSchemaValidateError`, `DocumentInvalid`,
`RelaxNGError`, `RelaxNGParseError`, `RelaxNGValidateError`,
`SchematronError`, `ParseError`, `UnsupportedError`.

## Example workflow

```python
import moxml.compat.lxml as etree
from moxml.compat.lxml import XMLSchema, fromstring, tostring

XSD = """<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
    targetNamespace="urn:t" xmlns="urn:t">
  <xs:element name="doc"><xs:complexType><xs:sequence>
    <xs:element name="n" type="xs:int"/>
  </xs:sequence></xs:complexType></xs:element>
</xs:schema>"""

schema = XMLSchema(XSD)
root = fromstring('<d:doc xmlns:d="urn:t"><n>42</n></d:doc>')

n = root.xpath("//n", namespaces={"d": "urn:t"})[0]   # lxml XPath with namespaces
assert n.text == "42"
assert schema.validate(root)                           # True
print(tostring(root, encoding="unicode"))              # <d:doc ...><n>42</n></d:doc>
```

## Differences and unsupported behaviour

| Area | lxml | Facade |
| --- | --- | --- |
| Empty elements | `<a/>` | Serializes the model's committed form (`<a></a>`) so `tostring()` matches the core `moxml.parse(x).to_xml()` bytes; see the identity rows in `tests/test_compat_lxml.py`. |
| CDATA sections | Folded into `.text` on parse; re-serialized as escaped text | Preserved as model nodes and round-tripped through the model serializer. `CDATA(...)` still assigns a CDATA text node. |
| XML declaration on parse | Preserved and re-emitted | The moxml-py model does not retain a parsed XML declaration; `tostring(..., xml_declaration=True)` emits one. |
| Top-level comments/PIs, DOCTYPE | Preserved | Dropped by the moxml-py parse/tree API. DOCTYPE is rejected by the default parser policy; open it with `XMLParser(allow_doctype=True)`. |
| Element mutation (`append`, `insert`, `remove`, `replace`, `extend`, `clear`, `tag = ...`, deleting attributes, replacing existing `text`/`tail`) | Supported | Raises `UnsupportedError`: the public moxml-py builder is append-only (new children via `SubElement`, new text via `.text=` on an empty element, attribute updates via `set`). |
| `SubElement(..., nsmap={None: uri})` | Declares a new default namespace on the child | Raises `UnsupportedError`: default-namespace declarations cannot be added through the public builder. Declare default namespaces on `Element(..., nsmap=...)`. |
| Namespace prefix placement for a new `SubElement` namespace | Declared on the child | Declared on the parent document element (the public builder resolves prefixes through in-scope declarations). |
| `XMLParser(recover=True)` | Recovers malformed input | Raises `UnsupportedError`: the moxml parser is strict and raises `XMLSyntaxError`. |
| `remove_blank_text`, `remove_comments`, `remove_pis`, `strip_cdata=False`, `resolve_entities=False`, DTD options | Supported | Raise `UnsupportedError`. |
| Encodings | Arbitrary output encodings | `unicode`, `utf-8`, `ascii`/default only; anything else raises `UnsupportedError` (moxml serializes UTF-8). |
| `tostring(element, with_tail=True)` | Includes the element's tail | Tails are not included in element serialization (root elements have no tail). |
| `iterparse` streaming | Incremental SAX-driven parse | Eager parse followed by a tree walk (the moxml-py public API parses eagerly); event order and `tag` filtering match. |
| `html.fromstring` | libxml2 HTML parser, bare fragments allowed | leptris WHATWG HTML parser through `moxml.parse_html`; produces a full `html/head/body` document. |
| XPath on comment/PI nodes | Returns `_Comment` / `_ProcessingInstruction` elements | Comment/PI results are identified from the parent's children rows and exposed with `.text`/`.target`/`.tag`/`.getparent()`; they carry no navigable node handle, so further tree navigation on them is not available. |
| `Schematron` | Via `lxml.isoschematron` | Not exposed by moxml-py; raises `UnsupportedError`. |

## Migration checklist

1. Replace `from lxml import etree` with `import moxml.compat.lxml as etree`.
2. Replace `from lxml import html` with `from moxml.compat.lxml import html`.
3. Expect the model's long-form empty elements in `tostring` output (or
   compare parsed trees instead of raw strings).
4. Move tree mutation out of the lxml pass: build with
   `Element`/`SubElement`/`set`/`.text = ...`, or mutate the source and
   re-parse.
5. Pin `XMLParser(allow_doctype=True)` only where DOCTYPE input is
   trusted; the default policy rejects DOCTYPE.
