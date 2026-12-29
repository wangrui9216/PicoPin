<div align="center">

<img src="assets/logo.png" width="96" height="96" alt="PicoPin Logo" />

# PicoPin

**超轻量纯 Rust Windows 截图、贴图、原生 OCR、原位覆盖翻译、双向长截图与 AI 视觉助手**

*Ultra-lightweight pure-Rust Windows screenshot, screen-pinning, native OCR, overlay translation, bidirectional long-screenshot & BYOK AI desktop tool.*

[![Release](https://img.shields.io/github/v/release/wangrui9216/PicoPin?color=0ea5e9&label=Release)](https://github.com/wangrui9216/PicoPin/releases/latest)
[![Platform](https://img.shields.io/badge/Platform-Windows%2010%20%2F%2011%20(x64)-0078D6.svg)](https://github.com/wangrui9216/PicoPin/releases/latest)
[![Size](https://img.shields.io/badge/Binary-~1.3%20MB-10b981.svg)](https://github.com/wangrui9216/PicoPin/releases/latest)
[![Idle RAM](https://img.shields.io/badge/Idle%20RAM-~1.5%20MB-10b981.svg)](https://github.com/wangrui9216/PicoPin/releases/latest)
[![License](https://img.shields.io/badge/License-MIT-slate.svg)](LICENSE)

<h3>
  <a href="https://github.com/wangrui9216/PicoPin/releases/latest">⬇️ 立即下载单文件便携版 PicoPin.exe（免安装 · 零依赖）</a>
</h3>

<br />

<img src="docs/banner-hero.jpg" width="100%" alt="PicoPin Optical Capture Hero" />

</div>

---

## 🚀 开箱即用 / Quick Start

无需安装环境，无需自己编译，甚至**无需预装 VC++ 运行库**，下载唯一一个 `PicoPin.exe` 直接双击即可运行：

1. 前往 [**GitHub Releases**](https://github.com/wangrui9216/PicoPin/releases/latest) 下载最新的 **`PicoPin.exe`**（单文件约 **1.3 MB**，静态链接 CRT，裸机 Windows 直接可用）。
2. 建议放入一个单独文件夹（例如 `D:\Tools\PicoPin\PicoPin.exe`），**双击运行**。
   > **首次运行提示**：个人开源项目暂未购买商业代码签名证书，Windows SmartScreen 可能会提示「Windows 已保护你的电脑」，点击 **「更多信息」→「仍要运行」** 即可。
3. 运行后会静默驻留在右下角**系统托盘**：
   - 按 **`F1`** 启动截屏
   - 按 **`F3`** 将剪贴板图片悬浮贴图置顶
   - 按 **`Shift + F3`** 打开历史截图回溯面板
4. **右键系统托盘图标 →「设置...」**：支持按键盘直接录制快捷键、开启开机自启、选择翻译目标语言，以及一键填入 **DeepSeek / Gemini / OpenAI / 通义千问 / 本地 Ollama** 的 API Key（保存即热重载生效）。

> **绿色便携说明**：配置文件 `picopin.toml` 与历史缓存 `cache/history/` 均保存在 `PicoPin.exe` 同级目录下，不污染系统盘；卸载直接删文件夹即可（如开启过开机自启，删除前先在设置中关闭）。

---

## 🪶 百分之一的重量 / Built for Zero Bloat

<p align="center">
  <img src="docs/banner-scale.jpg" width="100%" alt="PicoPin 1.3 MB vs 150 MB Electron Comparison" />
</p>

- **纯 Rust + 原生 Win32 / DWM / GDI / WinRT / WinHTTP**：拒绝 Electron、WebView2 与任何重型框架。
- **极致轻巧**：单文件便携版约 **1.3 MB**（静态编译零外部 DLL 依赖），托盘静默待机私有内存仅约 **1.5 MB**，工作集低至 **< 0.1 MB**。
- **100% 本地与隐私优先**：截屏、标注、OCR 与历史回溯全部本地运行，零遥测上报；仅在你主动点击「AI 解析」或「截图翻译」时直连你自己填写的模型接口。

---

## ✨ 全套桌面视觉工作流 / Core Workflow

<p align="center">
  <img src="docs/banner-workflow.jpg" width="100%" alt="PicoPin Pin, Translate, Long Screenshot & Vision AI Showcase" />
</p>

- **✂️ 高精度截屏与矢量标注**
  - 多显示器与 Per-Monitor V2 高 DPI 自适应，自动贴合系统风格（Win11 圆角 / Win10 直角）。
  - 窗口边界自动吸附、微距像素放大镜取色（HEX / RGB 实时切换）。
  - 纯 Rust 抗锯齿矢量标注：矩形、椭圆、箭头、画笔、序号、文字、**不可逆纯色涂黑遮挡（防 AI 还原）** / 马赛克 / 高斯模糊。
  - **画后实时微调（PixPin 风格）**：画完标注后滚动鼠标滚轮可无级修改**当前这一笔**的粗细 / 字号 / 强度，点击色块实时改色，按 `Delete` 快速删除，绝不影响已定型标注。
  - 保存文件默认按 `PicoPin_YYYY-MM-DD_HH-MM-SS.png` 本地时间命名。
- **📌 悬浮贴图、离线原生 OCR 与原位覆盖翻译**
  - 置顶贴图支持滚轮缩放、`Ctrl + 滚轮` 调透明度、双击关闭、右键另存或复制。
  - 内置 Windows 原生离线 OCR 引擎极速识字，支持自由框选/整段复制，把剪贴板控制权留给用户。
  - **微信风格原位覆盖翻译**：复用已接入的大模型将译文精准覆盖回原图文字区域，支持原图/译文一键切换、复制译文或另存译文图。
- **📜 双向自动长截图 + 页尾双向微调**
  - 支持 **↓ 向下（纵向）** 与 **→ 向右（横向）** 双向闭环自适应自动滚屏拼接，自动去重吸顶导航栏与固定页脚（横向自动回退 `Shift + 滚轮`）。
  - 滚屏停止后，拖动边缘手柄可**双向无损调节页尾**：向外拖实时扩展拼接遗漏内容，向内拖按蓝框线像素级裁切截多部分，并通过 `WDA_EXCLUDEFROMCAPTURE` 彻底防止选区框与面板穿帮。
- **✨ BYOK 流式多模态 AI 解析 & 零内存历史回溯**
  - 兼容任意 OpenAI 格式接口（内置 DeepSeek、Gemini、OpenAI、通义千问、本地 Ollama 一键预设），默认关闭思考链以追求极速首字响应；纯文本模型自动通过本地 OCR 桥接识图；支持多轮追问、代码/LaTeX 块快捷复制与 4K 大图自动压缩省 Token。
  - 历史截图异步压缩 PNG 落盘，待机常驻内存为 0，随时回溯贴图、复制或二次 AI 解析。

---

## ⌨️ 默认快捷键 / Shortcuts

| 快捷键 | 功能说明 |
| --- | --- |
| `F1`（支持设置页直接按键录制修改） | 启动截屏 |
| `F3` | 将剪贴板图片悬浮贴图置顶 |
| `Shift + F3` | 打开历史截图回溯面板 |
| 截屏中 `Shift` | 切换取色格式（HEX / RGB）；画框/椭圆/箭头时按住可 1:1 或 45° 吸附 |
| 截屏中 `C` | 复制当前光标处颜色值 |
| 截屏中 `L` / `O` / `T` / `F2` / `F3` | 启动长截图 / OCR / 翻译 / AI 解析 / 贴图 |
| 截屏标注时滚轮 | 实时无级调整当前标注粗细 / 字号 / 模糊强度 |
| 截屏中 `Ctrl + Z` / `Ctrl + Y` | 撤销 / 重做标注 |
| 截屏中 `Delete` / `Backspace` | 删除刚画完的当前激活标注 |
| 贴图中双击 / `Esc` | 关闭贴图 |

---

## ⚙️ 配置说明 / Configuration

- 推荐通过 **托盘右键 →「设置...」** 可视化修改，保存后自动热重载，无需重启软件。
- 如需手动编辑配置，可参考模板文件 [picopin.example.toml](picopin.example.toml)。

---

## 🗺️ Roadmap

- [x] 原生截屏、窗口吸附、取色放大镜、Win10/Win11 自适应圆角、时间戳自动命名
- [x] 纯 Rust 抗锯齿标注、画后滚轮/色块实时微调、防 AI 破解纯色涂黑遮挡
- [x] 悬浮贴图、Windows 原生离线 OCR、微信风格原位覆盖翻译
- [x] 双向自动滚屏长截图 + 页尾双向扩展/裁切微调
- [x] BYOK 流式多模态 AI 视觉解析 & 零常驻内存磁盘历史回溯
- [x] 瑞士极简新 Logo 与 `+crt-static` 零运行库静态单文件构建
- [ ] 根据系统深浅色自动切换主题（浅色 Fluent / 深空灰）
- [ ] 零 FFmpeg 原生轻量录屏（Windows Media Foundation H.264 MP4 / 轻量 GIF）
- [ ] 应用内多通道自更新（GitHub / 国内镜像回退 + SHA-256 校验 + 单文件热替换）

---

<details>
<summary><b>🛠️ 开发者：从源码自行编译（普通用户直接下载 exe 即可，无需展开）</b></summary>

### 环境要求
- Windows 10 (1903+) / Windows 11 (x64)
- Rust (`stable-x86_64-pc-windows-msvc`, Edition 2024) + Visual Studio Build Tools (MSVC & Windows 10/11 SDK)

### 构建命令

```powershell
git clone https://github.com/wangrui9216/PicoPin.git
cd PicoPin

# 运行单元测试与代码检查
cargo test
cargo clippy --all-targets -- -D warnings

# 编译 LTO + 静态 CRT 优化单文件 Release（产物位于 target\release\picopin.exe）
cargo build --release
```

### 诊断命令

```powershell
.\PicoPin.exe --self-check   # 配置与静默内存自检
.\PicoPin.exe --bench-mem    # 全屏截屏与多贴图内存基准测试
```

</details>

---

## 📄 License

本项目基于 [MIT License](LICENSE) 开源。
