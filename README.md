# PicoPin

> 超轻量纯 Rust Windows 截图、贴图、原生 OCR、原位覆盖翻译、双向自动长截图与 BYOK 多模态 AI 桌面工具。
>
> *Ultra-lightweight pure-Rust Windows desktop screenshot, screen-pinning, native OCR, overlay translation, bidirectional long-screenshot, and BYOK multimodal AI tool.*

[![Language](https://img.shields.io/badge/Rust-Edition%202024-orange.svg)](https://www.rust-lang.org/)
[![Platform](https://img.shields.io/badge/Platform-Windows%2010%20%2F%2011-0078D6.svg)](https://www.microsoft.com/windows)
[![License](https://img.shields.io/badge/License-MIT-green.svg)](LICENSE)

---

## ✨ 核心特性 / Highlights

- **极致轻量与零常驻负担**
  - 纯 Rust + 原生 Win32 / DWM / GDI / WinRT / WinHTTP，无 Electron、无 WebView2、无 Chromium。
  - 单文件便携版仅约 **1.27 MB**，托盘静默待机私有内存约 **1.5 MB**，工作集低至 **< 0.1 MB**。
  - 零写注册表（除非主动开启「开机自启」），所有配置与磁盘历史缓存在同级便携目录运行。
- **高效截屏与流畅标注**
  - 多显示器与 Per-Monitor V2 高 DPI 自适应（Win11 自动圆角 / Win10 自动直角）。
  - 窗口边界自动吸附、放大镜像素取色（HEX / RGB 一键切换）。
  - 纯 Rust 抗锯齿矢量标注：矩形、椭圆、箭头、画笔、序号、文字、防 AI 破解纯色涂黑遮挡 / 马赛克 / 高斯模糊。
  - **画后实时微调（PixPin 风格）**：画完标注后立即滚动鼠标滚轮可无级调整当前标注粗细/字号/强度，点击色块可实时改色，按 `Delete` 可直接删除，且不影响此前已定型的标注。
  - 保存文件默认采用 `PicoPin_YYYY-MM-DD_HH-MM-SS.png` 本地时间戳命名。
- **贴图（Pin）、原生 OCR 与微信风格覆盖翻译**
  - 一键将截图或剪贴板图片置顶悬浮贴图（滚轮缩放、`Ctrl+滚轮` 调透明度、双击关闭、右键另存/复制）。
  - 基于 Windows 原生 WinRT OCR 引擎的离线极速文字识别，支持自由框选/点击复制，不强行覆盖剪贴板。
  - 一键截图翻译：直接利用已接入的大模型将译文原位覆盖回原图文字区域，支持原图/译文切换、单独复制译文或另存译文图。
- **双向自动滚屏长截图 + 页尾双向手动调整**
  - 支持 **向下（纵向）** 与 **向右（横向）** 双向长截图。
  - 闭环自适应自动滚屏拼接（自动去除固定吸顶导航栏与页脚重复，横向自动回退 `Shift+Wheel`）。
  - 滚屏停止后，拖动底边/右边手柄可**双向实时无损调节页尾**：向下/向右拖实时扩展拼接遗漏内容，向上/向左拖按蓝框线像素级精准裁切多余页尾，并通过 `WDA_EXCLUDEFROMCAPTURE` 防止边框与工具栏穿帮。
- **BYOK 多模态 AI 视觉解析**
  - 原生 WinHTTP 流式输出，支持任意 OpenAI 兼容接口（内置 DeepSeek、Gemini、OpenAI、通义千问、本地 Ollama 一键预设）。
  - 默认禁用思考链以追求极速首字响应；纯文本模型自动通过本地 OCR 桥接识图；支持多轮追问、代码/LaTeX 块快捷复制与 4K 图自动等比压缩省 Token。
- **低内存磁盘历史回溯**
  - 异步压缩 PNG 落盘，常驻内存占用为 0；支持随时回溯重新贴图、复制、OCR 或再次发起 AI 解析。

---

## ⌨️ 默认快捷键 / Default Shortcuts

| 快捷键 | 功能 |
| --- | --- |
| `F1`（可在设置中直接按键录制修改） | 启动截屏 |
| `F3` | 将剪贴板图片贴图置顶 |
| `Shift + F3` | 打开截图历史面板 |
| 截屏中 `Shift` | 切换取色格式（HEX / RGB），或在绘制矩形/椭圆/箭头时启用 1:1 / 45° 吸附 |
| 截屏中 `C` | 复制光标处颜色值 |
| 截屏中 `L` / `O` / `T` / `F2` / `F3` | 启动长截图 / OCR / 翻译 / AI 解析 / 贴图 |
| 截屏标注时滚轮 | 实时无级调整当前标注粗细 / 大小 / 模糊强度 |
| 截屏中 `Ctrl + Z` / `Ctrl + Y` | 撤销 / 重做标注 |
| 贴图中双击 / `Esc` | 关闭贴图 |

---

## 📥 下载使用 / Download

直接前往 [GitHub Releases](https://github.com/wangrui9216/PicoPin/releases/latest) 下载最新的单文件便携版 `PicoPin.exe`（约 1.3 MB，无需安装，双击即用）。

> Windows SmartScreen 首次运行未签名开源程序时如弹出提示，点击「更多信息」→「仍要运行」即可。

---

## 🛠️ 从源码构建 / Build from Source

### 环境要求 / Prerequisites
- **OS**: Windows 10 (1903+) 或 Windows 11 (x64)
- **Toolchain**: Rust (`stable-x86_64-pc-windows-msvc`, Edition 2024) + Visual Studio Build Tools (MSVC & Windows 10/11 SDK)

### 快速编译 / Quick Build

```powershell
# 克隆仓库
git clone https://github.com/wangrui9216/PicoPin.git
cd PicoPin

# 运行单元测试与静态检查
cargo test
cargo clippy --all-targets -- -D warnings

# 编译 LTO 优化单文件 Release
cargo build --release
# 输出路径: target\release\picopin.exe
```

> 如果使用仓库内的离线/隔离式本地工具链目录（`.rust/`），可先执行 `. .\env.ps1` 后再运行 `.\scripts\build-release.ps1`。

### 命令行诊断参数 / CLI Diagnostics

```powershell
# 配置与静态内存自检
.\picopin.exe --self-check

# 全屏截屏与多贴图内存基准测试
.\picopin.exe --bench-mem
```

---

## ⚙️ 配置说明 / Configuration

首次运行后右键系统托盘图标 -> **「设置...」** 即可可视化配置快捷键、贴图偏好、历史缓存与 AI 接口（实时热重载）。

也可以复制 [picopin.example.toml](picopin.example.toml) 并重命名为 `picopin.toml` 放在可执行文件同级目录手动编辑。

> **隐私提示**：`picopin.toml` 已列入 `.gitignore`，请勿将包含个人 `api_key` 的配置文件提交到公开仓库。

---

## 🗺️ Roadmap

- [x] 原生截屏、窗口吸附、取色放大镜、Win10/Win11 自适应圆角
- [x] 纯 Rust 抗锯齿标注、画后滚轮/色块实时微调、防 AI 破解纯色涂黑遮挡
- [x] 悬浮贴图、Windows 原生 OCR、大模型原位覆盖翻译
- [x] 双向自动滚屏长截图 + 页尾手动拖拽补偿
- [x] BYOK 流式多模态 AI 视觉解析 & 低内存磁盘历史回溯
- [ ] 根据系统深浅色自动切换主题（浅色 Fluent / 深空灰）
- [ ] 零 FFmpeg 原生轻量录屏（Windows Media Foundation H.264 MP4 / 轻量 GIF）

---

## 📄 License

本项目采用 [MIT License](LICENSE) 开源。
