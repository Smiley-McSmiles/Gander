use crate::config::MotionMask;
use anyhow::{bail, Context, Result};
use chrono::{DateTime, Datelike, Local, Timelike};
use image::{imageops, GrayImage, ImageFormat};

#[derive(Debug, Clone, PartialEq)]
pub struct GrayFrame {
    pub width: usize,
    pub height: usize,
    pub data: Vec<f32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MotionResult {
    pub changed_ratio: f64,
    pub mean_diff: f64,
    pub brightness_delta: f64,
    pub triggered: bool,
    pub reason: String,
}

pub fn prepare_frame_from_jpeg(
    jpeg_bytes: &[u8],
    width: u32,
    height: u32,
    blur_radius: f32,
) -> Result<GrayFrame> {
    if jpeg_bytes.is_empty() {
        bail!("Empty JPEG payload");
    }
    let img = image::load_from_memory_with_format(jpeg_bytes, ImageFormat::Jpeg)
        .context("Failed to decode JPEG frame")?;
    let mut gray = img.to_luma8();
    if gray.width() != width || gray.height() != height {
        gray = imageops::resize(&gray, width, height, imageops::FilterType::Triangle);
    }
    if blur_radius > 0.0 {
        gray = imageops::blur(&gray, blur_radius);
    }
    let data = gray.into_raw().into_iter().map(|b| b as f32).collect();
    Ok(GrayFrame {
        width: width as usize,
        height: height as usize,
        data,
    })
}

pub fn prepare_frame_from_raw_gray(
    raw_bytes: &[u8],
    width: u32,
    height: u32,
    blur_radius: f32,
) -> Result<GrayFrame> {
    let expected = (width as usize) * (height as usize);
    if raw_bytes.len() != expected {
        bail!(
            "Expected {} raw gray bytes ({}x{}), got {}",
            expected,
            width,
            height,
            raw_bytes.len()
        );
    }
    let data: Vec<f32> = if blur_radius > 0.0 {
        let img = GrayImage::from_raw(width, height, raw_bytes.to_vec())
            .context("Failed to construct GrayImage from raw bytes")?;
        let blurred = imageops::blur(&img, blur_radius);
        blurred.into_raw().into_iter().map(|b| b as f32).collect()
    } else {
        raw_bytes.iter().map(|&b| b as f32).collect()
    };
    Ok(GrayFrame {
        width: width as usize,
        height: height as usize,
        data,
    })
}

pub fn build_inclusion_mask(
    height: usize,
    width: usize,
    masks: &[MotionMask],
) -> Option<Vec<bool>> {
    if masks.is_empty() {
        return None;
    }
    let mut inc = vec![true; width * height];
    for mask in masks {
        let m = mask.normalized();
        let x1 = ((m.x1 * width as f64).round() as usize).min(width);
        let x2 = ((m.x2 * width as f64).round() as usize).min(width);
        let y1 = ((m.y1 * height as f64).round() as usize).min(height);
        let y2 = ((m.y2 * height as f64).round() as usize).min(height);
        if x2 > x1 && y2 > y1 {
            for y in y1..y2 {
                let row_start = y * width;
                for x in x1..x2 {
                    inc[row_start + x] = false;
                }
            }
        }
    }
    Some(inc)
}

pub fn compare_frames(
    prev: &GrayFrame,
    curr: &GrayFrame,
    pixel_threshold: f64,
    area_threshold: f64,
    brightness_jump_threshold: f64,
    masks: &[MotionMask],
) -> Result<MotionResult> {
    if prev.width != curr.width || prev.height != curr.height {
        bail!(
            "Frame shape mismatch: ({}, {}) vs ({}, {})",
            prev.height,
            prev.width,
            curr.height,
            curr.width
        );
    }
    if prev.data.len() != curr.data.len() || prev.data.len() != prev.width * prev.height {
        bail!("Invalid frame buffer length");
    }

    let inc = build_inclusion_mask(prev.height, prev.width, masks);

    let mut prev_sum = 0.0f64;
    let mut curr_sum = 0.0f64;
    let mut count = 0usize;

    match inc.as_deref() {
        Some(mask) => {
            for (i, &included) in mask.iter().enumerate() {
                if included {
                    prev_sum += prev.data[i] as f64;
                    curr_sum += curr.data[i] as f64;
                    count += 1;
                }
            }
        }
        None => {
            count = prev.data.len();
            for i in 0..count {
                prev_sum += prev.data[i] as f64;
                curr_sum += curr.data[i] as f64;
            }
        }
    }

    if count == 0 {
        return Ok(MotionResult {
            changed_ratio: 0.0,
            mean_diff: 0.0,
            brightness_delta: 0.0,
            triggered: false,
            reason: "masked_all".to_string(),
        });
    }

    let prev_mean = prev_sum / count as f64;
    let curr_mean = curr_sum / count as f64;
    let brightness_delta = (curr_mean - prev_mean).abs();

    let mut changed = 0usize;
    let mut diff_sum = 0.0f64;

    match inc.as_deref() {
        Some(mask) => {
            for (i, &included) in mask.iter().enumerate() {
                if included {
                    let d = ((curr.data[i] as f64 - curr_mean) - (prev.data[i] as f64 - prev_mean))
                        .abs();
                    diff_sum += d;
                    if d > pixel_threshold {
                        changed += 1;
                    }
                }
            }
        }
        None => {
            for i in 0..count {
                let d =
                    ((curr.data[i] as f64 - curr_mean) - (prev.data[i] as f64 - prev_mean)).abs();
                diff_sum += d;
                if d > pixel_threshold {
                    changed += 1;
                }
            }
        }
    }

    let changed_ratio = changed as f64 / count as f64;
    let mean_diff = diff_sum / count as f64;

    if changed_ratio >= area_threshold {
        return Ok(MotionResult {
            changed_ratio,
            mean_diff,
            brightness_delta,
            triggered: true,
            reason: "area".to_string(),
        });
    }
    if brightness_jump_threshold > 0.0 && brightness_delta >= brightness_jump_threshold {
        return Ok(MotionResult {
            changed_ratio,
            mean_diff,
            brightness_delta,
            triggered: true,
            reason: "brightness_jump".to_string(),
        });
    }

    Ok(MotionResult {
        changed_ratio,
        mean_diff,
        brightness_delta,
        triggered: false,
        reason: "none".to_string(),
    })
}

pub fn is_schedule_armed(
    schedule_enabled: bool,
    grid: &[String],
    now: Option<DateTime<Local>>,
) -> bool {
    if !schedule_enabled || grid.len() != 7 {
        return true;
    }
    let dt = now.unwrap_or_else(Local::now);
    let weekday = dt.weekday().num_days_from_monday() as usize;
    let hour = dt.hour() as usize;
    let row = &grid[weekday];
    row.as_bytes()
        .get(hour)
        .map(|&b| b == b'1')
        .unwrap_or(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use image::codecs::jpeg::JpegEncoder;

    #[test]
    fn test_identical_and_exposure_shifted_frames_no_motion() {
        let raw_a = vec![100u8; 40 * 30];
        let raw_b = vec![115u8; 40 * 30]; // +15 uniform exposure shift (< 45 jump threshold)
        let fa = prepare_frame_from_raw_gray(&raw_a, 40, 30, 0.0).unwrap();
        let fb = prepare_frame_from_raw_gray(&raw_b, 40, 30, 0.0).unwrap();
        let res = compare_frames(&fa, &fb, 12.0, 0.01, 45.0, &[]).unwrap();
        assert!(!res.triggered);
        assert_eq!(res.reason, "none");
        assert!((res.brightness_delta - 15.0).abs() < 1e-6);
        assert_eq!(res.changed_ratio, 0.0);
    }

    #[test]
    fn test_localized_motion_and_exclusion_mask() {
        let raw_a = vec![50u8; 100 * 100];
        let mut raw_b = vec![50u8; 100 * 100];
        // Change a 20x20 block in top-left (0.0..0.2, 0.0..0.2)
        for y in 0..20 {
            for x in 0..20 {
                raw_b[y * 100 + x] = 200;
            }
        }
        let fa = prepare_frame_from_raw_gray(&raw_a, 100, 100, 0.0).unwrap();
        let fb = prepare_frame_from_raw_gray(&raw_b, 100, 100, 0.0).unwrap();

        let res = compare_frames(&fa, &fb, 12.0, 0.01, 45.0, &[]).unwrap();
        assert!(res.triggered);
        assert_eq!(res.reason, "area");

        // Mask out top-left quadrant -> no motion
        let mask = MotionMask {
            x1: 0.0,
            y1: 0.0,
            x2: 0.25,
            y2: 0.25,
            label: "Exclude".to_string(),
        };
        let res_masked = compare_frames(&fa, &fb, 12.0, 0.01, 45.0, &[mask]).unwrap();
        assert!(!res_masked.triggered);
        assert_eq!(res_masked.reason, "none");
    }

    #[test]
    fn test_brightness_jump_and_masked_all() {
        let fa = prepare_frame_from_raw_gray(&vec![20u8; 20 * 20], 20, 20, 0.0).unwrap();
        let fb = prepare_frame_from_raw_gray(&vec![120u8; 20 * 20], 20, 20, 0.0).unwrap();
        let res = compare_frames(&fa, &fb, 12.0, 0.01, 45.0, &[]).unwrap();
        assert!(res.triggered);
        assert_eq!(res.reason, "brightness_jump");

        let full_mask = MotionMask {
            x1: 0.0,
            y1: 0.0,
            x2: 1.0,
            y2: 1.0,
            label: "All".to_string(),
        };
        let res_all = compare_frames(&fa, &fb, 12.0, 0.01, 45.0, &[full_mask]).unwrap();
        assert!(!res_all.triggered);
        assert_eq!(res_all.reason, "masked_all");
    }

    #[test]
    fn test_prepare_frame_from_jpeg() {
        let img = GrayImage::from_pixel(64, 48, image::Luma([128u8]));
        let mut buf = Vec::new();
        JpegEncoder::new(&mut buf)
            .encode_image(&image::DynamicImage::ImageLuma8(img))
            .unwrap();
        let frame = prepare_frame_from_jpeg(&buf, 32, 24, 1.5).unwrap();
        assert_eq!(frame.width, 32);
        assert_eq!(frame.height, 24);
        assert_eq!(frame.data.len(), 32 * 24);
    }

    #[test]
    fn test_is_schedule_armed() {
        let mut grid = vec!["1".repeat(24); 7];
        // Monday hour 03 = disarmed ('0')
        grid[0] = "111011111111111111111111".to_string();
        // 2026-12-21 is a Monday
        let mon_03 = Local.with_ymd_and_hms(2026, 12, 21, 3, 15, 0).unwrap();
        let mon_04 = Local.with_ymd_and_hms(2026, 12, 21, 4, 15, 0).unwrap();
        assert!(!is_schedule_armed(true, &grid, Some(mon_03)));
        assert!(is_schedule_armed(true, &grid, Some(mon_04)));
        assert!(is_schedule_armed(false, &grid, Some(mon_03)));
    }
}
