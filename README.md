<div align="center">

<img src="assets/logo.png" width="112" height="112" alt="PicoPin Logo" />

# PicoPin

**超轻量纯 Rust Windows 截图、贴图、原生 OCR、原位覆盖翻译、双向长截图与 AI 视觉助手**

*Ultra-lightweight pure-Rust Windows screenshot, screen-pinning, native OCR, overlay translation, bidirectional long-screenshot & BYOK AI desktop tool.*

[![Release](https://img.shields.io/github/v/release/wangrui9216/PicoPin?color=0ea5e9&label=Release)](https://github.com/wangrui9216/PicoPin/releases/latest)
[![Platform](https://img.shields.io/badge/Platform-Windows%2010%20%2F%2011%20(x64)-0078D6.svg)](https://github.com/wangrui9216/PicoPin/releases/latest)
[![Size](https://img.shields.io/badge/Binary-~1.3%20MB-10b981.svg)](https://github.com/wangrui9216/PicoPin/releases/latest)
[![Idle RAM](https://img.shields.io/badge/Idle%20RAM-~1.5%20MB-10b981.svg)](https://github.com/wangrui9216/PicoPin/releases/latest)
[![License](https://img.shields.io/badge/License-MIT-slate.svg)](LICENSE)

<h3>
  <a href="https://github.com/wangrui9216/PicoPin/releases/latest">⬇️ 立即下载单文件便携版 PicoPin.exe</a>
</h3>

</div>

---

## 🚀 开箱即用 / Quick Start

无需安装环境，无需自己编译，**下载唯一一个 `PicoPin.exe` 直接双击即可使用**：

1. 前往 [**GitHub Releases**](https://github.com/wangrui9216/PicoPin/releases/latest) 下载最新的 **`PicoPin.exe`**（仅约 **1.3 MB**，单文件免安装，零第三方依赖）。
2. 建议放入一个单独文件夹（例如 `D:\Tools\PicoPin\PicoPin.exe`），**双击运行**。
   > **首次运行提示**：由于个人开源项目未购买商业代码签名证书，Windows SmartScreen 可能会提示「Windows 已保护你的电脑」，点击 **「更多信息」→「仍要运行」** 即可。
3. 运行后会静默驻留在桌面右下角**系统托盘**：
   - 按 **`F1`** 启动截屏
   - 按 **`F3`** 将剪贴板图片悬浮贴图置顶
   - 按 **`Shift + F3`** 打开历史截图回溯面板
4. **右键系统托盘图标 →「设置...」**：可按键盘直接录制修改快捷键、开启开机自启、选择翻译目标语言，以及一键填入 **DeepSeek / Gemini / OpenAI / 通义千问 / 本地 Ollama** 的 API Key（保存即实时生效）。

> **绿色便携说明**：配置文件 `picopin.toml` 与低内存历史缓存 `cache/history/` 均自动保存在 `PicoPin.exe` 同级目录下，不污染系统盘；无需使用时直接删除整个文件夹即可（如开启过开机自启，删除前先在设置中关闭）。

---

## ✨ 核心特性 / Highlights

- **🪶 极致轻量，零常驻负担**
  - 纯 Rust 编写，直调原生 Win32 / DWM / GDI / WinRT / WinHTTP，无 Electron、无 WebView2、无 Chromium。
  - 单文件仅约 **1.3 MB**，托盘静默待机私有内存约 **1.5 MB**，工作集低至 **< 0.1 MB**。
- **✂️ 高效截屏与流畅矢量标注**
  - 多显示器与 Per-Monitor V2 高 DPI 完美适配，自动识别系统风格（Win11 自动圆角 / Win10 自动直角）。
  - 窗口边界自动吸附、放大镜像素取色（HEX / RGB 实时切换）。
  - 纯 Rust 抗锯齿矢量标注：矩形、椭圆、箭头、画笔、序号、文字、**防 AI 破解纯色涂黑遮挡** / 马赛克 / 高斯模糊。
  - **画后实时微调（PixPin 风格）**：画完标注后滚动鼠标滚轮可无级调整**当前这一笔**的粗细/字号/强度，点击色块实时改色，按 `Delete` 快速删除，且不影响此前已定型的标注。
  - 保存截图默认按 `PicoPin_YYYY-MM-DD_HH-MM-SS.png` 本地时间自动命名。
- **📌 置顶贴图、离线原生 OCR 与原位覆盖翻译**
  - 贴图支持滚轮缩放、`Ctrl + 滚轮` 调透明度、双击关闭、右键另存或复制。
  - 调用 Windows 原生离线 OCR 引擎极速识字，支持鼠标自由划选或整段复制，不强行覆盖剪贴板。
  - **微信风格截图覆盖翻译**：直接复用已配置的 AI 大模型，将译文原位覆盖回原图文字区域，支持原图/译文一键切换、复制译文或另存译文图。
- **📜 双向自动长截图 + 页尾双向手动微调**
  - 支持 **↓ 向下（纵向）** 与 **→ 向右（横向）** 双向长截图。
  - 闭环自适应自动滚屏拼接，自动剔除吸顶导航栏与固定页脚重复（横向自动回退 `Shift + 滚轮`）。
  - 滚屏停止后，拖动边缘手柄可**双向无损调整页尾**：向外拖实时扩展拼接遗漏内容，向内拖按蓝框线像素级精准裁切截多部分，并通过 `WDA_EXCLUDEFROMCAPTURE` 彻底避免选区框与面板穿帮。
- **✨ BYOK 多模态 AI 视觉解析**
  - 原生 WinHTTP 流式响应，兼容任意 OpenAI 格式接口（内置 DeepSeek、Gemini、OpenAI、通义千问、本地 Ollama 一键预设）。
  - 默认关闭思考链追求极速首字输出；纯文本模型自动通过本地 OCR 桥接识图；支持多轮追问、代码/LaTeX 块快捷复制与 4K 大图自动压缩省 Token。
- **🗂️ 零常驻内存历史回溯**
  - 截图异步压缩 PNG 落盘，待机常驻内存为 0；随时回溯重新贴图、复制、OCR 或发起 AI 解析。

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

## ⚙️ 配置与隐私 / Configuration

- 推荐直接通过 **托盘右键 →「设置...」** 可视化配置，修改后自动热重载，无需重启软件。
- 如需手动编辑配置，可参考仓库中的配置模板 [picopin.example.toml](picopin.example.toml)。
- **隐私承诺**：所有截图、OCR 与历史缓存均仅在本地处理；仅在你主动点击「AI 解析」或「截图翻译」时，才会直接向你自己配置的模型接口发送请求，无任何第三方中转或遥测上报。

---

## 🗺️ Roadmap

- [x] 原生截屏、窗口吸附、取色放大镜、Win10/Win11 自适应圆角、时间戳自动命名
- [x] 纯 Rust 抗锯齿标注、画后滚轮/色块实时微调、防 AI 破解纯色涂黑遮挡
- [x] 悬浮贴图、Windows 原生离线 OCR、微信风格原位覆盖翻译
- [x] 双向自动滚屏长截图 + 页尾双向扩展/裁切微调
- [x] BYOK 流式多模态 AI 视觉解析 & 零常驻内存磁盘历史回溯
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

# 编译 LTO 优化单文件 Release（产物位于 target\release\picopin.exe）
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
