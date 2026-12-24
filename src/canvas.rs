//! A transparent window's picture, drawn with Direct2D in software so no GPU driver is loaded.
use crate::shell::bitmap_info;
use windows::{
    core::*,
    Win32::{
        Foundation::*,
        Graphics::{Direct2D::{Common::*, *}, DirectWrite::*, Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM, Gdi::*},
        UI::WindowsAndMessaging::*,
    },
};
use windows_numerics::Vector2;

pub struct Canvas {
    pub target: ID2D1DCRenderTarget,
    brush: ID2D1SolidColorBrush,
    write: IDWriteFactory,
    dc: HDC,
    bitmap: HBITMAP,
    size: SIZE,
}

pub fn color(argb: u32) -> D2D1_COLOR_F {
    let c = |shift: u32| ((argb >> shift) & 255) as f32 / 255.0;
    D2D1_COLOR_F { r: c(16), g: c(8), b: c(0), a: c(24) }
}

pub fn rounded(x: f32, y: f32, w: f32, h: f32, r: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: x, top: y, right: x + w, bottom: y + h }, radiusX: r, radiusY: r }
}

impl Canvas {
    pub unsafe fn new() -> Result<Canvas> {
        let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        let target = factory.CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            ..Default::default()
        })?;
        target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE); // ClearType needs an opaque background
        Ok(Canvas {
            brush: target.CreateSolidColorBrush(&color(0), None)?,
            write: DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?,
            target, dc: CreateCompatibleDC(None), bitmap: HBITMAP::default(), size: SIZE::default(),
        })
    }

    pub fn font(&self, family: PCWSTR, size: f32) -> Result<IDWriteTextFormat> {
        unsafe { self.write.CreateTextFormat(family, None, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("id-ID")) }
    }

    /// Size in pixels; drawing uses 96-dpi units times `scale`.
    pub unsafe fn resize(&mut self, w: i32, h: i32, scale: f32) -> Result<()> {
        self.target.SetDpi(96.0 * scale, 96.0 * scale);
        if (self.size.cx, self.size.cy) == (w, h) { return Ok(()); }
        let mut bits = std::ptr::null_mut();
        let b = CreateDIBSection(None, &bitmap_info(w, h), DIB_RGB_COLORS, &mut bits, None, 0)?;
        SelectObject(self.dc, b.into());
        let _ = DeleteObject(self.bitmap.into());
        (self.bitmap, self.size) = (b, SIZE { cx: w, cy: h });
        Ok(())
    }

    pub unsafe fn begin(&self) -> Result<()> {
        self.target.BindDC(self.dc, &RECT { left: 0, top: 0, right: self.size.cx, bottom: self.size.cy })?;
        self.target.BeginDraw();
        self.target.Clear(Some(&color(0)));
        Ok(())
    }

    /// Finishes the picture and puts it on screen at `at`.
    pub unsafe fn present(&self, hwnd: HWND, at: POINT, opacity: f32) -> Result<()> {
        self.target.EndDraw(None, None)?;
        let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, SourceConstantAlpha: (opacity * 255.0) as u8, AlphaFormat: AC_SRC_ALPHA as u8, ..Default::default() };
        UpdateLayeredWindow(hwnd, None, Some(&at), Some(&self.size), Some(self.dc), Some(&POINT::default()), COLORREF(0), Some(&blend), ULW_ALPHA)
    }

    /// One shared brush, so use it before asking for the next color.
    pub fn brush(&self, argb: u32) -> &ID2D1SolidColorBrush {
        unsafe { self.brush.SetColor(&color(argb)) };
        &self.brush
    }

    pub fn text(&self, s: &str, font: &IDWriteTextFormat) -> Result<(IDWriteTextLayout, f32, f32)> {
        unsafe {
            let l = self.write.CreateTextLayout(&s.encode_utf16().collect::<Vec<_>>(), font, 2000.0, 100.0)?;
            let mut m = DWRITE_TEXT_METRICS::default();
            l.GetMetrics(&mut m)?;
            Ok((l, m.width, m.height))
        }
    }

    /// Text centered vertically on `cy`. `align` is 0 for left, 0.5 for centered and 1 for right of `x`.
    pub fn write(&self, s: &str, font: &IDWriteTextFormat, x: f32, cy: f32, align: f32, argb: u32) -> Result<()> {
        let (l, w, h) = self.text(s, font)?;
        unsafe { self.target.DrawTextLayout(Vector2 { X: x - w * align, Y: cy - h / 2.0 }, &l, self.brush(argb), D2D1_DRAW_TEXT_OPTIONS_NONE) };
        Ok(())
    }

    pub fn fill(&self, x: f32, y: f32, w: f32, h: f32, r: f32, argb: u32) {
        unsafe { self.target.FillRoundedRectangle(&rounded(x, y, w, h, r), self.brush(argb)) };
    }

    /// The dark surface with a thin light edge used by the dock, its labels and the panel.
    pub fn card(&self, x: f32, y: f32, w: f32, h: f32, r: f32, argb: u32) {
        self.fill(x, y, w, h, r, argb);
        unsafe { self.target.DrawRoundedRectangle(&rounded(x + 0.5, y + 0.5, w - 1.0, h - 1.0, r - 0.5), self.brush(0x38FFFFFF), 1.0, None) };
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteDC(self.dc);
            let _ = DeleteObject(self.bitmap.into());
        }
    }
}
