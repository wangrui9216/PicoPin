//! Low-memory disk-backed screenshot history stored under `<portable_dir>/cache/history/`.
//! Keeps 0 bytes of uncompressed bitmaps in RAM while idle; encodes PNGs asynchronously on a
//! short-lived worker thread and automatically prunes entries beyond `max_items`.

use crate::config::portable_dir;
use crate::geometry::Bitmap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static HISTORY_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone)]
pub struct HistoryEntry {
    pub path: PathBuf,
    pub timestamp_ms: u128,
    pub width: u32,
    pub height: u32,
    pub file_bytes: u64,
}

impl HistoryEntry {
    pub fn display_label(&self, index: usize) -> String {
        let kb = (self.file_bytes as f64 / 1024.0).max(0.1);
        let secs_ago = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis().saturating_sub(self.timestamp_ms) / 1000)
            .unwrap_or(0);
        let age = if secs_ago < 60 {
            format!("{secs_ago}秒前")
        } else if secs_ago < 3600 {
            format!("{}分钟前", secs_ago / 60)
        } else if secs_ago < 86400 {
            format!("{}小时前", secs_ago / 3600)
        } else {
            format!("{}天前", secs_ago / 86400)
        };
        format!(
            "#{:<2}  {}×{}  ({:.0} KB · {})",
            index + 1,
            self.width,
            self.height,
            kb,
            age
        )
    }
}

pub fn history_dir() -> PathBuf {
    portable_dir().join("cache").join("history")
}

/// Asynchronously encodes `bitmap` to PNG on disk and enforces `max_items` retention limit.
pub fn record_async(bitmap: Bitmap, enabled: bool, max_items: usize) {
    if !enabled || max_items == 0 {
        return;
    }
    std::thread::spawn(move || {
        let _ = save_entry_in_dir(&history_dir(), &bitmap, max_items);
        drop(bitmap);
    });
}

pub fn save_entry_in_dir(dir: &Path, bitmap: &Bitmap, max_items: usize) -> Result<PathBuf, String> {
    if max_items == 0 {
        return Err("History limit is 0".to_string());
    }
    fs::create_dir_all(dir).map_err(|e| format!("创建历史缓存目录失败: {e}"))?;
    let ts_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let seq = HISTORY_SEQ.fetch_add(1, Ordering::Relaxed) % 10_000;
    let filename = format!(
        "shot_{ts_ms:016}_{seq:04}_{}x{}.png",
        bitmap.width, bitmap.height
    );
    let tmp_path = dir.join(format!("{filename}.tmp"));
    let path = dir.join(filename);
    let png = bitmap.encode_png()?;
    fs::write(&tmp_path, png).map_err(|e| format!("写入历史 PNG 失败: {e}"))?;
    fs::rename(&tmp_path, &path).map_err(|e| {
        let _ = fs::remove_file(&tmp_path);
        format!("重命名历史 PNG 失败: {e}")
    })?;
    prune_dir(dir, max_items);
    Ok(path)
}

/// Lists history entries newest-first without decoding image pixels.
pub fn list_entries() -> Vec<HistoryEntry> {
    list_entries_in_dir(&history_dir())
}

pub fn list_entries_in_dir(dir: &Path) -> Vec<HistoryEntry> {
    let Ok(read) = fs::read_dir(dir) else {
        return Vec::new();
    };

    let mut entries = Vec::new();
    for item in read.flatten() {
        let path = item.path();
        if path.extension().and_then(|e| e.to_str()) != Some("png") {
            continue;
        }
        let Ok(meta) = item.metadata() else {
            continue;
        };
        let fname = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        let (ts_ms, width, height) = parse_history_filename(fname).unwrap_or_else(|| {
            let fallback_ts = meta
                .modified()
                .ok()
                .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis())
                .unwrap_or(0);
            (fallback_ts, 0, 0)
        });
        entries.push(HistoryEntry {
            path,
            timestamp_ms: ts_ms,
            width,
            height,
            file_bytes: meta.len(),
        });
    }

    entries.sort_by_key(|a| std::cmp::Reverse(a.timestamp_ms));
    entries
}

pub fn load_bitmap(entry: &HistoryEntry) -> Result<Bitmap, String> {
    let bytes = fs::read(&entry.path).map_err(|e| format!("读取历史图片失败: {e}"))?;
    Bitmap::decode_png(&bytes)
}

pub fn clear_all() -> usize {
    clear_dir(&history_dir())
}

pub fn clear_dir(dir: &Path) -> usize {
    let mut removed = 0;
    if let Ok(read) = fs::read_dir(dir) {
        for item in read.flatten() {
            let p = item.path();
            if p.extension().and_then(|e| e.to_str()) == Some("png") && fs::remove_file(p).is_ok() {
                removed += 1;
            }
        }
    }
    removed
}

pub fn prune_dir(dir: &Path, max_items: usize) {
    let entries = list_entries_in_dir(dir);
    for old in entries.into_iter().skip(max_items) {
        let _ = fs::remove_file(old.path);
    }
}

fn parse_history_filename(stem: &str) -> Option<(u128, u32, u32)> {
    // Supports both `shot_<ts>_<seq>_<w>x<h>` and legacy `shot_<ts>_<w>x<h>`
    let rest = stem.strip_prefix("shot_")?;
    let (ts_str, tail) = rest.split_once('_')?;
    let dims = match tail.rsplit_once('_') {
        Some((_, d)) => d,
        None => tail,
    };
    let (w_str, h_str) = dims.split_once('x')?;
    Some((
        ts_str.parse::<u128>().ok()?,
        w_str.parse::<u32>().ok()?,
        h_str.parse::<u32>().ok()?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_lists_loads_and_prunes_history_entries() {
        let tmp = std::env::temp_dir().join(format!(
            "picopin_hist_test_{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&tmp);

        let bmp = Bitmap::new(4, 3, vec![120u8; 4 * 3 * 4]).unwrap();
        for _ in 0..4 {
            save_entry_in_dir(&tmp, &bmp, 2).expect("save ok");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }

        let list = list_entries_in_dir(&tmp);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].width, 4);
        assert_eq!(list[0].height, 3);
        assert!(list[0].timestamp_ms >= list[1].timestamp_ms);

        let loaded = load_bitmap(&list[0]).expect("decode roundtrip ok");
        assert_eq!(loaded.width, 4);
        assert_eq!(loaded.height, 3);

        let removed = clear_dir(&tmp);
        assert_eq!(removed, 2);
        assert!(list_entries_in_dir(&tmp).is_empty());
        let _ = fs::remove_dir_all(&tmp);
    }
}
