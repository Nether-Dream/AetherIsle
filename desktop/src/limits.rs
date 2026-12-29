//! ND-Astralan · 桌面与实验窗口共用页面恢复频率限制。
use std::time::{Duration, Instant};
// 连续故障最多在半分钟内重载两次，避免驱动未恢复时反复刷新窗口。
#[derive(Default)]
pub struct Reloads([Option<Instant>; 2]);

impl Reloads {
    pub fn allow(&mut self, now: Instant) -> bool {
        if let Some(first) = self.0[0] {
            if now.duration_since(first) < Duration::from_secs(30) {
                return false;
            }
        }
        self.0 = [self.0[1], Some(now)];
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repeated_failures_are_limited() {
        let mut reloads = Reloads::default();
        let start = Instant::now();
        for (seconds, allowed) in [
            (0, true),
            (5, true),
            (29, false),
            (30, true),
            (31, false),
            (35, true),
        ] {
            assert_eq!(reloads.allow(start + Duration::from_secs(seconds)), allowed);
        }
    }
}
