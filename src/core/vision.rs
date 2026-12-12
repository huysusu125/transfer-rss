//! Nhận diện ảnh (Template Matching ZNCC thuần Rust) và OCR (Windows OCR API).

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use image::imageops::FilterType;
use image::{GrayImage, ImageFormat, Luma, RgbImage};
use rustfft::FftPlanner;
use rustfft::num_complex::Complex;

use super::error::{CoreError, Result};
use super::types::{Point, Region};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelFormat {
    Rgb8,
    Rgba8,
    Bgr8,
    Gray8,
}

#[derive(Debug, Clone)]
pub struct FrameBuffer {
    pub width: u32,
    pub height: u32,
    pub format: PixelFormat,
    pub data: Vec<u8>,
}

impl FrameBuffer {
    pub fn from_png_bytes(bytes: &[u8]) -> Result<Self> {
        let dyn_img = image::load_from_memory_with_format(bytes, ImageFormat::Png)
            .map_err(|e| CoreError::Vision(format!("Decode PNG thất bại: {e}")))?;
        let rgb = dyn_img.to_rgb8();
        let (width, height) = rgb.dimensions();
        Ok(Self {
            width,
            height,
            format: PixelFormat::Rgb8,
            data: rgb.into_raw(),
        })
    }

    pub fn from_png_file(path: impl AsRef<Path>) -> Result<Self> {
        let bytes = std::fs::read(path.as_ref())?;
        Self::from_png_bytes(&bytes)
    }

    pub fn from_rgba(width: u32, height: u32, rgba: &[u8]) -> Self {
        let mut rgb = Vec::with_capacity((width as usize) * (height as usize) * 3);
        for px in rgba.chunks_exact(4) {
            rgb.push(px[0]);
            rgb.push(px[1]);
            rgb.push(px[2]);
        }
        Self {
            width,
            height,
            format: PixelFormat::Rgb8,
            data: rgb,
        }
    }

    pub fn channels(&self) -> usize {
        match self.format {
            PixelFormat::Rgb8 | PixelFormat::Bgr8 => 3,
            PixelFormat::Rgba8 => 4,
            PixelFormat::Gray8 => 1,
        }
    }

    pub fn crop(&self, roi: Region) -> Option<Self> {
        if self.width == 0 || self.height == 0 {
            return None;
        }
        let x1 = roi.x.max(0) as u32;
        let y1 = roi.y.max(0) as u32;
        let x2 = (roi.x.saturating_add(roi.width as i32)).min(self.width as i32).max(0) as u32;
        let y2 = (roi.y.saturating_add(roi.height as i32)).min(self.height as i32).max(0) as u32;
        if x2 <= x1 || y2 <= y1 {
            return None;
        }
        let ch = self.channels();
        let new_w = x2 - x1;
        let new_h = y2 - y1;
        let stride = (self.width as usize) * ch;
        let row_bytes = (new_w as usize) * ch;
        let mut out = Vec::with_capacity((new_h as usize) * row_bytes);
        for y in y1..y2 {
            let start = (y as usize) * stride + (x1 as usize) * ch;
            let end = start + row_bytes;
            if end > self.data.len() {
                return None;
            }
            out.extend_from_slice(&self.data[start..end]);
        }
        Some(Self {
            width: new_w,
            height: new_h,
            format: self.format,
            data: out,
        })
    }

    /// Chuyển sang RGB 3 kênh (bỏ alpha / đổi BGR->RGB / nhân bản Gray).
    pub fn to_rgb_bytes(&self) -> Vec<u8> {
        match self.format {
            PixelFormat::Rgb8 => self.data.clone(),
            PixelFormat::Rgba8 => {
                let mut out = Vec::with_capacity((self.width as usize) * (self.height as usize) * 3);
                for px in self.data.chunks_exact(4) {
                    out.push(px[0]);
                    out.push(px[1]);
                    out.push(px[2]);
                }
                out
            }
            PixelFormat::Bgr8 => {
                let mut out = Vec::with_capacity(self.data.len());
                for px in self.data.chunks_exact(3) {
                    out.push(px[2]);
                    out.push(px[1]);
                    out.push(px[0]);
                }
                out
            }
            PixelFormat::Gray8 => {
                let mut out = Vec::with_capacity(self.data.len() * 3);
                for &g in &self.data {
                    out.extend_from_slice(&[g, g, g]);
                }
                out
            }
        }
    }

    /// Chuyển sang ảnh xám BT.601 giống `cv2.cvtColor(..., BGR2GRAY)`.
    pub fn to_gray(&self) -> Vec<u8> {
        match self.format {
            PixelFormat::Gray8 => self.data.clone(),
            PixelFormat::Rgb8 => self
                .data
                .chunks_exact(3)
                .map(|px| ((299u32 * px[0] as u32 + 587u32 * px[1] as u32 + 114u32 * px[2] as u32 + 500) / 1000) as u8)
                .collect(),
            PixelFormat::Rgba8 => self
                .data
                .chunks_exact(4)
                .map(|px| ((299u32 * px[0] as u32 + 587u32 * px[1] as u32 + 114u32 * px[2] as u32 + 500) / 1000) as u8)
                .collect(),
            PixelFormat::Bgr8 => self
                .data
                .chunks_exact(3)
                .map(|px| ((299u32 * px[2] as u32 + 587u32 * px[1] as u32 + 114u32 * px[0] as u32 + 500) / 1000) as u8)
                .collect(),
        }
    }
}

/// Tính tỷ lệ pixel màu xanh cyan trong vùng ROI (OpenCV HSV scale: H 0..180, S/V 0..255).
pub fn compute_cyan_ratio(frame: &FrameBuffer, roi: Region) -> f32 {
    let Some(sub) = frame.crop(roi) else {
        return 0.0;
    };
    let rgb = sub.to_rgb_bytes();
    let total = (sub.width as usize) * (sub.height as usize);
    if total == 0 {
        return 0.0;
    }
    let mut cyan_count = 0usize;
    for px in rgb.chunks_exact(3) {
        let r = px[0] as i32;
        let g = px[1] as i32;
        let b = px[2] as i32;
        let max_v = r.max(g).max(b);
        let min_v = r.min(g).min(b);
        let diff = max_v - min_v;
        let v = max_v;
        if v < 100 || max_v == 0 {
            continue;
        }
        let s = (diff * 255) / max_v;
        if s < 100 || diff == 0 {
            continue;
        }
        let mut h_deg = if max_v == r {
            60.0 * ((g - b) as f32 / diff as f32)
        } else if max_v == g {
            120.0 + 60.0 * ((b - r) as f32 / diff as f32)
        } else {
            240.0 + 60.0 * ((r - g) as f32 / diff as f32)
        };
        if h_deg < 0.0 {
            h_deg += 360.0;
        }
        let h_cv = (h_deg * 0.5).round() as i32;
        if (85..=115).contains(&h_cv) {
            cyan_count += 1;
        }
    }
    cyan_count as f32 / total as f32
}

#[derive(Debug, Clone, Copy)]
pub struct MatchResult {
    pub center: Point,
    pub confidence: f32,
    pub bounds: Region,
}

#[derive(Debug, Clone)]
pub struct OcrResult {
    pub text: String,
    pub confidence: f32,
}

pub trait VisionEngine: Send + Sync {
    fn find_template(
        &self,
        frame: &FrameBuffer,
        template: &str,
        roi: Option<Region>,
        threshold: f32,
    ) -> Result<Option<MatchResult>>;

    fn find_all_templates(
        &self,
        frame: &FrameBuffer,
        template: &str,
        roi: Option<Region>,
        threshold: f32,
    ) -> Result<Vec<MatchResult>>;

    fn template_size(&self, _template: &str) -> Option<(u32, u32)> {
        None
    }
}

pub trait OcrEngine: Send + Sync {
    fn read_text(&self, frame: &FrameBuffer, roi: Option<Region>) -> Result<OcrResult>;

    fn read_text_with_whitelist(
        &self,
        frame: &FrameBuffer,
        roi: Option<Region>,
        whitelist: Option<&str>,
    ) -> Result<OcrResult> {
        let mut res = self.read_text(frame, roi)?;
        if let Some(wl) = whitelist {
            res.text = filter_whitelist(&res.text, wl);
        }
        Ok(res)
    }

    fn read_text_variants(
        &self,
        frame: &FrameBuffer,
        roi: Option<Region>,
        whitelist: Option<&str>,
    ) -> Result<Vec<OcrResult>> {
        Ok(vec![self.read_text_with_whitelist(frame, roi, whitelist)?])
    }
}

fn filter_whitelist(raw: &str, whitelist: &str) -> String {
    let normalize_digits = whitelist.contains('0') && !whitelist.contains('o');
    raw.chars()
        .map(|c| {
            if normalize_digits {
                match c {
                    'O' | 'o' | 'D' | 'Q' => '0',
                    'l' | 'I' | '|' => '1',
                    'S' | 's' => '5',
                    'B' => '8',
                    _ => c,
                }
            } else {
                c
            }
        })
        .filter(|c| whitelist.contains(*c))
        .collect::<String>()
        .trim()
        .to_string()
}

// ============================================================================
// Pure Rust ZNCC Template Matching (`ImageProcVisionEngine`)
// ============================================================================

macro_rules! embed_tpl {
    ($rel:literal) => {
        (
            $rel,
            include_bytes!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/assets/templates/",
                $rel
            )),
        )
    };
}

const EMBEDDED_TEMPLATES: &[(&str, &[u8])] = &[
    embed_tpl!("buttons/avatar.png"),
    embed_tpl!("buttons/character_tab.png"),
    embed_tpl!("buttons/close.png"),
    embed_tpl!("buttons/confirm_yes.png"),
    embed_tpl!("buttons/exit_cancel.png"),
    embed_tpl!("buttons/home.png"),
    embed_tpl!("buttons/mumu_ad_close.png"),
    embed_tpl!("buttons/rok_icon.png"),
    embed_tpl!("buttons/settings_menu.png"),
    embed_tpl!("buttons/world_map.png"),
    embed_tpl!("states/exit_game_dialog.png"),
    embed_tpl!("states/home_screen.png"),
    embed_tpl!("states/world_map.png"),
    embed_tpl!("transfer_rss/armies_title.png"),
    embed_tpl!("transfer_rss/army_expand_btn.png"),
    embed_tpl!("transfer_rss/assist_btn.png"),
    embed_tpl!("transfer_rss/assist_title.png"),
    embed_tpl!("transfer_rss/coord_search_btn.png"),
    embed_tpl!("transfer_rss/recall_army_btn.png"),
    embed_tpl!("ui/captcha_refresh.png"),
    embed_tpl!("ui/captcha_slider_handle.png"),
    embed_tpl!("ui/captcha_title.png"),
    embed_tpl!("ui/card_avatar.png"),
    embed_tpl!("ui/character_active.png"),
    embed_tpl!("ui/march_slash_2.png"),
    embed_tpl!("ui/march_slash_5.png"),
    embed_tpl!("ui/star_character_header.png"),
];

#[derive(Debug, Clone)]
struct CachedTemplate {
    width: u32,
    height: u32,
    rgb_zero_mean: Vec<f64>, // 3 * w * h (theo từng kênh trừ mean kênh đó)
    rgb_norm2: f64,
    gray_zero_mean: Vec<f64>, // w * h
    gray_norm2: f64,
}

#[derive(Debug)]
pub struct ImageProcVisionEngine {
    templates: HashMap<String, Arc<CachedTemplate>>,
}

impl ImageProcVisionEngine {
    pub fn new(templates_dir: impl AsRef<Path>) -> Result<Self> {
        let dir = templates_dir.as_ref();
        let mut templates = HashMap::new();
        if dir.is_dir() {
            Self::load_dir_recursive(dir, dir, &mut templates)?;
        }
        tracing::info!(
            "Đã nạp {} template từ '{}'",
            templates.len(),
            dir.display()
        );
        Ok(Self { templates })
    }

    /// Nạp toàn bộ template nhúng sẵn trong binary và (nếu có) nạp đè từ thư mục ngoài.
    pub fn new_with_embedded(override_dir: Option<&Path>) -> Result<Self> {
        let mut templates = HashMap::new();
        for &(key, bytes) in EMBEDDED_TEMPLATES {
            let frame = FrameBuffer::from_png_bytes(bytes)?;
            if let Some(cached) = Self::prepare_template(&frame) {
                templates.insert(key.to_string(), Arc::new(cached));
            }
        }
        let embedded_count = templates.len();
        if let Some(dir) = override_dir
            && dir.is_dir()
        {
            Self::load_dir_recursive(dir, dir, &mut templates)?;
        }
        tracing::info!(
            "Đã nạp {} template ({} nhúng sẵn)",
            templates.len(),
            embedded_count
        );
        Ok(Self { templates })
    }

    fn load_dir_recursive(
        root: &Path,
        current: &Path,
        out: &mut HashMap<String, Arc<CachedTemplate>>,
    ) -> Result<()> {
        let entries = std::fs::read_dir(current)?;
        for entry in entries.filter_map(|e| e.ok()) {
            let path = entry.path();
            if path.is_dir() {
                Self::load_dir_recursive(root, &path, out)?;
            } else if path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("png"))
            {
                let Ok(rel) = path.strip_prefix(root) else {
                    continue;
                };
                let key = rel.to_string_lossy().replace('\\', "/");
                if let Ok(frame) = FrameBuffer::from_png_file(&path)
                    && let Some(cached) = Self::prepare_template(&frame)
                {
                    out.insert(key, Arc::new(cached));
                }
            }
        }
        Ok(())
    }

    fn prepare_template(frame: &FrameBuffer) -> Option<CachedTemplate> {
        let w = frame.width;
        let h = frame.height;
        let n = (w as usize) * (h as usize);
        if n == 0 {
            return None;
        }
        let rgb = frame.to_rgb_bytes();
        let mut rgb_zero_mean = vec![0.0f64; n * 3];
        let mut rgb_norm2 = 0.0f64;
        for c in 0..3 {
            let mut sum = 0.0f64;
            for i in 0..n {
                sum += rgb[i * 3 + c] as f64;
            }
            let mean = sum / n as f64;
            for i in 0..n {
                let d = rgb[i * 3 + c] as f64 - mean;
                rgb_zero_mean[c * n + i] = d;
                rgb_norm2 += d * d;
            }
        }

        let gray = frame.to_gray();
        let g_sum: f64 = gray.iter().map(|&v| v as f64).sum();
        let g_mean = g_sum / n as f64;
        let mut gray_zero_mean = Vec::with_capacity(n);
        let mut gray_norm2 = 0.0f64;
        for &v in &gray {
            let d = v as f64 - g_mean;
            gray_zero_mean.push(d);
            gray_norm2 += d * d;
        }

        Some(CachedTemplate {
            width: w,
            height: h,
            rgb_zero_mean,
            rgb_norm2,
            gray_zero_mean,
            gray_norm2,
        })
    }

    /// Tính ảnh tích phân `sum` và `sum_sq` kích thước `(W+1) * (H+1)`.
    fn build_integral(plane: &[f64], w: usize, h: usize) -> (Vec<f64>, Vec<f64>) {
        let stride = w + 1;
        let mut s1 = vec![0.0f64; (h + 1) * stride];
        let mut s2 = vec![0.0f64; (h + 1) * stride];
        for y in 0..h {
            let mut row1 = 0.0f64;
            let mut row2 = 0.0f64;
            for x in 0..w {
                let v = plane[y * w + x];
                row1 += v;
                row2 += v * v;
                let idx = (y + 1) * stride + (x + 1);
                s1[idx] = s1[y * stride + (x + 1)] + row1;
                s2[idx] = s2[y * stride + (x + 1)] + row2;
            }
        }
        (s1, s2)
    }

    #[inline]
    fn rect_sum(integ: &[f64], stride: usize, x: usize, y: usize, tw: usize, th: usize) -> f64 {
        integ[(y + th) * stride + (x + tw)]
            - integ[y * stride + (x + tw)]
            - integ[(y + th) * stride + x]
            + integ[y * stride + x]
    }

    /// Tính cross-correlation 2D trên 1 mặt phẳng bằng vòng lặp trực tiếp (cho ROI nhỏ) hoặc 2D FFT.
    fn cross_correlate_plane(
        src: &[f64],
        sw: usize,
        sh: usize,
        tmpl: &[f64],
        tw: usize,
        th: usize,
    ) -> Vec<f64> {
        let out_w = sw - tw + 1;
        let out_h = sh - th + 1;
        let work = out_w * out_h * tw * th;

        if work <= 1_500_000 {
            let mut corr = vec![0.0f64; out_w * out_h];
            for y in 0..out_h {
                for x in 0..out_w {
                    let mut acc = 0.0f64;
                    for ty in 0..th {
                        let s_row = &src[(y + ty) * sw + x..(y + ty) * sw + x + tw];
                        let t_row = &tmpl[ty * tw..(ty + 1) * tw];
                        for tx in 0..tw {
                            acc += s_row[tx] * t_row[tx];
                        }
                    }
                    corr[y * out_w + x] = acc;
                }
            }
            return corr;
        }

        let pw = Self::next_smooth_size(sw);
        let ph = Self::next_smooth_size(sh);
        let mut planner = FftPlanner::<f64>::new();
        let fft_row = planner.plan_fft_forward(pw);
        let fft_col = planner.plan_fft_forward(ph);
        let ifft_row = planner.plan_fft_inverse(pw);
        let ifft_col = planner.plan_fft_inverse(ph);

        let mut buf_s = vec![Complex::new(0.0, 0.0); pw * ph];
        for y in 0..sh {
            for x in 0..sw {
                buf_s[y * pw + x].re = src[y * sw + x];
            }
        }
        let mut buf_t = vec![Complex::new(0.0, 0.0); pw * ph];
        for y in 0..th {
            for x in 0..tw {
                buf_t[y * pw + x].re = tmpl[y * tw + x];
            }
        }

        Self::fft2d_inplace(&mut buf_s, pw, ph, &*fft_row, &*fft_col);
        Self::fft2d_inplace(&mut buf_t, pw, ph, &*fft_row, &*fft_col);

        for (s_val, t_val) in buf_s.iter_mut().zip(buf_t.iter()) {
            *s_val *= t_val.conj();
        }

        Self::fft2d_inplace(&mut buf_s, pw, ph, &*ifft_row, &*ifft_col);

        let scale = 1.0 / ((pw * ph) as f64);
        let mut corr = vec![0.0f64; out_w * out_h];
        for y in 0..out_h {
            for x in 0..out_w {
                corr[y * out_w + x] = buf_s[y * pw + x].re * scale;
            }
        }
        corr
    }

    fn next_smooth_size(n: usize) -> usize {
        let mut x = n.max(1);
        loop {
            let mut m = x;
            for p in [2usize, 3, 5] {
                while m.is_multiple_of(p) {
                    m /= p;
                }
            }
            if m == 1 {
                return x;
            }
            x += 1;
        }
    }

    fn fft2d_inplace(
        buf: &mut [Complex<f64>],
        pw: usize,
        ph: usize,
        row_fft: &dyn rustfft::Fft<f64>,
        col_fft: &dyn rustfft::Fft<f64>,
    ) {
        for y in 0..ph {
            row_fft.process(&mut buf[y * pw..(y + 1) * pw]);
        }
        let mut col = vec![Complex::new(0.0, 0.0); ph];
        for x in 0..pw {
            for y in 0..ph {
                col[y] = buf[y * pw + x];
            }
            col_fft.process(&mut col);
            for y in 0..ph {
                buf[y * pw + x] = col[y];
            }
        }
    }

    /// Tính bản đồ score ZNCC (`out_w * out_h`) trên 1 hoặc nhiều kênh.
    fn zncc_score_map(
        planes: &[Vec<f64>],
        tmpl_planes: &[&[f64]],
        tmpl_norm2: f64,
        sw: usize,
        sh: usize,
        tw: usize,
        th: usize,
    ) -> Option<Vec<f32>> {
        if sw < tw || sh < th || tmpl_norm2 <= 1e-12 {
            return None;
        }
        let out_w = sw - tw + 1;
        let out_h = sh - th + 1;
        let n = (tw * th) as f64;
        let stride = sw + 1;

        let mut numer = vec![0.0f64; out_w * out_h];
        let mut src_var = vec![0.0f64; out_w * out_h];

        for (src_plane, tmpl_plane) in planes.iter().zip(tmpl_planes.iter()) {
            let corr = Self::cross_correlate_plane(src_plane, sw, sh, tmpl_plane, tw, th);
            let (s1, s2) = Self::build_integral(src_plane, sw, sh);
            for y in 0..out_h {
                for x in 0..out_w {
                    let idx = y * out_w + x;
                    numer[idx] += corr[idx];
                    let sum = Self::rect_sum(&s1, stride, x, y, tw, th);
                    let sum2 = Self::rect_sum(&s2, stride, x, y, tw, th);
                    let var = (sum2 - (sum * sum) / n).max(0.0);
                    src_var[idx] += var;
                }
            }
        }

        let scores: Vec<f32> = numer
            .into_iter()
            .zip(src_var)
            .map(|(num, sv)| {
                let denom = (sv * tmpl_norm2).sqrt();
                if denom <= 1e-9 {
                    0.0
                } else {
                    (num / denom).clamp(-1.0, 1.0) as f32
                }
            })
            .collect();
        Some(scores)
    }

    fn match_rgb_best(
        frame: &FrameBuffer,
        tmpl: &CachedTemplate,
    ) -> Option<(i32, i32, f32)> {
        let sw = frame.width as usize;
        let sh = frame.height as usize;
        let tw = tmpl.width as usize;
        let th = tmpl.height as usize;
        if sw < tw || sh < th || tmpl.rgb_norm2 <= 1e-12 {
            return None;
        }
        let rgb = frame.to_rgb_bytes();
        let sn = sw * sh;
        let mut planes = vec![vec![0.0f64; sn]; 3];
        for i in 0..sn {
            planes[0][i] = rgb[i * 3] as f64;
            planes[1][i] = rgb[i * 3 + 1] as f64;
            planes[2][i] = rgb[i * 3 + 2] as f64;
        }
        let tn = tw * th;
        let t_slices = [
            &tmpl.rgb_zero_mean[0..tn],
            &tmpl.rgb_zero_mean[tn..2 * tn],
            &tmpl.rgb_zero_mean[2 * tn..3 * tn],
        ];
        let scores = Self::zncc_score_map(&planes, &t_slices, tmpl.rgb_norm2, sw, sh, tw, th)?;
        Self::argmax_score(&scores, sw - tw + 1)
    }

    fn match_gray_map(
        frame: &FrameBuffer,
        tmpl: &CachedTemplate,
    ) -> Option<(Vec<f32>, usize)> {
        let sw = frame.width as usize;
        let sh = frame.height as usize;
        let tw = tmpl.width as usize;
        let th = tmpl.height as usize;
        if sw < tw || sh < th || tmpl.gray_norm2 <= 1e-12 {
            return None;
        }
        let gray: Vec<f64> = frame.to_gray().into_iter().map(|v| v as f64).collect();
        let scores = Self::zncc_score_map(
            &[gray],
            &[tmpl.gray_zero_mean.as_slice()],
            tmpl.gray_norm2,
            sw,
            sh,
            tw,
            th,
        )?;
        Some((scores, sw - tw + 1))
    }

    fn argmax_score(scores: &[f32], out_w: usize) -> Option<(i32, i32, f32)> {
        let (best_idx, &best_val) = scores
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))?;
        let x = (best_idx % out_w) as i32;
        let y = (best_idx / out_w) as i32;
        Some((x, y, best_val))
    }

    fn nms_matches(
        scores: &[f32],
        out_w: usize,
        tw: u32,
        th: u32,
        threshold: f32,
        origin_x: i32,
        origin_y: i32,
        max_results: usize,
    ) -> Vec<MatchResult> {
        let mut boxes: Vec<(i32, i32, i32, i32, f32)> = Vec::new();
        for (idx, &conf) in scores.iter().enumerate() {
            if conf >= threshold {
                let x = (idx % out_w) as i32 + origin_x;
                let y = (idx / out_w) as i32 + origin_y;
                boxes.push((x, y, x + tw as i32, y + th as i32, conf));
            }
        }
        boxes.sort_by(|a, b| b.4.total_cmp(&a.4));

        let mut selected: Vec<(i32, i32, i32, i32, f32)> = Vec::new();
        for b in boxes {
            let overlaps = selected.iter().any(|s| Self::iou(*s, b) >= 0.5);
            if !overlaps {
                selected.push(b);
                if selected.len() >= max_results {
                    break;
                }
            }
        }

        selected
            .into_iter()
            .map(|(x1, y1, x2, y2, conf)| MatchResult {
                center: Point {
                    x: (x1 + x2) / 2,
                    y: (y1 + y2) / 2,
                },
                confidence: conf,
                bounds: Region {
                    x: x1,
                    y: y1,
                    width: tw,
                    height: th,
                },
            })
            .collect()
    }

    fn iou(a: (i32, i32, i32, i32, f32), b: (i32, i32, i32, i32, f32)) -> f32 {
        let x1 = a.0.max(b.0);
        let y1 = a.1.max(b.1);
        let x2 = a.2.min(b.2);
        let y2 = a.3.min(b.3);
        let inter = (x2 - x1).max(0) as f32 * (y2 - y1).max(0) as f32;
        if inter <= 0.0 {
            return 0.0;
        }
        let area_a = ((a.2 - a.0) * (a.3 - a.1)) as f32;
        let area_b = ((b.2 - b.0) * (b.3 - b.1)) as f32;
        let union = area_a + area_b - inter;
        if union <= 0.0 { 0.0 } else { inter / union }
    }
}

impl VisionEngine for ImageProcVisionEngine {
    fn template_size(&self, template: &str) -> Option<(u32, u32)> {
        self.templates.get(template).map(|t| (t.width, t.height))
    }

    fn find_template(
        &self,
        frame: &FrameBuffer,
        template: &str,
        roi: Option<Region>,
        threshold: f32,
    ) -> Result<Option<MatchResult>> {
        let Some(tmpl) = self.templates.get(template) else {
            return Ok(None);
        };
        let (sub_owned, origin_x, origin_y) = match roi {
            Some(r) => {
                let Some(c) = frame.crop(r) else {
                    return Ok(None);
                };
                (Some(c), r.x.max(0), r.y.max(0))
            }
            None => (None, 0, 0),
        };
        let target = sub_owned.as_ref().unwrap_or(frame);

        if let Some((scores, out_w)) = Self::match_gray_map(target, tmpl)
            && let Some((x, y, conf)) = Self::argmax_score(&scores, out_w)
        {
            if conf >= threshold {
                return Ok(Some(MatchResult {
                    center: Point {
                        x: origin_x + x + (tmpl.width as i32) / 2,
                        y: origin_y + y + (tmpl.height as i32) / 2,
                    },
                    confidence: conf,
                    bounds: Region {
                        x: origin_x + x,
                        y: origin_y + y,
                        width: tmpl.width,
                        height: tmpl.height,
                    },
                }));
            }
            if conf >= (threshold - 0.08).max(0.5)
                && let Some((rx, ry, rconf)) = Self::match_rgb_best(target, tmpl)
                && rconf >= threshold
            {
                return Ok(Some(MatchResult {
                    center: Point {
                        x: origin_x + rx + (tmpl.width as i32) / 2,
                        y: origin_y + ry + (tmpl.height as i32) / 2,
                    },
                    confidence: rconf,
                    bounds: Region {
                        x: origin_x + rx,
                        y: origin_y + ry,
                        width: tmpl.width,
                        height: tmpl.height,
                    },
                }));
            }
        }

        Ok(None)
    }

    fn find_all_templates(
        &self,
        frame: &FrameBuffer,
        template: &str,
        roi: Option<Region>,
        threshold: f32,
    ) -> Result<Vec<MatchResult>> {
        let Some(tmpl) = self.templates.get(template) else {
            return Ok(Vec::new());
        };
        let (sub_owned, origin_x, origin_y) = match roi {
            Some(r) => {
                let Some(c) = frame.crop(r) else {
                    return Ok(Vec::new());
                };
                (Some(c), r.x.max(0), r.y.max(0))
            }
            None => (None, 0, 0),
        };
        let target = sub_owned.as_ref().unwrap_or(frame);
        let Some((scores, out_w)) = Self::match_gray_map(target, tmpl) else {
            return Ok(Vec::new());
        };
        Ok(Self::nms_matches(
            &scores,
            out_w,
            tmpl.width,
            tmpl.height,
            threshold,
            origin_x,
            origin_y,
            10,
        ))
    }
}

// ============================================================================
// Windows OCR API (`WinOcrEngine`)
// ============================================================================

#[derive(Debug, Clone, Copy)]
enum OcrPreprocessVariant {
    OtsuInverted,
    ContrastGrayInverted,
    BrightMaskInverted,
    ContrastGrayNormal,
    OtsuNormal,
    WhiteRgbInverted,
    RedChannelInverted,
}

#[derive(Debug, Default, Clone)]
pub struct WinOcrEngine;

impl WinOcrEngine {
    pub fn new() -> Self {
        Self
    }

    fn otsu_threshold(pixels: &[u8]) -> u8 {
        let mut hist = [0u64; 256];
        for &p in pixels {
            hist[p as usize] += 1;
        }
        let total = pixels.len() as f64;
        if total == 0.0 {
            return 128;
        }
        let mut sum_all = 0.0f64;
        for (i, &c) in hist.iter().enumerate() {
            sum_all += (i as f64) * (c as f64);
        }
        let mut sum_b = 0.0f64;
        let mut w_b = 0.0f64;
        let mut max_var = -1.0f64;
        let mut best_t = 128u8;
        for (t, &c) in hist.iter().enumerate() {
            w_b += c as f64;
            if w_b == 0.0 {
                continue;
            }
            let w_f = total - w_b;
            if w_f == 0.0 {
                break;
            }
            sum_b += (t as f64) * (c as f64);
            let m_b = sum_b / w_b;
            let m_f = (sum_all - sum_b) / w_f;
            let var_between = w_b * w_f * (m_b - m_f) * (m_b - m_f);
            if var_between > max_var {
                max_var = var_between;
                best_t = t as u8;
            }
        }
        best_t
    }

    /// Tiền xử lý ảnh cắt ROI: grayscale -> upscale 3x -> chuyển chữ sáng thành chữ đen trên nền trắng -> padding 24px -> BGRA8.
    fn preprocess_to_bgra(
        frame: &FrameBuffer,
        roi: Option<Region>,
        variant: OcrPreprocessVariant,
    ) -> Option<(u32, u32, Vec<u8>)> {
        let cropped = match roi {
            Some(r) => frame.crop(r)?,
            None => frame.clone(),
        };
        if cropped.width == 0 || cropped.height == 0 {
            return None;
        }

        let gray_raw = cropped.to_gray();
        let gray_img = GrayImage::from_raw(cropped.width, cropped.height, gray_raw)?;
        let up_w = cropped.width * 3;
        let up_h = cropped.height * 3;
        let upscaled = image::imageops::resize(&gray_img, up_w, up_h, FilterType::CatmullRom);
        let up_pixels = upscaled.as_raw();

        let inverted: Vec<u8> = match variant {
            OcrPreprocessVariant::OtsuInverted => {
                let thresh = Self::otsu_threshold(up_pixels);
                up_pixels
                    .iter()
                    .map(|&v| if v > thresh { 0 } else { 255 })
                    .collect()
            }
            OcrPreprocessVariant::ContrastGrayInverted => {
                let min_v = *up_pixels.iter().min().unwrap_or(&0);
                let max_v = *up_pixels.iter().max().unwrap_or(&255);
                let span = (max_v - min_v).max(1) as f32;
                up_pixels
                    .iter()
                    .map(|&v| {
                        let norm = ((v - min_v) as f32 / span * 255.0).round() as u8;
                        255u8.saturating_sub(norm)
                    })
                    .collect()
            }
            OcrPreprocessVariant::BrightMaskInverted => up_pixels
                .iter()
                .map(|&v| if v >= 150 { 0 } else { 255 })
                .collect(),
            OcrPreprocessVariant::ContrastGrayNormal => {
                let min_v = *up_pixels.iter().min().unwrap_or(&0);
                let max_v = *up_pixels.iter().max().unwrap_or(&255);
                let span = (max_v - min_v).max(1) as f32;
                up_pixels
                    .iter()
                    .map(|&v| ((v - min_v) as f32 / span * 255.0).round() as u8)
                    .collect()
            }
            OcrPreprocessVariant::OtsuNormal => {
                let thresh = Self::otsu_threshold(up_pixels);
                up_pixels
                    .iter()
                    .map(|&v| if v > thresh { 255 } else { 0 })
                    .collect()
            }
            OcrPreprocessVariant::WhiteRgbInverted => {
                let rgb = cropped.to_rgb_bytes();
                let rgb_img = RgbImage::from_raw(cropped.width, cropped.height, rgb)?;
                let up_rgb = image::imageops::resize(&rgb_img, up_w, up_h, FilterType::CatmullRom);
                up_rgb
                    .as_raw()
                    .chunks_exact(3)
                    .map(|px| {
                        let min_c = px[0].min(px[1]).min(px[2]);
                        if min_c >= 180 { 0 } else { 255 }
                    })
                    .collect()
            }
            OcrPreprocessVariant::RedChannelInverted => {
                let rgb = cropped.to_rgb_bytes();
                let rgb_img = RgbImage::from_raw(cropped.width, cropped.height, rgb)?;
                let up_rgb = image::imageops::resize(&rgb_img, up_w, up_h, FilterType::CatmullRom);
                up_rgb
                    .as_raw()
                    .chunks_exact(3)
                    .map(|px| 255u8.saturating_sub(px[0]))
                    .collect()
            }
        };

        let pad = 24u32;
        let out_w = up_w + pad * 2;
        let out_h = up_h + pad * 2;
        let mut bgra = vec![255u8; (out_w as usize) * (out_h as usize) * 4];
        for y in 0..up_h {
            for x in 0..up_w {
                let g = inverted[(y * up_w + x) as usize];
                let dst = (((y + pad) * out_w + (x + pad)) as usize) * 4;
                bgra[dst] = g;
                bgra[dst + 1] = g;
                bgra[dst + 2] = g;
                bgra[dst + 3] = 255;
            }
        }
        Some((out_w, out_h, bgra))
    }

    #[cfg(windows)]
    fn recognize_bgra(width: u32, height: u32, bgra: &[u8]) -> Result<String> {
        use windows::Globalization::Language;
        use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap};
        use windows::Media::Ocr::OcrEngine as WinRtOcrEngine;
        use windows::Storage::Streams::DataWriter;
        use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
        use windows::core::HSTRING;

        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }

        let engine = Language::CreateLanguage(&HSTRING::from("en-US"))
            .ok()
            .and_then(|lang| WinRtOcrEngine::TryCreateFromLanguage(&lang).ok())
            .or_else(|| WinRtOcrEngine::TryCreateFromUserProfileLanguages().ok())
            .ok_or_else(|| {
                CoreError::Ocr("Không khởi tạo được Windows OCR Engine (thiếu gói ngôn ngữ OCR)".into())
            })?;

        let writer = DataWriter::new()
            .map_err(|e| CoreError::Ocr(format!("DataWriter::new: {e}")))?;
        writer
            .WriteBytes(bgra)
            .map_err(|e| CoreError::Ocr(format!("DataWriter::WriteBytes: {e}")))?;
        let ibuf = writer
            .DetachBuffer()
            .map_err(|e| CoreError::Ocr(format!("DataWriter::DetachBuffer: {e}")))?;

        let bitmap = SoftwareBitmap::CreateCopyWithAlphaFromBuffer(
            &ibuf,
            BitmapPixelFormat::Bgra8,
            width as i32,
            height as i32,
            BitmapAlphaMode::Premultiplied,
        )
        .map_err(|e| CoreError::Ocr(format!("SoftwareBitmap: {e}")))?;

        let result = engine
            .RecognizeAsync(&bitmap)
            .map_err(|e| CoreError::Ocr(format!("RecognizeAsync: {e}")))?
            .get()
            .map_err(|e| CoreError::Ocr(format!("RecognizeAsync::get: {e}")))?;

        let text = result
            .Text()
            .map_err(|e| CoreError::Ocr(format!("OcrResult::Text: {e}")))?
            .to_string_lossy()
            .trim()
            .to_string();

        Ok(text)
    }

    #[cfg(not(windows))]
    fn recognize_bgra(_width: u32, _height: u32, _bgra: &[u8]) -> Result<String> {
        Err(CoreError::Ocr("Windows OCR API chỉ hỗ trợ trên Windows".into()))
    }

    /// Tiện ích phóng to & pad dùng khi muốn OCR ảnh xám nhỏ (vd. retry).
    pub fn pad_frame(frame: &FrameBuffer, pad_x: u32, pad_y: u32) -> FrameBuffer {
        let rgb = frame.to_rgb_bytes();
        let img = RgbImage::from_raw(frame.width, frame.height, rgb)
            .unwrap_or_else(|| RgbImage::new(frame.width, frame.height));
        let new_w = frame.width + pad_x * 2;
        let new_h = frame.height + pad_y * 2;
        let mut out = RgbImage::new(new_w, new_h);
        if let Some(bg) = img.get_pixel_checked(0, 0).copied() {
            for p in out.pixels_mut() {
                *p = bg;
            }
        }
        image::imageops::replace(&mut out, &img, pad_x as i64, pad_y as i64);
        let _ = Luma([0u8]);
        FrameBuffer {
            width: new_w,
            height: new_h,
            format: PixelFormat::Rgb8,
            data: out.into_raw(),
        }
    }
}

impl OcrEngine for WinOcrEngine {
    fn read_text(&self, frame: &FrameBuffer, roi: Option<Region>) -> Result<OcrResult> {
        self.read_text_with_whitelist(frame, roi, None)
    }

    fn read_text_with_whitelist(
        &self,
        frame: &FrameBuffer,
        roi: Option<Region>,
        whitelist: Option<&str>,
    ) -> Result<OcrResult> {
        let variants = self.read_text_variants(frame, roi, whitelist)?;
        Ok(variants.into_iter().next().unwrap_or(OcrResult {
            text: String::new(),
            confidence: 0.0,
        }))
    }

    fn read_text_variants(
        &self,
        frame: &FrameBuffer,
        roi: Option<Region>,
        whitelist: Option<&str>,
    ) -> Result<Vec<OcrResult>> {
        let modes = [
            OcrPreprocessVariant::OtsuInverted,
            OcrPreprocessVariant::ContrastGrayInverted,
            OcrPreprocessVariant::BrightMaskInverted,
            OcrPreprocessVariant::ContrastGrayNormal,
            OcrPreprocessVariant::OtsuNormal,
            OcrPreprocessVariant::WhiteRgbInverted,
            OcrPreprocessVariant::RedChannelInverted,
        ];
        let mut out = Vec::new();
        for mode in modes {
            let Some((w, h, bgra)) = Self::preprocess_to_bgra(frame, roi, mode) else {
                continue;
            };
            match Self::recognize_bgra(w, h, &bgra) {
                Ok(raw) => {
                    let text = match whitelist {
                        Some(wl) => filter_whitelist(&raw, wl),
                        None => raw,
                    };
                    if !text.is_empty() {
                        out.push(OcrResult {
                            text,
                            confidence: 1.0,
                        });
                    }
                }
                Err(e) => {
                    tracing::debug!("WinOCR {mode:?} err: {e}");
                }
            }
        }
        Ok(out)
    }
}

// ============================================================================
// Noop engines (giữ tương thích)
// ============================================================================

#[derive(Debug, Default)]
pub struct NoopVisionEngine;

impl VisionEngine for NoopVisionEngine {
    fn find_template(
        &self,
        _frame: &FrameBuffer,
        _template: &str,
        _roi: Option<Region>,
        _threshold: f32,
    ) -> Result<Option<MatchResult>> {
        Err(CoreError::NotImplemented("VisionEngine::find_template"))
    }

    fn find_all_templates(
        &self,
        _frame: &FrameBuffer,
        _template: &str,
        _roi: Option<Region>,
        _threshold: f32,
    ) -> Result<Vec<MatchResult>> {
        Err(CoreError::NotImplemented("VisionEngine::find_all_templates"))
    }
}

#[derive(Debug, Default)]
pub struct NoopOcrEngine;

impl OcrEngine for NoopOcrEngine {
    fn read_text(&self, _frame: &FrameBuffer, _roi: Option<Region>) -> Result<OcrResult> {
        Err(CoreError::NotImplemented("OcrEngine::read_text"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fft_zncc_matches_exact_patch() {
        let sw = 200usize;
        let sh = 140usize;
        let tw = 24usize;
        let th = 18usize;
        let mut src_data = vec![0u8; sw * sh * 3];
        for y in 0..sh {
            for x in 0..sw {
                let idx = (y * sw + x) * 3;
                src_data[idx] = ((x * 7 + y * 13) % 251) as u8;
                src_data[idx + 1] = ((x * 11 + y * 5) % 241) as u8;
                src_data[idx + 2] = ((x * 3 + y * 17) % 239) as u8;
            }
        }
        let frame = FrameBuffer {
            width: sw as u32,
            height: sh as u32,
            format: PixelFormat::Rgb8,
            data: src_data,
        };
        let patch = frame
            .crop(Region {
                x: 87,
                y: 53,
                width: tw as u32,
                height: th as u32,
            })
            .unwrap();
        let tmpl = ImageProcVisionEngine::prepare_template(&patch).unwrap();
        let (rx, ry, conf) = ImageProcVisionEngine::match_rgb_best(&frame, &tmpl).unwrap();
        assert_eq!((rx, ry), (87, 53));
        assert!(conf > 0.999, "conf={conf}");
    }

    #[test]
    fn templates_match_real_fixtures_and_no_false_positives() {
        let vision = ImageProcVisionEngine::new("assets/templates").unwrap();

        let assist_disabled = FrameBuffer::from_png_file("tests/fixtures/transfer_rss/assist_disabled.png").unwrap();
        let assist_enabled = FrameBuffer::from_png_file("tests/fixtures/transfer_rss/assist_enabled.png").unwrap();
        let coord_popup = FrameBuffer::from_png_file("tests/fixtures/transfer_rss/coord_popup.png").unwrap();
        let city_popup = FrameBuffer::from_png_file("tests/fixtures/transfer_rss/city_popup.png").unwrap();
        let active_march = FrameBuffer::from_png_file("tests/fixtures/transfer_rss/active_march.png").unwrap();
        let armies_modal = FrameBuffer::from_png_file("tests/fixtures/transfer_rss/armies_modal.png").unwrap();
        let armies_recalled = FrameBuffer::from_png_file("tests/fixtures/transfer_rss/armies_recalled.png").unwrap();
        let worldmap = FrameBuffer::from_png_file("tests/fixtures/transfer_rss/worldmap.png").unwrap();

        let cases = [
            (&coord_popup, "transfer_rss/coord_search_btn.png", 0.85),
            (&city_popup, "transfer_rss/assist_btn.png", 0.85),
            (&assist_disabled, "transfer_rss/assist_title.png", 0.85),
            (&active_march, "transfer_rss/army_expand_btn.png", 0.85),
            (&armies_modal, "transfer_rss/armies_title.png", 0.85),
            (&armies_modal, "transfer_rss/recall_army_btn.png", 0.85),
        ];
        for (frame, tmpl, min_conf) in cases {
            let m = vision
                .find_template(frame, tmpl, None, min_conf)
                .unwrap();
            assert!(m.is_some(), "{tmpl} did not match >= {min_conf}");
        }

        // Không có nút expand ở worldmap trống
        assert!(
            vision
                .find_template(
                    &worldmap,
                    "transfer_rss/army_expand_btn.png",
                    Some(crate::utils::constants::ARMIES_EXPAND_ROI),
                    0.78
                )
                .unwrap()
                .is_none()
        );

        // Không còn nút thu hồi sau khi đã thu hồi hết
        let recalled = vision
            .find_all_templates(&armies_recalled, "transfer_rss/recall_army_btn.png", None, 0.80)
            .unwrap();
        assert!(recalled.is_empty());

        // Kiểm tra màu cyan nút Vận chuyển
        let r_disabled = compute_cyan_ratio(
            &assist_disabled,
            crate::utils::constants::TRANSFER_TRANSPORT_BTN_ROI,
        );
        let r_enabled = compute_cyan_ratio(
            &assist_enabled,
            crate::utils::constants::TRANSFER_TRANSPORT_BTN_ROI,
        );
        assert!(
            r_disabled < crate::utils::constants::TRANSFER_BTN_CYAN_RATIO_MIN,
            "r_disabled={r_disabled}"
        );
        assert!(
            r_enabled >= crate::utils::constants::TRANSFER_BTN_CYAN_RATIO_MIN,
            "r_enabled={r_enabled}"
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_ocr_reads_fixtures() {
        let ocr = WinOcrEngine::new();
        let assist_disabled =
            FrameBuffer::from_png_file("tests/fixtures/transfer_rss/assist_disabled.png").unwrap();
        let assist_enabled =
            FrameBuffer::from_png_file("tests/fixtures/transfer_rss/assist_enabled.png").unwrap();

        let cap_dis = ocr
            .read_text_variants(
                &assist_disabled,
                Some(crate::utils::constants::TRANSFER_CAPACITY_ROI),
                Some("0123456789.,/"),
            )
            .unwrap();
        assert!(
            !cap_dis.is_empty(),
            "OCR capacity on assist_disabled should not be empty"
        );

        let cap_en = ocr
            .read_text_variants(
                &assist_enabled,
                Some(crate::utils::constants::TRANSFER_CAPACITY_ROI),
                Some("0123456789.,/"),
            )
            .unwrap();
        assert!(
            !cap_en.is_empty(),
            "OCR capacity on assist_enabled should not be empty"
        );

        let city_popup =
            FrameBuffer::from_png_file("tests/fixtures/transfer_rss/city_popup.png").unwrap();
        let top_coords = ocr
            .read_text_variants(
                &city_popup,
                Some(crate::utils::constants::WORLD_MAP_TOP_COORD_ROI),
                Some("#XY:0123456789 "),
            )
            .unwrap();
        assert!(
            top_coords
                .iter()
                .any(|r| r.text.contains("696") && r.text.contains("1021")),
            "top_coords={top_coords:?}"
        );
    }

    #[test]
    fn embedded_templates_match_disk_assets() {
        let embedded = ImageProcVisionEngine::new_with_embedded(None).unwrap();
        let disk = ImageProcVisionEngine::new("assets/templates").unwrap();
        assert_eq!(embedded.templates.len(), 27);
        assert_eq!(embedded.templates.len(), disk.templates.len());
        for key in disk.templates.keys() {
            assert!(
                embedded.templates.contains_key(key),
                "Missing embedded template: {key}"
            );
        }
    }
}
