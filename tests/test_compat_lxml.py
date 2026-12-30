"""Tests for the lxml compatibility facade (moxml.compat.lxml).

The specs follow real lxml.etree call idioms (fromstring/XML, XPath,
Element/SubElement building, find/findall/iter, XMLSchema/RelaxNG
validation, iterparse, html.fromstring) plus identity rows showing the
same parse->serialize bytes as the core moxml API.
"""

import io
import json
from pathlib import Path

import pytest

import moxml
import moxml.compat.lxml as etree
from moxml.compat.lxml import html as lxml_html
from moxml.compat.lxml import (
    CDATA,
    Comment,
    DocumentInvalid,
    Element,
    ElementTree,
    ProcessingInstruction,
    QName,
    RelaxNG,
    RelaxNGParseError,
    Schematron,
    SubElement,
    UnsupportedError,
    XML,
    XMLParser,
    XMLSchema,
    XMLSchemaParseError,
    XMLSchemaValidateError,
    XMLSyntaxError,
    XPath,
    XPathEvalError,
    XSD,
    _Element,
    fromstring,
    iselement,
    iterparse,
    parse,
    tostring,
)

CORPUS = json.loads(
    (Path(__file__).parent / "data" / "identity-corpus.json").read_text(
        encoding="utf-8"
    )
)["cases"]

XSD_SOURCE = (
    '<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema" '
    'targetNamespace="urn:t" xmlns="urn:t">'
    '<xs:element name="doc"><xs:complexType><xs:sequence>'
    '<xs:element name="n" type="xs:int"/>'
    "</xs:sequence></xs:complexType></xs:element>"
    "</xs:schema>"
)

RNG_SOURCE = (
    '<element name="doc" '
    'xmlns="http://relaxng.org/ns/structure/1.0">'
    '<element name="n"><text/></element>'
    "</element>"
)


# -- import / opt-in ---------------------------------------------------


def test_facade_is_opt_in_and_does_not_replace_moxml_api():
    assert hasattr(moxml, "parse")
    assert not hasattr(moxml, "fromstring")
    assert issubclass(etree.XMLSyntaxError, etree.ParseError)
    assert issubclass(etree.XPathEvalError, etree.XPathError)
    assert issubclass(etree.XMLSchemaError, Exception)


# -- fromstring / XML / tostring ---------------------------------------


def test_fromstring_parses_and_wraps_the_model_tree():
    root = fromstring('<record id="1042"><name>Ada</name></record>')
    assert isinstance(root, _Element)
    assert root.tag == "record"
    assert root.get("id") == "1042"
    assert root.find("name").text == "Ada"
    assert root.findtext("name") == "Ada"
    assert iselement(root)


def test_XML_accepts_bytes_and_str():
    for source in ("<root><child>text</child></root>", b"<root><child>text</child></root>"):
        root = XML(source)
        assert root.tag == "root"
        assert root[0].text == "text"


def test_tostring_defaults_to_lxml_bytes_and_ascii_charrefs():
    root = fromstring("<a>é</a>")
    assert tostring(fromstring("<a>x</a>")) == b"<a>x</a>"
    assert tostring(root) == b"<a>&#233;</a>"
    assert tostring(root, encoding="utf-8") == b"<a>\xc3\xa9</a>"
    assert tostring(root, encoding="unicode") == "<a>é</a>"


def test_tostring_serializes_the_model_default_empty_form():
    root = fromstring("<r><b/></r>")
    assert tostring(root, encoding="unicode") == "<r><b></b></r>"


def test_tostring_xml_declaration_and_pretty_print():
    root = fromstring("<r><a>x</a><b/></r>")
    assert tostring(root, encoding="unicode", xml_declaration=True) == (
        '<?xml version="1.0" encoding="UTF-8"?>\n<r><a>x</a><b></b></r>'
    )
    assert tostring(root, encoding="unicode", pretty_print=True) == (
        "<r>\n  <a>x</a>\n  <b></b>\n</r>"
    )


def test_tostring_method_text_and_doctype():
    root = fromstring("<r>a<b>b</b>c</r>")
    assert tostring(root, encoding="unicode", method="text") == "abc"
    assert tostring(
        root, encoding="unicode", doctype="<!DOCTYPE r>"
    ) == "<!DOCTYPE r><r>a<b>b</b>c</r>"


def test_tostring_refuses_unsupported_encodings():
    root = fromstring("<a/>")
    with pytest.raises(UnsupportedError, match="encoding"):
        tostring(root, encoding="latin-1")


def test_tostring_subtree_carries_inherited_namespaces():
    root = fromstring('<r xmlns="urn:a" xmlns:p="urn:p"><p:x><b/></p:x></r>')
    px = root[0]
    assert tostring(px, encoding="unicode") == (
        '<p:x xmlns:p="urn:p"><b xmlns="urn:a"></b></p:x>'
    )


def test_tostring_fragment_method_html():
    br = Element("br")
    assert tostring(br, encoding="unicode", method="html") == "<br>"


# -- identity rows -----------------------------------------------------


def test_identity_rows_match_core_moxml_serialization():
    failures = []
    for row in CORPUS["roundtrip"]:
        try:
            got = tostring(fromstring(row["input"]), encoding="unicode")
            want = moxml.parse(row["input"]).to_xml()
            if got != want:
                failures.append(f"{row['id']}: {got!r} != {want!r}")
        except Exception as exc:  # pragma: no cover - failure reporting
            failures.append(f"{row['id']}: {type(exc).__name__}: {exc}")
    assert failures == []


# -- element navigation (lxml text/tail model) -------------------------


def test_text_tail_and_children_follow_the_lxml_model():
    root = fromstring(
        '<r xmlns="urn:a" xmlns:p="urn:p" p:k="v">lead<b>t</b>tail'
        "<p:y/></r>"
    )
    assert root.text == "lead"
    assert root[0].tag == "{urn:a}b"
    assert root[0].text == "t"
    assert root[0].tail == "tail"
    assert root[0].getparent() is root
    assert root[1].tag == "{urn:p}y"
    assert root[1].tail is None
    assert root.prefix is None
    assert root[0].prefix is None
    assert root[1].prefix == "p"
    assert root.nsmap == {None: "urn:a", "p": "urn:p"}
    assert root.attrib == {"{urn:p}k": "v"}
    assert root.get("{urn:p}k") == "v"
    assert root.get("missing") is None
    assert root.get("missing", "d") == "d"


def test_children_iteration_indexing_and_siblings():
    root = fromstring("<r><a/><b/><c/></r>")
    assert len(root) == 3
    assert [child.tag for child in root] == ["a", "b", "c"]
    assert [child.tag for child in root.getchildren()] == ["a", "b", "c"]
    assert root[0].tag == "a"
    assert [c.tag for c in root[0:2]] == ["a", "b"]
    assert root[0].getnext().tag == "b"
    assert root[2].getprevious().tag == "b"
    assert root.index(root[1]) == 1
    assert [c.tag for c in root.iterchildren(reversed=True)] == ["c", "b", "a"]


def test_comments_and_processing_instructions_are_children():
    root = fromstring("<r>a<!-- note -->b<?pi data?>c<d/></r>")
    assert root.text == "a"
    comment, pi, d = root.getchildren()
    assert comment.tag is Comment
    assert comment.text == " note "
    assert comment.tail == "b"
    assert pi.tag is ProcessingInstruction
    assert pi.target == "pi"
    assert pi.text == "data"
    assert pi.tail == "c"
    assert d.tag == "d"
    assert tostring(comment, encoding="unicode") == "<!-- note -->"
    assert tostring(pi, encoding="unicode") == "<?pi data?>"


def test_iter_and_itertext():
    root = fromstring("<r>a<b>x<c/>y</b>z</r>")
    assert [e.tag for e in root.iter()] == ["r", "b", "c"]
    assert [e.tag for e in root.iter("b")] == ["b"]
    assert [e.tag for e in root.iter("*")] == ["r", "b", "c"]
    assert list(root.itertext()) == ["a", "x", "y", "z"]


# -- XPath / find ------------------------------------------------------


def test_element_xpath_with_namespaces_and_scalars():
    root = fromstring(
        '<r xmlns="urn:a" xmlns:p="urn:p"><p:x>one</p:x>'
        "<b>two</b><b>three</b></r>"
    )
    ns = {"a": "urn:a", "p": "urn:p"}
    assert [e.text for e in root.xpath("//p:x", namespaces=ns)] == ["one"]
    assert [e.text for e in root.xpath("//a:b", namespaces=ns)] == ["two", "three"]
    assert root.xpath("count(//a:b)", namespaces=ns) == 2.0
    assert root.xpath("string(//p:x)", namespaces=ns) == "one"
    assert root.xpath("//a:b", namespaces=ns)[0].text == "two"


def test_xpath_smart_strings_and_attribute_nodes():
    root = fromstring('<r id="7">text<a/></r>')
    attrs = root.xpath("//@id")
    assert [str(a) for a in attrs] == ["7"]
    assert attrs[0].is_attribute is True
    assert attrs[0].getparent() is root
    texts = root.xpath("//text()")
    assert [str(t) for t in texts] == ["text"]
    assert texts[0].is_text is True
    assert texts[0].getparent() is root


def test_xpath_comment_and_pi_nodes():
    root = fromstring("<r><!-- note --><?pi data?></r>")
    comment = root.xpath("//comment()")[0]
    assert isinstance(comment, etree._core._CommentNode)
    assert comment.text == " note "
    assert comment.getparent() is root
    pi = root.xpath("//processing-instruction()")[0]
    assert pi.target == "pi"
    assert pi.text == "data"


def test_xpath_object_is_reusable_and_raises_xpath_eval_error():
    root = fromstring("<r><a>1</a><a>2</a></r>")
    query = XPath("//a")
    assert [e.text for e in query(root)] == ["1", "2"]
    assert query.path == "//a"
    with pytest.raises(XPathEvalError):
        root.xpath("//[")


def test_find_findall_iterfind_follow_element_path():
    root = fromstring(
        '<r xmlns="urn:a"><b x="1">one</b><b x="2">two</b><c/></r>'
    )
    assert root.find("{urn:a}b").get("x") == "1"
    assert root.find("missing") is None
    assert [e.get("x") for e in root.findall("{urn:a}b")] == ["1", "2"]
    assert [e.text for e in root.findall("{urn:a}b[@x='2']")] == ["two"]
    assert [e.tag for e in root.iterfind(".//*")] == ["{urn:a}b", "{urn:a}b", "{urn:a}c"]
    assert root.find("/{urn:a}r/{urn:a}b").get("x") == "1"
    assert [e.tag for e in root.iter("{urn:a}c")] == ["{urn:a}c"]


# -- building ----------------------------------------------------------


def test_element_and_sub_element_building():
    root = Element("catalog", {"version": "1"})
    book = SubElement(root, "book", {"id": "b1"}, price="9")
    book.text = "A Title"
    SubElement(book, "author").text = "Ada"
    assert etree.tostring(root, encoding="unicode") == (
        '<catalog version="1"><book id="b1" price="9">A Title'
        "<author>Ada</author></book></catalog>"
    )
    assert book.getparent() is root
    assert root[0] is book


def test_element_factory_with_namespaces_and_clark_tags():
    root = Element("{urn:a}root")
    assert root.tag == "{urn:a}root"
    assert etree.tostring(root, encoding="unicode") == (
        '<ns0:root xmlns:ns0="urn:a"></ns0:root>'
    )
    child = SubElement(root, "{urn:b}child", {"{urn:b}k": "v"})
    assert child.tag == "{urn:b}child"
    assert child.attrib == {"{urn:b}k": "v"}
    assert tostring(root, encoding="unicode") == (
        '<ns0:root xmlns:ns0="urn:a" xmlns:ns1="urn:b">'
        '<ns1:child ns1:k="v"></ns1:child></ns0:root>'
    )


def test_element_factory_nsmap_and_default_namespace():
    root = Element("root", {"a": "1"}, nsmap={None: "urn:d", "p": "urn:p"})
    assert root.tag == "root"
    assert root.nsmap == {None: "urn:d", "p": "urn:p"}
    assert tostring(root, encoding="unicode") == (
        '<root xmlns="urn:d" xmlns:p="urn:p" a="1"></root>'
    )


def test_cdata_text_and_comment_pi_constructors():
    root = Element("r")
    SubElement(root, "raw").text = CDATA("a < b & c")
    assert tostring(root, encoding="unicode") == (
        "<r><raw><![CDATA[a < b & c]]></raw></r>"
    )
    assert tostring(Comment("note"), encoding="unicode") == "<!--note-->"
    assert tostring(ProcessingInstruction("pi", "data"), encoding="unicode") == "<?pi data?>"
    assert tostring(ProcessingInstruction("pi"), encoding="unicode") == "<?pi?>"
    with pytest.raises(ValueError):
        Comment("bad -- comment")
    with pytest.raises(ValueError):
        Comment("trailing-")
    with pytest.raises(ValueError):
        ProcessingInstruction("bad target")
    with pytest.raises(ValueError):
        ProcessingInstruction("pi", "bad ?> data")


def test_set_attribute_clark_notation_synthesizes_prefix():
    root = fromstring('<r xmlns:p="urn:p"/>')
    root.set("{urn:q}k", "1")
    assert root.get("{urn:q}k") == "1"
    assert tostring(root, encoding="unicode") == (
        '<r xmlns:p="urn:p" xmlns:ns0="urn:q" ns0:k="1"></r>'
    )


def test_unsupported_mutations_raise_unsupported_error():
    root = fromstring("<r><a/></r>")
    with pytest.raises(UnsupportedError):
        root.append(Element("b"))
    with pytest.raises(UnsupportedError):
        root.remove(root[0])
    with pytest.raises(UnsupportedError):
        root.insert(0, Element("b"))
    with pytest.raises(UnsupportedError):
        root.clear()
    with pytest.raises(UnsupportedError):
        del root.attrib["missing"]
    with pytest.raises(UnsupportedError):
        root.text = "replace"
    with pytest.raises(UnsupportedError):
        root.tag = "renamed"
    with pytest.raises(UnsupportedError):
        SubElement(root, "d", nsmap={None: "urn:d"})


# -- parsing files, ElementTree, iterparse ------------------------------


def test_parse_file_and_file_like_into_element_tree(tmp_path):
    path = tmp_path / "sample.xml"
    path.write_text('<feed><entry id="1">a</entry></feed>', encoding="utf-8")
    tree = parse(path)
    assert isinstance(tree, ElementTree)
    assert tree.getroot().tag == "feed"
    assert tree.find("entry").get("id") == "1"
    assert [e.get("id") for e in tree.findall("entry")] == ["1"]
    assert [e.get("id") for e in tree.xpath("//entry")] == ["1"]
    from_file_like = parse(io.BytesIO(path.read_bytes()))
    assert from_file_like.getroot().tag == "feed"


def test_element_tree_write_to_path_and_stream(tmp_path):
    root = fromstring("<r><a/></r>")
    tree = ElementTree(root)
    stream = io.BytesIO()
    tree.write(stream, xml_declaration=True)
    assert stream.getvalue() == b'<?xml version="1.0" encoding="UTF-8"?>\n<r><a></a></r>'
    out = tmp_path / "out.xml"
    tree.write(out)
    assert out.read_bytes() == b"<r><a></a></r>"


def test_iterparse_events_start_end_and_tag_filter():
    data = b'<feed><entry id="1">a</entry><entry id="2">b</entry></feed>'
    events = [
        (event, element.tag, element.get("id"))
        for event, element in iterparse(io.BytesIO(data), events=("start", "end"))
    ]
    assert events == [
        ("start", "feed", None),
        ("start", "entry", "1"),
        ("end", "entry", "1"),
        ("start", "entry", "2"),
        ("end", "entry", "2"),
        ("end", "feed", None),
    ]
    filtered = [
        (event, element.get("id"))
        for event, element in iterparse(io.BytesIO(data), tag="entry")
    ]
    assert filtered == [("end", "1"), ("end", "2")]
    with pytest.raises(ValueError):
        list(iterparse(io.BytesIO(data), events=("bogus",)))


# -- parser options and errors -----------------------------------------


def test_parser_defaults_accept_harmless_options():
    parser = XMLParser(no_network=True, huge_tree=False, collect_ids=True)
    root = fromstring("<r/>", parser=parser)
    assert root.tag == "r"
    assert parser.copy().allow_doctype is False


def test_parser_refuses_options_it_cannot_honor():
    with pytest.raises(UnsupportedError):
        XMLParser(recover=True)
    with pytest.raises(UnsupportedError):
        XMLParser(remove_blank_text=True)
    with pytest.raises(UnsupportedError):
        XMLParser(remove_comments=True)
    with pytest.raises(UnsupportedError):
        XMLParser(strip_cdata=False)
    with pytest.raises(UnsupportedError):
        XMLParser(resolve_entities=False)
    with pytest.raises(UnsupportedError):
        XMLParser(load_dtd=True)
    with pytest.raises(UnsupportedError):
        XMLParser(schema=object())
    with pytest.raises(UnsupportedError):
        XMLParser(encoding="latin-1")
    with pytest.raises(TypeError):
        XMLParser(bogus_option=True)


def test_malformed_input_raises_xml_syntax_error_with_position():
    with pytest.raises(XMLSyntaxError) as caught:
        fromstring("<a>")
    error = caught.value
    assert error.line == 1
    assert error.column == 4
    assert "unclosed element" in str(error)


def test_doctype_is_rejected_by_default_and_allowed_on_request():
    source = '<!DOCTYPE x [<!ENTITY a "b">]><x>&a;</x>'
    with pytest.raises(XMLSyntaxError):
        fromstring(source)
    root = fromstring(source, parser=XMLParser(allow_doctype=True))
    assert root.text == "b"


# -- validation ---------------------------------------------------------


def test_xmlschema_validates_documents_and_reports_error_log():
    schema = XMLSchema(XSD_SOURCE)
    good = fromstring('<d:doc xmlns:d="urn:t"><n>1</n></d:doc>')
    bad = fromstring('<d:doc xmlns:d="urn:t"><n>x</n></d:doc>')
    assert schema.validate(good) is True
    assert list(schema.error_log) == []
    assert schema.validate(bad) is False
    assert len(schema.error_log) == 1
    assert "invalid lexical value" in schema.error_log.last_error.message
    with pytest.raises(DocumentInvalid):
        schema.assertValid(bad)
    with pytest.raises(AssertionError):
        schema.assert_(bad)
    assert XSD is XMLSchema


def test_xmlschema_compiles_from_string_element_or_tree():
    schema_root = fromstring(XSD_SOURCE)
    schema = XMLSchema(schema_root)
    good = fromstring('<d:doc xmlns:d="urn:t"><n>2</n></d:doc>')
    assert schema.validate(ElementTree(good)) is True
    assert schema.validate(good) is True
    assert isinstance(schema.version, str)


def test_xmlschema_parse_error_is_reported():
    with pytest.raises(XMLSchemaParseError):
        XMLSchema("<xs:schema/>")


def test_relaxng_validates_and_reports_errors():
    schema = RelaxNG(RNG_SOURCE)
    assert schema.validate(fromstring("<doc><n>1</n></doc>")) is True
    assert schema.validate(fromstring("<doc><m>1</m></doc>")) is False
    assert schema.error_log.last_error is not None
    assert schema.error_log.last_error.line is not None
    with pytest.raises(DocumentInvalid):
        schema.assertValid(fromstring("<doc><m/></doc>"))
    with pytest.raises(RelaxNGParseError):
        RelaxNG("<element/>")


def test_schematron_refuses_rather_than_guessing():
    with pytest.raises(UnsupportedError, match="Schematron"):
        Schematron("<schema/>")


# -- QName / html -------------------------------------------------------


def test_qname_parses_clark_plain_namespace_and_elements():
    qname = QName("{urn:a}local")
    assert (qname.namespace, qname.localname, qname.text) == ("urn:a", "local", "{urn:a}local")
    assert str(qname) == "{urn:a}local"
    assert QName("plain").namespace is None
    assert QName("urn:a", "local").text == "{urn:a}local"
    assert QName(fromstring("<x/>")).localname == "x"
    assert QName("{urn:a}local") == QName("{urn:a}local")


def test_html_fromstring_uses_the_html_engine():
    root = lxml_html.fromstring("<div><p>hello</p></div>")
    assert root.tag == "html"
    assert root.xpath("//p")[0].text == "hello"
    assert "<p>hello</p>" in etree.tostring(root, encoding="unicode")


# -- documented example workflow ----------------------------------------


def test_guide_workflow_parse_xpath_validate_serialize():
    schema = XMLSchema(XSD_SOURCE)
    root = fromstring(
        '<d:doc xmlns:d="urn:t"><n>42</n></d:doc>'
    )
    n = root.xpath("//n", namespaces={"d": "urn:t"})[0]
    assert n.text == "42"
    assert schema.validate(root) is True
    assert tostring(root, encoding="unicode") == (
        '<d:doc xmlns:d="urn:t"><n>42</n></d:doc>'
    )
