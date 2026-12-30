"""lxml.html-compatible entry points over moxml's HTML engine."""

import moxml

from ._api import serialize_to_string
from ._core import DocumentContext, ElementTree
from .errors import UnsupportedError

__all__ = ["fromstring", "document_fromstring", "tostring", "parse"]


def document_fromstring(html, parser=None, base_url=None):
    """Parse HTML through moxml's WHATWG HTML parser and return the root
    element (the document element, usually ``html``)."""
    del parser, base_url
    if not isinstance(html, (str, bytes)):
        raise TypeError("html.fromstring() input must be str or bytes")
    try:
        document = moxml.parse_html(html)
    except (moxml.MoxmlError, ValueError) as exc:
        raise ValueError(str(exc)) from exc
    return DocumentContext(document).root()


def fromstring(html, parser=None, base_url=None):
    """Parse an HTML string and return its root element.

    The WHATWG parser produces a full document tree (html/head/body);
    lxml.html's libxml2 HTML parser accepts bare fragments. See
    docs/compat/lxml.md for this difference.
    """
    return document_fromstring(html, parser=parser, base_url=base_url)


def tostring(element_or_tree, encoding=None, method="html", **kwargs):
    if method != "html":
        return serialize_to_string(element_or_tree, encoding=encoding, method=method, **kwargs)
    return serialize_to_string(element_or_tree, encoding=encoding, method="html")


def parse(source, parser=None, base_url=None):
    del parser, base_url
    if hasattr(source, "read"):
        data = source.read()
    else:
        with open(source, "rb") as handle:
            data = handle.read()
    return ElementTree(document_fromstring(data))
