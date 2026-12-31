# 24-Sensor Array Host

**Serial24 · 0.6.1** is a Rust desktop application for a 24-sensor array. It records resistance, temperature, humidity and heater readings, and synchronizes gas mixing with data acquisition over a second serial port.

[Windows x64 下载](https://github.com/BKHANN/24-Sensor-Array-Host/releases/download/v0.6.1/Serial24-0.6.1-Windows-x64.zip) · [中文操作指南](tools/Serial24-guide.md) · [MITNC-1.1](LICENSE)

## 0.6.1 更新

- 修正红色流量计的设定帧与应答校验。设备号 1–7 对应十进制地址 33–39，MFC1 对应 33，MFC6 对应 38。旧版从 38 开始的连续默认地址会自动迁移。使用自定义映射时请逐台核对。
- 支持读取实测流量、入口压力、阀门开度和气路温度，联动实验会在 `mfc.csv` 中保存这些读数。写入设备量程须单独确认，并回读核对。
- 「设置 → 曲线显示 → 鼠标悬停读数」默认关闭，可通过曲线右键菜单切换。关闭后仍可单击读数、缩放和平移。

## 无设备试用

Windows x64 用户可直接解压发布包并运行 `Demo.cmd`。从源码试用请按以下步骤操作。

安装稳定版 Rust 工具链。Windows GNU 构建需要在 PATH 中提供 MinGW 的 `windres`，macOS 构建需要 Xcode Command Line Tools。

```sh
cargo run --locked --release -- --demo
```

1. 在「设备连接」中连接 `SIM · ARRAY` 和 `SIM · MFC`。
2. 从侧栏选择「新建实验」→「联动实验」，检查模拟脚本并确认启动。
3. 内置示例运行 23 秒。结束后，在「全部记录」中打开实验，核对曲线、配气步骤和导出的表格。

模拟模式使用单独的 `demo-workspace` 目录。源码可独立编译，仓库不包含本地图片、图标或实验记录。

## 连接设备

运行 `cargo run --locked --release` 进入常规模式。首次连接前，请核对设备协议、流量计地址、量程和结束步骤。加热设定为 0 时仍可能存在输出电压。流量计的指令应答仅反映通信状态，请用「读取实测」核对流量。

| 功能 | 说明 |
| --- | --- |
| 阵列采集 | 每秒读取 24 路电阻和 4 组温湿度，支持独立采集与联动实验。 |
| 加热控制 | 以 mV 或 mW 为单位设置目标，显示实测电压、电流和功率，保留 ADC 原码。 |
| 配气控制 | 按设备地址控制多台流量计，支持手动设定、TXT 脚本校验和定时执行。 |
| 数据回放 | 按 `Time` 和 `elapsed-s` 对齐传感器、加热与配气记录，结合实验元数据回放。 |

## 构建与测试

```sh
cargo build --locked --release
cargo test --locked --workspace -- --test-threads=1
```

Windows 可运行 `tools\package-windows.cmd`，macOS 可运行 `sh tools/package-macos.sh`。打包结果保存在 `dist/`。测试使用合成数据，真实设备联调需自行核对硬件条件。

## License

This project is source-available under the [MIT + No Capture License (MITNC-1.1)](LICENSE). The [upstream license](https://github.com/the-shop/mitnc/tree/v1.1) defines the exclusions and conditions. Third-party dependencies retain their respective licenses.
