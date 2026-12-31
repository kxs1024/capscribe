//! A small picture with transparency, drawn with GDI+. All sizes are for 100% scale.

use std::ptr;
use std::sync::OnceLock;

use windows_sys::Win32::Foundation::{HWND, POINT, SIZE};
use windows_sys::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, HBITMAP, HDC, HGDIOBJ, SelectObject,
};
use windows_sys::Win32::Graphics::GdiPlus::*;
use windows_sys::Win32::UI::WindowsAndMessaging::{ULW_ALPHA, UpdateLayeredWindow};

use crate::language;

/// 0xAARRGGBB.
pub type Color = u32;

#[derive(Clone, Copy)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Copy)]
pub enum Align {
    Left,
    Center,
}

const PIXEL_FORMAT_32BPP_PARGB: i32 = 0xE200B;

pub struct Canvas {
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    image: *mut GpBitmap,
    graphics: *mut GpGraphics,
    size: SIZE,
}

impl Canvas {
    /// `None` if Windows is out of graphics resources.
    pub fn new(width: f32, height: f32, scale: f32) -> Option<Self> {
        start_gdi_plus();
        let size = SIZE { cx: (width * scale).ceil() as i32, cy: (height * scale).ceil() as i32 };
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size.cx,
                biHeight: -size.cy, // top row first
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = ptr::null_mut();
        // SAFETY: the bitmap memory outlives the GDI+ image over it, see `drop`. GDI+ checks for null objects itself.
        unsafe {
            let dc = CreateCompatibleDC(ptr::null_mut());
            let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, ptr::null_mut(), 0);
            let previous = SelectObject(dc, bitmap);
            let mut canvas = Self { dc, bitmap, previous, image: ptr::null_mut(), graphics: ptr::null_mut(), size };
            if bitmap.is_null() {
                return None;
            }
            let (width, height, stride) = (size.cx, size.cy, size.cx * 4);
            GdipCreateBitmapFromScan0(width, height, stride, PIXEL_FORMAT_32BPP_PARGB, bits.cast(), &mut canvas.image);
            GdipGetImageGraphicsContext(canvas.image.cast(), &mut canvas.graphics);
            if canvas.graphics.is_null() {
                return None;
            }
            GdipScaleWorldTransform(canvas.graphics, scale, scale, MatrixOrderPrepend);
            GdipSetSmoothingMode(canvas.graphics, SmoothingModeAntiAlias);
            // ClearType needs an opaque background.
            GdipSetTextRenderingHint(canvas.graphics, TextRenderingHintAntiAliasGridFit);
            Some(canvas)
        }
    }

    pub fn rounded_rect(&self, Rect { x, y, width, height }: Rect, radius: f32, color: Color) {
        let (d, right, bottom) = (radius * 2.0, x + width - radius * 2.0, y + height - radius * 2.0);
        let mut path = ptr::null_mut();
        // SAFETY: the path is created and deleted here.
        unsafe {
            GdipCreatePath(FillModeAlternate, &mut path);
            GdipAddPathArc(path, x, y, d, d, 180.0, 90.0);
            GdipAddPathArc(path, right, y, d, d, 270.0, 90.0);
            GdipAddPathArc(path, right, bottom, d, d, 0.0, 90.0);
            GdipAddPathArc(path, x, bottom, d, d, 90.0, 90.0);
            GdipClosePathFigure(path);
            with_brush(color, |brush| GdipFillPath(self.graphics, brush, path));
            GdipDeletePath(path);
        }
    }

    pub fn dot(&self, x: f32, y: f32, diameter: f32, color: Color) {
        // SAFETY: the graphics object is alive.
        with_brush(color, |brush| unsafe {
            GdipFillEllipse(self.graphics, brush, x - diameter / 2.0, y - diameter / 2.0, diameter, diameter)
        });
    }

    /// A vertical line with round ends.
    pub fn bar(&self, x: f32, top: f32, bottom: f32, width: f32, color: Color) {
        // SAFETY: the graphics object is alive.
        with_pen(color, width, |pen| unsafe { GdipDrawLine(self.graphics, pen, x, top, x, bottom) });
    }

    /// A part of a circle with round ends, clockwise. The angles are in degrees.
    pub fn arc(&self, (x, y): (f32, f32), diameter: f32, width: f32, start: f32, sweep: f32, color: Color) {
        let (left, top) = (x - diameter / 2.0, y - diameter / 2.0);
        // SAFETY: the graphics object is alive.
        with_pen(color, width, |pen| unsafe {
            GdipDrawArc(self.graphics, pen, left, top, diameter, diameter, start, sweep)
        });
    }

    /// Vertically centred, cut with an ellipsis if it does not fit.
    pub fn text(&self, text: &str, size: f32, area: Rect, align: Align, color: Color) {
        let text: Vec<u16> = text.encode_utf16().collect();
        // SAFETY: the text pointer comes with its length.
        with_brush(color, |brush| {
            with_font(size, align, |font, format| unsafe {
                GdipDrawString(self.graphics, text.as_ptr(), text.len() as i32, font, &area.into(), format, brush);
            })
        });
    }

    /// Width and height of the text when wrapped at `max_width`.
    pub fn measure(&self, text: &str, size: f32, max_width: f32, max_height: f32) -> (f32, f32) {
        let text: Vec<u16> = text.encode_utf16().collect();
        let area = RectF { X: 0.0, Y: 0.0, Width: max_width, Height: max_height };
        let mut bounds = RectF::default();
        // SAFETY: the text pointer comes with its length, the counters are optional.
        with_font(size, Align::Center, |font, format| unsafe {
            let (len, none) = (text.len() as i32, ptr::null_mut());
            GdipMeasureString(self.graphics, text.as_ptr(), len, font, &area, format, &mut bounds, none, none);
        });
        (bounds.Width, bounds.Height)
    }

    /// Size in screen pixels.
    pub fn size(&self) -> SIZE {
        self.size
    }

    /// Makes this the content of a layered window and moves the window there.
    pub fn show_in(&self, window: HWND, position: POINT) {
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let origin = POINT { x: 0, y: 0 };
        // SAFETY: all pointers are valid for the call.
        unsafe {
            GdipFlush(self.graphics, FlushIntentionSync);
            UpdateLayeredWindow(
                window,
                ptr::null_mut(),
                &position,
                &self.size,
                self.dc,
                &origin,
                0,
                &blend,
                ULW_ALPHA,
            );
        }
    }

    pub fn save_png(&self, path: &std::path::Path) -> bool {
        const PNG: windows_sys::core::GUID = windows_sys::core::GUID::from_u128(0x557cf406_1a04_11d3_9a73_0000f81ef32e);
        let path: Vec<u16> = path.as_os_str().to_string_lossy().encode_utf16().chain([0]).collect();
        // SAFETY: the path is null-terminated.
        unsafe { GdipSaveImageToFile(self.image.cast(), path.as_ptr(), &PNG, ptr::null()) == Ok }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: everything here is ours; null objects are rejected harmlessly.
        unsafe {
            GdipDeleteGraphics(self.graphics);
            GdipDisposeImage(self.image.cast());
            SelectObject(self.dc, self.previous);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

impl From<Rect> for RectF {
    fn from(r: Rect) -> Self {
        Self { X: r.x, Y: r.y, Width: r.width, Height: r.height }
    }
}

fn start_gdi_plus() {
    static TOKEN: OnceLock<usize> = OnceLock::new();
    TOKEN.get_or_init(|| {
        let input = GdiplusStartupInput { GdiplusVersion: 1, ..Default::default() };
        let mut token = 0;
        // SAFETY: the output is only required without the background thread.
        unsafe { GdiplusStartup(&mut token, &input, ptr::null_mut()) };
        token
    });
}

fn with_brush<R>(color: Color, draw: impl FnOnce(*mut GpBrush) -> R) {
    let mut brush = ptr::null_mut();
    // SAFETY: the brush is created and deleted here.
    unsafe {
        GdipCreateSolidFill(color, &mut brush);
        draw(brush.cast());
        GdipDeleteBrush(brush.cast());
    }
}

/// Lines have round ends.
fn with_pen<R>(color: Color, width: f32, draw: impl FnOnce(*mut GpPen) -> R) {
    let mut pen = ptr::null_mut();
    // SAFETY: the pen is created and deleted here.
    unsafe {
        GdipCreatePen1(color, width, UnitWorld, &mut pen);
        GdipSetPenLineCap197819(pen, LineCapRound, LineCapRound, DashCapFlat);
        draw(pen);
        GdipDeletePen(pen);
    }
}

fn with_font(size: f32, align: Align, draw: impl FnOnce(*const GpFont, *const GpStringFormat)) {
    let (mut family, mut font, mut format) = (ptr::null_mut(), ptr::null_mut(), ptr::null_mut());
    // SAFETY: the objects are created and deleted here.
    unsafe {
        let name: Vec<u16> = language::font().encode_utf16().chain([0]).collect();
        if GdipCreateFontFamilyFromName(name.as_ptr(), ptr::null_mut(), &mut family) != Ok {
            GdipGetGenericFontFamilySansSerif(&mut family);
        }
        GdipCreateFont(family, size, 0, UnitWorld, &mut font);
        GdipCreateStringFormat(0, 0, &mut format);
        let align = match align {
            Align::Left => StringAlignmentNear,
            Align::Center => StringAlignmentCenter,
        };
        GdipSetStringFormatAlign(format, align);
        GdipSetStringFormatLineAlign(format, StringAlignmentCenter);
        GdipSetStringFormatFlags(format, StringFormatFlagsLineLimit); // no half-visible last line
        GdipSetStringFormatTrimming(format, StringTrimmingEllipsisCharacter);
        draw(font, format);
        GdipDeleteStringFormat(format);
        GdipDeleteFont(font);
        GdipDeleteFontFamily(family);
    }
}
