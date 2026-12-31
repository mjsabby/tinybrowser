//! Pictures as objects of scripts: `ImageData`, `ImageBitmap`, `OffscreenCanvas` and what turns
//! them into files.

use super::canvas::{self, Context, Owner};
use super::{
    Js, R, Thing, as_node, as_thing, call_reporting, dom_error, fetch, interface, new_thing, num_arg, opt_num_arg,
    option, page, plain_object, properties, proto, text_arg, text_option, this_thing,
};
use tb_dom::names;
use tb_gfx::{Image, Rect, Sampling};
use tb_js::{Args, ElemType, JsResult, Marker, Value, Vm};

/// An `ImageBitmap`, which can have been given away.
struct Bitmap(Option<Image>);
impl Thing for Bitmap {}

/// An `OffscreenCanvas` with its context.
struct Offscreen {
    size: (u32, u32),
    context: Option<(u32, Value)>,
}
impl Thing for Offscreen {
    fn trace(&self, m: &mut Marker) {
        self.context.iter().for_each(|c| m.mark(c.1));
    }
}

fn picture(js: &Js, id: u32) -> Option<Image> {
    let o = js.look_at::<Offscreen>(id)?;
    let (w, h) = o.size;
    Some(match o.context.and_then(|c| js.look_at::<Context>(c.0)) {
        Some(c) => c.surface.snapshot(),
        None => Image::new(w, h, vec![0; w as usize * h as usize]),
    })
}

/// The picture of an element or another object and its size in CSS pixels. `wanted` is the size
/// in which a drawing is needed, unless that is its own times `scale`.
pub(crate) fn source_of(
    vm: &mut Vm,
    v: Value,
    wanted: Option<(f32, f32)>,
    scale: f32,
) -> JsResult<Option<(Image, f32, f32)>> {
    let whole = |i: Image| {
        let (w, h) = (i.width() as f32, i.height() as f32);
        (w > 0.0 && h > 0.0).then_some((i, w, h))
    };
    if let Some(n) = as_node(vm, v) {
        let p = page(vm);
        p.absorb();
        let name = p.doc.element(n).map(|e| e.name);
        if name == Some(names::CANVAS) {
            return match whole(canvas::picture(p, n)) {
                Some(i) => Ok(Some(i)),
                None => Err(dom_error(
                    vm,
                    "InvalidStateError",
                    "The image argument is a canvas element with a width or height of 0.",
                )),
            };
        }
        if name == Some(names::IMG) {
            let Some(i) = p.res.shown.get(&n).and_then(|u| p.res.images.get(u)) else { return Ok(None) };
            if i.is_broken() {
                let m = "The HTMLImageElement provided is in the 'broken' state.";
                return Err(dom_error(vm, "InvalidStateError", m));
            }
            let Some(natural) = i.natural() else { return Ok(None) };
            let k = p.res.density.get(&n).copied().unwrap_or(1.0);
            let (w, h) = match (natural.width, natural.height, natural.ratio) {
                (Some(w), Some(h), _) => (w / k, h / k),
                (_, _, Some(r)) => (300.0, 300.0 / r),
                _ => (300.0, 150.0),
            };
            let size = match wanted {
                Some((a, b)) if a > 0.0 && b > 0.0 => (a, b),
                _ => (w * scale, h * scale),
            };
            return Ok(i.image(size.0, size.1).map(|i| (i, w, h)));
        }
    }
    if let Some(b) = as_thing::<Bitmap>(vm, v) {
        return match b.0.clone() {
            Some(i) => Ok(whole(i)),
            None => Err(dom_error(vm, "InvalidStateError", "The image source is detached.")),
        };
    }
    if as_thing::<Offscreen>(vm, v).is_some() {
        let id = super::thing_id(vm, v).unwrap_or(0);
        return Ok(picture(&page(vm).js, id).and_then(whole));
    }
    let m = "The provided value is not of type '(HTMLCanvasElement or HTMLImageElement or ImageBitmap or OffscreenCanvas)'.";
    vm.type_error(m)
}

/// Takes the picture out of an `ImageBitmap`.
pub(crate) fn take_bitmap(vm: &mut Vm, v: Value) -> Option<Image> {
    as_thing::<Bitmap>(vm, v)?.0.take()
}

fn bitmap(vm: &mut Vm, image: Image) -> Value {
    let proto = proto(vm, "ImageBitmap");
    new_thing(vm, proto, Bitmap(Some(image)))
}

// ---- files --------------------------------------------------------------------------------------------

/// Writes a picture as a file. Returns its type as well, which is PNG for unknown ones.
fn encode(image: &Image, kind: &str, quality: Option<f64>) -> (Vec<u8>, &'static str) {
    let (w, h) = (image.width(), image.height());
    if kind.eq_ignore_ascii_case("image/jpeg") && w <= 65535 && h <= 65535 {
        // On black, as there is nothing transparent.
        let rgb: Vec<u8> = image.pixels().iter().flat_map(|p| p.to_le_bytes()[..3].to_vec()).collect();
        let quality = quality.filter(|q| (0.0..=1.0).contains(q)).unwrap_or(0.92);
        return (tb_image::encode_jpeg(w, h, &rgb, (quality * 100.0).round() as u8), "image/jpeg");
    }
    (tb_image::encode_png(w, h, &image.to_rgba8()), "image/png")
}

fn format_args(vm: &mut Vm, args: Args, from: usize) -> JsResult<(String, Option<f64>)> {
    let kind = args.get(vm, from);
    let kind = if kind.is_undefined() { String::new() } else { vm.to_text(kind)? };
    let quality = args.get(vm, from + 1);
    Ok((kind, quality.is_number().then(|| quality.as_num())))
}

pub(crate) fn data_url(vm: &mut Vm, args: Args, image: &Image) -> R {
    let (kind, quality) = format_args(vm, args, 0)?;
    if image.is_empty() {
        return Ok(vm.str("data:,"));
    }
    let (bytes, kind) = encode(image, &kind, quality);
    let text = format!("data:{kind};base64,{}", tb_js::to_base64(&bytes, false, true));
    Ok(vm.str(&text))
}

pub(crate) fn to_blob(vm: &mut Vm, args: Args, image: &Image) -> R {
    let f = args.get(vm, 0);
    if !vm.is_callable(f) {
        return vm.type_error("The callback provided as parameter 1 is not a function.");
    }
    let (kind, quality) = format_args(vm, args, 1)?;
    let blob = if image.is_empty() {
        Value::NULL
    } else {
        let (bytes, kind) = encode(image, &kind, quality);
        fetch::make_blob(vm, bytes, kind)?
    };
    let slot = vm.protect(blob);
    // It never comes at once.
    let later = vm.native_closure(
        "",
        0,
        |vm, args| {
            let (f, blob) = (vm.captured(args, 0), vm.captured(args, 1));
            call_reporting(vm, f, Value::UNDEFINED, &[blob]);
            Ok(Value::UNDEFINED)
        },
        vec![f, blob],
    );
    let p = page(vm);
    let now = p.time();
    p.timers.set(now, 0.0, false, crate::timers::What::Script { func: later, args: Vec::new() });
    vm.unprotect(slot);
    Ok(Value::UNDEFINED)
}

// ---- ImageData -------------------------------------------------------------------------------------------

/// Makes an `ImageData` from red, green, blue and alpha bytes.
pub(crate) fn image_data(vm: &mut Vm, w: u32, h: u32, bytes: Vec<u8>) -> R {
    let data = vm.new_typed_array(ElemType::U8Clamped, bytes);
    Ok(wrap_data(vm, w, h, data))
}

fn wrap_data(vm: &mut Vm, w: u32, h: u32, data: Value) -> Value {
    let slot = vm.protect(data);
    let space = vm.str("srgb");
    let list =
        [("data", data), ("width", Value::num(w as f64)), ("height", Value::num(h as f64)), ("colorSpace", space)];
    let v = plain_object(vm, &list);
    let proto = proto(vm, "ImageData");
    if let Some(o) = v.as_object() {
        vm.heap.set_proto(o, Some(proto));
    }
    vm.unprotect(slot);
    v
}

pub(crate) fn read_image_data(vm: &mut Vm, v: Value) -> JsResult<Option<(u32, u32, Vec<u8>)>> {
    let (w, h, data) = (option(vm, v, "width")?, option(vm, v, "height")?, option(vm, v, "data")?);
    if !w.is_number() || !h.is_number() {
        return Ok(None);
    }
    let (w, h) = (w.as_num() as u32, h.as_num() as u32);
    let bytes = vm.buffer_source(data).filter(|b| b.len() as u64 == w as u64 * h as u64 * 4);
    Ok(bytes.map(|b| (w, h, b.to_vec())))
}

fn size_arg(vm: &mut Vm, args: Args, i: usize) -> JsResult<u32> {
    let v = num_arg(vm, args, i)?.abs();
    if v < 1.0 || !v.is_finite() {
        return Err(dom_error(vm, "IndexSizeError", "The source width or height is zero or not a number."));
    }
    Ok(v as u32)
}

fn empty_data(vm: &mut Vm, w: u32, h: u32) -> R {
    if w as u64 * h as u64 > 1 << 28 {
        return vm.range_error("Out of memory at ImageData creation");
    }
    image_data(vm, w, h, vec![0; w as usize * h as usize * 4])
}

pub(crate) fn create_image_data(vm: &mut Vm, args: Args) -> R {
    let v = args.get(vm, 0);
    if v.is_object() {
        let (w, h) = (super::num_option(vm, v, "width", 0.0)?, super::num_option(vm, v, "height", 0.0)?);
        return empty_data(vm, w as u32, h as u32);
    }
    let (w, h) = (size_arg(vm, args, 0)?, size_arg(vm, args, 1)?);
    empty_data(vm, w, h)
}

fn new_image_data(vm: &mut Vm, args: Args) -> R {
    if !args.is_construct() {
        return vm.type_error("Please use the 'new' operator.");
    }
    let v = args.get(vm, 0);
    if !v.is_object() {
        return create_image_data(vm, args);
    }
    let Some(len) = vm.buffer_source(v).map(<[u8]>::len) else {
        return vm.type_error("parameter 1 is not of type 'Uint8ClampedArray'.");
    };
    let w = size_arg(vm, args, 1)?;
    let pixels = len / 4;
    if len == 0 || len % 4 != 0 || pixels % w as usize != 0 {
        let m = "The input data length is not a multiple of (4 * width).";
        return Err(dom_error(vm, if len % 4 != 0 { "InvalidStateError" } else { "IndexSizeError" }, m));
    }
    let h = (pixels / w as usize) as u32;
    if args.len() > 2 && !args.get(vm, 2).is_undefined() && size_arg(vm, args, 2)? != h {
        let m = "The input data length is not equal to (4 * width * height).";
        return Err(dom_error(vm, "IndexSizeError", m));
    }
    Ok(wrap_data(vm, w, h, v))
}

// ---- ImageBitmap --------------------------------------------------------------------------------------------

fn load_bitmap(vm: &mut Vm, args: Args) -> R {
    let v = args.get(vm, 0);
    let is_plain = v.is_object() && as_node(vm, v).is_none() && super::thing_id(vm, v).is_none();
    let image = if is_plain && let Some((w, h, bytes)) = read_image_data(vm, v)? {
        Image::from_rgba8(w, h, &bytes)
    } else if is_plain && let Some(bytes) = fetch::blob_bytes(vm, v)? {
        match tb_image::decode(&bytes).ok().and_then(|p| crate::resources::to_frames(p).into_iter().next()) {
            Some(f) => f.0,
            None => return Err(dom_error(vm, "InvalidStateError", "The source image could not be decoded.")),
        }
    } else {
        match source_of(vm, v, None, 1.0)? {
            Some((i, ..)) => i,
            None => return Err(dom_error(vm, "InvalidStateError", "The image has no size.")),
        }
    };
    // A part of it, which can reach over its edges.
    let has_part = args.len() >= 5;
    let mut part = Rect::new(0.0, 0.0, image.width() as f32, image.height() as f32);
    if has_part {
        let (x, y) = (num_arg(vm, args, 1)? as f32, num_arg(vm, args, 2)? as f32);
        let (w, h) = (num_arg(vm, args, 3)? as f32, num_arg(vm, args, 4)? as f32);
        if w == 0.0 || h == 0.0 {
            return vm.range_error("The crop rect width or height is 0.");
        }
        part = Rect::new(x.min(x + w), y.min(y + h), w.abs(), h.abs());
    }
    let options = args.get(vm, if has_part { 5 } else { 1 });
    let w = super::num_option(vm, options, "resizeWidth", 0.0)? as f32;
    let h = super::num_option(vm, options, "resizeHeight", 0.0)? as f32;
    let size = match (w > 0.0, h > 0.0) {
        (true, true) => (w, h),
        (true, false) => (w, (part.h * w / part.w).ceil()),
        (false, true) => ((part.w * h / part.h).ceil(), h),
        _ => (part.w, part.h),
    };
    let flips = text_option(vm, options, "imageOrientation")?.as_deref() == Some("flipY");
    let plain = !has_part && size == (part.w, part.h) && !flips;
    let image = if plain {
        image
    } else {
        let (w, h) = (size.0.round().clamp(1.0, 16384.0) as u32, size.1.round().clamp(1.0, 16384.0) as u32);
        let mut c = tb_gfx::Canvas::new(w, h);
        if flips {
            c.concat(&tb_gfx::Transform::new(1.0, 0.0, 0.0, -1.0, 0.0, h as f32));
        }
        let whole = Rect::new(0.0, 0.0, image.width() as f32, image.height() as f32);
        let seen = part.intersect(&whole);
        let (kx, ky) = (w as f32 / part.w, h as f32 / part.h);
        let to = Rect::new((seen.x - part.x) * kx, (seen.y - part.y) * ky, seen.w * kx, seen.h * ky);
        let pixelated = text_option(vm, options, "resizeQuality")?.as_deref() == Some("pixelated");
        c.draw_image(&image, seen, to, if pixelated { Sampling::Pixelated } else { Sampling::Smooth });
        c.snapshot()
    };
    Ok(bitmap(vm, image))
}

fn create_image_bitmap(vm: &mut Vm, args: Args) -> R {
    let promise = vm.new_promise();
    let slot = vm.protect(Value::object(promise));
    match load_bitmap(vm, args) {
        Ok(v) => vm.resolve_promise(promise, v),
        Err(e) => vm.reject_promise(promise, e.0),
    }
    vm.unprotect(slot);
    Ok(Value::object(promise))
}

fn bitmap_size(vm: &mut Vm, args: Args) -> JsResult<(u32, u32)> {
    Ok(this_thing::<Bitmap>(vm, args)?.0.as_ref().map_or((0, 0), |i| (i.width(), i.height())))
}

// ---- OffscreenCanvas -------------------------------------------------------------------------------------------

fn new_offscreen(vm: &mut Vm, args: Args) -> R {
    if !args.is_construct() {
        return vm.type_error("Please use the 'new' operator.");
    }
    let size = (num_arg(vm, args, 0)?.max(0.0) as u32, num_arg(vm, args, 1)?.max(0.0) as u32);
    let proto = proto(vm, "OffscreenCanvas");
    Ok(new_thing(vm, proto, Offscreen { size, context: None }))
}

fn offscreen_context(vm: &mut Vm, args: Args) -> R {
    let kind = text_arg(vm, args, 0)?;
    let o = this_thing::<Offscreen>(vm, args)?;
    if let Some(c) = o.context {
        return Ok(c.1);
    }
    let size = o.size;
    if kind != "2d" {
        return Ok(Value::NULL);
    }
    let (this, options) = (args.this(vm), args.get(vm, 1));
    let c = canvas::make_context(vm, Owner::Object(this), size, options)?;
    this_thing::<Offscreen>(vm, args)?.context = Some(c);
    Ok(c.1)
}

fn resize_offscreen(vm: &mut Vm, args: Args, is_height: bool) -> R {
    let v = opt_num_arg(vm, args, 0, 0.0)?.max(0.0) as u32;
    let o = this_thing::<Offscreen>(vm, args)?;
    if is_height {
        o.size.1 = v
    } else {
        o.size.0 = v
    }
    let (size, context) = (o.size, o.context);
    if let Some(c) = context.and_then(|c| page(vm).js.thing::<Context>(c.0)) {
        c.reset(size);
    }
    Ok(Value::UNDEFINED)
}

fn offscreen_picture(vm: &mut Vm, args: Args) -> JsResult<Image> {
    this_thing::<Offscreen>(vm, args)?;
    let this = args.this(vm);
    let id = super::thing_id(vm, this).unwrap_or(0);
    match picture(&page(vm).js, id).filter(|i| !i.is_empty()) {
        Some(i) => Ok(i),
        None => Err(dom_error(vm, "InvalidStateError", "The OffscreenCanvas has no size.")),
    }
}

pub(crate) fn install(vm: &mut Vm) {
    interface(vm, "ImageData", None, Some((2, new_image_data)));
    let p = interface(vm, "ImageBitmap", None, None);
    properties(
        vm,
        p,
        &[
            ("width", |vm, args| Ok(Value::num(bitmap_size(vm, args)?.0 as f64)), None),
            ("height", |vm, args| Ok(Value::num(bitmap_size(vm, args)?.1 as f64)), None),
        ],
    );
    vm.methods(
        p,
        &[("close", 0, |vm, args| {
            this_thing::<Bitmap>(vm, args)?.0 = None;
            Ok(Value::UNDEFINED)
        })],
    );
    vm.set_global_fn("createImageBitmap", 1, create_image_bitmap);
    interface(vm, "ImageBitmapRenderingContext", Some("CanvasRenderingContext2D"), None);

    let p = interface(vm, "OffscreenCanvas", Some("EventTarget"), Some((2, new_offscreen)));
    properties(
        vm,
        p,
        &[
            (
                "width",
                |vm, args| Ok(Value::num(this_thing::<Offscreen>(vm, args)?.size.0 as f64)),
                Some(|vm, args| resize_offscreen(vm, args, false)),
            ),
            (
                "height",
                |vm, args| Ok(Value::num(this_thing::<Offscreen>(vm, args)?.size.1 as f64)),
                Some(|vm, args| resize_offscreen(vm, args, true)),
            ),
        ],
    );
    vm.methods(
        p,
        &[
            ("getContext", 1, offscreen_context),
            ("transferToImageBitmap", 0, |vm, args| {
                let image = offscreen_picture(vm, args)?;
                // It starts empty again, but its state stays.
                if let Some(c) = this_thing::<Offscreen>(vm, args)?.context
                    && let Some(c) = page(vm).js.thing::<Context>(c.0)
                {
                    c.surface.clear();
                }
                Ok(bitmap(vm, image))
            }),
            ("convertToBlob", 0, |vm, args| {
                let image = offscreen_picture(vm, args)?;
                let options = args.get(vm, 0);
                let kind = text_option(vm, options, "type")?.unwrap_or_default();
                let quality = option(vm, options, "quality")?;
                let (bytes, kind) = encode(&image, &kind, quality.is_number().then(|| quality.as_num()));
                let blob = fetch::make_blob(vm, bytes, kind)?;
                Ok(Value::object(vm.promise_resolve(blob)?))
            }),
        ],
    );
}
