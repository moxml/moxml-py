"""The untrusted-document attack corpus (moxml/moxml-ruby#879): every row
of the language-neutral corpus (tests/attack-corpus.json in
moxml/moxml-testsuite, vendored at tests/data/attack-corpus.json) is
parsed under the row's policy options and must answer the corpus's
required decision.

The corpus reason codes map onto the typed ``ValueError`` subclasses
moxml raises (the same names moxml-ruby uses):

    doctype_forbidden   -> moxml.DoctypeForbiddenError
    external_entity     -> moxml.ExternalEntityError
    entity_limit        -> moxml.EntityLimitError
    depth_limit         -> moxml.DepthLimitError
    invalid_encoding    -> moxml.InvalidEncodingError
    undefined_entity    -> moxml.UndefinedEntityError
    unbound_prefix      -> moxml.UnboundPrefixError
    duplicate_attribute -> moxml.DuplicateAttributeError
    namespace_violation -> moxml.NamespaceViolationError

``namespace_violation`` is the reserved ``xml`` prefix/namespace binding
(and other namespace-declaration violations the model reports as an
invalid name); ordinary invalid-name errors from the builder stay plain
``ValueError``.
"""

import json
from pathlib import Path

import pytest

import moxml


CORPUS = json.loads(
    (Path(__file__).parent / "data" / "attack-corpus.json").read_text(
        encoding="utf-8"
    )
)

ERROR_CLASSES = {
    "doctype_forbidden": moxml.DoctypeForbiddenError,
    "external_entity": moxml.ExternalEntityError,
    "entity_limit": moxml.EntityLimitError,
    "depth_limit": moxml.DepthLimitError,
    "invalid_encoding": moxml.InvalidEncodingError,
    "undefined_entity": moxml.UndefinedEntityError,
    "unbound_prefix": moxml.UnboundPrefixError,
    "duplicate_attribute": moxml.DuplicateAttributeError,
    "namespace_violation": moxml.NamespaceViolationError,
}

PROFILE_DEFAULTS = {
    "name": "untrusted",
    "allow_doctype": False,
    "max_entity_expansion": 1_048_576,
    "max_depth": 256,
}


def _input(case):
    if "input_hex" in case:
        return bytes.fromhex(case["input_hex"])
    return case["input"]


def _options(case):
    policy = case.get("policy") or {}
    return {
        "allow_doctype": policy.get("allow_doctype", False),
        "max_entity_expansion": policy.get("max_entity_expansion"),
        "max_depth": policy.get("max_depth"),
    }


def test_corpus_carries_the_untrusted_profile():
    assert CORPUS["schema"] == "moxml-attack-corpus/1"
    assert CORPUS["profile"] == PROFILE_DEFAULTS
    assert len(CORPUS["cases"]) >= 26
    # The corpus default profile is the parse default.
    doc = moxml.parse("<r/>")
    assert doc.name(doc.root()) == "r"


def test_reason_classes_are_value_errors():
    for reason, error_class in ERROR_CLASSES.items():
        assert issubclass(error_class, ValueError), reason


def test_plain_invalid_names_stay_value_error():
    with pytest.raises(ValueError) as excinfo:
        moxml.Document.with_root("not a name")
    assert not isinstance(excinfo.value, moxml.NamespaceViolationError)


@pytest.mark.parametrize("case", CORPUS["cases"], ids=lambda case: case["id"])
def test_attack_corpus_row(case):
    xml = _input(case)
    options = _options(case)
    if case["decision"] == "reject":
        error_class = ERROR_CLASSES[case["reason"]]
        with pytest.raises(error_class) as excinfo:
            moxml.parse(xml, **options)
        # The typed classes are ValueError subclasses: existing
        # `except ValueError` callers keep working.
        assert isinstance(excinfo.value, ValueError)
    else:
        doc = moxml.parse(xml, **options)
        expect = case.get("expect") or {}
        root = doc.root()
        if "root_name" in expect:
            assert doc.name(root) == expect["root_name"]
        if "element_count" in expect:
            assert len(doc.element_rows()) == expect["element_count"]
        if "attribute_count" in expect:
            assert len(doc.attributes(root)) == expect["attribute_count"]
        if "text_length" in expect:
            assert len(doc.text(root)) == expect["text_length"]
