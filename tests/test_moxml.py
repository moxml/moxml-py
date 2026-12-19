"""Tests for the moxml Python runtime.

The conformance tests drive every row of the four model families the
Python tier serves (builtin_lexical, schema_wildcards, entity_registry,
c14n) through the bindings — the vendored dataset is a snapshot of
moxml/moxml-rs tests/data/moxml-conformance.json at v0.1.10.
"""

import json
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
