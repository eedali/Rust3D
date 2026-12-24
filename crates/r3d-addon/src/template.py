"""TITLE: what this add-on is for, in one sentence."""
from typing import Literal

import r3d


# A command: in the menu, under F3, for agents and scripts, and one step to undo. The first argument is the program;
# the others are its parameters. They need a type or a value, and can be changed after the command has run.
@r3d.command("NAME.row", label="TITLE", menu="Object/TITLE", keys=["object:Ctrl+Alt+R"], needs="active")
def row(app, count: int = r3d.Num(5, min=1, max=200), distance: float = r3d.Num(2.0, min=0), axis: Literal["x", "y", "z"] = "x"):
    """Put copies of the active object in a row.

    count: how many there are in the end
    distance: from one to the next
    """
    name = app.active
    made = []
    for i in range(1, count):
        way = [0.0, 0.0, 0.0]
        way["xyz".index(axis)] = i * distance
        # every command of the program is a method; app.find("copy") and app.help("object.duplicate") tell more
        made += app.object.duplicate(objects=[name], translate=way)["objects"]
    print("copies:", *made)  # goes to the Activity Log
    return {"objects": made}


# A panel: this one is a tab in the side panel (N) of the 3D view. The function says what is in it; it is called again
# when the project has changed.
@r3d.panel("TITLE")
def panel(app, ui):
    if not app.active:
        ui.label("Select an object")
        return
    ui.prop(r3d.path("objects", app.active, "location"))
    ui.fields("NAME.row", "Make a Row")


# A function that is called when something happens: load, save, frame or render_done.
# @r3d.on("save")
# def saved(app, info):
#     print("written:", info["file"])
