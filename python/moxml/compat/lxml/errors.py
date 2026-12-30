"""lxml-compatible error hierarchy for the moxml.compat.lxml facade.

The facade is honest about boundaries: behaviour the moxml-py public
API cannot reproduce faithfully raises :class:`UnsupportedError`
instead of silently returning a different result.
"""


class LxmlCompatError(Exception):
    """Base class for errors raised by the lxml compatibility facade."""


class UnsupportedError(LxmlCompatError):
    """An lxml behaviour that the moxml-py public API cannot express."""


class ParseError(LxmlCompatError):
    """A parse error (lxml.etree.ParseError)."""


class XMLSyntaxError(ParseError):
    """Malformed XML input (lxml.etree.XMLSyntaxError).

    ``line`` and ``column`` are 1-based when the moxml model reported
    them, otherwise ``None``. ``code`` is accepted for signature
    compatibility with lxml.
    """

    def __init__(self, message, code=None, line=None, column=None, offset=None):
        super().__init__(message)
        self.msg = message
        self.code = code
        self.line = line
        self.column = column
        self.offset = offset


class XPathError(LxmlCompatError):
    """Base class for XPath errors (lxml.etree.XPathError)."""


class XPathEvalError(XPathError):
    """An XPath expression could not be evaluated."""


class XPathSyntaxError(XPathEvalError):
    """An XPath expression could not be parsed."""


class XMLSchemaError(LxmlCompatError):
    """Base class for XML Schema errors (lxml.etree.XMLSchemaError)."""


class XMLSchemaParseError(XMLSchemaError, ParseError):
    """The XML Schema source could not be compiled."""


class XMLSchemaValidateError(XMLSchemaError):
    """Schema validation failed."""


class DocumentInvalid(XMLSchemaError):
    """``assertValid`` was called on a document that failed validation."""


class RelaxNGError(LxmlCompatError):
    """Base class for RELAX NG errors (lxml.etree.RelaxNGError)."""


class RelaxNGParseError(RelaxNGError, ParseError):
    """The RELAX NG schema could not be compiled."""


class RelaxNGValidateError(RelaxNGError):
    """RELAX NG validation failed."""


class SchematronError(LxmlCompatError):
    """ISO Schematron validation error."""


class SchematronParseError(SchematronError, ParseError):
    """The Schematron schema could not be compiled."""


class SchematronValidateError(SchematronError):
    """Schematron assertion failed."""


Error = LxmlCompatError
