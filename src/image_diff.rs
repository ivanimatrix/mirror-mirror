//! Comparación visual de imágenes.
//!
//! Se decodifican con límites de memoria, se comparan píxel a píxel y se
//! generan vistas previas reducidas para la interfaz. La imagen completa se
//! conserva solo hasta un máximo de píxeles; por encima se devuelve un error.

use std::path::Path;

use image::imageops::FilterType;
use image::{DynamicImage, ImageReader, RgbaImage};

/// Límite de píxeles por imagen (RGBA en memoria).
pub const MAX_PIXELS: u64 = 8_000_000;
/// Límite de ancho/alto al decodificar.
const MAX_SIDE: u32 = 10_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageMeta {
    pub path: String,
    pub width: u32,
    pub height: u32,
    pub color: String,
}

pub struct ImageDiff {
    pub left: RgbaImage,
    pub right: RgbaImage,
    pub left_meta: ImageMeta,
    pub right_meta: ImageMeta,
    pub width: u32,
    pub height: u32,
    pub different_pixels: u64,
    pub total_pixels: u64,
}

/// Vistas previas listas para subir como texturas.
pub struct ImagePreview {
    pub width: u32,
    pub height: u32,
    pub left: Vec<u8>,
    pub right: Vec<u8>,
    pub diff: Vec<u8>,
}

impl ImageDiff {
    pub fn open(left: &Path, right: &Path) -> Result<Self, String> {
        let left_image = load(left)?;
        let right_image = load(right)?;
        let width = left_image.width().max(right_image.width());
        let height = left_image.height().max(right_image.height());
        let total_pixels = u64::from(width) * u64::from(height);
        if total_pixels > MAX_PIXELS {
            return Err(crate::trf!(
                "Las imágenes ocupan {} píxeles; el límite es {}. Reduce su tamaño para compararlas.",
                _0 = total_pixels,
                _1 = MAX_PIXELS
            ));
        }
        let left_meta = meta(left, &left_image);
        let right_meta = meta(right, &right_image);
        let left_rgba = left_image.to_rgba8();
        let right_rgba = right_image.to_rgba8();
        let mut different = 0u64;
        for y in 0..height {
            for x in 0..width {
                let a = left_rgba.get_pixel_checked(x, y);
                let b = right_rgba.get_pixel_checked(x, y);
                if a != b {
                    different += 1;
                }
            }
        }
        Ok(Self {
            left: left_rgba,
            right: right_rgba,
            left_meta,
            right_meta,
            width,
            height,
            different_pixels: different,
            total_pixels,
        })
    }

    pub fn difference_ratio(&self) -> f32 {
        if self.total_pixels == 0 {
            0.0
        } else {
            self.different_pixels as f32 / self.total_pixels as f32
        }
    }

    /// Genera vistas previas de como máximo `max_side` píxeles.
    pub fn preview(&self, max_side: u32) -> ImagePreview {
        let scale = (max_side as f32 / self.width.max(1) as f32)
            .min(max_side as f32 / self.height.max(1) as f32)
            .min(1.0);
        let width = ((self.width as f32 * scale).round() as u32).max(1);
        let height = ((self.height as f32 * scale).round() as u32).max(1);
        let left = sample(&self.left, width, height, scale);
        let right = sample(&self.right, width, height, scale);
        let mut diff = vec![0u8; (width * height * 4) as usize];
        for y in 0..height {
            for x in 0..width {
                let offset = ((y * width + x) * 4) as usize;
                let a = &left[offset..offset + 4];
                let b = &right[offset..offset + 4];
                let different = a != b;
                let marker = if different {
                    [230, 70, 70, 255]
                } else if a[3] == 0 && b[3] == 0 {
                    [0, 0, 0, 0]
                } else {
                    [40, 40, 40, 180]
                };
                diff[offset..offset + 4].copy_from_slice(&marker);
            }
        }
        ImagePreview {
            width,
            height,
            left,
            right,
            diff,
        }
    }
}

fn load(path: &Path) -> Result<DynamicImage, String> {
    let mut reader = ImageReader::open(path)
        .map_err(|error| crate::trf!("No se pudo abrir {}: {error}", _0 = path.display(), error = error))?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_PIXELS * 4);
    reader.limits(limits);
    let format = reader.format();
    let image = reader
        .decode()
        .map_err(|error| crate::trf!("No se pudo decodificar {}: {error}", _0 = path.display(), error = error))?;
    if u64::from(image.width()) * u64::from(image.height()) > MAX_PIXELS {
        return Err(crate::trf!(
            "{} supera el límite de {} píxeles ({}x{})",
            _0 = path.display(),
            _1 = MAX_PIXELS,
            _2 = image.width(),
            _3 = image.height()
        ));
    }
    let _ = format;
    Ok(image)
}

fn meta(path: &Path, image: &DynamicImage) -> ImageMeta {
    ImageMeta {
        path: path.display().to_string(),
        width: image.width(),
        height: image.height(),
        color: format!("{:?}", image.color()),
    }
}

fn sample(image: &RgbaImage, canvas_width: u32, canvas_height: u32, scale: f32) -> Vec<u8> {
    let width = ((image.width() as f32 * scale).round() as u32).max(1);
    let height = ((image.height() as f32 * scale).round() as u32).max(1);
    let resized = image::imageops::resize(image, width, height, FilterType::Nearest);
    let mut canvas = vec![0u8; (canvas_width * canvas_height * 4) as usize];
    for y in 0..height.min(canvas_height) {
        let source = (y * width * 4) as usize;
        let target = (y * canvas_width * 4) as usize;
        let bytes = (width.min(canvas_width) * 4) as usize;
        canvas[target..target + bytes].copy_from_slice(&resized.as_raw()[source..source + bytes]);
    }
    canvas
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};

    fn temp_image(name: &str, width: u32, height: u32, color: [u8; 4]) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!(
            "mirror-mirror-image-{}-{name}.png",
            std::process::id()
        ));
        let mut image = RgbaImage::new(width, height);
        for pixel in image.pixels_mut() {
            *pixel = Rgba(color);
        }
        image.save(&path).expect("guardar imagen");
        path
    }

    #[test]
    fn compara_pixeles_y_dimensiones() {
        let a = temp_image("a", 4, 3, [10, 20, 30, 255]);
        let b = temp_image("b", 4, 3, [10, 20, 30, 255]);
        let diff = ImageDiff::open(&a, &b).expect("iguales");
        assert_eq!(diff.different_pixels, 0);
        assert_eq!(diff.left_meta.width, 4);
        assert!(diff.difference_ratio() == 0.0);
        let preview = diff.preview(2);
        assert!(preview.width <= 2 && preview.height <= 2);

        let c = temp_image("c", 4, 3, [10, 20, 31, 255]);
        let diff = ImageDiff::open(&a, &c).expect("distintas");
        assert_eq!(diff.different_pixels, 12);
        assert!(diff.difference_ratio() > 0.99);

        let d = temp_image("d", 2, 2, [10, 20, 30, 255]);
        let diff = ImageDiff::open(&a, &d).expect("dimensiones distintas");
        assert_eq!(diff.width, 4);
        assert_eq!(diff.height, 3);
        assert!(diff.different_pixels > 0);
        let _ = std::fs::remove_file(a);
        let _ = std::fs::remove_file(b);
        let _ = std::fs::remove_file(c);
        let _ = std::fs::remove_file(d);
    }
}
