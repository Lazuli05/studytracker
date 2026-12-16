use std::time::Instant;

use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;

use crate::models::{OcrAnalysis, VisualMetrics};
use crate::win_inspect::{CapturedFrame, THUMB_H, THUMB_LEN, THUMB_W};

pub struct WindowsOcr {
    engine: Option<OcrEngine>,
}

impl WindowsOcr {
    pub fn new() -> Self {
        let engine = OcrEngine::TryCreateFromUserProfileLanguages().ok();
        Self { engine }
    }

    pub fn is_available(&self) -> bool {
        self.engine.is_some()
    }

    pub fn recognize(&self, frame: &CapturedFrame) -> OcrAnalysis {
        let Some(engine) = self.engine.as_ref() else {
            return OcrAnalysis::default();
        };
        if frame.width < 16 || frame.height < 16 || frame.bgra.len() < (frame.width * frame.height * 4) as usize {
            return OcrAnalysis::default();
        }

        let t0 = Instant::now();
        let Ok(res) = run_winrt_ocr(engine, frame) else {
            return OcrAnalysis {
                ocr_ms: t0.elapsed().as_millis() as u32,
                ..Default::default()
            };
        };

        let mut analysis = res;
        analysis.ocr_ms = t0.elapsed().as_millis() as u32;
        analysis
    }
}

fn run_winrt_ocr(engine: &OcrEngine, frame: &CapturedFrame) -> windows::core::Result<OcrAnalysis> {
    let writer = DataWriter::new()?;
    writer.WriteBytes(&frame.bgra)?;
    let buffer = writer.DetachBuffer()?;

    let bitmap = SoftwareBitmap::CreateCopyFromBuffer(
        &buffer,
        BitmapPixelFormat::Bgra8,
        frame.width as i32,
        frame.height as i32,
    )?;

    let ocr_res = engine.RecognizeAsync(&bitmap)?.get()?;
    let lines = ocr_res.Lines()?;
    let line_count = lines.Size()?;

    let mut full_text = String::with_capacity(1024);
    let mut word_count: u32 = 0;
    let mut text_area: f32 = 0.0;

    for i in 0..line_count {
        let line = lines.GetAt(i)?;
        let line_str = line.Text()?.to_string();
        if !line_str.trim().is_empty() {
            if !full_text.is_empty() {
                full_text.push('\n');
            }
            full_text.push_str(line_str.trim());
        }
        if let Ok(words) = line.Words() {
            let wc = words.Size().unwrap_or(0);
            word_count += wc;
            for j in 0..wc {
                if let Ok(w) = words.GetAt(j) {
                    if let Ok(rect) = w.BoundingRect() {
                        text_area += (rect.Width.max(0.0)) * (rect.Height.max(0.0));
                    }
                }
            }
        }
    }

    let img_area = (frame.width as f32 * frame.height as f32).max(1.0);
    let text_coverage = (text_area / img_area).clamp(0.0, 1.0);

    // Build concise single-line preview for live UI inspector
    let preview: String = full_text
        .split_whitespace()
        .take(36)
        .collect::<Vec<_>>()
        .join(" ");
    let preview = if preview.len() > 220 {
        let mut s = preview.chars().take(217).collect::<String>();
        s.push_str("...");
        s
    } else {
        preview
    };

    Ok(OcrAnalysis {
        text: full_text,
        preview,
        line_count,
        word_count,
        text_coverage,
        ocr_ms: 0,
        reused_cache: false,
    })
}

/// Computes perceptual frame delta and central viewport motion between two 64x36 thumbnails.
pub fn compute_thumbnail_deltas(
    prev: Option<&[u8; THUMB_LEN]>,
    curr: &[u8; THUMB_LEN],
) -> (f32, f32) {
    let Some(prev) = prev else {
        return (1.0, 1.0);
    };

    let mut total_changed = 0u32;
    let mut center_changed = 0u32;
    let mut center_total = 0u32;

    let cx0 = THUMB_W / 5;
    let cx1 = THUMB_W - cx0;
    let cy0 = THUMB_H / 5;
    let cy1 = THUMB_H - cy0;

    for y in 0..THUMB_H {
        let row = y * THUMB_W;
        let in_y = y >= cy0 && y < cy1;
        for x in 0..THUMB_W {
            let idx = row + x;
            let diff = curr[idx].abs_diff(prev[idx]);
            let changed = diff > 14;
            if changed {
                total_changed += 1;
            }
            if in_y && x >= cx0 && x < cx1 {
                center_total += 1;
                if changed {
                    center_changed += 1;
                }
            }
        }
    }

    let frame_delta = total_changed as f32 / THUMB_LEN as f32;
    let center_motion = center_changed as f32 / center_total.max(1) as f32;
    (frame_delta, center_motion)
}

/// Ultra-fast pure-Rust visual feature analysis (< 1.5ms) on BGRA pixels.
pub fn analyze_visual_features(
    frame: &CapturedFrame,
    frame_delta: f32,
    center_motion: f32,
) -> VisualMetrics {
    let w = frame.width as usize;
    let h = frame.height as usize;
    if w < 16 || h < 16 {
        return VisualMetrics {
            frame_delta,
            center_motion,
            capture_ms: frame.capture_ms,
            ..Default::default()
        };
    }

    let stride = 3usize;
    let mut total_px = 0u32;
    let mut high_sat = 0u32;
    let mut dark_px = 0u32;
    let mut light_px = 0u32;
    let mut mid_px = 0u32;
    let mut strong_edges = 0u32;
    let mut axis_edges = 0u32;

    let bgra = &frame.bgra;
    let lum_at = |x: usize, y: usize| -> i32 {
        let i = (y * w + x) * 4;
        let b = bgra[i] as i32;
        let g = bgra[i + 1] as i32;
        let r = bgra[i + 2] as i32;
        (77 * r + 150 * g + 29 * b) >> 8
    };

    let mut y = stride;
    while y + stride < h {
        let mut x = stride;
        while x + stride < w {
            let i = (y * w + x) * 4;
            let b = bgra[i];
            let g = bgra[i + 1];
            let r = bgra[i + 2];

            let max_c = r.max(g).max(b);
            let min_c = r.min(g).min(b);
            let delta = max_c - min_c;
            // High saturation: S > 0.50 and V > 0.23
            if max_c > 58 && (delta as u32) * 2 > (max_c as u32) {
                high_sat += 1;
            }

            let lum = ((77 * r as u32 + 150 * g as u32 + 29 * b as u32) >> 8) as u8;
            if lum < 60 {
                dark_px += 1;
            } else if lum > 200 {
                light_px += 1;
            } else {
                mid_px += 1;
            }

            // Fast finite-difference edge & axis-alignment detector
            let gx = (lum_at(x + 2, y) - lum_at(x - 2, y)).abs();
            let gy = (lum_at(x, y + 2) - lum_at(x, y - 2)).abs();
            if gx + gy > 46 {
                strong_edges += 1;
                if gx > gy * 3 || gy > gx * 3 {
                    axis_edges += 1;
                }
            }

            total_px += 1;
            x += stride;
        }
        y += stride;
    }

    let n = total_px.max(1) as f32;
    let dark_ratio = dark_px as f32 / n;
    let light_ratio = light_px as f32 / n;
    let mid_ratio = mid_px as f32 / n;

    // Documents, PDFs, dark IDEs, terminals have high dark+light proportion and low midtone clutter
    let bimodal_contrast = ((dark_ratio + light_ratio) * (1.0 - mid_ratio * 0.45)).clamp(0.0, 1.0);
    let edge_density = (strong_edges as f32 / n).clamp(0.0, 1.0);
    let axis_aligned_ratio = if strong_edges > 20 {
        (axis_edges as f32 / strong_edges as f32).clamp(0.0, 1.0)
    } else {
        0.0
    };

    VisualMetrics {
        frame_delta: round3(frame_delta),
        center_motion: round3(center_motion),
        high_sat_ratio: round3(high_sat as f32 / n),
        bimodal_contrast: round3(bimodal_contrast),
        dark_ratio: round3(dark_ratio),
        light_ratio: round3(light_ratio),
        edge_density: round3(edge_density),
        axis_aligned_ratio: round3(axis_aligned_ratio),
        capture_ms: frame.capture_ms,
    }
}

fn round3(v: f32) -> f32 {
    (v * 1000.0).round() / 1000.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::win_inspect::THUMB_LEN;

    #[test]
    fn winrt_ocr_reads_rendered_text() {
        let ocr = WindowsOcr::new();
        assert!(ocr.is_available(), "Windows.Media.Ocr should be available");

        // Render bold crisp text "MATH CODE" onto a white 600x160 BGRA canvas using GDI
        let w = 600u32;
        let h = 160u32;
        let bgra = render_test_text_bgra(w, h, "MATH 241 CALCULUS CODE");
        let frame = CapturedFrame {
            width: w,
            height: h,
            bgra,
            thumb: [255u8; THUMB_LEN],
            capture_ms: 1,
        };

        let res = ocr.recognize(&frame);
        println!("OCR extracted: {:?} ({} words, {} ms)", res.text, res.word_count, res.ocr_ms);
        let upper = res.text.to_uppercase();
        assert!(
            upper.contains("MATH") || upper.contains("CALCULUS") || upper.contains("CODE"),
            "Expected Windows OCR to read rendered text, got: {:?}",
            res.text
        );
    }

    fn render_test_text_bgra(w: u32, h: u32, text: &str) -> Vec<u8> {
        use windows::Win32::Foundation::{COLORREF, HWND, RECT};
        use windows::Win32::Graphics::Gdi::{
            CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreateSolidBrush, DeleteDC,
            DeleteObject, DrawTextW, FillRect, GetDC, GetDIBits, ReleaseDC, SelectObject,
            SetBkMode, SetTextColor, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
            DT_CENTER, DT_SINGLELINE, DT_VCENTER, FW_BOLD, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS,
            DEFAULT_CHARSET, DEFAULT_PITCH, DEFAULT_QUALITY, TRANSPARENT,
        };
        unsafe {
            let sdc = GetDC(HWND::default());
            let mdc = CreateCompatibleDC(sdc);
            let bmp = CreateCompatibleBitmap(sdc, w as i32, h as i32);
            let old_bmp = SelectObject(mdc, bmp);

            let white = CreateSolidBrush(COLORREF(0x00FFFFFF));
            let mut rc = RECT { left: 0, top: 0, right: w as i32, bottom: h as i32 };
            FillRect(mdc, &rc, white);
            let _ = DeleteObject(white);

            let font_name: Vec<u16> = "Arial\0".encode_utf16().collect();
            let font = CreateFontW(
                44, 0, 0, 0, FW_BOLD.0 as i32, 0, 0, 0,
                DEFAULT_CHARSET.0 as u32, OUT_DEFAULT_PRECIS.0 as u32,
                CLIP_DEFAULT_PRECIS.0 as u32, DEFAULT_QUALITY.0 as u32,
                DEFAULT_PITCH.0 as u32, windows::core::PCWSTR(font_name.as_ptr()),
            );
            let old_font = SelectObject(mdc, font);
            SetBkMode(mdc, TRANSPARENT);
            SetTextColor(mdc, COLORREF(0x00000000));

            let mut wide: Vec<u16> = text.encode_utf16().collect();
            DrawTextW(mdc, &mut wide, &mut rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE);

            let mut raw = vec![0u8; (w * h * 4) as usize];
            let mut bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w as i32,
                    biHeight: -(h as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            GetDIBits(mdc, bmp, 0, h, Some(raw.as_mut_ptr() as *mut _), &mut bmi, DIB_RGB_COLORS);
            for px in raw.chunks_exact_mut(4) {
                px[3] = 255;
            }

            SelectObject(mdc, old_font);
            let _ = DeleteObject(font);
            SelectObject(mdc, old_bmp);
            let _ = DeleteObject(bmp);
            let _ = DeleteDC(mdc);
            ReleaseDC(HWND::default(), sdc);
            raw
        }
    }
}

