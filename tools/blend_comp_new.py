def one(id, props=None, main=PHOTO, sock="Image", out=0, **ins):
    def f(t):
        n = t.n(id, props)
        if main is not None: t.put(n, sock, main)
        for k, v in ins.items(): t.put(n, k.replace("_", " "), v)
        return n.outputs[out] if isinstance(out, int) else t.sock(n.outputs, out)
    return f
C = "CompositorNode"
for w in ("Over", "Disjoint Over", "Conjoint Over"):
    CASES["alpha_" + w.split()[0].lower()] = one(C + "AlphaOver", None, PHOTO, "Background", Foreground=CUT, Type=w, Fac=.8)
CASES["alpha_straight"] = one(C + "AlphaOver", None, PHOTO, "Background", Foreground=CUT, Straight_Alpha=True)
CASES["aa"] = one(C + "AntiAliasing", None, MASK)
CASES["bilateral"] = one(C + "Bilateralblur", None, NOISE, Size=5, Threshold=.6)
for w in ("Flat", "Tent", "Quadratic", "Cubic", "Catrom", "Gaussian", "Mitch", "Fast Gaussian"):
    CASES["blur_" + w.split()[0].lower() + ("" if " " not in w else "_g")] = one(C + "Blur", None, PHOTO, Size=(18, 9), Type=w)
CASES["blur_round"] = one(C + "Blur", None, PHOTO, Size=(15, 15), Type="Flat", Separable=False)
CASES["blur_grow"] = one(C + "Blur", None, CUT, Size=(15, 15), Extend_Bounds=True)
@case
def blur_vary(t):
    m = t.n("ShaderNodeMath", {"operation": "MULTIPLY"}); t.put(m, 0, SOFT); t.put(m, 1, 20.0)
    return t.n(C + "Blur", None, Image=PHOTO, Size=m)
@case
def bokeh(t):
    b = t.n(C + "BokehImage", None, Flaps=6, Angle=.3, Roundness=.2)
    return t.n(C + "BokehBlur", None, Image=PHOTO, Bokeh=b, Size=9.0)
CASES["bokeh_image"] = one(C + "BokehImage", None, None, Flaps=6, Angle=.3, Roundness=.2, Catadioptric_Size=.4, Color_Shift=.3)
CASES["box"] = one(C + "BoxMask", None, SOFT, "Mask", Position=(.4, .6), Size=(.3, .2), Rotation=.4, Value=.7)
CASES["box_sub"] = one(C + "BoxMask", None, SOFT, "Mask", Position=(.4, .6), Size=(.3, .2), Rotation=.4, Value=.7, Operation="Subtract")
CASES["ellipse"] = one(C + "EllipseMask", None, SOFT, "Mask", Position=(.4, .6), Size=(.3, .2), Rotation=.4, Value=.7, Operation="Multiply")
CASES["bright"] = one(C + "BrightContrast", None, PHOTO, Bright=.1, Contrast=.4)
CASES["channel_rgb"] = one(C + "ChannelMatte", None, KEY, Maximum=.4, Minimum=.05, RGB_Key_Channel="G", Limit_Method="Max")
CASES["channel_ycc"] = one(C + "ChannelMatte", None, KEY, Color_Space="YCbCr", Maximum=.4, Minimum=.05, YCbCr_Key_Channel="Cb", YCbCr_Limit_Channel="Cr", Limit_Method="Single")
CASES["chroma"] = one(C + "ChromaMatte", None, KEY, Key_Color=(.08, .6, .12, 1), Maximum=.6, Minimum=.2, Falloff=1.0)
CASES["balance_lgg"] = one(C + "ColorBalance", None, PHOTO, **{"Color Lift": (1.05, 1.0, .9, 1), "Base Lift": 0.05, "Color Gamma": (1.1, .95, 1, 1), "Base Gamma": 1.1, "Color Gain": (1.2, 1, .8, 1), "Base Gain": .9})
CASES["balance_cdl"] = one(C + "ColorBalance", None, PHOTO, **{"Type": "Offset/Power/Slope (ASC-CDL)", "Color Offset": (.03, 0, .01, 1), "Base Offset": .02, "Color Power": (1.2, 1, .9, 1), "Color Slope": (1.1, 1, .9, 1), "Base Slope": .9, "Fac": .8})
CASES["balance_white"] = one(C + "ColorBalance", None, PHOTO, **{"Type": "White Point", "Input Temperature": 4500.0, "Input Tint": 20.0})
CASES["correction"] = one(C + "ColorCorrection", None, PHOTO, **{"Master Saturation": 1.3, "Master Contrast": 1.1, "Shadows Gain": 1.4, "Midtones Gamma": 1.2, "Highlights Gain": .8, "Highlights Offset": .05, "Shadows Saturation": .5, "Apply On Blue": False, "Mask": .9})
CASES["color_matte"] = one(C + "ColorMatte", None, KEY, Key_Color=(.08, .6, .12, 1), Hue=.05, Saturation=.3, Value=.4)
CASES["spill"] = one(C + "ColorSpill", None, KEY, Limit_Method="Average", Limit_Strength=.9)
CASES["spill_give"] = one(C + "ColorSpill", None, KEY, Use_Spill_Strength=True, Spill_Strength=(.3, 1, .2, 1), Limit_Channel="B")
for m in ("RGB", "HSV", "HSL", "YCC", "YUV"):
    def f(t, m=m):
        a, b = t.n(C + "SeparateColor", {"mode": m}, Image=PHOTO), t.n(C + "CombineColor", {"mode": m})
        k = t.n("ShaderNodeMath", {"operation": "MULTIPLY"}); t.put(k, 0, a.outputs[1]); t.put(k, 1, .7)
        for i in (0, 2, 3): t.put(b, i, a.outputs[i])
        t.put(b, 1, k)
        return b
    CASES["parts_" + m.lower()] = f
CASES["space"] = one(C + "ConvertColorSpace", {"from_color_space": "Linear Rec.709", "to_color_space": "ACEScg"}, PHOTO)
CASES["display"] = one(C + "ConvertToDisplay", {"view_settings.view_transform": "AgX"}, PHOTO)
CASES["pin"] = one(C + "CornerPin", None, PHOTO, Upper_Left=(.1, .9), Upper_Right=(.8, 1.0), Lower_Left=(.2, .1), Lower_Right=(1.0, .2))
CASES["crop"] = one(C + "Crop", None, PHOTO, X=40, Y=30, Width=150, Height=90, Alpha_Crop=True)
CASES["crop_small"] = one(C + "Crop", None, PHOTO, X=40, Y=30, Width=150, Height=90)
@case
def curves(t):
    n = t.n(C + "CurveRGB", None, Image=PHOTO, Fac=.9)
    m = n.mapping
    m.curves[3].points.new(.3, .5); m.curves[0].points.new(.6, .4); m.update()
    return n
CASES["curves_levels"] = one(C + "CurveRGB", None, PHOTO, Black_Level=(.05, .02, 0, 1), White_Level=(.9, 1, .8, 1))
CASES["directional"] = one(C + "DBlur", None, PHOTO, Samples=6, Translation_Amount=.1, Translation_Direction=.5)
CASES["directional_zoom"] = one(C + "DBlur", None, PHOTO, Samples=6, Scale=1.3, Rotation=.2, Center=(.6, .4))
CASES["defocus"] = one(C + "Defocus", {"use_zbuffer": False, "z_scale": 1.0, "blur_max": 0.0}, PHOTO, Z=6.0)
CASES["defocus_z"] = one(C + "Defocus", {"use_zbuffer": True, "f_stop": .4, "blur_max": 12.0}, PHOTO, Z=DEPTH)
CASES["denoise"] = one(C + "Denoise", None, NOISE)
CASES["despeckle"] = one(C + "Despeckle", None, NOISE, Color_Threshold=.3, Neighbor_Threshold=.5)
CASES["difference"] = one(C + "DiffMatte", None, KEY, "Image 1", Image_2=PHOTO, Tolerance=.2, Falloff=.3)
for w, ex in (("Steps", {"Size": 6}), ("Threshold", {"Size": 5, "Falloff Size": 4.0}), ("Distance", {"Size": -5}), ("Feather", {"Size": 8, "Falloff": "Sharp"})):
    CASES["dilate_" + w.lower()] = one(C + "DilateErode", None, MASK, "Mask", Type=w, **ex)
@case
def displace(t):
    v = t.n("ShaderNodeVectorMath", {"operation": "SCALE"}); t.put(v, 0, WAVE); t.put(v, "Scale", 9.0)
    return t.n(C + "Displace", None, Image=PHOTO, Displacement=v)
CASES["distance"] = one(C + "DistanceMatte", None, KEY, Key_Color=(.08, .6, .12, 1), Tolerance=.2, Falloff=.2)
CASES["distance_ycc"] = one(C + "DistanceMatte", None, KEY, Key_Color=(.08, .6, .12, 1), Tolerance=.1, Falloff=.2, Color_Space="YCC")
CASES["edges"] = one(C + "DoubleEdgeMask", None, INNER, "Inner Mask", Outer_Mask=MASK)
CASES["exposure"] = one(C + "Exposure", None, PHOTO, Exposure=.7)
for w in ("Soften", "Box Sharpen", "Laplace", "Sobel", "Prewitt", "Kirsch", "Shadow", "Diamond Sharpen"):
    CASES["filter_" + w.split()[0].lower()] = one(C + "Filter", None, PHOTO, Type=w, Fac=.8)
CASES["flip"] = one(C + "Flip", None, PHOTO, Flip_X=True)
CASES["glare_bloom"] = one(C + "Glare", None, PHOTO, Type="Bloom", Size=.5)
CASES["glare_fog"] = one(C + "Glare", None, PHOTO, Type="Fog Glow", Size=.5, Quality="High")
CASES["glare_streaks"] = one(C + "Glare", None, PHOTO, Type="Streaks", Streaks=5, Streaks_Angle=.3, Quality="High")
CASES["glare_star"] = one(C + "Glare", None, PHOTO, Type="Simple Star", Quality="High")
CASES["glare_ghosts"] = one(C + "Glare", None, PHOTO, Type="Ghosts", Quality="High")
CASES["glare_beams"] = one(C + "Glare", None, PHOTO, Type="Sun Beams", Sun_Position=(.6, .8), Size=.4, Quality="High")
@case
def hue_correct(t):
    n = t.n(C + "HueCorrect", None, Image=PHOTO)
    m = n.mapping
    m.curves[1].points[1].location = (m.curves[1].points[1].location[0], .8); m.curves[2].points[4].location = (m.curves[2].points[4].location[0], .3); m.curves[0].points[2].location = (m.curves[0].points[2].location[0], .55); m.update()
    return n
CASES["hue_sat"] = one(C + "HueSat", None, PHOTO, Hue=.6, Saturation=.7, Value=1.2, Fac=.9)
CASES["id_mask"] = one(C + "IDMask", None, MASK, "ID value", Index=1)
CASES["coordinates"] = one(C + "ImageCoordinates", None, PHOTO, out="Normalized")
CASES["inpaint"] = one(C + "Inpaint", None, HOLES, Size=12)
CASES["invert"] = one(C + "Invert", None, PHOTO, "Color", Fac=.8)
CASES["keying"] = one(C + "Keying", None, KEY, Key_Color=(.1, .6, .12, 1))
CASES["keying_more"] = one(C + "Keying", None, KEY, Key_Color=(.1, .6, .12, 1), Black_Level=.1, White_Level=.9, Postprocess_Blur_Size=4, Postprocess_Dilate_Size=-2, Postprocess_Feather_Size=5, Key_Balance=.3)
CASES["kuwahara"] = one(C + "Kuwahara", None, NOISE, Size=5.0)
CASES["kuwahara_old"] = one(C + "Kuwahara", None, NOISE, Size=4.0, Type="Classic")
CASES["lens"] = one(C + "Lensdist", None, PHOTO, Distortion=.2, Dispersion=.05)
CASES["lens_fit"] = one(C + "Lensdist", None, PHOTO, Distortion=.2, Fit=True)
CASES["lens_side"] = one(C + "Lensdist", None, PHOTO, Dispersion=.3, Type="Horizontal")
CASES["levels"] = one(C + "Levels", None, PHOTO, Channel="Luminance")
CASES["luma"] = one(C + "LumaMatte", None, PHOTO, Maximum=.6, Minimum=.2)
CASES["map_uv"] = one(C + "MapUV", None, PHOTO, UV=UV)
CASES["normalize"] = one(C + "Normalize", None, DEPTH, "Value")
@case
def pixelate(t):
    n = t.n(C + "Pixelate", None, Size=8); t.put(n, 0, PHOTO); return n
CASES["posterize"] = one(C + "Posterize", None, PHOTO, Steps=5.0)
CASES["premul"] = one(C + "PremulKey", None, CUT, Type="To Straight")
CASES["rotate"] = one(C + "Rotate", None, PHOTO, Angle=.3)
CASES["scale"] = one(C + "Scale", None, PHOTO, X=.6, Y=.8)
CASES["scale_abs"] = one(C + "Scale", None, PHOTO, X=200.0, Y=100.0, Type="Absolute")
CASES["scale_fit"] = one(C + "Scale", None, PHOTO, Type="Render Size", Frame_Type="Fit")
CASES["set_alpha"] = one(C + "SetAlpha", None, PHOTO, Alpha=SOFT)
CASES["replace_alpha"] = one(C + "SetAlpha", None, PHOTO, Alpha=SOFT, Type="Replace Alpha")
@case
def split(t):
    n = t.n(C + "Split", None, Position=(.4, .5), Rotation=0.3); t.put(n, "Image", PHOTO); t.put(n, "Image_001", KEY); return n
@case
def switch(t):
    n = t.n(C + "Switch", None, Switch=True, Off=PHOTO, On=KEY); return n
CASES["tone_photo"] = one(C + "Tonemap", None, PHOTO, Type="Rh Simple", Key=.3, Gamma=1.2)
CASES["tone_receptor"] = one(C + "Tonemap", None, PHOTO, Intensity=.5, Contrast=.3, Light_Adaptation=.5, Chromatic_Adaptation=.4)
CASES["transform"] = one(C + "Transform", None, PHOTO, X=20.0, Y=-10.0, Angle=.2, Scale=.8)
CASES["translate"] = one(C + "Translate", None, PHOTO, X=25.0, Y=-12.0)
CASES["translate_repeat"] = one(C + "Translate", None, PHOTO, X=25.0, Y=-12.0, Extension_X="Repeat", Extension_Y="Repeat")
CASES["vector_blur"] = one(C + "VecBlur", None, PHOTO, Speed=SPEED, Z=DEPTH, Samples=32, Shutter=.5)
CASES["z_combine"] = one(C + "Zcombine", None, PHOTO, "A", Depth_A=DEPTH, B=KEY, Depth_B=20.0)
@case
def sdf(t):
    n = t.n(C + "MaskToSDF"); t.put(n, 0, MASK); m = t.n("ShaderNodeMath", {"operation": "MULTIPLY"}); t.put(m, 0, n); t.put(m, 1, .02); return m
@case
def blank(t): return t.n(C + "BlankImage", None, Color=(.3, .5, .7, 1), Size=(W, H))
@case
def convolve(t):
    b = t.n(C + "BokehImage", None, Flaps=5); k = t.n(C + "Scale", None, Image=b, X=.05, Y=.05)
    n = t.n(C + "Convolve", None, Image=PHOTO); t.put(n, "Kernel Data Type", "Color"); t.put(n, "Color Kernel", k); return n
@case
def to_pixel(t):
    n = t.n(C + "RelativeToPixel", {"data_type": "FLOAT", "reference_dimension": "X"}); t.put(n, "Float Value", .05); t.put(n, "Image", PHOTO)
    return t.n(C + "Translate", None, Image=PHOTO, X=n)
# ---- shared nodes
@case
def mix_kinds(t):
    a = PHOTO
    for i, w in enumerate(("OVERLAY", "SOFT_LIGHT", "SCREEN", "HUE")):
        n = t.n("ShaderNodeMix", {"data_type": "RGBA", "blend_type": w}); n.inputs[0].default_value = .5
        t.put(n, 6, a); t.put(n, 7, (KEY, CUT)[i % 2]); a = n.outputs[2]
    return a
@case
def ramp(t):
    b = t.n(C + "RGBToBW"); t.put(b, 0, PHOTO)
    n = t.n("ShaderNodeValToRGB"); e = n.color_ramp.elements; e[0].color, e[1].color = (.1, 0, .3, 1), (1, .8, .2, 1); e.new(.4).color = (.8, .1, .1, .5)
    n.color_ramp.interpolation = "EASE"; t.put(n, 0, b); return n
@case
def range_math(t):
    m = t.n("ShaderNodeMapRange", {"interpolation_type": "SMOOTHSTEP"}, From_Min=4.0, From_Max=30.0, To_Min=1.0, To_Max=0.0); t.put(m, 0, DEPTH)
    return m
@case
def noise_tex(t):
    c = t.n(C + "ImageCoordinates", None, Image=PHOTO); n = t.n("ShaderNodeTexNoise", None, Scale=6.0, Detail=3.0); t.put(n, "Vector", t.sock(c.outputs, "Uniform")); return n
# ---- whole graphs, as people build them
def mix(t, a, b, f=.5, w="MIX"):
    n = t.n("ShaderNodeMix", {"data_type": "RGBA", "blend_type": w}); t.put(n, 0, f); t.put(n, 6, a); t.put(n, 7, b); return n.outputs[2]
def math(t, op, a, b=0.0, c=None):
    n = t.n("ShaderNodeMath", {"operation": op}); t.put(n, 0, a); t.put(n, 1, b)
    if c is not None: t.put(n, 2, c)
    return n.outputs[0]
@case
def g01_grade(t):
    e = t.n(C + "Exposure", None, Image=PHOTO, Exposure=.4)
    b = t.n(C + "ColorBalance", None, Image=e, **{"Color Lift": (1.02, 1.0, 1.06, 1), "Color Gain": (1.1, 1, .85, 1)})
    c = t.n(C + "CurveRGB", None, Image=b); m = c.mapping; m.curves[3].points.new(.25, .18); m.curves[3].points.new(.75, .82); m.update()
    k = t.n(C + "EllipseMask", None, Size=(1.0, .8)); s = t.n(C + "Blur", None, Image=k, Size=(40, 40))
    h = t.n(C + "HueSat", None, Image=c, Saturation=1.15)
    return mix(t, h, (0, 0, 0, 1), math(t, "MULTIPLY", math(t, "SUBTRACT", 1.0, s.outputs[0]), .7))
@case
def g02_screen(t):
    k = t.n(C + "Keying", None, Image=KEY, Key_Color=(.1, .6, .12, 1), Black_Level=.05, White_Level=.95)
    f = t.n(C + "Transform", None, Image=k, X=30.0, Y=8.0, Angle=.15, Scale=.8)
    b = t.n(C + "Blur", None, Image=PHOTO, Size=(6, 6))
    return t.n(C + "AlphaOver", None, Background=b, Foreground=f)
@case
def g03_lens(t):
    g = t.n(C + "Glare", None, Image=PHOTO, Type="Bloom", Quality="High", Size=.6, Strength=.8)
    l = t.n(C + "Lensdist", None, Image=g, Distortion=-.08, Dispersion=.02, Fit=True)
    return t.n(C + "Filter", None, Image=l, Type="Box Sharpen", Fac=.15)
@case
def g04_groups(t):
    i = T("group", "Tint inside")
    face = i.t.interface; face.new_socket("Picture", in_out="INPUT", socket_type="NodeSocketColor"); a = face.new_socket("Amount", in_out="INPUT", socket_type="NodeSocketFloat"); a.default_value = .5
    g = i.n("NodeGroupInput"); w = i.n(C + "RGBToBW"); i.put(w, 0, g.outputs[0])
    r = i.n("ShaderNodeValToRGB"); e = r.color_ramp.elements; e[0].color, e[1].color = (.02, .03, .15, 1), (1, .9, .6, 1); e.new(.35).color = (.6, .15, .1, 1); i.put(r, 0, w)
    i.out(mix(i, g.outputs[0], r.outputs[0], g.outputs[1]))
    o = T("group", "Tint twice")
    o.t.interface.new_socket("Picture", in_out="INPUT", socket_type="NodeSocketColor")
    g = o.n("NodeGroupInput"); a = o.n(C + "Group", {"node_tree": i.t}); o.put(a, 0, g.outputs[0]); b = o.n(C + "Group", {"node_tree": i.t}, Amount=.25); o.put(b, 0, a); o.out(b)
    x = t.n(C + "Group", {"node_tree": o.t}); t.put(x, 0, PHOTO); return x
@case
def g05_fog(t):
    m = t.n("ShaderNodeMapRange", None, From_Min=4.0, From_Max=40.0); t.put(m, 0, DEPTH)
    c = t.n(C + "ImageCoordinates", None, Image=PHOTO); n = t.n("ShaderNodeTexNoise", None, Scale=3.0); t.put(n, "Vector", t.sock(c.outputs, "Uniform"))
    return mix(t, PHOTO, (.55, .65, .8, 1), math(t, "MULTIPLY", m.outputs[0], n.outputs[0]))
@case
def g06_glow(t):
    l = t.n(C + "LumaMatte", None, Image=PHOTO, Maximum=1.6, Minimum=.8)
    a = t.n(C + "Blur", None, Image=l, Size=(12, 12)); b = t.n(C + "Blur", None, Image=l, Size=(50, 50))
    return mix(t, mix(t, PHOTO, a, 1.0, "ADD"), b, .8, "SCREEN")
@case
def g07_poster(t):
    p = t.n(C + "Posterize", None, Image=PHOTO, Steps=4.0); e = t.n(C + "Filter", None, Image=PHOTO, Type="Sobel"); w = t.n(C + "RGBToBW"); t.put(w, 0, e)
    return mix(t, p, (0, 0, 0, 1), t.n("ShaderNodeClamp", None, Value=math(t, "MULTIPLY", w.outputs[0], .8)))
@case
def g08_inset(t):
    s = t.n(C + "Scale", None, Image=KEY, X=.35, Y=.35); m = t.n(C + "Translate", None, Image=s, X=90.0, Y=-45.0)
    b = t.n(C + "BoxMask", None, Position=(.5 + 90 / W, .5 - 45 / H), Size=(.37, .37 * H / W)); f = t.n(C + "SetAlpha", None, Image=(1, 1, 1, 1), Alpha=b)
    a = t.n(C + "AlphaOver", None, Background=t.n(C + "Pixelate", None, Color=PHOTO, Size=6), Foreground=f)
    return t.n(C + "AlphaOver", None, Background=a, Foreground=m)
@case
def g09_channels(t):
    s = t.n(C + "SeparateColor", None, Image=PHOTO); l = [t.n(C + "Translate", None, Image=s.outputs[i], X=d, Extension_X="Extend", Extension_Y="Extend") for i, d in enumerate((3.0, 0.0, -3.0))]
    c = t.n(C + "CombineColor"); [t.put(c, i, x) for i, x in enumerate(l)]; return c
@case
def g10_wrap(t):
    m = t.n(C + "MapUV", None, Image=KEY, UV=UV); k = t.n(C + "DilateErode", None, Mask=SOFT, Size=-6, Type="Feather"); a = t.n(C + "SetAlpha", None, Image=m, Alpha=k)
    return t.n(C + "AlphaOver", None, Background=t.n(C + "Rotate", None, Image=PHOTO, Angle=.1), Foreground=a)
@case
def g11_focus(t):
    m = t.n("ShaderNodeMapRange", None, From_Min=5.0, From_Max=30.0, To_Max=10.0); t.put(m, 0, DEPTH)
    b = t.n(C + "BokehImage", None, Flaps=6); f = t.n(C + "BokehBlur", None, Image=PHOTO, Bokeh=b, Size=m)
    return t.n(C + "Tonemap", None, Image=f, Type="R/D Photoreceptor", Intensity=.3)
@case
def g12_logs(t):
    a = t.n(C + "ConvertColorSpace", {"from_color_space": "Linear Rec.709", "to_color_space": "ACEScct"}, Image=PHOTO)
    b = t.n(C + "BrightContrast", None, Image=a, Contrast=.2)
    c = t.n(C + "ConvertColorSpace", {"from_color_space": "ACEScct", "to_color_space": "Linear Rec.709"}, Image=b)
    return t.n(C + "ConvertToDisplay", {"view_settings.view_transform": "AgX"}, Image=c)
@case
def sample(t):
    c = t.n(C + "CurveRGB", None, Image=g04_groups(t), Fac=.9); m = c.mapping; m.curves[3].points.new(.3, .5); m.curves[0].points.new(.6, .4); m.update()
    b = t.n(C + "Blur", None, Image=c, Size=(6, 3), Type="Quadratic"); f = t.n(C + "Transform", None, Image=CUT, X=4.0, Y=-3.0, Angle=.3, Scale=.7)
    a = t.n(C + "AlphaOver", None, Background=b, Foreground=f)
    r = t.n("ShaderNodeMapRange", {"interpolation_type": "SMOOTHSTEP"}, From_Min=4.0, From_Max=30.0); t.put(r, 0, DEPTH)
    x = mix(t, a, (.4, .5, .7, 1), r.outputs[0])
    o = t.n(C + "OutputFile", {"directory": "//out", "file_name": "all"}); o.format.media_type = "MULTI_LAYER_IMAGE"; o.file_output_items.new("RGBA", "Beauty"); o.file_output_items.new("FLOAT", "Far"); t.put(o, 0, x); t.put(o, 1, r)
    return x
def outline(t):
    m = bpy.data.masks.new("Shape"); l = m.layers.new(name="A")
    for pts, closed in (([(.2, .3), (.55, .25), (.6, .7), (.3, .8)], True), ([(.7, .2), (.9, .3), (.8, .6)], True)):
        q = l.splines.new(); q.points.add(len(pts) - (len(q.points)) + 0)
        for p, c in zip(q.points, pts):
            p.co = c; p.handle_left_type = p.handle_right_type = "FREE"; p.handle_left = (c[0] - .05, c[1] + .06); p.handle_right = (c[0] + .07, c[1] - .03)
        q.use_cyclic = closed
    return m
@case
def mask_shapes(t):
    return t.n(C + "Mask", {"mask": outline(t)})
