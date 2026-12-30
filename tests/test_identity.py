"""The cross-runtime identity gate (moxml/moxml-ruby#878).

Every row of the language-neutral identity corpus
(tests/identity-corpus.json in moxml/moxml-testsuite, vendored at
tests/data/identity-corpus.json) must answer through the model exactly
as the committed model answers expect.

All families are asserted through the Python bindings, including
XPath, HTML5, XSD, RELAX NG, XSLT and streaming C14N/digest. Set
IDENTITY_CORPUS to run against another copy of the corpus, and
IDENTITY_RESULTS to write the per-family verdict JSON the testsuite
certifier consumes.
"""

import json
import os
from pathlib import Path

import pytest

import moxml

CORPUS_PATH = Path(
    os.environ.get(
        "IDENTITY_CORPUS",
        Path(__file__).parent / "data" / "identity-corpus.json",
    )
)
CORPUS = json.loads(CORPUS_PATH.read_text(encoding="utf-8"))
FAMILIES = CORPUS["cases"]
RESULTS = {}


@pytest.fixture(scope="module", autouse=True)
def write_identity_results():
    yield
    out = os.environ.get("IDENTITY_RESULTS")
    if out:
        Path(out).write_text(
            json.dumps({"python": RESULTS}, indent=2), encoding="utf-8"
        )


def record(family, failures):
    RESULTS[family] = "pass" if not failures else "fail"
    assert not failures, f"{family} identity failures:\n" + "\n".join(failures)


def _text_of(rows_by_ordinal, ordinal):
    """The element's string value: direct text/CDATA plus descendant
    element text, in document order."""
    row = rows_by_ordinal[ordinal]
    out = []
    for item in row["content"]:
        if item["kind"] in ("text", "cdata"):
            out.append(item["text"])
        elif item["kind"] == "element":
            out.append(_text_of(rows_by_ordinal, item["ordinal"]))
    return "".join(out)


def _element_observations(doc):
    rows = doc.element_rows()
    by_ordinal = {row["ordinal"]: row for row in rows}
    paths = {}
    for row in rows:
        parent = row["parent"]
        qname = row["name"]
        if parent is None:
            paths[row["ordinal"]] = f"/{qname}"
            continue
        siblings = [
            other
            for other in rows
            if other["parent"] == parent and other["name"] == qname
        ]
        index = next(
            i + 1 for i, other in enumerate(siblings)
            if other["ordinal"] == row["ordinal"]
        )
        paths[row["ordinal"]] = f"{paths[parent]}/{qname}[{index}]"

    elements = []
    attributes = []
    for row in rows:
        path = paths[row["ordinal"]]
        elements.append(
            {
                "path": path,
                "name": row["name"],
                "namespace": row["namespace"] or None,
                "text": _text_of(by_ordinal, row["ordinal"]),
            }
        )
        for attr in row["attributes"]:
            attributes.append(
                {
                    "owner": path,
                    "name": attr["local"],
                    "namespace": attr["namespace"] or None,
                    "value": attr["value"],
                }
            )
    return elements, attributes


def _map_error(message):
    m = message.lower()
    if (
        "empty input" in m
        or "input is empty" in m
        or "empty document" in m
        or "expected the document element" in m
    ):
        return "empty_document"
    if (
        "mismatch" in m
        or "does not match" in m
        or "missing end tag" in m
    ):
        return "mismatched_tag"
    return "malformed"


def test_identity_roundtrip():
    failures = []
    for row in FAMILIES["roundtrip"]:
        try:
            got = moxml.parse(row["input"]).to_xml()
            if got != row["output"]:
                failures.append(
                    f"{row['id']}: got {got!r}, want {row['output']!r}"
                )
        except Exception as exc:  # noqa: BLE001 - row failure is reported
            failures.append(f"{row['id']}: errored {exc}")
    record("roundtrip", failures)


def test_identity_c14n():
    failures = []
    for row in FAMILIES["c14n"]:
        try:
            wc = bool(row["with_comments"])
            canonical = moxml.canonicalize_xml(row["input"], with_comments=wc)
            if canonical != row["canonical"]:
                failures.append(
                    f"{row['id']}: canonical got {canonical!r}, "
                    f"want {row['canonical']!r}"
                )
            digest = moxml.canonical_digest_xml(row["input"], with_comments=wc)
            if digest != row["digest"]:
                failures.append(
                    f"{row['id']}: digest got {digest!r}, "
                    f"want {row['digest']!r}"
                )
        except Exception as exc:  # noqa: BLE001 - row failure is reported
            failures.append(f"{row['id']}: errored {exc}")
    record("c14n", failures)


def test_identity_error_taxonomy():
    failures = []
    for row in FAMILIES["error_taxonomy"]:
        try:
            moxml.parse(row["input"])
            failures.append(
                f"{row['id']}: parsed without error, want code {row['code']}"
            )
        except ValueError as exc:
            got = _map_error(str(exc))
            if got != row["code"]:
                failures.append(
                    f"{row['id']}: got code {got}, want {row['code']} ({exc})"
                )
    record("error_taxonomy", failures)


def test_identity_entity_namespace():
    failures = []
    for row in FAMILIES["entity_namespace"]:
        try:
            doc = moxml.parse(row["xml"])
            elements, attributes = _element_observations(doc)
            if elements != row["elements"]:
                failures.append(
                    f"{row['id']}: elements got {elements!r}, "
                    f"want {row['elements']!r}"
                )
            if attributes != row["attributes"]:
                failures.append(
                    f"{row['id']}: attributes got {attributes!r}, "
                    f"want {row['attributes']!r}"
                )
        except Exception as exc:  # noqa: BLE001 - row failure is reported
            failures.append(f"{row['id']}: errored {exc}")
    record("entity_namespace", failures)

def _child_group(child):
    kind = child["kind"]
    if kind == "element":
        return "element"
    if kind in ("text", "cdata"):
        return "text"
    if kind == "comment":
        return "comment"
    if kind == "pi":
        return "processing_instruction"
    return kind


def _element_path(doc, node):
    chain = []
    current = node
    while True:
        parent = doc.parent(current)
        if parent is None:
            break
        chain.append((current, parent))
        current = parent
    path = "/" + doc.name(current)
    for child, parent in reversed(chain):
        qname = doc.name(child)
        siblings = [
            entry
            for entry in doc.children(parent)
            if entry["kind"] == "element"
            and doc.name(entry["node"]) == qname
        ]
        index = next(
            i + 1
            for i, entry in enumerate(siblings)
            if entry["node"] == child
        )
        path += f"/{qname}[{index}]"
    return path


def _other_node_group(doc, entry, parent, value):
    children = doc.children(parent)
    has_comment = any(
        child["kind"] == "comment" and child["text"] == value
        for child in children
    )
    has_pi = any(
        child["kind"] == "pi" and child["data"] == value
        for child in children
    )
    if has_comment and not has_pi:
        return "comment"
    if has_pi and not has_comment:
        return "processing_instruction"
    try:
        self_pi = doc.xpath_from(entry.node, "self::processing-instruction()")
        if len(self_pi.nodes) > 0:
            return "processing_instruction"
        return "comment"
    except Exception as exc:  # noqa: BLE001 - reported as a row failure
        raise ValueError(
            f"cannot classify xpath other node value {value!r}: {exc}"
        ) from exc


def _xpath_node_row(doc, entry):
    value = entry.value or ""
    if entry.kind == "element":
        return {
            "path": _element_path(doc, entry.node),
            "kind": "element",
            "value": value,
        }
    if entry.kind == "text":
        group = "text"
    elif entry.kind == "other":
        parent = doc.parent(entry.node)
        if parent is None:
            raise ValueError("xpath non-element node has no parent element")
        group = _other_node_group(doc, entry, parent, value)
    else:
        raise ValueError(f"unsupported xpath node kind {entry.kind!r}")

    parent = doc.parent(entry.node)
    if parent is None:
        raise ValueError("xpath non-element node has no parent element")
    base = _element_path(doc, parent)
    children = doc.children(parent)
    group_children = [
        child for child in children if _child_group(child) == group
    ]
    if group == "text":
        matches = [
            child
            for child in children
            if child["kind"] in ("text", "cdata")
            and child["text"] == value
        ]
        segment = "text()"
        axis = "text()"
    elif group == "comment":
        matches = [
            child
            for child in children
            if child["kind"] == "comment" and child["text"] == value
        ]
        segment = "comment()"
        axis = "comment()"
    else:
        matches = [
            child
            for child in children
            if child["kind"] == "pi" and child["data"] == value
        ]
        segment = "processing-instruction()"
        axis = "processing-instruction()"

    if len(matches) == 1:
        target = matches[0]
        index = next(
            i + 1
            for i, child in enumerate(group_children)
            if child is target
        )
    else:
        try:
            preceding = doc.xpath_from(
                entry.node, f"count(preceding-sibling::{axis})"
            ).number
            index = int(preceding) + 1
        except Exception as exc:  # noqa: BLE001 - reported as a row failure
            raise ValueError(
                f"ambiguous {segment} match for value {value!r} "
                f"under {base}: {exc}"
            ) from exc
    return {"path": f"{base}/{segment}[{index}]", "kind": group, "value": value}


def _xpath_answer(doc, result):
    if result.kind == "nodeset":
        return {
            "type": "nodeset",
            "nodes": [_xpath_node_row(doc, entry) for entry in result.nodes],
        }
    if result.kind == "boolean":
        return {"type": "boolean", "value": result.boolean}
    if result.kind == "number":
        return {"type": "number", "value": result.number}
    if result.kind == "string":
        return {"type": "string", "value": result.string}
    raise ValueError(f"unknown xpath result kind {result.kind!r}")


def test_identity_xpath():
    failures = []
    for row in FAMILIES["xpath"]:
        try:
            doc = moxml.parse(row["xml"])
            got = _xpath_answer(doc, doc.xpath(row["expression"]))
            if got != row["result"]:
                failures.append(
                    f"{row['id']}: got {got!r}, want {row['result']!r}"
                )
        except Exception as exc:  # noqa: BLE001 - row failure is reported
            failures.append(f"{row['id']}: errored {exc}")
    record("xpath", failures)


def test_identity_html5():
    rows = FAMILIES.get("html5")
    if rows is None:
        pytest.skip("corpus does not carry the html5 family")
    failures = []
    for row in rows:
        try:
            got = moxml.parse_html(row["input"]).to_html()
            if got != row["output"]:
                failures.append(
                    f"{row['id']}: got {got!r}, want {row['output']!r}"
                )
        except Exception as exc:  # noqa: BLE001 - row failure is reported
            failures.append(f"{row['id']}: errored {exc}")
    record("html5", failures)


def test_identity_xsd():
    rows = FAMILIES.get("xsd")
    if rows is None:
        pytest.skip("corpus does not carry the xsd family")
    failures = []
    for row in rows:
        try:
            got = moxml.XsdSchema(row["schema"]).valid(row["xml"])
            if got != row["valid"]:
                failures.append(
                    f"{row['id']}: valid got {got!r}, want {row['valid']!r}"
                )
        except Exception as exc:  # noqa: BLE001 - row failure is reported
            failures.append(f"{row['id']}: errored {exc}")
    record("xsd", failures)


def test_identity_relaxng():
    rows = FAMILIES.get("relaxng")
    if rows is None:
        pytest.skip("corpus does not carry the relaxng family")
    failures = []
    for row in rows:
        try:
            schema = moxml.RelaxNgSchema(row["schema"])
            got = schema.valid(row["xml"])
            if got != row["valid"]:
                failures.append(
                    f"{row['id']}: valid got {got!r}, want {row['valid']!r}"
                )
        except Exception as exc:  # noqa: BLE001 - row failure is reported
            failures.append(f"{row['id']}: errored {exc}")
    record("relaxng", failures)


def test_identity_xslt():
    rows = FAMILIES.get("xslt")
    if rows is None:
        pytest.skip("corpus does not carry the xslt family")
    failures = []
    for row in rows:
        try:
            got = moxml.xslt_transform(row["xml"], row["stylesheet"])
            if got != row["output"]:
                failures.append(
                    f"{row['id']}: got {got!r}, want {row['output']!r}"
                )
        except Exception as exc:  # noqa: BLE001 - row failure is reported
            failures.append(f"{row['id']}: errored {exc}")
    record("xslt", failures)


def test_identity_streaming_c14n():
    rows = FAMILIES.get("streaming_c14n")
    if rows is None:
        pytest.skip("corpus does not carry the streaming_c14n family")
    failures = []
    for row in rows:
        try:
            with_comments = bool(row["with_comments"])
            canonical = moxml.Streaming.canonicalize(
                row["input"], with_comments=with_comments
            )
            if canonical != row["canonical"]:
                failures.append(
                    f"{row['id']}: canonical got {canonical!r}, "
                    f"want {row['canonical']!r}"
                )
            digest = moxml.Streaming.digest(
                row["input"], with_comments=with_comments
            )
            if digest != row["digest"]:
                failures.append(
                    f"{row['id']}: digest got {digest!r}, "
                    f"want {row['digest']!r}"
                )
        except Exception as exc:  # noqa: BLE001 - row failure is reported
            failures.append(f"{row['id']}: errored {exc}")
    record("streaming_c14n", failures)


def _format_row_failure(row, parse, serialize, parse_stream=None):
    """One data-format row: value (with the semantic serialize/re-parse
    round-trip), a YAML document stream, or a rejected input."""
    if row.get("reject") is True:
        try:
            parse(row["input"])
        except moxml.MoxmlError:
            return None
        return "parsed without error, want rejection"
    if "documents" in row:
        if parse_stream is None:
            return "no stream parser for a documents row"
        got = parse_stream(row["input"])
        if got != row["documents"]:
            return f"documents got {got!r}, want {row['documents']!r}"
        return None
    got = parse(row["input"])
    if got != row["value"]:
        return f"got {got!r}, want {row['value']!r}"
    reparse = parse(serialize(got))
    if reparse != row["value"]:
        return f"round-trip got {reparse!r}, want {row['value']!r}"
    return None


def _format_failures(rows, parse, serialize, parse_stream=None):
    failures = []
    for row in rows:
        try:
            failure = _format_row_failure(
                row, parse, serialize, parse_stream
            )
            if failure is not None:
                failures.append(f"{row['id']}: {failure}")
        except Exception as exc:  # noqa: BLE001 - row failure is reported
            failures.append(f"{row['id']}: errored {exc}")
    return failures


def test_identity_yaml():
    rows = FAMILIES.get("yaml")
    if rows is None:
        pytest.skip("corpus does not carry the yaml family")
    failures = _format_failures(
        rows,
        moxml.parse_yaml,
        moxml.serialize_yaml,
        parse_stream=moxml.parse_yaml_all,
    )
    record("yaml", failures)


def test_identity_json():
    rows = FAMILIES.get("json")
    if rows is None:
        pytest.skip("corpus does not carry the json family")
    failures = _format_failures(
        rows,
        moxml.parse_json,
        moxml.serialize_json,
    )
    record("json", failures)


def test_identity_toml():
    rows = FAMILIES.get("toml")
    if rows is None:
        pytest.skip("corpus does not carry the toml family")
    failures = _format_failures(
        rows,
        moxml.parse_toml,
        moxml.serialize_toml,
    )
    record("toml", failures)
