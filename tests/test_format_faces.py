"""Format-face parity additions (moxml/moxml-py#30): the CBOR face,
JSON Schema 2020-12, the YAML document model and event stream, the
TOML document model with source spans and edits, TOML<->JSON Schema,
XSD introspection, and the engine/capability/format-face introspection
that records the explicit blockers.

Every face is thin over moxml-rs 0.1.27 (the `moxml::yeptris` /
`moxml::toml` / `moxml::xsd` surfaces) — the engines own the format
algorithms; nothing format-specific is reimplemented in Python.
"""

import datetime
import os

import pytest

import moxml


# -- Engine, capability and format-face introspection -------------------


def test_capabilities_are_the_moxml_rs_report():
    report = moxml.capabilities()
    assert len(report) == 24
    assert all(isinstance(value, bool) for value in report.values())
    # the same answers moxml-rs's capabilities::capabilities() gives
    assert report["yaml"] is True
    assert report["json"] is True
    assert report["toml"] is True
    assert report["xpath2"] is False


def test_engines_registry_report():
    report = moxml.engines()
    assert report["schema"] == "moxml.engine-report/1"
    assert report["spi_version"] == 1
    engines = {entry["manifest"]["name"]: entry for entry in report["engines"]}
    assert {"leptris", "yeptris", "teptris", "reference"} <= set(engines)
    assert engines["leptris"]["manifest"]["implementation"] == "c"
    assert engines["reference"]["manifest"]["implementation"] == "rust"
    for entry in report["engines"]:
        if entry["available"]:
            assert entry["runtime"]["engine_version"]
            assert entry["abi"] == {"status": "ok"}
    formats = {row["format"]: row for row in report["formats"]}
    assert formats["xml"]["selected"] == "reference"
    assert formats["html"]["selected"] == "leptris"
    assert formats["json"]["selected"] == "yeptris"
    assert formats["yaml"]["selected"] == "yeptris"
    assert formats["toml"]["selected"] == "teptris"
    assert formats["cbor"]["selected"] == "yeptris"
    assert formats["json-schema"]["selected"] == "yeptris"
    # blocked formats: no selection, a blocker naming the engine issue
    assert formats["rdf"]["selected"] is None
    assert "leptris/reptirs#1" in formats["rdf"]["blocked"]
    assert formats["jsonld"]["selected"] is None
    assert "leptris/reptirs#1" in formats["jsonld"]["blocked"]
    assert formats["shacl"]["selected"] is None
    assert "leptris/reptirs#3" in formats["shacl"]["blocked"]
    assert formats["package"]["selected"] is None
    assert "leptris/leptris#2689" in formats["package"]["blocked"]


def test_select_engine_and_env_override():
    selection = moxml.select_engine("xml")
    assert selection["format"] == "xml"
    assert selection["engine"] == "reference"
    assert selection["implementation"] == "rust"
    assert selection["reason"] == {"kind": "priority"}
    os.environ["MOXML_ENGINE_XML"] = "leptris"
    try:
        overridden = moxml.select_engine("xml")
        assert overridden["engine"] == "leptris"
        assert overridden["implementation"] == "c"
        assert overridden["reason"] == {
            "kind": "env_override",
            "variable": "MOXML_ENGINE_XML",
            "value": "leptris",
        }
        report = moxml.engines()
        formats = {row["format"]: row for row in report["formats"]}
        assert formats["xml"]["selected"] == "leptris"
        assert formats["xml"]["override_variable"] == "MOXML_ENGINE_XML"
        assert formats["xml"]["override_value"] == "leptris"
    finally:
        del os.environ["MOXML_ENGINE_XML"]
    os.environ["MOXML_ENGINE_XML"] = "bogus"
    try:
        with pytest.raises(moxml.MoxmlError, match="names no engine"):
            moxml.select_engine("xml")
        report = moxml.engines()
        formats = {row["format"]: row for row in report["formats"]}
        assert formats["xml"]["error"]
    finally:
        del os.environ["MOXML_ENGINE_XML"]
    with pytest.raises(moxml.MoxmlError):
        moxml.select_engine("no-such-format")


def test_format_faces_records_served_and_blocked():
    faces = moxml.format_faces()
    for name in (
        "json",
        "json_duplicate_key_rejection",
        "jsonl",
        "yaml",
        "yaml_document_model",
        "yaml_events",
        "toml",
        "toml_document_model",
        "toml_schema",
        "cbor",
        "cbor_canonical_encode",
        "jsonschema",
        "schema_introspection",
        "dtd",
        "engine_selection_registry",
    ):
        assert faces[name]["served"] is True, name
    for name, blocker in (
        ("jsonld", "leptris/reptirs#2"),
        ("rdf", "leptris/reptirs#1"),
        ("package", "leptris/leptris#2689"),
        ("shacl", "leptris/reptirs#3"),
        ("shex", "leptris/reptirs#3"),
    ):
        assert faces[name]["served"] is False, name
        assert faces[name]["blocker"] == blocker, name
        assert faces[name]["note"], name


# -- CBOR face (RFC 8949) ----------------------------------------------


def test_cbor_decodes_rfc_8949_appendix_a_items():
    assert moxml.parse_cbor(bytes([0xF6])) is None
    assert moxml.parse_cbor(bytes([0xF5])) is True
    assert moxml.parse_cbor(bytes([0xF4])) is False
    assert moxml.parse_cbor(bytes([0x01])) == 1
    assert moxml.parse_cbor(bytes([0x24])) == -5
    assert moxml.parse_cbor(bytes([0x61, 0x61])) == "a"
    assert moxml.parse_cbor(bytes([0x82, 0x01, 0x02])) == [1, 2]
    assert moxml.parse_cbor(bytes([0xA2, 0x61, 0x61, 0x01, 0x61, 0x62, 0x02])) == {
        "a": 1,
        "b": 2,
    }
    assert moxml.parse_cbor(bytearray([0x01])) == 1


def test_cbor_encodes_known_items_and_round_trips():
    assert moxml.serialize_cbor(None) == bytes([0xF6])
    assert moxml.serialize_cbor(True) == bytes([0xF5])
    assert moxml.serialize_cbor(1) == bytes([0x01])
    assert moxml.serialize_cbor(-5) == bytes([0x24])
    assert moxml.serialize_cbor("a") == bytes([0x61, 0x61])
    value = {"list": [1, 2.5, "x", None, True], "nested": {"k": "v"}}
    assert moxml.parse_cbor(moxml.serialize_cbor(value)) == value


def test_cbor_encode_is_canonical_by_default():
    # moxml::cbor::encode_with(EncodeOptions::canonical(true)): RFC 8949
    # section 4.2.1 map keys sorted bytewise on their encoded forms.
    encoded = moxml.serialize_cbor({"b": 2, "a": 1})
    assert encoded == bytes([0xA2, 0x61, 0x61, 0x01, 0x61, 0x62, 0x02])
    assert moxml.parse_cbor(encoded) == {"b": 2, "a": 1}
    # canonical=False keeps insertion order
    insertion = moxml.serialize_cbor({"b": 2, "a": 1}, canonical=False)
    assert insertion == bytes([0xA2, 0x61, 0x62, 0x02, 0x61, 0x61, 0x01])


def test_cbor_errors_carry_the_byte_offset():
    with pytest.raises(moxml.MoxmlError) as excinfo:
        moxml.parse_cbor(bytes([0x69]))
    exc = excinfo.value
    assert isinstance(exc, ValueError)
    assert exc.offset == 1
    assert exc.line is None
    with pytest.raises(TypeError, match="bytes"):
        moxml.parse_cbor("not bytes")
    with pytest.raises(TypeError, match="CBOR"):
        moxml.serialize_cbor({"a": datetime.date(2020, 1, 2)})
    with pytest.raises(TypeError, match="object"):
        moxml.serialize_cbor(object())


# -- JSON Schema 2020-12 -------------------------------------------------


def test_json_schema_compiles_and_validates():
    schema = moxml.JsonSchema(
        {
            "type": "object",
            "required": ["a"],
            "properties": {"port": {"type": "integer", "minimum": 1}},
        }
    )
    assert schema.is_valid({"a": 1, "port": 8080}) is True
    assert schema.validate({"a": 1, "port": 8080}) == []
    violations = schema.validate({"a": 1, "port": 0})
    assert len(violations) == 1
    violation = violations[0]
    assert set(violation) == {
        "code",
        "keyword",
        "path",
        "schema_path",
        "message",
        "line",
        "col",
        "offset",
    }
    assert violation["keyword"] == "minimum"
    assert violation["path"] == "/port"
    # schema_path is the engine's keyword-location derivation (the
    # diagnostic code names the keyword; the engine report is flat).
    assert violation["schema_path"] == "/minimum"
    assert "minimum" in violation["message"]
    assert violation["line"] >= 1
    required = schema.validate({"port": 1})
    assert [item["keyword"] for item in required] == ["required"]
    assert required[0]["path"] == "/a"


def test_json_schema_accepts_text_and_the_convenience_function():
    schema_text = '{"type":"object","required":["a"]}'
    compiled = moxml.JsonSchema(schema_text)
    assert compiled.validate('{"a": 1}') == []
    assert [v["keyword"] for v in compiled.validate('{"b": 1}')] == ["required"]
    assert moxml.json_schema_validate({"b": 1}, schema_text)[0]["keyword"] == "required"
    assert moxml.json_schema_validate('{"a": 1}', compiled) == []
    assert moxml.json_schema_validate({"a": 1}, {"type": "object"}) == []


def test_json_schema_rejects_unparseable_schema():
    with pytest.raises(moxml.MoxmlError):
        moxml.JsonSchema("{bad")
    with pytest.raises(TypeError):
        moxml.JsonSchema({1: "a"})


# -- XSD introspection ---------------------------------------------------


XSD_SCHEMA = """<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
  <xs:element name="note" type="noteType">
    <xs:annotation>
      <xs:documentation>A note document.</xs:documentation>
    </xs:annotation>
  </xs:element>
  <xs:element name="memo" type="xs:string"/>
  <xs:complexType name="noteType">
    <xs:sequence>
      <xs:element name="to" type="xs:string">
        <xs:annotation>
          <xs:documentation>Recipient of the note.</xs:documentation>
        </xs:annotation>
      </xs:element>
      <xs:element name="item" minOccurs="0" maxOccurs="unbounded">
        <xs:complexType>
          <xs:choice>
            <xs:element ref="memo"/>
            <xs:element name="link" type="xs:anyURI"/>
          </xs:choice>
        </xs:complexType>
      </xs:element>
    </xs:sequence>
    <xs:attribute name="id" type="xs:ID" use="required">
      <xs:annotation>
        <xs:documentation>Unique identifier.</xs:documentation>
      </xs:annotation>
    </xs:attribute>
    <xs:attribute name="priority" type="priorityType" default="medium">
      <xs:annotation>
        <xs:documentation>Delivery priority.</xs:documentation>
      </xs:annotation>
    </xs:attribute>
  </xs:complexType>
  <xs:simpleType name="priorityType">
    <xs:restriction base="xs:string">
      <xs:enumeration value="low"/>
      <xs:enumeration value="medium"/>
      <xs:enumeration value="high"/>
    </xs:restriction>
  </xs:simpleType>
  <xs:simpleType name="levelType">
    <xs:restriction base="priorityType"/>
  </xs:simpleType>
</xs:schema>"""


def test_xsd_introspection_root_elements_and_target_namespace():
    schema = moxml.XsdSchema(XSD_SCHEMA)
    assert schema.root_elements() == ["memo", "note"]
    assert schema.target_namespace is None
    assert schema.declarations > 0
    assert schema.version == "1.0"


def test_xsd_element_info_describes_children_attributes_and_documentation():
    schema = moxml.XsdSchema(XSD_SCHEMA)
    note = schema.element_info("note")
    assert note["name"] == "note"
    assert note["type_name"] == "noteType"
    assert note["documentation"] == "A note document."
    assert note["children"] == ["to", "item"]
    assert note["namespace"] is None
    assert note["enumerations"] == []
    attributes = {attribute["name"]: attribute for attribute in note["attributes"]}
    assert set(attributes) == {"id", "priority"}
    assert attributes["id"]["required"] is True
    assert attributes["id"]["type_name"] == "xs:ID"
    assert attributes["id"]["documentation"] == "Unique identifier."
    assert attributes["priority"]["required"] is False
    assert attributes["priority"]["enumerations"] == ["low", "medium", "high"]
    assert attributes["priority"]["documentation"] == "Delivery priority."
    assert schema.element_info("missing") is None


def test_xsd_element_info_resolves_inline_and_referenced_declarations():
    schema = moxml.XsdSchema(XSD_SCHEMA)
    item = schema.element_info("item")
    assert item["children"] == ["memo", "link"]
    assert item["type_name"] is None
    assert schema.element_info("link")["type_name"] == "xs:anyURI"
    assert schema.element_info("memo")["type_name"] == "xs:string"


def test_xsd_element_model_exposes_the_particle_tree():
    schema = moxml.XsdSchema(XSD_SCHEMA)
    model = schema.element_model("note")
    assert set(model) == {
        "element",
        "content",
        "any_attribute",
        "nillable",
        "abstract",
    }
    assert model["element"]["name"] == "note"
    assert model["nillable"] is False
    assert model["abstract"] is False
    assert model["any_attribute"] is None
    content = model["content"]
    assert content["kind"] == "sequence"
    assert [child["kind"] for child in content["children"]] == ["element", "element"]
    to, item = content["children"]
    assert to["name"] == "to"
    assert to["min_occurs"] == 1
    assert to["max_occurs"] == 1
    assert item["name"] == "item"
    assert item["min_occurs"] == 0
    assert item["max_occurs"] is None  # unbounded
    assert item["children"] == []  # leaf in the parent's particle tree
    # the inline complexType's content model is the element's own model
    choice = schema.element_model("item")["content"]
    assert choice["kind"] == "choice"
    assert [child["name"] for child in choice["children"]] == ["memo", "link"]
    assert [child["type_name"] for child in choice["children"]] == [
        "xs:string",
        "xs:anyURI",
    ]


def test_xsd_element_model_at_path_follows_children():
    schema = moxml.XsdSchema(XSD_SCHEMA)
    by_path = schema.element_model_at_path(["note", "item"])
    assert by_path["element"]["name"] == "item"
    assert by_path["content"]["kind"] == "choice"
    assert by_path["content"] == schema.element_model("item")["content"]
    assert schema.element_model_at_path(["note", "missing"]) is None


def test_xsd_enumerations_follow_restriction_chains():
    schema = moxml.XsdSchema(XSD_SCHEMA)
    assert schema.enumerations("priorityType") == ["low", "medium", "high"]
    assert schema.enumerations("levelType") == ["low", "medium", "high"]
    assert schema.enumerations("xs:string") == []
    assert schema.enumerations("unknownType") == []


# -- YAML document model and event stream --------------------------------


def test_yaml_document_preserves_tags_anchors_aliases_and_styles():
    document = moxml.YamlDocument.parse(
        "a: &x 1\nb: *x\nc: !!str 3\nd: 'quoted'\n---\nsecond: true\n"
    )
    assert document.document_count == 2
    root = document.root(0)
    assert root.kind == "mapping"
    pairs = root.entries()
    assert [key.value for key, _ in pairs] == ["a", "b", "c", "d"]
    a = pairs[0][1]
    assert (a.kind, a.value, a.anchor, a.style) == ("scalar", "1", "x", "plain")
    b = pairs[1][1]
    assert b.kind == "alias"
    assert b.value == "x"
    assert b.alias_target.kind == "scalar"
    assert b.alias_target.value == "1"
    assert b.alias_target.anchor == "x"
    c = pairs[2][1]
    assert c.value == "3"
    assert c.tag == "tag:yaml.org,2002:str"
    d = pairs[3][1]
    assert d.style == "single"
    assert d.value == "quoted"
    assert document.root(1).entries()[0][0].value == "second"
    assert document.root(2) is None
    roots = document.roots()
    assert len(roots) == 2
    assert roots[1].entries()[0][1].value == "true"


def test_yaml_document_keeps_duplicate_mapping_pairs_in_order():
    document = moxml.YamlDocument("x: 1\nx: 2\n")
    pairs = document.root().entries()
    assert [(key.value, value.value) for key, value in pairs] == [("x", "1"), ("x", "2")]


def test_yaml_document_sequences_and_scalars():
    document = moxml.YamlDocument.parse("- 1\n- two\n- [3, 4]\n")
    root = document.root()
    assert root.kind == "sequence"
    assert [item.value for item in root.items()[:2]] == ["1", "two"]
    nested = root.items()[2]
    assert nested.kind == "sequence"
    assert [item.value for item in nested.items()] == ["3", "4"]
    scalar = moxml.YamlDocument.parse("\"hello\"").root()
    assert scalar.kind == "scalar"
    assert scalar.value == "hello"
    assert scalar.style == "double"


def test_yaml_document_errors_are_positioned():
    with pytest.raises(moxml.MoxmlError) as excinfo:
        moxml.YamlDocument.parse("a:\n  b: 1\n c: 2\n")
    assert (excinfo.value.line, excinfo.value.column) == (3, 2)
    with pytest.raises(moxml.MoxmlError):
        moxml.YamlDocument.parse("a: [1\n")


def test_yaml_events_expose_markers_anchors_aliases_tags_and_marks():
    events = moxml.yaml_events("a: &x 1\nb: *x\n---\nc: !!str 3\n")
    assert events[0]["type"] == "stream-start"
    assert events[-1]["type"] == "stream-end"
    anchored = next(event for event in events if event.get("anchor") == "x")
    assert anchored["type"] == "scalar"
    assert anchored["value"] == "1"
    assert anchored["style"] == "plain"
    assert (anchored["line"], anchored["column"]) == (1, 4)
    assert (anchored["end_line"], anchored["end_column"]) == (1, 8)
    assert anchored["implicit"] is True
    alias = next(event for event in events if event["type"] == "alias")
    assert alias["value"] == "x"
    assert (alias["line"], alias["column"]) == (2, 4)
    marked = next(
        event
        for event in events
        if event["type"] == "document-start" and event["explicit"]
    )
    assert marked["line"] == 3
    tagged = next(
        event
        for event in events
        if event["type"] == "scalar" and event.get("value") == "3"
    )
    assert tagged["tag"] == "tag:yaml.org,2002:str"
    assert tagged["style"] == "plain"


def test_yaml_events_error_is_positioned():
    with pytest.raises(moxml.MoxmlError) as excinfo:
        moxml.yaml_events("a: [1\n")
    assert excinfo.value.line is not None and excinfo.value.line >= 1


# -- TOML document model --------------------------------------------------


TOML_SOURCE = '# comment\na = 1\n[server]\nport = 8080\nhost = "x" # tail\n'


def test_toml_document_lookup_and_spans():
    document = moxml.TomlDocument.parse(TOML_SOURCE)
    assert document.value() == {"a": 1, "server": {"port": 8080, "host": "x"}}
    assert document.root_table() == {"a": 1, "server": {"port": 8080, "host": "x"}}
    assert document.get("a") == 1
    assert document.get("server.port") == 8080
    assert document.get("server") == {"port": 8080, "host": "x"}
    assert document.get("missing") is None
    assert document.span("server.port") == (32, 36)
    assert document.span("missing") is None


def test_toml_document_sourcemap_covers_statements_and_comments():
    document = moxml.TomlDocument.parse(TOML_SOURCE)
    spans = document.sourcemap()
    assert [span["kind"] for span in spans] == [
        "comment",
        "keyvalue",
        "table",
        "keyvalue",
        "keyvalue",
        "comment",
    ]
    assert spans[1] == {
        "kind": "keyvalue",
        "start": 10,
        "end": 15,
        "line": 2,
        "column": 1,
        "key": "a",
        "key_start": 10,
        "key_end": 11,
        "value_start": 14,
        "value_end": 15,
    }
    assert spans[2] == {
        "kind": "table",
        "start": 16,
        "end": 24,
        "line": 3,
        "column": 1,
        "key": "server",
        "key_start": 17,
        "key_end": 23,
        "value_start": 0,
        "value_end": 0,
    }
    assert spans[3]["key"] == "port"
    assert (spans[3]["value_start"], spans[3]["value_end"]) == (32, 36)
    assert spans[5]["kind"] == "comment"
    assert (spans[5]["line"], spans[5]["column"]) == (5, 12)


def test_toml_document_canonical_and_json_emits():
    document = moxml.TomlDocument.parse('name = "Ada"\n[server]\nport = 8080\n')
    assert document.to_toml_string() == "name = 'Ada'\n[server]\nport = 8080\n"
    assert document.to_json_natural_string() == '{"name":"Ada","server":{"port":8080}}'
    assert "8080" in document.to_json_string()


def test_toml_document_format_preserving_edits():
    document = moxml.TomlDocument.parse(TOML_SOURCE)
    document.set_value("a", "42")
    document.table_set("server", "host", "'y'")
    assert (
        document.emit_preserving()
        == "# comment\na = 42\n[server]\nport = 8080\nhost = 'y' # tail\n"
    )
    assert document.get("a") == 42
    assert document.get("server.host") == "y"
    assert "a = 42" in document.to_toml_string()


def test_toml_document_table_rename_remove_and_array_append():
    document = moxml.TomlDocument.parse(
        "a = 1\n[server]\nport = 8080\n[extra]\nx = 1\n"
    )
    document.rename_key("server", "port", "listen")
    assert document.get("server.listen") == 8080
    document.remove_table("extra")
    assert document.get("extra") is None
    document.table_remove("server", "listen")
    assert document.get("server.listen") is None
    arrays = moxml.TomlDocument.parse("items = [1]\n")
    arrays.array_append("items", "2")
    assert arrays.get("items") == [1, 2]
    assert arrays.emit_preserving() == "items = [1, 2]\n"


def test_toml_document_strict_grammar_and_positions():
    assert moxml.parse_toml('a = "\\e"') == {"a": "\u001b"}
    with pytest.raises(moxml.MoxmlError) as excinfo:
        moxml.parse_toml('a = "\\e"', strict_toml_1_0=True)
    assert (excinfo.value.line, excinfo.value.column) == (1, 6)
    with pytest.raises(moxml.MoxmlError) as excinfo:
        moxml.TomlDocument.parse('a = "\\e"', strict_toml_1_0=True)
    assert (excinfo.value.line, excinfo.value.column) == (1, 6)
    with pytest.raises(moxml.MoxmlError) as excinfo:
        moxml.TomlDocument.parse("a = \n")
    exc = excinfo.value
    assert isinstance(exc, ValueError)
    assert (exc.line, exc.column) == (1, 5)
    with pytest.raises(moxml.MoxmlError):
        moxml.TomlDocument.parse("a = 1\na = 2\n")


# -- TOML <-> JSON Schema 2020-12 ----------------------------------------


def test_toml_schema_compiles_and_validates():
    schema = moxml.TomlSchema({"properties": {"port": {"type": "integer"}}})
    assert schema.is_valid("port = 8080\n") is True
    assert schema.validate("port = 8080\n") == []
    violations = schema.validate('port = "x"\n')
    assert violations == [
        {
            "path": "/port",
            "schema_path": "/type",
            "message": "expected integer, got string",
        }
    ]
    assert schema.is_valid('port = "x"\n') is False
    assert moxml.TomlSchema('{"properties":{"port":{"type":"integer"}}}').is_valid(
        "port = 1\n"
    )
    with pytest.raises(moxml.MoxmlError):
        moxml.TomlSchema("{bad")
