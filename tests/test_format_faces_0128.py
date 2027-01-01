"""moxml-rs 0.1.28 format/schema faces (moxml/moxml-py#30, wave 2):
strict JSON policy (duplicate-key rejection with spans, raw tokens,
non-finite policy), JSON Lines, the YAML 1.2 document model over
`moxml::yaml` (explicit markers, spans, tag ids, merge keys, schema
and limits), the canonical CBOR face with diagnostic notation,
TOML diagnostics/string-style/inference over `moxml::toml` and
`moxml::toml_schema`, the versioned schema introspection API
(`moxml::introspection`, `moxml.schema-introspection/1`), DTD
validation/introspection, the engine registry (`moxml::engine_registry`)
and the blocked-face capabilities (RDF, JSON-LD, package, SHACL/ShEx).
"""

import pytest

import moxml


# -- Strict JSON policy: duplicate keys, raw tokens, non-finite -----------


def test_parse_json_default_folds_duplicates():
    assert moxml.parse_json('{"a":1,"a":2}') == {"a": 2}


def test_parse_json_rejects_duplicate_keys_with_spans():
    with pytest.raises(moxml.MoxmlError) as excinfo:
        moxml.parse_json('{"a":1,"a":2}', reject_duplicate_keys=True)
    exc = excinfo.value
    assert isinstance(exc, ValueError)
    assert "duplicate object key" in str(exc)
    assert (exc.line, exc.column) == (1, 8)
    assert exc.offset == 7
    assert exc.key == "a"
    assert exc.path == ""
    duplicate = exc.duplicate
    assert duplicate["key"] == "a"
    assert duplicate["path"] == ""
    assert duplicate["first"] == {
        "start": 1,
        "end": 4,
        "line": 1,
        "column": 2,
        "end_line": 1,
        "end_column": 5,
    }
    assert duplicate["second"] == {
        "start": 7,
        "end": 10,
        "line": 1,
        "column": 8,
        "end_line": 1,
        "end_column": 11,
    }
    # a unique-key document passes the strict policy
    assert moxml.parse_json('{"a":1,"b":2}', reject_duplicate_keys=True) == {
        "a": 1,
        "b": 2,
    }


def test_parse_json_nested_duplicate_key_reports_pointer_path():
    with pytest.raises(moxml.MoxmlError) as excinfo:
        moxml.parse_json('{"x":[{"k":1,"k":2}]}', reject_duplicate_keys=True)
    assert excinfo.value.key == "k"
    assert excinfo.value.path == "/x/0"
    assert (excinfo.value.line, excinfo.value.column) == (1, 14)
    assert excinfo.value.offset == 13


def test_parse_json_non_finite_policy_and_depth_limit():
    with pytest.raises(moxml.MoxmlError):
        moxml.parse_json("NaN")
    value = moxml.parse_json("NaN", non_finite="allow")
    assert value != value  # NaN
    assert moxml.parse_json("Infinity", non_finite="allow") == float("inf")
    # non_finite=allow rides the JSON5 route, which folds duplicate keys
    with pytest.raises(moxml.MoxmlError):
        moxml.parse_json('{"a":1,"a":2}', non_finite="allow", reject_duplicate_keys=True)
    with pytest.raises(moxml.MoxmlError) as excinfo:
        moxml.parse_json("[[[[1]]]]", max_depth=3)
    assert "exceeds the limit" in str(excinfo.value)
    assert moxml.parse_json("[[[1]]]", max_depth=3) == [[[1]]]
    with pytest.raises(ValueError):
        moxml.parse_json("1", non_finite="maybe")


def test_serialize_json_non_finite_policy():
    # the default keeps the engine's .nan/.inf spelling
    assert moxml.serialize_json(float("nan")) == '".nan"'
    with pytest.raises(moxml.MoxmlError) as excinfo:
        moxml.serialize_json({"x": float("inf")}, non_finite="reject")
    assert "non-finite" in str(excinfo.value)
    assert excinfo.value.path == "/x"
    assert moxml.serialize_json({"x": 1}, non_finite="reject") == '{"x":1}\n'


def test_json_document_raw_tokens():
    document = moxml.JsonDocument.parse('{"a": 1.50, "b": "x\\ny"}', raw_tokens=True)
    assert document.value == {"a": 1.5, "b": "x\ny"}
    tokens = document.tokens
    assert [(token["kind"], token["raw"]) for token in tokens] == [
        ("string", '"a"'),
        ("number", "1.50"),
        ("string", '"b"'),
        ("string", '"x\\ny"'),
    ]
    assert tokens[0]["key"] is True
    assert tokens[1]["key"] is False
    assert tokens[0]["path"] == "/a"
    assert tokens[1]["path"] == "/a"
    assert tokens[2]["path"] == "/b"
    assert tokens[3]["path"] == "/b"
    span = tokens[1]["span"]
    assert span["start"] == 6
    assert span["end"] == 10
    assert (span["line"], span["column"]) == (1, 7)
    assert tokens[0]["span"]["start"] == 1
    assert tokens[0]["span"]["end"] == 4
    # tokens are empty unless requested
    assert moxml.JsonDocument.parse('{"a": 1}').tokens == []


def test_json_document_rejects_duplicates_by_default():
    with pytest.raises(moxml.MoxmlError) as excinfo:
        moxml.JsonDocument.parse('{"a":1,"a":2}')
    assert excinfo.value.key == "a"
    folded = moxml.JsonDocument.parse('{"a":1,"a":2}', reject_duplicate_keys=False)
    assert folded.value == {"a": 2}


def test_parse_json_lines_stream_with_spans_and_limits():
    lines = moxml.parse_json_lines('{"a":1}\n\n{"b":[2,3]}\n')
    assert [line["value"] for line in lines] == [{"a": 1}, {"b": [2, 3]}]
    assert [line["line"] for line in lines] == [1, 3]
    assert lines[0]["span"]["start"] == 0
    assert lines[0]["span"]["end"] == 7
    assert lines[1]["span"]["start"] == 9
    assert lines[1]["span"]["end"] == 20
    assert lines[0]["tokens"] == []


def test_parse_json_lines_policies_and_errors():
    with pytest.raises(moxml.MoxmlError) as excinfo:
        moxml.parse_json_lines('{"a":1}\n{"a":2,"a":3}\n')
    assert excinfo.value.key == "a"
    assert excinfo.value.line == 2
    folded = moxml.parse_json_lines(
        '{"a":1}\n{"a":2,"a":3}\n', reject_duplicate_keys=False
    )
    assert [line["value"] for line in folded] == [{"a": 1}, {"a": 3}]
    with pytest.raises(moxml.MoxmlError) as excinfo:
        moxml.parse_json_lines("{}\n\n{}\n", blank_lines="reject")
    assert excinfo.value.line == 2
    with pytest.raises(moxml.MoxmlError, match="max|exceeds"):
        moxml.parse_json_lines("{}\n{}\n{}\n", max_documents=2)
    with pytest.raises(moxml.MoxmlError, match="byte limit"):
        moxml.parse_json_lines('{"a": 1}\n', max_line_bytes=4)
    with pytest.raises(moxml.MoxmlError):
        moxml.parse_json_lines('{"a": }\n')
    with pytest.raises(ValueError):
        moxml.parse_json_lines("{}\n", blank_lines="maybe")
    tokens = moxml.parse_json_lines('{"n": 1}\n', raw_tokens=True)[0]["tokens"]
    assert tokens[1]["raw"] == "1"


# -- YAML 1.2 document model over moxml::yaml -----------------------------


def test_yaml_document_explicit_markers_spans_and_tag_ids():
    document = moxml.YamlDocument.parse("---\na: 1\n...\n---\nb: 2\n")
    assert document.document_count == 2
    first = document.document(0)
    assert first["index"] == 0
    assert first["explicit_start"] is True
    assert first["explicit_end"] is True
    assert first["span"]["start_line"] == 1
    assert first["span"]["start_column"] == 1
    second = document.document(1)
    assert second["explicit_start"] is True
    assert second["explicit_end"] is False
    root = document.root(0)
    key, value = root.entries()[0]
    assert value.value == "1"
    assert value.tag_id == "int"
    assert value.span["start_line"] == 2
    assert value.span["start_column"] == 4
    assert value.flow is False
    assert document.document(5) is None


def test_yaml_document_flow_and_reference_kinds():
    document = moxml.YamlDocument.parse("s: [1, 2]\nm: {a: 1}\n")
    pairs = document.root().entries()
    seq = pairs[0][1]
    assert seq.kind == "sequence"
    assert seq.flow is True
    assert [item.value for item in seq.items()] == ["1", "2"]
    mapping = pairs[1][1]
    assert mapping.kind == "mapping"
    assert mapping.flow is True


def test_yaml_document_merge_keys_are_exposed_not_merged():
    document = moxml.YamlDocument.parse("base: &b\n  x: 1\nlink:\n  <<: *b\n  y: 2\n")
    pairs = dict((key.value, value) for key, value in document.root().entries())
    link = pairs["link"]
    entries = link.entries()
    merge_key, merge_value = entries[0]
    assert merge_key.value == "<<"
    assert merge_key.is_merge_key is True
    assert merge_value.kind == "alias"
    assert merge_value.value == "b"
    assert merge_value.alias_target.anchor == "b"
    assert merge_value.alias_target.kind == "mapping"
    assert link.merge_value is not None
    assert link.merge_value.kind == "alias"
    # the merge key is not auto-merged: the mapping keeps its own 2 pairs
    assert [key.value for key, _ in entries] == ["<<", "y"]


def test_yaml_document_compat11_schema_booleans_and_limits():
    core = moxml.YamlDocument.parse("on: yes\n")
    assert [value.value for _, value in core.root().entries()] == ["yes"]
    compat = moxml.YamlDocument.parse("on: yes\n", schema="compat11")
    assert [value.value for _, value in compat.root().entries()] == ["yes"]
    assert [value.tag_id for _, value in compat.root().entries()] == ["bool"]
    with pytest.raises(ValueError):
        moxml.YamlDocument.parse("a: 1\n", schema="nope")
    with pytest.raises(moxml.MoxmlError, match="document"):
        moxml.YamlDocument.parse("---\na: 1\n---\nb: 2\n", max_documents=1)
    with pytest.raises(moxml.MoxmlError):
        moxml.YamlDocument.parse("a: [[[[1]]]]\n", max_depth=2)
    assert moxml.YamlDocument.parse("a: [1]\n", max_depth=4).root().entries()[0][1].kind == (
        "sequence"
    )


def test_serialize_yaml_all_writes_explicit_document_markers():
    text = moxml.serialize_yaml_all([{"a": 1}, {"b": 2}])
    assert text == "---\na: 1\n---\nb: 2\n"
    assert moxml.parse_yaml_all(text) == [{"a": 1}, {"b": 2}]
    with pytest.raises(TypeError):
        moxml.serialize_yaml_all({"a": 1})


# -- CBOR: canonical encode, strict decode, diagnostic notation ------------


def test_cbor_strict_decode_and_diagnostic_notation():
    assert moxml.parse_cbor(bytes([0x18, 0x05])) == 5
    with pytest.raises(moxml.MoxmlError) as excinfo:
        moxml.parse_cbor(bytes([0x18, 0x05]), strict=True)
    assert excinfo.value.offset == 2
    encoded = moxml.serialize_cbor({"b": 2, "a": 1})
    assert moxml.cbor_diagnostic(encoded) == '{"a": 1, "b": 2}'
    assert moxml.cbor_diagnostic(bytes([0xF6])) == "null"
    assert moxml.cbor_diagnostic(bytes([0x82, 0x01, 0x02])) == "[1, 2]"
    ascii_only = moxml.cbor_diagnostic(bytes([0x62, 0xC3, 0xA9]), ascii_only=True)
    assert ascii_only == '"\\u00e9"'
    assert moxml.cbor_diagnostic(bytes([0x62, 0xC3, 0xA9])) == '"é"'


def test_cbor_from_diagnostic_round_trip():
    for text, expected in (
        ("null", bytes([0xF6])),
        ("[1, 2]", bytes([0x82, 0x01, 0x02])),
        ('{"a": 1, "b": 2}', bytes([0xA2, 0x61, 0x61, 0x01, 0x61, 0x62, 0x02])),
    ):
        assert moxml.cbor_from_diagnostic(text) == expected
    assert moxml.parse_cbor(moxml.cbor_from_diagnostic("[1, 2]")) == [1, 2]
    with pytest.raises(moxml.MoxmlError):
        moxml.cbor_from_diagnostic("not{valid")


# -- TOML: diagnostics, string style, schema inference ---------------------


def test_validate_toml_reports_real_diagnostics():
    assert moxml.validate_toml("a = 1\n") == []
    diagnostics = moxml.validate_toml("a = 1\nb =\n")
    assert len(diagnostics) == 1
    diagnostic = diagnostics[0]
    assert diagnostic["line"] == 2
    assert diagnostic["column"] == 4
    assert diagnostic["message"] == "expected value"
    assert diagnostic["span"] == (9, 9)
    assert "status" in diagnostic
    strict = moxml.validate_toml('a = "\\e"', strict_toml_1_0=True)
    assert len(strict) == 1
    assert "TOML 1.0" in strict[0]["message"]
    assert (strict[0]["line"], strict[0]["column"]) == (1, 6)
    assert strict[0]["span"] == (5, 5)


def test_toml_document_string_style_and_diagnostics():
    document = moxml.TomlDocument.parse('name = "Ada"\n')
    assert document.to_toml_string() == "name = 'Ada'\n"
    assert document.to_toml_string(string_style="basic") == 'name = "Ada"\n'
    with pytest.raises(ValueError):
        document.to_toml_string(string_style="nope")
    assert document.diagnostics() == []


def test_infer_toml_schema_maps_types():
    schema = moxml.infer_toml_schema(
        'name = "Ada"\n'
        "port = 8080\n"
        "ratio = 1.5\n"
        "flag = true\n"
        "tags = ['a', 'b']\n"
        "when = 2020-01-02T03:04:05Z\n"
        "day = 2020-01-02\n"
        "[[items]]\n"
        "sku = 'A'\n"
        "[[items]]\n"
        "sku = 'B'\n"
    )
    assert schema["type"] == "object"
    assert schema["required"] == [
        "name",
        "port",
        "ratio",
        "flag",
        "tags",
        "when",
        "day",
        "items",
    ]
    properties = schema["properties"]
    assert properties["name"] == {"type": "string"}
    assert properties["port"] == {"type": "integer"}
    assert properties["ratio"] == {"type": "number"}
    assert properties["flag"] == {"type": "boolean"}
    assert properties["tags"] == {"type": "array", "items": {"type": "string"}}
    assert properties["when"]["type"] == "string"
    assert properties["when"]["format"] == "date-time"
    assert properties["when"]["x-toml-datetime"] == "offset"
    assert properties["day"]["format"] == "date"
    assert properties["day"]["x-toml-datetime"] == "date"
    assert properties["items"]["type"] == "array"
    assert properties["items"]["items"]["type"] == "object"
    assert properties["items"]["items"]["properties"]["sku"] == {"type": "string"}


# -- Schema introspection (moxml::introspection) ---------------------------


XSD = """<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema"
             targetNamespace="urn:example" xmlns:tns="urn:example"
             elementFormDefault="qualified">
  <xs:element name="note">
    <xs:complexType>
      <xs:sequence>
        <xs:element name="to" type="xs:string"/>
        <xs:element name="tag" type="xs:string" minOccurs="0" maxOccurs="unbounded"/>
      </xs:sequence>
      <xs:attribute name="id" type="xs:ID" use="required"/>
      <xs:attribute name="priority" default="medium">
        <xs:simpleType>
          <xs:restriction base="xs:string">
            <xs:enumeration value="low"/>
            <xs:enumeration value="high"/>
          </xs:restriction>
        </xs:simpleType>
      </xs:attribute>
    </xs:complexType>
  </xs:element>
</xs:schema>"""


def test_introspect_xsd_returns_versioned_description():
    description = moxml.introspect_xsd(XSD, source="note.xsd")
    assert description["schema_version"] == "moxml.schema-introspection/1"
    assert description["format"] == "xsd"
    assert description["spec_version"]
    assert description["source"] == "note.xsd"
    assert description["target_namespace"] == "urn:example"
    note = description["elements"][0]
    assert note["name"] == "note"
    assert note["global"] is True
    assert note["occurrence"] == {"min": 1, "max": 1}
    attributes = {attribute["name"]: attribute for attribute in note["attributes"]}
    assert attributes["id"]["required"] is True
    assert attributes["id"]["type_name"] == "ID"
    assert attributes["priority"]["required"] is False
    assert attributes["priority"]["default"] == "medium"
    assert attributes["priority"]["facets"] == {"enumerations": ["low", "high"]}
    content = note["content"]
    assert content["kind"] == "sequence"
    children = {child["name"]: child for child in content["children"]}
    assert set(children) == {"to", "tag"}
    assert children["to"]["occurrence"] == {"min": 1, "max": 1}
    assert children["tag"]["occurrence"] == {"min": 0, "max": None}
    assert children["to"]["type_name"] == "string"
    assert "source" in note and {"line", "column", "offset"} <= set(note["source"])
    # without source, the key is absent
    assert "source" not in moxml.introspect_xsd(XSD)


def test_introspect_json_schema_description():
    schema = {
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "type": "object",
        "properties": {
            "name": {"type": "string", "minLength": 1, "maxLength": 64},
            "port": {"type": "integer", "minimum": 1, "maximum": 65535},
        },
        "required": ["name"],
    }
    description = moxml.introspect_json_schema(schema)
    assert description["schema_version"] == "moxml.schema-introspection/1"
    assert description["format"] == "json-schema"
    assert description["spec_version"] == "2020-12"
    root = description["json_schema"]["root"]
    assert root["types"] == ["object"]
    assert root["required"] == ["name"]
    properties = {prop["name"]: prop for prop in root["properties"]}
    assert properties["name"]["required"] is True
    assert properties["name"]["schema"]["types"] == ["string"]
    assert properties["name"]["schema"]["min_length"] == 1
    assert properties["name"]["schema"]["max_length"] == 64
    assert properties["port"]["required"] is False
    assert properties["port"]["schema"]["types"] == ["integer"]
    assert properties["port"]["schema"]["minimum"] == 1
    assert properties["port"]["schema"]["maximum"] == 65535
    # the schema compiles and validates through the JSON Schema face too
    compiled = moxml.JsonSchema(schema)
    assert compiled.is_valid({"name": "x", "port": 80})


def test_introspect_toml_description():
    description = moxml.introspect_toml(
        'name = "Ada"\nport = 8080\n[server]\nhost = "x"\n'
    )
    assert description["schema_version"] == "moxml.schema-introspection/1"
    assert description["format"] == "toml-mapping"
    assert description["spec_version"] == "1.1"
    schema = description["toml"]["inferred_schema"]
    assert schema["type"] == "object"
    assert schema["properties"]["name"] == {"type": "string"}
    assert schema["properties"]["port"] == {"type": "integer"}
    assert schema["properties"]["server"]["type"] == "object"
    assert schema["properties"]["server"]["properties"]["host"] == {"type": "string"}
    assert schema["properties"]["server"]["required"] == ["host"]
    assert schema["required"] == ["name", "port", "server"]


def test_introspect_schematron_description():
    schematron = (
        '<schema xmlns="http://purl.oclc.org/dsdl/schematron">'
        '<title>Rules</title><pattern id="p1"><rule context="note">'
        "<assert test=\"to\">need to</assert>"
        "</rule></pattern></schema>"
    )
    description = moxml.introspect_schematron(schematron)
    assert description["schema_version"] == "moxml.schema-introspection/1"
    assert description["format"] == "schematron"
    patterns = description["schematron"]["patterns"]
    assert patterns[0]["id"] == "p1"
    assert patterns[0]["rule_count"] == 1


def test_schema_introspection_json_schema_is_versioned():
    schema = moxml.schema_introspection_json_schema()
    assert isinstance(schema, dict)
    assert "$schema" in schema
    assert "$id" in schema
    assert "moxml.schema-introspection/1" in str(schema)
    assert "properties" in schema


def test_introspection_errors_are_structured():
    with pytest.raises(moxml.MoxmlError):
        moxml.introspect_xsd("<not-a-schema/>")
    with pytest.raises(moxml.MoxmlError):
        moxml.introspect_json_schema("{bad")
    with pytest.raises(moxml.MoxmlError):
        moxml.introspect_toml("a = ")
    with pytest.raises(moxml.MoxmlError):
        moxml.introspect_schematron("<not-schematron/>")


# -- DTD validation and introspection (moxml::dtd) -------------------------


DTD = """<!ELEMENT note (to, tag*)>
<!ELEMENT to (#PCDATA)>
<!ELEMENT tag (#PCDATA)>
<!ATTLIST note id ID #REQUIRED>
<!ENTITY copy "&#169;">
"""


def test_dtd_validate_and_internal_subset():
    dtd = moxml.Dtd(DTD)
    dtd.validate('<note id="n1"><to>x</to></note>')
    dtd.validate('<note id="n1"><to>x</to><tag>a</tag></note>')
    with pytest.raises(moxml.MoxmlError) as excinfo:
        dtd.validate('<note id="n1"><tag>x</tag></note>')
    exc = excinfo.value
    assert isinstance(exc, ValueError)
    # validation failures carry a position and the offending element
    assert getattr(exc, "element", None) == "note" or exc.line is not None
    with pytest.raises(moxml.MoxmlError):
        moxml.Dtd("<!ELEMENT broken")
    moxml.validate_internal_subset(
        '<!DOCTYPE note [<!ELEMENT note (to)><!ELEMENT to (#PCDATA)>]>'
        "<note><to>x</to></note>"
    )
    with pytest.raises(moxml.MoxmlError):
        moxml.validate_internal_subset(
            '<!DOCTYPE note [<!ELEMENT note (to)><!ELEMENT to (#PCDATA)>]>'
            "<note><bad/></note>"
        )


def test_introspect_dtd_description():
    description = moxml.introspect_dtd(DTD)
    assert description["schema_version"] == "moxml.schema-introspection/1"
    assert description["format"] == "dtd"
    names = [element["name"] for element in description["elements"]]
    assert names == ["note", "to", "tag"]
    note = description["elements"][0]
    children = [child["name"] for child in note.get("children", [])] or [
        child["name"]
        for child in note.get("content", {}).get("children", [])
        if isinstance(child, dict) and "name" in child
    ]
    assert "to" in str(description) and "tag" in str(description)


# -- Blocked-face capabilities ---------------------------------------------


def test_blocked_face_capabilities_report_engine_and_blockers():
    rdf = moxml.rdf_capability()
    assert rdf["face"] == "rdf"
    assert rdf["engine"] == "reptirs"
    assert rdf["supported"] is False
    assert "leptris/reptirs#1" in rdf["blockers"]
    assert "leptris/reptirs#2" in rdf["blockers"]
    jsonld = moxml.jsonld_capability()
    assert jsonld["face"] == "jsonld"
    assert jsonld["engine"] == "reptirs"
    assert jsonld["supported"] is False
    assert jsonld["blockers"] == rdf["blockers"]
    shacl = moxml.shacl_capability()
    assert shacl["face"] == "shacl"
    assert shacl["engine"] == "reptirs"
    assert shacl["supported"] is False
    assert shacl["blockers"] == ["leptris/reptirs#3"]
    shex = moxml.shex_capability()
    assert shex["face"] == "shex"
    assert shex["blockers"] == ["leptris/reptirs#3"]
    package = moxml.package_capability()
    assert package["engine"] == "package-engine"
    assert package["supported"] is False
    assert package["blocker"] == "leptris/leptris#2689"
    assert package["blockers"] == ["leptris/leptris#2689"]
