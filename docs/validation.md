# 验证与实验证据

[中文](validation.md) | [English](validation.en.md) | [README](../README.md) | [README (EN)](../README.en.md)

本文记录项目的验证证据，并严格区分证据层级：**真机硬件验证**、**固件管线验证**、**单元与结构验证**，以及**静态固件引用分析**。不要把其中的任何一层当作另一层的证明。

机制原理见 [architecture.md](architecture.md)；操作步骤见 [getting-started.md](getting-started.md)；命令行参考见 [dellimg.md](dellimg.md)。

## 1. 证据分类

| 证据类型 | 范围 | 证明了什么 | 不代表 / 不能推出什么 |
|---|---|---|---|
| **真机硬件验证** | Dell PowerEdge R730（双 E5-2643 v3，BIOS 2.19.0）；Dell PowerEdge R720（12G，NVMe 插入镜像） | 实际机器上启动、OS 内确认参数生效（R730）；R720 镜像实机刷写运行 | 不代表其他机型、其他 BIOS 版本或 4/8 路机已被真机验证 |
| **13G 固件管线验证** | Dell 13G 产品线 167 个 BIOS 版本 | 静态固件分析、镜像变换、完整性校验、金标准镜像逐字节核对（完整管线 `--nvme 5 --ffs`）：**167 / 167** 通过 | **不代表 167 台物理机器被测试**；不是运行追踪，不能证明每个版本的运行时行为 |
| **11G/12G 固件管线验证** | Dell 11G/12G 产品线 200 个 BIOS 包（123 个唯一镜像） | NVMe 驱动插入与结构完整性验证：**200 / 200** 通过；R720 2.9.0 / R420 2.9.0 金标准逐字节核对 | **不代表 Turbo Unlock 在这些机器上可用**（12G/11G 不参与解锁/降压，NVMe 功能与超频无关）；不代表 200 台机器实测 |
| **单元与结构验证** | `turboedge-core` 43 个单元测试（含 `turbo-unlock.ini` 解析器与 MP/package 枚举逻辑）、`dellimg` 39 个单元测试、`TECF` v7 参数块结构测试、PEI 构建 / FFS 容器 / 参数管线 | 代码级协议编码/步骤/校验和/参数块/镜像布局的静态一致性；测试向量对齐真机验证过的载荷 | 不代表真机硬件行为，不代表 PEI 真机 S3 resume 已实测，不代表 4/8 路多路枚举已实测 |
| **静态固件引用分析** | 13G 167 个版本中模块的 MSR 引用指纹；12G/11G 的 EFIL/DXEMain 结构 | 哪些模块在代码里出现 `wrmsr`/`rdmsr` 及相关 MSR 立即数 | 不是运行追踪，**不属于硬件测试**；不能证明运行时先后顺序或是否撤销解锁 |

## 2. 硬件验证机器

真机验证在**同一台机器**上先后完成两轮（KM6P8 固件为 R630/R730/R730xd 共用，机器自报型号 R730）：

* **验证机**：Dell PowerEdge R730，双 Intel Xeon E5-2643 v3，BIOS 2.19.0。镜像由该机自己的芯片读出构建，保留 NVRAM 设置。
* **第一轮（ser8989 血统）**：二进制补丁的闭源 `ser8989` 驱动——解锁时序的原始真机验证，以及 Dell 特有发现（缺少 S3 Save State DXE 协议导致原驱动无法运行、移除该依赖后过早 dispatch、ConOut 卡死、仅 MP Services 的 DEPEX），完整分析见 [ser8989-re.md](ser8989-re.md)。
* **第二轮（本项目 Rust 驱动）**：`turboedge-dxe` 在同一台机器上验证；逐核心数倍频档位、单路 SVID 屏蔽 + 单路固定 VCCIN、双路独立 uncore 窗口、核心电压偏置全部在 OS 内确认生效（见第 3、5 节）。
* **R720（12G，EFIL 兼容层）**：`NvmExpressDxe` 插入镜像已实机刷写运行。
* **验证时效说明**：上述 R730 双路参数生效记录来自旧 v6 双路路径（`SwitchBSP(n-1)`），早于 v7 的 `GetProcessorInfo` package 枚举路径；2026-12 的 R730XD 实验又受到 R620 12G non-EPP 电源 / iDRAC 失配干扰，不能作为当前 v7 MP/package 路径的验证。当前 v7 路径需在正确 13G EPP 电源与健康 iDRAC 下重新做 stock/修复版 A/B 验证。

除上述机器外的硬件未做真机验证；13G 167 个版本与 12G/11G 200 个包是固件管线/结构验证（见第 6、7 节），不是机器数量。

## 3. R730 真机实验

### 3.1 环境与镜像

* 机器：Dell R730（KM6P8 固件为 R630/R730/R730xd 共用；机器自报型号 R730）
* 处理器：双 E5-2643 v3（6 核 × 2 路）
* BIOS：2.19.0
* 镜像来源：该机自己的芯片读出（保留 NVRAM 设置）；改后镜像经 `dellimg verify` 后由 SPI 刷写
* 验证方式：两轮先后在同一台机器完成（第一轮 ser8989 血统，第二轮本项目 Rust 驱动）

### 3.2 第一轮：ser8989 血统

闭源 `ser8989` DXETurboHack 驱动的二进制补丁（S3TurboTool 路线）完成了原始解锁时序的真机验证，并暴露/确认了 Dell PowerEdge 13G 的几个关键特性：

* Dell 13G 固件缺少 S3 Save State DXE 协议，原 5 依赖 DEPEX 无法满足，驱动无法运行；
* 移除 S3 Save State 依赖后，驱动过早 dispatch（控制台栈尚未建立）；
* 无条件 `ConOut->OutputString` 在 "Loading BIOS Drivers" 卡死 POST；
* 修复为 DEPEX 只依赖 MP Services + 去掉两处 print 调用；详见 [ser8989-re.md](ser8989-re.md) §2、§3、§9。

### 3.3 第二轮：本项目 Rust 驱动（`turboedge-dxe`）

在双 E5-2643 v3（BIOS 2.19.0，镜像由该机自己的芯片读出构建，NVRAM 设置保留）上确认：

* **逐核心数倍频档位（`bins`）**：CPU1 `37/37/36/36/35/35`，CPU2 `34/34/33/33/32/32`；
* **单路 SVID 屏蔽 + 单路固定 VCCIN**：两路各自独立配置（`svid` / `vccin` 按路生效）；
* **双路独立 uncore 窗口**：一路钉死 30，另一路 `10..35` 仍可在空闲时降频；
* **核心电压偏置**：Core 偏移生效。

以上全部在 **OS 内确认生效**（不是仅固件静态分析）。默认 R630 基线预设（Core −25 mV、VCCIN 1800 mV + SVID、turbo/lock on）即由这些验证过的载荷/构建而来。

### 3.4 Dell 13G 无 S3 的实测观察

R730 上运行 Windows `powercfg /a`，报告 S1/S2/S3/休眠/S0 低电量待机全部“系统固件不支持此待机状态”。因此 Dell 镜像管线不包含 ser8989 的 S3-resume DEPEX 路径，也不注入 PEI 模块；`turboedge-pei` 面向需要 S3 resume 覆盖的非 Dell 主板（非 Dell X99 也可使用 DXE 驱动）。

## 4. 与 ser8989 血统的对比

### 4.1 规范来源与交叉验证

`ser8989_DXETurboHack.ffs`（闭源，FFS GUID `E7DF4CFA-9E2E-4232-B86C-C44467A4AB20`，UI 名 "Xeon v3 2CPU_EFI/DXE Driver by ser8989 v1.0"）的完整静态分析见 [ser8989-re.md](ser8989-re.md)。该报告由三个独立来源交叉验证：

1. PE32 模块的 IDA Pro 反编译；
2. `S3TurboTool` v1.53 GUI（该驱动的字节偏移补丁写入器）；
3. 在 Dell PowerEdge R630/R730/R730xd/R430 2.19.0 上的运行时行为（硬件验证）。

TurboEdge 实现同一套硬件时序：每条 mailbox 载荷都与真机刷写过的完全一致（核心库单元测试对 −25/−30 mV 载荷、SVID 量化、uncore dword、倍频复制等有断言）。

### 4.2 有意差异（已文档化）

| 行为 | ser8989 / S3TurboTool | TurboEdge |
|---|---|---|
| 0 mV 电压偏移 | 通过 NOP 对应 `wrmsr` 关闭 | 完全跳过该 mailbox 写 |
| OC_LOCK | 硬编码在最后置位 | 独立 `lock` 选项（每路可开关，默认 on） |
| `turbo off` | "off" 补丁仍会用原厂倍频写 0x1AD 一次 | 完全不触碰 MSR 0x1AD/0x1AE/0x1AF |
| 路数 | 2 路 | 最多 8 路独立参数（`TECF` v7，8 slot） |
| 倍频档位 | 把单个最大倍频复制到所有字节通道 | 平坦复制（默认）或逐核心数 `bins` 1C–18C（真机验证样本 ≤6C；9C–18C 通道写入已按 architecture.md §6.3 布局实现，待 >8 核真机验证） |
| PEI 模块（非 Dell） | `S3TurboHack`：替换 `PchS3Peim` GUID、依赖 `{01F34D25-…}`、无前条件检查、仅单路、opcode 补丁 | `turboedge-pei`：自有 GUID、PI MP PPI / AMI anchor 双 DEPEX、完整前条件检查、PI 路径逐 package、`TECF` 参数块（详见 [ser8989-re.md](ser8989-re.md) §10.6） |

### 4.3 S3TurboTool 的三种交付路线

ser8989 工具提供三种载体（完整分析见 [ser8989-re.md](ser8989-re.md) §8、§10、§11）：

| | PEI（`S3TurboHack`） | DXE（`DXETurboHack`） | RAW（`RAWTurboHack`） |
|---|---|---|---|
| 形态 | 替换 `PchS3Peim`（`271DD6F2-54CB-45E6-8585-8C923C1AC706`） | 插入 FV 中最后一个 DXE 驱动之后 | 118 字节 16-bit blob 注入镜像 |
| socket | 仅 1 | 2（独立配置） | 仅 1 |
| S3 睡眠 | 是 | 否 | 是 |
| 理由 | 最早执行时机 | MP services / 双路 | 无空闲 FFS 槽 / 无法新增文件 |

DXE 双路驱动是严格超集（CPU2 载荷由处理器数量逻辑门控，单路系统不执行）。本项目实现了 DXE 行为、UEFI Shell 应用，以及 PEI 模块（[ser8989-re.md](ser8989-re.md) §10）；RAW blob 仅作完整记录与重建汇编（[rawturbohack-recon.asm](rawturbohack-recon.asm)），无 Dell 适用性（13G 无 S3，且无第三方可达的 16-bit hook）。

## 5. TurboEdge Rust 驱动验证

### 5.1 `turboedge-core` 与单元测试

* `turboedge-core` 为 `no_std` 纯逻辑库，包含 OC mailbox 命令、电压/SVID 量化、MSR 步骤计划、前条件检查、`TECF` 参数块格式与校验和、`\turbo-unlock.ini` 解析器，以及通用 PI MP/package 枚举逻辑；**43 个单元测试**对齐真机验证过的载荷、INI 解析规则与 PI 规范语义。
* 关键断言示例（见 [ser8989-re.md](ser8989-re.md) §5 与核心库测试）：`offset_quanta(-25) = -832`、`-30 = -992`、`-50 = -1664`、`-60 = -1984`、`-70 = -2304`、`-90 = -2976`、`-100 = -3296`；`voltage_payload(-25) = 0xFCC0_0000`、`-30 = 0xFC20_0000`、`-100 = 0xF320_0000`；`svid_quanta(1800) = 1855 (0x73F)`、`1850 = 1907 (0x773)`；`vccin_payload(1800, true) = 0x8000_073F`；`uncore_dword(12, 33) = 0x0000_0C21`、`(29,29) = 0x1D1D`、`(33,33) = 0x2121`；`replicate_ratio(33) = 0x2121_2121`。
* `bins` 的 18 通道拆分有 3 个专用测试：`bins_msr_values_split_the_18_channels_across_three_msrs`（1C–8C → `0x1AD`、9C–16C → `0x1AE`、17C/18C → `0x1AF`）、`flat_bins_reproduce_the_ser8989_replication_bit_for_bit`（平坦表与 ser8989 逐位一致）与 `per_bin_table_reaches_the_9c_18c_msrs`（显式逐档表确实写入 `0x1AE`/`0x1AF`）。
* 步骤模型：最坏情况 9 步（3 个偏移 + VCCIN + uncore + 3 个 turbo MSR + OC lock），`MAX_STEPS = 9`。`cargo xt` 实际运行核心库 43 个测试通过（`dellimg` 39 个测试也通过）。

### 5.2 `turboedge-dxe` 与 UEFI Shell 应用

* `turboedge-dxe` 在 R730 真机验证（见第 3.3 节）：逐核心数倍频档位 CPU1 `37/37/36/36/35/35`、CPU2 `34/34/33/33/32/32`，单路 SVID 屏蔽 + 单路固定 VCCIN，双路独立 uncore 窗口（一路 30，另一路 10..35 可闲时降频），核心电压偏置，均在 OS 内确认。
* 设计约束验证/落实：不碰 ConOut、DEPEX 仅 MP Services、失败返回 `EFI_SUCCESS`、每路单独检查 OC lock、参数块损坏即空操作。
* UEFI Shell 应用 `turboedge.efi` 提供运行时调参与逐路诊断（`turboedge` / `turboedge info` / `turboedge apply <params...>` / `turboedge help`），并可读取同卷根目录 `\turbo-unlock.ini` 一次性执行全部多路参数，随后用 `LoadImage/StartImage` chainload 操作系统（`chain_target`/`chain_target_disk` 钉死、固件 BootOrder、内置 bootmgfw/Linux 候选、通用 `BOOTX64.EFI` 回退）。INI 语法与 `bins`/多路语义由宿主机单元测试覆盖；同卷 INI 读取、前条件拒绝与 chainload 回环在 QEMU/OVMF 冒烟验证通过；**真机上的 Shell/非 Shell 启动与 chainload 目标尚未做硬件验证**，不额外宣称新硬件验证。

### 5.3 参数块与多路

* `TECF` v7（336 字节，8 路 slot）与 v6（96 字节，2 路）解码/校验和/`tune` 字节一致性由 `dellimg` 单元测试覆盖（`dellimg` 共 **39 个单元测试**）。
* 2 路机 slot 3..8 自然不在位并自动跳过；v6 双路路径已在 R730 真机验证，但当前 v7 `GetProcessorInfo` package 枚举路径尚未在健康电源/iDRAC 条件下重新验证。
* **4 路/8 路机的多路枚举未做真机验证**：参数块 v7 已结构级测试，同一驱动按在位 package 枚举；R930（4 路）/8 路 EX 板仅作为参数示例，未做硬件验证。

### 5.4 `turboedge-pei`

* 已验证：IA32 构建（`i686-unknown-uefi`）、PEIM FFS 容器（type `0x06`、PEI DEPEX section `0x1B`）、参数管线（`bake --pei` / `tune` / `params` / `pack-pei`）、`TECF` 参数块与共享核心步骤复用。
* **未验证**：真机 S3-resume 行为（等待有 X99/非 Dell 主板的用户回报）。PEI 模块的构建/FFS/参数管线验证不等同于真机验证。

### 5.5 可复现构建产物

默认构建的 SHA-256（相同源码必得相同字节；bins 18 通道修复后的重建产物；带其他参数的驱动恰好只差参数块 + 8 字节时间戳）：

| 文件 | sha256 |
|---|---|
| `turboedge-dxe.efi` | `610cb25324696e99b7ee646fc5c18072c7587eb5d30abd298ba98b35b553d5be` |
| `turboedge-dxe.ffs` | `28dc05a1bd7069d029e167fbbab3f4480c1ca4c1f26534436c13186f52e12b74` |
| `turboedge.efi` | `4e2dc71f2632bccec56494337a7d60d3f6e7ea9fc1cfc7a9d7fd9089dddfe9bd` |
| `turboedge-pei.efi` | `75ea708521fb7f845133b3a26dc22d4686391088d758b2be053914e5003f7dd1` |
| `turboedge-pei.ffs` | `457ab9eee1edcf6c776e9d70f88a5674fd8dc7056556c62ef20f41c5e1d138fd` |
| `turbo-unlock.ini` | `8aa642ebeb423996b6a4bed3895ef70f26f6634699654edcbde0186cc4e74735` |

## 6. 13G 产品线验证（167 版本）

### 6.1 覆盖范围

Dell 支持站上 13G Xeon E5 服务器仍在列的每个 BIOS 版本都下载并跑过管线（SHA-256 与官网核对）：**167 个版本，1.0.x 到 2.19.0**——

* R630/R730/R730xd：26
* R430/R530/T430：22
* T630：24
* M630/FC630：24
* FC430：22
* C4130：27
* C6320：22

### 6.2 驱动对固件的要求（`dellimg info`，静态）

| 前条件 | 版本 |
|---|---|
| 0x310000 处的外层固件卷带两个压缩 DXE 卷 | 167 / 167 |
| `CpuMpDxe` 在场并产生驱动等待的 MP Services 协议 | 167 / 167 |
| `CpuMpDxe` 使用 MSR 0x1AD/0x1AE/0x1AF/0x8B、`PpmInitialize` 使用 MSR 0x194/0x1AD/0x1AE/0x1AF——与验证镜像相同的寄存器组 | 167 / 167 |
| 306F2 补丁微码在场且带 FIT 表项（13 个偏移上的 15 个修订版） | 167 / 167 |
| DXE 卷内不存在会躲过擦除的第二份 306F2 | 167 / 167 |
| 放得下 4706 字节的驱动 | 167 / 167 |

### 6.3 完整管线（`--nvme 5 --ffs turboedge-dxe.ffs`，167 / 167）

13G + E5 v3 原厂 BIOS 不支持从任意 NVMe 启动；这一完整管线在每个 13G 版本上同时执行 `--nvme 5`（插入 `NvmExpressDxe`）与 `--ffs turboedge-dxe.ffs`（解锁驱动注入），167/167 通过。`--nvme` 也可单独使用。

* 输出重新解析时所有校验和完好（`verify` PASS）；
* 对输出重跑同样变换是逐字节空操作，且每步都报告已做过（`ALREADY DONE`）；
* 从提取的 `payload/*.hdr` 出发与从 `.exe` 出发得到相同镜像；
* Linux 包的读取也验证过：其中 19 个（每产品线 3 个）与 Windows 包产出完全相同的镜像。

### 6.4 默认参数下文件的落位

* `NvmExpressDxe_5` 在 **147 个版本进卷 1**，**20 个版本进卷 2**（卷 1 太小）；
* TurboEdge 驱动在 **144 个版本进卷 2**——即验证过的落位；
* **21 个版本进卷 1**（卷 2 几乎满）；
* **2 个版本进外层卷**（M630 2.1.5 与 2.18.1，放入 NVMe 驱动后没有压缩卷还有空间）。

这些落位由 `dellimg` 的卷放置回退规则自动决定并在输出中注明；详见 [dellimg.md](dellimg.md) 的卷放置与回填规则。

### 6.5 与验证镜像的静态差异（摘要）

105 个版本与 R630 2.19.0 用完全相同的模块引用驱动所用的寄存器；其余 62 个仅有下述模块差异（完整逐项数据见第 8 节）。这些差异是静态指纹，**不是运行追踪，不属于硬件测试**。第一次刷请用 R630/R730/R730xd 或 R430 的 2.19.0——与验证镜像最接近的版本。

## 7. 11G/12G 产品线验证（EFI 兼容层，200 版本）

### 7.1 功能与范围

这一代 BIOS 原生不认识 NVMe 硬盘：插入 `NvmExpressDxe` 后，12G/11G 机器即可原生从 PCIe 接口上的任意 NVMe 硬盘（PCIe 转接卡、U.2 背板均可）启动操作系统，无需引导链上的任何额外软件。

**12G/11G 不参与 Turbo Unlock/降压**；这里的验证仅覆盖 NVMe 驱动插入与结构完整性。12G/11G BIOS 的 EFIL 结构、插入与重压缩回填规则、压缩算法细节见第 11 节。

### 7.2 覆盖范围

* Dell 列出的 **14 个 12G 产品**：**151 个版本**，1.0.4–2.9.0（R720xd 与 R720 共用包；XC720xd 无独立 BIOS 条目）；
* **8 个 11G 产品**：**49 个版本**，1.0.5–6.6.0（PE VRTX 使用 M520/M620/M820 刀片包）；
* 合计：**200 个包、123 个唯一镜像**，**200/200 含带一个 `DXEMain` DXE 卷的 EFIL 层**。
* 该集合中**不存在无 UEFI 层的纯 legacy 镜像**。

| 系列 | 版本 | 唯一镜像 | EFIL + DXEMain | `--nvme 4` OK + 校验 raw/.hdr | 流余量（旧 − 新） | 改后最小自由空间 |
|---|---:|---:|---:|---:|---:|---:|
| 12G（Rx20，LZMA） | 151 | 91 | 151/151 | 151/151 | 0x23ce..0x3555 | 0x356b0 |
| 11G（Rx10，Tiano） | 49 | 32 | 49/49 | 49/49 | 0x2b6f..0x438a | 0x149238 |
| **合计** | **200** | **123** | **200/200** | **200/200** | **0x23ce..0x438a** | **0x356b0** |

### 7.3 变体扫描

每条产品线的最新 BIOS（14 个唯一镜像、22 个型号条目）上，`5`、`4`、`small`、`min` 四个 `NvmExpressDxe` 变体全部插入且 `verify` PASS：

* **56 / 56** 唯一镜像变体运行；
* **88 / 88** 型号-变体行。

### 7.4 已确认边界

* 200/200 是**固件管线与结构验证**，不代表 200 台机器实测；
* 12G/11G **不支持 Turbo Unlock/降压**，NVMe 功能与超频无关；
* 仅 R720 的 NVMe 插入镜像做了实机刷写运行（见第 2 节），其余型号为结构/金标准验证。

## 8. 静态固件引用分析

### 8.1 方法

"寄存器引用"是**静态指纹**：同一模块里 `wrmsr`/`rdmsr` 指令旁边的 MSR 立即数。它用于判断某个模块是否"碰过"驱动所用的寄存器，**不是运行追踪**，不能确定执行先后、条件分支是否实际发生或结果是否被撤销；本节内容**不属于硬件测试**。

`dellimg info` 对 13G 镜像的静态检查（第 6.2 节）与对 12G/11G EFIL 层的结构检查均属于静态分析。

### 8.2 13G：与 R630 2.19.0 的模块差异

* **105 个版本**与 R630 2.19.0 用**完全相同的模块**引用驱动所用的寄存器。
* 其余 **62 个版本**仅在下述模块上有差异：

| 版本数量 | 版本范围 / 产品线 | 模块 | 差异与说明 |
|---:|---|---|---|
| 35 | 全部 1.x，覆盖每条产品线 | `PerformanceControlDxe` | 也引用倍频寄存器 0x1AD/0x1AE/0x1AF。它跑在驱动之前还是之后、是否会撤销解锁，**未做考察** |
| 9 | 2.0.1 – 2.4.2 | `DellHiiSetup` | 引用 uncore 寄存器 0x620——只在构建了 uncore 窗口的驱动时相关 |
| 1 | FC430 2.16.0 | `PchSpiSmm` | 引用 0x194 |
| 其余（反方向） | — | `DellBdsDxe`（57 个版本）、`DapcSmm`（46 个版本） | 比 2.19.0 引用**更少**这些寄存器 |

**首次刷写建议：** 优先使用 R630/R730/R730xd 或 R430 的 2.19.0——与验证镜像最接近的版本。

### 8.3 13G 前条件对应的静态证据

* `CpuMpDxe` 使用 MSR 0x1AD/0x1AE/0x1AF/0x8B，`PpmInitialize` 使用 MSR 0x194/0x1AD/0x1AE/0x1AF——与验证镜像相同的寄存器组（167/167）；
* 306F2 补丁微码带 FIT 表项：13 个偏移上的 15 个修订版（167/167）；
* 外层固件卷在 0x310000，带两个压缩 DXE 卷（167/167）；
* DXE 卷内不存在会躲过擦除的第二份 306F2（167/167）。

### 8.4 12G/11G 静态结构

* 200/200 含 `EFIL` 层与一个 `DXEMain` DXE 卷；无纯 legacy 镜像；
* `--nvme 4` 插入后 `verify` 与 raw/.hdr 校验 200/200 通过（见第 7.2 节表格）；
* 流余量（旧 − 新）与改后最小自由空间见第 7.2 节表格。

## 9. 金标准 SHA-256 验证

### 9.1 12G/11G 金标准

* **R720 2.9.0** 输出 SHA-256：`68e3216906b43221e050a3ddcd7bc2e9e4f4b31a3d7021e62c0331a79d37a3f1`（与金标准精确一致；R620/T620 2.9.0 共用同一输入镜像、产出相同输出）。
* **R420 2.9.0** 输出 SHA-256：`993915dd7682a9b2cfae4bae6a19ce460914e6636d5fa819fc8c5da9627b3d82`（与金标准精确一致；R320/R520 2.9.0 共用）。
* 金标准 FFS 偏移保持不变：R720 `0x7c57f0`、R420 `0x7c3610`。
* 对改后裸镜像重跑同一 `--nvme 4` 报告 `ALREADY DONE` 并写出逐字节相同的镜像。
* R720 的插入镜像已实机刷写运行。

### 9.2 全产品线逐字节核对

* 13G 全系 **167 / 167** 版本、12G/11G 全系 **200 / 200** 版本通过完整管线（金标准镜像逐字节核对）。
* 13G：167/167 输出 `verify` PASS；幂等重跑逐字节空操作；`payload/*.hdr` 与 `.exe` 输入产出相同镜像；19 个 Linux 包与 Windows 包产出相同镜像（见第 6.3 节）。
* 12G/11G：200/200 `--nvme 4` OK + 校验 raw/.hdr；流余量范围 0x23ce..0x438a；改后最小自由空间 0x356b0（见第 7.2 节）。

## 10. 幂等性与可复现性

### 10.1 幂等性

* 已生效的变换会被报告（`ALREADY DONE`）而不是重做——相同的 `NvmExpressDxe`、已擦除的 306F2、逐字节相同的 TurboEdge DXE 都让镜像原样通过。
* 镜像里**永远不会**出现两个 TurboEdge DXE。
* 已处理过的镜像可以再喂回来增量操作（顺序任意、分步与一次执行等价）：分步与一次执行产出相同镜像。
* 13G 167/167 对输出重跑同样变换是逐字节空操作且每步都报告已做过；12G/11G 对改后裸镜像重跑 `--nvme 4` 报告 `ALREADY DONE` 并写出逐字节相同的镜像。
* `verify` 每次重新解析成品镜像，逐项校验和检查，输出 PASS/FAIL。

### 10.2 构建可复现性

* `dellimg` 从头到尾是**纯 Rust**——不需要 C 工具链和外部 `lzma` 二进制——并写出标准的 EDK2/Tiano 流格式。
* `bake` 构建驱动时使用隔离的 `target/bake` 目录，参数环境永远不会污染共享缓存；相同源码必得相同字节（`/Brepro`）。
* 带其他参数的驱动恰好只差参数块 + 8 字节时间戳；`tune` 只改参数块和校验和，其余与 `bake` 逐字节相同。
* 默认构建的 SHA-256 见第 5.5 节。

## 11. 压缩算法与固件布局

### 11.1 13G 镜像布局与压缩

* 13G 镜像为 16 MiB（输入识别支持 4/8/16 MiB）；外层 FV 在 `0x310000`，内含两个压缩 DXE 卷（卷 1、卷 2）与外层 FV（卷 0）。
* 13G 使用 GUIDed-LZMA DXE 卷；压缩器为纯 Rust 的 `lzma-sdk-rs`（项目未引入 C 工具链/外部 `lzma` 二进制），使用**真机验证过的参数**：16 MiB 词典、lc3/lp0/pb2、64 fast bytes。
* 文件进入指定卷；该卷放不下时自动尝试下一个有空间的卷（另一个压缩 DXE 卷，再不行外层 FV），并在输出中注明。实测落位见第 6.4 节。
* `--brand` 修改平台表（`DpiPlatformIdPei`，POST 横幅型号行——与 BIOS 版本、iDRAC IP 同行显示——的字符串来源）里的 `PowerEdge` → `TurboEdge`：等长原位覆写，默认开启；`--no-brand` 保持原样。其余任何模块的字符串一律不动（包括 PK 证书里的 ASCII "Dell UEFI PK PowerEdge"）。
* `--hdr-out` 写出改后的 `$RBU` `.hdr` 包装（原始头 + 改后镜像 + 原始尾）；需要输入本身带 `$RBU` 包装。**Dell 签名失效**——请刷裸镜像，别指望厂商升级流程接受 `.hdr`。

### 11.2 12G/11G EFIL 布局与回填

Dell 12G（Rx20，8 MiB 镜像）和 11G（Rx10，4 MiB 镜像）PowerEdge 的 BIOS 是带 UEFI 兼容层的老式固件：一个 `EFIL` 容器装着 `Efildr64` 加载模块加四个 `0x40` 字节描述符——裸 `EfiLdr` PE、压缩的 DxeIpl 与 DxeCore PE、以及压缩的 `DXEMain` DXE 卷（12G：LZMA-alone；11G：Tiano/EFI 5-bit Huffman）。

`dellimg` 的处理：

1. 把 `NvmExpressDxe`（或驱动 FFS）插入该 DXE 卷的自由空间起点；
2. 把改后的卷重压缩回原描述符槽（新流**不得大于**旧流；槽内剩余空间填 `0xFF`）；
3. 只改描述符里的存储大小字段；
4. 保持 EFIL 总大小、`Efildr64` 模块大小和最后 `0x20000` 字节 boot block 不变。

压缩参数：

* **12G**：按 7-Zip `-mx=9` 归一化的 LZMA-alone（273 fast bytes、152 match cycles），与 R720/R420 金标准镜像逐字节一致；
* **11G**：内置 Tiano/EFI 5-bit Huffman 压缩器；
* 每条重压缩的流都会再解码（LZMA 用独立解码器，Tiano 用 EDK2 兼容解码器）比对后才写出。

`--hdr-out` 把改后镜像写回原 `$RBU` 包装；其 Dell 签名不再有效，请刷裸镜像（编程器/SPI），别指望厂商升级流程接受 `.hdr`。实测全系列流余量与改后最小自由空间见第 7.2 节。

## 12. 未验证事项与已知限制

### 12.1 硬件与验证覆盖

* **真机验证仅限**：Dell R730（双 E5-2643 v3，BIOS 2.19.0）上的 ser8989 血统驱动与 `turboedge-dxe`；Dell R720（12G）的 NVMe 插入镜像。其他机型/BIOS 版本未做真机验证。13G + E5 v3 同样支持 `dellimg --nvme` 插入 NVMe 驱动（原厂 BIOS 不支持从任意 NVMe 启动），但 13G 的 NVMe 插入属于 167/167 固件管线验证（完整管线含 `--nvme 5 --ffs`），未单独列为真机刷写验证项；真机 NVMe 刷写验证记录为 R720（12G）。
* **v7 多路路径的真机验证边界**：R730 双路参数生效记录来自旧 v6 路径；当前 v7 `GetProcessorInfo`/`StatusFlag` package 枚举路径需在正确 13G EPP 电源与健康 iDRAC 下重新做 stock/修复版 A/B 验证（2026-12 R730XD 实验受 R620 12G non-EPP 电源/iDRAC 失配干扰）。**4 路/8 路多路枚举未做真机验证**：参数块 v7（8 slot）已结构级测试；R930（4 路）/8 路 EX 板仅参数示例，多路枚举需硬件验证。
* **非 Dell X99 平台未做真机验证**：DXE 驱动（`turboedge-dxe.ffs`，手动注入 DXE 卷）同样可用于非 Dell X99 的正常启动解锁；PEI 模块（`turboedge-pei.ffs`，手动注入 PEI 卷）用于 S3 resume / 每次启动。两者在非 Dell X99 上均无真机验证记录，PEI 真机 S3 resume 验证待社区回报。
* **`bins` 9C–18C 通道**：已按 [architecture.md](architecture.md) §6.3 布局实现并由核心库 3 个专用测试覆盖；R730 真机样本为 6 核（≤8C），因此 9C–18C 逐档写入尚待 >8 核（10/12/14/16/18 核）E5 v3 真机验证；平坦解锁与 ≤8 核档位路径不受影响。
* **`turboedge-pei` 真机 S3-resume 未验证**：构建、FFS 容器与参数管线已验证；等待 X99/非 Dell 板用户回报。IA32 PEIM 会被 64 位 PEI core 静默跳过（X99 时代 AMI 固件几乎都是 32 位 PEI）；只有 AMI anchor PPI 的板上 PEI 仅编程第一路（BSP）。需要 DXE 在正常启动补齐其余路时注意：DXE 在 BSP 上做前条件检查，若 PEI 默认 `lock on` 已置位 socket 0 的 OC_LOCK，DXE 会整体跳过（需 PEI 设 `lock off` 才能让 DXE 通过前条件并逐路编程）。
* 13G **167 个版本**与 12G/11G **200 个包**是固件管线/结构验证，不是物理机器数量测试；11G/12G 不参与 Turbo Unlock。

### 12.2 静态差异的未知项

* 62 个 13G 版本与 R630 2.19.0 存在模块引用差异（见第 8.2 节）：
  * 35 个 1.x 版本的 `PerformanceControlDxe` 也引用 0x1AD/0x1AE/0x1AF——其运行在驱动之前还是之后、是否撤销解锁**未做考察**；
  * 9 个 2.0.1–2.4.2 版本 `DellHiiSetup` 引用 0x620（仅在构建 uncore 窗口时相关）；
  * 1 个 FC430 2.16.0 版本 `PchSpiSmm` 引用 0x194；
  * 另有 57 个版本 `DellBdsDxe`、46 个版本 `DapcSmm` 比 2.19.0 引用更少。
* 寄存器引用是静态指纹，不是运行追踪，也不属于硬件测试。首次刷写优先用 R630/R730/R730xd 或 R430 的 2.19.0。

### 12.3 功能与平台限制

* **Xeon E5 v4（Broadwell-EP，406F1）** 不支持 Turbo Unlock/降压；驱动 CPUID 检查会拒绝执行。它可作为 13G 应急启动恢复 CPU：修改过的 13G BIOS 只擦 Haswell-EP 家族微码（306F2/F3/F4），保留 Broadwell 406F1，驱动检查 CPUID 后跳过 Haswell-EP 解锁路径；这不是任意主板/固件故障的通用恢复方案。
* **12G/11G** 仅 NVMe 启动支持（EFIL 插入），不支持解锁/降压；该集合中不存在无 UEFI 层的纯 legacy 镜像（200/200 含 EFIL + DXEMain）。13G + E5 v3 也支持 `--nvme` 插入（原厂 BIOS 不支持从任意 NVMe 启动），可与解锁/降压同时使用。
* **Dell PowerEdge 不支持 S3**（R730 实测 `powercfg /a` 所有睡眠状态固件不支持），因此 Dell 镜像管线不含 S3-resume DEPEX 路径，也不注入 PEI 模块；`dellimg --ffs` 拒绝 PEIM。
* **修改过的 BIOS 无法通过 Dell 正常固件校验**（**iDRAC Normal Firmware Update** 拒绝修改镜像，厂商在线升级流程不接受）；安装修改镜像必须用外部 SPI 编程器离线刷裸镜像；`.hdr` 签名失效，不要刷 `.hdr`。Dell 13G 的 **iDRAC BIOS Recovery** 独立可用，只接受官方 BIOS 镜像并可恢复官方 BIOS；SPI 原始备份恢复是第三条独立路径。
* **FIVR "bug"（SVID 遥测屏蔽）** 只在 VCCIN 1800 mV 时生效；其他 VCCIN 值需要完全断电后生效，热重启不行。`svid on` 未显式给 `vccin` 时自动配 1800 mV（除非点名 `vccin`）。
* **易失/粘性限制**：FIVR 偏移重启清零；OC lock 复位前保持，置位后运行时调参器无法再编程倍频/电压，重启重试。
* **参数块限制**：旧 v6 双路驱动（96 字节）由 `params`/`info` 识别显示，`tune` 写回 v6 并拒绝 `cpu3`..`cpu8`；8 路参数需 `bake` 新 v7 驱动。
