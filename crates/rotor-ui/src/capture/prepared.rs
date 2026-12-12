use gpui_kit::RenderImage;
use image::{Rgba, RgbaImage};
use std::sync::Arc;

const TILE_SIDE: u32 = 4096;

/// Each pixel is owned by exactly one render tile. The same tiles back
/// interactive drawing, mosaic sampling, OCR and full-resolution exports.
#[derive(Clone)]
pub struct PreparedImage {
    width: u32,
    height: u32,
    pub(crate) tiles: Arc<[PreparedTile]>,
}

pub(crate) struct PreparedTile {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub render: Arc<RenderImage>,
}

impl PreparedImage {
    pub fn width(&self) -> u32 {
        self.width
    }
    pub fn height(&self) -> u32 {
        self.height
    }
    pub fn single_frame(&self) -> Option<&Arc<RenderImage>> {
        match self.tiles.as_ref() {
            [tile] => Some(&tile.render),
            _ => None,
        }
    }
    pub fn retained_pixel_bytes(&self) -> usize {
        self.tiles
            .iter()
            .map(|tile| tile.render.as_bytes(0).unwrap().len())
            .sum()
    }
}

impl image::GenericImageView for PreparedImage {
    type Pixel = Rgba<u8>;
    fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }
    fn get_pixel(&self, x: u32, y: u32) -> Self::Pixel {
        assert!(x < self.width && y < self.height);
        let index = (y / TILE_SIDE) * self.width.div_ceil(TILE_SIDE) + x / TILE_SIDE;
        let tile = &self.tiles[index as usize];
        let offset = (((y - tile.y) * tile.width + x - tile.x) * 4) as usize;
        let bytes = tile.render.as_bytes(0).expect("prepared tile has a frame");
        Rgba([
            bytes[offset + 2],
            bytes[offset + 1],
            bytes[offset],
            bytes[offset + 3],
        ])
    }
}

fn convert(mut rgba: RgbaImage, cancelled: &impl Fn() -> bool) -> Result<Arc<RenderImage>, String> {
    for row in rgba.rows_mut() {
        if cancelled() {
            return Err("Image preparation cancelled".into());
        }
        for pixel in row {
            pixel.0.swap(0, 2);
        }
    }
    Ok(Arc::new(RenderImage::new(vec![image::Frame::new(rgba)])))
}

/// Icons and thumbnails are bounded by their producers and never need tiling.
pub fn prepare_preview(image: Arc<RgbaImage>) -> Result<Arc<RenderImage>, String> {
    if image.width() == 0 || image.height() == 0 || image.width().max(image.height()) > TILE_SIDE {
        return Err("Invalid preview size".into());
    }
    convert(Arc::unwrap_or_clone(image), &|| false)
}

pub fn prepare_image(image: Arc<RgbaImage>) -> Result<PreparedImage, String> {
    prepare_image_cancellable(image, || false)
}

pub fn prepare_image_cancellable(
    image: Arc<RgbaImage>,
    cancelled: impl Fn() -> bool,
) -> Result<PreparedImage, String> {
    if cancelled() {
        return Err("Image preparation cancelled".into());
    }
    let (width, height) = image.dimensions();
    if width == 0 || height == 0 {
        return Err("Image is empty".into());
    }
    let mut tiles = Vec::new();
    if width.max(height) <= TILE_SIDE {
        tiles.push(PreparedTile {
            x: 0,
            y: 0,
            width,
            height,
            render: convert(Arc::unwrap_or_clone(image), &cancelled)?,
        });
    } else {
        for y in (0..height).step_by(TILE_SIDE as usize) {
            for x in (0..width).step_by(TILE_SIDE as usize) {
                if cancelled() {
                    return Err("Image preparation cancelled".into());
                }
                let w = TILE_SIDE.min(width - x);
                let h = TILE_SIDE.min(height - y);
                // Copy contiguous rows and swap channels while each row is
                // hot. Avoid a second full-buffer pass and per-pixel cropping.
                let row_bytes = w as usize * 4;
                let mut bytes = Vec::new();
                bytes
                    .try_reserve_exact(row_bytes * h as usize)
                    .map_err(|_| "Cannot allocate display tile")?;
                for row in y..y + h {
                    if cancelled() {
                        return Err("Image preparation cancelled".into());
                    }
                    let offset = (row as usize * width as usize + x as usize) * 4;
                    let start = bytes.len();
                    bytes.extend_from_slice(&image.as_raw()[offset..offset + row_bytes]);
                    for pixel in bytes[start..].chunks_exact_mut(4) {
                        pixel.swap(0, 2);
                    }
                }
                let bgra = RgbaImage::from_raw(w, h, bytes).ok_or("Invalid display tile")?;
                tiles.push(PreparedTile {
                    x,
                    y,
                    width: w,
                    height: h,
                    render: Arc::new(RenderImage::new(vec![image::Frame::new(bgra)])),
                });
            }
        }
    }
    Ok(PreparedImage {
        width,
        height,
        tiles: tiles.into(),
    })
}
