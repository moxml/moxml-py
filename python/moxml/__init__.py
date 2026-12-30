"""moxml — the serializer engine for XML, JSON, TOML and YAML.

Every model failure is `MoxmlError` (a `ValueError` subclass); parse
failures carry 1-based `line`/`column` and the byte `offset` of the
problem.

The Python runtime binds the moxml processing model (moxml-rs) through
PyO3: one committed answer to every semantic question — document
order, namespaces, serialization shapes, canonical XML and canonical
digest, XPath and CSS selection, XSD and RELAX NG validation, HTML,
SAX and pull streaming, XML Signature, the XSD builtin lexical table,
wildcard admission, the entity registry — shared with the Ruby, Rust
and TypeScript runtimes.
"""

from ._native import (
    DepthLimitError,
    Document,
    DoctypeForbiddenError,
    DuplicateAttributeError,
    EntityLimitError,
    EntityRegistry,
    ExternalEntityError,
    InvalidEncodingError,
    IterParse,
    Key,
    MoxmlError,
    NamespaceViolationError,
    Node,
    Reader,
    RelaxNgSchema,
    UnboundPrefixError,
    UndefinedEntityError,
    Wildcard,
    XPathNode,
    XPathResult,
    XsdSchema,
    canonical_digest_xml,
    canonicalize_xml,
    css_to_xpath,
    iterparse,
    lexical_names,
    parse,
    parse_html,
    relaxng_validate,
    sax_events,
    sign_xml,
    strict_admission_findings,
    to_html,
    translate_regex_js,
    valid_lexical,
    verify_signature,
    version,
    xpath,
    xsd_validate,
)

__all__ = [
    "DepthLimitError",
    "Document",
    "DoctypeForbiddenError",
    "DuplicateAttributeError",
    "EntityLimitError",
    "EntityRegistry",
    "ExternalEntityError",
    "InvalidEncodingError",
    "IterParse",
    "Key",
    "MoxmlError",
    "NamespaceViolationError",
    "Node",
    "Reader",
    "RelaxNgSchema",
    "UnboundPrefixError",
    "UndefinedEntityError",
    "Wildcard",
    "XPathNode",
    "XPathResult",
    "XsdSchema",
    "canonical_digest_xml",
    "canonicalize_xml",
    "css_to_xpath",
    "iterparse",
    "lexical_names",
    "parse",
    "parse_html",
    "relaxng_validate",
    "sax_events",
    "sign_xml",
    "strict_admission_findings",
    "to_html",
    "translate_regex_js",
    "valid_lexical",
    "verify_signature",
    "version",
    "xpath",
    "xsd_validate",
]

__version__ = version()
