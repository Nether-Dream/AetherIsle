//! ND-Astralan · 离线 UI 实验。两边使用相同的文本和时间表，不读取真实档案。
mod desktop;
pub use desktop::*;
use std::{env, fs::File, io::Write, path::PathBuf, time::Instant};

pub const HISTORY: usize = 500;
pub const TICKS: usize = 100;
pub const INTERVAL_MS: u64 = 50;
pub const IDLE_MS: u64 = 4000;
pub const SAMPLE: &str = include_str!("sample.txt");

pub fn asset() -> PathBuf {
    if let Ok(exe) = env::current_exe() {
        let path = exe.with_file_name("N90-FHD.jpg");
        if path.is_file() {
            return path;
        }
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../assets/backgrounds/N90-FHD.jpg")
}

pub fn lines() -> Vec<String> {
    let samples: Vec<_> = SAMPLE.lines().collect();
    (0..HISTORY)
        .map(|i| format!("{:03}    {}", i + 1, samples[i % samples.len()]))
        .collect()
}

// 按字符分割，避免 UTF-8 中文在多字节中间被截断。
pub fn frames() -> Vec<String> {
    let text = SAMPLE.lines().take(8).collect::<String>();
    let count = text.chars().count();
    (1..=TICKS)
        .map(|i| text.chars().take(count * i / TICKS).collect())
        .collect()
}

// 只在显式基准模式下写出时间点，计时文件由外部脚本指定，绝不覆盖已有文件。
pub struct Probe {
    start: Instant,
    pub bench: bool,
    file: Option<File>,
}
impl Probe {
    pub fn start() -> Self {
        let start = Instant::now();
        let mut args = env::args_os().skip(1);
        let file = match (args.next(), args.next()) {
            (Some(flag), Some(path)) if flag == "--bench" => match File::create_new(path) {
                Ok(f) => Some(f),
                Err(e) => {
                    eprintln!("无法创建测试报告 {e}");
                    std::process::exit(2);
                }
            },
            _ => None,
        };
        Self {
            start,
            bench: file.is_some(),
            file,
        }
    }
    pub fn mark(&mut self, stage: &str) {
        if let Some(f) = &mut self.file {
            if let Err(e) = writeln!(f, "{} {}", self.start.elapsed().as_millis(), stage) {
                eprintln!("无法写入计时 {e}");
                std::process::exit(3);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fixture() {
        let rows = lines();
        assert_eq!(rows.len(), 500);
        assert!(matches!(rows.last(), Some(row) if row.starts_with("500")));
        let steps = frames();
        assert_eq!(steps.len(), 100);
        assert!(
            steps
                .windows(2)
                .all(|pair| pair[1].starts_with(&pair[0]) && pair[1] != pair[0])
        );
        assert!(
            matches!(steps.last(), Some(text) if *text==SAMPLE.lines().take(8).collect::<String>())
        );
    }
}
