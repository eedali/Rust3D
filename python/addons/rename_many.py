"""Rename all selected objects at once: search and replace, something in front or behind, numbers."""
import re

import r3d

__version__ = "1.0"


def renamed(names, find, replace, expression, prefix, suffix, number, start, digits):
    """New names in the order of the old ones."""
    pattern = re.compile(find if expression else re.escape(find)) if find else None
    out = []
    for i, n in enumerate(names):
        if pattern:
            n = pattern.sub(replace if expression else lambda _: replace, n)
        n = prefix + n + suffix
        if number:
            n = f"{n} {start + i:0{digits}}"
        out.append(n)
    return out


@r3d.command("rename.selection", label="Rename Many", menu="Object", keys=["object:Ctrl+F2"], needs="selection")
def rename(app, find: str = "", replace: str = "", expression: bool = False, prefix: str = "", suffix: str = "", number: bool = False, start: int = r3d.Num(1, min=0), digits: int = r3d.Num(3, min=1, max=8)):
    r"""Rename the selected objects.

    find: what to look for in the names
    replace: what stands there afterwards
    expression: find is a regular expression, and replace can use \1
    number: put a number behind each name
    """
    old = sorted(app.selected)
    new = renamed(old, find, replace, expression, prefix, suffix, number, start, digits)
    if not all(n.strip() for n in new):
        raise ValueError("a name would be empty")
    for a, b in zip(old, new):
        if a != b:
            app[r3d.path("objects", a, "name")] = b
    # a name that is taken gets a number from the program
    return {"objects": sorted(app.selected)}


@r3d.panel("Rename", needs="selection")
def panel(app, ui):
    ui.label(f"{len(app.selected)} selected")
    ui.fields("rename.selection", "Rename")
