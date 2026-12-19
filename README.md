[中文](README.md) | [English](README.en.md)

# E5V3-TurboEdge-unlocker

**全网首发：首个公开发布的 Dell PowerEdge 服务器（Intel Xeon E5 v3）Turbo Unlock 解决方案** —— 在 Dell PowerEdge 13G 上为 Intel Xeon E5 v3（Haswell-EP，CPUID 306F2/F3/F4——量产步进 + ES/QS 步进）提供全核倍频解锁、FIVR/SVID 降压与 uncore 调节。此前没有公开可用的 Dell PowerEdge Xeon E5 v3 Turbo Unlock 实现。

支持机型：R430 / R530 / T430、R630 / R730 / R730xd、T630、M630 / FC630、FC430、C4130、C6320 及同门 13G 机型。**解锁/降压仅适用于 13G + E5 v3**；E5 v4（Broadwell-EP，CPUID 406F1）不受支持（驱动检查 CPUID 后拒绝执行）。13G + E5 v3 也支持用 `dellimg --nvme` 插入 NVMe 驱动（原厂 BIOS 不支持从任意 NVMe 启动，可与解锁同时使用）。12G（Rx20）/ 11G（Rx10）不参与解锁与降压——`dellimg` 对它们只做 `NvmExpressDxe` 插入（老式 BIOS + EFIL UEFI 兼容层，与超频无关）。兼容的非 Dell X99 平台既可使用同一套 DXE 驱动（`turboedge-dxe.ffs`，手动注入 DXE 卷），也可使用独立的 PEI 模块（`turboedge-pei.ffs`，IA32，面向 32 位 PEI core，用于覆盖 S3 resume）。

闭源 `ser8989` DXETurboHack 驱动（S3TurboTool 附带）的净室 Rust 重写，并在此基础上做了功能扩展与对 Dell PowerEdge 全系列机型的兼容处理：同一套硬件时序（每条 mailbox 载荷都与真机刷写过的完全一致）、**最多 8 路独立参数**（2 路/4 路/8 路机型同一套驱动，开机按在位 package 逐路编程）、逐核心数倍频档位，外加覆盖 13G/12G/11G 全系 BIOS 的纯 Rust 镜像管线。非 Dell 主板另提供 `turboedge-pei`（ser8989 `S3TurboHack` 的净室重写），在每次启动（含 S3 resume）重新应用参数；非 Dell X99 同样可以直接使用 `turboedge-dxe`。工作原理（含 UEFI、DXE、PEI、FIT、FIVR、SVID、OC mailbox、MSR 等术语表）见 [docs/architecture.md](docs/architecture.md)，验证证据见 [docs/validation.md](docs/validation.md)，完整逆向报告见 [docs/ser8989-re.md](docs/ser8989-re.md)。

<img width="1280" height="720" alt="photo_2026-12-18_23-50-03" src="https://github.com/user-attachments/assets/9c75afd0-725f-441b-998a-4dc488fc3d66" />

## 能力

* **全核倍频解锁**：把熔丝单核最大倍频复制到全部活跃核心数的档位，或按 `ratio`、`ring` 及 1C–18C 逐档 `bins` 指定倍频。
* **FIVR/SVID 降压与调压**：Core、Cache、SA 电压偏移；固定 VCCIN；每路独立的 SVID 遥测 "FIVR bug" 屏蔽位；每路可设 OC lock。
* **Uncore 调节**：每路独立的 uncore（ring/cache 域）倍频窗口（MSR 0x620）。
* **多路支持**：同一套驱动/Core 库支持最多 8 路（2 路 / 4 路 / 8 路机型）；`TECF` v7 参数块 8 路 slot，开机按在位 package 逐路编程。
* **运行时工具**：UEFI Shell 应用 `turboedge.efi` 从 U 盘做运行时调参与逐路诊断。
* **纯 Rust BIOS 镜像管线 `dellimg`**：读取官方升级包 / `.hdr` / 裸镜像，插入 `NvmExpressDxe` / 驱动 FFS，擦除 Haswell-EP 家族微码并修复 FIT，可选 POST 横幅 `PowerEdge` → `TurboEdge` 改名，`bake`/`tune`/`pack`/`pack-pei`/`params`/`info`/`verify`。
* **NVMe 启动支持（13G / 12G / 11G）**：原厂 BIOS 不支持从任意 NVMe 硬盘启动；`dellimg --nvme` 向 13G 镜像或 12G/11G 带 EFIL UEFI 兼容层的老式 BIOS 插入 `NvmExpressDxe`，从 PCIe NVMe 硬盘原生启动操作系统（13G 可与解锁驱动同时注入；12G/11G 不参与解锁/降压）。
* **非 Dell X99 平台**：可使用与 13G 相同的 `turboedge-dxe.ffs`（手动注入 DXE 卷，正常启动解锁）；另有独立交付的 `turboedge-pei.ffs`（IA32 PEIM，注入 PEI 卷），在 PEI 阶段每次启动（含 S3 resume）重新应用参数，用于覆盖 S3 resume 或单独使用；均不属于 Dell 镜像管线。
* **可复现构建**：相同源码必得相同字节；相同默认构建的 SHA-256 见 [docs/getting-started.md](docs/getting-started.md)。

## 兼容性矩阵

| 平台 | 功能 |
|---|---|
| Dell PowerEdge 13G + Xeon E5 v3 | Turbo Unlock、FIVR/SVID 电压控制、Uncore 调节；NVMe 驱动插入（`dellimg --nvme`，原厂 BIOS 不支持任意 NVMe 启动） |
| Dell PowerEdge 12G | 仅 NVMe 启动支持 |
| Dell PowerEdge 11G | 仅 NVMe 启动支持 |
| 兼容的非 Dell X99 平台 | DXE 驱动（`turboedge-dxe.ffs`，手动注入 DXE 卷）与/或 PEI 模块（`turboedge-pei.ffs`，IA32，面向 32 位 PEI core；覆盖 S3 resume） |
| Xeon E5 v4 | 不支持 Turbo Unlock；CPUID 检查拒绝执行 |

补充边界：

* 13G 机型包括 R430 / R530 / T430、R630 / R730 / R730xd、T630、M630 / FC630、FC430、C4130、C6320 及同门机型；解锁/降压仅适用于 13G + E5 v3（CPUID 306F2/F3/F4）。
* 13G + E5 v3 的 NVMe 驱动插入（`dellimg --nvme`）源于原厂 BIOS 不支持从任意 NVMe 启动，可与解锁/降压同时使用；12G/11G 的 NVMe 功能与 Turbo Unlock 机制无关，**不代表 Turbo Unlock 在这些机器上可用**。
* 非 Dell X99 可使用 DXE 驱动（正常启动）与/或 PEI 模块（覆盖 S3 resume）；PEI 模块是独立交付路径：IA32，面向兼容的 32 位 PEI core；真机 S3-resume 验证尚未完成。
* E5 v4 不被支持用于 Turbo Unlock；其可用于 13G 的应急启动恢复（见 [重要安全信息](#重要安全信息)）。

## 硬件验证状态

不同证据层级严格区分，不得混为一谈：

| 证据类型 | 范围 | 结论 / 已验证内容 | 不代表 |
|---|---|---|---|
| 真机硬件验证 | Dell R730（双 E5-2643 v3，BIOS 2.19.0）；Dell R720（12G） | 两轮驱动验证；逐核心数倍频档位、单路 SVID 屏蔽 + 单路固定 VCCIN、双路独立 uncore 窗口、核心电压偏置全部在 OS 内确认生效；R720 的 NVMe 插入镜像已实机刷写运行 | 不代表其他机型、其他 BIOS 版本已被真机验证 |
| 13G 固件管线验证 | 13G 产品线 167 个 BIOS 版本 | 静态固件分析、镜像变换、完整性校验、金标准镜像逐字节核对（含 `--nvme 5 --ffs` 完整管线），**167 / 167** 通过 | **不代表 167 台物理机器被实测** |
| 11G/12G 固件管线验证 | 11G/12G 产品线 200 个 BIOS 包 / 123 个唯一镜像 | NVMe 驱动插入与结构完整性验证，**200 / 200** 通过 | **不代表 Turbo Unlock 在这些机器上可用** |
| 单元与结构验证 | 27 个 `turboedge-core` 单元测试、30 个 `dellimg` 单元测试、`TECF` v7 结构测试、PEI 构建 / FFS / 参数管线 | 静态与单元级检查，与真机硬件验证分开记录 | 不代表真机硬件行为或 S3 resume 已实测 |

真机细节：

* **R730 真机验证**：双 E5-2643 v3，BIOS 2.19.0——ser8989 血统补丁驱动与本项目的 `turboedge-dxe` 驱动先后在同一台机器上验证；Rust 驱动的逐核心数倍频档位（CPU1 37/37/36/36/35/35，CPU2 34/34/33/33/32/32）、单路 SVID 屏蔽 + 单路固定 VCCIN、双路独立 uncore 窗口（一路钉死 30，另一路 10..35 仍可闲时降频）、核心电压偏置全部在 OS 内确认生效。
* **R720（12G）**：NVMe 插入镜像已实机刷写运行。
* **未验证**：除上述机器之外的硬件；4 路/8 路机的多路枚举（参数块 v7 已结构级测试，2 路机行为与旧版完全一致）；`turboedge-pei` PEIM（构建、FFS 容器与参数管线已验证，真机 S3 唤醒验证等有 X99/非 Dell 板的用户回报）；与验证镜像存在静态差异的版本清单见 [docs/validation.md](docs/validation.md)。

## 重要安全信息

**刷写有变砖风险。** 修改过的 BIOS 无法通过 Dell 的固件校验，厂商在线升级流程不会接受它：必须拆下主板，在背面找到 BIOS 芯片（SOP-16 封装），用 SPI 编程器（CH341A + 夹具）离线刷写。动手前对任何要刷的镜像跑 `dellimg verify`，并保留一份原始镜像备份。

### 永久改动与易失改动

* **永久改动（唯一）**：擦除 Haswell-EP 家族微码（306F2 量产步进 + 306F3/F4 ES/QS 步进）并修复 FIT 表；这是对 BIOS 镜像的永久修改，刷回官方镜像即可还原。406F1（Broadwell）补丁不动。
* **易失改动**：FIVR 电压偏移（重启即清零）以及运行时相关配置；OC lock 在复位前保持置位（已置位后运行时调参器无法再编程倍频/电压，重启重试）。
* FIVR "bug"（SVID 遥测屏蔽）只在 VCCIN 1800 mV 时生效；其他 VCCIN 值需要**完全断电**后生效，热重启不行。

### 恢复路径（三条，机理相互独立）

1. **E5 v4 应急启动恢复（13G 已确立的机制）**：修改过的 13G BIOS 只移除 Haswell-EP 微码家族（CPUID 306F2/F3/F4），保留 Broadwell 微码家族（包括 CPUID 406F1）；TurboEdge 驱动在执行解锁序列前检查 CPUID，因此 E5 v4 处理器不会执行 Haswell-EP 解锁路径。装上一颗受支持的 E5 v4 处理器即可在修改过的固件下正常启动，随后用它刷回官方 BIOS 镜像或重配修改。该机制适用范围限于本文档描述的 13G 实现，不是任意主板/固件故障的通用解决方案。
2. **Dell 13G 的 iDRAC 官方 BIOS 恢复**：Dell PowerEdge 13G 的官方 BIOS 恢复路径（iDRAC 带外管理）可用。修改过的 BIOS 镜像无法通过 Dell 正常固件签名校验，并不意味着 iDRAC 官方 BIOS 恢复机制不可用；iDRAC 的校验只认官方镜像，可用于重新刷新最新版官方 BIOS，作为救砖恢复路径。不要将 "修改镜像不能通过正常固件更新校验" 与 "iDRAC 官方恢复不可用" 混为一谈。
3. **SPI 编程器恢复**：用原始镜像备份通过 SPI 编程器离线重新刷入（拆机、SOP-16 BIOS 芯片、CH341A + 夹具）。这是与上述两条相互独立的恢复路线。

## 快速开始

按你的角色选择入口：

* **Dell 13G 用户（使用默认验证预设）**：从 [docs/getting-started.md](docs/getting-started.md) 开始，按顺序完成识别机型/CPU/BIOS、备份、镜像修改、`dellimg verify`、刷写与验证。
* **需要自定义驱动参数 / 从源码构建**：见 [docs/getting-started.md](docs/getting-started.md) 的"构建或获取驱动产物"章节，以及完整的 [docs/dellimg.md](docs/dellimg.md) 参数参考。
* **只想解决 NVMe 启动（13G / 12G / 11G；13G 原厂 BIOS 不支持从任意 NVMe 启动）**：见 [docs/getting-started.md](docs/getting-started.md) 的 NVMe 流程；13G 仅插 NVMe 时不涉及解锁/降压，也可与解锁/降压同时进行。
* **非 Dell X99 用户**：可使用与 13G 相同的 DXE 驱动（见 [docs/getting-started.md](docs/getting-started.md) 的非 Dell 主板流程）；若需 S3 resume 覆盖，再/改注入 PEI 模块（`turboedge-pei.ffs`，IA32）；PEI 架构见 [docs/architecture.md](docs/architecture.md) 第 11 节。
* **想了解原理、验证证据或完整逆向**：分别见 [docs/architecture.md](docs/architecture.md)、[docs/validation.md](docs/validation.md)、[docs/ser8989-re.md](docs/ser8989-re.md)。

**动手前请先阅读 [重要安全信息](#重要安全信息) 与 [docs/getting-started.md](docs/getting-started.md) 中的破坏性操作与恢复说明。**

## 文档索引

| 文档 | 内容 |
|---|---|
| [docs/getting-started.md](docs/getting-started.md)（[English](docs/getting-started.en.md)） | 终端用户顺序指南：识别机型/CPU/BIOS、修改与恢复路径、备份、构建或获取驱动产物、修改镜像、`dellimg verify`、刷写、首次启动与 OS 侧验证、排障与恢复；覆盖默认配置、自定义构建、仅 NVMe、非 Dell X99（DXE/PEI）等用户路径 |
| [docs/architecture.md](docs/architecture.md)（[English](docs/architecture.en.md)） | 技术架构（由概念到实现到寄存器细节）：Haswell-EP Turbo Unlock 背景、微码与 FIT、OC Mailbox、FIVR 电压控制、VCCIN/SVID、Turbo Ratio、Uncore、OC_LOCK、UEFI 启动流程、DXE 驱动、PEI 模块、多路编程、参数块设计、运行时与复位语义 |
| [docs/validation.md](docs/validation.md)（[English](docs/validation.en.md)） | 验证与实验证据：证据分级、真机验证机器、R730 实验、ser8989 血统对比、Rust 驱动验证、13G 167 版本 / 12G·11G 200 版本结构验证、静态固件引用分析、金标准 SHA-256、幂等与可复现性、压缩算法与固件布局、未验证项与限制 |
| [docs/faq.md](docs/faq.md)（[English](docs/faq.en.md)） | 问答式常见问题：机制、兼容性、恢复、v4 应急启动、iDRAC 恢复、DXE/PEI 区别、VCCIN/SVID、OC lock 等 |
| [docs/dellimg.md](docs/dellimg.md)（[English](docs/dellimg.en.md)） | `dellimg` 完整参数参考：命令、镜像变换、卷放置与回填规则、驱动参数（`bake`/`tune`）、`TURBOEDGE_*` 环境变量与默认值、参数块版本、典型工作流 |
| [docs/ser8989-re.md](docs/ser8989-re.md) | ser8989 DXETurboHack 完整逆向报告（英文，本项目实现的规范），附 S3TurboHack PEI 模块分析（§10）与 RAWTurboHack 16-bit RAW blob 分析（§11） |
| [docs/rawturbohack-recon.asm](docs/rawturbohack-recon.asm) | RAWTurboHack 118 字节 16-bit blob 的带注释重建汇编清单（与原始镜像逐字节一致） |
| [tools/nvmexpressdxe/README.md](tools/nvmexpressdxe/README.md) | `NvmExpressDxe` 变体文件、大小、适用场景、SHA-256 与出处说明 |

主文档语言为中文；`docs/architecture.en.md`、`docs/getting-started.en.md`、`docs/faq.en.md`、`docs/validation.en.md`、`docs/dellimg.en.md` 为对应英文版本；`docs/ser8989-re.md` 为英文逆向报告；`README.en.md` 与中文 README 保持结构对齐。

## 开发概览

| 组件 | 说明 |
|---|---|
| `src/turboedge-core` | `no_std` 协议库：OC mailbox 命令、电压/SVID 编码、MSR 计划、前条件检查、`TECF` 参数块格式——27 个单元测试对齐真机验证过的载荷 |
| `src/turboedge-dxe` | UEFI boot-service 驱动，BIOS 注入用的 FFS 载荷。最多 8 路独立参数、**设计上不碰 ConOut**、DEPEX 仅依赖 MP Services |
| `src/turboedge-pei` | UEFI PEI 模块（**IA32** PEIM，面向 32 位 PEI core 的非 Dell 主板，可选）：每次启动（含 S3 resume）重新应用参数，补上 DXE 驱动在睡眠唤醒后不被 dispatch 的缺口（[v3x4 #9](https://github.com/freecableguy/v3x4/issues/9) 的解法；ser8989 `S3TurboHack` 的净室重写，逆向见 [docs/ser8989-re.md](docs/ser8989-re.md) §10）；非 Dell X99 同样可使用 `turboedge-dxe` |
| `src/turboedge-efi` | UEFI Shell 应用：从 U 盘做运行时调参与逐路诊断 |
| `tools/dellimg` | 跨平台 Rust 镜像管线，单一二进制：读官方升级包、提取镜像、插入 `NvmExpressDxe` / 驱动 FFS、擦除 306F2/F3/F4 微码并修复 FIT、`bake`（含 `--pei`）/`tune`/`pack`/`pack-pei`/`params`/`info`/`verify`——30 个单元测试 |
| `tools/nvmexpressdxe` | 供 `dellimg --nvme` 选择的 `NvmExpressDxe` 驱动变体（[出处说明](tools/nvmexpressdxe/README.md)） |

构建与测试别名（`cargo xt`、`cargo test --manifest-path tools/dellimg/Cargo.toml`、`cargo uefi`、`cargo pei`、`cargo build --release --manifest-path tools/dellimg/Cargo.toml`）、完整构建步骤、默认产物 SHA-256 表、参数示例与 `TURBOEDGE_*` 环境变量均在 [docs/getting-started.md](docs/getting-started.md) 第 7 章与 [docs/dellimg.md](docs/dellimg.md) 中说明。

## 致谢

* **ser8989 (Sergey Bakaev)** —— 原始 S3TurboHack/DXETurboHack/RAWTurboHack 驱动与 S3TurboTool v1.53，原始发布与支持帖在 [4PDA 论坛](https://4pda.to/forum/index.php?showtopic=1015953)（俄语，2021 年 2 月开帖，作者本人答疑），另有 [Pikabu 公告](https://pikabu.ru/story/s3turbotool_programma_dlya_anloka_i_andervoltinga_protsessorov_xeon_e5_v3_obnovlenie_2_8034402)（2021-02-21）。没有他的工作就没有本项目；其闭源二进制的行为为互操作目的做了逆向并文档化，此处不分发任何原始代码或二进制。工具此后经 Koshak1013 的 HuananzhiX99_BIOS_mods、miyconst 的 Turbo Boost Unlock 工具包、Telegram 群组等社区渠道流传。
* [`freecableguy/v3x4`](https://github.com/freecableguy/v3x4)（GPL-3.0）—— 独立的开源 Haswell-EP 实现；参考过其对同一组 OC mailbox 命令的公开文档（仅文档，无代码）。
* **社区讨论与指南**（X99 解锁的典型帖子）：
  * WinRaid：[Haswell-E/EP Xeon CPUID:306F2 Turbo Unlock](https://winraid.level1techs.com/t/guide-haswell-e-ep-xeon-cpuid-306f2-turbo-unlock/32696)（v3x4 配套指南）、[Overclock BIOS mods for Chinese X99 MBs](https://winraid.level1techs.com/t/guide-overclock-bios-mods-for-chinese-x99-mbs/104683)（S3TurboTool 步骤指南）
  * [Koshak1013/HuananzhiX99_BIOS_mods](https://github.com/Koshak1013/HuananzhiX99_BIOS_mods) —— 中文 X99 改装聚合（含对 ser8989 的致谢）与 [miyconst 的 Turbo Boost Unlock 指南](https://miyconst.github.io/hardware/cpu/intel/2023/11/18/tbu-s3turbotool.html)（S3TurboTool 步骤与工具打包）
  * AnandTech：[What controls Turbo Core in Xeons?](https://forums.anandtech.com/threads/what-controls-turbo-core-in-xeons.2496647/) —— 长跑讨论串，多页涉及 306F2 解锁
* Win-Raid X99 社区与 Huananzhi BIOS 改装圈。

## 许可证

MIT OR Apache-2.0，任选其一。Dell 固件镜像与 ser8989 二进制**不属于**本仓库——请从 support.dell.com 下载官方包并用 `dellimg` 在本地提取。`tools/nvmexpressdxe/` 下的 `NvmExpressDxe*.ffs` 来源于 WinRaid 等社区流传的驱动文件，是仓库中仅有的二进制。
