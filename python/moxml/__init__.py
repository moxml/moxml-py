"""moxml — the serializer engine for XML, JSON, TOML and YAML.

The Python runtime binds the moxml processing model (moxml-rs) through
PyO3: one committed answer to every semantic question — document
order, namespaces, serialization shapes, canonical XML and canonical
digest, the XSD builtin lexical table, wildcard admission, the entity
registry — shared with the Ruby, Rust and TypeScript runtimes.
"""

from ._native import (
    Document,
    EntityRegistry,
    Node,
    Wildcard,
    canonical_digest_xml,
    canonicalize_xml,
    lexical_names,
    parse,
    strict_admission_findings,
    translate_regex_js,
    valid_lexical,
    version,
)

__all__ = [
    "Document",
    "EntityRegistry",
    "Node",
    "Wildcard",
    "canonical_digest_xml",
    "canonicalize_xml",
    "lexical_names",
    "parse",
    "strict_admission_findings",
    "translate_regex_js",
    "valid_lexical",
    "version",
]

__version__ = version()
