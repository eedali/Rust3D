"""What an add-on is made of. The program runs the file and gets commands, panels and handlers:

    import r3d

    @r3d.command("demo.stack", label="Stack", menu="Object", keys=["object:Shift+Alt+S"], needs="selection")
    def stack(app, gap: float = r3d.Num(0.1, min=0, max=10)):
        "Put the selected objects on top of each other."
        ...

    @r3d.panel("Stack", editor="view3d")
    def panel(app, ui):
        ui.fields("demo.stack")

Such a command is one like all others: in the menus, in the search (F3), with its parameters in the box of the last
operation, for agents, for scripts, and one step to undo.
"""
import contextlib, enum, inspect, re, typing

Vec2 = typing.Tuple[float, float]
Vec3 = typing.Tuple[float, float, float]


class Num:
    """A number with limits: `teeth: int = r3d.Num(12, min=3, max=200)`. Without a value it has to be given.
    unit="angle": radians, shown as degrees."""

    def __init__(self, value=None, min=None, max=None, step=None, unit=""):
        self.value, self.min, self.max, self.step, self.unit = value, min, max, step, unit


class _Name:
    """The name of a thing in the project; fields offer what is there."""

    def __init__(self, kind):
        self.kind = kind


# Python 3.9 has Annotated: a text the program can offer names for
Object = typing.Annotated[str, _Name("objects")]
Material = typing.Annotated[str, _Name("materials")]
Collection = typing.Annotated[str, _Name("collections")]
Image = typing.Annotated[str, _Name("images")]
Color = typing.Annotated[typing.Tuple[float, float, float], _Name("color")]


class AddonError(Exception):
    """Something an add-on says about itself is wrong. `line` is where."""

    def __init__(self, message, line=None):
        super().__init__(message)
        self.line = line


class _Module:
    """What one add-on has registered."""

    def __init__(self):
        self.commands, self.panels, self.handlers = {}, {}, []


_now = None
"""the module that is being read; None when the file is run by hand"""

EVENTS = ("load", "save", "frame", "render_done")
NEEDS = ("active", "selection", "mesh", "curve", "armature", "camera", "light", "object_mode", "edit_mode", "pose_mode", "sculpt_mode")
_KEY = re.compile(r"((Ctrl|Shift|Alt)\+)*(Numpad)?([A-Z0-9]|F[0-9]{1,2}|[-+=.,/`;'\[\]\\]|Tab|Space|Enter|Del|Home|End|Insert|PageUp|PageDown|Backspace|Arrow(Up|Down|Left|Right)|Add|Subtract)")
_CONTEXTS = ("object", "edit", "curve", "text", "armature", "pose", "lattice", "sculpt", "weight", "vertex", "texture", "draw", "drawing", "node", "uv", "clip", "timeline", "dope", "graph", "nla", "sequencer")


def _line(fn):
    return getattr(getattr(fn, "__code__", None), "co_firstlineno", None)


def _add(fn, what, id, entry):
    if _now is None:
        # the file is run or tested by itself: the functions stay what they are
        return fn
    if id in what:
        raise AddonError(f"'{id}' is there twice", _line(fn))
    what[id] = entry
    return fn


def _list(x):
    return [x] if isinstance(x, str) else list(x or ())


def _needs(l, line):
    for n in l:
        if n not in NEEDS:
            raise AddonError(f"needs='{n}' means nothing; there are {', '.join(NEEDS)}", line)
    return l


def command(id, label=None, menu="", keys=(), needs=(), slow=False, undo=True, limit=None):
    """Make a command of a function. Its first argument is the program (`app`), the others are parameters: they need a
    type (int, float, bool, str, Literal, an Enum, r3d.Vec3, r3d.Color, r3d.Object ...) or a value to take it from.
    The first lines of the docstring say what it does; a line `teeth: number of teeth` explains a parameter. One called
    `path` that has no value of its own is asked for with a file dialog.

    menu    where it stands: "Add/Mesh", "Object", "Mesh/Edge"
    keys    shortcuts, with the place they belong to in front: "object:Shift+G", "edit:Alt+Q"
    needs   what must be there: "active", "selection", "mesh", "edit_mode" ...
    slow    takes longer than a minute
    undo    False: changes nothing in the project, or opens another file
    limit   seconds after which it is stopped (60; slow ones an hour)"""

    def make(fn):
        line = _line(fn)
        if not re.fullmatch(r"[a-z][a-z0-9_]*(\.[a-z][a-z0-9_]*)+", id or ""):
            raise AddonError(f"a command is called like 'my.gear' (small letters, a dot), not '{id}'", line)
        k = _list(keys)
        for x in k:
            where, _, key = x.partition(":") if ":" in x[:-1] else ("", "", x)
            if where and where not in _CONTEXTS or not _KEY.fullmatch(key):
                raise AddonError(f"'{x}' is no shortcut; they look like 'object:Shift+G', and the places are {', '.join(_CONTEXTS)}", line)
        about, notes = _doc(fn)
        spec = _parameters(fn, notes)
        _plain_defaults(fn)
        schema = {"type": "object", "properties": {n: p.schema for n, p in spec.items()}}
        need = [n for n, p in spec.items() if p.required]
        if need:
            schema["required"] = need
        name = label or id.rsplit(".", 1)[1].replace("_", " ").title()
        entry = {"id": id, "label": name, "doc": about or name, "schema": schema, "menu": menu.strip("/"), "keys": k, "needs": _needs(_list(needs), line), "slow": bool(slow), "undo": bool(undo), "limit": limit or (3600 if slow else 60)}
        return _add(fn, _now and _now.commands, id, (fn, spec, entry))

    if callable(id):
        raise AddonError('a command needs a name: @r3d.command("my.gear")', _line(id))
    return make


def _plain_defaults(fn):
    """One command of an add-on may call another as a function: then numbers are numbers."""
    plain = lambda v: v.value if isinstance(v, Num) else v
    # what stands there stays readable, for a second name of the same function
    fn.__signature__ = inspect.signature(fn)
    if getattr(fn, "__defaults__", None):
        fn.__defaults__ = tuple(plain(v) for v in fn.__defaults__)
    if getattr(fn, "__kwdefaults__", None):
        fn.__kwdefaults__ = {k: plain(v) for k, v in fn.__kwdefaults__.items()}


def panel(title, editor="view3d", tab=None, needs=()):
    """Make a panel of a function `f(app, ui)` that says what is in it, see `Panel`. It is asked again whenever the project
    changed, beside the window: until then the last answer stays.

    editor  "view3d": the side panel (N), with a tab of its own (`tab`, or else the title).
            "properties": `tab` is one of render, output, scene, world, object, modifiers, constraints, physics, bone,
            data, material"""

    def make(fn):
        line = _line(fn)
        if editor not in ("view3d", "properties"):
            raise AddonError(f"editor='{editor}': there are view3d and properties", line)
        tabs = ("render", "output", "scene", "world", "object", "modifiers", "constraints", "physics", "bone", "data", "material")
        t = tab or ("object" if editor == "properties" else title)
        if editor == "properties" and t not in tabs:
            raise AddonError(f"tab='{t}': the properties have {', '.join(tabs)}", line)
        entry = {"title": title, "editor": editor, "tab": t, "needs": _needs(_list(needs), line)}
        return _add(fn, _now and _now.panels, title, (fn, entry))

    if callable(title):
        raise AddonError('a panel needs a title: @r3d.panel("Gear")', _line(title))
    return make


def on(event):
    """Call a function `f(app, info)` when something happened: "load" (a project was opened or begun), "save" (after it was
    written), "frame" (the playhead stands somewhere else; not while playing and rendering), "render_done"."""

    def make(fn):
        if event not in EVENTS:
            raise AddonError(f"nothing is called '{event}'; there are {', '.join(EVENTS)}", _line(fn))
        if _now is not None:
            _now.handlers.append((event, fn, len(inspect.signature(fn).parameters) > 1))
        return fn

    return make


class Panel:
    """What a panel shows, from top to bottom."""

    def __init__(self):
        self.items = []

    def label(self, text):
        self.items.append({"label": str(text)})

    def prop(self, path, label=None):
        """A field for a property, by its path: `ui.prop("objects/Cube/location")`."""
        self.items.append({"prop": path, "text": label})

    def props(self, path, *names):
        """Fields for some properties of one thing."""
        for n in names:
            self.prop(f"{path}/{n}")

    def button(self, command, text=None, **params):
        """Run a command. What it cannot do without and is not given here is asked for."""
        self.items.append({"button": command, "text": text, "params": params})

    def fields(self, command, text=None, **params):
        """The parameters of a command with a button below them. `params` are the values to begin with."""
        self.items.append({"fields": command, "text": text, "params": params})

    def separator(self):
        self.items.append({"line": True})

    @contextlib.contextmanager
    def _inside(self, kind, title=None):
        outer, self.items = self.items, []
        try:
            yield self
        finally:
            outer.append({kind: self.items, "text": title})
            self.items = outer

    def row(self):
        """`with ui.row():` puts things beside each other."""
        return self._inside("row")

    def box(self, title=None):
        """`with ui.box("Teeth"):` a part with a title that can be folded."""
        return self._inside("box", title)


# ---- parameters
class _Param:
    def __init__(self, schema, read, required, value):
        self.schema, self.read, self.required, self.value = schema, read, required, value


def _doc(fn):
    """The text of a docstring, and its lines `name: what it is` for the parameters."""
    names = list(inspect.signature(fn).parameters)[1:]
    about, notes = [], {}
    for l in inspect.cleandoc(fn.__doc__ or "").splitlines():
        m = re.match(r"\s*(\w+)\s*(?:\([^)]*\))?\s*(?::|--?)\s+(.+)", l)
        if m and m[1] in names:
            notes[m[1]] = m[2].strip()
        elif l.strip().lower() not in ("args:", "arguments:", "parameters:", "returns:"):
            about.append(l.strip())
    return " ".join(" ".join(about).split()), notes


def _parameters(fn, notes):
    line = _line(fn)
    l = list(inspect.signature(fn).parameters.values())
    if not l:
        raise AddonError(f"{fn.__name__}() needs a first argument for the program: def {fn.__name__}(app)", line)
    try:
        hints = typing.get_type_hints(fn, include_extras=True)
    except Exception as e:
        raise AddonError(f"the types of {fn.__name__}(): {e}", line)
    out = {}
    for p in l[1:]:
        if p.kind in (p.VAR_POSITIONAL, p.VAR_KEYWORD):
            raise AddonError(f"{fn.__name__}(): *{p.name} cannot be a parameter of a command; name each one", line)
        out[p.name] = _param(fn, p, hints.get(p.name), notes.get(p.name), line)
    return out


def _plain(v):
    """A value as JSON has it."""
    if isinstance(v, enum.Enum):
        return v.name.lower()
    if isinstance(v, (tuple, list)):
        return [_plain(x) for x in v]
    return v


def _param(fn, p, t, note, line):
    given, num = p.default, None
    if isinstance(given, Num):
        num = given
        given = p.empty if num.value is None else num.value
    kind = None
    if typing.get_origin(t) is typing.Annotated:
        t, *extra = typing.get_args(t)
        num = num or next((x for x in extra if isinstance(x, Num)), None)
        kind = next((x.kind for x in extra if isinstance(x, _Name)), None)
    # Optional[int] is an int that may be left out
    if typing.get_origin(t) is typing.Union or type(t).__name__ == "UnionType":
        rest = [x for x in typing.get_args(t) if x is not type(None)]
        t = rest[0] if len(rest) == 1 else None
    if t is None and given is not p.empty and given is not None:
        t = type(given)
        if t in (tuple, list) and given and all(isinstance(x, (int, float)) for x in given):
            t = typing.Tuple[(float,) * len(given)]
    if num and t is None:
        t = float
    s, read = _kind(t)
    if s is None:
        raise AddonError(f"{fn.__name__}(): the parameter '{p.name}' needs a type the program has a field for (int, float, bool, str, Literal, Enum, r3d.Vec3, r3d.Color, r3d.Object, list), such as `{p.name}: float = 1.0`", line)
    if kind:
        s["format"] = kind
    if num:
        for a, b in (("minimum", num.min), ("maximum", num.max), ("step", num.step), ("unit", num.unit or None)):
            if b is not None:
                s[a] = b
        read = _within(read, num.min, num.max)
    if note:
        s["description"] = note
    if given is not p.empty and given is not None:
        s["default"] = _plain(given)
    return _Param(s, read, given is p.empty, None if given is p.empty else given)


def _within(read, lo, hi):
    def f(v):
        v = read(v)
        if lo is not None and v < lo or hi is not None and v > hi:
            raise ValueError(f"{v} is not {f'at least {lo}' if lo is not None and v < lo else f'at most {hi}'}")
        return v

    return f


def _number(v):
    if isinstance(v, bool) or not isinstance(v, (int, float)):
        raise ValueError(f"{v!r} is not a number")
    return float(v)


def _whole(v):
    if _number(v) != int(v):
        raise ValueError(f"{v} is not a whole number")
    return int(v)


def _is(t, name):
    def f(v):
        if not isinstance(v, t):
            raise ValueError(f"{v!r} is not {name}")
        return v

    return f


def _one_of(l):
    def f(v):
        if v not in l:
            raise ValueError(f"'{v}' is not one of {', '.join(map(str, l))}")
        return l[v] if isinstance(l, dict) else v

    return f


def _kind(t):
    """The schema of a type and the function that reads a value of it."""
    origin, args = typing.get_origin(t), typing.get_args(t)
    if t is bool:
        return {"type": "boolean"}, _is(bool, "true or false")
    if t is int:
        return {"type": "integer"}, _whole
    if t is float:
        return {"type": "number"}, _number
    if t is str:
        return {"type": "string"}, _is(str, "a text")
    if origin is typing.Literal and all(isinstance(a, str) for a in args):
        return {"type": "string", "enum": list(args)}, _one_of(args)
    if isinstance(t, type) and issubclass(t, enum.Enum):
        l = {e.name.lower(): e for e in t}
        return {"type": "string", "enum": list(l)}, _one_of(l)
    if origin is tuple and args and len(args) <= 4 and all(a in (int, float) for a in args):

        def vector(v):
            if not isinstance(v, (list, tuple)) or len(v) != len(args):
                raise ValueError(f"{v!r} is not a list of {len(args)} numbers")
            return tuple(_number(x) for x in v)

        return {"type": "array", "items": {"type": "number"}, "minItems": len(args), "maxItems": len(args)}, vector
    if t is list or origin is list:
        s, read = _kind(args[0]) if args else ({}, lambda v: v)
        if s is not None:
            whole = _is(list, "a list")
            return {"type": "array", "items": s}, lambda v: [read(x) for x in whole(v)]
    if t is dict or origin is dict:
        return {"type": "object"}, _is(dict, "an object")
    return None, None


def arguments(id, spec, given):
    """The arguments for a function, checked, with the values it takes where nothing was given."""
    out = {}
    for n, p in spec.items():
        if given.get(n) is not None:
            try:
                out[n] = p.read(given[n])
            except ValueError as e:
                raise ValueError(f"{id}: {n}: {e}") from None
        elif p.required:
            raise ValueError(f"{id} needs '{n}'")
        else:
            out[n] = p.value
    return out
