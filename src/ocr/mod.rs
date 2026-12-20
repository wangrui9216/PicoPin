//! Platform-neutral OCR result types, CJK-aware spacing joiner, and in-place word selection logic.

use crate::geometry::Rect;

#[cfg(windows)]
pub mod windows_ocr;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OcrWordBox {
    pub text: String,
    pub line_idx: usize,
    /// Bounding box in original bitmap pixel coordinates.
    pub rect: Rect,
}

/// Visual line or paragraph block grouped from OCR word boxes, used for WeChat-style
/// in-place overlay translation so sentences translate coherently and stay aligned per column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OcrTextBlock {
    pub rect: Rect,
    pub line_height: i32,
    pub text: String,
}

#[derive(Debug, Clone, Default)]
pub struct OcrOutput {
    pub full_text: String,
    pub words: Vec<OcrWordBox>,
    #[allow(dead_code)]
    pub elapsed_ms: f64,
}

impl OcrOutput {
    pub fn from_words(words: Vec<OcrWordBox>, elapsed_ms: f64) -> Self {
        let full_text = join_word_boxes(&words);
        Self {
            full_text,
            words,
            elapsed_ms,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.words.is_empty()
    }

    /// Returns indices of words whose bounding boxes intersect `region` (in original bitmap coordinates).
    pub fn hit_words_in_rect(&self, region: Rect) -> Vec<usize> {
        self.words
            .iter()
            .enumerate()
            .filter_map(|(idx, w)| rects_intersect(w.rect, region).then_some(idx))
            .collect()
    }

    /// Returns the index of the word containing `(px, py)` in original bitmap coordinates.
    pub fn word_at(&self, px: i32, py: i32) -> Option<usize> {
        self.words.iter().position(|w| w.rect.contains(px, py))
    }

    /// Joins selected word indices in reading order with CJK-aware spacing and line breaks.
    pub fn extract_text_for_indices(&self, indices: &[usize]) -> String {
        if indices.is_empty() {
            return String::new();
        }
        let mut sorted: Vec<usize> = indices
            .iter()
            .copied()
            .filter(|&i| i < self.words.len())
            .collect();
        sorted.sort_unstable();
        sorted.dedup();
        let picked: Vec<OcrWordBox> = sorted.into_iter().map(|i| self.words[i].clone()).collect();
        join_word_boxes(&picked)
    }

    /// Groups raw OCR words into visual text blocks:
    /// 1. Splits wide horizontal gaps on the same OCR line (preserving columns / table cells / UI buttons).
    /// 2. Merges closely stacked, same-column, similar-height lines into coherent paragraph blocks.
    pub fn group_into_blocks(&self) -> Vec<OcrTextBlock> {
        if self.words.is_empty() {
            return Vec::new();
        }

        // Group words by OCR line index
        let mut by_line: Vec<(usize, Vec<&OcrWordBox>)> = Vec::new();
        for w in &self.words {
            if w.text.trim().is_empty() || w.rect.is_empty() {
                continue;
            }
            if let Some((_, list)) = by_line.iter_mut().find(|(idx, _)| *idx == w.line_idx) {
                list.push(w);
            } else {
                by_line.push((w.line_idx, vec![w]));
            }
        }

        // Split wide horizontal column gaps within each line into tight segments
        let mut segments: Vec<OcrTextBlock> = Vec::new();
        for (_, mut line_words) in by_line {
            line_words.sort_by_key(|w| w.rect.x);
            let mut seg_words: Vec<&OcrWordBox> = Vec::new();
            let mut seg_rect = Rect::default();

            for w in line_words {
                if seg_words.is_empty() {
                    seg_words.push(w);
                    seg_rect = w.rect;
                    continue;
                }
                let avg_h = ((seg_rect.height + w.rect.height) / 2).max(10);
                let gap = w.rect.x - seg_rect.right();
                let split_thresh = ((avg_h as f32) * 2.4).round().max(36.0) as i32;
                if gap > split_thresh {
                    push_segment(&mut segments, &seg_words, seg_rect);
                    seg_words.clear();
                    seg_words.push(w);
                    seg_rect = w.rect;
                } else {
                    seg_words.push(w);
                    seg_rect = union_rect(seg_rect, w.rect);
                }
            }
            if !seg_words.is_empty() {
                push_segment(&mut segments, &seg_words, seg_rect);
            }
        }

        // Sort top-to-bottom, left-to-right
        segments.sort_by_key(|s| (s.rect.y, s.rect.x));

        // Merge vertically adjacent lines belonging to the same paragraph/column
        let mut blocks: Vec<OcrTextBlock> = Vec::with_capacity(segments.len());
        for seg in segments {
            let mut merged = false;
            for blk in blocks.iter_mut().rev() {
                let vgap = seg.rect.y - blk.rect.bottom();
                let max_vgap = ((blk.line_height as f32) * 0.72).round().max(10.0) as i32;
                let min_vgap = -(blk.line_height / 3).max(4);
                if vgap < min_vgap || vgap > max_vgap {
                    continue;
                }
                let min_h = blk.line_height.min(seg.line_height);
                let max_h = blk.line_height.max(seg.line_height);
                if min_h * 10 < max_h * 7 {
                    continue;
                }
                let overlap_x =
                    (blk.rect.right().min(seg.rect.right()) - blk.rect.x.max(seg.rect.x)).max(0);
                let min_w = blk.rect.width.min(seg.rect.width).max(1);
                let left_aligned = (blk.rect.x - seg.rect.x).abs() <= (blk.line_height * 2).max(28);
                let same_column =
                    (left_aligned && overlap_x > 0) || (overlap_x * 100 >= min_w * 55);
                if !same_column {
                    continue;
                }

                blk.rect = union_rect(blk.rect, seg.rect);
                blk.line_height = ((blk.line_height + seg.line_height) / 2).max(10);
                blk.text = join_line_smart(&[blk.text.as_str(), seg.text.as_str()]);
                merged = true;
                break;
            }
            if !merged {
                blocks.push(seg);
            }
        }

        blocks.sort_by_key(|b| (b.rect.y, b.rect.x));
        blocks
    }
}

fn push_segment(out: &mut Vec<OcrTextBlock>, words: &[&OcrWordBox], rect: Rect) {
    let tokens: Vec<&str> = words.iter().map(|w| w.text.as_str()).collect();
    let text = join_line_smart(&tokens);
    if !text.trim().is_empty() && !rect.is_empty() {
        out.push(OcrTextBlock {
            rect,
            line_height: rect.height.max(10),
            text,
        });
    }
}

fn union_rect(a: Rect, b: Rect) -> Rect {
    let x1 = a.x.min(b.x);
    let y1 = a.y.min(b.y);
    let x2 = a.right().max(b.right());
    let y2 = a.bottom().max(b.bottom());
    Rect::new(x1, y1, (x2 - x1).max(1), (y2 - y1).max(1))
}

fn rects_intersect(a: Rect, b: Rect) -> bool {
    !a.is_empty()
        && !b.is_empty()
        && a.x < b.right()
        && a.right() > b.x
        && a.y < b.bottom()
        && a.bottom() > b.y
}

/// Joins word tokens into lines, suppressing redundant spaces that Windows OCR inserts between CJK characters.
pub fn join_word_boxes(words: &[OcrWordBox]) -> String {
    if words.is_empty() {
        return String::new();
    }

    let mut result = String::new();
    let mut current_line = words[0].line_idx;
    let mut line_tokens: Vec<&str> = Vec::new();

    for w in words {
        if w.line_idx != current_line {
            if !result.is_empty() {
                result.push('\n');
            }
            result.push_str(&join_line_smart(&line_tokens));
            line_tokens.clear();
            current_line = w.line_idx;
        }
        line_tokens.push(w.text.as_str());
    }

    if !line_tokens.is_empty() {
        if !result.is_empty() {
            result.push('\n');
        }
        result.push_str(&join_line_smart(&line_tokens));
    }

    result
}

/// Joins words within a single line: omits spaces when adjacent characters are CJK ideographs/punctuation,
/// while preserving single spaces between Latin/ASCII words.
pub fn join_line_smart(tokens: &[&str]) -> String {
    let mut out = String::new();
    for &tok in tokens {
        let trimmed = tok.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let (Some(prev), Some(next)) = (out.chars().last(), trimmed.chars().next())
            && needs_space_between(prev, next)
        {
            out.push(' ');
        }
        out.push_str(trimmed);
    }
    out
}

fn needs_space_between(prev: char, next: char) -> bool {
    if is_cjk(prev) || is_cjk(next) {
        return false;
    }
    // Keep normal spacing between ASCII/Latin alphanumerics or punctuation followed by word.
    !(next == ',' || next == '.' || next == ':' || next == ';' || next == ')' || next == ']')
}

fn is_cjk(c: char) -> bool {
    matches!(
        c as u32,
        0x3000..=0x303F
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFAFF
            | 0xFF00..=0xFFEF
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_chinese_without_extra_spaces_and_preserves_english() {
        assert_eq!(join_line_smart(&["你", "好", "世", "界"]), "你好世界");
        assert_eq!(
            join_line_smart(&["Hello", "Rust", "World"]),
            "Hello Rust World"
        );
        assert_eq!(
            join_line_smart(&["使", "用", "PicoPin", "截", "图"]),
            "使用PicoPin截图"
        );
    }

    #[test]
    fn hit_tests_and_extracts_selected_word_subset() {
        let out = OcrOutput::from_words(
            vec![
                OcrWordBox {
                    text: "Hello".to_string(),
                    line_idx: 0,
                    rect: Rect::new(10, 10, 40, 18),
                },
                OcrWordBox {
                    text: "World".to_string(),
                    line_idx: 0,
                    rect: Rect::new(56, 10, 45, 18),
                },
                OcrWordBox {
                    text: "第".to_string(),
                    line_idx: 1,
                    rect: Rect::new(10, 36, 16, 18),
                },
                OcrWordBox {
                    text: "二".to_string(),
                    line_idx: 1,
                    rect: Rect::new(28, 36, 16, 18),
                },
                OcrWordBox {
                    text: "行".to_string(),
                    line_idx: 1,
                    rect: Rect::new(46, 36, 16, 18),
                },
            ],
            12.0,
        );

        assert_eq!(out.full_text, "Hello World\n第二行");
        let hits = out.hit_words_in_rect(Rect::new(50, 8, 60, 40));
        assert_eq!(out.extract_text_for_indices(&hits), "World\n行");
        assert_eq!(out.word_at(15, 15), Some(0));
    }

    #[test]
    fn groups_paragraphs_and_splits_distant_columns_for_overlay_translation() {
        let out = OcrOutput::from_words(
            vec![
                // Left column: 2-line wrapped sentence
                OcrWordBox {
                    text: "Fast".to_string(),
                    line_idx: 0,
                    rect: Rect::new(10, 10, 36, 18),
                },
                OcrWordBox {
                    text: "capture".to_string(),
                    line_idx: 0,
                    rect: Rect::new(52, 10, 58, 18),
                },
                // Right column on same line_idx separated by wide gap (210px)
                OcrWordBox {
                    text: "Save".to_string(),
                    line_idx: 0,
                    rect: Rect::new(320, 10, 42, 18),
                },
                // Second line of left paragraph
                OcrWordBox {
                    text: "for".to_string(),
                    line_idx: 1,
                    rect: Rect::new(10, 34, 24, 18),
                },
                OcrWordBox {
                    text: "Windows.".to_string(),
                    line_idx: 1,
                    rect: Rect::new(40, 34, 68, 18),
                },
            ],
            8.0,
        );

        let blocks = out.group_into_blocks();
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].text, "Fast capture for Windows.");
        assert_eq!(blocks[0].rect, Rect::new(10, 10, 100, 42));
        assert_eq!(blocks[1].text, "Save");
        assert_eq!(blocks[1].rect, Rect::new(320, 10, 42, 18));
    }
}
