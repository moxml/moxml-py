"""XML Schema, RELAX NG and Schematron facades for
moxml.compat.lxml over the moxml-py validation faces (XsdSchema,
RelaxNgSchema)."""

import moxml

from ._api import serialize_to_string
from ._core import ElementTree, _Element
from .errors import (
    DocumentInvalid,
    RelaxNGParseError,
    RelaxNGValidateError,
    UnsupportedError,
    XMLSchemaParseError,
    XMLSchemaValidateError,
)


class SchemaErrorLogEntry:
    """One validation finding, lxml ``_LogEntry``-shaped."""

    def __init__(self, message, line=None, column=None, path=None, type_name=None):
        self.message = message
        self.line = line
        self.column = column
        self.path = path
        self.type_name = type_name
        self.level_name = "SCHEMAV_CVC"
        self.domain_name = "http://www.w3.org/2001/XMLSchema"

    def __str__(self):
        location = ""
        if self.line is not None:
            location = f"line {self.line}"
            if self.column is not None:
                location += f", column {self.column}"
            location += ": "
        return f"{location}{self.message}"


class SchemaErrorLog(list):
    """lxml ``error_log``: a list of findings with a ``last_error``."""

    @property
    def last_error(self):
        return self[-1] if self else None

    def __str__(self):
        return "\n".join(str(entry) for entry in self)


def _schema_source(schema):
    if isinstance(schema, ElementTree):
        schema = schema.getroot()
    if isinstance(schema, _Element):
        return serialize_to_string(schema, encoding="unicode")
    if hasattr(schema, "read"):
        schema = schema.read()
    if isinstance(schema, bytes):
        return schema.decode("utf-8")
    if isinstance(schema, str):
        return schema
    raise TypeError(
        "schema must be an XML string, file-like object, _Element or "
        "ElementTree"
    )


def _validation_input(etree):
    if isinstance(etree, ElementTree):
        etree = etree.getroot()
    if isinstance(etree, _Element):
        if etree._ctx is None:
            raise TypeError("element is not attached to a moxml document")
        return etree._ctx.document
    if isinstance(etree, (str, bytes, moxml.Document)):
        return etree
    raise TypeError(
        "expected an ElementTree, _Element, moxml.Document or XML source"
    )


class XMLSchema:
    """lxml.etree.XMLSchema over moxml.XsdSchema."""

    def __init__(self, etree, base_url=None, file=None):
        del base_url, file
        source = _schema_source(etree)
        try:
            self._schema = moxml.XsdSchema(source)
        except Exception as exc:
            raise XMLSchemaParseError(str(exc)) from exc
        self.error_log = SchemaErrorLog()

    def validate(self, etree):
        target = _validation_input(etree)
        try:
            findings = self._schema.validate(target)
        except Exception as exc:
            raise XMLSchemaValidateError(str(exc)) from exc
        self.error_log = SchemaErrorLog(
            SchemaErrorLogEntry(
                finding.get("message", ""),
                line=finding.get("line"),
                column=finding.get("column"),
                path=finding.get("path"),
            )
            for finding in findings
        )
        return len(findings) == 0

    def assertValid(self, etree):
        if not self.validate(etree):
            detail = str(self.error_log) or "Document does not conform to the XMLSchema"
            raise DocumentInvalid(detail)

    def assert_(self, etree, message=None):
        try:
            self.assertValid(etree)
        except DocumentInvalid as exc:
            raise AssertionError(str(message or exc)) from None

    def __call__(self, etree):
        return self.validate(etree)

    @property
    def version(self):
        return self._schema.version

    @property
    def declarations(self):
        return self._schema.declarations

    def simple_valid(self, type_name, value):
        return self._schema.simple_valid(type_name, value)


# lxml's deprecated spelling.
XSD = XMLSchema


class RelaxNG:
    """lxml.etree.RelaxNG over moxml.RelaxNgSchema."""

    def __init__(self, etree, base_url=None, file=None):
        del base_url, file
        source = _schema_source(etree)
        try:
            self._schema = moxml.RelaxNgSchema(source)
        except Exception as exc:
            raise RelaxNGParseError(str(exc)) from exc
        self.error_log = SchemaErrorLog()

    def validate(self, etree):
        target = _validation_input(etree)
        try:
            findings = self._schema.validate(target)
        except Exception as exc:
            raise RelaxNGValidateError(str(exc)) from exc
        self.error_log = SchemaErrorLog(
            SchemaErrorLogEntry(
                finding.get("formatted") or finding.get("message", ""),
                line=finding.get("line"),
                column=finding.get("column"),
            )
            for finding in findings
        )
        for entry, finding in zip(self.error_log, findings):
            entry.type_name = "RelaxNG"
            entry.domain_name = "http://relaxng.org/ns/structure/1.0"
            entry.message = finding.get("message", entry.message)
        return len(findings) == 0

    def assertValid(self, etree):
        if not self.validate(etree):
            detail = str(self.error_log) or "Document does not conform to the RelaxNG schema"
            raise DocumentInvalid(detail)

    def assert_(self, etree, message=None):
        try:
            self.assertValid(etree)
        except DocumentInvalid as exc:
            raise AssertionError(str(message or exc)) from None

    def __call__(self, etree):
        return self.validate(etree)


class Schematron:
    """ISO Schematron validation is not exposed by the moxml-py public
    API; constructing the validator fails loudly instead of guessing."""

    def __init__(self, etree=None, *args, **kwargs):
        del etree, args, kwargs
        raise UnsupportedError(
            "moxml-py does not expose a Schematron validator; the lxml "
            "compat facade will not emulate one"
        )
