//! Detect selectable rectangles directly in the capture's native BGRA buffer.
use crate::check_cancelled;
use image::GrayImage;
use rayon::prelude::*;
use rotor_canvas::ImageRect;
use std::cmp;

/// Borrow tightly packed, top-down BGRA pixels without retaining a second frame.
pub trait CapturePixels: Send + Sync + 'static {
    fn bgra(&self) -> (&[u8], u32, u32);
}

pub fn detect_rectangles(
    image: &impl CapturePixels,
    cancelled: impl Fn() -> bool,
) -> Result<Vec<ImageRect>, String> {
    check_cancelled(&cancelled)?;
    let (bytes, original_width, original_height) = image.bgra();
    let expected = (original_width as usize)
        .checked_mul(original_height as usize)
        .and_then(|pixels| pixels.checked_mul(4));
    if original_width == 0 || original_height == 0 || expected != Some(bytes.len()) {
        return Err("Invalid capture pixel buffer".into());
    }
    let scale_factor = calculate_optimal_scale_factor(original_width, original_height);
    let gray = image_to_scaled_gray(bytes, original_width, original_height, scale_factor);
    check_cancelled(&cancelled)?;
    let edge_image = sobel_edge_mask(&gray, 10.0);
    check_cancelled(&cancelled)?;

    // Preserve outlined controls before closing can bridge adjacent borders.
    let mut rects = find_bounding_boxes(
        &edge_image,
        RegionFilter::Outline {
            scale: scale_factor,
        },
        &cancelled,
    )?;
    let morph_size = cmp::max(1, 4 / scale_factor) as u8;
    let processed_image = morphological_close(edge_image, morph_size);
    check_cancelled(&cancelled)?;

    rects.extend(find_bounding_boxes(
        &processed_image,
        RegionFilter::Content {
            min_size: 100 / scale_factor,
        },
        &cancelled,
    )?);
    rects.sort_unstable();
    rects.dedup();

    // Return physical pixel coordinates for the selection overlay.
    Ok(rects
        .into_iter()
        .map(|(x, y, w, h)| {
            let left = x * scale_factor;
            let top = y * scale_factor;
            let right = ((x + w) * scale_factor).min(original_width);
            let bottom = ((y + h) * scale_factor).min(original_height);

            ImageRect {
                x: left,
                y: top,
                width: right - left,
                height: bottom - top,
            }
        })
        .collect())
}

fn calculate_optimal_scale_factor(width: u32, height: u32) -> u32 {
    let max_dimension = width.max(height);
    match max_dimension {
        0..=1000 => 1,
        1001..=2000 => 2,
        2001..=4000 => 3,
        _ => 4,
    }
}

fn image_to_scaled_gray(
    img_data: &[u8],
    src_width: u32,
    src_height: u32,
    scale_factor: u32,
) -> GrayImage {
    let dst_width = src_width.div_ceil(scale_factor);
    let dst_height = src_height.div_ceil(scale_factor);

    let mut gray_data = vec![0u8; dst_width as usize * dst_height as usize];
    let stride = src_width as usize * 4;
    let scale = scale_factor as usize;
    gray_data
        .par_chunks_mut(dst_width as usize)
        .zip(img_data.par_chunks(stride * scale))
        .for_each(|(row, band)| {
            // Average each source tile, including partial tiles at the right and bottom.
            let rows = band.len() / stride;
            for (x, gray) in row.iter_mut().enumerate() {
                let left = x * scale * 4;
                let right = (left + scale * 4).min(stride);
                let mut sum = 0u32;
                for source in band.chunks_exact(stride) {
                    for pixel in source[left..right].chunks_exact(4) {
                        sum += u32::from(pixel[2]) * 299
                            + u32::from(pixel[1]) * 587
                            + u32::from(pixel[0]) * 114;
                    }
                }
                *gray = (sum / (1000 * (rows * ((right - left) / 4)) as u32)) as u8;
            }
        });

    GrayImage::from_raw(dst_width, dst_height, gray_data).unwrap_or_else(|| {
        log::error!("Failed to create grayscale image from resized buffer");
        GrayImage::new(dst_width, dst_height)
    })
}

/// Sobel gradient magnitude thresholded into a binary edge mask. This is not
/// Canny: there is no non-maximum suppression and no hysteresis linking, so a
/// second (high) threshold would only relabel pixels the mask already keeps.
fn sobel_edge_mask(img: &GrayImage, threshold: f32) -> GrayImage {
    let (width, height) = img.dimensions();
    let mut result = GrayImage::new(width, height);
    let img_data = img.as_raw();
    let res_data = result.as_mut();

    let threshold_sq = (threshold * threshold) as i32;
    let width_usize = width as usize;
    res_data
        .par_chunks_mut(width_usize)
        .enumerate()
        .for_each(|(y, row)| {
            if y > 0 && y < (height as usize - 1) {
                for (x, pixel) in row.iter_mut().enumerate().take(width_usize - 1).skip(1) {
                    let idx = |dx: i32, dy: i32| -> usize {
                        (y as i32 + dy) as usize * width_usize + (x as i32 + dx) as usize
                    };

                    unsafe {
                        // Sobel X
                        let gx = (*img_data.get_unchecked(idx(1, -1)) as i32
                            + 2 * *img_data.get_unchecked(idx(1, 0)) as i32
                            + *img_data.get_unchecked(idx(1, 1)) as i32)
                            - (*img_data.get_unchecked(idx(-1, -1)) as i32
                                + 2 * *img_data.get_unchecked(idx(-1, 0)) as i32
                                + *img_data.get_unchecked(idx(-1, 1)) as i32);

                        // Sobel Y
                        let gy = (*img_data.get_unchecked(idx(-1, 1)) as i32
                            + 2 * *img_data.get_unchecked(idx(0, 1)) as i32
                            + *img_data.get_unchecked(idx(1, 1)) as i32)
                            - (*img_data.get_unchecked(idx(-1, -1)) as i32
                                + 2 * *img_data.get_unchecked(idx(0, -1)) as i32
                                + *img_data.get_unchecked(idx(1, -1)) as i32);

                        let mag_sq = gx * gx + gy * gy;

                        *pixel = if mag_sq > threshold_sq { 255 } else { 0 };
                    }
                }
            }
        });

    result
}

fn morphological_close(img: GrayImage, size: u8) -> GrayImage {
    if size == 0 {
        return img;
    }
    let (width, height) = img.dimensions();

    let mut current_buf = img.into_raw();
    let mut next_buf = current_buf.clone(); // 只需要一次 clone
    let w = width as usize;
    let h = height as usize;

    let process_pass = |src: &[u8], dst: &mut [u8], is_dilate: bool| {
        dst.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            if y > 0 && y < h - 1 {
                for x in 1..w - 1 {
                    let mut val = src[y * w + x];
                    // 3x3 kernel
                    for dy in -1isize..=1 {
                        for dx in -1isize..=1 {
                            let neighbor =
                                src[(y as isize + dy) as usize * w + (x as isize + dx) as usize];
                            if is_dilate {
                                if neighbor > val {
                                    val = neighbor;
                                }
                            } else if neighbor < val {
                                val = neighbor;
                            }
                        }
                    }
                    row[x] = val;
                }
            }
        });
    };

    // Dilate loop
    for _ in 0..size {
        process_pass(&current_buf, &mut next_buf, true);
        // Swap buffers
        std::mem::swap(&mut current_buf, &mut next_buf);
    }

    // Erode loop
    for _ in 0..size {
        process_pass(&current_buf, &mut next_buf, false);
        std::mem::swap(&mut current_buf, &mut next_buf);
    }

    GrayImage::from_raw(width, height, current_buf).unwrap_or_else(|| {
        log::error!("Failed to create grayscale image from morph buffer");
        GrayImage::new(width, height)
    })
}

#[derive(Clone, Copy)]
enum RegionFilter {
    Outline { scale: u32 },
    Content { min_size: u32 },
}

fn find_bounding_boxes(
    img: &GrayImage,
    filter: RegionFilter,
    cancelled: &impl Fn() -> bool,
) -> Result<Vec<(u32, u32, u32, u32)>, String> {
    let (width, height) = img.dimensions();
    let mut visited = vec![false; width as usize * height as usize];
    let mut boxes = Vec::new();
    let mut stack = Vec::new();
    let img_data = img.as_raw();

    for y in 0..height {
        check_cancelled(cancelled)?;
        for x in 0..width {
            let idx = y as usize * width as usize + x as usize;
            if img_data[idx] > 64 && !visited[idx] {
                if let Some(rect) =
                    flood_fill_bbox(img, &mut visited, (x, y), filter, &mut stack, cancelled)?
                {
                    boxes.push(rect);
                }
            }
        }
    }

    Ok(boxes)
}

fn flood_fill_bbox(
    img: &GrayImage,
    visited: &mut [bool],
    (start_x, start_y): (u32, u32),
    filter: RegionFilter,
    stack: &mut Vec<usize>,
    cancelled: &impl Fn() -> bool,
) -> Result<Option<(u32, u32, u32, u32)>, String> {
    let (width, height) = img.dimensions();
    let img_data = img.as_raw();
    let w_usize = width as usize;
    let start_idx = start_y as usize * w_usize + start_x as usize;
    stack.push(start_idx);
    visited[start_idx] = true;

    let mut min_x = start_x;
    let mut max_x = start_x;
    let mut min_y = start_y;
    let mut max_y = start_y;
    let mut pixel_count = 0;

    while let Some(idx) = stack.pop() {
        if pixel_count % 4096 == 0 {
            check_cancelled(cancelled)?;
        }
        let x = (idx % w_usize) as u32;
        let y = (idx / w_usize) as u32;

        // 更新 Bbox
        if x < min_x {
            min_x = x;
        }
        if x > max_x {
            max_x = x;
        }
        if y < min_y {
            min_y = y;
        }
        if y > max_y {
            max_y = y;
        }
        pixel_count += 1;

        // 4-connectivity neighbor check
        // Right
        if x + 1 < width {
            let n_idx = idx + 1;
            if !visited[n_idx] && img_data[n_idx] > 64 {
                visited[n_idx] = true;
                stack.push(n_idx);
            }
        }
        // Left
        if x > 0 {
            let n_idx = idx - 1;
            if !visited[n_idx] && img_data[n_idx] > 64 {
                visited[n_idx] = true;
                stack.push(n_idx);
            }
        }
        // Down
        if y + 1 < height {
            let n_idx = idx + w_usize;
            if !visited[n_idx] && img_data[n_idx] > 64 {
                visited[n_idx] = true;
                stack.push(n_idx);
            }
        }
        // Up
        if y > 0 {
            let n_idx = idx - w_usize;
            if !visited[n_idx] && img_data[n_idx] > 64 {
                visited[n_idx] = true;
                stack.push(n_idx);
            }
        }
    }

    let w = max_x - min_x + 1;
    let h = max_y - min_y + 1;

    let keep = match filter {
        RegionFilter::Content { min_size } => {
            w >= min_size && h >= min_size && pixel_count >= min_size * min_size / 4
        }
        RegionFilter::Outline { scale } => {
            // Require a useful control size and sustained edges on all four sides.
            let long = 64u32.div_ceil(scale);
            let short = 20u32.div_ceil(scale);
            let horizontal = |y: u32| {
                (min_x..=max_x)
                    .filter(|&x| img_data[y as usize * w_usize + x as usize] != 0)
                    .count()
            };
            let vertical = |x: u32| {
                (min_y..=max_y)
                    .filter(|&y| img_data[y as usize * w_usize + x as usize] != 0)
                    .count()
            };
            w.max(h) >= long
                && w.min(h) >= short
                && [min_y, max_y]
                    .into_iter()
                    .all(|y| horizontal(y) >= (w - w / 4) as usize)
                && [min_x, max_x]
                    .into_iter()
                    .all(|x| vertical(x) >= (h - h / 4) as usize)
        }
    };
    Ok(keep.then_some((min_x, min_y, w, h)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::RgbaImage;

    struct Pixels(Vec<u8>, u32, u32);
    impl CapturePixels for Pixels {
        fn bgra(&self) -> (&[u8], u32, u32) {
            (&self.0, self.1, self.2)
        }
    }

    #[test]
    fn cancelled_detection_stops_before_pixels_and_during_connected_components() {
        struct Unreadable;
        impl CapturePixels for Unreadable {
            fn bgra(&self) -> (&[u8], u32, u32) {
                panic!("cancelled work must not read pixels")
            }
        }
        assert!(detect_rectangles(&Unreadable, || true).is_err());
        let image = GrayImage::from_pixel(256, 256, image::Luma([255]));
        let checks = std::cell::Cell::new(0);
        let result = find_bounding_boxes(&image, RegionFilter::Content { min_size: 10 }, &|| {
            checks.set(checks.get() + 1);
            checks.get() > 2
        });
        assert!(result.unwrap_err().contains("cancelled"));
        assert_eq!(checks.get(), 3);
    }

    #[test]
    fn detects_short_list_row() {
        check_outlines(400, 100, &[(20, 20, 300, 40)], 2);
    }

    #[test]
    fn three_sided_row_is_not_a_closed_outline() {
        let image = RgbaImage::from_fn(400, 100, |x, y| {
            let edge = ((y == 20 || y == 59) && (20..320).contains(&x))
                || (x == 20 && (20..60).contains(&y));
            image::Rgba(if edge { [0, 0, 0, 255] } else { [255; 4] })
        });
        assert!(
            detect_rectangles(&Pixels(image.into_raw(), 400, 100), || false)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn detects_thin_border_at_each_4k_sampling_offset() {
        for shift in 0..3 {
            check_outlines(3840, 2160, &[(100 + shift, 100 + shift, 240, 150)], 6);
        }
    }

    #[test]
    fn detects_neighboring_cards_before_their_edges_merge() {
        for gap in [10, 7, 4] {
            check_outlines(
                360,
                160,
                &[(10, 10, 160, 120), (170 + gap, 10, 160, 120)],
                2,
            );
        }
    }

    fn check_outlines(width: u32, height: u32, regions: &[(u32, u32, u32, u32)], tolerance: u32) {
        let mut image = RgbaImage::from_pixel(width, height, image::Rgba([245, 245, 245, 255]));
        let ink = image::Rgba([65, 65, 65, 255]);
        for &(x, y, w, h) in regions {
            for dx in x..x + w {
                image.put_pixel(dx, y, ink);
                image.put_pixel(dx, y + h - 1, ink);
            }
            for dy in y..y + h {
                image.put_pixel(x, dy, ink);
                image.put_pixel(x + w - 1, dy, ink);
            }
        }
        let boxes = detect_rectangles(&Pixels(image.into_raw(), width, height), || false).unwrap();
        for &(x, y, w, h) in regions {
            let hit = boxes
                .iter()
                .map(|rect| (rect.x, rect.y, rect.width, rect.height))
                .filter(|&(l, t, w2, h2)| {
                    (l..l + w2).contains(&(x + w / 2)) && (t..t + h2).contains(&(y + h / 2))
                })
                .min_by_key(|&(_, _, w2, h2)| u64::from(w2) * u64::from(h2));
            assert!(
                hit.is_some_and(|(l, t, bw, bh)| {
                    l.abs_diff(x) <= tolerance
                        && t.abs_diff(y) <= tolerance
                        && (l + bw).abs_diff(x + w) <= tolerance
                        && (t + bh).abs_diff(y + h) <= tolerance
                }),
                "expected {:?}, found {hit:?}",
                (x, y, w, h)
            );
        }
    }

    #[test]
    fn grayscale_uses_bgra_channels_and_averages_partial_edge_tiles() {
        let bgra = [90, 20, 3, 255, 13, 80, 240, 128, 255, 0, 0, 0];
        let full = image_to_scaled_gray(&bgra, 3, 1, 1);
        assert_eq!(full.as_raw(), &[22, 120, 29]);
        let half = image_to_scaled_gray(&bgra, 3, 1, 2);
        assert_eq!(half.as_raw(), &[71, 29]);
    }

    #[test]
    fn detection_rejects_empty_truncated_and_overflowing_buffers() {
        for (width, height, bytes) in [
            (0, 1, vec![]),
            (2, 1, vec![0; 4]),
            (1, 1, vec![0; 8]),
            (u32::MAX, u32::MAX, vec![]),
        ] {
            assert!(detect_rectangles(&Pixels(bytes, width, height), || { false }).is_err());
        }
    }
}
