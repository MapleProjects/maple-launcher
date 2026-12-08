use pangocairo::cairo::{Context, Format, ImageSurface};
use std::ffi::CString;
use std::os::raw::{c_double, c_int, c_void};
use std::path::Path;
use std::ptr;

#[repr(C)]
struct RsvgHandle {
    _private: [u8; 0],
}

#[repr(C)]
struct GError {
    _private: [u8; 0],
}

#[repr(C)]
struct RsvgRectangle {
    x: c_double,
    y: c_double,
    width: c_double,
    height: c_double,
}

unsafe extern "C" {
    fn rsvg_handle_new_from_file(filename: *const libc::c_char, error: *mut *mut GError) -> *mut RsvgHandle;
    fn rsvg_handle_get_intrinsic_size_in_pixels(
        handle: *mut RsvgHandle,
        out_width: *mut c_double,
        out_height: *mut c_double,
    ) -> c_int;
    fn rsvg_handle_render_document(
        handle: *mut RsvgHandle,
        cr: *mut c_void,
        viewport: *const RsvgRectangle,
        error: *mut *mut GError,
    ) -> c_int;
    fn g_object_unref(object: *mut c_void);
    fn g_error_free(error: *mut GError);
}

pub fn render_svg_to_surface(path: &Path, size: i32) -> Option<ImageSurface> {
    let c_path = CString::new(path.to_string_lossy().as_bytes()).ok()?;
    let mut err: *mut GError = ptr::null_mut();
    let handle = unsafe { rsvg_handle_new_from_file(c_path.as_ptr(), &mut err) };
    if !err.is_null() {
        unsafe { g_error_free(err) };
    }
    if handle.is_null() {
        return None;
    }

    let mut iw: c_double = 0.0;
    let mut ih: c_double = 0.0;
    let has_size = unsafe { rsvg_handle_get_intrinsic_size_in_pixels(handle, &mut iw, &mut ih) } != 0;

    let (vx, vy, vw, vh) = if has_size && iw > 0.0 && ih > 0.0 {
        let scale = (size as f64 / iw).min(size as f64 / ih);
        let w = iw * scale;
        let h = ih * scale;
        ((size as f64 - w) * 0.5, (size as f64 - h) * 0.5, w, h)
    } else {
        (0.0, 0.0, size as f64, size as f64)
    };

    let surface = ImageSurface::create(Format::ARgb32, size, size).ok()?;
    let cr = Context::new(&surface).ok()?;
    let viewport = RsvgRectangle {
        x: vx,
        y: vy,
        width: vw,
        height: vh,
    };

    let mut render_err: *mut GError = ptr::null_mut();
    let ok = unsafe {
        rsvg_handle_render_document(
            handle,
            cr.to_raw_none() as *mut c_void,
            &viewport,
            &mut render_err,
        )
    };
    if !render_err.is_null() {
        unsafe { g_error_free(render_err) };
    }
    unsafe { g_object_unref(handle as *mut c_void) };

    if ok != 0 {
        drop(cr);
        Some(surface)
    } else {
        None
    }
}

pub fn decode_raster_to_surface(path: &Path, target_w: i32, target_h: i32) -> Option<ImageSurface> {
    let img = image::open(path).ok()?;
    let resized = img.resize(
        target_w.max(1) as u32,
        target_h.max(1) as u32,
        image::imageops::FilterType::Triangle,
    );
    let rgba = resized.to_rgba8();
    let w = rgba.width() as i32;
    let h = rgba.height() as i32;

    let mut surface = ImageSurface::create(Format::ARgb32, w, h).ok()?;
    let stride = surface.stride() as usize;
    {
        let mut data = surface.data().ok()?;
        let src = rgba.as_raw();
        for y in 0..(h as usize) {
            for x in 0..(w as usize) {
                let s = (y * (w as usize) + x) * 4;
                let r = src[s] as u16;
                let g = src[s + 1] as u16;
                let b = src[s + 2] as u16;
                let a = src[s + 3] as u16;
                // Cairo ARgb32 on little-endian is premultiplied BGRA bytes
                let pr = ((r * a + 127) / 255) as u8;
                let pg = ((g * a + 127) / 255) as u8;
                let pb = ((b * a + 127) / 255) as u8;
                let d = y * stride + x * 4;
                data[d] = pb;
                data[d + 1] = pg;
                data[d + 2] = pr;
                data[d + 3] = a as u8;
            }
        }
    }
    Some(surface)
}
