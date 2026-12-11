# BrightnessSync

让台式机、外接显示器也能同步响应系统的亮度调节，兼容 Win 和 Mac。

## 构建

在 Windows PowerShell 中运行：

```powershell
.\build.ps1
```

构建脚本会生成：

- `bin/BrightnessSync.exe` — 主程序
- `dist/BrightnessSyncSetup.exe` — 单文件安装程序

## 命令行参数

- `--minimized` — 以最小化状态启动
- `--probe` — 输出显示器与亮度检测信息（调试用）
