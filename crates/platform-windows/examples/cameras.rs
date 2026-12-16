//! Lists the cameras and, with part of a name, reads it for a few seconds.
//! Prints only statistics: no image is saved.
use platform_windows::camera::{Camera, cameras};
use std::time::{Duration, Instant};

fn main() {
    let list = cameras();
    for camera in &list {
        println!("{} | {}", camera.name, camera.id);
    }
    let Some(wanted) = std::env::args().nth(1) else { return };
    let Some(device) = list.iter().find(|c| c.name.contains(&wanted)) else {
        return println!("not found: {wanted}");
    };
    let mut camera = match Camera::open(&device.id, 1080, 30.0) {
        Ok(camera) => camera,
        Err(e) => return println!("open failed: {e}"),
    };
    println!("open {:?} at {:.2} fps", camera.size(), camera.fps());
    let (start, mut frames, mut gaps, mut changed, mut last) = (Instant::now(), 0, 0, 0, 0u64);
    let (mut mean, mut range) = ([0u64; 3], (255u8, 0u8));
    while start.elapsed() < Duration::from_secs(6) {
        let read = camera.read(|f| {
            let (mut sum, mut n) = ([0u64; 3], 0u64);
            range = (255, 0);
            for px in f.data.chunks_exact(4).step_by(101) {
                for c in 0..3 {
                    sum[c] += u64::from(px[c]);
                    range = (range.0.min(px[c]), range.1.max(px[c]));
                }
                n += 1;
            }
            mean = sum.map(|s| s / n.max(1));
            let total = sum.iter().sum();
            changed += u32::from(total != last);
            last = total;
        });
        match read {
            Ok(true) => frames += 1,
            Ok(false) => gaps += 1,
            Err(e) => return println!("read failed after {frames} frames: {e}"),
        }
    }
    println!("{frames} frames, {gaps} gaps, {changed} different; mean BGR {mean:?}, range {range:?}");
}
