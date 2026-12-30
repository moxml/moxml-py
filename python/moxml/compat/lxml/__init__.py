"""lxml.etree-compatible facade over the public moxml-py API.

Opt-in: ``import moxml.compat.lxml as etree`` (or
``from moxml.compat.lxml import fromstring, tostring, XPath``).
``import moxml`` never loads this module.

The facade wraps moxml's node handles and delegates parsing, XPath,
validation and serialization to the moxml model. Behaviour the public
moxml-py API cannot express raises ``UnsupportedError`` rather than
silently diverging from lxml. See docs/compat/lxml.md for the covered
API and differences.
"""

from . import errors, html
from ._api import (
    XML,
    XMLParser,
    XPath,
    fromstring,
    iterparse,
    parse,
    tostring,
)
from ._core import (
    CDATA,
    Comment,
    Element,
    ElementTree,
    ProcessingInstruction,
    QName,
    SubElement,
    _Element,
    iselement,
)
from ._validate import (
    RelaxNG,
    Schematron,
    XSD,
    XMLSchema,
)
from .errors import (
    DocumentInvalid,
    LxmlCompatError,
    ParseError,
    RelaxNGError,
    RelaxNGParseError,
    RelaxNGValidateError,
    SchematronError,
    SchematronParseError,
    SchematronValidateError,
    UnsupportedError,
    XMLSchemaError,
    XMLSchemaParseError,
    XMLSchemaValidateError,
    XMLSyntaxError,
    XPathError,
    XPathEvalError,
    XPathSyntaxError,
)

__all__ = [
    "CDATA",
    "Comment",
    "DocumentInvalid",
    "Element",
    "ElementTree",
    "LxmlCompatError",
    "ParseError",
    "ProcessingInstruction",
    "QName",
    "RelaxNG",
    "RelaxNGError",
    "RelaxNGParseError",
    "RelaxNGValidateError",
    "Schematron",
    "SchematronError",
    "SchematronParseError",
    "SchematronValidateError",
    "SubElement",
    "UnsupportedError",
    "XML",
    "XMLParser",
    "XMLSchema",
    "XMLSchemaError",
    "XMLSchemaParseError",
    "XMLSchemaValidateError",
    "XMLSyntaxError",
    "XPath",
    "XPathError",
    "XPathEvalError",
    "XPathSyntaxError",
    "XSD",
    "_Element",
    "errors",
    "fromstring",
    "html",
    "iselement",
    "iterparse",
    "parse",
    "tostring",
]
