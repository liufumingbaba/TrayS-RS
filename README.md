# TrayS-RS

[![License: MITNC-1.0](https://img.shields.io/badge/License-MIT%20%2B%20NO%20CLAUDE%20(MITNC--1.0)-crimson.svg)](LICENSE)

用 **Rust** 重构的现代化 Windows 任务栏美化与硬件监视工具（参考原版 [TrayS](https://github.com/cgbsmy/TrayS)），彻底解决原版 C++ 版本中 `IAccessible` COM 代理泄漏导致的任务栏卡顿、旧版 `WinRing0` 驱动冲突以及新显卡（如 AMD RDNA 4）温度读取失效等问题。

## 主要特性

- **单文件绿色运行**：无任何第三方运行时 DLL 依赖（仅依赖 Windows 系统自带 DLL），图标与 PawnIO 模块均已静态内嵌。
- **任务栏嵌入式 / 悬浮胶囊监视器**：动态测量列宽自动伸缩，支持实时网速（上传/下载）、CPU 占用、内存占用、CPU 温度、GPU 温度、磁盘读写。
- **交互式悬浮详情弹窗**：鼠标悬停显示真圆角深色卡片，含进度条、Top 5 CPU/内存进程（点击打开任务管理器/资源监视器，`✕` 直接结束进程）、各盘符剩余空间、底部快捷操作栏。
- **任务栏样式定制**：支持透明 / 玻璃（Blur）/ 亚克力（Acrylic）效果（常规与窗口最大化独立配置），以及任务栏图标居中 / 右侧对齐（RAII 零泄漏）。
- **现代化设置界面**：基于 `eframe (wgpu)` 构建，支持深色/浅色主题，配置保存后通过 IPC 实时热重载生效。

## 绿色版使用说明

- 直接双击 `TrayS-RS.exe` 即可启动后台常驻监视并显示托盘图标。
- 命令行参数：
  - `--daemon`：后台监视守护模式（默认）
  - `--settings`：打开设置窗口
  - `--test-sensors`：命令行快速测试 CPU / GPU 传感器读数
- 配置文件路径：`%APPDATA%\TrayS-RS\config.toml`
- 日志文件路径：`%LOCALAPPDATA%\TrayS-RS\trays.log`
- **CPU 温度依赖**：使用微软 WHQL 签名的 [PawnIO](https://pawnio.eu/) 驱动（`winget install namazso.PawnIO`），打开 `\\.\PawnIO` 需要管理员权限（建议配置最高权限的计划任务实现无 UAC 开机自启）。未安装 PawnIO 时程序不会报错，仅 CPU 温度显示 `--`。

## 代码结构

```text
trays-rs/
├── Cargo.toml
├── Cargo.lock
├── build.rs                 # 通过 windres 将 assets/trays.ico 嵌入 exe 资源 ID 1
├── assets/
│   ├── trays.ico            # 多尺寸应用图标 (16~256px)
│   ├── app.rc               # Windows 资源脚本
│   ├── AMDFamily17.bin      # PawnIO 签名模块 (AMD Zen 1~5 SMN)
│   └── IntelMSR.bin         # PawnIO 签名模块 (Intel Core / Xeon MSR)
├── dist/
│   ├── TrayS-RS.exe         # 单文件绿色版 (AMD + Intel 双平台通用)
│   └── TrayS-RS-src.zip     # 源码归档包
└── src/
    ├── main.rs              # 入口、DPI 感知、单实例互斥、日志与 Panic Hook
    ├── config.rs            # TOML 配置持久化与自启项管理
    ├── monitor.rs           # 1Hz 后台采样线程 (CPU/内存/网络/磁盘/进程/温控汇总)
    ├── pawnio.rs            # PawnIO FFI 封装 (CPUID 自动识别 AMD SMN / Intel MSR)
    ├── adlx.rs              # AMD ADLX 原生 C vtable FFI (AMD GPU 温度/热点/功耗/显存/占用)
    ├── gpu_win.rs           # Win32/PDH 通用 GPU 遥测 (Intel UHD/Iris 核显及 WDDM 2.0+ GPU)
    ├── taskbar.rs           # 任务栏透明/毛玻璃/亚克力 + 图标居中/右对齐
    ├── widget.rs            # 任务栏嵌入式窗口、悬浮胶囊、交互式详情弹窗、托盘菜单
    └── ui.rs                # eframe (wgpu) 现代化设置界面
```

## 编译方法

```powershell
# 推荐：stable-x86_64-pc-windows-gnu + WinLibs MinGW-w64 (需包含 gcc/as/dlltool/windres)
# 或使用 stable-x86_64-pc-windows-msvc + Visual Studio C++ 生成工具
cargo build --release
```

生成产物位于 `target\release\trays-rs.exe`。

## 硬件适配状态

- **AMD CPU (Zen 1~5)**：自动加载内嵌 `AMDFamily17.bin`，通过 PawnIO 读取 SMN `0x00059800` (Tctl/Tdie)。
- **Intel CPU (Core / Xeon)**：自动加载内嵌 `IntelMSR.bin`，通过 PawnIO 读取 `MSR_TEMPERATURE_TARGET` (`0x1A2`) 与 `IA32_PACKAGE_THERM_STATUS` (`0x1B1`) / `IA32_THERM_STATUS` (`0x19C`)。
- **AMD 显卡 (含 RDNA 4)**：通过官方 `amdadlx64.dll` (ADLX) 原生读取温度、热点、占用、显存、功耗、风扇转速。
- **Intel 核显 / 其他 WDDM 2.0+ 显卡**：通过 Win32 `EnumDisplayDevicesW`（自动过滤 Oray / ToDesk / GameViewer 等虚拟显示适配器）+ 原生 PDH `\GPU Engine(*)` & `\GPU Adapter Memory(*)` 读取真实 GPU 占用与显存；无独立 GPU 温度传感器时任务栏自动展示真实 GPU 占用率。
- **扩展建议（NVIDIA 独显）**：如需独立温度/功耗/风扇，可动态加载 `nvml.dll` 并填充 `SystemMetrics` 的 GPU 字段即可。

## License

Licensed under the **[MIT + NO CLAUDE License (MITNC-1.0)](LICENSE)** (`LicenseRef-MITNC-1.0`).
