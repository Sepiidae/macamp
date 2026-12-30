//! Reduce motion and flashing: a temporal low-pass over the visualizer's frames.
//!
//! Each pixel moves toward the new frame with a time constant of `TAU` seconds, so sudden
//! brightness changes are spread out: a full black/white flash repeating 3 times a second comes
//! out as a swing of about a sixth of full brightness (WCAG 2.3.1 asks for no more than 3
//! flashes per second).

const TAU: f32 = 0.5;

#[derive(Default)]
pub struct FlashLimiter {
    acc: Vec<f32>,
}

impl FlashLimiter {
    pub fn reset(&mut self) {
        self.acc.clear();
    }

    /// Smooth `rgba` in place; `dt` is the time since the previous frame.
    pub fn process(&mut self, rgba: &mut [u8], dt: f32) {
        if self.acc.len() != rgba.len() {
            self.acc = rgba.iter().map(|&b| b as f32).collect();
            return;
        }
        let k = 1.0 - (-dt.clamp(0.0, 0.25) / TAU).exp();
        for (a, b) in self.acc.iter_mut().zip(rgba.iter_mut()) {
            *a += (*b as f32 - *a) * k;
            *b = *a as u8;
        }
    }
}

/// The analysis the visualizer reacts to, toned down: no beat pulses, gentler energy swings.
pub fn soften(a: &super::Analysis) -> super::Analysis {
    let mut a = a.clone();
    a.beat = false;
    a.beat_pulse = 0.0;
    let calm = |x: f32| 1.0 + (x - 1.0) * 0.35;
    a.bass = calm(a.bass);
    a.mid = calm(a.mid);
    a.treb = calm(a.treb);
    a
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_hertz_flash_is_attenuated() {
        // alternate black / white frames every 1/6 s (3 full flashes per second) at 60 fps
        let mut f = FlashLimiter::default();
        let mut peak_to_peak = (255.0f32, 0.0f32);
        for frame in 0..600 {
            let white = (frame / 10) % 2 == 0;
            let mut px = vec![if white { 255u8 } else { 0 }; 4];
            f.process(&mut px, 1.0 / 60.0);
            if frame > 300 {
                peak_to_peak.0 = peak_to_peak.0.min(px[0] as f32);
                peak_to_peak.1 = peak_to_peak.1.max(px[0] as f32);
            }
        }
        let swing = (peak_to_peak.1 - peak_to_peak.0) / 255.0;
        assert!(swing < 0.2, "swing {swing}");
    }

    #[test]
    fn steady_image_is_unchanged() {
        let mut f = FlashLimiter::default();
        for _ in 0..10 {
            let mut px = vec![120u8, 30, 200, 255];
            f.process(&mut px, 1.0 / 60.0);
            assert_eq!(px, vec![120, 30, 200, 255]);
        }
    }
}
