//! Portable TOML configuration anchored to the executable directory (zero C: drive AppData writes).

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

pub const DEFAULT_CONFIG_TEMPLATE: &str = include_str!("../picopin.example.toml");

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub hotkeys: HotkeysConfig,
    pub capture: CaptureConfig,
    pub pin: PinConfig,
    pub history: HistoryConfig,
    pub ai: AiConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct HotkeysConfig {
    pub capture: String,
    pub pin: String,
    pub history: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct CaptureConfig {
    pub window_snap: bool,
    pub color_format: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PinConfig {
    pub default_opacity: u8,
    pub show_border: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct HistoryConfig {
    pub enabled: bool,
    pub max_items: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AiConfig {
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    pub proxy: String,
    pub timeout_secs: u64,
    /// Maximum image long-side resolution sent to AI (0 = original resolution; default 1920 speeds up 4K uploads 2-3x).
    pub max_image_side: u32,
    /// Target language for 1-click screenshot translation (defaults to `"中文"`).
    pub translate_lang: String,
    pub presets: Vec<AiPreset>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiPreset {
    pub id: String,
    pub name: String,
    pub prompt: String,
}

impl Default for HotkeysConfig {
    fn default() -> Self {
        Self {
            capture: "F1".to_string(),
            pin: "F3".to_string(),
            history: "Shift+F3".to_string(),
        }
    }
}

impl Default for CaptureConfig {
    fn default() -> Self {
        Self {
            window_snap: true,
            color_format: "hex".to_string(),
        }
    }
}

impl Default for PinConfig {
    fn default() -> Self {
        Self {
            default_opacity: 100,
            show_border: true,
        }
    }
}

impl Default for HistoryConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_items: 30,
        }
    }
}

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            base_url: "https://generativelanguage.googleapis.com/v1beta/openai".to_string(),
            api_key: String::new(),
            model: "gemini-2.5-flash".to_string(),
            proxy: String::new(),
            timeout_secs: 60,
            max_image_side: 1920,
            translate_lang: "中文".to_string(),
            presets: default_presets(),
        }
    }
}

pub fn default_presets() -> Vec<AiPreset> {
    vec![
        AiPreset {
            id: "smart".to_string(),
            name: "智能解析".to_string(),
            prompt: "请简洁准确地分析这张截图的核心内容：如果是文字请保留结构提取，如果是代码或报错请说明原因并给出修复方案，如果是表格请转为 Markdown 表格，如果是数学公式请输出标准 LaTeX。".to_string(),
        },
        AiPreset {
            id: "latex".to_string(),
            name: "公式→LaTeX".to_string(),
            prompt: "请精准识别截图中的所有数学公式，直接输出干净标准的 LaTeX 代码（独立公式使用 $$...$$），不要多余解释。".to_string(),
        },
        AiPreset {
            id: "table".to_string(),
            name: "表格→MD".to_string(),
            prompt: "请精准识别截图中的表格结构与合并单元格，直接输出标准 Markdown 表格，不要多余说明。".to_string(),
        },
        AiPreset {
            id: "debug".to_string(),
            name: "报错诊断".to_string(),
            prompt: "请识别截图中的代码或终端报错，用中文简洁输出：1) 报错根因；2) 具体修复方案或可直接复制的修复命令。".to_string(),
        },
        AiPreset {
            id: "translate".to_string(),
            name: "中英互译".to_string(),
            prompt: "请识别截图中的文字并高质量翻译（英文译为自然流畅的中文，中文译为地道英文），尽量保留原有排版结构。".to_string(),
        },
    ]
}

/// Resolves the portable data directory (never touches C:\Users\...\AppData).
pub fn portable_dir() -> PathBuf {
    if let Ok(custom) = std::env::var("PICOPIN_HOME")
        && !custom.trim().is_empty()
    {
        return PathBuf::from(custom);
    }

    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."));

    if exe_dir.join("picopin.toml").is_file() {
        return exe_dir;
    }

    #[cfg(debug_assertions)]
    {
        if let Ok(cwd) = std::env::current_dir()
            && cwd.join("Cargo.toml").is_file()
            && exe_dir.starts_with(cwd.join("target"))
        {
            return cwd;
        }
    }

    exe_dir
}

pub fn config_path() -> PathBuf {
    portable_dir().join("picopin.toml")
}

impl AppConfig {
    pub fn load_or_init() -> (Self, PathBuf) {
        let path = config_path();
        if !path.exists() {
            let _ = atomic_write_str(&path, DEFAULT_CONFIG_TEMPLATE);
        }
        let cfg = Self::load_from_path(&path).unwrap_or_default();
        (cfg, path)
    }

    pub fn reload_from_disk() -> Self {
        let path = config_path();
        Self::load_from_path(&path).unwrap_or_default()
    }

    pub fn load_from_path(path: &Path) -> Result<Self, String> {
        let raw = fs::read_to_string(path).map_err(|e| format!("Read config failed: {e}"))?;
        Self::parse_toml(&raw)
    }

    pub fn save_to_disk(&self) -> Result<PathBuf, String> {
        let path = config_path();
        let serialized = self.to_toml_string()?;
        atomic_write_str(&path, &serialized)?;
        Ok(path)
    }

    /// Formats `AppConfig` with rich Chinese explanatory comments preserved so visual Settings saves
    /// never destroy human readability of `picopin.toml`.
    pub fn to_toml_string(&self) -> Result<String, String> {
        let presets_toml = {
            #[derive(Serialize)]
            struct PresetsWrap<'a> {
                presets: &'a [AiPreset],
            }
            #[derive(Serialize)]
            struct AiWrap<'a> {
                ai: PresetsWrap<'a>,
            }
            toml::to_string_pretty(&AiWrap {
                ai: PresetsWrap {
                    presets: &self.ai.presets,
                },
            })
            .map_err(|e| format!("序列化 AI 预设失败: {e}"))?
        };

        let q = |s: &str| toml::Value::String(s.to_string()).to_string();
        Ok(format!(
            "# PicoPin 便携配置文件（保存于程序同级目录，修改保存后可热重载生效）\n\n\
             [hotkeys]\n\
             # 支持 F1-F12 及组合键（如 \"F1\"、\"Ctrl+Shift+A\"、\"Shift+F3\"）；留空则禁用该热键\n\
             capture = {}\n\
             pin = {}\n\
             history = {}\n\n\
             [capture]\n\
             # 鼠标悬停自动吸附窗口边界\n\
             window_snap = {}\n\
             # C 键复制色值默认格式：\"hex\" 或 \"rgb\"（截屏时按 Shift 可实时切换）\n\
             color_format = {}\n\n\
             [pin]\n\
             # 贴图初始透明度（20 - 100）\n\
             default_opacity = {}\n\
             # 是否显示细边框（聚焦时高亮）\n\
             show_border = {}\n\n\
             [history]\n\
             # 低内存历史回溯：异步压缩为 PNG 写入同级 cache/history/，不占常驻内存\n\
             enabled = {}\n\
             # 最大保留历史条数（超出自动清理最旧缓存）\n\
             max_items = {}\n\n\
             [ai]\n\
             # 支持任意 OpenAI 兼容接口（云端或本地 Ollama / LM Studio）：\n\
             #   DeepSeek:  https://api.deepseek.com/v1  (模型: deepseek-flash / deepseek-reasoner)\n\
             #   Gemini:    https://generativelanguage.googleapis.com/v1beta/openai\n\
             #   OpenAI:    https://api.openai.com/v1\n\
             #   通义千问:  https://dashscope.aliyuncs.com/compatible-mode/v1\n\
             #   Ollama:    http://localhost:11434/v1\n\
             base_url = {}\n\
             api_key = {}\n\
             model = {}\n\
             # 代理地址（留空自动遵循 Windows 系统代理；本地 localhost 自动直连）\n\
             proxy = {}\n\
             timeout_secs = {}\n\
             # 上传前图片最大边长限制（默认 1920 可将 4K 大图响应提速 2-3 倍；设为 0 则传原图）\n\
             max_image_side = {}\n\
             # 截图一键翻译目标语言（默认将任意语言翻译为 \"中文\"）\n\
             translate_lang = {}\n\n\
             {}",
            q(&self.hotkeys.capture),
            q(&self.hotkeys.pin),
            q(&self.hotkeys.history),
            self.capture.window_snap,
            q(&self.capture.color_format),
            self.pin.default_opacity,
            self.pin.show_border,
            self.history.enabled,
            self.history.max_items,
            q(&self.ai.base_url),
            q(&self.ai.api_key),
            q(&self.ai.model),
            q(&self.ai.proxy),
            self.ai.timeout_secs,
            self.ai.max_image_side,
            q(&self.ai.translate_lang),
            presets_toml.trim_start_matches("[ai]\n").trim_start(),
        ))
    }

    pub fn parse_toml(raw: &str) -> Result<Self, String> {
        let mut cfg: AppConfig =
            toml::from_str(raw).map_err(|e| format!("Parse picopin.toml failed: {e}"))?;
        cfg.pin.default_opacity = cfg.pin.default_opacity.clamp(20, 100);
        cfg.history.max_items = cfg.history.max_items.min(500);
        if cfg.ai.presets.is_empty() {
            cfg.ai.presets = default_presets();
        }
        if cfg.ai.timeout_secs == 0 {
            cfg.ai.timeout_secs = 60;
        }
        if cfg.ai.translate_lang.trim().is_empty() {
            cfg.ai.translate_lang = "中文".to_string();
        }
        Ok(cfg)
    }
}

fn atomic_write_str(path: &Path, content: &str) -> Result<(), String> {
    let tmp_path = path.with_extension("toml.tmp");
    fs::write(&tmp_path, content).map_err(|e| {
        format!(
            "无法写入配置文件 {}（请确认程序所在目录非只读）: {e}",
            path.display()
        )
    })?;
    if fs::rename(&tmp_path, path).is_err() {
        let _ = fs::remove_file(path);
        fs::rename(&tmp_path, path).map_err(|e| {
            let _ = fs::remove_file(&tmp_path);
            format!("原子替换配置文件失败: {e}")
        })?;
    }
    Ok(())
}

/// Parsed platform-neutral hotkey representation (modifiers bitmask + virtual key code).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HotkeySpec {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    pub vk: u32,
}

impl HotkeySpec {
    /// Parses strings like `"F1"`, `"Ctrl+Shift+A"`, `"Alt+Q"`, `"PrintScreen"`.
    pub fn parse(spec: &str) -> Result<Self, String> {
        let mut ctrl = false;
        let mut alt = false;
        let mut shift = false;
        let mut win = false;
        let mut key_token: Option<&str> = None;

        for raw in spec.split('+') {
            let token = raw.trim();
            if token.is_empty() {
                continue;
            }
            match token.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => ctrl = true,
                "alt" => alt = true,
                "shift" => shift = true,
                "win" | "super" | "meta" => win = true,
                _ => {
                    if key_token.is_some() {
                        return Err(format!("Multiple main keys in hotkey '{spec}'"));
                    }
                    key_token = Some(token);
                }
            }
        }

        let main = key_token.ok_or_else(|| format!("Missing main key in hotkey '{spec}'"))?;
        let vk = parse_vk_code(main)
            .ok_or_else(|| format!("Unsupported key '{main}' in hotkey '{spec}'"))?;

        Ok(Self {
            ctrl,
            alt,
            shift,
            win,
            vk,
        })
    }

    /// Formats a `HotkeySpec` into a canonical compact string (e.g. `"Alt+W"`, `"Ctrl+Shift+A"`, `"F3"`).
    pub fn format_display(self) -> String {
        let mut parts: Vec<String> = Vec::with_capacity(5);
        if self.ctrl {
            parts.push("Ctrl".to_string());
        }
        if self.alt {
            parts.push("Alt".to_string());
        }
        if self.shift {
            parts.push("Shift".to_string());
        }
        if self.win {
            parts.push("Win".to_string());
        }
        if let Some(name) = vk_to_key_name(self.vk) {
            parts.push(name);
        }
        parts.join("+")
    }
}

/// Returns `true` if `vk` is a standalone modifier key (`Ctrl`, `Shift`, `Alt`, `Win`).
pub fn is_modifier_vk(vk: u32) -> bool {
    matches!(
        vk,
        0x10..=0x12 | 0xA0..=0xA5 | 0x5B | 0x5C | 0x14 | 0x90
    )
}

/// Returns `true` if registering `vk` globally without at least one modifier would interfere with
/// normal typing (e.g. bare letters, digits, Space, or punctuation).
pub fn key_requires_modifier(vk: u32) -> bool {
    !matches!(vk, 0x70..=0x87 | 0x2C | 0x2D | 0x24 | 0x23 | 0x13 | 0x91)
}

/// Converts a Win32 virtual key code into its canonical `picopin.toml` / UI key name.
pub fn vk_to_key_name(vk: u32) -> Option<String> {
    if (0x41..=0x5A).contains(&vk) || (0x30..=0x39).contains(&vk) {
        return Some((vk as u8 as char).to_string());
    }
    if (0x70..=0x87).contains(&vk) {
        return Some(format!("F{}", vk - 0x70 + 1));
    }
    let name = match vk {
        0x2C => "PrintScreen",
        0x2D => "Insert",
        0x2E => "Delete",
        0x24 => "Home",
        0x23 => "End",
        0x20 => "Space",
        0x13 => "Pause",
        0x91 => "ScrollLock",
        0xBD => "-",
        0xBB => "=",
        0xDB => "[",
        0xDD => "]",
        0xBA => ";",
        0xDE => "'",
        0xBC => ",",
        0xBE => ".",
        0xBF => "/",
        0xC0 => "`",
        0xDC => "\\",
        _ => return None,
    };
    Some(name.to_string())
}

fn parse_vk_code(token: &str) -> Option<u32> {
    let upper = token.to_ascii_uppercase();
    if upper.len() == 1 {
        let ch = upper.as_bytes()[0];
        if ch.is_ascii_uppercase() || ch.is_ascii_digit() {
            return Some(ch as u32);
        }
    }
    if let Some(num_str) = upper.strip_prefix('F')
        && let Ok(n) = num_str.parse::<u32>()
        && (1..=24).contains(&n)
    {
        return Some(0x70 + (n - 1));
    }
    match upper.as_str() {
        "PRINTSCREEN" | "PRTSC" | "SNAPSHOT" => Some(0x2C),
        "INSERT" | "INS" => Some(0x2D),
        "DELETE" | "DEL" => Some(0x2E),
        "HOME" => Some(0x24),
        "END" => Some(0x23),
        "SPACE" => Some(0x20),
        "PAUSE" => Some(0x13),
        "SCROLLLOCK" => Some(0x91),
        "-" | "MINUS" => Some(0xBD),
        "=" | "EQUAL" => Some(0xBB),
        "[" => Some(0xDB),
        "]" => Some(0xDD),
        ";" => Some(0xBA),
        "'" => Some(0xDE),
        "," => Some(0xBC),
        "." => Some(0xBE),
        "/" => Some(0xBF),
        "`" => Some(0xC0),
        "\\" => Some(0xDC),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_default_template_and_roundtrips_toml() {
        let cfg = AppConfig::parse_toml(DEFAULT_CONFIG_TEMPLATE).expect("default template valid");
        assert_eq!(cfg.hotkeys.capture, "F1");
        assert_eq!(cfg.hotkeys.pin, "F3");
        assert_eq!(cfg.hotkeys.history, "Shift+F3");
        assert!(cfg.history.enabled);
        assert_eq!(cfg.history.max_items, 30);
        assert_eq!(cfg.ai.presets.len(), 5);

        let dumped = cfg.to_toml_string().expect("serialize ok");
        assert!(dumped.contains("# PicoPin 便携配置文件"));
        assert!(dumped.contains("max_image_side = 1920"));
        assert!(dumped.contains("translate_lang = \"中文\""));
        let reparsed = AppConfig::parse_toml(&dumped).expect("reparse ok");
        assert_eq!(reparsed.ai.model, cfg.ai.model);
        assert_eq!(reparsed.ai.max_image_side, 1920);
        assert_eq!(reparsed.ai.translate_lang, "中文");
        assert_eq!(reparsed.history.max_items, 30);

        let custom = AppConfig::parse_toml(
            r#"
            [pin]
            default_opacity = 5
            [ai]
            timeout_secs = 0
            "#,
        )
        .expect("custom valid");
        assert_eq!(custom.pin.default_opacity, 20);
        assert_eq!(custom.ai.timeout_secs, 60);
        assert!(!custom.ai.presets.is_empty());
    }

    #[test]
    fn parses_hotkeys() {
        let f1 = HotkeySpec::parse("F1").expect("F1");
        assert_eq!(f1.vk, 0x70);
        assert!(!f1.ctrl && !f1.alt && !f1.shift);

        let combo = HotkeySpec::parse("Ctrl + Shift + A").expect("combo");
        assert!(combo.ctrl && combo.shift && !combo.alt);
        assert_eq!(combo.vk, b'A' as u32);
        assert_eq!(combo.format_display(), "Ctrl+Shift+A");
        assert_eq!(HotkeySpec::parse(&combo.format_display()), Ok(combo));

        let prtsc = HotkeySpec::parse("Alt+PrintScreen").expect("prtsc");
        assert!(prtsc.alt);
        assert_eq!(prtsc.vk, 0x2C);
        assert_eq!(prtsc.format_display(), "Alt+PrintScreen");

        assert!(key_requires_modifier(b'A' as u32));
        assert!(!key_requires_modifier(0x70)); // F1
        assert!(is_modifier_vk(0x11)); // VK_CONTROL

        assert!(HotkeySpec::parse("Ctrl+").is_err());
        assert!(HotkeySpec::parse("Ctrl+UnknownKey").is_err());
    }
}
