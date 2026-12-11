# BrightnessSync

跨平台（macOS & Windows）显示器系统亮度同步与比例映射工具。

## 核心能力

- **macOS（MacBook + 外接屏 / 合盖外接屏）**：
  - 实时监听 MacBook 内置屏亮度变化（键盘亮度键、控制中心滑块、系统自动亮度），**内置屏作为基准源直通调节，外接屏按设定比例自动跟随同步**；
  - 支持 Apple Silicon（`IOAVService`）与 Intel Mac（`IOI2CInterface`）外接显示器 DDC/CI 硬件亮度调节与 180ms 平滑过渡；
  - 菜单栏后台常驻、休眠唤醒自动重同步、支持 `LaunchAgent` 开机静默自启动。
- **Windows**：
  - 通过 `dxva2.dll` 进行高/低阶 DDC/CI 硬件亮度控制与自动降级重试；
  - 监听 HID Consumer 硬件亮度键、全局自定义快捷键与 Windows 电源计划亮度双向同步；
  - 系统托盘常驻、开机自动启动与顶部悬浮 OSD。
- **线性比例映射**：每台外接显示器可单独配置开关与 `最低% ~ 最高%` 输出区间，公式 `输出 = 最低 + (主亮度 / 100) × (最高 - 最低)`，并支持以当前硬件亮度一键校准区间。

## 构建

需要 **Node.js 20+** 与 **Rust（stable）** 工具链（Windows 需安装 WebView2 运行时 / MSVC 构建工具，macOS 需安装 Xcode 命令行工具）。

```bash
npm install
npm run tauri build
```

打包产物位于 `src-tauri/target/release/bundle/`（macOS 生成 `.app` 与 `.dmg`，Windows 生成安装程序）。

## 命令行参数

- `--minimized` — 启动后不弹出设置窗口，直接驻留后台菜单栏 / 系统托盘
- `--probe` — 输出当前平台、内置屏/电源亮度、外接显示器与 DDC/CI 检测信息（调试用）
