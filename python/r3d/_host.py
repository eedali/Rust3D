"""The process the program runs its add-ons in. One line of JSON each way; the program starts it, nobody else.

to here     {"call": n, "do": "load" | "run" | "panel" | "event", "addon": key, ...}
            {"answer": m, "result": ...} or {"answer": m, "error": "..."}      to what an add-on has asked
            {"stop": n}                                                       give up call n
from here   {"done": n, "result": ...} or {"done": n, "error": "...", "trace": "..."}
            {"ask": m, "method": "run" | "tools/call" | "progress", "params": {...}}
            {"print": "..."}
"""
import _thread, importlib.util, io, json, linecache, os, queue, signal, sys, threading, traceback

HERE = os.path.dirname(os.path.abspath(__file__))
if __name__ == "__main__":
    # what is on the path is the folder of this package, not the package itself
    sys.path[0] = os.path.dirname(HERE)
    sys.dont_write_bytecode = True

import r3d
from r3d import addon

out, lock = None, threading.RLock()


class Stopped(BaseException):
    """Whoever waits for this has given up."""


def send(m):
    try:
        t = json.dumps(m, default=plain, allow_nan=False)
    except ValueError:
        t = json.dumps(finite(json.loads(json.dumps(m, default=plain))))
    with lock:
        out.write(t.encode() + b"\n")
        out.flush()


def plain(v):
    """NumPy's numbers and arrays, sets, paths."""
    if hasattr(v, "tolist"):
        return v.tolist()
    if isinstance(v, (set, frozenset)):
        return sorted(v)
    if isinstance(v, os.PathLike):
        return os.fspath(v)
    if isinstance(v, bytes):
        return v.decode("utf-8", "replace")
    raise TypeError(f"the program cannot read a {type(v).__name__}; return numbers, texts, lists and dicts")


def finite(v):
    if isinstance(v, dict):
        return {k: finite(x) for k, x in v.items()}
    if isinstance(v, list):
        return [finite(x) for x in v]
    return None if isinstance(v, float) and (v != v or v in (float("inf"), float("-inf"))) else v


class Printer(io.TextIOBase):
    """`print` in an add-on: whole lines for the log of the program."""

    def __init__(self):
        self.rest = ""

    def writable(self):
        return True

    def write(self, t):
        self.rest += t
        *l, self.rest = self.rest.split("\n")
        for x in l:
            send({"print": x[:4000]})
        return len(t)

    def end(self):
        if self.rest:
            send({"print": self.rest[:4000]})
            self.rest = ""


class Inside(r3d.App):
    """The program this runs in: the same methods as from outside, on the project the command was started for."""

    def __init__(self):
        self._n = 0

    def _ask(self, method, params):
        self._n += 1
        n = self._n
        send({"ask": n, "method": method, "params": params})
        while True:
            m = inbox.get()
            if m.get("answer") == n:
                if "error" in m:
                    raise r3d.R3dError(m["error"])
                return m.get("result")
            # the program needs another command of an add-on to answer
            work(m)

    def progress(self, share):
        """Tell how far a long command is, 0 to 1. Ends the command when somebody pressed Stop."""
        if self._ask("progress", {"share": float(share)}) is False:
            raise Stopped()

    def undo(self, steps=1):
        raise r3d.R3dError("a command cannot undo: it is a part of the step itself")

    def close(self):
        pass


inbox = queue.Queue()
app = Inside()
printer = Printer()
modules, paths = {}, {}
at_work = []
"""numbers of the calls that are being worked on, the inner ones last"""


def load(q):
    """Read the file of an add-on, or read it again."""
    key, path = q["addon"], q["path"]
    name = "r3d_addon_" + key.replace("/", "_")
    for n in [n for n in sys.modules if n == name or n.startswith(name + ".")]:
        del sys.modules[n]
    modules.pop(key, None)
    paths[key] = path
    single = os.path.isfile(path)
    spec = importlib.util.spec_from_file_location(name, path if single else os.path.join(path, "__init__.py"), submodule_search_locations=None if single else [path])
    m = importlib.util.module_from_spec(spec)
    sys.modules[name] = m
    addon._now = made = addon._Module()
    try:
        spec.loader.exec_module(m)
    finally:
        addon._now = None
    modules[key] = made
    about = (m.__doc__ or "").strip().split("\n\n")[0]
    return {
        "about": " ".join(about.split()),
        "version": str(getattr(m, "__version__", "")),
        "commands": [c[2] for c in made.commands.values()],
        "panels": [p[1] for p in made.panels.values()],
        "events": sorted({h[0] for h in made.handlers}),
    }


def run(q):
    fn, spec, _ = modules[q["addon"]].commands[q["name"]]
    return fn(app, **addon.arguments(q["name"], spec, q.get("params") or {}))


def panel(q):
    ui = addon.Panel()
    modules[q["addon"]].panels[q["name"]][0](app, ui)
    return ui.items


def event(q):
    for e, fn, more in modules[q["addon"]].handlers:
        if e == q["name"]:
            fn(app, q.get("info") or {}) if more else fn(app)


DO = {"load": load, "run": run, "panel": panel, "event": event}


def said(e, path):
    """What went wrong, in one line with the place in the add-on, and the whole story."""
    linecache.checkcache()
    trace = "".join(traceback.format_exception(type(e), e, e.__traceback__))
    if isinstance(e, addon.AddonError):
        return (f"line {e.line}: " if e.line else "") + str(e), trace
    if isinstance(e, SyntaxError):
        return f"{os.path.basename(e.filename or '?')}:{e.lineno}: {e.msg}", trace
    # the last line of the add-on itself, not of what it called
    at = next((f for f in reversed(traceback.extract_tb(e.__traceback__)) if f.filename.startswith(path)), None)
    text = str(e) if isinstance(e, r3d.R3dError) else f"{type(e).__name__}: {e}" if str(e) else type(e).__name__
    if isinstance(e, ModuleNotFoundError):
        text += f"; install it with: \"{sys.executable}\" -m pip install {(e.name or '').split('.')[0]}"
    return (f"{os.path.basename(at.filename)}:{at.lineno}: " if at else "") + text, trace


def work(q):
    n = q.get("call")
    if n is None:
        return
    at_work.append(n)
    try:
        r = DO[q["do"]](q)
        printer.end()
        send({"done": n, "result": r})
    except (KeyboardInterrupt, Stopped):
        send({"done": n, "error": "stopped", "stopped": True})
    except BaseException as e:
        printer.end()
        m, trace = said(e, paths.get(q["addon"], ""))
        send({"done": n, "error": m, "trace": trace})
    finally:
        at_work.pop()


def listen():
    """Lines from the program, on a thread of its own: it can stop what runs, and ends this process when the program is gone."""
    for l in sys.stdin.buffer:
        m = json.loads(l)
        if "stop" in m:
            if m["stop"] in at_work:
                _thread.interrupt_main()
        else:
            inbox.put(m)
    os._exit(0)


if __name__ == "__main__":
    # what a library writes to the console by itself must not get between the lines
    out = os.fdopen(os.dup(1), "wb")
    os.dup2(2, 1)
    sys.stdout = sys.stderr = printer
    send({"hello": list(sys.version_info[:3]), "program": sys.executable})
    # a program started in the background may have left it switched off, and then nothing could be stopped
    signal.signal(signal.SIGINT, signal.default_int_handler)
    threading.Thread(target=listen, daemon=True).start()
    while True:
        try:
            work(inbox.get())
        except KeyboardInterrupt:
            pass
