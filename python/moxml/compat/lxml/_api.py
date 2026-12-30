"""Entry points and serialization for the lxml.etree compatibility
facade: fromstring / XML / parse / XMLParser / tostring / iterparse /
XPath. All parsing and serialization goes through the moxml-py public
API (``moxml.parse`` / ``moxml.parse_html`` / ``Document.to_xml`` /
``Document.iterparse`` / ``Document.xpath_from``)."""

import os

import moxml

from ._core import (
    DocumentContext,
    ElementTree,
    _CommentNode,
    _Element,
    _OtherNode,
    _ProcessingInstructionNode,
    _Reference,
    _SmartString,
)
from .errors import (
    UnsupportedError,
    XMLSyntaxError,
    XPathEvalError,
)

# ---------------------------------------------------------------------------
# Parsing
# ---------------------------------------------------------------------------


def _as_xml_syntax_error(exc):
    message = str(exc)
    line = getattr(exc, "line", None)
    column = getattr(exc, "column", None)
    offset = getattr(exc, "offset", None)
    return XMLSyntaxError(
        message, line=line, column=column, offset=offset
    )


class XMLParser:
    """lxml.etree.XMLParser over the moxml parser.

    Only the options that the moxml model honours are accepted; options
    that would silently change parse results raise
    :class:`UnsupportedError`. ``allow_doctype`` is a moxml extension
    opening the safe default DOCTYPE policy.
    """

    def __init__(
        self,
        encoding=None,
        attribute_defaults=False,
        dtd_validation=False,
        load_dtd=False,
        no_network=True,
        ns_clean=False,
        recover=False,
        schema=None,
        huge_tree=False,
        remove_blank_text=False,
        resolve_entities=True,
        remove_comments=False,
        remove_pis=False,
        strip_cdata=True,
        collect_ids=True,
        compact=True,
        target=None,
        allow_doctype=False,
        **kwargs,
    ):
        if kwargs:
            names = ", ".join(sorted(kwargs))
            raise TypeError(f"unknown XMLParser option(s): {names}")
        if recover:
            raise UnsupportedError(
                "XMLParser(recover=True) is not supported: the moxml "
                "parser is strict and raises XMLSyntaxError on malformed "
                "input"
            )
        if remove_blank_text:
            raise UnsupportedError(
                "XMLParser(remove_blank_text=True) is not supported by the "
                "moxml-py public API"
            )
        if ns_clean:
            raise UnsupportedError(
                "XMLParser(ns_clean=True) is not supported by the moxml-py "
                "public API"
            )
        if remove_comments or remove_pis:
            raise UnsupportedError(
                "XMLParser(remove_comments=..., remove_pis=...) is not "
                "supported by the moxml-py public API"
            )
        if not strip_cdata:
            raise UnsupportedError(
                "XMLParser(strip_cdata=False) is not supported: CDATA "
                "sections are preserved as model nodes"
            )
        if not resolve_entities:
            raise UnsupportedError(
                "XMLParser(resolve_entities=False) is not supported: the "
                "moxml model resolves entities under its parse policy"
            )
        if attribute_defaults or dtd_validation or load_dtd:
            raise UnsupportedError(
                "DTD-driven parser options (attribute_defaults, "
                "dtd_validation, load_dtd) are not supported: DOCTYPE "
                "parsing is closed by the moxml safe policy"
            )
        if schema is not None:
            raise UnsupportedError(
                "XMLParser(schema=...) is not supported; validate with "
                "XMLSchema.validate() after parsing"
            )
        if target is not None:
            raise UnsupportedError(
                "XMLParser(target=...) is not supported by the moxml-py "
                "public API"
            )
        if encoding is not None:
            normalized = (
                str(encoding).lower().replace("-", "").replace("_", "")
            )
            if normalized not in ("utf8", "ascii", "usascii"):
                raise UnsupportedError(
                    f"explicit encoding {encoding!r} is not supported; "
                    "encode the source to UTF-8 before parsing"
                )
        self.encoding = encoding
        self.allow_doctype = bool(allow_doctype)

    def copy(self):
        copy = XMLParser()
        copy.encoding = self.encoding
        copy.allow_doctype = self.allow_doctype
        return copy


def _ensure_parser(parser):
    if parser is None:
        return XMLParser()
    if not isinstance(parser, XMLParser):
        raise TypeError("parser must be an XMLParser")
    return parser


def _parse_root(data, parser=None):
    parser = _ensure_parser(parser)
    if not isinstance(data, (str, bytes)):
        raise TypeError("parse source must be str or bytes")
    try:
        document = moxml.parse(data, allow_doctype=parser.allow_doctype)
    except (moxml.MoxmlError, ValueError) as exc:
        raise _as_xml_syntax_error(exc) from exc
    return DocumentContext(document).root()


def fromstring(text, parser=None, base_url=None):
    """Parse an XML string or bytes and return the root ``_Element``."""
    del base_url
    if not isinstance(text, (str, bytes)):
        raise TypeError("fromstring() input must be str or bytes")
    return _parse_root(text, parser)


def XML(text, parser=None, base_url=None):
    """Parse an XML document and return its root ``_Element``."""
    return fromstring(text, parser=parser, base_url=base_url)


def _read_source(source):
    if hasattr(source, "read"):
        return source.read()
    if isinstance(source, (str, bytes, os.PathLike)):
        path = os.fspath(source)
        with open(path, "rb") as handle:
            return handle.read()
    raise TypeError("parse source must be a filename or a file-like object")


def parse(source, parser=None, base_url=None):
    """Parse an XML file name or file-like object into an ElementTree."""
    del base_url
    data = _read_source(source)
    return ElementTree(_parse_root(data, parser))



# ---------------------------------------------------------------------------
# Serialization
# ---------------------------------------------------------------------------


def _element_outer_xml(element):
    document = element._ctx.document
    if element._ctx.root()._node == element._node:
        return document.to_xml()
    for row in document.iterparse(mode="full_document"):
        if row["node"] == element._node:
            return row["outer_xml"]
    raise UnsupportedError("the element is not reachable from its document")


def _resolve_encoding(encoding):
    if encoding == "unicode":
        return "unicode"
    if encoding is None:
        return "ascii"
    if not isinstance(encoding, str):
        raise TypeError("encoding must be a string or None")
    normalized = encoding.lower().replace("_", "-")
    if normalized in ("utf-8", "utf8"):
        return "utf-8"
    if normalized in ("ascii", "us-ascii"):
        return "ascii"
    raise UnsupportedError(
        f"explicit encoding {encoding!r} is not supported; use 'unicode', "
        "'utf-8' or 'ascii' (moxml serializes UTF-8; other encodings are "
        "refused rather than transcoded silently)"
    )


def _encode(text, encoding):
    if encoding == "unicode":
        return text
    if encoding == "utf-8":
        return text.encode("utf-8")
    return text.encode("ascii", "xmlcharrefreplace")


def _model_inner(source, *, pretty_print=False, xml_declaration=False):
    """Serialize a synthetic wrapper document through the model and
    strip its root tags (used for detached comments/PIs)."""
    try:
        document = moxml.parse(source)
    except (moxml.MoxmlError, ValueError) as exc:
        raise _as_xml_syntax_error(exc) from exc
    rendered = document.to_xml(
        xml_declaration=xml_declaration,
        indent=2 if pretty_print else None,
        expand_empty=True,
    )
    start = rendered.find(">") + 1
    end = rendered.rfind("</")
    if end < start:
        return ""
    return rendered[start:end]


def _serialize_reference(node, *, pretty_print=False):
    if isinstance(node, _CommentNode):
        return _model_inner(
            f"<_>{'<!--' + node.text + '-->'}</_>", pretty_print=pretty_print
        )
    if isinstance(node, _ProcessingInstructionNode):
        body = (
            f"<?{node.target} {node.text}?>"
            if node.text
            else f"<?{node.target}?>"
        )
        return _model_inner(f"<_>{body}</_>", pretty_print=pretty_print)
    if isinstance(node, _OtherNode):
        raise UnsupportedError(
            "cannot serialize an unidentified XPath node"
        )
    raise TypeError("expected an lxml element or tree")


def serialize_to_string(
    node,
    encoding=None,
    method="xml",
    xml_declaration=None,
    pretty_print=False,
    with_tail=True,
    standalone=None,
    doctype=None,
):
    del with_tail, standalone
    if isinstance(node, ElementTree):
        node = node.getroot()
    if isinstance(node, (_CommentNode, _ProcessingInstructionNode, _OtherNode)):
        if method != "xml":
            raise ValueError(f"unknown method {method!r} for a non-element node")
        text = _serialize_reference(node, pretty_print=pretty_print)
        return _encode(text, _resolve_encoding(encoding))
    if not isinstance(node, _Element):
        raise TypeError("expected an lxml element or ElementTree")
    if method == "text":
        text = "".join(node.itertext())
        if doctype:
            raise UnsupportedError("doctype is not supported with method='text'")
        return _encode(text, _resolve_encoding(encoding))
    if method == "html":
        document = node._ctx.document
        try:
            if node._ctx.root()._node == node._node:
                text = document.to_html(indent=2 if pretty_print else None)
            else:
                text = document.to_html(node=node._node)
        except (moxml.MoxmlError, ValueError) as exc:
            raise UnsupportedError(str(exc)) from exc
        return _encode(text, _resolve_encoding(encoding))
    if method != "xml":
        raise ValueError(f"unknown serialization method {method!r}")
    declaration = bool(xml_declaration)
    if node._ctx.root()._node == node._node:
        try:
            text = node._ctx.document.to_xml(
                xml_declaration=declaration,
                indent=2 if pretty_print else None,
                expand_empty=True,
            )
        except (moxml.MoxmlError, ValueError) as exc:
            raise UnsupportedError(str(exc)) from exc
    else:
        source = _element_outer_xml(node)
        if pretty_print or declaration:
            try:
                document = moxml.parse(source)
                text = document.to_xml(
                    xml_declaration=declaration,
                    indent=2 if pretty_print else None,
                    expand_empty=True,
                )
            except (moxml.MoxmlError, ValueError) as exc:
                raise UnsupportedError(str(exc)) from exc
        else:
            text = source
    if doctype:
        text = f"{doctype}{text}"
    return _encode(text, _resolve_encoding(encoding))


def tostring(
    element_or_tree,
    encoding=None,
    method="xml",
    xml_declaration=None,
    pretty_print=False,
    with_tail=True,
    standalone=None,
    doctype=None,
):
    return serialize_to_string(
        element_or_tree,
        encoding=encoding,
        method=method,
        xml_declaration=xml_declaration,
        pretty_print=pretty_print,
        with_tail=with_tail,
        standalone=standalone,
        doctype=doctype,
    )


# ---------------------------------------------------------------------------
# XPath
# ---------------------------------------------------------------------------


def _convert_xpath_node(ctx, xpath_node, smart):
    kind = xpath_node.kind
    if kind == "element":
        if xpath_node.node is None:
            raise UnsupportedError("XPath element result carries no node handle")
        return ctx.wrap(xpath_node.node)
    if kind == "attribute":
        value = xpath_node.value or ""
        if not smart:
            return str(value)
        parent = ctx.wrap(xpath_node.owner) if xpath_node.owner is not None else None
        return _SmartString(value, kind="attribute", parent=parent)
    if kind == "text":
        parent = None
        value = xpath_node.value or ""
        if not smart:
            return str(value)
        if xpath_node.node is not None:
            try:
                parent_handle = ctx.document.parent(xpath_node.node)
            except Exception:
                parent_handle = None
            if parent_handle is not None:
                parent = ctx.wrap(parent_handle)
        return _SmartString(value, kind="text", parent=parent)
    if kind == "namespace":
        return _SmartString(xpath_node.value or "", kind="namespace") if smart else str(xpath_node.value or "")
    value = xpath_node.value or ""
    parent = None
    if xpath_node.node is not None:
        try:
            parent_handle = ctx.document.parent(xpath_node.node)
        except Exception:
            parent_handle = None
        if parent_handle is not None:
            parent = ctx.wrap(parent_handle)
            for entry in ctx.document.children(parent_handle):
                entry_kind = entry.get("kind")
                if entry_kind == "comment" and entry.get("text") == value:
                    return _CommentNode(value, parent)
                if entry_kind == "pi" and entry.get("data") == value:
                    return _ProcessingInstructionNode(
                        entry.get("target"), value, parent
                    )
    return _OtherNode(value, parent)


def evaluate_xpath(element_or_tree, query, namespaces=None, smart=True):
    if isinstance(element_or_tree, ElementTree):
        element_or_tree = element_or_tree.getroot()
    if isinstance(element_or_tree, _Reference):
        if element_or_tree._node is None:
            raise UnsupportedError(
                "XPath evaluation needs an element context with a navigable "
                "moxml node handle"
            )
    if not isinstance(element_or_tree, _Element):
        raise TypeError("expected an lxml element or ElementTree")
    ctx = element_or_tree._ctx
    if ctx is None or element_or_tree._node is None:
        raise UnsupportedError(
            "XPath evaluation needs an element context with a navigable "
            "moxml node handle"
        )
    ns = dict(namespaces) if namespaces else None
    try:
        result = ctx.document.xpath_from(
            element_or_tree._node, query, namespaces=ns
        )
    except Exception as exc:
        raise XPathEvalError(str(exc)) from exc
    kind = result.kind
    if kind == "nodeset":
        return [
            _convert_xpath_node(ctx, entry, smart) for entry in result.nodes
        ]
    if kind == "boolean":
        return bool(result.boolean)
    if kind == "number":
        return float(result.number)
    return result.string


class XPath:
    """lxml.etree.XPath: a compiled XPath expression evaluated against
    elements and element trees through the moxml engine."""

    def __init__(self, path, namespaces=None, smart_strings=True, **_kwargs):
        if not isinstance(path, str):
            raise TypeError("XPath path must be a string")
        if path == "":
            raise XPathEvalError("empty XPath expression")
        self.path = path
        self.namespaces = dict(namespaces) if namespaces else None
        self.smart_strings = smart_strings

    def __call__(self, element_or_tree, **_kwargs):
        return evaluate_xpath(
            element_or_tree,
            self.path,
            self.namespaces,
            smart=self.smart_strings,
        )

    def __repr__(self):
        return f"XPath({self.path!r})"


# ---------------------------------------------------------------------------
# iterparse
# ---------------------------------------------------------------------------


def _tag_selected(element, tag):
    if tag is None or tag == "*":
        return True
    if isinstance(tag, (list, tuple, set)):
        return any(_tag_selected(element, item) for item in tag)
    if isinstance(tag, str):
        return element.tag == tag
    return False


def _iter_events(ctx, node, events, tag):
    wrapper = ctx.wrap(node)
    if "start" in events and _tag_selected(wrapper, tag):
        yield ("start", wrapper)
    for entry in ctx.document.children(node):
        if entry.get("kind") == "element":
            yield from _iter_events(ctx, entry["node"], events, tag)
    if "end" in events and _tag_selected(wrapper, tag):
        yield ("end", wrapper)


def iterparse(source, events=("end",), tag=None, parser=None, **kwargs):
    """Iterate ``(event, element)`` pairs over an XML file or file-like
    object. Note: the moxml-py public API parses eagerly, so this
    iterator is not streaming (documented difference)."""
    if events is None:
        events = ("end",)
    if isinstance(events, str):
        events = (events,)
    events = tuple(events)
    for event in events:
        if event not in ("start", "end"):
            raise ValueError(f"unknown iterparse event {event!r}")
    if parser is None:
        parser = XMLParser(**kwargs)
    data = _read_source(source)
    root = _parse_root(data, parser)
    return _iter_events(root._ctx, root._node, events, tag)
