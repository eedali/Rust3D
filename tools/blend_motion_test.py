# Runs inside the reference: a scene where every object moves for another reason, and what it makes of it.
#   $REFERENCE -b --factory-startup -P tools/blend_motion_test.py -- crates/r3d-io/tests/data
import bpy, math, sys, os, json
from mathutils import Matrix
out = sys.argv[sys.argv.index('--') + 1]
bpy.ops.wm.read_factory_settings(use_empty=True)
sc = bpy.context.scene; sc.frame_start = 1; sc.frame_end = 60; sc.render.fps = 24
C = sc.collection
def empty(n, **k):
    o = bpy.data.objects.new(n, None); C.objects.link(o)
    for a, b in k.items(): setattr(o, a, b)
    return o
def keys(o, path, l, i=-1, interp=None):
    for f, v in l:
        if i < 0: setattr(o, path, v)
        else: getattr(o, path)[i] = v
        o.keyframe_insert(path, index=i, frame=f)
    if interp:
        for c in curves(o):
            if c.data_path == path:
                for k in c.keyframe_points: k.interpolation = interp
def curves(o):
    a = o.animation_data; return a.action.layers[0].strips[0].channelbag(a.action_slot).fcurves
def curve(o, path, i=0): return next(c for c in curves(o) if c.data_path == path and c.array_index == i)
# ---- the mover the others look at
A = empty('A'); keys(A, 'location', [(1, (0, 0, 0)), (20, (4, 1, 2)), (45, (-2, 3, 1))]); keys(A, 'rotation_euler', [(1, (0, 0, 0)), (40, (0.6, -0.4, 2.5))])
# ---- interpolation
for i, w in enumerate(['CONSTANT', 'LINEAR', 'BEZIER', 'SINE', 'QUAD', 'CUBIC', 'QUART', 'QUINT', 'EXPO', 'CIRC', 'BACK', 'BOUNCE', 'ELASTIC']):
    o = empty('I_' + w); keys(o, 'location', [(3, 0.0), (33, 5.0), (50, 1.0)], 0, w)
    k = curve(o, 'location').keyframe_points; k[0].easing = ['AUTO', 'EASE_IN', 'EASE_OUT', 'EASE_IN_OUT'][i % 4]; k[1].easing = ['EASE_IN_OUT', 'EASE_OUT', 'AUTO', 'EASE_IN'][i % 4]
h = empty('Handles'); keys(h, 'location', [(1, 0), (10, 4), (22, 4), (40, -3)], 1); k = curve(h, 'location', 1).keyframe_points
k[1].handle_left_type = k[1].handle_right_type = 'FREE'; k[1].handle_right = (30, 9); k[1].handle_left = (2, -3); k[2].handle_left_type = 'VECTOR'; k[2].handle_right_type = 'ALIGNED'; k[3].handle_left_type = 'AUTO'
# ---- rotations
q = empty('Quat', rotation_mode='QUATERNION'); keys(q, 'rotation_quaternion', [(1, (1, 0, 0, 0)), (30, (0.5, 0.5, -0.5, 0.5)), (55, (0.2, 0.1, 0.9, 0.3))])
x = empty('Axis', rotation_mode='AXIS_ANGLE'); keys(x, 'rotation_axis_angle', [(1, (0, 0, 1, 0)), (30, (2, 0.3, 1, 0.2))])
for m in ['XZY', 'YXZ', 'YZX', 'ZXY', 'ZYX']:
    o = empty('R_' + m, rotation_mode=m, rotation_euler=(0.4, 0.9, -1.3), location=(1, 2, 3), scale=(1, 2, 0.5)); o.delta_location = (0.1, 0.2, 0.3); o.delta_rotation_euler = (0.1, 0, 0.2); o.delta_scale = (1.5, 1, 1)
# ---- curve modifiers
def mod(n, kind, set, l=((1, 0), (10, 3), (18, 1))):
    o = empty('M_' + n); keys(o, 'location', l, 2); m = curve(o, 'location', 2).modifiers.new(kind)
    for a, b in set.items(): setattr(m, a, b)
    return m
mod('cycle', 'CYCLES', {}); mod('offset', 'CYCLES', {'mode_after': 'REPEAT_OFFSET', 'cycles_after': 2}); mod('mirror', 'CYCLES', {'mode_after': 'MIRROR'})
mod('limit', 'LIMITS', {'use_max_y': True, 'max_y': 2, 'use_min_y': True, 'min_y': 0.5}); mod('step', 'STEPPED', {'frame_step': 5, 'frame_offset': 1})
m = mod('poly', 'GENERATOR', {'use_additive': True, 'poly_order': 2}); m.coefficients = (0.5, 0.02, -0.001)
mod('sine', 'FNGENERATOR', {'use_additive': True, 'amplitude': 2, 'phase_multiplier': 0.3, 'phase_offset': 0.5, 'value_offset': 1})
mod('range', 'CYCLES', {'use_restricted_range': True, 'frame_start': 12, 'frame_end': 40, 'blend_in': 5, 'blend_out': 8, 'use_influence': True, 'influence': 0.7})
o = empty('Extrapolate'); keys(o, 'location', [(10, 0), (20, 2), (25, 5)], 0); curve(o, 'location').extrapolation = 'LINEAR'
mod('stepw', 'STEPPED', {'frame_step': 5, 'use_influence': True, 'influence': 0.5}); mod('limitx', 'LIMITS', {'use_max_x': True, 'max_x': 8, 'use_min_x': True, 'min_x': 4, 'use_influence': True, 'influence': 0.6}); mod('before', 'CYCLES', {'mode_before': 'MIRROR', 'cycles_before': 1}, ((21, 0), (30, 3), (38, 1)))
for i, w in enumerate(['EASE_IN', 'EASE_OUT', 'EASE_IN_OUT', 'EASE_IN', 'EASE_OUT', 'EASE_IN_OUT', 'EASE_IN', 'EASE_OUT', 'EASE_IN_OUT', 'EASE_IN', 'EASE_OUT', 'EASE_IN_OUT']):
    n = ('ELASTIC', 'ELASTIC', 'BACK', 'BOUNCE')[i // 3]; o = empty('E_%s%d' % (w, i)); keys(o, 'location', [(3, 1.0), (33, 5.0), (50, 1.0)], 0, n)
    for k in curve(o, 'location').keyframe_points:
        k.easing = w
        if n == 'ELASTIC': k.amplitude, k.period = ((9.0, 7.0) if i < 3 else (2.0, 9.0))
        if n == 'BACK': k.back = 3
# ---- drivers
def drive(o, path, i, expr, vars, kind='SCRIPTED'):
    d = o.driver_add(path, i).driver; d.type = kind; d.expression = expr
    for n, t, l in vars:
        v = d.variables.new(); v.name = n; v.type = t
        for g, s in zip(v.targets, l):
            for a, b in s.items(): setattr(g, a, b)
d = empty('D_prop'); drive(d, 'location', 0, 'sin(r) * 2 + frame / 30', [('r', 'SINGLE_PROP', [{'id': A, 'data_path': 'rotation_euler[2]'}])])
d['own'] = 0.0; d.keyframe_insert('["own"]', frame=1); d['own'] = 8.0; d.keyframe_insert('["own"]', frame=30)
drive(d, 'scale', 1, '1 + v if v > 2 else 0.5', [('v', 'SINGLE_PROP', [{'id': d, 'data_path': '["own"]'}])])
d = empty('D_world'); drive(d, 'location', 1, 'z', [('z', 'TRANSFORMS', [{'id': A, 'transform_type': 'LOC_Z', 'transform_space': 'WORLD_SPACE'}])]); drive(d, 'rotation_euler', 0, 'z', [('z', 'TRANSFORMS', [{'id': A, 'transform_type': 'ROT_Z', 'transform_space': 'WORLD_SPACE'}])])
d = empty('D_dist'); drive(d, 'location', 2, '', [('a', 'LOC_DIFF', [{'id': A}, {'id': q}]), ('b', 'SINGLE_PROP', [{'id': A, 'data_path': 'location.x'}])], 'SUM')
d = empty('D_turn'); drive(d, 'location', 2, 'a', [('a', 'ROTATION_DIFF', [{'id': A}, {'id': q}])])
d = empty('D_max'); drive(d, 'location', 0, '', [('a', 'SINGLE_PROP', [{'id': A, 'data_path': 'location[0]'}]), ('b', 'SINGLE_PROP', [{'id': A, 'data_path': 'location[1]'}])], 'MAX')
# ---- NLA
def nla(n, strips, base=None):
    o = empty('N_' + n, location=(1, 1, 1))
    for i, (l, set) in enumerate(strips):
        o.location = (0, 0, 0); keys(o, 'location', l); a = o.animation_data; act, slot = a.action, a.action_slot; a.action = None
        t = a.nla_tracks.new(); s = t.strips.new('s', int(l[0][0]), act); s.action_slot = slot
        for k, v in set.items(): setattr(s, k, v)
    o.location = (0, 0, 0)
    if base: keys(o, 'location', base)
P = [(1, (0, 0, 0)), (11, (4, 2, 0))]; Q = [(1, (1, 1, 1)), (21, (2, -3, 1))]
nla('repeat', [(P, {'repeat': 3.0, 'scale': 1.5})]); nla('reverse', [(P, {'use_reverse': True, 'frame_start': 10, 'extrapolation': 'NOTHING'})])
nla('add', [(P, {}), (Q, {'blend_type': 'ADD', 'influence': 0.5, 'use_animated_influence': False, 'blend_in': 5})]); nla('mix', [(P, {'scale': 3}), (Q, {'blend_type': 'REPLACE', 'blend_in': 10, 'blend_out': 6, 'extrapolation': 'NOTHING'})])
nla('mul', [(Q, {'scale': 2}), (Q, {'blend_type': 'MULTIPLY'})])
# ---- constraints
def con(n, kind, set, **k):
    o = empty('C_' + n, **dict(dict(location=(2, -1, 0.5), rotation_euler=(0.2, 0.3, 0.4)), **k)); c = o.constraints.new(kind)
    if hasattr(c, 'target') and kind != 'ARMATURE': c.target = A
    for a, b in set.items(): setattr(c, a, b)
    return o, c
con('loc', 'COPY_LOCATION', {'use_y': False, 'invert_x': True, 'influence': 0.6}); con('loc_offset', 'COPY_LOCATION', {'use_offset': True}); con('rot', 'COPY_ROTATION', {'use_x': False, 'mix_mode': 'ADD'}); con('rot2', 'COPY_ROTATION', {'influence': 0.5})
con('all', 'COPY_TRANSFORMS', {'mix_mode': 'BEFORE_FULL', 'influence': 0.8}); con('track', 'TRACK_TO', {'track_axis': 'TRACK_NEGATIVE_Z', 'up_axis': 'UP_Y'}); con('damp', 'DAMPED_TRACK', {'track_axis': 'TRACK_X'}); con('lock', 'LOCKED_TRACK', {'track_axis': 'TRACK_Y', 'lock_axis': 'LOCK_Z'})
con('dist', 'LIMIT_DISTANCE', {'distance': 2.0, 'limit_mode': 'LIMITDIST_ONSURFACE'}); con('stretch', 'STRETCH_TO', {'rest_length': 2.0}); con('limloc', 'LIMIT_LOCATION', {'use_max_x': True, 'max_x': 1.0, 'use_min_z': True, 'min_z': 1.0}); con('limrot', 'LIMIT_ROTATION', {'use_limit_z': True, 'min_z': -0.1, 'max_z': 0.2})
o, c = con('map', 'TRANSFORM', {'map_from': 'LOCATION', 'map_to': 'ROTATION', 'from_min_x': 0, 'from_max_x': 4, 'to_min_z_rot': 0, 'to_max_z_rot': 1.5, 'map_to_z_from': 'X', 'use_motion_extrapolate': True})
o, c = con('child', 'CHILD_OF', {}); c.inverse_matrix = Matrix.Translation((1, 0, 0)) @ Matrix.Rotation(0.5, 4, 'Z')
L2 = {'owner_space': 'LOCAL', 'target_space': 'LOCAL'}
con('l_loc', 'COPY_LOCATION', L2); con('l_rot', 'COPY_ROTATION', L2); con('l_all', 'COPY_TRANSFORMS', L2)
con('l_limrot', 'LIMIT_ROTATION', {'use_limit_z': True, 'min_z': -0.1, 'max_z': 0.2, 'owner_space': 'LOCAL'}); con('l_limloc', 'LIMIT_LOCATION', {'use_max_x': True, 'max_x': 1.0, 'owner_space': 'LOCAL'})
o, c = con('l_kid', 'COPY_ROTATION', L2); o.parent = q
con('surf_in', 'LIMIT_DISTANCE', {'distance': 30.0, 'limit_mode': 'LIMITDIST_ONSURFACE'}); con('dist_out', 'LIMIT_DISTANCE', {'distance': 3.0, 'limit_mode': 'LIMITDIST_OUTSIDE', 'influence': 0.5})
o, c = con('space', 'COPY_LOCATION', {'owner_space': 'LOCAL', 'target_space': 'LOCAL'}); o.parent = q
o, c = con('fade', 'COPY_LOCATION', {}); c.influence = 0; o.keyframe_insert('constraints["%s"].influence' % c.name, frame=5); c.influence = 1; o.keyframe_insert('constraints["%s"].influence' % c.name, frame=35)
cu = bpy.data.curves.new('Path', 'CURVE'); cu.dimensions = '3D'; s = cu.splines.new('BEZIER'); s.bezier_points.add(2)
for p, v in zip(s.bezier_points, ((0, 0, 0), (3, 2, 1), (5, -1, 2))): p.co = v; p.handle_left_type = p.handle_right_type = 'AUTO'
co = bpy.data.objects.new('Path', cu); C.objects.link(co); co.location = (0, 5, 0)
o, c = con('path', 'FOLLOW_PATH', {'use_fixed_location': True, 'use_curve_follow': True, 'forward_axis': 'FORWARD_X', 'up_axis': 'UP_Z'}, location=(0, 0, 0), rotation_euler=(0, 0, 0)); c.target = co
c.offset_factor = 0; o.keyframe_insert('constraints["%s"].offset_factor' % c.name, frame=1); c.offset_factor = 1; o.keyframe_insert('constraints["%s"].offset_factor' % c.name, frame=50)
# ---- parents
p = empty('Child', location=(1, 0, 0), parent=A); p.matrix_parent_inverse = Matrix.Rotation(0.7, 4, 'X')
g = empty('Grand', location=(0, 1, 0), parent=p); keys(g, 'rotation_euler', [(1, 0), (30, 3)], 2)
# ---- bones; once with a parent that is scaled unevenly
def rig(name, scaled, solve):
    ar = bpy.data.armatures.new(name); R = bpy.data.objects.new(name, ar); C.objects.link(R); R.location = (0, -4, 0); R.rotation_euler = (0, 0, 0.3)
    bpy.context.view_layer.objects.active = R; bpy.ops.object.mode_set(mode='EDIT'); e = ar.edit_bones
    def bone(n, h, t, par=None, con=False, roll=0.0):
        b = e.new(n); b.head = h; b.tail = t; b.roll = roll; b.use_connect = con and par is not None
        if par: b.parent = e[par]
    bone('Hip', (0, 0, 1), (0, 0, 2), roll=0.4); bone('Up', (0, 0, 2), (0, 0.2, 3), 'Hip', True, 0.2); bone('Low', (0, 0.2, 3), (0.1, 0, 4), 'Up', True); bone('End', (0.1, 0, 4), (0.1, 0.5, 4.2), 'Low', True)
    bone('Free', (1, 0, 1), (1.5, 0.5, 1.4), 'Hip', False, 1.0); bone('NoRot', (-1, 0, 1), (-1.4, 0, 1.7), 'Hip'); bone('NoLocal', (-1, 1, 1), (-1.4, 1, 1.7), 'Hip'); bone('Goal', (0.5, 1.5, 2.5), (0.5, 1.5, 3))
    e['NoRot'].use_inherit_rotation = False; e['NoLocal'].use_local_location = False
    modes = ['NONE', 'AVERAGE', 'ALIGNED', 'FIX_SHEAR', 'FULL']
    for i, m in enumerate(modes):
        bone('S' + str(i), (-2, i, 1), (-2, 0.6 + i, 1.2), 'Hip'); e['S%d' % i].inherit_scale = m
        bone('T' + str(i), (-3, i, 1), (-3, 0.6 + i, 1.2), 'Hip'); e['T%d' % i].inherit_scale = m; e['T%d' % i].use_inherit_rotation = False
        if scaled:
            for n, rot in (('V', True), ('W', False)):
                bone(n + str(i), (-4, i, 1), (-4.3, 0.6 + i, 1.2), 'Hip'); b = e[n + str(i)]; b.inherit_scale = m; b.use_inherit_rotation = rot; b.use_local_location = False
    if scaled: bone('Root', (2, 0, 1), (2.4, 0.3, 1.5)); e['Root'].use_local_location = False; bone('Leaf', (2, 1, 1), (2.4, 1.3, 1.5), 'Root', False, 0.4); e['Leaf'].use_local_location = False
    bpy.ops.object.mode_set(mode='POSE'); B = R.pose.bones
    for b in B: b.rotation_mode = 'XYZ'
    def pk(b, path, l):
        for f, v in l: setattr(B[b], path, v); B[b].keyframe_insert(path, frame=f)
    pk('Hip', 'rotation_euler', [(1, (0, 0, 0)), (30, (0.5, 0.7, -0.3))]); pk('Free', 'location', [(1, (0, 0, 0)), (25, (0.3, -0.2, 0.5))]); pk('Goal', 'location', [(1, (0, 0, 0)), (30, (0.8, 0.5, -1.0))])
    if scaled: pk('Hip', 'scale', [(1, (1, 1, 1)), (40, (1.2, 0.8, 1.1))])
    B['NoRot'].rotation_euler = (0.3, 0, 0.1); B['NoLocal'].location = (0.1, 0.2, 0.3)
    for i in range(5): B['S%d' % i].rotation_euler = (0, 0.5, 0.2)
    if scaled:
        for b in B:
            if b.name[0] in 'STVW' or b.name in ('Root', 'Leaf'): b.location = (0.1, 0.2, 0.3); b.scale = (1.1, 0.9, 1.3)
        pk('Root', 'rotation_euler', [(1, (0, 0, 0)), (30, (0.5, 0.7, -0.3))])
    if solve:
        c = B['Low'].constraints.new('IK'); c.target = R; c.subtarget = 'Goal'; c.chain_count = 2
        c = B['Free'].constraints.new('COPY_ROTATION'); c.target = R; c.subtarget = 'Hip'; c.influence = 0.4; c.owner_space = 'LOCAL'; c.target_space = 'LOCAL'
        c = B['NoLocal'].constraints.new('COPY_LOCATION'); c.target = R; c.subtarget = 'Goal'; c.influence = 0.5; c.owner_space = 'POSE'; c.target_space = 'POSE'
    bpy.ops.object.mode_set(mode='OBJECT'); return R
R = rig('Rig', False, True); R2 = rig('Rig2', True, False)
h = empty('OnBone', location=(0.2, 0, 0)); h.parent = R; h.parent_type = 'BONE'; h.parent_bone = 'End'
# ---- data that moves
L = bpy.data.lights.new('Lamp', 'AREA'); l = bpy.data.objects.new('Lamp', L); C.objects.link(l); L.energy = 10; L.keyframe_insert('energy', frame=1); L.energy = 90; L.keyframe_insert('energy', frame=41)
K = bpy.data.cameras.new('Cam'); k = bpy.data.objects.new('Cam', K); C.objects.link(k); sc.camera = k; K.lens = 24; K.keyframe_insert('lens', frame=1); K.lens = 85; K.keyframe_insert('lens', frame=31); K.shift_x = 0.1; K.keyframe_insert('shift_x', frame=1); K.shift_x = -0.2; K.keyframe_insert('shift_x', frame=21)
K.dof.use_dof = True; K.dof.focus_object = A; K.dof.aperture_fstop = 2.0; K.dof.keyframe_insert('aperture_fstop', frame=1); K.dof.aperture_fstop = 8; K.dof.keyframe_insert('aperture_fstop', frame=11)
mm = bpy.data.markers if False else sc.timeline_markers.new('cut', frame=12); mm.camera = k
bpy.ops.wm.save_as_mainfile(filepath=os.path.abspath(os.path.join(out, 'motion.blend')), compress=True)
r = {}
for f in (1, 6, 14, 25, 33, 47, 58):
    sc.frame_set(f); dg = bpy.context.evaluated_depsgraph_get(); q = {}
    for o in sc.objects: q[o.name] = [round(v, 5) for row in o.evaluated_get(dg).matrix_world for v in row]
    for r2 in (R, R2):
        for b in r2.evaluated_get(dg).pose.bones: q[r2.name + '/' + b.name] = [round(v, 5) for row in b.matrix for v in row]
    q['energy'] = [round(L.evaluated_get(dg).energy, 5)]; KE = K.evaluated_get(dg); q['cam'] = [round(v, 5) for v in (KE.lens, KE.shift_x, KE.dof.aperture_fstop)]
    r[f] = q
json.dump(r, open(os.path.join(out, 'motion.json'), 'w'), separators=(',', ':'))
