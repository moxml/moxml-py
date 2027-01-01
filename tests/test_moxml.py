"""Tests for the moxml Python runtime.

The conformance tests drive every row of the four model families the
Python tier serves (builtin_lexical, schema_wildcards, entity_registry,
c14n) through the bindings — the vendored dataset is a snapshot of
moxml/moxml-rs tests/data/moxml-conformance.json at v0.1.10.
"""

import datetime
import io
import json
import math
from pathlib import Path

import pytest

import moxml


DATASET = json.loads(
    (Path(__file__).parent / "data" / "moxml-conformance.json").read_text(
        encoding="utf-8"
    )
)["cases"]


# -- parse / serialize -------------------------------------------------


def test_parse_serialize_round_trip():
    doc = moxml.parse('<record id="1042"><name>Ada</name></record>')
    assert doc.to_xml() == '<record id="1042"><name>Ada</name></record>'


def test_parse_accepts_bytes():
    doc = moxml.parse(b"<root><child>text</child></root>")
    assert doc.to_xml() == "<root><child>text</child></root>"


def test_doctype_is_rejected_by_default():
    with pytest.raises(ValueError):
        moxml.parse('<!DOCTYPE x [<!ENTITY a "b">]><x>&a;</x>')


def test_doctype_allowed_with_policy():
    doc = moxml.parse(
        '<!DOCTYPE x [<!ENTITY a "b">]><x>&a;</x>', allow_doctype=True
    )
    assert doc.to_xml() == "<x>b</x>"


def test_internal_parameter_entity_rejected_under_safe_profile():
    # moxml-rs 0.1.30 restored safe-profile rejection of a bare internal
    # parameter-entity declaration (moxml/moxml-rs#125).
    with pytest.raises(moxml.ExternalEntityError):
        moxml.parse(
            '<!DOCTYPE r [<!ENTITY % pe "x">]><r/>', allow_doctype=True
        )


def test_bom_only_utf16_input_is_an_encoding_error():
    # moxml-rs 0.1.30 classifies a UTF-16 BOM with no payload after it as
    # an encoding failure rather than malformed XML.
    for payload in (b"\xff\xfe", b"\xfe\xff"):
        with pytest.raises(moxml.InvalidEncodingError):
            moxml.parse(payload)


def test_max_depth_is_enforced():
    with pytest.raises(ValueError):
        moxml.parse("<a><b><c/></b></a>", max_depth=2)


def test_malformed_is_a_value_error():
    with pytest.raises(ValueError):
        moxml.parse("<a>")


# -- element rows ------------------------------------------------------


def test_element_rows_follow_the_row_contract():
    doc = moxml.parse(
        '<r xmlns:ns="urn:ns" a="1"><ns:child>hello</ns:child><b/></r>'
    )
    rows = doc.element_rows()
    assert [row["ordinal"] for row in rows] == [0, 1, 2]
    assert [row["name"] for row in rows] == ["r", "ns:child", "b"]
    assert [row["parent"] for row in rows] == [None, 0, 0]
    assert [row["depth"] for row in rows] == [0, 1, 1]
    root = rows[0]
    assert root["namespaces"] == [{"prefix": "ns", "uri": "urn:ns"}]
    assert root["attributes"][0]["name"] == "a"
    assert root["attributes"][0]["value"] == "1"
    child = rows[1]
    assert child["prefix"] == "ns"
    assert child["local"] == "child"
    assert child["namespace"] == "urn:ns"
    assert child["content"] == [{"kind": "text", "text": "hello"}]


# -- node handles / builder -------------------------------------------


def test_node_handles_and_builder():
    doc = moxml.Document.with_root("r")
    root = doc.root()
    assert doc.name(root) == "r"

    doc.declare_namespace(root, "ns", "urn:ns")
    doc.set_attribute(root, "id", "7")
    child = doc.append_element(root, "ns:leaf")
    doc.append_text(child, "text")

    assert doc.name(child) == "ns:leaf"
    assert doc.parent(child) == root
    kinds = [entry["kind"] for entry in doc.children(root)]
    assert kinds == ["element"]
    assert doc.text(child) == "text"
    assert doc.attributes(root)[0]["value"] == "7"
    assert doc.namespace_declarations(root) == [{"prefix": "ns", "uri": "urn:ns"}]
    assert (
        doc.to_xml()
        == '<r xmlns:ns="urn:ns" id="7"><ns:leaf>text</ns:leaf></r>'
    )


def test_append_cdata_keeps_sections_distinct():
    doc = moxml.Document.with_root("r")
    root = doc.root()
    doc.append_cdata(root, "<raw>")
    assert doc.to_xml() == "<r><![CDATA[<raw>]]></r>"
    assert doc.children(root) == [{"kind": "cdata", "text": "<raw>"}]


# -- canonicalization --------------------------------------------------


def test_canonicalize_sorts_attributes_and_expands_empties():
    assert (
        moxml.canonicalize_xml('<r b="2" a="1"/>') == '<r a="1" b="2"></r>'
    )


def test_canonicalize_comments_toggle():
    xml = "<r><!-- c --><a/></r>"
    assert moxml.canonicalize_xml(xml) == "<r><a></a></r>"
    assert (
        moxml.canonicalize_xml(xml, with_comments=True)
        == "<r><!-- c --><a></a></r>"
    )


def test_canonical_digest_is_sha256_of_canonical_form():
    import hashlib

    xml = '<r b="2" a="1"/>'
    canonical = moxml.canonicalize_xml(xml)
    assert moxml.canonical_digest_xml(xml) == hashlib.sha256(
        canonical.encode()
    ).hexdigest()


def test_document_canonical_methods_match_the_xml_helpers():
    xml = '<r xmlns:z="urn:z" xmlns:a="urn:a" z:k="1" a:k="2"><x/></r>'
    doc = moxml.parse(xml)
    assert doc.canonicalize() == moxml.canonicalize_xml(xml)
    assert doc.canonical_digest() == moxml.canonical_digest_xml(xml)


# -- model faces -------------------------------------------------------


def test_valid_lexical_and_names():
    assert moxml.valid_lexical("xs:boolean", "true") is True
    assert moxml.valid_lexical("xs:boolean", "nope") is False
    assert "xs:boolean" in moxml.lexical_names()
    with pytest.raises(ValueError):
        moxml.valid_lexical("xs:not-a-type", "x")


def test_translate_regex_js():
    assert moxml.translate_regex_js("[a-z]+") is not None


def test_strict_admission_findings_shape():
    schema = (
        '<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" '
        'targetNamespace="urn:t" xmlns="urn:t">'
        '<xs:element name="doc"><xs:complexType><xs:sequence>'
        '<xs:element name="n" type="xs:int"/>'
        '<xs:element name="flag" type="xs:boolean"/>'
        "</xs:sequence>"
        '<xs:attribute name="a" type="xs:string"/>'
        '<xs:anyAttribute namespace="##any" processContents="strict"/>'
        "</xs:complexType></xs:element>"
        '<xs:attribute name="ext" type="xs:string"/>'
        "</xs:schema>"
    )
    findings = moxml.strict_admission_findings(
        schema,
        '<d:doc xmlns:d="urn:t" ghost="z" a="x"><n>1</n><flag>false</flag></d:doc>',
    )
    assert len(findings) == 1
    assert findings[0]["kind"] == "attribute"
    assert findings[0]["name"] == "ghost"
    assert findings[0]["namespace"] == ""
    assert findings[0]["message"] == "attribute 'ghost': not declared (strict)"


def test_version():
    assert moxml.version() == moxml.__version__


# -- conformance: the vendored dataset --------------------------------


def test_conformance_builtin_lexical():
    rows = DATASET["builtin_lexical"]
    assert len(rows) >= 80
    for row in rows:
        assert moxml.valid_lexical(row["type"], row["lexical"]) is row["valid"], row


def test_conformance_schema_wildcards():
    rows = DATASET["schema_wildcards"]
    assert len(rows) >= 20
    for row in rows:
        face = moxml.Wildcard(
            row["constraint"], row["process"], row["not_namespace"], row["not_qname"]
        )
        assert face.covers(row["item_namespace"]) is row["covers"], row
        exclusion = face.negative_exclusion(
            row["item_qname"],
            row["item_namespace"],
            row["defined"],
            row["sibling_names"],
        )
        assert exclusion == row["exclusion"], row


def test_conformance_entity_registry():
    rows = DATASET["entity_registry"]
    assert len(rows) >= 10
    for row in rows:
        names = list(row["seed"].keys())
        lexicals = [row["seed"][name] for name in names]
        registry = moxml.EntityRegistry(names, lexicals)
        assert registry.declared(row["qname"]) is row["declared"], row
        assert registry.codepoint_for_name(row["qname"]) == row["codepoint"], row
        assert registry.names_for_codepoint(row["qcp"]) == row["names"], row
        assert (
            registry.primary_name_for_codepoint(row["qcp"]) == row["primary"]
        ), row
        assert (
            moxml.EntityRegistry.standard_entity(row["qcp"]) is row["standard"]
        ), row
        assert (
            registry.should_restore(
                row["qcp"], row["restore_entities"], row["mode"]
            )
            is row["restore"]
        ), row


def test_conformance_c14n():
    rows = DATASET["c14n"]
    assert len(rows) >= 14
    for row in rows:
        assert moxml.canonicalize_xml(row["input"]) == row["canonical"], row


# -- XPath / CSS -------------------------------------------------------


def test_xpath_nodeset_and_scalar_results():
    doc = moxml.parse(
        '<r xmlns:p="urn:p"><a id="1">x</a><p:b>y</p:b><a id="2">z</a></r>'
    )

    nodes = doc.xpath("//a")
    assert nodes.kind == "nodeset"
    assert nodes.is_nodeset()
    assert len(nodes) == 2
    assert bool(nodes) is True
    assert [entry.name for entry in nodes.nodes] == ["a", "a"]
    assert [entry.kind for entry in nodes.nodes] == ["element", "element"]
    assert [entry.value for entry in nodes.nodes] == ["x", "z"]
    assert all(entry.node is not None and entry.owner is None for entry in nodes.nodes)
    assert nodes.string_value() == "x"
    assert nodes.number_value() != nodes.number_value()  # NaN: "x" is not a number
    assert [entry.name for entry in nodes] == ["a", "a"]

    count = doc.xpath("count(//a)")
    assert count.kind == "number"
    assert count.number == 2.0
    assert count.value == 2.0
    assert count.number_value() == 2.0
    assert count.bool_value() is True
    assert count.string_value() == "2"

    text = doc.xpath("string(//a)")
    assert text.kind == "string"
    assert text.string == "x"
    assert text.value == "x"
    assert text.bool_value() is True

    flag = doc.xpath("boolean(//missing)")
    assert flag.kind == "boolean"
    assert flag.boolean is False
    assert flag.value is False
    assert bool(flag) is False

    empty = doc.xpath("//missing")
    assert empty.kind == "nodeset"
    assert len(empty) == 0
    assert bool(empty) is False
    assert empty.value == []


def test_xpath_namespaces_variables_and_attributes():
    doc = moxml.parse(
        '<r xmlns:p="urn:p"><a id="1">x</a><p:b>y</p:b><a id="2">z</a></r>'
    )
    bound = doc.xpath("//p:b", namespaces={"p": "urn:p"})
    assert [entry.name for entry in bound.nodes] == ["b"]

    second = doc.xpath("//a[position() = $pos]", variables={"pos": 2})
    assert [entry.value for entry in second.nodes] == ["z"]

    attrs = doc.xpath("//@id")
    assert attrs.kind == "nodeset"
    assert all(entry.kind == "attribute" for entry in attrs.nodes)
    assert all(entry.node is None and entry.owner is not None for entry in attrs.nodes)
    assert [entry.value for entry in attrs.nodes] == ["1", "2"]

    with pytest.raises(TypeError):
        doc.xpath("$x", variables={"x": object()})
    with pytest.raises(ValueError):
        doc.xpath("//[")


def test_xpath_document_helpers_and_module_function():
    doc = moxml.parse('<r><a id="x">1</a><a>2</a></r>')
    assert [doc.name(node) for node in doc.xpath_elements("//a")] == ["a", "a"]
    assert doc.name(doc.at_xpath("//a")) == "a"
    assert doc.at_xpath("//missing") is None

    root = doc.root()
    scoped = doc.xpath_from(root, ".//a")
    assert len(scoped) == 2

    result = moxml.xpath("<r><a>1</a><a>2</a></r>", "//a")
    assert result.kind == "nodeset"
    assert [entry.value for entry in result.nodes] == ["1", "2"]
    assert moxml.xpath("<r><a>1</a></r>", "count(//a)").number == 1.0

    with pytest.raises(ValueError):
        moxml.xpath('<!DOCTYPE r [<!ENTITY e "x">]><r>&e;</r>', "//r")
    with pytest.raises(TypeError):
        moxml.xpath(42, "//r")


def test_xpath_result_scalar_iteration_errors():
    result = moxml.xpath("<r/>", "count(//r)")
    with pytest.raises(TypeError):
        len(result)
    with pytest.raises(TypeError):
        iter(result)


def test_xpath_extension_functions():
    doc = moxml.parse("<root><item>hello</item></root>")
    functions = {
        "shout": moxml.ExtensionFunction(
            "shout", lambda args: args[0].upper(), arity=1
        ),
        "pair": lambda args: f"{args[0]}:{args[1]}",
    }
    result = doc.xpath("shout(//item)", functions=functions)
    assert result.kind == "string"
    assert result.string == "HELLO"
    from_xml = moxml.xpath(
        "<root><item>hello</item></root>",
        "pair(shout(//item), 'world')",
        functions=functions,
    )
    assert from_xml.string == "HELLO:world"
    assert (
        doc.xpath_from(doc.root(), "shout(//item)", functions=functions).string
        == "HELLO"
    )
    # Registrations are per-evaluation.
    with pytest.raises(ValueError, match="shout"):
        doc.xpath("shout(//item)")
    with pytest.raises(ValueError, match="expects exactly 1 argument, got 2"):
        doc.xpath("shout(//item, 'x')", functions=functions)


def test_css_selectors():
    doc = moxml.parse('<r><a id="x">1</a><a>2</a><div><a>3</a></div></r>')
    assert [doc.name(node) for node in doc.css("a")] == ["a", "a", "a"]
    assert doc.name(doc.at_css("a#x")) == "a"
    assert doc.at_css("missing") is None
    root = doc.root()
    assert len(doc.css_from(root, "a")) == 3
    assert doc.at_css_from(root, "div > a") is not None
    value = doc.css_value("a")
    assert value.kind == "nodeset"
    assert len(value) == 3
    assert moxml.css_to_xpath("a > b") == "//a/b"
    assert moxml.css_to_xpath("a > b", absolute=False) == ".//a/b"
    with pytest.raises(ValueError):
        doc.css("   ")


# -- HTML --------------------------------------------------------------


def test_parse_html_and_to_html():
    doc = moxml.parse_html("<!DOCTYPE html><html><body><p>hi<br></body></html>")
    assert doc.to_html() == (
        "<html><head></head><body><p>hi<br></p></body></html>"
    )
    assert moxml.to_html(doc) == doc.to_html()
    assert "<br/>" in doc.to_html(xhtml=True)

    parsed = moxml.Document.parse_html("<p>a<b>b</b></p>")
    assert "<html><head></head><body><p>a<b>b</b></p></body></html>" == (
        parsed.to_html()
    )
    node = parsed.xpath_elements("//p")[0]
    assert parsed.to_html(node) == "<p>a<b>b</b></p>"
    with pytest.raises(ValueError):
        parsed.to_html(node, xhtml=True)
    with pytest.raises(TypeError):
        moxml.to_html(node)
    with pytest.raises(ValueError):
        moxml.parse_html("<p>x</p>", mode="unknown")


def test_parse_html4_lane():
    doc = moxml.parse_html("<html><body><p>x</body></html>", mode="html4")
    assert "<p>x</p>" in doc.to_html()


# -- XSD ---------------------------------------------------------------

NOTE_XSD = """<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:element name="note" type="t_note"/>
  <xs:complexType name="t_note">
    <xs:sequence>
      <xs:element name="to" type="xs:string"/>
    </xs:sequence>
  </xs:complexType>
</xs:schema>"""


def test_xsd_schema_validate_and_findings():
    schema = moxml.XsdSchema(NOTE_XSD)
    assert schema.declarations >= 2
    assert schema.version == "1.0"
    assert schema.valid("<note><to>x</to></note>") is True
    assert schema.validate("<note><to>x</to></note>") == []
    assert schema.valid(moxml.parse("<note><to>x</to></note>")) is True

    findings = schema.validate("<note><wrong/></note>")
    assert findings
    assert all(
        set(finding) == {"message", "line", "column", "path"}
        for finding in findings
    )
    assert any("wrong" in finding["message"] for finding in findings)
    assert schema.valid("<note><wrong/></note>") is False


def test_xsd_validate_function_and_errors():
    assert moxml.xsd_validate("<note><to>x</to></note>", NOTE_XSD) == []
    compiled = moxml.XsdSchema(NOTE_XSD)
    assert moxml.xsd_validate("<note><to>x</to></note>", compiled) == []
    assert moxml.xsd_validate("<note><wrong/></note>", compiled)

    with pytest.raises(ValueError):
        moxml.XsdSchema("<root/>")
    with pytest.raises(ValueError):
        moxml.xsd_validate(
            '<!DOCTYPE note [<!ENTITY e "x">]><note><to>&e;</to></note>',
            NOTE_XSD,
        )
    with pytest.raises(TypeError):
        moxml.xsd_validate("<note><to>x</to></note>", 42)


# -- RELAX NG ----------------------------------------------------------

NOTE_RNG = """<element name="note" xmlns="http://relaxng.org/ns/structure/1.0">
  <element name="to"><text/></element>
</element>"""


def test_relaxng_schema_validate_and_findings():
    schema = moxml.RelaxNgSchema(NOTE_RNG)
    assert schema.valid("<note><to>x</to></note>") is True
    assert schema.validate("<note><to>x</to></note>") == []
    assert schema.valid(moxml.parse("<note><to>x</to></note>")) is True

    findings = schema.validate("<note><bogus/></note>")
    assert findings
    assert all(
        set(finding) == {"line", "column", "message", "formatted"}
        for finding in findings
    )
    assert any("bogus" in finding["message"] for finding in findings)
    assert schema.valid("<note><bogus/></note>") is False


def test_relaxng_validate_function_and_errors():
    assert moxml.relaxng_validate("<note><to>x</to></note>", NOTE_RNG) == []
    compiled = moxml.RelaxNgSchema(NOTE_RNG)
    assert moxml.relaxng_validate("<note><bogus/></note>", compiled)
    with pytest.raises(ValueError):
        moxml.RelaxNgSchema("<not-rng")
    with pytest.raises(ValueError):
        moxml.relaxng_validate(
            '<!DOCTYPE note [<!ENTITY e "x">]><note><to>&e;</to></note>',
            NOTE_RNG,
        )


# -- SAX / pull streaming ----------------------------------------------


def test_sax_events_stream():
    events = moxml.sax_events(
        '<r xmlns:p="urn:p"><a p:k="v">t</a><!--c--></r>'
    )
    kinds = [event["event"] for event in events]
    assert kinds[0] == "start_document"
    assert kinds[-1] == "end_document"
    assert "start_element" in kinds
    assert "end_element" in kinds
    assert "characters" in kinds
    assert "comment" in kinds

    start = next(
        event
        for event in events
        if event["event"] == "start_element" and event["name"] == "r"
    )
    assert start["attributes"] == []
    assert start["namespaces"] == [{"prefix": "p", "uri": "urn:p"}]

    child = next(
        event
        for event in events
        if event["event"] == "start_element" and event["name"] == "a"
    )
    assert child["attributes"] == [{"name": "p:k", "value": "v"}]
    text = next(event for event in events if event["event"] == "characters")
    assert text["text"] == "t"

    doc = moxml.parse("<r><a/></r>")
    assert [e["event"] for e in moxml.sax_events(doc)][0] == "start_document"


def test_reader_pull_stream():
    reader = moxml.Reader('<r><a x="1">t</a><b/></r>')
    assert reader.TYPE_ELEMENT == 1
    assert reader.TYPE_TEXT == 3
    assert reader.TYPE_END_ELEMENT == 15

    seen = []
    while reader.read():
        seen.append(
            (
                reader.node_type,
                reader.name,
                reader.value,
                reader.node_depth,
                reader.empty_element,
            )
        )
        if reader.element() and reader.name == "a":
            assert reader.attribute("x") == "1"
            assert reader.attributes() == [{"name": "x", "value": "1"}]
            assert reader.attribute_pairs() == [("x", "1")]
            assert reader.outer_xml() == '<a x="1">t</a>'
    assert (reader.TYPE_ELEMENT, "r", None, 0, False) in seen
    assert (reader.TYPE_TEXT, None, "t", 1, False) in seen
    assert (reader.TYPE_END_ELEMENT, "a", None, 1, False) in seen
    assert (reader.TYPE_ELEMENT, "b", None, 1, True) in seen
    assert reader.is_done() is True

    doc = moxml.parse("<r><a/></r>")
    doc_reader = doc.reader()
    assert doc_reader.read() is True
    assert doc_reader.name == "r"
    with pytest.raises(ValueError):
        moxml.Reader('<!DOCTYPE r [<!ENTITY e "x">]><r>&e;</r>')


def test_iterparse_modes_and_node_handles():
    top = list(moxml.iterparse("<a><b><c/></b><d/></a>"))
    assert [(entry["name"], entry["depth"]) for entry in top] == [
        ("b", 1),
        ("d", 1),
    ]
    assert top[0]["outer_xml"] == "<b><c></c></b>"
    assert top[0]["qname"] == "b"

    full = list(moxml.iterparse("<a><b><c/></b><d/></a>", mode="full_document"))
    assert [(entry["name"], entry["depth"]) for entry in full] == [
        ("c", 2),
        ("b", 1),
        ("d", 1),
        ("a", 0),
    ]

    iterator = moxml.iterparse("<a><b/></a>")
    assert iterator.mode == "top_level"
    assert next(iterator)["name"] == "b"
    with pytest.raises(StopIteration):
        next(iterator)

    doc = moxml.parse('<r xmlns:p="urn:p"><p:a>1</p:a></r>')
    entries = list(doc.iterparse())
    assert [(entry["name"], entry["qname"]) for entry in entries] == [("a", "p:a")]
    assert doc.name(entries[0]["node"]) == "p:a"

    with pytest.raises(ValueError):
        list(moxml.iterparse("<r/>", mode="nope"))
    with pytest.raises(ValueError):
        list(moxml.iterparse('<!DOCTYPE r [<!ENTITY e "x">]><r>&e;</r>'))


# -- XML Signature -----------------------------------------------------

TEST_RSA_PRIVATE_PEM = """-----BEGIN PRIVATE KEY-----
MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQC0XuxUwZRB7ddJ
jF7fSxovYZG4s5A7LwvAjhsobhbz05nutdF9kskT0Oi7SQMULYEyx2thrkY1EXPJ
iKJDzefhwneldhclpAcMQNhzliNXMF9EVsn4aTgaeL94J0JVE1Vnzj0yNwByyrvB
BxrMpLHMCGYHRRycXhk1SN4AFWT25vZ+DxLf29Wd2Anx8N/bHaThHx8xBW5LtE5G
WRdBVkbdjUxIjVDeXVK2Kal0FQHYW2iN5rmBZti8Mvg2/9dR1sJvdIK06ScpitJv
gtvolzpjhdzbmh3oK/Q0kxfm1AOVgf2UGrsl6ijmoiUx9+R5fsw94h6/ZTwZOWnf
q2QFPoWHAgMBAAECggEANczKeU10R2YF/S4dbkUcfl1/9bO5pa2Wt8yrVRfhSMEo
/QbGgcoyp/J8OMDCZlZcXyUUZoJw9otKGibjH45fR/uVbIkYxmVypLkC1xdFW1BW
Wi/49luMHHk/wzsSkgW+R8RAhKXbQGIwNpdD6x6E2fL3W9vFeO6oXjhp32SCRRKF
EXS1dUjUQMtfj/iR9qvnHvhCEnQ1oR4eTRPWwPr8GBWPVU0gHfy7kqswRVhRS0Oi
j3SKnrxx8guEyFcOTFRW2HpaCc5oAk6g/Uarm0NiaTv62sq3nY/8bu7+0FmDhPqu
e8cnEjEMP3VykBv+GceVkwhUyzyCYXKqqXNJySMpIQKBgQD+m+hlAi8VnB+1q67r
GfexuzbHJ7aq7SCDRqaK0KJh23VgZTYmtE02p4TY0qm7tk3rt5yext86Wa2o25ep
X40m++wj6QVYrqHr5GmYoM+wzgJJxYK6zk9sV1xKvdYuGNIfs5uUys3rwDpDtjNz
gAJxSZfbyteJ4dUqfzmdytOE3QKBgQC1Wy/cTedLiT30rrWYJlRWo8tPQLMulPSA
T1hl7WfsguI8T+0fBKZTfLfy71vJQV23Qcr+c2eabGbxVHEnqx2dlp09DyUbAOzx
fioRBNiXuDaRsCG6Q53afNXQ41ES2SsHOl2xDQEf3F17eL98/+grdc952/fo075m
Fj5Kfe2rswKBgCQXYaf/2UDM8snD3nXBJpVxHmC4xnIQTw2M1ErVLE+G1mqlrjlq
UY+vy2sY4aqUOxNw4ai4NCiHUdCf4C3IN7ARAfZNL87UYmuX40gZc5dyfGyMrO1i
FWwcLh8CLfw21IJd6W38GZiTlS7IAx8aRD5e2kHzzP3kn1z4z+gIOleZAoGBAKYB
oF/S18PnDtVpD0UE4PKl4DbdjKc5Jk5FUy+KDzUJ4bk/mFhqUy3c3iz8OVKSCQz0
prIgRVevntONbj7XfbaA5dG8iUScpkewKyWFABZxQ1I8ncL4nggfeUFKsy3DqIVn
QdgNhVf6yX96Wh47yfPuVUrAtb9kA8dC2SYq+2HNAoGAOOWJ84R/VQdwD4JgSFG0
sjbm+s+JghZFP7K4jvQyqZFzDGfEJVz7ucTnj7cl5XmDUsCTJ8BDtj5CH15IFg2h
d1tFk77/NTWemmcXGAq5/7MSxNO3bBe53X4T73TeKH9cmaaDE/iooFu8M0jsPTtw
Yt+r6gAS54zrrEfFZixildw=
-----END PRIVATE KEY-----"""

TEST_RSA_PUBLIC_PEM = """-----BEGIN PUBLIC KEY-----
MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEAtF7sVMGUQe3XSYxe30sa
L2GRuLOQOy8LwI4bKG4W89OZ7rXRfZLJE9Dou0kDFC2BMsdrYa5GNRFzyYiiQ83n
4cJ3pXYXJaQHDEDYc5YjVzBfRFbJ+Gk4Gni/eCdCVRNVZ849MjcAcsq7wQcazKSx
zAhmB0UcnF4ZNUjeABVk9ub2fg8S39vVndgJ8fDf2x2k4R8fMQVuS7RORlkXQVZG
3Y1MSI1Q3l1StimpdBUB2Ftojea5gWbYvDL4Nv/XUdbCb3SCtOknKYrSb4Lb6Jc6
Y4Xc25od6Cv0NJMX5tQDlYH9lBq7Jeoo5qIlMffkeX7MPeIev2U8GTlp36tkBT6F
hwIDAQAB
-----END PUBLIC KEY-----"""

HMAC_SHA256 = "http://www.w3.org/2001/04/xmldsig-more#hmac-sha256"


def test_hmac_sign_verify_round_trip():
    key = moxml.Key.hmac(b"secret")
    signed = moxml.sign_xml(
        "<r><a>1</a></r>", key, signature_method=HMAC_SHA256, signature_id="sig-1"
    )
    assert "<ds:Signature" in signed
    assert 'Id="sig-1"' in signed

    result = moxml.verify_signature(signed, key)
    assert result["valid"] is True
    assert result["signature_count"] == 1
    single = result["signatures"][0]
    assert single["id"] == "sig-1"
    assert single["valid"] is True
    assert single["signature_valid"] is True
    assert single["error"] is None
    reference = single["references"][0]
    assert reference["uri"] == ""
    assert reference["valid"] is True
    assert reference["expected"] == reference["computed"]
    assert reference["digest_method"] == "http://www.w3.org/2001/04/xmlenc#sha256"


def test_signature_detects_tampering_and_wrong_key():
    key = moxml.Key.hmac("secret")
    signed = moxml.sign_xml(
        "<r><a>1</a></r>", key, signature_method=HMAC_SHA256
    )
    tampered = signed.replace("<a>1</a>", "<a>2</a>")
    result = moxml.verify_signature(tampered, key)
    assert result["valid"] is False
    assert result["signatures"][0]["references"][0]["valid"] is False

    wrong = moxml.verify_signature(signed, moxml.Key.hmac("wrong"))
    assert wrong["valid"] is False
    assert wrong["signatures"][0]["signature_valid"] is False


def test_rsa_sign_verify_and_standalone_signature():
    private = moxml.Key.from_pem(TEST_RSA_PRIVATE_PEM)
    public = moxml.Key.from_pem(TEST_RSA_PUBLIC_PEM)
    signed = moxml.sign_xml("<r><a>1</a></r>", private, signature_id="rsa-1")
    assert 'Id="rsa-1"' in signed
    result = moxml.verify_signature(signed, public)
    assert result["valid"] is True
    assert result["signatures"][0]["signature_valid"] is True
    assert moxml.verify_signature(signed.replace("<a>1</a>", "<a>2</a>"), public)[
        "valid"
    ] is False

    standalone = moxml.sign_xml("<r><a>1</a></r>", private, attach=False)
    assert standalone.startswith("<ds:Signature")
    assert "SignedInfo" in standalone


def test_document_sign_methods():
    key = moxml.Key.hmac(b"secret")
    doc = moxml.parse("<r><a>1</a></r>")
    sig = doc.sign(key, signature_method=HMAC_SHA256)
    assert sig["signature_method"] == HMAC_SHA256
    assert sig["references"][0]["transforms"] == [
        "http://www.w3.org/2000/09/xmldsig#enveloped-signature"
    ]
    assert isinstance(sig["signature_value"], bytes)
    assert doc.verify_signature(key)["signature_count"] == 0

    doc.sign_and_attach(key, signature_method=HMAC_SHA256)
    assert "<ds:Signature" in doc.to_xml()
    assert doc.verify_signature(key)["valid"] is True


def test_signature_errors_and_safe_policy():
    with pytest.raises(ValueError):
        moxml.Key.from_pem("not a pem")
    with pytest.raises(TypeError):
        moxml.Key.hmac(42)
    with pytest.raises(ValueError):
        moxml.sign_xml("<r/>", moxml.Key.hmac(b"s"))  # default is RSA-SHA256
    with pytest.raises(ValueError):
        moxml.sign_xml(
            '<!DOCTYPE r [<!ENTITY e "x">]><r>&e;</r>',
            moxml.Key.hmac(b"s"),
            signature_method=HMAC_SHA256,
        )
    result = moxml.verify_signature("<r/>")
    # moxml-rs 0.1.20 hardening: valid requires at least one signature.
    assert result == {"valid": False, "signature_count": 0, "signatures": []}


# -- source spans and diagnostics --------------------------------------


def test_parse_error_carries_line_column_and_offset():
    xml = "<a>\n  <b>\n</a>"
    with pytest.raises(moxml.MoxmlError) as info:
        moxml.parse(xml)
    err = info.value
    assert isinstance(err, ValueError)
    assert err.offset == 13
    assert err.line == 3
    assert err.column == 4
    assert "malformed XML at byte 13" in str(err)


def test_parse_error_positions_are_utf8_character_columns():
    with pytest.raises(moxml.MoxmlError) as info:
        moxml.parse("<a>é</b>".encode())
    err = info.value
    assert (err.line, err.column, err.offset) == (1, 8, 8)


def test_non_positional_errors_have_none_positions():
    with pytest.raises(moxml.MoxmlError) as info:
        moxml.parse('<!DOCTYPE x [<!ENTITY a "b">]><x>&a;</x>')
    err = info.value
    assert err.offset is None
    assert err.line is None
    assert err.column is None


def test_new_parse_paths_carry_positions():
    xml = "<r>\n  <b>\n</r>"
    hmac_key = moxml.Key.hmac(b"secret")
    note_xsd = (
        '<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">'
        '<xs:element name="r"/></xs:schema>'
    )
    note_rng = (
        '<element name="r" xmlns="http://relaxng.org/ns/structure/1.0">'
        "<empty/></element>"
    )
    calls = [
        lambda: moxml.xpath(xml, "//r"),
        lambda: moxml.XsdSchema(note_xsd).valid(xml),
        lambda: moxml.xsd_validate(xml, note_xsd),
        lambda: moxml.RelaxNgSchema(note_rng).valid(xml),
        lambda: moxml.relaxng_validate(xml, note_rng),
        lambda: moxml.sax_events(xml),
        lambda: moxml.Reader(xml),
        lambda: list(moxml.iterparse(xml)),
        lambda: moxml.verify_signature(xml),
        lambda: moxml.sign_xml(
            xml,
            hmac_key,
            signature_method="http://www.w3.org/2001/04/xmldsig-more#hmac-sha256",
        ),
    ]
    for call in calls:
        with pytest.raises(moxml.MoxmlError) as info:
            call()
        err = info.value
        assert err.line == 3, err
        assert err.column == 4, err
        assert err.offset == 13, err


def test_document_spans():
    xml = '<r xmlns:p="urn:p" a="1"><p:b>hi</p:b><c/></r>'
    data = xml.encode()
    doc = moxml.parse(data)
    root = doc.root()

    assert doc.node_span(root) == (0, len(data))
    assert doc.start_tag_span(root) == (0, xml.index(">") + 1)
    assert doc.end_tag_span(root) == (len(data) - 4, len(data))
    root_span = doc.node_source_span(root)
    assert root_span == {
        "full": (0, len(data)),
        "start_tag": (0, xml.index(">") + 1),
        "end_tag": (len(data) - 4, len(data)),
        "self_closing": False,
    }

    b = doc.at_xpath("//p:b", namespaces={"p": "urn:p"})
    b_start = xml.index("<p:b>hi</p:b>")
    b_span = doc.node_source_span(b)
    assert b_span["full"] == (b_start, b_start + len("<p:b>hi</p:b>"))
    assert b_span["start_tag"] == (b_start, b_start + 5)
    assert b_span["end_tag"] == (b_start + 7, b_start + len("<p:b>hi</p:b>"))
    assert b_span["self_closing"] is False
    assert doc.start_tag_span(b) == b_span["start_tag"]
    assert doc.end_tag_span(b) == b_span["end_tag"]

    c = doc.at_xpath("//c")
    c_start = xml.index("<c/>")
    assert doc.node_span(c) == (c_start, c_start + 4)
    assert doc.node_source_span(c) == {
        "full": (c_start, c_start + 4),
        "start_tag": (c_start, c_start + 4),
        "end_tag": None,
        "self_closing": True,
    }
    assert doc.end_tag_span(c) is None

    value_start = xml.index('"1"') + 1
    assert doc.attribute_spans(root) == [(value_start, value_start + 1)]
    assert doc.attribute_value_span(root, "a") == (value_start, value_start + 1)
    assert doc.attribute_value_span(root, "missing") is None
    assert data[value_start : value_start + 1] == b"1"


def test_built_documents_and_non_elements_have_no_spans():
    built = moxml.Document.with_root("r")
    root = built.root()
    built.set_attribute(root, "a", "1")
    assert built.node_span(root) is None
    assert built.node_source_span(root) is None
    assert built.start_tag_span(root) is None
    assert built.end_tag_span(root) is None
    assert built.attribute_spans(root) == [None]
    assert built.attribute_value_span(root, "a") is None

    doc = moxml.parse("<r><a>t</a></r>")
    text = doc.append_text(doc.root(), "x")
    assert doc.node_span(text) is None
    assert doc.node_source_span(text) is None
    with pytest.raises(ValueError):
        doc.attribute_spans(text)


def test_element_rows_carry_spans():
    xml = '<r a="1"><b>x</b><c/></r>'
    rows = moxml.parse(xml).element_rows()
    assert rows[0]["span"] == (0, len(xml))
    b_start = xml.index("<b>")
    assert rows[1]["span"] == (b_start, xml.index("</b>") + 4)
    value_start = xml.index('"1"') + 1
    assert rows[0]["attribute_spans"] == [(value_start, value_start + 1)]
    assert rows[1]["attribute_spans"] == []
    c_start = xml.index("<c/>")
    assert rows[2]["span"] == (c_start, c_start + 4)

    built_row = moxml.Document.with_root("r").element_rows()[0]
    assert built_row["span"] is None
    assert built_row["attribute_spans"] == []


def test_spans_count_a_leading_utf8_bom():
    data = b"\xef\xbb\xbf<a/>"
    doc = moxml.parse(data)
    assert doc.node_span(doc.root()) == (3, 7)
    assert doc.element_rows()[0]["span"] == (3, 7)


# -- Schematron --------------------------------------------------------

NOTE_SCH = """<schema xmlns="http://purl.oclc.org/dsdl/schematron" id="items">
  <title>Items</title>
  <ns prefix="ex" uri="urn:ex"/>
  <phase id="ids-only"><active pattern="ids"/></phase>
  <pattern id="ids">
    <rule context="item">
      <let name="id" value="@id"/>
      <assert id="id-unique" role="error"
              test="count(//*[@id = $id]) = 1">duplicate id <value-of select="$id"/></assert>
      <report id="missing-id" role="warning"
              test="not(@id)">item has no id</report>
    </rule>
  </pattern>
  <pattern id="root">
    <rule context="root">
      <assert id="has-item" test="item">root needs an item</assert>
    </rule>
  </pattern>
</schema>"""

FINDING_KEYS = {
    "kind",
    "pattern_id",
    "pattern_title",
    "rule_id",
    "rule_context",
    "assertion_id",
    "role",
    "flag",
    "test",
    "message",
    "path",
    "span",
    "line",
    "column",
}


def test_schematron_schema_validate_and_findings():
    schema = moxml.SchematronSchema(NOTE_SCH)
    assert schema.query_binding == "xpath1"
    assert schema.title == "Items"
    assert schema.schema_id == "items"
    assert schema.default_phase is None
    assert schema.namespaces["ex"] == "urn:ex"
    assert [pattern["id"] for pattern in schema.patterns] == ["ids", "root"]
    assert schema.patterns[0]["rule_count"] == 1
    assert schema.phases == [
        {"id": "ids-only", "active_patterns": ["ids"], "let_count": 0}
    ]

    xml = '<root>\n  <item id="a"/>\n  <item id="a"/>\n  <item/>\n</root>'
    findings = schema.validate(xml)
    assert all(set(finding) == FINDING_KEYS for finding in findings)
    duplicates = [
        finding for finding in findings
        if finding["assertion_id"] == "id-unique"
    ]
    assert len(duplicates) == 3
    first = duplicates[0]
    assert first["kind"] == "assert"
    assert first["pattern_id"] == "ids"
    assert first["rule_context"] == "item"
    assert first["role"] == "error"
    assert first["message"] == "duplicate id a"
    assert first["path"] == "/root[1]/item[1]"
    assert first["line"] == 2
    assert first["column"] == 3
    assert first["span"] == (
        xml.index("<item"),
        xml.index('<item id="a"/>') + len('<item id="a"/>'),
    )
    assert duplicates[1]["path"] == "/root[1]/item[2]"
    assert duplicates[2]["message"] == "duplicate id"
    assert duplicates[2]["path"] == "/root[1]/item[3]"
    reports = [
        finding for finding in findings
        if finding["assertion_id"] == "missing-id"
    ]
    assert len(reports) == 1
    assert reports[0]["kind"] == "report"
    assert reports[0]["message"] == "item has no id"
    assert reports[0]["path"] == "/root[1]/item[3]"
    assert reports[0]["line"] == 4
    assert schema.valid("<root><item id='a'/></root>") is True
    assert schema.valid("<root/>") is False
    assert schema.check(xml) == {
        "valid": False,
        "failed_assertions": 3,
        "reports": 1,
        "total": 4,
    }

    # An explicit phase deactivates the other pattern's rules.
    assert schema.validate("<root/>", phase="ids-only") == []
    assert schema.valid("<root/>", phase="ids-only") is True
    assert schema.check("<root/>") == {
        "valid": False,
        "failed_assertions": 1,
        "reports": 0,
        "total": 1,
    }


def test_schematron_document_input_and_function_form():
    schema = moxml.SchematronSchema(NOTE_SCH)
    doc = moxml.parse("<root><item id='a'/><item id='a'/></root>")
    findings = schema.validate(doc)
    assert findings
    assert all(finding["line"] is None for finding in findings)
    assert findings[0]["path"] == "/root[1]/item[1]"

    assert moxml.schematron_validate(
        "<root><item id='a'/></root>", NOTE_SCH
    ) == []
    assert moxml.schematron_validate("<root/>", schema)
    with pytest.raises(ValueError):
        moxml.SchematronSchema("<schema/>")
    with pytest.raises(TypeError):
        moxml.schematron_validate("<root/>", 42)


def test_schematron_from_file(tmp_path):
    path = tmp_path / "schema.sch"
    path.write_text(NOTE_SCH, encoding="utf-8")
    schema = moxml.SchematronSchema.from_file(str(path))
    assert schema.valid("<root/>") is False
    assert schema.valid("<root><item id='a'/></root>") is True


# -- XSLT --------------------------------------------------------------

NOTE_XSLT = """<xsl:stylesheet xmlns:xsl="http://www.w3.org/1999/XSL/Transform" version="1.0">
  <xsl:param name="label" select="'default'"/>
  <xsl:template match="/"><out count="{count(//item)}"><xsl:value-of select="$label"/></out></xsl:template>
</xsl:stylesheet>"""


def test_xslt_stylesheet_apply_and_transform():
    sheet = moxml.Stylesheet(NOTE_XSLT)
    doc = moxml.parse("<root><item/><item/></root>")
    out = sheet.apply_to_string(doc)
    assert "<out count=\"2\">default</out>" in out
    out = sheet.apply_to_string(doc, params={"label": "hi"})
    assert "<out count=\"2\">hi</out>" in out
    result = sheet.apply_to(doc, params={"label": "hi"})
    assert result.name(result.root()) == "out"
    assert result.text(result.root()) == "hi"

    transformed = moxml.xslt_transform(
        "<root><item/><item/></root>", NOTE_XSLT, params={"label": "x"}
    )
    assert "<out count=\"2\">x</out>" in transformed
    assert "<out count=\"2\">default</out>" in moxml.xslt_transform(
        doc, sheet
    )
    with pytest.raises(ValueError):
        moxml.Stylesheet("<xsl:stylesheet")
    with pytest.raises(TypeError):
        moxml.xslt_transform("<root/>", 42)


def test_xslt_from_file(tmp_path):
    path = tmp_path / "style.xsl"
    path.write_text(NOTE_XSLT, encoding="utf-8")
    sheet = moxml.Stylesheet.from_file(str(path))
    assert "<out count=\"0\">default</out>" in sheet.apply_to_string("<root/>")


EXT_XSLT = """<xsl:stylesheet xmlns:xsl="http://www.w3.org/1999/XSL/Transform" version="1.0">
  <xsl:param name="label" select="'default'"/>
  <xsl:template match="/"><out label="{$label}">
    <v><xsl:value-of select="shout(//item)"/></v>
    <p><xsl:value-of select="pair(//item, 'world')"/></p>
    <c><xsl:if test="flag(//item, 'hello')">yes</xsl:if></c>
  </out></xsl:template>
</xsl:stylesheet>"""


def _ext_functions():
    return {
        "shout": lambda args: args[0].upper(),
        "pair": lambda args: f"{args[0]}:{args[1]}",
        "flag": lambda args: "1" if args[0] == args[1] else "",
    }


def test_xslt_extension_functions():
    sheet = moxml.Stylesheet(EXT_XSLT)
    doc = moxml.parse("<root><item>hello</item></root>")
    out = sheet.apply_to_string(
        doc, params={"label": "run"}, functions=_ext_functions()
    )
    assert 'label="run"' in out
    assert "<v>HELLO</v>" in out
    assert "<p>hello:world</p>" in out
    assert "<c>yes</c>" in out

    result = sheet.apply_to(doc, functions=_ext_functions())
    assert result.name(result.root()) == "out"

    one_call = moxml.xslt_transform(
        doc, EXT_XSLT, params={"label": "one"}, functions=_ext_functions()
    )
    assert 'label="one"' in one_call
    assert "<v>HELLO</v>" in one_call

    # Registrations do not leak into the next transform.
    with pytest.raises(ValueError, match="shout"):
        sheet.apply_to_string(doc)
    with pytest.raises(ValueError, match="shout"):
        moxml.xslt_transform(doc, EXT_XSLT)


def test_xslt_extension_function_declarations_and_validation():
    fn = moxml.ExtensionFunction("shout", lambda args: args[0].upper(), arity=1)
    assert fn.name == "shout"
    assert fn.arity == 1
    assert "shout" in repr(fn)
    pair = moxml.ExtensionFunction(
        "pair", lambda args: ":".join(args), arity=(1, 2)
    )
    assert pair.arity == (1, 2)
    assert moxml.ExtensionFunction("any", lambda args: "").arity is None

    sheet = moxml.Stylesheet(EXT_XSLT)
    out = sheet.apply_to_string(
        "<root><item>hi</item></root>",
        functions={
            "shout": fn,
            "pair": pair,
            "flag": lambda args: "1" if args[0] == args[1] else "",
        },
    )
    assert "<v>HI</v>" in out

    with pytest.raises(ValueError):
        moxml.ExtensionFunction("bad name", lambda args: "")
    with pytest.raises(ValueError):
        moxml.ExtensionFunction("f", lambda args: "", arity=33)
    with pytest.raises(ValueError):
        moxml.ExtensionFunction("f", lambda args: "", arity=(2, 1))
    with pytest.raises(TypeError):
        moxml.ExtensionFunction("f", 42)
    with pytest.raises(ValueError):
        sheet.apply_to_string("<root/>", functions={"other": fn})
    with pytest.raises(TypeError):
        sheet.apply_to_string("<root/>", functions={"f": 42})
    with pytest.raises(TypeError):
        sheet.apply_to_string("<root/>", functions=["shout"])


def test_xslt_extension_function_errors():
    two_arg_sheet = moxml.Stylesheet(
        """<xsl:stylesheet xmlns:xsl="http://www.w3.org/1999/XSL/Transform" version="1.0">
          <xsl:template match="/"><out><xsl:value-of select="shout('a', 'b')"/></out></xsl:template>
        </xsl:stylesheet>"""
    )
    arity_fn = moxml.ExtensionFunction("shout", lambda args: "".join(args), arity=1)
    with pytest.raises(ValueError, match="expects exactly 1 argument, got 2"):
        two_arg_sheet.apply_to_string(
            "<root/>", functions={"shout": arity_fn}
        )

    def failing(args):
        raise RuntimeError("callback boom")

    sheet = moxml.Stylesheet(EXT_XSLT)
    with pytest.raises(ValueError, match="callback boom"):
        sheet.apply_to_string("<root><item>hi</item></root>", functions={"shout": failing})
    with pytest.raises(ValueError, match="must return a str"):
        sheet.apply_to_string(
            "<root><item>hi</item></root>",
            functions={"shout": lambda args: 42},
        )


RECORD_XSLT = """<xsl:stylesheet xmlns:xsl="http://www.w3.org/1999/XSL/Transform" version="1.0">
  <xsl:template match="/">
    <item><xsl:value-of select="/*/@id"/>:<xsl:value-of select="shout(/*/name)"/></item>
  </xsl:template>
</xsl:stylesheet>"""

RECORD_XML = (
    "<feed><record id='1'><name>a</name></record>"
    "<record id='2'><name>b</name></record></feed>"
)


def test_xslt_record_streaming():
    result = moxml.xslt_stream_records(
        RECORD_XML,
        RECORD_XSLT,
        "//record",
        separator="\n",
        functions={"shout": lambda args: args[0].upper()},
    )
    assert result.records == 2
    assert result.bytes_in == len(RECORD_XML.encode())
    assert result.output is not None
    assert result.bytes_written == len(result.output.encode())
    assert result.largest_record_bytes > 0
    assert "<item>1:A</item>" in result.output
    assert "<item>2:B</item>" in result.output
    assert "<?xml" not in result.output
    assert result.output.count("<item>") == 2

    with pytest.raises(ValueError, match="shout"):
        moxml.xslt_stream_records(RECORD_XML, RECORD_XSLT, "//record")

    text_sink = io.StringIO()
    result = moxml.xslt_stream_records(
        RECORD_XML,
        RECORD_XSLT,
        "//record",
        functions={"shout": lambda args: args[0].upper()},
        sink=text_sink,
    )
    assert result.output is None
    assert "<item>1:A</item>" in text_sink.getvalue()

    bytes_sink = io.BytesIO()
    result = moxml.xslt_stream_records(
        RECORD_XML,
        RECORD_XSLT,
        "//record",
        functions={"shout": lambda args: args[0].upper()},
        sink=bytes_sink,
    )
    assert result.output is None
    assert b"<item>1:A</item>" in bytes_sink.getvalue()

    with pytest.raises(ValueError, match="max_record_bytes"):
        moxml.xslt_stream_records(
            RECORD_XML,
            RECORD_XSLT,
            "//record",
            functions={"shout": lambda args: args[0].upper()},
            max_record_bytes=8,
        )

    with pytest.raises(TypeError):
        moxml.xslt_stream_records(
            RECORD_XML, RECORD_XSLT, "//record", sink=object()
        )


def test_xslt_record_streaming_inherits_namespaces():
    sheet = """<xsl:stylesheet xmlns:xsl="http://www.w3.org/1999/XSL/Transform"
        xmlns:f="urn:feed" exclude-result-prefixes="f" version="1.0">
      <xsl:template match="/"><out><xsl:value-of select="/*/f:name"/></out></xsl:template>
    </xsl:stylesheet>"""
    xml = (
        '<f:feed xmlns:f="urn:feed">'
        "<f:record><f:name>alpha</f:name></f:record></f:feed>"
    )
    result = moxml.xslt_stream_records(xml, sheet, "//record")
    assert result.records == 1
    assert result.output is not None
    assert ">alpha</out>" in result.output


def test_xslt_capabilities_report():
    caps = moxml.xslt_capabilities()
    assert caps == {
        "transform": True,
        "params": True,
        "extension_functions": True,
        "result_streaming": True,
        "record_window_streaming": True,
        "schema_aware": True,
    }
    for name in (
        "ExtensionFunction",
        "RecordStreamResult",
        "xslt_capabilities",
        "xslt_stream_records",
    ):
        assert name in moxml.__all__
        assert hasattr(moxml, name)


# -- Streaming C14N / digest ------------------------------------------


class _ChunkedReader:
    def __init__(self, data, size=7):
        self._data = data
        self._size = size
        self._pos = 0

    def read(self, n=-1):
        take = self._size if n is None or n < 0 else min(n, self._size)
        chunk = self._data[self._pos:self._pos + take]
        self._pos += len(chunk)
        return chunk


def test_streaming_matches_dom_canonical_bytes():
    cases = [
        ('<r b="2" a="1"/>', False),
        ("<r><!--c--><a/></r>", False),
        ("<r><!--c--><a/></r>", True),
        ('<n:r xmlns:n="urn:n" xmlns:m="urn:m"><n:a m:k="v"/></n:r>', False),
        ("<r><![CDATA[<raw> & data]]></r>", False),
        ("<r>café — naïve</r>", False),
    ]
    for xml, with_comments in cases:
        want = moxml.canonicalize_xml(xml, with_comments=with_comments)
        want_digest = moxml.canonical_digest_xml(xml, with_comments=with_comments)
        assert moxml.Streaming.canonicalize(xml, with_comments=with_comments) == want
        assert moxml.Streaming.canonicalize(xml.encode(), with_comments=with_comments) == want
        assert moxml.Streaming.digest(xml, with_comments=with_comments) == want_digest
        assert moxml.Streaming.digest(xml.encode(), with_comments=with_comments) == want_digest


def test_streaming_pulls_file_like_sources_in_chunks():
    xml = '<r xmlns:p="urn:p"><a p:k="v">text é</a><!--c--></r>'
    want = moxml.canonicalize_xml(xml, with_comments=True)
    digest = moxml.Streaming.digest(xml, with_comments=True)
    for make_source in (
        lambda: _ChunkedReader(xml),
        lambda: _ChunkedReader(xml.encode(), size=5),
    ):
        assert moxml.Streaming.canonicalize(make_source(), with_comments=True) == want
        assert moxml.Streaming.digest(make_source(), with_comments=True) == digest


def test_streaming_enforces_the_untrusted_profile_bounds():
    with pytest.raises(moxml.DoctypeForbiddenError):
        moxml.Streaming.canonicalize('<!DOCTYPE r><r/>')
    with pytest.raises(moxml.MoxmlError):
        moxml.Streaming.canonicalize("<r>" + "x" * 10000 + "</r>", max_buffer_bytes=64)
    with pytest.raises(moxml.DepthLimitError):
        moxml.Streaming.digest("<a><b><c/></b></a>", max_depth=2)
    with pytest.raises(ValueError):
        moxml.Streaming.canonicalize("<a>")
    with pytest.raises(TypeError):
        moxml.Streaming.digest(42)


# -- XSD / RELAX NG files and schema sets ------------------------------


def test_xsd_and_relaxng_from_file_and_xsd_set(tmp_path):
    xsd_path = tmp_path / "note.xsd"
    xsd_path.write_text(NOTE_XSD, encoding="utf-8")
    from_file = moxml.XsdSchema.from_file(str(xsd_path))
    assert from_file.valid("<note><to>x</to></note>") is True
    assert from_file.valid("<note><wrong/></note>") is False
    from_set = moxml.XsdSchema.from_set([str(xsd_path)])
    assert from_set.valid("<note><to>x</to></note>") is True
    assert from_set.valid("<note><wrong/></note>") is False

    rng_path = tmp_path / "note.rng"
    rng_path.write_text(NOTE_RNG, encoding="utf-8")
    rng = moxml.RelaxNgSchema.from_file(str(rng_path))
    assert rng.valid("<note><to>x</to></note>") is True
    assert rng.valid("<note><bogus/></note>") is False


# -- Format faces: YAML / JSON / TOML ---------------------------------


def test_yaml_parse_core_schema_values():
    value = moxml.parse_yaml(
        "name: Ada\n"
        "items:\n"
        "  - one\n"
        "  - 2\n"
        "ratio: 1.5\n"
        "hex: 0x10\n"
        "octal: 0o17\n"
        "flag: true\n"
        "empty:\n"
        "quoted: '42'\n"
        "untyped: yes\n"
    )
    assert value == {
        "name": "Ada",
        "items": ["one", 2],
        "ratio": 1.5,
        "hex": 16,
        "octal": 15,
        "flag": True,
        "empty": None,
        "quoted": "42",
        "untyped": "yes",  # YAML 1.2 core schema: yes/no are strings
    }


def test_yaml_parse_anchors_tags_and_timestamps():
    assert moxml.parse_yaml("a: &x {k: 1}\nb: *x\n") == {
        "a": {"k": 1},
        "b": {"k": 1},
    }
    # explicit tags resolve to their inner value; timestamps stay ISO strings
    assert moxml.parse_yaml("a: !!str 42\nb: !custom hi\n") == {
        "a": "42",
        "b": "hi",
    }
    assert moxml.parse_yaml("when: 2020-01-02T03:04:05Z\n") == {
        "when": "2020-01-02T03:04:05Z"
    }
    assert moxml.parse_yaml("~") is None
    assert moxml.parse_yaml("- 1\n- 2\n") == [1, 2]


def test_yaml_parse_scalar_edge_values():
    value = moxml.parse_yaml("big: 9223372036854775808\nnan: .nan\ninf: .inf\n")
    assert value["big"] == 2**63
    assert math.isnan(value["nan"])
    assert value["inf"] == math.inf


def test_yaml_parse_all_multi_document():
    assert moxml.parse_yaml_all("---\na: 1\n---\na: 2\n") == [{"a": 1}, {"a": 2}]
    assert moxml.parse_yaml_all("---\n") == [None]
    assert moxml.parse_yaml_all("") == []
    assert moxml.parse_yaml_all("# comment\n") == []
    # the single-document face answers the first document
    assert moxml.parse_yaml("---\na: 1\n---\na: 2\n") == {"a": 1}


def test_yaml_serialize_round_trip():
    value = {
        "name": "Ada",
        "items": [1, 2.5, True, None, "x"],
        "nested": {"a": "b c", "n": "42"},
        "unicode": "é中",
    }
    text = moxml.serialize_yaml(value)
    assert moxml.parse_yaml(text) == value
    assert moxml.serialize_yaml([1, 2]) == "- 1\n- 2"
    assert moxml.serialize_yaml(None) == "null"
    assert moxml.serialize_yaml("hi") == "hi"
    # scalar non-string keys and tuples serialize
    assert moxml.parse_yaml(moxml.serialize_yaml({1: "a", None: "b"})) == {
        1: "a",
        None: "b",
    }
    assert moxml.parse_yaml(moxml.serialize_yaml((1, 2))) == [1, 2]


def test_yaml_serialize_datetimes_as_iso_strings():
    stamp = datetime.datetime(2020, 1, 2, 3, 4, 5, tzinfo=datetime.timezone.utc)
    assert moxml.parse_yaml(moxml.serialize_yaml({"when": stamp})) == {
        "when": "2020-01-02T03:04:05+00:00"
    }
    assert (
        moxml.parse_yaml(moxml.serialize_yaml(datetime.date(2020, 1, 2)))
        == "2020-01-02"
    )


def test_yaml_error_taxonomy():
    with pytest.raises(moxml.MoxmlError) as excinfo:
        moxml.parse_yaml("a:\n  b: 1\n c: 2\n")
    exc = excinfo.value
    assert isinstance(exc, ValueError)
    assert (exc.line, exc.column) == (3, 2)
    assert exc.offset is None
    with pytest.raises(moxml.MoxmlError) as excinfo:
        moxml.parse_yaml("")
    assert "empty YAML stream" in str(excinfo.value)
    assert excinfo.value.line is None
    with pytest.raises(moxml.MoxmlError):
        moxml.parse_yaml_all("a: 1\n---\n[unclosed\n")


def test_yaml_unsupported_values_raise():
    with pytest.raises(TypeError, match="set"):
        moxml.serialize_yaml({1, 2})
    with pytest.raises(TypeError, match="tuple"):
        moxml.serialize_yaml({(1, 2): "x"})
    with pytest.raises(moxml.MoxmlError):
        moxml.serialize_yaml(2**200)
    with pytest.raises(TypeError):
        moxml.parse_yaml("? [1, 2]\n: x\n")  # unhashable mapping key


def test_json_parse_and_serialize_round_trip():
    assert moxml.parse_json(
        '{"name":"Ada","n":1,"x":1.5,"ok":true,"z":null,"a":[1,2]}'
    ) == {
        "name": "Ada",
        "n": 1,
        "x": 1.5,
        "ok": True,
        "z": None,
        "a": [1, 2],
    }
    assert moxml.parse_json("42") == 42
    value = {"name": "Ada", "items": [1, {"b": None}], "ok": True}
    text = moxml.serialize_json(value)
    assert json.loads(text) == value
    # byte-minimal engine output; a container root closes with a newline
    assert moxml.serialize_json({"a": 1}) == '{"a":1}\n'
    assert moxml.serialize_json([1, 2]) == "[1,2]\n"
    assert moxml.serialize_json("x") == '"x"'


def test_json_error_taxonomy():
    with pytest.raises(moxml.MoxmlError) as excinfo:
        moxml.parse_json('{\n "a": 1,\n "b": \n}')
    exc = excinfo.value
    assert isinstance(exc, ValueError)
    assert (exc.line, exc.column, exc.offset) == (4, 1, 18)
    with pytest.raises(moxml.MoxmlError) as excinfo:
        moxml.parse_json('{"a": }')
    assert (excinfo.value.line, excinfo.value.column, excinfo.value.offset) == (
        1,
        7,
        6,
    )


def test_json_unsupported_values_raise():
    with pytest.raises(TypeError, match="object"):
        moxml.serialize_json(object())
    with pytest.raises(TypeError, match="datetime"):
        moxml.serialize_json({"at": datetime.datetime(2020, 1, 2)})
    with pytest.raises(TypeError, match="JSON object keys must be str"):
        moxml.serialize_json({1: "a"})
    with pytest.raises(TypeError):
        moxml.parse_json(b'{"a":1}')


def test_toml_parse_tables_arrays_and_datetimes():
    assert moxml.parse_toml(
        'name = "Ada"\nport = 8080\nratio = 1.5\nflag = true\n'
        'tags = ["a", "b"]\n[server]\nhost = "localhost"\n'
        "[[items]]\nname = 'one'\n[[items]]\nname = 'two'\n"
    ) == {
        "name": "Ada",
        "port": 8080,
        "ratio": 1.5,
        "flag": True,
        "tags": ["a", "b"],
        "server": {"host": "localhost"},
        "items": [{"name": "one"}, {"name": "two"}],
    }
    assert moxml.parse_toml("") == {}
    assert moxml.parse_toml("a.b.c = 1\n") == {"a": {"b": {"c": 1}}}
    assert moxml.parse_toml("a = {b = 1, c = 'x'}\n") == {
        "a": {"b": 1, "c": "x"}
    }


def test_toml_datetime_shapes():
    parsed = moxml.parse_toml(
        "offset = 1979-05-27T07:32:00Z\n"
        "local = 1979-05-27T07:32:00\n"
        "date = 1979-05-27\n"
        "time = 07:32:00\n"
        "frac = 1979-05-27T07:32:00.123456789+05:30\n"
    )
    assert parsed["offset"] == datetime.datetime(
        1979, 5, 27, 7, 32, tzinfo=datetime.timezone.utc
    )
    assert parsed["local"] == datetime.datetime(1979, 5, 27, 7, 32)
    assert parsed["date"] == datetime.date(1979, 5, 27)
    assert parsed["time"] == datetime.time(7, 32)
    frac = parsed["frac"]
    assert frac.utcoffset() == datetime.timedelta(hours=5, minutes=30)
    assert frac.microsecond == 123456  # sub-microsecond digits truncate


def test_toml_datetime_outside_python_range_raises():
    # TOML allows year 0000 and leap seconds; Python datetime does not.
    with pytest.raises(moxml.MoxmlError, match="not representable"):
        moxml.parse_toml("a = 0000-01-01\n")
    with pytest.raises(moxml.MoxmlError, match="not representable"):
        moxml.parse_toml("a = 1979-05-27T23:59:60Z\n")


def test_toml_serialize_round_trip():
    value = {
        "name": "Ada",
        "flag": True,
        "count": 3,
        "ratio": 1.5,
        "tags": ["a", "b"],
        "server": {"host": "localhost", "ports": [80, 443]},
        "items": [{"name": "one"}, {"name": "two"}],
        "offset": datetime.datetime(
            2020, 1, 2, 3, 4, 5, tzinfo=datetime.timezone.utc
        ),
        "local": datetime.datetime(2020, 1, 2, 3, 4, 5),
        "date": datetime.date(2020, 1, 2),
        "time": datetime.time(3, 4, 5, 500000),
    }
    text = moxml.serialize_toml(value)
    assert moxml.parse_toml(text) == value
    assert "name = 'Ada'" in text


def test_toml_error_taxonomy():
    with pytest.raises(moxml.MoxmlError) as excinfo:
        moxml.parse_toml("a = \n")
    exc = excinfo.value
    assert isinstance(exc, ValueError)
    assert (exc.line, exc.column) == (1, 5)
    assert exc.offset is None
    with pytest.raises(moxml.MoxmlError) as excinfo:
        moxml.parse_toml("a = 1\na = 2\n")
    assert (excinfo.value.line, excinfo.value.column) == (2, 6)


def test_toml_unsupported_values_raise():
    with pytest.raises(TypeError, match="None"):
        moxml.serialize_toml({"a": None})
    with pytest.raises(TypeError, match="keys must be str"):
        moxml.serialize_toml({1: "a"})
    with pytest.raises(TypeError, match="top level"):
        moxml.serialize_toml([1, 2])
    with pytest.raises(TypeError, match="object"):
        moxml.serialize_toml({"a": object()})
    with pytest.raises(moxml.MoxmlError):
        moxml.serialize_toml({"a": 2**70})
    with pytest.raises(moxml.MoxmlError):
        moxml.serialize_toml(
            {"a": datetime.time(1, 2, tzinfo=datetime.timezone.utc)}
        )


def test_format_faces_are_exported_and_reported():
    for name in (
        "parse_yaml",
        "parse_yaml_all",
        "serialize_yaml",
        "parse_json",
        "serialize_json",
        "parse_toml",
        "serialize_toml",
        "parse_recover",
        "UnifiedDocument",
    ):
        assert name in moxml.__all__
        assert callable(getattr(moxml, name))


# -- Capability report -------------------------------------------------


CAPABILITY_KEYS = sorted(
    [
        "parse",
        "dom",
        "xpath",
        "xpath2",
        "css",
        "xsd",
        "xsd_set",
        "relaxng",
        "schematron",
        "xslt",
        "c14n",
        "streaming",
        "digest",
        "html",
        "signature",
        "source_spans",
        "parse_error_positions",
        "recover_diagnostics",
        "untrusted_profile",
        "data_plane_rows",
        "unified",
        "yaml",
        "json",
        "toml",
    ]
)


def test_capabilities_report():
    report = moxml.capabilities()
    assert sorted(report) == CAPABILITY_KEYS
    assert all(isinstance(value, bool) for value in report.values())
    for face in (
        "parse",
        "dom",
        "xpath",
        "xpath2",
        "css",
        "xsd",
        "xsd_set",
        "relaxng",
        "schematron",
        "xslt",
        "c14n",
        "streaming",
        "digest",
        "html",
        "signature",
        "source_spans",
        "parse_error_positions",
        "untrusted_profile",
        "data_plane_rows",
        "recover_diagnostics",
        "unified",
        "yaml",
        "json",
        "toml",
    ):
        assert report[face] is True, face


# -- Recover diagnostics and unified model ------------------------------


def test_parse_recover_exposes_diagnostics():
    doc = moxml.parse_recover("<a>\n  <b>\n</a>")
    assert isinstance(doc, moxml.Document)
    diagnostics = doc.parse_diagnostics()
    assert isinstance(diagnostics, list)
    assert diagnostics, "recover parse should report at least one diagnostic"
    for item in diagnostics:
        assert {"kind", "message", "offset", "line", "column"} <= set(item)
        assert isinstance(item["message"], str)
        assert isinstance(item["offset"], int)
    assert moxml.parse("<r/>").parse_diagnostics() == []


def test_unified_document_model():
    doc = moxml.UnifiedDocument.parse("json", '{"root":{"item":["a","b"]}}')
    assert doc.format == "json"
    assert doc.pointer("/root/item/1") == "b"
    assert doc.jsonpath("$.root.item[*]") == ["a", "b"]
    assert doc.query("$.root.item[0]") == ["a"]
    xml = doc.project("xml")
    assert xml.format == "xml"
    assert "<" in xml.to_xml()
    assert len(xml.canonical_digest()) == 64
    assert xml.canonical_digest() == xml.canonical_digest()
    assert xml.as_document().to_xml().startswith("<")
    assert doc.project("yaml").format == "yaml"
    assert moxml.UnifiedDocument.parse_auto("<r a=\"1\">x</r>").format == "xml"
    other = moxml.UnifiedDocument.parse("json", '{"root":{"item":["a","c"]}}')
    changes = doc.diff(other)
    assert any(change["kind"] == "changed" for change in changes)
    assert all({"path", "kind", "old", "new"} <= set(change) for change in changes)
