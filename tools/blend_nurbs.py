"""Makes crates/r3d-geom/tests/data/nurbs.json: how strongly each point of a NURBS spline pulls, for every setting.

$REFERENCE -b --factory-startup --python tools/blend_nurbs.py -- OUT.json
The points take turns in being one step out along x, y and z, so the evaluated curve itself shows their weights.
Keys: points, order, then cyclic / endpoint / bezier as 0 and 1.
"""
import bpy, json, sys
out={}
for o in list(bpy.data.objects): bpy.data.objects.remove(o)
for n in (6, 7, 9):
    for k in (2, 3, 4):
        for cyc in (0,1):
            for end in (0,1):
                for bez in (0,1):
                    rows=None
                    for part in range((n+2)//3):
                        c=bpy.data.curves.new("c","CURVE"); c.dimensions="3D"
                        s=c.splines.new("NURBS"); s.points.add(n-1)
                        for i,p in enumerate(s.points):
                            v=[0,0,0]
                            if i//3==part: v[i%3]=1
                            p.co=(*v,1)
                        s.order_u=k; s.resolution_u=4; s.use_cyclic_u=bool(cyc); s.use_endpoint_u=bool(end); s.use_bezier_u=bool(bez)
                        o=bpy.data.objects.new("o",c); bpy.context.scene.collection.objects.link(o)
                        bpy.context.view_layer.update()
                        m=o.evaluated_get(bpy.context.evaluated_depsgraph_get()).to_mesh()
                        r=[list(v.co) for v in m.vertices]
                        rows=[a+b for a,b in zip(rows,r)] if rows else r
                        bpy.data.objects.remove(o)
                    out[f"{n} {k} {cyc}{end}{bez}"]=[[round(x,5) for x in r[:n]] for r in rows]
json.dump(out,open(sys.argv[sys.argv.index("--") + 1], "w"))
print("DONE",len(out))
