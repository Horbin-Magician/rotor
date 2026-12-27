<p align="center"><img width="100" src="../assets/icons/icon.png" alt="Rotor logo"></p>

# Rotor

使用 Rust、GPUI 和 gpui-component 构建的原生桌面工具箱。

[English](../README.md) · [验收状态](validation-status.md) · [打包与恢复](../native/README.md)

## 功能

- 文件索引搜索、键盘导航、目录排除及 Windows 管理员打开。
- 多屏截图、贴图、裁剪缩放、画笔/矩形/箭头/文字标注、PNG 与剪贴板导出。
- 选区录屏，支持系统声音、麦克风和双路混音，可导出 MP4 视频或无声 GIF 动图。
- 使用内置 ONNX 模型的本地中英文 OCR；文字标注使用系统字体。
- 输入及划词翻译，支持 Google 与 AI 翻译；全局 AI 服务商设置支持 DeepSeek、OpenAI、Claude 和自定义服务。
- 快捷操作、快捷键录制、设置自动保存、中英文及浅色/深色主题。
- 原生托盘、单实例、自启动与更新签名校验。

如果之前使用独立的 DeepSeek 或自定义 URL 翻译引擎，请在「设置 → 翻译」中重新选择 Google 或 AI 翻译。使用 AI 翻译时，请在「设置 → AI」中配置服务商。旧字段会保留在配置文件中，旧密钥不再生效。

## 当前平台状态

本项目只支持 Windows 和 macOS，不支持 Linux 或其他操作系统。
显示器枚举、屏幕采集和窗口几何信息统一使用 `rotor-platform` 的原生接口。

发布草稿默认准备 Windows x64 与 macOS arm64（最低 macOS 15.0）双平台。
已执行的检查、安装结果及待完成的人工验收分别记录在[验收状态](validation-status.md)。
CI 矩阵中的平台配置不能作为该平台实际验收通过的依据。

Rotor 保持统一的产品名称和不含版本号的 `rotor` 标识，正式资料目录仍为 `.rotor`，不提供 2.x 导入或覆盖升级。
开发版和正式版均从 GitHub 最新发布版本的 `native-update.json` 检查更新。

使用合成资料拍摄的[原生界面截图](screenshots/README.md)展示了当前搜索、截图标注、翻译和设置界面。

## 代码结构

[`rotor-ui`](../crates/rotor-ui/src) 处理输入和绘制，向 [`rotor-runtime`](../crates/rotor-runtime/src/services.rs) 提交任务。工作线程通过 `RuntimeEvent` 返回结果。[`rotor-desktop`](../crates/rotor-desktop/src/dispatch.rs) 管理窗口，按请求和窗口身份分发事件，丢弃过期结果。

| 工作流 | 职责分工 |
| --- | --- |
| 设置 | 运行时按顺序提交修改，`rotor-common` 原子写入 TOML。写入成功后才发布共享配置快照。 |
| 截图与贴图 | `rotor-platform` 调用系统接口，`rotor-screenshot` 负责抓屏任务、区域检测、OCR、录制和贴图存储，`rotor-canvas` 负责标注与合成。 |
| 搜索、翻译、更新 | `rotor-searcher` 管理索引与分页，`rotor-translator` 处理翻译与对话，`rotor-updater` 验证更新并交给系统安装。 |

## 开发

Windows 需要 `rust-toolchain.toml` 指定的 Rust、MSVC C++ Build Tools 和 Windows SDK；打包需要 NSIS 3.11。原生构建不需要 Node.js、Yarn、浏览器运行时或前端构建命令。

macOS 需要 Apple Silicon Mac、macOS 15.0 或更新版本以及 Xcode Command Line Tools（`xcode-select --install`）。使用相同的 Cargo 命令；`.app` 和 `.dmg` 构建见[打包说明](../native/README.md)。截图需要系统“屏幕与系统音频录制”权限，划词翻译需要“辅助功能”权限。请给实际运行的应用授权，终端开发运行与打包后的应用可能需要分别授权。

```powershell
cargo run -p rotor-desktop -- --no-elevate --data-dir target/dev-profile
cargo fmt --all -- --check
cargo check --workspace --locked
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
```

应用和共享库位于 `crates/`，模型与图标位于 `assets/`。`xtask/` 管理版本、暂存、打包与签名，`native/` 保存分发配方。

开发身份默认使用 `.rotor-dev`。正式身份使用 `.rotor`，通过 `production` feature 启用。可用 `--data-dir` 或 `ROTOR_DATA_DIR` 指定资料目录。

## 录屏

按截图快捷键后按 **R**，框选区域即可开始录屏。框选前，点击「系统声音」或「麦克风」，也可以按 **S** 或 **M** 独立切换。两路默认关闭，之后会记住上次选择。选区只限制画面，系统声音可能包含其他应用和通知。双路录制时建议戴耳机，以免麦克风重复录入外放声音。

- 录制工具栏显示两路开关和音量指示。点击工具栏让它获得焦点后，按 **空格** 暂停或继续，按 **Enter** 停止。暂停期间设备保持连接，音频样本会被丢弃。
- 按系统提示授予屏幕与系统音频录制权限、麦克风权限。某一路采集失败时，画面和另一路继续录制。检查权限和默认设备后，点击带感叹号的音源按钮重试。
- 保存 MP4 前，每一路可在 0% 到 100% 之间调节。两路声音会合成为一条立体声 AAC 音轨。全部调为 0% 可导出无声视频。关闭录屏面板前可以修改音量、再次导出。

运行 `python3 scripts/test-record-audio.py`（Windows 使用 `python`）可用合成素材检查音画同步，无需访问屏幕和麦克风。只有这项可选的解码检查需要 `ffmpeg` 和 `ffprobe`。

## 快捷键

在设置中点击快捷键即可录制，按 `Esc` 取消。

- 按下一组组合键后等 1.2 秒即可保存。要录制两组连续按键，请在这段时间内按下第二组，例如先按 `Ctrl+K`，再按 `Ctrl+S`。
- 单独使用修饰键时，请在按下后 300 毫秒内松开。要录制双击，请在 400 毫秒内再次轻按同一修饰键。
- 停用内置快捷键会保留已设按键，重新启用时会再次检查冲突。点击 **…** 菜单可清除绑定、恢复默认值，或为贴图操作绑定 `Esc`。清除快捷操作的按键会同时停用该操作。
- Windows 下可直接录制 `PrintScreen`，也可从全局快捷键菜单中选择。系统或其他应用可能已占用此键。

快捷操作与全局快捷键共用一组绑定，贴图快捷键单独管理。同一组内已启用的快捷键不能重复，也不能用作另一快捷键的第一步。单独轻按或双击同一个修饰键只能分配给其中一组，避免同时触发两个操作。

Rotor 仅在需要时检测全局修饰键的按下和松开，不记录输入的文字。轻按时间过短可能无法识别，Windows 下移动鼠标也可能中断轻按。

全局连续快捷键只在按下第一组后短暂占用第二组。按 `Esc` 可取消等待。在 Windows 上，其他应用收到的普通按键未必能打断等待。

设置中显示的是实际按键。开发版仅在全局快捷键的第一组组合键上增加 Alt（macOS 为 Option），单独轻按或双击修饰键不变。启动时传入 `--production-shortcuts` 可直接使用已保存的按键，资料目录保持不变。

| 操作 | 保存的 Windows 快捷键 | 开发模式实际快捷键 |
|---|---|---|
| 文件搜索 | Ctrl+Shift+F | Ctrl+Alt+Shift+F |
| 截图 | Ctrl+Shift+S | Ctrl+Alt+Shift+S |
| 划词翻译 | Ctrl+Shift+D | Ctrl+Alt+Shift+D |
| 输入翻译 | Ctrl+Shift+W | Ctrl+Alt+Shift+W |

在 macOS 上，上述操作的默认快捷键依次为 Cmd+Shift+F/S/D/W。划词复制使用 Cmd+C。

开发模式下按 Ctrl+Alt+Shift+G 打开设置。贴图默认使用 S 保存、Enter 复制、H 隐藏、Esc 关闭。文字编辑时单独处理确认和取消。

## 原生打包

```powershell
cargo run -p xtask -- build
cargo run -p xtask -- stage target/native-stage
cargo run -p xtask -- verify target/native-stage
$env:NSIS_MAKENSIS = 'C:/Program Files (x86)/NSIS/makensis.exe'
cargo run -p xtask -- package target/native-stage target/native-package
```

暂存和包目录必须是新目录。正式身份需同时给 build 和 stage 传入 `--production`。签名、原生更新恢复及静默安装检查见[分发说明](../native/README.md)。

版本以根 `Cargo.toml` 为准。运行 `cargo run -p xtask -- version` 查看当前版本。发布前先提交 `doc/releases/<版本号>.md`，再按[发布操作说明](../native/release-operations.md)运行 `scripts/bump-version.py`。默认操作会提交、打标签并推送。用 `--dry-run` 预览，或用 `--no-push` 仅在本地执行。

## 贡献与许可证

共享业务 crate 不引入 GPUI、Tauri 或 WebView 依赖。测试使用独立合成资料，失败与回退时保留用户数据。

项目采用 [MIT License](../LICENSE)。文字标注使用系统已安装的字体。
