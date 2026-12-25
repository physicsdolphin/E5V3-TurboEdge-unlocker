# 使用与恢复指南：从识别硬件到刷写与恢复

[中文](getting-started.md) | [English](getting-started.en.md) | [README](../README.md) | [README (EN)](../README.en.md)

本指南面向想实际使用本项目的读者，按顺序覆盖：识别机型 / CPU / BIOS、理解修改与恢复路径、备份原始固件、下载预编译产物或从源码构建驱动、修改 BIOS 镜像、运行 `dellimg verify`、刷写、首次启动与 OS 侧验证、以及排障与恢复。

**先读安全信息：** 刷写修改过的 BIOS 有变砖风险。开始前请先阅读 [README 的重要安全信息](../README.md#重要安全信息) 与本文第 5 章（修改与恢复路径）、第 6 章（备份）。本文中的命令均取自项目现有文档；不要自行改变参数语义或在未理解后果的情况下执行破坏性操作。

> 需要深入了解原理或术语（UEFI、DXE、PEI、FIT、FIVR、SVID、OC mailbox、MSR、FFS、FV、DEPEX 等）时，请参阅 [architecture.md](architecture.md)；验证数据与证据分级见 [validation.md](validation.md)；完整命令行参考见 [dellimg.md](dellimg.md)。

## 快速流程（六步）

下面六步给出最短使用路径；详细说明与全部边界见后续章节。

1. **确认平台与 CPU**：Dell PowerEdge 13G + Xeon E5 v3，且 CPUID 为 `306F2`、`306F3` 或 `306F4`（第 2、3 章）。
2. **下载工具与默认驱动**：从 [Release v0.2.0](https://github.com/physicsdolphin/E5V3-TurboEdge-unlocker/releases/tag/v0.2.0) 下载 `dellimg`（Windows 或 Linux zip）与默认 `turboedge-dxe.ffs`（第 7.1 节）。
3. **校验 SHA-256 并备份原始 BIOS**：用发布资产中的 `SHA256SUMS.txt` 核对下载文件，并备份官方包/芯片读出原始镜像（第 6 章）。
4. **修改 BIOS 镜像**：用 `dellimg <官方包> --ffs turboedge-dxe.ffs --out r730.bin` 等命令变换镜像（第 8.2 节）。
5. **校验成品镜像**：运行 `dellimg verify <out.bin>`，必须输出 `PASS`（第 9 章）。
6. **刷写并验证首次启动**：按第 10 章通过外部 SPI 编程器离线刷写裸镜像，按第 11 章确认首次启动与 OS 内参数生效。

## 1. 开始之前

### 1.1 先确认你属于哪一类用户

| 你的情况 | 适用功能 | 阅读路径 |
|---|---|---|
| Dell PowerEdge 13G + Xeon E5 v3，想使用默认验证预设 | Turbo Unlock、FIVR/SVID 降压、uncore 调节 | 按本指南第 2–11 章顺序执行；从 Release 下载 `dellimg` 与默认 `turboedge-dxe.ffs`（R630 基线预设；见第 7.1 节） |
| Dell 13G + E5 v3，想自定义参数或从源码构建 | 同上，自定义驱动参数 | 第 7 章自定义 `bake`/`tune`，其余章节相同；参数全表见 [dellimg.md](dellimg.md) |
| 想让 13G / 12G / 11G 支持从 NVMe 启动（原厂 BIOS 不支持从任意 NVMe 启动） | 插入 `NvmExpressDxe`：13G 可与解锁/降压同时使用；12G/11G 仅 NVMe 插入，**不涉及解锁/降压** | 第 2–6、8–11 章的 NVMe 流程；13G 若要同时解锁则照常加 `--ffs`；12G/11G 跳过 `--ffs`、`--fit-patch` 与解锁参数 |
| 兼容的非 Dell X99 主板（正常启动解锁） | DXE 驱动 `turboedge-dxe.ffs`（与 Dell 13G 同一套驱动与参数），手动注入 DXE 卷 | 第 7 章获取/构建驱动产物、第 8.3 节非 Dell 主板流程、第 12 章；不属于 Dell 镜像管线 |
| 兼容的非 Dell X99 主板（需要 S3 唤醒后保持参数） | 可选使用 PEI 模块 `turboedge-pei.ffs`（IA32；也可只用 DXE 或两者同装） | 第 7 章获取/构建驱动产物、第 8.3 节非 Dell 主板流程、第 12 章；PEI 真机 S3 resume 验证待社区回报 |

**不支持的范围：**

* **Xeon E5 v4**（Broadwell-EP，CPUID 406F1）不支持 Turbo Unlock/降压；驱动检查 CPUID 后会拒绝执行。E5 v4 可用于 13G 的应急启动恢复（第 5 章与第 12 章）。
* **12G/11G** 只支持 NVMe 启动相关功能；其 BIOS 镜像不被用于 Turbo Unlock/降压，NVMe 功能与超频机制无关。
* **非 Dell 主板**：不走 Dell 镜像管线；非 Dell X99 可用 `turboedge-dxe.ffs`（手动注入 DXE 卷，正常启动解锁）与/或可选的 `turboedge-pei.ffs`（手动注入 PEI 卷，覆盖 S3 resume），均需自行移除 306F2 微码；PEI 真机 S3-resume 验证尚未完成。

### 1.2 需要的工具与材料

* 从 support.dell.com 下载的**官方** Dell BIOS 升级包（`.exe` / `.BIN`）或 `.hdr` / 芯片读出镜像；固件始终留在你的机器上处理（`dellimg` 是本地工具）。
* `dellimg` 可执行文件与对应驱动产物：从 Release 下载预编译版本（第 7.1 节），或从源码构建（第 7.2 节）。默认 DXE 驱动为 `turboedge-dxe.ffs`（非 Dell X99 同样可用；若要用 PEI 覆盖 S3 resume 则另需 `turboedge-pei.ffs`）。
* 13G 刷写所需的**外部 SPI 编程器**（如 CH341A + 夹具）以及拆机工具（修改镜像无法通过 iDRAC Normal Firmware Update 或厂商在线升级流程刷入；见第 5、10 章）。
* 用于保存原始镜像备份的独立存储介质。
* 只有从源码构建或自定义编译驱动时才需要 Rust 工具链（`cargo` / `rustup`）；构建 PEI 模块另需执行 `rustup target add i686-unknown-uefi`。使用预编译 Release 产物不需要 Rust。

### 1.3 总工作流

```text
官方 Dell 升级包 (.exe/.BIN) / payload/*.hdr / 芯片读出镜像
        │   dellimg <input> --out <out.bin> [transforms...]
        ▼
   提取 4/8/16 MiB BIOS 镜像
        │   13G + E5 v3：--ffs 注入 turboedge-dxe.ffs（隐含 --fit-patch）；可选 --nvme N 插入 NVMe 驱动
        │   12G/11G：--nvme 4（仅 NVMe 启动）
        ▼
   变换后的裸镜像 ── dellimg verify <out.bin> ──> PASS
        │
        ▼
   SPI 编程器离线刷写裸镜像（先完成第 5、6 章的安全与备份步骤）
```

## 2. 识别服务器型号与代际

Dell PowerEdge 的 BIOS 与机型代际强相关；**解锁/降压只适用于 13G + E5 v3**。

| 代际 | 项目中的定位 | 示例 / 说明 |
|---|---|---|
| **13G**（Rx30 / 同门机型） | Turbo Unlock、FIVR/SVID 降压、uncore 调节；也可用 `dellimg --nvme` 插入 NVMe 驱动（原厂 BIOS 不支持从任意 NVMe 启动） | R430 / R530 / T430、R630 / R730 / R730xd、T630、M630 / FC630、FC430、C4130、C6320 及同门机型。KM6P8 固件为 R630/R730/R730xd 共用（真机验证机自报型号 R730） |
| **12G**（Rx20） | 仅 NVMe 启动支持（`NvmExpressDxe` 插入）；**不参与解锁/降压** | 老式 BIOS + EFIL UEFI 兼容层。验证覆盖包含 R720/R720xd（R720xd 与 R720 共用包）、R620/T620、R420/R320/R520 等；XC720xd 无独立 BIOS 条目 |
| **11G**（Rx10） | 仅 NVMe 启动支持；**不参与解锁/降压** | 老式 BIOS + EFIL UEFI 兼容层。验证覆盖含 8 个 11G 产品；PE VRTX 使用 M520/M620/M820 刀片包 |
| **非 Dell X99 平台** | DXE 驱动路径（`turboedge-dxe.ffs`，与 13G 同一驱动）与可选的 PEI 模块路径（`turboedge-pei.ffs`，IA32，覆盖 S3 resume） | 面向兼容的 32 位 PEI core 的非 Dell 主板；需手动 UEFITool 注入相应卷，不属于 Dell `dellimg` 镜像管线 |

识别方法：

* 查看机箱型号标签、BIOS 启动画面或系统管理界面中的型号 / 服务标签。
* 注意共享固件包：KM6P8 为 R630 / R730 / R730xd 共用；R720xd 与 R720 共用包；R620/T620 2.9.0 等共享镜像。请以 Dell 支持站为你机器列出的产品与 BIOS 包为准。
* 若 BIOS 启动横幅型号行显示 `TurboEdge` 而不是 `PowerEdge`，说明该镜像已经使用了默认开启的 `--brand` 变换（`--no-brand` 可保持原样）。

## 3. 识别 CPU 与 CPUID

本项目通过 CPUID 判断处理器是否受支持：

| 处理器 | CPUID（CPUID leaf 1 的 EAX） | 支持状态 |
|---|---|---|
| Intel Xeon E5 v3（Haswell-EP）量产步进 | `306F2` | 支持 Turbo Unlock/降压/uncore |
| Intel Xeon E5 v3（Haswell-EP）ES/QS 步进 | `306F3` / `306F4` | 支持（门槛与 freecableguy/v3x4 一致，三项均放行） |
| Intel Xeon E5 v4（Broadwell-EP） | `406F1` | **不支持** Turbo Unlock/降压；驱动检查 CPUID 后礼貌拒绝 |

检查方法：在 BIOS 系统信息、操作系统或 CPU 识别工具中确认处理器型号为 **E5-… v3**，并核对其 CPUID 为 `306F2`、`306F3` 或 `306F4`。只要不是这三个 Haswell-EP CPUID（例如 E5 v4 的 `406F1`），不要尝试解锁/降压。

被擦除的微码是 **Haswell-EP 家族**（306F2/F3/F4）；Broadwell（406F1）微码原样保留——这正是 E5 v4 在修改过的 13G 固件下可以启动当应急恢复 CPU 的原因，而不是因为 v4 支持解锁。

## 4. 检查 BIOS 兼容性

### 4.1 获取官方包

从 support.dell.com 下载对应机型的官方 BIOS 升级包，并保留原始文件。验证用的 13G 官方包在 Dell 支持站下载后 SHA-256 与官网核对一致；请使用官方包作为修改输入，不要使用来源不明的第三方修改镜像作为基线。

`dellimg` 按**内容**而不是扩展名识别输入：官方 Windows `.exe` 安装包、Linux `.BIN`（带 tar.gz 的 shell 脚本）、`payload/*.hdr`、带 `$RBU` 包装的 `.BIN`、裸 4/8/16 MiB 镜像均可；没有变换时输出就是提取出的镜像。

### 4.2 13G + E5 v3 的固件前条件

对 13G 产品线 167 个 BIOS 版本（1.0.x–2.19.0）的静态检查 **167 / 167** 通过：镜像包含双压缩 DXE 卷、`CpuMpDxe` 提供驱动等待的 MP Services 协议、存在带 FIT 表项的 Haswell-EP 补丁微码、且卷内有足够空间放入驱动。完整前置条件表与各版本数据见 [validation.md](validation.md) 第 6 节。

**第一次刷写建议：** 使用与验证镜像最接近的版本——R630 / R730 / R730xd 或 R430 的 **2.19.0**（对应官方包如 `BIOS_KM6P8_WN64_2.19.0.EXE`、`BIOS_PVDNH_WN64_2.19.0.EXE`）。

### 4.3 与验证镜像的静态差异

13G 的 167 个版本中有 105 个与 R630 2.19.0 的 MSR 寄存器引用指纹相同，其余 62 个存在部分模块引用差异。这些是静态指纹（同一模块内 `wrmsr`/`rdmsr` 附近的 MSR 立即数），**不是运行追踪，也不属于硬件测试**。完整差异清单与逐项数字见 [validation.md](validation.md) 第 8 节。首次刷写仍优先使用上面的 2.19.0 版本。

### 4.4 12G/11G 的 BIOS 与 NVMe 启动

12G（Rx20）和 11G（Rx10）的 BIOS 是带 EFIL UEFI 兼容层的老式固件，原生不认识 NVMe 硬盘；用 `dellimg --nvme 4` 插入 `NvmExpressDxe` 后可从 PCIe NVMe 硬盘（转接卡、U.2 背板均可）原生启动操作系统。12G/11G **不参与解锁/降压**；200 个包 / 123 个唯一镜像的 NVMe 插入与结构验证 **200/200** 通过。详细覆盖范围、EFIL 布局与重压缩回填规则见 [validation.md](validation.md) 第 7、11 节。

**13G + E5 v3 同样支持 NVMe 插入：** 13G 原厂 BIOS 不支持从任意 NVMe 硬盘启动；`dellimg --nvme 5`（或其他 `NvmExpressDxe` 变体）可向 13G 镜像插入 NVMe 驱动，既可单独使用，也可与 `--ffs` 解锁驱动在同一次变换中完成（见第 8.2 节）。13G 全系 167 个版本在 `--nvme 5 --ffs` 完整管线下 167/167 通过；真机 NVMe 刷写验证记录为 R720（12G），其余为固件管线/结构验证。

## 5. 理解修改与恢复路径

在修改或刷写之前，先理解哪些改动是持久的镜像修改、哪些是易失的运行时硬件状态，以及三条相互独立的恢复路径。

### 5.1 持久镜像改动与易失运行时状态

| 改动 | 持久性 | 说明 |
|---|---|---|
| Haswell-EP 家族微码擦除（306F2 量产 + 306F3/F4 ES/QS）+ FIT 修复 | **永久微码前置改动**（唯一） | 由 `dellimg --fit-patch` 完成（13G 上 `--ffs` 隐含此步）。这是 Turbo Unlock 所需的唯一永久微码前置改动；406F1（Broadwell）补丁保持不动 |
| TurboEdge DXE/PEI 驱动与 `TECF` 参数块写入镜像 | **持久镜像改动** | 驱动在每次启动时按参数块编程；刷回官方镜像即还原 |
| 13G / 12G / 11G：`NvmExpressDxe` 插入 | **持久镜像改动** | 原厂 BIOS 不支持从任意 NVMe 启动；13G 可与解锁/降压同时使用，12G/11G 仅用于 NVMe 启动、与解锁无关；刷回官方镜像即还原 |
| POST 横幅改名（`--brand`，默认开启） | **持久镜像改动** | 等长原位把平台表 `DpiPlatformIdPei` 里型号行的 `PowerEdge` 改为 `TurboEdge`；`--no-brand` 关闭；刷回官方镜像即还原 |
| FIVR 电压偏移、固定 VCCIN、SVID 屏蔽、uncore 窗口、Turbo 倍频 MSR 设置 | **易失运行时硬件状态** | 写入 mailbox/MSR，重启/复位即清零；每次启动由驱动/PEIM 按参数块重新应用 |
| OC lock（MSR 0x194 bit 20） | **复位前保持** | 置位后在当前启动会话内阻断进一步倍频/电压编程；复位清除，重启可重试 |

**持久性总结：** 唯一的永久微码前置改动是擦除 Haswell-EP 微码家族并修复 FIT；驱动注入、参数块、NVMe 驱动插入与 POST 品牌改名同样是修改后 BIOS 镜像中的持久内容。所有这些镜像改动都可通过刷回官方 BIOS 还原。FIVR、VCCIN、SVID、uncore 与 Turbo 倍频设置是易失的运行时硬件状态，由驱动或 PEIM 重新应用；OC_LOCK 在复位前保持。

FIVR "bug"（SVID 遥测屏蔽）只在 VCCIN **1800 mV** 时生效；其他 VCCIN 值需要**完全断电**后生效，热重启不行。

### 5.2 三条恢复路径（机理独立，不要混为一谈）

```text
                      修改过的 13G BIOS 镜像
                       │
        ┌──────────────┼────────────────────────┐
        ▼              ▼                        ▼
 E5 v4 应急启动   iDRAC BIOS Recovery      SPI 编程器 + 原始备份
 (Broadwell 406F1   (13G 官方恢复路径；      (离线重新刷回
  微码保留 + 驱动     只接受官方镜像)          原始镜像备份)
  CPUID 检查跳过)
```

| 操作 | 结果 |
|---|---|
| 修改镜像 + **iDRAC Normal Firmware Update** | 正常 Dell 固件校验拒绝 |
| 官方镜像 + **iDRAC BIOS Recovery**（Dell 13G） | 可用；只接受官方镜像，可恢复官方 BIOS |
| 修改镜像 + 外部 SPI 编程器 | 可用；按第 10 章离线刷写裸镜像 |
| 原始镜像备份 + 外部 SPI 编程器 | 可用；离线恢复原始备份 |

1. **E5 v4 应急启动恢复（已确立的机制）**
   1. 修改过的 13G BIOS 移除 Haswell-EP 微码家族：CPUID `306F2/F3/F4`。
   2. Broadwell 微码家族（包括 CPUID `406F1`）保留。
   3. TurboEdge 驱动在执行解锁序列前检查 CPUID。
   4. 因此 E5 v4 处理器不会执行 Haswell-EP 解锁路径。
   5. 装上一颗受支持的 E5 v4 处理器，系统即可在修改过的固件下启动。
   6. 启动后用它刷回官方 BIOS 镜像，或重新配置修改（例如降低降压参数后重刷）。

   这适用于降压过多导致死机等场景，范围限于本文档描述的 13G 实现；**不是任意主板或固件故障的通用恢复方案**。

2. **Dell 13G 的 iDRAC BIOS Recovery（官方 BIOS 恢复）**
   Dell PowerEdge 13G 提供通过 iDRAC 带外管理的 **iDRAC BIOS Recovery** 路径；它只接受官方 BIOS 镜像，因此可用于重新刷新最新版官方 BIOS 来恢复/救砖。它与 **iDRAC Normal Firmware Update**（正常固件更新，会拒绝修改过的镜像）是不同操作：修改过的镜像不能通过正常固件更新校验，**不代表 iDRAC BIOS Recovery 不可用**，也不代表修改镜像可以通过正常更新上传。请区分：
   * **iDRAC Normal Firmware Update**：拒绝修改过的镜像（正常 Dell 固件校验失败）；
   * **iDRAC BIOS Recovery**：可用，只接受官方镜像，用于恢复官方 BIOS；
   * **外部 SPI 编程器**：另一条独立路线，可安装修改后的裸镜像，也可恢复原始备份（见下）。

3. **SPI 编程器（独立路线）**
   用外部 SPI 编程器离线刷写：拆下主板，在背面找到 BIOS 芯片（SOP-16 封装），用 CH341A + 夹具离线刷写。它既可用于安装修改后的**裸镜像**，也可用原始镜像备份恢复原始固件。这是与 iDRAC BIOS Recovery、E5 v4 应急启动相互独立的第三条路线。

## 6. 备份原始固件

在任何修改或刷写之前：

1. **保留原始官方包与提取出的原始镜像**：不要覆盖原始文件；把备份放到独立存储介质。
2. **最好保留芯片读出的完整原始镜像**：真机验证中的 R730 镜像即由该机自己的芯片读出构建，保留了 NVRAM 设置。芯片读出文件可直接作为 `dellimg` 输入做增量修改（`dellimg` 按内容识别）。下面为 Bash（Linux / Git Bash）示例：
   ```bash
   d=tools/dellimg/target/release/dellimg        # Windows 加 .exe
   $d R730_CHIP_READOUT.BIN --ffs my.ffs --no-brand --out modded.bin && $d verify modded.bin
   ```
   （这只是一个示例：`my.ffs` 换成第 7 章得到的驱动 FFS；`--no-brand` 保留原 POST 横幅。）
3. **确认备份可读且保存完好**；把原始备份与修改后的镜像分开保存，并记录对应的机型和 BIOS 版本。

> 恢复时 SPI 编程器路线依赖这份原始备份；没有备份不要继续修改。

## 7. 获取或构建驱动产物

驱动本身没有命令行：配置是一个 336 字节参数块（`TECF` v7，带校验和，8 路 slot），开机读回；损坏的块让驱动变成空操作。旧 v6 双路驱动（96 字节块）仍被 `tune`/`params` 支持和显示。

预编译 Release 产物可以直接使用；只有需要自定义编译或从源码复现时才需要 Rust 工具链。请区分三种情况：

* **预编译 `dellimg` 可执行文件**：从 GitHub Release 下载对应平台 zip，解压即用；
* **预编译默认 FFS 驱动**：从 GitHub Release 下载现成的 `turboedge-dxe.ffs`（以及可选的 `turboedge-pei.ffs`）；
* **自定义驱动/参数化 FFS**：用 `tune` 基于下载的 FFS 模板改写 `TECF` 参数块（不需要编译器），或用 `bake` 从源码编译新驱动（需要 Rust 工具链）。

### 7.1 下载预构建 Release 产物

当前 Release 为 [v0.2.0](https://github.com/physicsdolphin/E5V3-TurboEdge-unlocker/releases/tag/v0.2.0)。发布资产包括：

| 资产 | 用途 |
|---|---|
| `dellimg-x86_64-pc-windows-msvc.zip` | Windows 版 `dellimg.exe` |
| `dellimg-x86_64-unknown-linux-musl.zip` | Linux 版 `dellimg` |
| `turboedge-dxe.efi`、`turboedge-dxe.ffs` | 默认 DXE 驱动（**真机验证过的 R630 基线预设**） |
| `turboedge-pei.efi`、`turboedge-pei.ffs` | 可选 IA32 PEI 模块（非 Dell 主板 / 覆盖 S3 resume） |
| `turboedge.efi` | UEFI 运行时工具：同卷 `\turbo-unlock.ini` 全多路执行 + OS chainload；Shell 诊断与命令行调参 |
| `turbo-unlock.ini` | 同卷根目录 INI 模板 |
| `SHA256SUMS.txt` | 全部发布资产的 SHA-256 |

v0.2.0 资产已原位重建并重新上传以包含 18 通道 `bins` 修复；请使用当前发布资产，不要使用 v0.1.0 的旧校验和或产物。**必须校验 SHA-256：** 使用前用发布资产中的 `SHA256SUMS.txt` 核对下载文件；哈希不匹配的产物不要使用。

**`dist/` 目录说明：** 仓库不提交 `dist/` 目录（`.gitignore` 排除 `*.efi`、`*.ffs`、`*.bin`）。`dist/` 只是本地工作/构建目录；你可以自行创建它来存放下载或构建产物，或把下面示例中的 `dist/` 替换为实际路径。

**Windows PowerShell（下载、解压与校验）：**

```powershell
New-Item -ItemType Directory -Force .\dist | Out-Null

Invoke-WebRequest -Uri "https://github.com/physicsdolphin/E5V3-TurboEdge-unlocker/releases/download/v0.2.0/SHA256SUMS.txt" -OutFile .\dist\SHA256SUMS.txt
Invoke-WebRequest -Uri "https://github.com/physicsdolphin/E5V3-TurboEdge-unlocker/releases/download/v0.2.0/dellimg-x86_64-pc-windows-msvc.zip" -OutFile .\dist\dellimg-x86_64-pc-windows-msvc.zip
Invoke-WebRequest -Uri "https://github.com/physicsdolphin/E5V3-TurboEdge-unlocker/releases/download/v0.2.0/turboedge-dxe.ffs" -OutFile .\dist\turboedge-dxe.ffs

Expand-Archive .\dist\dellimg-x86_64-pc-windows-msvc.zip -DestinationPath .\dist -Force
# 解压得到 .\dist\dellimg.exe

# 用 SHA256SUMS.txt 核对 SHA-256
$sums = Get-Content .\dist\SHA256SUMS.txt
foreach ($f in @("dellimg-x86_64-pc-windows-msvc.zip", "turboedge-dxe.ffs")) {
    $expected = ($sums | Where-Object { $_ -match " $([regex]::Escape($f))$" }).Split()[0]
    $actual = (Get-FileHash ".\dist\$f" -Algorithm SHA256).Hash.ToLower()
    if ($actual -ne $expected) { throw "SHA-256 mismatch: $f" }
}
```

**Linux（Bash，下载、解压与校验）：**

```bash
mkdir -p dist && cd dist
base=https://github.com/physicsdolphin/E5V3-TurboEdge-unlocker/releases/download/v0.2.0
curl -LO "$base/SHA256SUMS.txt"
curl -LO "$base/dellimg-x86_64-unknown-linux-musl.zip"
curl -LO "$base/turboedge-dxe.ffs"
unzip dellimg-x86_64-unknown-linux-musl.zip
chmod +x dellimg
grep -E ' (dellimg-x86_64-unknown-linux-musl\.zip|turboedge-dxe\.ffs)$' SHA256SUMS.txt | sha256sum -c -
```

**发布资产 SHA-256（与 Release 的 `SHA256SUMS.txt` 一致）：**

| 文件 | sha256 |
|---|---|
| `dellimg-x86_64-pc-windows-msvc.zip` | `94d4d4ed2c6f5e31fbd5961aa8965079bc2e94cf4bb5bc9d4d9a25adec9c675b` |
| `dellimg-x86_64-unknown-linux-musl.zip` | `ae3ea57d7f9e417ce93111a42dcb5a0b3703f222eb29ec61a457e984ba411e0d` |
| `turboedge-dxe.efi` | `610cb25324696e99b7ee646fc5c18072c7587eb5d30abd298ba98b35b553d5be` |
| `turboedge-dxe.ffs` | `28dc05a1bd7069d029e167fbbab3f4480c1ca4c1f26534436c13186f52e12b74` |
| `turboedge.efi` | `4e2dc71f2632bccec56494337a7d60d3f6e7ea9fc1cfc7a9d7fd9089dddfe9bd` |
| `turboedge-pei.efi` | `75ea708521fb7f845133b3a26dc22d4686391088d758b2be053914e5003f7dd1` |
| `turboedge-pei.ffs` | `457ab9eee1edcf6c776e9d70f88a5674fd8dc7056556c62ef20f41c5e1d138fd` |
| `turbo-unlock.ini` | `8aa642ebeb423996b6a4bed3895ef70f26f6634699654edcbde0186cc4e74735` |

相同源码必得相同字节；带其他参数的驱动恰好只差参数块 + 8 字节时间戳。预编译 `turboedge-dxe.ffs` 只携带默认 R630 参数；需要自定义参数时用第 7.3 节的 `tune`（无需编译器）或 `bake`。

### 7.2 从源码构建（可选）

需要 Rust 工具链（`cargo` / `rustup`）。在仓库根目录执行以下 Bash 命令（Linux / Git Bash；Windows 可在 Git Bash 中执行，或使用对应的 PowerShell 命令）：

```bash
# 宿主机单元测试：turboedge-core 43 个，dellimg 39 个
cargo xt
cargo test --manifest-path tools/dellimg/Cargo.toml

# 构建 UEFI 前端（.cargo/config.toml 里的别名）；构建可复现
cargo uefi          # target/x86_64-unknown-uefi/release/turboedge-dxe.efi + turboedge-efi.efi
rustup target add i686-unknown-uefi
cargo pei           # target/i686-unknown-uefi/release/turboedge-pei.efi（IA32 PEIM，非 Dell 主板用）

# 构建镜像工具
cargo build --release --manifest-path tools/dellimg/Cargo.toml
d=tools/dellimg/target/release/dellimg            # Windows 加 .exe
```

`bake` 构建驱动时使用隔离的 `target/bake` 目录，参数环境永远不会污染共享缓存；相同源码必得相同字节（`/Brepro`）。

### 7.3 带参数构建或改写参数块

驱动（DXE 与 PEI）使用同一套参数语法和默认值，带参 FFS 有两种等价做法（下面示例中的 `dist/` 指第 7.1 节创建的本地工作目录）：

```bash
$d bake dist/turboedge-dxe.ffs                    # 默认 = 真机验证过的 R630 预设
$d bake my-driver.ffs -- core -50 cache -30 vccin 1850 uncore 12 33 beep low
$d tune dist/turboedge-dxe.ffs my-driver.ffs -- core -50 cache -30 vccin 1850 uncore 12 33
```

* `bake`：带参数编译 TurboEdge DXE 并包进 FFS（需要仓库源码；产 v7 参数块 / 8 路 slot）。`--repo <dir>` 指定源码仓库位置（默认上溯当前目录）。
* `tune`：不需要编译器；读模板 FFS，只重写 `TECF` 参数块及其校验和，其余与 `bake` 产出逐字节相同。v7 模板写回 v7（336 字节，8 路）；旧 v6 双路模板（96 字节节区装不下 336）写回 v6 并拒绝 `cpu3`..`cpu8`——8 路参数请 `bake` 新驱动。
* `dellimg params <file>` 查看任意驱动/镜像当前携带的参数。

常用参数示例（完整参数表、值域与 `TURBOEDGE_*` 环境变量见 [dellimg.md](dellimg.md)）：

```bash
# 复现验证机配置（逐核心数倍频档位 + 双路独立 uncore + beep）
$d tune dist/turboedge-dxe.ffs my.ffs -- \
    bins 37,37,36,36,35,35 bins2 34,34,33,33,32,32 uncore 30 30 uncore2 10 35 beep low

# 4 路 R930 / 8 路板：每路自己的参数（默认全部镜像第 1 路）
$d tune dist/turboedge-dxe.ffs r930.ffs -- \
    bins 36,35,34,33,32,31,30,29,28 bins2 34,33,32,31,30 core2 -40 cpu4 off cpu8 custom core8 -20 uncore8 12 33

# 非 Dell X99：PEI 模块（可选，覆盖 S3 resume；DXE 产物同样可用，供 UEFITool 注入 DXE 卷）
$d bake --pei dist/turboedge-pei.ffs
$d bake --pei dist/turboedge-pei.ffs -- core -50 uncore 12 33
$d tune dist/turboedge-pei.ffs pei.ffs -- core -50 uncore 12 33
$d params dist/turboedge-pei.ffs
```

参数语义规则（详见 [dellimg.md](dellimg.md)）：

* 不带路号的旋钮作用于第 1 路；带路号的旋钮（`core3`、`turbo5`…，路号 2..8）只作用该路并隐含该路 `custom`。
* 未单独寻址的路**镜像第 1 路**（`cpu2..cpu8` 默认 `same`）；板子上实际在位的路由驱动开机枚举决定——2 路机器上 slot 3..8 自然闲置。
* 未提到的旋钮保持模板原值（`tune`）或默认值（`bake`）；越界一律拒绝，不做钳制。
* 同一组参数也是 `cargo dxe` / `cargo pei` / `dellimg bake` 的环境变量 `TURBOEDGE_*`；`dellimg params` 打印确切集合。
* 默认值（真机验证过的 R630 预设）：`core` = −25 mV，`cache` / `sa` = 0，`vccin` = 1800 mV，`svid` = on，`uncore` / `ratio` / `ring` / `bins` 未设置，`cpu2..cpu8` = same，`turbo` / `lock` = on / on，`beep` = off。

**PEI 产物注意：** PEI 与 DXE 使用相同的参数语法与 `TECF` v7 块格式，但它们是两个独立产物，各自 `bake`/`tune`（FFS 容器与目标不同，参数块不可直接从 DXE 产物搬到 PEI 产物使用）。`bake --pei` 编译 `turboedge-pei`（`i686-unknown-uefi`，需要先 `rustup target add i686-unknown-uefi`）并打包成 PEIM FFS（type `0x06`）；`pack` 包装 DXE 驱动 FFS（type `0x07`，DEPEX 仅 MP Services），`pack-pei` 包装 PEIM FFS（type `0x06`，PEI depex 为两个 MP-services PPI 的 OR）。`tune` 对 PEIM 模板同样适用（类型无关，按 `TECF` 定位）。

## 8. 修改 BIOS 镜像

### 8.1 修改前检查清单

* 已确认机型/代际、CPU 与 CPUID 符合第 2、3 章；
* 已阅读第 5 章恢复路径；
* 已完成第 6 章原始固件备份；
* 已获取或构建驱动产物并确认参数（默认预设或自定义 `tune` 结果）；
* 已了解修改过的镜像不能通过 **iDRAC Normal Firmware Update** / 正常 Dell 固件更新流程，安装修改镜像走外部 SPI 编程器（第 10 章）。

### 8.2 13G + E5 v3 修改流程

```text
官方 Dell 包 / .hdr / 芯片读出镜像
        │
        │  dellimg <input> --out <out.bin> [--nvme N] --ffs <driver.ffs>
        │      ├─ --fit-patch：擦 306F2/F3/F4 微码并修 FIT（--ffs 在 13G 隐含）
        │      ├─ --ffs：插入 TurboEdge DXE（默认卷 2；放不下自动尝试其他卷）
        │      ├─ --nvme N：插入 NvmExpressDxe 变体（已有 NvmExpressDxe 先移除）
        │      └─ --brand / --no-brand：POST 横幅型号行改名（默认开启）
        ▼
   重新压缩 / 修复校验和 / 写回裸镜像
        │  dellimg verify <out.bin>
        ▼
   PASS → 按第 10 章刷写
```

13G 原厂 BIOS 不支持从任意 NVMe 启动；下面的 `--nvme` 选项可单独使用（只加 NVMe 驱动、不涉及解锁），也可与 `--ffs` 解锁驱动同时使用。`--nvme` 默认使用变体 `5`（12G/11G 使用 `4`）。

以下 Bash 示例适用于 Linux / Git Bash，并假设 `$d` 指向 `dellimg`（从源码构建时为 `tools/dellimg/target/release/dellimg`；使用 Release 二进制时指向解压出的 `dellimg`）。Windows PowerShell 示例见本节末尾。

**R630 / R730 / R730xd（与验证镜像共用 KM6P8 固件）：**

```bash
$d BIOS_KM6P8_WN64_2.19.0.EXE --ffs dist/turboedge-dxe.ffs --out r630.bin
```

**R430 / R530 / T430（示例同时插入 NVMe 驱动到卷 1）：**

```bash
$d BIOS_PVDNH_WN64_2.19.0.EXE --nvme 5 --ffs dist/turboedge-dxe.ffs --ffs-fv 1 --out r430.bin
```

**R730 同时插入 NVMe 驱动（原厂 BIOS 不支持从任意 NVMe 启动；可与解锁同时执行）：**

```bash
$d BIOS_KM6P8_WN64_2.19.0.EXE --nvme 5 --ffs dist/turboedge-dxe.ffs --out r730.bin
```

**使用自定义参数驱动（先 `tune` 再注入）：**

```bash
$d tune dist/turboedge-dxe.ffs my.ffs -- \
    bins 37,37,36,36,35,35 bins2 34,34,33,33,32,32 uncore 30 30 uncore2 10 35 beep low
$d BIOS_KM6P8_WN64_2.19.0.EXE --ffs my.ffs --out r730.bin && $d verify r730.bin
```

**4 路 R930 / 8 路板（示例；4 路/8 路机多路硬件验证尚未完成，参数块 v7 仅结构级测试）：**

```bash
$d BIOS_R930_WN64_2.5.2.EXE --ffs r930.ffs --out r930.bin && $d verify r930.bin
```

**从芯片读出镜像增量修改（保留 NVRAM 设置）：**

```bash
$d R730_CHIP_READOUT.BIN --ffs my.ffs --no-brand --out modded.bin && $d verify modded.bin
```

**12G/11G 仅 NVMe 启动（无解锁/降压）：**

```bash
$d BIOS_XXX_WN64_2.9.0.EXE --nvme 4 --out r720.bin && $d verify r720.bin
```

（`BIOS_XXX_WN64_2.9.0.EXE` 为占位示例，请替换为对应机型的官方包；12G/11G 使用 `--nvme 4`，13G 默认示例使用 `--nvme 5`。13G + E5 v3 同样支持 `--nvme` 插入；原厂 BIOS 不支持从任意 NVMe 启动。）

**`dellimg` 变换与行为说明：**

* 输入按内容识别：官方 `.exe` / `.BIN` / `payload/*.hdr` / 带 `$RBU` 包装的 `.BIN` / 裸镜像；没有变换时输出 = 提取结果。已处理过的镜像可以再喂回来增量操作（顺序任意、分步与一次执行等价）。
* `--nvme 5|4|small|min`：插入指定 `NvmExpressDxe` 变体；镜像里已有的任何 `NvmExpressDxe` **先移除**再插入。变体差异见 [tools/nvmexpressdxe/README.md](../tools/nvmexpressdxe/README.md)。
* `--nvme-fv <N>` / `--ffs-fv <N>`：接收 `--nvme` / `--ffs` 的卷。13G 默认 `--nvme-fv 1`、`--ffs-fv 2`；13G 中 1、2、… 是压缩 DXE 卷，0 是外层 FV；12G/11G EFIL 镜像中 1、… 是内嵌 DXE 卷（通常只有卷 1，`--ffs-fv` 默认 1）。
* `--ffs <path>`：插入驱动 FFS。镜像里已有 TurboEdge DXE 时，先列出其参数，确认后替换（`--yes` 跳过询问；退出码 `3` 表示已有 TurboEdge DXE 未被替换）。13G 上隐含 `--fit-patch`。`--ffs` 收到 PEIM 会明确拒绝（Dell 镜像不需要 PEI 模块）。
* `--fit-patch`：13G：擦除 Haswell-EP 家族微码（306F2 量产 + 306F3/F4 ES/QS）+ 修复 FIT 表（仅 13G；`--ffs` 隐含此步）。这是 Turbo Unlock 所需的唯一永久微码前置改动；驱动/参数块/NVMe 插入/品牌改名同样是镜像中的持久改动，刷回官方镜像全部还原；406F1 补丁不动。
* `--brand` / `--no-brand`：平台表（`DpiPlatformIdPei`，POST 横幅型号行的字符串来源）里 `PowerEdge` → `TurboEdge`，等长原位覆写，**默认开启**；`--no-brand` 保持原样。其余任何模块的字符串一律不动（包括 PK 证书里的 ASCII "Dell UEFI PK PowerEdge"）。
* `--hdr-out <path>`：额外写出改后的 `$RBU` `.hdr` 包装（原始头 + 改后镜像 + 原始尾），需要输入本身带 `$RBU` 包装。**Dell 签名失效——请刷裸镜像，别指望厂商升级流程接受 `.hdr`**。
* `--nvme-dir <dir>`：`NvmExpressDxe` 变体目录（默认自动发现当前目录或可执行文件上溯路径里的 `tools/nvmexpressdxe`）。
* `--yes`：替换已有 TurboEdge DXE 时不再询问（脚本模式）。
* `--extract`：显式无变换（等价于省略所有变换），只提取。
* `bake` / `tune` / `pack` / `pack-pei` / `params` / `info` / `verify`：完整说明与退出码（`0` 成功、`1` 错误、`2` 用法错误、`3` 已有 TurboEdge DXE 未被替换）见 [dellimg.md](dellimg.md)。

**卷放置与回填规则：**

* **13G**：文件进入你指定的卷；该卷放不下时自动尝试下一个有空间的卷（另一个压缩 DXE 卷，再不行外层 FV），并在输出里注明。默认参数下 13G 的实测落位：`NvmExpressDxe_5` 在 147 个版本进卷 1、20 个版本进卷 2（卷 1 太小）；TurboEdge 驱动在 144 个版本进卷 2（验证过的落位）、21 个版本进卷 1（卷 2 几乎满）、2 个版本进外层卷（M630 2.1.5 与 2.18.1，放入 NVMe 驱动后没有压缩卷还有空间）。
* **12G/11G EFIL**：改后的 DXE 卷必须重压缩回原描述符槽——新压缩流**不得大于**旧流，槽内剩余空间填 `0xFF`；EFIL 总大小、`Efildr64` 模块大小、末尾 `0x20000` 字节 boot block 全部保持不变。实测全系列流余量 0x23ce..0x438a，改后最小自由空间 0x356b0（详见 [validation.md](validation.md)）。
* **幂等**：重复的变换会被报告（`ALREADY DONE`）而不是重做——相同的 `NvmExpressDxe`、已擦除的 306F2、逐字节相同的 TurboEdge DXE 都让镜像原样通过。镜像里**永远不会**出现两个 TurboEdge DXE。分步做与一次做完产出相同镜像（顺序任意）。

**诊断命令：**

```bash
$d info r730.bin          # 镜像构成：架构、卷布局、已做变换、驱动参数；不改任何东西
$d info --tsv r730.bin    # 制表符格式（表头 INFO_TSV_HEADER）便于脚本处理
$d params r730.bin        # 镜像内 TurboEdge 驱动当前携带的参数
$d params my.ffs          # 单个驱动 FFS 的参数
```

**Windows PowerShell 示例（使用第 7.1 节解压的预编译 `dellimg.exe`）：**

```powershell
$d = ".\dist\dellimg.exe"

& $d BIOS_KM6P8_WN64_2.19.0.EXE `
    --ffs .\dist\turboedge-dxe.ffs `
    --out .\r730.bin

& $d verify .\r730.bin
& $d info .\r730.bin
& $d params .\r730.bin
```

PowerShell 中调用可执行文件使用 `& $d`，续行符是反引号（`` ` ``），不是 Bash 的反斜杠；不要直接把 Bash 的变量赋值或 `\` 续行复制到 PowerShell。其他变换选项（`--nvme 5`、`--brand` / `--no-brand` 等）与 Bash 示例相同。

### 8.3 非 Dell X99 主板（DXE 与 PEI 模块路径）

`turboedge-dxe.ffs` 与 `turboedge-pei.ffs` 都不属于 Dell `dellimg` 镜像管线，面向**手动改装的非 Dell 主板**（X99 工作站等）。**非 Dell X99 同样适用 DXE 驱动方案**：把 `turboedge-dxe.ffs` 注入 DXE 卷后，正常启动时由 DXE 驱动按参数编程（与 Dell 13G 使用同一套驱动/参数块/默认值）。`turboedge-pei.ffs`（IA32 PEIM）则是可选的补充或替代路径：DXE 驱动只在正常启动被 dispatch，S3 唤醒后整机回到锁死状态；PEIM 在 PEI 阶段跑，每次启动（含 S3 resume）重新应用参数——这是 [v3x4 #9](https://github.com/freecableguy/v3x4/issues/9) 讨论并验证过的方案（上游用 S3TurboTool 的 PEI 模块 + UEFITool 注入），也是 miyconst 指南里单路用户「只注一个 PEI 模块」的用法。

1. **前置微码处理**：与 X99 鸡血改板一致——用微码工具（如 mmtool）移除 306F2 微码；否则驱动/模块按前条件礼貌拒绝（安全空操作）。
2. **注入 DXE 驱动（正常启动方案）**：用 UEFITool 打开 BIOS，把 `turboedge-dxe.ffs` 插入 DXE 卷（与 Dell 13G 同一个 DXE 驱动 FFS；非 Dell 镜像不走 `dellimg --ffs` 的 Dell 镜像管线，使用 UEFITool 手动注入）。正常启动时 DXE 驱动按参数编程；只用 DXE 时 S3 resume 不会重新 dispatch DXE，睡眠唤醒后的参数会在下次正常启动（重启）时重新应用。
3. **注入 PEI 模块（可选，覆盖 S3 resume）**：用 UEFITool 把 `turboedge-pei.ffs` 插入 PEI 卷（Insert after 任意 PEIM）；PEI 卷没有空位时也可以对现有 `PchS3Peim` 做 Replace as is（我们的模块用**自己的 GUID**，不依赖替换位；替换会让平台失去真正的 PCH S3 恢复模块，优先选插入）。可以只用 DXE、只用 PEI，或两者同装。
4. **PEI 与 DXE 同装**：与 `turboedge-dxe.ffs` 同装没有冲突——PEI 先跑，DXE 看到 OC lock 已置位会自动跳过。双产物同装时建议 PEI 版设 `beep off`，免得一声变两声。若只有 AMI anchor PPI 且希望 DXE 在正常启动补齐其余路，见下一条的 `lock off` 说明。
5. **单路/多路**：装有 PI 规范 MP-services PPI（`EE16160A-…`）的板子按 package 逐路编程，与 DXE 驱动同能力；只装 AMI 变体 PPI 的板子按 BSP 只编程第一路——这正是 ser8989 PEI 模块的能力上限。需要 DXE 在正常启动补齐其余路时，注意 DXE 的前条件检查在当前 BSP（socket 0 所在 package）上执行：若 PEI 保持默认 `lock on` 并置位了 socket 0 的 OC_LOCK，DXE 会因前条件失败整体跳过、不会补齐其余路；此时将 PEI 版设为 `lock off`（或另行配置），DXE 才能通过前条件并按完整 v7 参数逐路编程。
6. **Dell 不需要它**：Dell PowerEdge 无 S3（R730 实测 `powercfg /a` 报告 S1/S2/S3/休眠/S0 低电量待机全部“系统固件不支持此待机状态”），因此 Dell 镜像管线不注入 PEI 模块，`dellimg --ffs` 明确拒绝 PEIM。
7. **注意**：IA32 PEIM 在 64 位 PEI core 的固件上不会被 dispatch（X99 时代 AMI 固件几乎都是 32 位 PEI）。真机 S3 验证尚待社区回报；目前 PEI 的构建、FFS 容器与参数管线已验证，但真机 S3 唤醒尚未验证。

## 9. 运行 `dellimg verify`

**每次刷写前务必对要刷的镜像运行 `dellimg verify`**（Bash 示例，Linux / Git Bash）：

```bash
$d verify r630.bin r430.bin
```

`verify` 会重新解析成品镜像，逐项做校验和检查并输出 `PASS` / `FAIL`。只有 `PASS` 才进入刷写；`FAIL` 不要刷。配合 `info` 和 `params` 可确认镜像构成、已做变换与驱动参数：

```bash
$d info r630.bin
$d params r630.bin
```

`verify` 是刷写前检查，不替代第 6 章的原始镜像备份。

## 10. 刷写修改后的固件

> **在开始刷写之前，请再次确认已阅读第 5 章的三条恢复路径并完成第 6 章原始备份、第 9 章 `verify` PASS。** 下面没有把恢复步骤合并成通用流程；请按失败类型选择对应恢复路径。

* **13G（安装修改后的 BIOS 镜像）**：必须拆下主板，在背面找到 BIOS 芯片（SOP-16 封装），用外部 SPI 编程器（CH341A + 夹具）离线刷写**裸镜像**（`--out` 的 `.bin` 输出）。修改过的镜像无法通过 **iDRAC Normal Firmware Update** 的 Dell 固件校验，厂商在线升级流程也不会接受它；安装修改镜像不走 iDRAC 更新/恢复流程。**iDRAC BIOS Recovery** 是独立的官方恢复路径，只接受官方 BIOS 镜像，用于恢复官方 BIOS（见第 5.2 节），不能用于刷入修改镜像。不要使用 `--hdr-out` 生成的 `.hdr` 去刷厂商升级流程（其 Dell 签名已失效）。
* **12G/11G**：同样通过外部 SPI 编程器离线刷写修改后的**裸镜像**；`--hdr-out` 写出的 `.hdr` 签名不再有效，别指望厂商升级流程接受 `.hdr`。
* **非 Dell X99（DXE / PEI 路径）**：按第 8.3 节用 UEFITool 把 `turboedge-dxe.ffs` 注入 DXE 卷（正常启动解锁）和/或把 `turboedge-pei.ffs` 注入 PEI 卷（覆盖 S3 resume），并用微码工具移除 306F2 后得到的修改 BIOS，按该主板/社区的常规 BIOS 刷写方式处理（本指南不另造平台特定的刷写命令）。

## 11. 首次启动与 OS 侧验证

1. **首次启动**：若参数块设置了确认音（`beep low` / `med` / `high`），解锁编程序列成功后会有一声确认音（`off` 为默认静音）。注意双产物（PEI + DXE）同装时建议 PEI 版 `beep off`，避免两声。
2. **确认 BIOS 修改已生效**：
   * 默认 `--brand` 开启时，POST 横幅型号行由 `PowerEdge` 显示为 `TurboEdge`（`--no-brand` 则保持原样）；
   * 系统正常启动，未出现“Loading BIOS Drivers”卡死等异常。
3. **OS 内确认硬件参数**：
   * 全核负载下确认各核心倍频/频率符合配置（默认解锁把所有活跃核心数档位设为熔丝单核最大倍频；`bins`/`ratio`/`ring` 按参数生效）；
   * 如设置了 uncore 窗口，确认 uncore/ring 频率在窗口内（空闲时可降频）；
   * 用监测工具确认 Core/Cache/SA 电压偏移、VCCIN、SVID 行为；
   * 真机验证机上的实例：R730 双 E5-2643 v3（BIOS 2.19.0）逐核心数倍频档位 CPU1 37/37/36/36/35/35、CPU2 34/34/33/33/32/32，单路 SVID 屏蔽 + 单路固定 VCCIN，双路独立 uncore 窗口（一路钉死 30，另一路 10..35 仍可闲时降频），以及核心电压偏置，全部在 OS 内确认生效。
4. **UEFI 运行时工具 / `\turbo-unlock.ini` / OS chainload**：`turboedge.efi`（从 Release 下载，或本地构建输出）可在 UEFI Shell 中做运行时调参与逐路诊断，也可改名放到 `\EFI\BOOT\BOOTX64.EFI` 由固件直接启动：
   * **同卷根目录 `\turbo-unlock.ini`**：把 `turboedge.efi` 与模板 [turbo-unlock.ini](turbo-unlock.ini) 放在同一卷根目录（U 盘根目录）。无参数运行 `turboedge.efi`（或 `turboedge.efi apply` 无参数）会读取该文件，按其中的全部多路参数编程，然后完全按 nv-uefi-unlocker 的 chainload 流程交接操作系统（`LoadImage/StartImage`）：`chain_target` 钉死路径 → 固件 BootOrder（完整卷前缀/bulk 卷扫描、短格式 HD 分区身份+尾节点、短格式 FILE 全卷搜索且本卷最后）→ 内置候选（Windows `bootmgfw`、Ubuntu/Fedora/Debian/Arch 等 shim/grub）→ 其他卷上的通用 `\EFI\BOOT\BOOTX64.EFI`（5 秒任意键中止留 Shell）；选定目标后不再回退其他候选。找不到 `\turbo-unlock.ini` 时按“无参数”继续 chainload；读取/解析/取值/重复键错误则整份拒绝（不写硬件、不 chainload，交还固件启动管理器）。逐路诊断用 `turboedge.efi info`。
   * **INI 语法**：UTF-8（接受 BOM、拒绝 UTF-16 BOM）、CRLF/LF/CR、`#`/`;` 注释、`key = value`；支持全部参数：`core/cache/sa`、`vccin`、`svid`、`uncore`、`ratio`、`ring`、`bins`、`turbo`、`lock`、`beep`，以及 `chainload`、`chain_target`、`chain_target_disk`。裸键作用于全部 8 路 slot（只编程在位 package）；`core2`、`uncore2`、`turbo2` 等后缀或 `[cpu1]`..`[cpu8]` 节可单独指定一路。`svid = on` 未显式给 `vccin` 时自动补 1800 mV（立即生效的 FIVR bug 点）；显式 `vccin = none` 则不自动补，且因无 VCCIN 命令该路 SVID 位被屏蔽。语法/取值/重复键错误会整份拒绝（不写入任何硬件），未知键仅警告忽略。`chainload = off` 让 INI 模式执行完留在 Shell。
   * **命令**：`turboedge.efi info` 只做逐路诊断；`turboedge.efi apply <params...>` 只用命令行参数编程（不 chainload）；`turboedge.efi help` 显示帮助。参数词表与 `bake/tune` 相同（见 [dellimg.md](dellimg.md)）。
   * **验证状态**：INI 解析器有宿主机单元测试；同卷 INI 读取、前条件拒绝与 `LoadImage/StartImage` chainload 回环已在 QEMU/OVMF 冒烟验证，真机验证仍待用户实测（尤其 Shell/非 Shell 启动方式与多卷 chainload 目标）。
5. **运行时限制**：
   * FIVR 偏移是易失的（重启即清零）；OC lock 在复位前保持；锁置位后运行时调参器无法再编程倍频/电压——重启重试。
   * FIVR "bug"（SVID 遥测屏蔽）只在 VCCIN 1800 mV 时生效；其他 VCCIN 值需要**完全断电**后生效，热重启不行。
   * 刷回官方镜像会还原全部持久镜像改动（微码擦除、驱动/参数块、NVMe 驱动、品牌改名）；易失的运行时状态由驱动/PEIM 在启动时重新应用。

## 12. 排障与恢复

| 现象 / 问题 | 原因与处理 |
|---|---|
| 修改后的 BIOS 被 **iDRAC Normal Firmware Update** / 厂商在线升级流程拒绝 | 预期行为：修改镜像无法通过 Dell 正常固件签名校验。安装修改镜像必须拆机用外部 SPI 编程器离线刷写裸镜像；不要刷 `.hdr`（签名失效）。见第 5、10 章 |
| 修改镜像无法通过 **iDRAC Normal Firmware Update**，想恢复官方 BIOS | Dell 13G 的 **iDRAC BIOS Recovery** 路径可用，只接受官方 BIOS 镜像，可用它重新刷新最新版官方 BIOS；这与“修改镜像不能通过正常固件更新校验”是两件事。见第 5.2 节 |
| 刷写中断/失败或刷错导致无法启动 | 两条独立路线：① 用原始镜像备份经外部 SPI 编程器离线重刷；② 13G 通过 **iDRAC BIOS Recovery** 刷新官方 BIOS。二者都不是 E5 v4 应急启动；不要混用。见第 5.2 节 |
| 降压过多导致死机或不稳定 | 应急方案：换上 E5 **v4** CPU 即可正常亮机——被擦除的只是 Haswell-EP 家族（306F2/F3/F4）微码，v4 的 406F1 微码原样保留，注入的驱动检查 CPUID 后在 v4 上直接空操作。亮机后刷回官方镜像，或降低降压参数重刷。见第 5.2 节与 [faq.md](faq.md) |
| 刷入后没有解锁 / 倍频未变化 | 检查：① CPU 是否为 E5 v3 且 CPUID 为 306F2/F3/F4（v4 会被拒绝）；② 是否使用 `--ffs` 注入驱动（13G 隐含 `--fit-patch` 擦除 Haswell-EP 微码）；③ 前条件检查是否失败（`IA32_BIOS_SIGN_ID` 微码修订不为 0 或 MSR 0x194 bit 20 已置位——OC lock 在复位前保持，需重启）；④ 参数块是否损坏（损坏块让驱动变成空操作；用 `$d params <file>` 检查）；⑤ 参数是否作用于预期路（不带路号作用于第 1 路，其余路默认镜像第 1 路）；⑥ 镜像是否 `verify` PASS 且注入了正确驱动。 |
| 运行时调参器改倍频无效 | OC lock（MSR 0x194 bit 20）已置位——在复位前保持；重启后再试。FIVR 偏移也会在重启时清零。 |
| FIVR "bug"（SVID 遥测屏蔽）没生效 | 该位只在 VCCIN = 1800 mV 时生效；其他 VCCIN 值需要完全断电（冷启动）后生效，热重启不行。`svid on` 的路若未指定 `vccin` 会自动配验证过的 1800 mV，除非点名了它的 `vccin`。 |
| 非 Dell 板 S3 唤醒后解锁丢失 | DXE 驱动只在正常启动被 dispatch，S3 resume 路径不会重新跑 DXE（非 Dell X99 并非必须用 PEI：DXE 方案对正常启动有效）。使用 `turboedge-pei.ffs`（IA32 PEIM）注入 PEI 卷，每次启动（含 resume）重新应用参数。注意 64 位 PEI core 会静默跳过 IA32 PEIM；真机 S3 唤醒验证尚待社区回报。见第 8.3 节与 [faq.md](faq.md) |
| Dell 机器需要 PEI 模块吗？ | 不需要。Dell PowerEdge 不支持 S3（R730 实测 `powercfg /a` 全部睡眠状态“系统固件不支持此待机状态”）；`dellimg --ffs` 会拒绝 PEIM。 |
| `dellimg --ffs` 拒绝 PEI 模块 | 预期行为：PEIM 属于主板 PEI 卷，用 UEFITool 手动注入非 Dell 主板；非 Dell X99 还可用 UEFITool 手动注入 DXE 卷（`turboedge-dxe.ffs`）。Dell 镜像不需要 PEI。 |
| `tune` 拒绝 `cpu3`..`cpu8` | 模板是旧 v6 双路块（96 字节，2 路），物理节区装不下 336 字节 v7；用 `bake` 生成新的 v7 驱动（8 路 slot）。旧 v6 驱动在 2 路机上的行为与新版一致。 |
| 13G 镜像里驱动/NVMe 被放进“非默认卷” | 正常：指定的卷放不下时会自动尝试其他有空间的卷（另一个压缩 DXE 卷，再不行外层 FV）并在输出里注明。实测落位见第 8.2 节与 [validation.md](validation.md) |
| 想确认某 BIOS 版本是否存在静态差异 | 见 [validation.md](validation.md) 第 8 节：105 个版本与 R630 2.19.0 寄存器引用相同；其余 62 个的模块差异逐项列出。静态指纹不是运行追踪，也不属于硬件测试；首次刷写优先用 R630/R730/R730xd 或 R430 的 2.19.0 |
| 4 路 / 8 路机是否已验证 | 参数块 v7 与 8 路 slot 已结构级测试；旧 v6 双路路径已在 R730 真机验证，当前 v7 `GetProcessorInfo`/`StatusFlag` 路径需在正确 13G EPP 电源与健康 iDRAC 下重新验证；4 路/8 路机的多路枚举真机验证尚未完成。见 [validation.md](validation.md) 第 12 节 |
| 我的硬件/BIOS 版本不在验证列表 | 除 R730（双 E5-2643 v3，BIOS 2.19.0）与 R720（12G，NVMe 插入镜像）及上述结构验证范围外的硬件均未真机验证；先查阅 [validation.md](validation.md) 与 [faq.md](faq.md) |

更多问题（为什么需要移除微码、DXE 与 PEI 区别、VCCIN 与 SVID 关系、OC_LOCK 语义、13G/12G/11G 的 NVMe 插入、为什么 12G/11G 只支持 NVMe 等）见 [faq.md](faq.md)；机制细节见 [architecture.md](architecture.md)；完整验证数据与已知限制见 [validation.md](validation.md)。
