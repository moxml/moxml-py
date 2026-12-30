"""The element model for the lxml.etree compatibility facade.

The facade wraps the public moxml-py node-handle API: every ``_Element``
holds a moxml ``Document`` and element ``Node`` handle, so reads, XPath
and (where the public builder allows) writes go through the moxml model.
Operations the public API cannot express raise ``UnsupportedError``
rather than silently diverging from lxml.
"""

import re

import moxml

from .errors import UnsupportedError

_NCNAME = re.compile(r"^[^\W\d][\w.\-]*$", re.UNICODE)


def _is_ncname(name):
    return isinstance(name, str) and bool(_NCNAME.match(name))


def _escape_attr(value):
    return (
        str(value)
        .replace("&", "&amp;")
        .replace("<", "&lt;")
        .replace(">", "&gt;")
        .replace('"', "&quot;")
    )


def _split_tag(tag):
    """Return (namespace_uri_or_None, local_name, clark_tag)."""
    if isinstance(tag, QName):
        return tag.namespace, tag.localname, tag.text
    if not isinstance(tag, str):
        raise TypeError("tag must be a string, QName or _Element")
    if tag.startswith("{"):
        end = tag.find("}")
        if end < 0:
            raise ValueError(f"Invalid tag name: {tag!r}")
        uri = tag[1:end]
        local = tag[end + 1 :]
        if not local:
            raise ValueError(f"Invalid tag name: {tag!r}")
        return (uri or None), local, tag
    if not tag:
        raise ValueError("Invalid tag name: ''")
    return None, tag, tag


def _fresh_prefix(taken):
    index = 0
    while f"ns{index}" in taken:
        index += 1
    return f"ns{index}"


class DocumentContext:
    """Owns the wrapper identity cache for one moxml Document."""

    def __init__(self, document):
        self.document = document
        self._wrappers = []
        self._root = None
        self._uid_counter = 0

    def next_uid(self):
        self._uid_counter += 1
        return self._uid_counter

    def wrap(self, node, tag_override=None):
        for wrapper in self._wrappers:
            if wrapper._node == node:
                if tag_override is not None and wrapper._tag_override is None:
                    wrapper._tag_override = tag_override
                return wrapper
        wrapper = _Element(self, node, tag_override)
        self._wrappers.append(wrapper)
        return wrapper

    def root(self):
        if self._root is None:
            self._root = self.wrap(self.document.root())
        return self._root


class _Attrib:
    """lxml-style attribute mapping (Clark notation for namespaced
    attributes) over ``Document.attributes``/``set_attribute``."""

    def __init__(self, element):
        self._element = element

    def _entries(self):
        doc = self._element._ctx.document
        out = []
        for attr in doc.attributes(self._element._node):
            if attr.get("namespace"):
                key = "{%s}%s" % (attr["namespace"], attr["local"])
            else:
                key = attr["name"]
            out.append((key, attr["value"]))
        return out

    def _find(self, key):
        for entry_key, value in self._entries():
            if entry_key == key:
                return value
        return None

    def __getitem__(self, key):
        value = self._find(key)
        if value is None:
            raise KeyError(key)
        return value

    def __setitem__(self, key, value):
        self.set(key, value)

    def __delitem__(self, key):
        raise UnsupportedError(
            "removing attributes is not supported by the moxml-py public API"
        )

    def __contains__(self, key):
        return self._find(key) is not None

    def __iter__(self):
        for key, _value in self._entries():
            yield key

    def __len__(self):
        return len(self._entries())

    def get(self, key, default=None):
        value = self._find(key)
        return default if value is None else value

    def set(self, key, value):
        self._element._set_attribute(key, value)

    def keys(self):
        return [key for key, _value in self._entries()]

    def values(self):
        return [value for _key, value in self._entries()]

    def items(self):
        return list(self._entries())

    def update(self, other=(), **kwargs):
        if hasattr(other, "items"):
            other = other.items()
        for key, value in other:
            self.set(key, value)
        for key, value in kwargs.items():
            self.set(key, value)

    def setdefault(self, key, default=None):
        value = self._find(key)
        if value is None:
            self.set(key, default)
            return default
        return value

    def __eq__(self, other):
        if hasattr(other, "items"):
            return dict(self._entries()) == dict(other.items())
        return NotImplemented

    def __ne__(self, other):
        result = self.__eq__(other)
        return result if result is NotImplemented else not result

    def __repr__(self):
        return "{%s}" % ", ".join(
            f"{key!r}: {value!r}" for key, value in self._entries()
        )


class _Element:
    """An lxml-shaped element wrapping a moxml element node handle."""

    def __init__(self, ctx, node, tag_override=None):
        self._ctx = ctx
        self._node = node
        self._tag_override = tag_override
        self._uid = ctx.next_uid()
        self._namespace_cache = None

    # -- identity ------------------------------------------------------

    def __eq__(self, other):
        return (
            isinstance(other, _Element)
            and self._ctx is other._ctx
            and self._node == other._node
        )

    def __ne__(self, other):
        return not self.__eq__(other)

    def __hash__(self):
        return hash((id(self._ctx), self._uid))

    def __repr__(self):
        return f"<Element {self.tag} at {hex(id(self))}>"

    # -- names ---------------------------------------------------------

    def _qualified_name(self):
        return self._ctx.document.name(self._node)

    def _namespace_uri(self):
        if self._namespace_cache is None:
            try:
                result = self._ctx.document.xpath_from(
                    self._node, "namespace-uri(.)"
                )
                self._namespace_cache = result.string_value() or None
            except Exception:
                self._namespace_cache = None
        return self._namespace_cache

    @property
    def tag(self):
        if self._tag_override is not None:
            return self._tag_override
        qualified = self._qualified_name()
        uri = self._namespace_uri()
        local = qualified.rsplit(":", 1)[-1]
        if uri:
            return f"{{{uri}}}{local}"
        return qualified

    @tag.setter
    def tag(self, _value):
        raise UnsupportedError(
            "renaming elements is not supported by the moxml-py public API"
        )

    @property
    def prefix(self):
        if self._tag_override is not None:
            override = self._tag_override
            if override.startswith("{"):
                return None
            return override.split(":", 1)[0] if ":" in override else None
        qualified = self._qualified_name()
        return qualified.split(":", 1)[0] if ":" in qualified else None

    @property
    def nsmap(self):
        chain = []
        doc = self._ctx.document
        current = self._node
        while True:
            chain.append(current)
            parent = doc.parent(current)
            if parent is None:
                break
            current = parent
        chain.reverse()
        mapping = {}
        for node in chain:
            for decl in doc.namespace_declarations(node):
                mapping[decl["prefix"]] = decl["uri"]
        return mapping

    @property
    def attrib(self):
        return _Attrib(self)

    # -- tree layout ---------------------------------------------------

    def _layout(self):
        """Return ``(leading_text, [(child, tail_text), ...])`` in lxml's
        text/tail model, derived from the moxml children rows."""
        doc = self._ctx.document
        entries = doc.children(self._node)
        leading = []
        children = []
        for entry in entries:
            kind = entry.get("kind")
            if kind in ("text", "cdata"):
                if children:
                    children[-1][1].append(entry["text"])
                else:
                    leading.append(entry["text"])
            elif kind == "element":
                children.append([self._ctx.wrap(entry["node"]), []])
            elif kind == "comment":
                children.append([_CommentNode(entry["text"], self), []])
            elif kind == "pi":
                children.append(
                    [
                        _ProcessingInstructionNode(
                            entry["target"], entry["data"], self
                        ),
                        [],
                    ]
                )
        result = []
        for child, tail in children:
            tail_text = "".join(tail)
            if isinstance(child, _Reference):
                child._tail = tail_text
            result.append((child, tail_text))
        return "".join(leading), result

    @property
    def text(self):
        leading, _children = self._layout()
        return leading if leading != "" else None

    @text.setter
    def text(self, value):
        doc = self._ctx.document
        leading, children = self._layout()
        if value is None:
            if leading == "" and not children:
                return
            raise UnsupportedError(
                "clearing existing element text is not supported by the "
                "moxml-py public API"
            )
        is_cdata = isinstance(value, _CDATA)
        data = value.text if is_cdata else str(value)
        if data == "":
            if leading == "" and not children:
                return
            if leading == "":
                return
            raise UnsupportedError(
                "clearing existing element text is not supported by the "
                "moxml-py public API"
            )
        if leading != "" or children:
            raise UnsupportedError(
                "replacing or prepending element text is not supported by "
                "the moxml-py public API (text can only be set on an "
                "element without content)"
            )
        if is_cdata:
            doc.append_cdata(self._node, data)
        else:
            doc.append_text(self._node, data)

    @property
    def tail(self):
        parent = self._parent_node()
        if parent is None:
            return None
        parent_wrapper = self._ctx.wrap(parent)
        _leading, children = parent_wrapper._layout()
        for child, tail in children:
            if isinstance(child, _Element) and child._node == self._node:
                return tail if tail != "" else None
        return None

    @tail.setter
    def tail(self, value):
        doc = self._ctx.document
        current = self.tail
        if value is None:
            if current is None:
                return
            raise UnsupportedError(
                "clearing an existing element tail is not supported by the "
                "moxml-py public API"
            )
        data = str(value)
        if data == "":
            if current is None or current == "":
                return
            raise UnsupportedError(
                "clearing an existing element tail is not supported by the "
                "moxml-py public API"
            )
        parent = self._parent_node()
        if parent is None or current:
            raise UnsupportedError(
                "setting an element tail is only supported for a last child "
                "with no existing tail"
            )
        entries = doc.children(parent)
        if not entries or entries[-1].get("kind") != "element":
            raise UnsupportedError(
                "setting an element tail is only supported for a last child "
                "with no existing tail"
            )
        if entries[-1]["node"] != self._node:
            raise UnsupportedError(
                "setting an element tail is only supported for a last child "
                "with no existing tail"
            )
        doc.append_text(parent, data)

    def _parent_node(self):
        return self._ctx.document.parent(self._node)

    def getparent(self):
        parent = self._parent_node()
        return None if parent is None else self._ctx.wrap(parent)

    def getroottree(self):
        return ElementTree(self._ctx.root())

    # -- children ------------------------------------------------------

    def __iter__(self):
        _leading, children = self._layout()
        for child, _tail in children:
            yield child

    def __getitem__(self, index):
        _leading, children = self._layout()
        items = [child for child, _tail in children]
        return items[index]

    def getchildren(self):
        _leading, children = self._layout()
        return [child for child, _tail in children]

    def __len__(self):
        _leading, children = self._layout()
        return len(children)

    def getnext(self):
        parent = self._parent_node()
        if parent is None:
            return None
        _leading, children = self._ctx.wrap(parent)._layout()
        for index, (child, _tail) in enumerate(children):
            if isinstance(child, _Element) and child._node == self._node:
                return children[index + 1][0] if index + 1 < len(children) else None
        return None

    def getprevious(self):
        parent = self._parent_node()
        if parent is None:
            return None
        _leading, children = self._ctx.wrap(parent)._layout()
        for index, (child, _tail) in enumerate(children):
            if isinstance(child, _Element) and child._node == self._node:
                return children[index - 1][0] if index > 0 else None
        return None

    def index(self, child):
        _leading, children = self._layout()
        for index, (candidate, _tail) in enumerate(children):
            if candidate is child or candidate == child:
                return index
        raise ValueError("child not in parent")

    # -- attributes ----------------------------------------------------

    def get(self, key, default=None):
        return self.attrib.get(key, default)

    def set(self, key, value):
        self.attrib.set(key, value)

    def keys(self):
        return self.attrib.keys()

    def values(self):
        return self.attrib.values()

    def items(self):
        return self.attrib.items()

    def _set_attribute(self, key, value):
        doc = self._ctx.document
        text = str(value)
        if key.startswith("{"):
            end = key.find("}")
            if end < 0:
                raise ValueError(f"Invalid attribute name: {key!r}")
            uri = key[1:end] or None
            local = key[end + 1 :]
            if not local:
                raise ValueError(f"Invalid attribute name: {key!r}")
            if uri is None:
                doc.set_attribute(self._node, local, text)
                return
            prefix = None
            for candidate, bound in self.nsmap.items():
                if bound == uri and candidate is not None:
                    prefix = candidate
                    break
            if prefix is None:
                prefix = _fresh_prefix(self.nsmap)
                doc.declare_namespace(self._node, prefix, uri)
            doc.set_attribute(self._node, f"{prefix}:{local}", text)
            return
        doc.set_attribute(self._node, key, text)

    # -- queries -------------------------------------------------------

    def find(self, path, namespaces=None):
        return _find_single(self, path, namespaces)

    def findall(self, path, namespaces=None):
        return _find_all(self, path, namespaces)

    def findtext(self, path, default=None, namespaces=None):
        match = _find_single(self, path, namespaces)
        if match is None:
            return default
        return "".join(match.itertext())

    def iterfind(self, path, namespaces=None):
        return iter(_find_all(self, path, namespaces))

    def iterchildren(self, tag=None, *tags, reversed=False):
        _leading, children = self._layout()
        items = [child for child, _tail in children]
        if reversed:
            items.reverse()
        wanted = ([tag] if tag is not None else []) + list(tags)
        for child in items:
            if not wanted or any(_node_matches(child, item) for item in wanted):
                yield child

    def _iter_nodes(self):
        yield self
        _leading, children = self._layout()
        for child, _tail in children:
            if isinstance(child, _Element):
                yield from child._iter_nodes()
            else:
                yield child

    def iter(self, tag=None, *tags):
        wanted = []
        if tag is not None:
            wanted.append(tag)
        wanted.extend(tags)
        for node in self._iter_nodes():
            if not wanted or any(_node_matches(node, item) for item in wanted):
                yield node

    def itertext(self, with_tail=True, *args, **kwargs):
        leading, children = self._layout()
        if leading:
            yield leading
        for child, tail in children:
            if isinstance(child, _Element):
                yield from child.itertext()
            if with_tail and tail:
                yield tail

    def __bool__(self):
        return True

    def xpath(self, query, namespaces=None, **_kwargs):
        from ._api import evaluate_xpath

        return evaluate_xpath(self, query, namespaces)

    # -- mutation the public API cannot express ------------------------

    def append(self, _child):
        raise UnsupportedError(
            "appending/moving existing nodes is not supported by the "
            "moxml-py public API; build children with SubElement"
        )

    def insert(self, _index, _child):
        raise UnsupportedError(
            "inserting nodes is not supported by the moxml-py public API"
        )

    def remove(self, _child):
        raise UnsupportedError(
            "removing nodes is not supported by the moxml-py public API"
        )

    def extend(self, _children):
        raise UnsupportedError(
            "extending elements is not supported by the moxml-py public API"
        )

    def replace(self, _old, _new):
        raise UnsupportedError(
            "replacing nodes is not supported by the moxml-py public API"
        )

    def clear(self):
        raise UnsupportedError(
            "clearing elements is not supported by the moxml-py public API"
        )


def _is_real_element(node):
    return isinstance(node, _Element) and not isinstance(node, _Reference)


def _node_matches(node, item):
    if item == "*":
        return _is_real_element(node)
    if item is Comment:
        return isinstance(node, _CommentNode)
    if item is ProcessingInstruction:
        return isinstance(node, _ProcessingInstructionNode)
    if isinstance(item, str):
        return _is_real_element(node) and node.tag == item
    return False


class _Reference(_Element):
    """A non-_Element lxml node (comment, processing instruction)
    appearing in a parsed tree. It carries text/tail/parent but is not a
    navigable moxml element handle."""

    def __init__(self, parent=None):
        self._ctx = parent._ctx if parent is not None else None
        self._node = None
        self._tag_override = None
        self._uid = parent._ctx.next_uid() if parent is not None else 0
        self._parent_wrapper = parent
        self._tail = None

    def __eq__(self, other):
        return self is other

    def __ne__(self, other):
        return self is not other

    def __hash__(self):
        return hash(("reference", id(self)))

    def _qualified_name(self):
        raise UnsupportedError("comment/PI nodes carry no element name")

    def _namespace_uri(self):
        return None

    @property
    def tail(self):
        return self._tail if self._tail else None

    @tail.setter
    def tail(self, _value):
        raise UnsupportedError(
            "setting a comment/PI tail is not supported by the moxml-py "
            "public API"
        )

    def getparent(self):
        return self._parent_wrapper

    def getroottree(self):
        if self._ctx is None:
            return None
        return ElementTree(self._ctx.root())

    def _layout(self):
        return "", []

    @property
    def text(self):
        raise NotImplementedError

    def xpath(self, query, namespaces=None, **_kwargs):
        from ._api import evaluate_xpath

        return evaluate_xpath(self, query, namespaces)


class _CommentNode(_Reference):
    def __init__(self, text, parent=None):
        super().__init__(parent)
        self._text = text

    @property
    def tag(self):
        return Comment

    @property
    def text(self):
        return self._text

    @property
    def prefix(self):
        return None

    @property
    def nsmap(self):
        return {}

    def __repr__(self):
        return f"<Comment {self._text!r}>"


class _ProcessingInstructionNode(_Reference):
    def __init__(self, target, data, parent=None):
        super().__init__(parent)
        self.target = target
        self._text = data

    @property
    def tag(self):
        return ProcessingInstruction

    @property
    def text(self):
        return self._text

    @property
    def prefix(self):
        return None

    @property
    def nsmap(self):
        return {}

    def __repr__(self):
        return f"<ProcessingInstruction {self.target} {self._text!r}>"


class _SmartString(str):
    """lxml's smart-string XPath result: a ``str`` that remembers the
    node it came from (``getparent()``)."""

    def __new__(cls, value, kind=None, parent=None):
        obj = super().__new__(cls, value)
        obj._kind = kind
        obj._parent = parent
        return obj

    @property
    def is_text(self):
        return self._kind == "text"

    @property
    def is_tail(self):
        return False

    @property
    def is_attribute(self):
        return self._kind == "attribute"

    @property
    def attrname(self):
        return None

    def getparent(self):
        return self._parent


class _OtherNode(_Reference):
    """A non-element XPath result node that could not be identified as a
    comment or processing instruction (the model reports both as
    ``other``)."""

    def __init__(self, text, parent=None):
        super().__init__(parent)
        self._text = text

    @property
    def tag(self):
        return None

    @property
    def text(self):
        return self._text

    def __repr__(self):
        return f"<XPathNode {self._text!r}>"


class _CDATA:
    """lxml's CDATA marker: assign to ``element.text`` to emit a CDATA
    section through the model."""

    def __init__(self, text):
        self.text = str(text)

    def __repr__(self):
        return f"CDATA({self.text!r})"


def CDATA(text):
    return _CDATA(text)


def Comment(text):
    """Create a detached comment node (lxml.etree.Comment)."""
    text = str(text)
    if "--" in text or text.endswith("-"):
        raise ValueError("Comment text cannot contain double hyphen '--' or end with '-'")
    return _CommentNode(text)


def ProcessingInstruction(target, text=None):
    """Create a detached processing-instruction node."""
    if not _is_ncname(target) or target.lower() == "xml":
        raise ValueError(f"Invalid processing instruction target: {target!r}")
    data = "" if text is None else str(text)
    if "?>" in data:
        raise ValueError("Processing instruction data cannot contain '?>'")
    return _ProcessingInstructionNode(target, data)


class QName:
    """lxml.etree.QName: a Clark-notation qualified name."""

    def __init__(self, text_or_uri_or_element, tag=None):
        if tag is not None:
            namespace = text_or_uri_or_element
            localname = str(tag)
            if namespace is None or namespace == "":
                namespace = None
            if not localname or "}" in localname:
                raise ValueError(f"Invalid tag name: {localname!r}")
        elif isinstance(text_or_uri_or_element, (_Element, _Reference)):
            text = text_or_uri_or_element.tag
            namespace, localname = self._parse(text)
        else:
            namespace, localname = self._parse(str(text_or_uri_or_element))
        self.namespace = namespace
        self.localname = localname

    @staticmethod
    def _parse(text):
        if text.startswith("{"):
            end = text.find("}")
            if end < 0:
                raise ValueError(f"Invalid tag name: {text!r}")
            namespace = text[1:end] or None
            localname = text[end + 1 :]
            if not localname:
                raise ValueError(f"Invalid tag name: {text!r}")
            return namespace, localname
        return None, text

    @property
    def text(self):
        if self.namespace:
            return f"{{{self.namespace}}}{self.localname}"
        return self.localname

    def __str__(self):
        return self.text

    def __repr__(self):
        return f"QName({self.text!r})"

    def __eq__(self, other):
        if isinstance(other, QName):
            return self.namespace == other.namespace and self.localname == other.localname
        if isinstance(other, str):
            return self.text == other
        return NotImplemented

    def __ne__(self, other):
        result = self.__eq__(other)
        return result if result is NotImplemented else not result

    def __hash__(self):
        return hash(self.text)


def iselement(element):
    return isinstance(element, (_Element, _Reference))


# -- element creation ------------------------------------------------------


def _apply_attrib(element, attrib, extra):
    if attrib:
        for key, value in attrib.items():
            element.set(key, value)
    for key, value in extra.items():
        element.set(key, value)


def Element(tag, attrib=None, nsmap=None, **extra):
    """Create a new element in its own document (lxml.etree.Element)."""
    uri, local, clark = _split_tag(tag)
    mapping = dict(nsmap or {})
    prefix = None
    if uri is not None:
        for candidate, bound in mapping.items():
            if candidate is not None and bound == uri:
                prefix = candidate
                break
        if prefix is not None:
            qname = f"{prefix}:{local}"
        elif mapping.get(None) == uri:
            qname = local
        else:
            prefix = _fresh_prefix(mapping)
            mapping[prefix] = uri
            qname = f"{prefix}:{local}"
    else:
        qname = local
    decls = []
    for candidate, bound in mapping.items():
        if candidate is None:
            decls.append(f' xmlns="{_escape_attr(bound)}"')
        else:
            decls.append(f' xmlns:{candidate}="{_escape_attr(bound)}"')
    source = f"<{qname}{''.join(decls)}/>"
    try:
        document = moxml.parse(source)
    except Exception as exc:  # invalid tag / namespace declaration
        raise ValueError(str(exc)) from exc
    ctx = DocumentContext(document)
    root = ctx.root()
    root._tag_override = clark
    _apply_attrib(root, attrib, extra)
    return root


def SubElement(parent, tag, attrib=None, nsmap=None, **extra):
    """Create a child element in the parent's document."""
    if not isinstance(parent, _Element):
        raise TypeError("SubElement parent must be an _Element")
    uri, local, clark = _split_tag(tag)
    mapping = dict(nsmap or {})
    parent_nsmap = parent.nsmap
    if None in mapping:
        if mapping[None] != parent_nsmap.get(None):
            raise UnsupportedError(
                "declaring a new default namespace on a SubElement is not "
                "supported by the moxml-py public API; declare it on the "
                "root element passed to Element(..., nsmap=...)"
            )
        del mapping[None]
    doc = parent._ctx.document
    if uri is not None:
        prefix = None
        for candidate, bound in parent_nsmap.items():
            if candidate is not None and bound == uri:
                prefix = candidate
                break
        if prefix is None:
            for candidate, bound in mapping.items():
                if candidate is not None and bound == uri:
                    prefix = candidate
                    break
            if prefix is not None:
                doc.declare_namespace(parent._node, prefix, uri)
        if prefix is not None:
            qname = f"{prefix}:{local}"
        elif parent_nsmap.get(None) == uri:
            qname = local
        else:
            taken = dict(parent_nsmap)
            taken.update(mapping)
            prefix = _fresh_prefix(taken)
            doc.declare_namespace(parent._node, prefix, uri)
            qname = f"{prefix}:{local}"
        override = clark
    else:
        qname = local
        override = local
    for candidate, bound in mapping.items():
        if candidate is not None:
            doc.declare_namespace(parent._node, candidate, bound)
    node = doc.append_element(parent._node, qname)
    child = parent._ctx.wrap(node, tag_override=override)
    _apply_attrib(child, attrib, extra)
    return child


# -- ElementPath (find/findall/iterfind) ----------------------------------

def _clark_to_xpath_name(name, element, namespaces):
    if not name.startswith("{"):
        return name
    end = name.find("}")
    if end < 0:
        raise ValueError(f"Invalid name: {name!r}")
    uri = name[1:end]
    local = name[end + 1 :]
    for prefix, bound in (namespaces or {}).items():
        if bound == uri:
            return f"{prefix}:{local}"
    for prefix, bound in element.nsmap.items():
        if prefix is not None and bound == uri:
            return f"{prefix}:{local}"
    prefix = _fresh_prefix(namespaces or {})
    namespaces[prefix] = uri
    return f"{prefix}:{local}"


def _parse_find_steps(path):
    """Tokenize an ElementPath into ``(axis, step)`` pairs."""
    tokens = []
    absolute = path.startswith("/")
    i = 0
    if path.startswith("//"):
        axis = "desc"
        i = 2
    elif absolute:
        axis = "child"
        i = 1
    else:
        axis = "child"
    while i < len(path):
        start = i
        depth = 0
        while i < len(path):
            ch = path[i]
            if ch == "[":
                depth += 1
            elif ch == "]":
                depth -= 1
            elif ch == "/" and depth == 0:
                break
            i += 1
        step = path[start:i]
        if step:
            tokens.append((axis, step))
        if i >= len(path):
            break
        if path[i : i + 2] == "//":
            axis = "desc"
            i += 2
        else:
            axis = "child"
            i += 1
    return absolute, tokens


def _translate_find_predicate(predicate, element, namespaces):
    text = predicate.strip()
    if text.startswith("@"):
        rest = text[1:]
        for operator in ("!=", "="):
            if operator in rest:
                name, _, value = rest.partition(operator)
                name = _clark_to_xpath_name(name.strip(), element, namespaces)
                value = value.strip()
                return f"@{name}{operator}{value}"
        return "@" + _clark_to_xpath_name(rest.strip(), element, namespaces)
    if re.match(r"^[\d\s+\-*()]+$", text):
        return text
    raise UnsupportedError(f"unsupported ElementPath predicate [{predicate}]")


def _translate_find(element, path, namespaces):
    if not isinstance(path, str):
        raise TypeError("path must be a string")
    if path == "":
        raise ValueError("empty path")
    ns = dict(namespaces or {})
    absolute, tokens = _parse_find_steps(path)
    expressions = []
    for axis, raw_step in tokens:
        match = re.match(r"^([^\[\]]*)(.*)$", raw_step, re.DOTALL)
        head, predicates = match.group(1), match.group(2)
        if head in (".", ".."):
            step = head
        else:
            if head == "":
                head = "*"
            elif head != "*":
                head = _clark_to_xpath_name(head, element, ns)
            step = head
            for predicate in re.findall(r"\[([^\]]*)\]", predicates):
                step += f"[{_translate_find_predicate(predicate, element, ns)}]"
        expressions.append((axis, step))
    if absolute:
        chunks = []
        for axis, step in expressions:
            if axis == "desc":
                chunks.append("/descendant-or-self::node()/" + step)
            else:
                chunks.append("/" + step)
        return "".join(chunks) or "/", ns
    chunks = []
    for index, (axis, step) in enumerate(expressions):
        if index == 0:
            chunks.append(step)
        elif axis == "desc":
            chunks.append("/descendant-or-self::node()/" + step)
        else:
            chunks.append("/" + step)
    expression = "".join(chunks)
    if not expression.startswith(".") and not expression.startswith("/"):
        expression = "./" + expression
    return expression, ns


def _find_all(element, path, namespaces=None):
    expression, ns = _translate_find(element, path, namespaces)
    from ._api import evaluate_xpath

    result = evaluate_xpath(element, expression, ns or None, smart=False)
    if not isinstance(result, list):
        return []
    return [item for item in result if _is_real_element(item)]


def _find_single(element, path, namespaces=None):
    matches = _find_all(element, path, namespaces)
    return matches[0] if matches else None


# -- ElementTree -----------------------------------------------------------


class ElementTree:
    """lxml.etree.ElementTree over an _Element root."""

    def __init__(self, element=None, file=None, parser=None):
        if element is not None and file is not None:
            raise ValueError("ElementTree accepts an element or a file, not both")
        if element is not None:
            if not isinstance(element, _Element):
                raise TypeError("ElementTree requires an _Element root")
            self._root = element
        elif file is not None:
            from ._api import parse as parse_document

            self._root = parse_document(file, parser=parser).getroot()
        else:
            self._root = None

    def getroot(self):
        return self._root

    def _require_root(self):
        if self._root is None:
            raise ValueError("ElementTree has no root")
        return self._root

    def xpath(self, query, namespaces=None, **_kwargs):
        return self._require_root().xpath(query, namespaces=namespaces)

    def find(self, path, namespaces=None):
        return self._require_root().find(path, namespaces)

    def findall(self, path, namespaces=None):
        return self._require_root().findall(path, namespaces)

    def findtext(self, path, default=None, namespaces=None):
        return self._require_root().findtext(path, default, namespaces)

    def iterfind(self, path, namespaces=None):
        return self._require_root().iterfind(path, namespaces)

    def iterchildren(self, tag=None, *tags, reversed=False):
        return self._require_root().iterchildren(tag, *tags, reversed=reversed)

    def iter(self, tag=None, *tags):
        return self._require_root().iter(tag, *tags)

    def write(
        self,
        file,
        encoding=None,
        xml_declaration=None,
        pretty_print=False,
        method="xml",
        with_tail=True,
        standalone=None,
        doctype=None,
    ):
        from ._api import serialize_to_string

        payload = serialize_to_string(
            self._require_root(),
            encoding=encoding,
            method=method,
            xml_declaration=xml_declaration,
            pretty_print=pretty_print,
            with_tail=with_tail,
            standalone=standalone,
            doctype=doctype,
        )
        if hasattr(file, "write"):
            file.write(payload)
        else:
            mode = "w" if isinstance(payload, str) else "wb"
            if isinstance(payload, str):
                with open(file, mode, encoding="utf-8") as handle:
                    handle.write(payload)
            else:
                with open(file, mode) as handle:
                    handle.write(payload)

    def __repr__(self):
        return f"<ElementTree root={self._root!r}>"
