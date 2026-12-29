"""The cross-runtime identity gate (moxml/moxml-ruby#878).

Every row of the language-neutral identity corpus
(tests/identity-corpus.json in moxml/moxml-testsuite, vendored at
tests/data/identity-corpus.json) must answer through the model exactly
as the committed model answers expect.

The Python tier has no XPath face yet, so the xpath family is recorded
as an explicit capability gap in the certification matrix rather than
silently passing. Set IDENTITY_CORPUS to run against another copy of
the corpus, and IDENTITY_RESULTS to write the per-family verdict JSON
the testsuite certifier consumes.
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


def test_identity_xpath_unsupported_capability():
    """The Python tier has no XPath face: record the family in the
    capability matrix instead of silently passing it."""
    assert len(FAMILIES["xpath"]) > 0
    assert not hasattr(moxml, "xpath")
    RESULTS["xpath"] = "unsupported"
