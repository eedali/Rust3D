C = "CompositorNode"
def one(id, props=None, main=PHOTO, sock="Image", out=0, **ins):
    def f(t):
        n = t.n(id, props)
        if main is not None: t.put(n, sock, main)
        for k, v in ins.items(): t.put(n, k.replace("_", " "), v)
        return n.outputs[out]
    return f
CASES["alpha"] = one(C + "AlphaOver", {"use_premultiply": True}, PHOTO, 1, **{"#2": CUT, "Fac": .8})
CASES["blur"] = one(C + "Blur", {"size_x": 18, "size_y": 9, "filter_type": "TENT"})
CASES["blur_rel"] = one(C + "Blur", {"use_relative": True, "factor_x": 5.0, "factor_y": 3.0})
CASES["bokeh"] = lambda t: t.n(C + "BokehBlur", None, Image=PHOTO, Bokeh=t.n(C + "BokehImage", {"flaps": 6, "angle": .3, "rounding": .2}), Size=2.5)
CASES["box"] = one(C + "BoxMask", {"x": .4, "y": .6, "mask_width": .3, "mask_height": .2, "rotation": .4, "mask_type": "SUBTRACT"}, SOFT, "Mask", Value=.7)
CASES["channel"] = one(C + "ChannelMatte", {"limit_max": .4, "limit_min": .05, "matte_channel": "G", "limit_method": "SINGLE", "limit_channel": "B"}, KEY)
CASES["balance"] = one(C + "ColorBalance", {"lift": (1.05, 1.0, .9), "gamma": (1.1, .95, 1), "gain": (1.2, 1, .8)})
CASES["balance_cdl"] = one(C + "ColorBalance", {"correction_method": "OFFSET_POWER_SLOPE", "offset": (.03, 0, .01), "offset_basis": .02, "power": (1.2, 1, .9), "slope": (1.1, 1, .9)})
CASES["correction"] = one(C + "ColorCorrection", {"master_saturation": 1.3, "shadows_gain": 1.4, "midtones_gamma": 1.2, "highlights_gain": .8, "highlights_lift": .05})
CASES["spill"] = one(C + "ColorSpill", {"limit_method": "AVERAGE", "ratio": .9}, KEY)
CASES["crop"] = one(C + "Crop", {"min_x": 40, "max_x": 190, "min_y": 120, "max_y": 30})
CASES["crop_size"] = one(C + "Crop", {"use_crop_size": True, "relative": True, "rel_min_x": .1, "rel_max_x": .5, "rel_min_y": .9, "rel_max_y": .2})
CASES["dblur"] = one(C + "DBlur", {"iterations": 6, "distance": .1, "angle": .5, "zoom": .2})
CASES["dilate"] = one(C + "DilateErode", {"mode": "DISTANCE", "distance": 6}, MASK, "Mask")
CASES["displace"] = one(C + "Displace", None, X_Scale=9.0, Y_Scale=9.0, Vector=WAVE)
CASES["filter"] = one(C + "Filter", {"filter_type": "SHARPEN_DIAMOND"}, Fac=.6)
CASES["flip"] = one(C + "Flip", {"axis": "XY"})
CASES["glare_bloom"] = one(C + "Glare", {"glare_type": "BLOOM", "quality": "HIGH", "size": 7})
CASES["glare_streaks"] = one(C + "Glare", {"glare_type": "STREAKS", "quality": "HIGH", "streaks": 5, "mix": -.3})
CASES["inpaint"] = one(C + "Inpaint", {"distance": 12}, HOLES)
CASES["keying"] = one(C + "Keying", {"clip_black": .1, "clip_white": .9, "blur_post": 3}, KEY, Key_Color=(.1, .6, .12, 1))
CASES["lens"] = one(C + "Lensdist", {"use_fit": True}, Distortion=.2, Dispersion=.05)
CASES["luma"] = one(C + "LumaMatte", {"limit_max": .6, "limit_min": .2})
CASES["map_value"] = lambda t: t.n(C + "MapValue", {"offset": (-4.0,), "size": (.05,), "use_min": True, "min": (0.0,), "use_max": True, "max": (1.0,)}, Value=DEPTH)
CASES["pixelate"] = one(C + "Pixelate", {"pixel_size": 8}, PHOTO, 0)
CASES["scale"] = one(C + "Scale", {"space": "RENDER_SIZE", "frame_method": "CROP"})
CASES["split"] = lambda t: t.n(C + "Split", {"axis": "X", "factor": 30}, **{"#0": PHOTO, "#1": KEY})
CASES["sun"] = one(C + "SunBeams", {"source": (.6, .8), "ray_length": .4})
CASES["tone"] = one(C + "Tonemap", {"tonemap_type": "RH_SIMPLE", "key": .3, "gamma": 1.2})
CASES["translate"] = one(C + "Translate", {"use_relative": True, "wrap_axis": "BOTH"}, X=.1, Y=.2)
CASES["vector_blur"] = one(C + "VecBlur", {"factor": .25}, Speed=SPEED, Z=DEPTH)
@case
def ycc(t):
    a, b = t.n(C + "SepYCCA", None, Image=PHOTO), t.n(C + "CombYCCA"); [t.put(b, i, a.outputs[j]) for i, j in ((0, 0), (1, 2), (2, 1), (3, 3))]; return b
@case
def g_all(t):
    # the old way: ramp, mix, math, map range, curves, groups
    i = T("group", "Old"); g = i.n("NodeGroupInput"); i.t.interface.new_socket("Picture", in_out="INPUT", socket_type="NodeSocketColor"); i.t.interface.new_socket("Size", in_out="INPUT", socket_type="NodeSocketFloat").default_value = .8
    r = i.n(C + "ValToRGB"); e = r.color_ramp.elements; e[0].color, e[1].color = (.02, .03, .15, 1), (1, .9, .6, 1); e.new(.35).color = (.6, .15, .1, 1)
    w = i.n(C + "RGBToBW"); i.put(w, 0, g.outputs[0]); i.put(r, 0, w); m = i.n(C + "MixRGB", {"blend_type": "SOFT_LIGHT"}); i.put(m, 1, g.outputs[0]); i.put(m, 2, r.outputs[0]); i.put(m, 0, g.outputs[1]); i.out(m)
    x = t.n(C + "Group", {"node_tree": i.t}); t.put(x, 0, PHOTO); x.inputs[1].default_value = .6
    c = t.n(C + "CurveRGB", None, Image=x); q = c.mapping; q.curves[3].points.new(.3, .2); q.update()
    k = t.n(C + "MapRange", None, From_Min=4.0, From_Max=30.0); t.put(k, 0, DEPTH); h = t.n(C + "Math", {"operation": "POWER"}); t.put(h, 0, k); h.inputs[1].default_value = .5
    m = t.n(C + "MixRGB"); t.put(m, 0, h); t.put(m, 1, c); m.inputs[2].default_value = (.4, .5, .7, 1)
    return m
@case
def sample(t):
    m = g_all(t); o = t.n(C + "OutputFile", {"base_path": "//out"}); o.file_slots[0].path = "beauty"; t.put(o, 0, m)
    b = t.n(C + "Blur", {"filter_type": "QUAD", "size_x": 5, "size_y": 3}, Image=m)
    return t.n(C + "AlphaOver", None, **{"#1": b, "#2": CUT})
