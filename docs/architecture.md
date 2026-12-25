# 技术架构

[中文](architecture.md) | [English](architecture.en.md) | [README](../README.md) | [README (EN)](../README.en.md)

本文解释 TurboEdge 的硬件机制、UEFI 固件实现与寄存器级细节。组织方式是分层的：

1. **做什么（Layer 1）**：用普通技术语言说明实际行为。
2. **怎么做（Layer 2）**：说明固件与硬件机制。
3. **精确实现（Layer 3）**：给出寄存器地址、位域、载荷、固件偏移、代码位置与实验证据。

完整逆向证据与汇编级分析见 [ser8989-re.md](ser8989-re.md)（英文，项目实现的规范）；验证数据与证据分级见 [validation.md](validation.md)；命令行参考见 [dellimg.md](dellimg.md)；按步骤操作见 [getting-started.md](getting-started.md)。

## 术语表

首次出现的技术缩写：

| 术语 | 含义 |
|---|---|
| **UEFI** | Unified Extensible Firmware Interface，统一可扩展固件接口；现代 x86 固件的启动环境 |
| **PEI** | Pre-EFI Initialization，UEFI 启动早期阶段；内存尚未完全初始化，由 PEI core 按 DEPEX 分发 PEIM |
| **PEIM** | PEI Module，在 PEI 阶段运行的固件模块，通过 PPI 通信 |
| **DXE** | Driver Execution Environment，UEFI 启动第二阶段；由 DXE core 按 DEPEX 分发 DXE 驱动，通过 Protocol 通信 |
| **DEPEX** | Dependency Expression，依赖表达式字节码；DxeCore/PeiCore 据此决定何时 dispatch 模块 |
| **PPI** | PEIM-to-PEIM Interface，PEI 阶段的服务接口（类似 DXE 的 Protocol） |
| **FFS / FV** | Firmware File System / Firmware Volume，固件文件系统格式 / 固件卷（FFS 文件的容器） |
| **FIT** | Firmware Interface Table，固件接口表；指向微码补丁、启动模块等条目，由 `dellimg --fit-patch` 修复 |
| **MSR** | Model-Specific Register，x86 模型特定寄存器，用 `rdmsr`/`wrmsr` 读写 |
| **CPUID** | 处理器识别指令/特征叶；本项目用 `CPUID(1).EAX` 判断处理器家族/步进 |
| **OC mailbox** | Overclocking mailbox，通过 MSR 0x150 访问的超频/调压命令邮箱 |
| **FIVR** | Fully Integrated Voltage Regulator，CPU 内置全集成电压调节器，含 IA Core、Cache/Ring、System Agent 域 |
| **SVID** | Serial Voltage Identification，CPU 与 VRM 之间的电压遥测/控制接口 |
| **VCCIN** | CPU 输入电压（FIVR 上游电源） |
| **SA** | System Agent，Haswell-EP 的片上系统代理域（含内存控制器等） |
| **Uncore / Ring / Cache 域** | 核心以外的缓存/环形总线/非核心域；倍频窗口由 MSR 0x620 控制 |
| **OC_LOCK** | MSR 0x194（MSR_FLEX_RATIO）bit 20；复位前保持置位的超频锁 |
| **BSP / AP** | Bootstrap Processor（引导处理器）/ Application Processor（应用处理器）；MP Services 在 package 间切换当前 BSP |
| **MP Services** | UEFI 多处理器协议/PPI：枚举处理器与 package、切换 BSP 等（DXE 与 PEI 各自形态） |
| **TECF** | TurboEdge Configuration Format，336 字节参数块（magic `TECF`，v7，8 路 slot） |
| **IA32** | 32 位 x86 架构；`turboedge-pei` 的 PE32 目标为 IA32（`i686-unknown-uefi`） |
| **PCH** | Platform Controller Hub，平台控制器中枢；PCH S3 恢复模块为 `PchS3Peim` |
| **SPI** | Serial Peripheral Interface，BIOS 芯片的离线编程接口 |

## 1. Haswell-EP Turbo Unlock 背景

### 1.1 问题是什么

Intel Xeon E5 v3（Haswell-EP，量产 CPUID 306F2，ES/QS 步进 306F3/F4）在消费级/工作站平台上通常也保留了按活跃核心数定义的单核/多核 Turbo 倍频上限。服务器 BIOS（尤其是 Dell PowerEdge 13G）默认把这些上限严格限制在 Intel 熔丝档位，并且由 BIOS 加载的微码补丁封堵了超频 mailbox。

项目的 Layer 1 行为是：在兼容的 Dell PowerEdge 13G 上，从官方 BIOS 镜像擦除 Haswell-EP 微码补丁、注入 TurboEdge 驱动，使系统启动后：

* **全核倍频解锁**：把所有活跃核心数档位的倍频请求提升到熔丝单核最大倍频（或自定义 `ratio`/`ring`/`bins`）；
* **FIVR/SVID 降压**：对 Core / Cache / SA 域设置电压偏移；可选固定 VCCIN 与屏蔽 SVID 遥测（"FIVR bug"）；
* **uncore 调节**：设置 ring/cache 域的倍频窗口；
* 可选 OC lock 与确认音。

这些运行时设置是易失的，重启清零。唯一的永久微码前置改动是 Haswell-EP 家族微码擦除与 FIT 修复（第 2 节）；驱动注入、`TECF` 参数块、NVMe 驱动插入与 POST 品牌改名同样是修改后 BIOS 镜像中的持久内容（第 14.2 节）。

### 1.2 为什么称为 turbo unlock

"Turbo unlock" 指解除 BIOS/微码对 Turbo 倍频的限制：正常情况下 CPU 按熔丝表在不同活跃核心数下采用较低的多核倍频；当微码补丁被擦除且 OC mailbox 开放后，用户态/固件可以请求把较高的单核倍频应用到全部核心（或按核心数逐档指定）。

### 1.3 平台范围与交付路径

| 路径 | 目标 | 机制 |
|---|---|---|
| Dell PowerEdge 13G + E5 v3 | 本项目的核心目标：Turbo Unlock、FIVR/SVID、uncore，以及 NVMe 启动支持 | 官方 BIOS 镜像 → `dellimg` 擦微码/修 FIT/插驱动，可按需 `--nvme` 插入 `NvmExpressDxe`（原厂 BIOS 不支持从任意 NVMe 启动，可与解锁同时执行）→ SPI 刷写；`turboedge-dxe` 在 DXE 阶段按 `TECF` 参数块编程；可选 UEFI Shell `turboedge.efi` 运行时调参 |
| Dell PowerEdge 12G / 11G | 仅 NVMe 启动 | `dellimg --nvme` 向 EFIL UEFI 兼容层的 `DXEMain` DXE 卷插入 `NvmExpressDxe`；**不参与解锁/降压** |
| 兼容的非 Dell X99 平台 | DXE 驱动 + 可选 PEI 模块 | `turboedge-dxe.ffs`（与 13G 同一套驱动）手动注入 DXE 卷，正常启动编程；`turboedge-pei.ffs`（IA32 PEIM）注入 PEI 卷，覆盖 S3 resume / 每次启动编程；均需手动 UEFITool 注入并移除 306F2 微码，不属于 Dell 镜像管线 |
| Xeon E5 v4（Broadwell-EP，406F1） | 不支持 Turbo Unlock | 驱动 CPUID 前条件拒绝执行；其微码 406F1 保留，可作为 13G 应急启动恢复 CPU（见第 14 节与 [getting-started.md](getting-started.md)） |

**NVMe 插入的范围说明：** 13G + E5 v3 原厂 BIOS 不支持从任意 NVMe 硬盘启动；`dellimg --nvme` 向 13G 镜像插入 `NvmExpressDxe` 后可从 PCIe NVMe 硬盘原生启动，该变换可单独使用，也可与 `--ffs` 解锁驱动在同一次镜像变换中完成。12G/11G 同样支持 `--nvme` 插入，但只针对其 EFIL UEFI 兼容层，且**不参与解锁/降压**。

### 1.4 与 ser8989 的关系与有意差异

TurboEdge 是闭源 `ser8989` DXETurboHack 驱动的净室 Rust 重写：硬件时序与每条 mailbox 载荷都与真机验证过的构建一致。相对 ser8989，项目在以下方面做了明确扩展/差异（代码注释与测试中均有记录）：

* 电压偏移为 0 mV 时**跳过**该 mailbox 写（ser8989 用 S3TurboTool 把对应 `wrmsr` 改成 NOP 达到同样效果）；
* OC_LOCK 是独立选项（ser8989 硬编码打开）；
* `turbo off` 完全不触碰 MSR 0x1AD/0x1AE/0x1AF（ser8989 的 "off" 补丁仍会用原厂倍频写 0x1AD 一次）；
* 参数块（`TECF` v7）支持最多 8 路独立参数（ser8989 为 2 路）；
* 逐核心数倍频档位 `bins`（1C–18C）替代纯平坦复制；
* 非 Dell PEI 模块使用独立 GUID、`TECF` 参数块、完整前条件检查与 PI/AMI 双 PPI 路径（见第 11 节与 [ser8989-re.md](ser8989-re.md) §10.6）。

## 2. 微码与 FIT

### 2.1 概念

Haswell-EP 处理器内置一份基础微码 ROM；BIOS 还会在启动时从 flash 加载一份补丁微码（例如 CPUID 306F2 的补丁，以及 ES/QS 步进的 306F3/306F4 补丁）。这份补丁——除其他作用外——堵住了超频 mailbox 的口子。

如果 306F2 补丁不在 flash/FIT 里，CPU 会运行基础 ROM 微码（`IA32_BIOS_SIGN_ID` 即 MSR 0x8B 读到的修订号为 0），此时：

* OC mailbox（MSR 0x150）接受电压/倍频命令；
* MSR 0x194 bit 20（OC lock）未被固件置位；
* 驱动可以执行第 3–8 节的编程序列。

**为什么必须移除微码：** 保留补丁微码时，OC mailbox 会拒绝写入/不开放，而且固件可能自行置位 OC lock。移除 Haswell-EP 家族微码并修复 FIT 是解锁的前置条件；这是 Turbo Unlock 所需的唯一永久微码前置改动（其他持久镜像改动见第 14.2 节）。

### 2.2 实现：`dellimg --fit-patch` 与 FIT 修复

* 对 13G 镜像，`--fit-patch` 擦除 Haswell-EP **整个家族**的微码补丁：CPUID 306F2（量产步进）以及 306F3/306F4（ES/QS 步进），并删除它们对应的 FIT 表项、修复 FIT 表（`--ffs` 在 13G 上隐含此步）。
* 只擦 306F2 是不够的：若 306F3/F4 补丁仍留在 flash 中，ES/QS 芯片会加载它并再次堵住 OC mailbox，因此 306F3/F4 也必须一并擦除（与 freecableguy/v3x4 接受的 CPUID 集合一致）。
* **406F1（Broadwell-EP，E5 v4）补丁保持不动**——这是 E5 v4 能在修改过的 13G 固件上正常启动、作为应急恢复 CPU 的机制（第 14 节）。
* 这是 Turbo Unlock 所需的**唯一永久微码前置改动**；刷回官方 BIOS 镜像即可还原（驱动、参数块、NVMe 驱动插入与品牌改名等其他持久镜像改动也一并还原）。

### 2.3 前条件检查（驱动侧）

驱动（DXE 与 PEI）在编程前执行三项前条件检查（ser8989 的检查集合，顺序一致）：

1. `CPUID(1).EAX ∈ {0x306F2, 0x306F3, 0x306F4}`——Haswell-EP 量产与 ES/QS 步进；Broadwell 406F1 及其他处理器被拒绝。
2. 先写 `IA32_BIOS_SIGN_ID`（MSR 0x8B）为 0，再读回其高 32 位 `== 0`——没有微码补丁被加载（要求 306F2/F3/F4 补丁从 flash/FIT 中移除）。
3. `rdmsr(0x194) & (1 << 20) == 0`——OC lock 尚未置位（它在复位前保持置位）。

任一前条件失败，驱动直接返回 `EFI_SUCCESS`（安全空操作），绝不会阻断启动。各 package 上还会分别检查 OC lock（第 12 节）。

### 2.4 13G 固件静态前条件（`dellimg info`）

在 Dell 13G 产品线的 167 个 BIOS 版本上，下列静态条件全部通过（167 / 167；完整表格与数据见 [validation.md](validation.md) 第 6、8 节）：

* `0x310000` 处的外层固件卷带两个压缩 DXE 卷；
* `CpuMpDxe` 在场并产生驱动等待的 MP Services 协议；
* `CpuMpDxe` 使用 MSR 0x1AD/0x1AE/0x1AF/0x8B，`PpmInitialize` 使用 MSR 0x194/0x1AD/0x1AE/0x1AF（与验证镜像相同的寄存器组）；
* 306F2 补丁微码在场且带 FIT 表项（13 个偏移上的 15 个修订版）；
* DXE 卷内不存在会躲过擦除的第二份 306F2；
* 放得下 4706 字节的驱动。

这些是**静态固件分析**结果，不是运行追踪，也不代表每个版本都做过真机测试。

## 3. OC Mailbox

### 3.1 概念

OC mailbox 是 Haswell-EP 提供的一个经 MSR 0x150 访问的命令/数据接口：固件把命令字（EDX）与数据字（EAX）写入 MSR 0x150，硬件执行相应操作，读回 MSR 0x150 可取得状态与响应数据。驱动用它：

1. 读取每路的 Core/Cache 最大倍频（熔丝档位）；
2. 设置 Core/Cache/SA 电压偏移；
3. 设置固定 VCCIN 与 SVID 遥测屏蔽位。

### 3.2 实现：命令集合与状态检查

| 命令（高 32 位 `cmd`） | 名称 | 数据（低 32 位 `data`） | 响应 / 检查 |
|---|---|---|---|
| `0x8000_0001` | 读 Core 域能力/最大倍频 | 0 | `EAX[7:0]` = 最大倍频；读回状态 DL 检查 |
| `0x8000_0201` | 读 Cache/Ring 域能力/最大倍频 | 0 | `EAX[7:0]` = 最大倍频；读回状态 DL 检查 |
| `0x8000_0011` | 设置 Core 电压偏移 + 倍频请求 | `core_payload \| core_max_ratio` | 读回状态 DL 检查 |
| `0x8000_0211` | 设置 Cache/Ring 电压偏移 + 倍频请求 | `cache_payload \| cache_max_ratio` | 读回状态 DL 检查 |
| `0x8000_0311` | 设置 SA 电压偏移 | `sa_payload`（低字节**不**替换为倍频） | 读回状态 DL 检查 |
| `0x8000_0013` | 设置固定 VCCIN + SVID 控制 | `vccin_payload`（bit31 + 低 16 位） | **不检查状态**（fire-and-forget） |

**状态检查细节：**

* 每条需要检查的命令在 `wrmsr(0x150, data, cmd)` 之后只做**一次**读回检查：读回值高 32 位的低字节 DL 为 0 表示成功；没有重试循环。ser8989 也是每条命令一次 `cmp dl, 0`。
* `cmd 0x13`（VCCIN）从不检查状态。
* 在 `src/turboedge-core` 中，命令序列被抽象成 `Step::Mailbox { cmd, data, check_status }`，由 `turboedge-dxe` / `turboedge-pei` / `turboedge-efi` 翻译为 `rdmsr`/`wrmsr`；43 个单元测试对齐真机验证过的载荷、INI 语法与 PI MP/package 规范语义。
* 实现顺序（每路）：先读 Core/Cache 最大倍频（`probe_steps`），再按配置生成 `program_steps`：Core 偏移、Cache 偏移、SA 偏移、VCCIN、uncore、Turbo 倍频 MSR、OC lock。

**例子：** 读取 Core 最大倍频写入 `MSR 0x150` 的 EDX=`0x8000_0001`、EAX=0；读回 `EAX[7:0]` 为最大倍频（例如 33）。之后对 Core 设置 −25 mV 就是写 EDX=`0x8000_0011`、EAX=`voltage_payload(-25) | 33`（即 `0xFCC0_0000 | 33`）。

## 4. FIVR 电压控制

### 4.1 概念

Haswell-EP 的 FIVR（全集成电压调节器）分为几个电压域：

* **IA Core**（核心电压）
* **Cache/Ring**（缓存/环形总线域）
* **System Agent（SA）**（系统代理域）

`core` / `cache` / `sa` 参数表示相对默认值的电压偏移（单位 mV），用于降压（负偏移）或抬起电压（正偏移）。偏移是易失的（第 14 节）。

### 4.2 实现规则

* 值域：−1000…999 mV（+1000 mV 会使量化字段的符号位翻转、编码成 −1000 mV，故正向上界是 999）；0 = 不改变该域电压（若该域也未设置 `ratio`/`ring` 请求，则实现上**完全跳过该 mailbox 写**——ser8989 用 S3TurboTool 把对应 `wrmsr` 改成 NOP 达到同样效果，这是已文档化的差异）。
* `core` 与 `cache` 的 mailbox 载荷低 8 位同时是该域的倍频请求字节：默认用读取到的熔丝最大倍频，也可由 `ratio` / `ring` 覆盖（第 6 节）。
* `sa` 的载荷低字节**不**替换为倍频（保持 ser8989 行为）。
* 越界值被拒绝（不做钳制）。
* 每条域写命令都做一次 DL 状态检查。

### 4.3 寄存器级位域与编码

电压载荷是命令 `0x11` / `0x211` / `0x311` 的 32 位数据字段：

| 位 | 字段 | 说明 |
|---|---|---|
| 7:0 | max ratio | 运行时替换为命令 0x01/0x201 读到的倍频（Core/Cache）；SA 不替换 |
| 19:8 | static voltage | 偏移模式下 S3TurboTool 保持 0 |
| 20 | fixed-voltage mode | 0 = 偏移模式（不置固定电压模式） |
| 31:21 | offset（signed quanta） | 量化偏移：`q = ((mv << 15) / 1000) & 0xFFE0`（低 5 位清零，按 32 个量化单位对齐；除法向零截断） |

纯偏移的 32 位 dword 为 `q << 16`。已验证的预设：

| 偏移（mV） | quanta q | 纯偏移 dword（`q << 16`） |
|---:|---:|---|
| −25 | −832 | `0xFCC0_0000` |
| −30 | −992 | `0xFC20_0000` |
| −40 | −1312 | `0xFAE0_0000`（RAWTurboHack 示例） |
| −50 | −1664 | `0xF980_0000` |
| −60 | −1984 | `0xF840_0000` |
| −70 | −2304 | `0xF700_0000` |
| −90 | −2976 | `0xF460_0000` |
| −100 | −3296 | `0xF320_0000` |
| +5 | 160 | 测试向量（`5<<15/1000 = 163.84 → 163 & !31 = 160`） |

（上表量化值与 ser8989 逆向 [ser8989-re.md](ser8989-re.md) §5.1 及核心库单元测试的断言对应；`voltage_payload(-25) == 0xFCC0_0000`、`voltage_payload(-30) == 0xFC20_0000` 是硬件验证过的构建值；`0xFAE0_0000` 对应 −40 mV，出现在 §11 的 RAWTurboHack blob 中；`full_domain_config_sequence` 测试向量确认 −100 mV → `0xF320_0000`。）

## 5. VCCIN 与 SVID 遥测

### 5.1 概念

VCCIN 是 CPU 的输入电压（FIVR 的上游电源）。SVID（Serial Voltage Identification）是 CPU 与 VRM 之间的串行电压识别/遥测接口。Haswell-EP 有一个被社区称为 **"FIVR bug"** 的行为：通过 VCCIN 命令的 bit 31 可以屏蔽 SVID 遥测（类似 PowerCut），使固定 VCCIN 更稳定地生效。

这两者绑定在同一条命令上：**SVID 屏蔽位挂在该路的 VCCIN 命令（cmd 0x13）载荷上**，没有 VCCIN 命令就没有可挂载的载荷。

### 5.2 实现规则

* `vccin <mV|none>`：1000…2500 mV；`none` = 不写 VCCIN 命令（跳过 cmd 0x13）。
* `svid [1..8] on|off`：SVID 遥测 "FIVR bug" 位，每路一个，挂在该路 VCCIN 命令上。
* `svid on` 的路若没有显式给 `vccin`，自动配置验证过的 **1800 mV**（除非点名了它的 `vccin`）；校验层要求 SVID 屏蔽必须带显式 VCCIN（`svid_disable requires an explicit vccin_mv`）。
* `vccin none` 时 SVID 位无法生效（构建设置会把 SVID 置 0）。
* 硬件限制：**FIVR "bug" 只在 VCCIN = 1800 mV 时生效**；其他 VCCIN 值需要**完全断电**后生效，热重启不行。

### 5.3 寄存器级编码

cmd `0x8000_0013` 的数据字段：

| 位 | 字段 |
|---|---|
| 31 | SVID 遥测 / FIVR "bug" 屏蔽位（1 = 屏蔽） |
| 30:16 | 保留/0 |
| 15:0 | 固定 VCCIN，以 SVID quanta 表示 |

量化公式：`quanta = trunc(mV / 0.97)`，精确整数形式 `(mV * 100) / 97`（与 S3TurboTool `comboBoxVCCIN_TextChanged` 一致）。

* 1800 mV → 1855 = `0x73F`
* 1850 mV → 1907 = `0x773`
* 1800 mV + SVID 屏蔽 → `0x8000_073F`（经典 "FIVR bug" 载荷）
* 1850 mV 不带屏蔽 → `0x0000_0773`
* 验证预设：默认 `vccin = 1800`、`svid = on`，即载荷 `0x8000_073F`。

## 6. Turbo Ratio 编程

### 6.1 概念

Turbo 倍频可以按"活跃核心数"逐档定义（1C、2C、…、18C）。默认的解锁行为（ser8989 式）是把 mailbox 读到的单核最大倍频复制到全部档位，使所有核心都能跑到单核最高倍频。更精细的控制包括：

* `ratio` / `ring`：固定请求的全核 / 缓存域倍频，替代熔丝最大值；
* `bins`：逐活跃核心数的倍频档位（1C 到 18C，18 个通道）；
* `turbo`：每路的全核解锁开关（off 时完全不写 turbo 倍频 MSR）。

### 6.2 实现规则

| 参数 | 值域 | 行为 |
|---|---|---|
| `ratio [1..8] <n\|none>` | 8…120 | 全核倍频请求，代替熔丝单核最大值；`none` = 使用熔丝最大值（ser8989 式默认） |
| `ring [1..8] <n\|none>` | 8…120 | 缓存域（ring）倍频请求，默认同上 |
| `bins [1..8] <list\|none>` | 1…18 个逗号分隔值 | 1C 起逐档倍频；例如 `bins 36,35,34,32`；**尾部档位继承最后一个值**；`0` = 该档用默认（`ratio` 或熔丝最大值）；`none` = 平坦复制 |
| `turbo [1..8] <on\|off>` | — | 全核解锁开关（每路一个，默认 on） |

* `bins` 写入 MSR 0x1AD/0x1AE/0x1AF 的 18 个通道：1C–8C 在 0x1AD，9C–16C 在 0x1AE，17C/18C 在 0x1AF 的低 dword（0x1AF 的 bit63 置位激活整张表）。
* 解锁时 `core_ratio` 的默认值是 `probe_steps` 读到的 `caps.core_max_ratio`；`bins` 中为 0 的档位使用该默认值。
* 当 `turbo on`：依次写 MSR 0x1AD、0x1AE、0x1AF；当 `turbo off`：**三者都不写**（相对 ser8989 的差异，见 §1.4）。

### 6.3 寄存器级格式

* **命令低字节**：Core/Cache 偏移命令（0x11 / 0x211）的 data 低 8 位是倍频请求。默认是读到的核心/缓存最大倍频，或 `ratio` / `ring` 指定的值。
* **平坦复制（ser8989 式默认）**：`replicated = core_max_ratio * 0x01010101`，把倍频广播到四个字节通道，写入：
  * MSR 0x1AD（`MSR_TURBO_RATIO_LIMIT`）= `replicated`（两个 dword 都是 `replicated`）
  * MSR 0x1AE（`MSR_TURBO_RATIO_LIMIT_SECONDARY`）= `replicated`
  * MSR 0x1AF（`MSR_TURBO_RATIO_ACTIVATION`）= `replicated | BIT63`（高 dword 的 bit31 置位 = 激活信号量）
* **逐档 `bins`**：18 个通道按小端打包成 3 个 64 位值：
  * `0x1AD`：通道 0..7（1C..8C），dword 低 = 通道 0..3，高 = 通道 4..7
  * `0x1AE`：通道 8..15（9C..16C）
  * `0x1AF`：低 dword = 通道 16..17（17C/18C），高 dword 的 bit31 置位（即整 64 位 bit63）作为激活信号量；布局未定义的通道（0x1AF 的字节 2..7）复制第 18 档（保证平坦模式与 ser8989 的 `replicated | BIT63` 高 dword 逐位一致）
* `MAX_STEPS = 9`：最坏情况 3 个偏移 + VCCIN + uncore + 3 个 turbo MSR + OC lock = 9 步。

> **实现说明（2026-12 修复）：** 上述 18 通道布局由核心库 `bins_msr_values()` 按通道分别打包：1C–8C → 0x1AD、9C–16C → 0x1AE、17C/18C → 0x1AF 低 dword（此前版本曾把同一个 64 位值写满三个 MSR，只有 1C–8C 逐档生效，该差异已如实记录并修复）。平坦解锁（未给 `bins` 表）的寄存器内容与修复前及 ser8989 原始行为逐位一致，R730 已验证路径不受影响；9C–18C 通道的写入属结构级实现，尚待 >8 核（10/12/14/16/18 核 E5 v3）真机验证。

真机验证示例（R730 双 E5-2643 v3）：CPU1 `37/37/36/36/35/35`、CPU2 `34/34/33/33/32/32` 的逐核心数档位全部在 OS 内确认生效。

## 7. Uncore 控制

### 7.1 概念

Uncore（ring / cache 域）有自己的倍频范围，可用一个 `[min, max]` 窗口描述：上限决定负载时的 uncore 频率，下限防止空闲时降得过低（或按需要固定窗口）。对解锁后的系统调整 uncore 可以平衡性能与功耗/稳定性。

### 7.2 实现规则

* `uncore <min> <max>|none`，每路可独立设置（`uncore2`..`uncore8`）；值域 8…63，且 min ≤ max（超出拒绝）。
* 默认未设置 = 不写 MSR 0x620。
* 硬件会自行钳制不喜欢的值（文档说明："不合适的值硬件自行钳制"）。
* 写入方式：读 MSR 0x620，保留高 32 位，仅替换低 32 位为 `max | (min << 8)`。

### 7.3 寄存器级编码

`MSR 0x620`（`MSR_UNCORE_RATIO_LIMIT`）低 dword：

```text
bits  7:0  max ratio
bits 15:8  min ratio
bits 63:32 保持原值（read-modify-write）
```

示例：

| 参数 | 低 dword |
|---|---:|
| `uncore 12 33` | `0x0000_0C21` |
| `uncore 29 29` | `0x0000_1D1D` |
| `uncore 33 33` | `0x0000_2121` |

真机验证：双路独立 uncore 窗口——一路钉死 30，另一路 10..35，仍可在空闲时降频。

## 8. OC_LOCK 行为

### 8.1 概念

OC_LOCK 是 `MSR 0x194`（`MSR_FLEX_RATIO`）bit 20。它一旦置位，在复位前保持（sticky），并阻止进一步的倍频/电压重编程——包括运行时调参器。重置（重启/复位）会清除该锁。

### 8.2 实现规则

* 每路一个 `lock on|off` 开关（默认 on）；`lock on` 在完成该路所有编程步骤后，对 MSR 0x194 做 read-modify-write：`rdmsr(0x194) | (1 << 20)`。
* 前条件检查要求编程前 bit 20 为 0；多路时驱动在切到后续 package 的 BSP 后，也会先检查该 package 的 MSR 0x194 bit 20，若已置位则跳过该路（例如本会话中已被 PEI 模块/旧驱动锁定）。
* **复位前保持**：OC_LOCK 置位后，运行时调参器（`turboedge.efi apply` 或驱动重入）无法再编程倍频（电压 via mailbox 同样被阻断）；重启后锁清除，可以重试。
* 与易失偏移的关系：FIVR 偏移在复位时清零；OC_LOCK 在复位前保持置位。也就是说：如果你在同一个 boot 会话里先用运行时工具改了偏移，再设了锁，那么后续同会话重写失败，但重启后偏移已清零、锁也清零，驱动会按参数块重新应用。这也解释了常见疑问："为什么偏移会复位而 OC_LOCK 要保持到复位？"——偏移是易失寄存器状态，OC_LOCK 是复位前保持的锁位；二者都在复位时清零，区别在于**复位前** OC_LOCK 阻断重写。
* 相对 ser8989：原驱动硬编码在最后置 OC lock；TurboEdge 通过 `lock` 独立开关支持每路关闭（用于调试/运行时调参器）。

## 9. UEFI 启动流程

### 9.1 概念

UEFI 固件启动大致分为：

1. **SEC**（Security）：复位向量后的早期初始化。
2. **PEI**（Pre-EFI Initialization）：内存与芯片组早期初始化；PEI core 按 **PEI DEPEX**（FFS section type `0x1B`）分发 PEIM，PEIM 通过 **PPI**（PEIM-to-PEIM Interface）通信。
3. **DXE**（Driver Execution Environment）：DXE core 按 **DXE DEPEX**（section type `0x13`）分发 DXE 驱动，驱动通过 Protocol 通信；提供 Boot Services/Runtime Services。
4. **BDS / OS**：启动设备选择，加载操作系统。

**S3 resume 的关键差异：** 从睡眠（S3）唤醒时，固件走 PEI 恢复路径（PEIM 会再次被 dispatch），但 **DXE 驱动不会在该恢复路径上重新被 dispatch**。因此只在 DXE 阶段注入驱动的方案，睡眠唤醒后会丢失解锁——这是 [v3x4 #9](https://github.com/freecableguy/v3x4/issues/9) 的问题，也是 `turboedge-pei` 存在的原因（第 11 节）。

### 9.2 本项目在两阶段的部署

```text
正常启动（Dell 13G / 非 Dell 主板）：
  SEC → PEI（非 Dell 可选 turboedge-pei：每次启动都跑）→ DXE（turboedge-dxe，DEPEX 仅 MP Services）→ BDS/OS

S3 resume（支持 S3 的非 Dell 主板）：
  SEC → PEI（turboedge-pei 重新应用参数）→ 恢复 OS；DXE 驱动不会被 dispatch
```

* **Dell PowerEdge 无 S3**：R730 实测 Windows `powercfg /a` 报告 S1/S2/S3/休眠/S0 低电量待机全部“系统固件不支持此待机状态”。因此 Dell 镜像管线故意不包含 ser8989 的 S3-resume DEPEX 路径，也不注入 PEI 模块；`dellimg --ffs` 会拒绝 PEIM。
* **非 Dell X99 平台**：DXE 驱动（`turboedge-dxe.ffs`）可注入 DXE 卷用于正常启动；S3 是真实场景（32 位 PEI core 的 AMI 固件），如需覆盖 resume 路径，可再/改注入 `turboedge-pei.ffs`（第 11 节）。

### 9.3 Dell 特有发现：S3 Save State 缺失、移除后过早 dispatch 与 ConOut 卡死

ser8989 的 DXE 驱动 DEPEX 依赖 5 个协议（含 S3 Save State 等）。**Dell PowerEdge 13G 固件缺少 S3 Save State DXE 协议，原驱动的 5 依赖 DEPEX 无法满足，因此无法运行**；移除 S3 Save State 依赖（GUID）后驱动才能运行，但此时会**过早 dispatch**（控制台栈尚未建立）。其无条件的 `ConOut->OutputString` 调用随即在 POST 的 "Loading BIOS Drivers" 处卡死。

已验证的修复（以及本项目的设计约束）：

* 为在 Dell 13G 上运行，原驱动先移除 S3 Save State GUID；移除后因过早 dispatch，还须 NOP 掉两处 print 调用（两者都必须做：只移除 GUID 不够）；
* TurboEdge 重写**完全不触碰 ConOut**：DEPEX 只依赖 MP Services；状态只通过 PC 扬声器 beep 报告；
* 所有失败路径返回 `EFI_SUCCESS`：调优驱动绝不能阻断它调优的机器的启动；
* Dell 13G 固件不提供 S3 Save State DXE 协议（且不支持 S3），不需要 ser8989 的 S3 Save State DEPEX 路径。

完整逆向见 [ser8989-re.md](ser8989-re.md) §2、§3、§9。

## 10. DXE 驱动架构

### 10.1 定位与构建

* 源码：`src/turboedge-dxe`，`no_std` Rust UEFI boot-service driver（PE 子系统 `EFI_BOOT_SERVICE_DRIVER`），产物 `turboedge-dxe.efi`，再由 `dellimg pack` / 默认 FFS 打包为 `turboedge-dxe.ffs`（FFS type `0x07` DXE driver）。
* DEPEX：仅 `PUSH {3FDDA605-A76E-4F46-AD29-12F4531B3D08（MP Services Protocol）} END`（无 S3 Save State、无 PCD）。
* 设计约束：不碰 ConOut；只有 MP Services 依赖；失败返回 `EFI_SUCCESS`。
* 配置来自 PE 节 `.tepara` 中的 `TECF` 参数块（第 13 节），启动时读回；损坏块 → 直接返回 `EFI_SUCCESS`（空操作）。

### 10.2 入口与执行流程

`efi_main(ImageHandle, SystemTable)`：

1. 读取 `.tepara` `TECF` 参数块并校验校验和；有效性只来自块自身（不比较编译期常量，否则 `dellimg tune` 改写后的块会被拒绝）。无效 → `EFI_SUCCESS`。
2. 先检查 `CPUID(1).EAX` 是否属于 306F2/F3/F4；不匹配直接 `EFI_SUCCESS`（在访问 MP Services 或任何型号相关 MSR 之前安全空操作）。
3. 通过 `BootServices->LocateProtocol(MP Services GUID)` 定位 MP Services 协议；失败 → `EFI_SUCCESS`。
4. `GetNumberOfProcessors`、`WhoAmI`；`WhoAmI` 失败 → `EFI_SUCCESS`（不猜测当前 BSP）。若当前不是 processor 0，调用 `SwitchBSP(0, EnableOldBSP = TRUE)` 切到 BSP 并记录 `switched`；失败 → `EFI_SUCCESS`。
5. 前条件检查（当前 BSP）：再次确认 CPU 型号后写 `IA32_BIOS_SIGN_ID`（MSR 0x8B）= 0、执行 `CPUID(1)`、再读 `rdmsr(0x8B)` 高 32 位与 `rdmsr(0x194) & BIT20`；不匹配则若 `switched` 切回原 BSP 并返回 `EFI_SUCCESS`（礼貌拒绝）。
6. 枚举 package：共享核心库 `turboedge_core::mp::package_leaders` 以 processor 0（当前 BSP）为 slot 0，扫描 processor 索引 1..`min(n,1024)`；`GetProcessorInfo` 返回的 `StatusFlag` 过滤 disabled/unhealthy 处理器（`StatusFlag == 0` 视为固件未提供、按可用处理），其余 package 按 package 号升序映射到 slot 1..7（不要求 package 号从 0 连续）。若固件完全不提供 package 信息，回退到 ser8989 first/last 方案（slot0=0、slot1=n-1）；不存在的 slot 为 `None`，直接跳过。
7. 对每个 slot `k = 0..8`：
   * 跳过不存在的 package；
   * 若 `cpus[k] == CpuConfig::IDENTITY` 且 `turbo[k] == false` 且 `lock[k] == false`，跳过该 slot（无操作）；
   * `k > 0` 时切换到该 package 的 leader BSP；若 `SwitchBSP` 失败则跳过；成功则置 `switched` 并检查该 package 的 MSR 0x194 bit 20（已锁定则跳过）；
   * `program_socket`：先 `probe_steps` 读 Core/Cache 最大倍频，再 `program_steps` 生成步骤并 `run_steps` 执行（mailbox 状态错误会中止该路，但驱动仍继续其他路/返回成功）。
8. 若 `switched` 为真则切回原 BSP（即使 `orig == 0`、循环中曾切到其他 package 也会切回）；若参数块配置了 `beep`，通过 PIT channel 2 鸣响一声（divisor：low 4000 / med 1000 / high 256）；返回 `EFI_SUCCESS`。
9. `panic_handler` 自旋停机（无控制台输出）。

MP Services 标准 EDK2 vtable 布局（DXE EFI_MP_SERVICES_PROTOCOL）：+0x00 `GetNumberOfProcessors`、+0x08 `GetProcessorInfo`、+0x10 `StartupAllAPs`、+0x18 `StartupThisAP`、+0x20 `SwitchBSP`、+0x28 `EnableDisableAP`、+0x30 `WhoAmI`（ser8989 逆向确认无非常规用法）。

### 10.3 共享核心库与 UEFI Shell 应用

* `src/turboedge-core`：`no_std` 纯逻辑协议库，包含 OC mailbox 命令编码、电压/SVID 量化、MSR 步骤计划、前条件检查、`TECF` 参数块格式与校验、`\turbo-unlock.ini` 解析器（`ini` 模块，UTF-8/注释/`key = value`/`[cpuN]` 节/全多路参数与 `chain_target`、`chain_target_disk`），以及通用 PI MP Services 结构与 package 枚举逻辑（`mp` 模块）；前端只在 `run_steps` 中把它们翻译成真实 `rdmsr`/`wrmsr`，因此硬件序列、INI 语法与 package 枚举策略可在宿主机单元测试（43 个测试，对齐真机验证过的载荷、解析规则与 PI 规范语义）。
* `src/turboedge-efi`：UEFI Shell 应用 `turboedge.efi`（从 Release 下载或本地构建；`dist/` 只是本地工作/构建目录，仓库不提交），在控制台已初始化的 Shell 环境运行，也可改名放在 `\EFI\BOOT\BOOTX64.EFI` 由固件直接启动：
  * `turboedge`（无参数，或 `turboedge apply` 无参数）：从**自身所在卷的根目录**读取 `\turbo-unlock.ini`（经 LoadedImage 的 DeviceHandle 打开 SimpleFileSystem）；按文件把全部多路参数（`core/cache/sa/vccin/svid/uncore/ratio/ring/bins/turbo/lock`、`beep`；裸键作用于全部 8 路 slot，`core2` 等后缀或 `[cpu1]..[cpu8]` 节单独指定一路）一次性编程，然后完全按 nv-uefi-unlocker 的 chainload 流程交接 OS loader：`chain_target` 钉死路径 → 固件 BootOrder（跳过 BootCurrent 与本卷；解析 `OptionScope` 三种形态：完整卷前缀/空路径 bulk 卷扫描、短格式 HD 按分区身份+尾节点匹配、短格式 FILE 全卷搜索且本卷最后兜底）→ 内置候选（`bootmgfw`、各 Linux shim/grub 等）→ 其他卷上的通用 `\EFI\BOOT\BOOTX64.EFI`（5 秒任意键中止留 Shell）；`LoadImage` 使用卷设备路径 + FilePath 节点拼出的完整路径，`StartImage` 交棒；选定目标后即使 LoadImage 失败也不再回退后续候选。INI 缺失时按“无参数”继续 chainload；INI 读取/解析/取值/重复键错误则整份拒绝、不写硬件且不 chainload，交还固件启动管理器；`chainload = off` 只执行参数、留在 Shell。逐路诊断用 `turboedge info`。
  * `turboedge info`：仅逐路诊断转储（不读 INI、不 chainload）；
  * `turboedge apply <params...>`：命令行参数直接编程，不 chainload（参数词表与 `bake/tune` 相同，例如 `turboedge apply core -30 vccin 1800 svid on uncore 12 33 turbo on lock on`）；
  * `turboedge help`：帮助。
  * INI 解析规则与 nv-uefi-unlocker 的 `tx.ini` 同风格：UTF-8（接受 UTF-8 BOM、拒绝 UTF-16 BOM）、CRLF/LF/CR、`#`/`;` 注释、`key = value`；语法/取值/重复键错误整份拒绝（不写入任何硬件）、未知键警告并忽略；`svid = on` 未显式给 `vccin` 时自动补 1800 mV（立即生效的 FIVR bug 点），显式 `vccin = none` 则不自动补且因无 VCCIN 命令屏蔽该路 SVID 位；模板见 `docs/turbo-unlock.ini`。
  * 它复用同一 `turboedge-core` 序列与前条件；在 OC_LOCK 置位后无法再改倍频/电压（第 8 节）。

## 11. PEI 模块架构

### 11.1 为什么需要 PEI

如第 9 节，S3 resume 不会重新 dispatch DXE 驱动。对于支持 S3 的非 Dell 主板（X99 工作站等），只在 DXE 注入会在每次睡眠唤醒后丢失解锁。解决方式是同时在 **PEI 阶段**运行一个模块：PEI core 在每次启动（包括 S3 resume）都会按 DEPEX dispatch PEIM。非 Dell X99 并非必须使用 PEI 模块：DXE 驱动同样可以注入 DXE 卷用于正常启动；PEI 模块覆盖的是 S3 resume 以及每次启动重新应用参数。

`turboedge-pei` 是 ser8989 `S3TurboHack` PEI 模块的净室重写（逆向见 [ser8989-re.md](ser8989-re.md) §10），并修正了原模块的若干限制。

### 11.2 实现：IA32 PEIM 与双 PPI 路径

* 源码：`src/turboedge-pei`；目标 `i686-unknown-uefi`（**IA32**，PE32 machine `0x014C`、subsystem `0x0B`）。这是必须的：X99 时代 AMI 固件几乎都是“32 位 PEI core + 64 位 DXE”；64 位 PEIM 会被 32 位 PEI core 静默跳过。反之，64 位 PEI core 也会静默跳过 IA32 PEIM（注意）。
* FFS 容器：PEIM，FFS type `0x06`；由 `dellimg pack-pei` / `bake --pei` 生成；使用**自己的 GUID**（不替换 `PchS3Peim` 的 `271DD6F2-54CB-45E6-8585-8C923C1AC706`），按普通 PEIM 插入 PEI FV 即可，平台真正的 PCH S3 恢复模块保持完整。
* PEI DEPEX（section type `0x1B`）：

  ```text
  PUSH {EE16160A-E8BE-47A6-820A-C6900DB0250A}   ; PI-spec MP-services PPI
  OR
  PUSH {01F34D25-4DE2-23AD-3FF3-36353FF323F1}   ; AMI 族 anchor PPI
  END
  ```

  两个 PPI 任一在位即 dispatch。
  * `{EE16160A-…}` 是 PI 规范 `gEfiPeiMpServicesPpiGuid`，vtable 布局由规范固定，是本模块**唯一会调用**的 MP PPI。
  * `{01F34D25-…}` 并非 MP-services PPI：经 Dell 13G 镜像核查，它安装的是 Intel 参考代码谱系的 23 函数 get/set 配置/访问接口；ser8989 的 PEI 模块仅把它作为 dispatch 时机锚点，从不调用。本模块保持这一角色（只探测存在性），在只有该 PPI 的板子上退化为 BSP 单路编程。
* **每次启动都运行**：不区分正常启动与 S3 resume，不调用 `GetBootMode`；不需要 ser8989 的 `PchS3Peim` 伪装尾部（原模块调用 `CreateHob`/构建 PPI descriptor 来冒充被替换的 `PchS3Peim`）。本模块使用自己的 GUID，无需该簿记。
* 无控制台（PEI 没有 console）；状态只通过 PC 扬声器 beep；任何失败路径返回 `EFI_SUCCESS`，不阻断启动。

### 11.3 入口流程与 IA32 调用约定

入口 `pei_main(_file, pei_services)`（IA32 上 `efiapi` 为 32 位调用约定；PEI services 表项在 IA32 上是 4 字节指针，偏移是 x64 的一半）：

1. 读取 `.tepara` `TECF` 参数块；校验和无效 → `EFI_SUCCESS`。
2. 先检查 `CPUID(1).EAX` 是否属于 306F2/F3/F4；不匹配直接 `EFI_SUCCESS`（在访问 PPI、MP Services 或任何型号相关 MSR 之前安全空操作）。
3. 通过 `PeiServices->LocatePpi`（IA32 偏移 32；同样由 ser8989 分析确认 GetBootMode 为 40、GetHobList 为 48）查找 PI-spec MP-services PPI：
   * **找到 PI MP PPI**：
     * `GetNumberOfProcessors`、`WhoAmI`；`WhoAmI` 失败则安全返回；若非 processor 0 则 `SwitchBSP(0, TRUE)` 并记录 `switched`；
     * 在当前 BSP 做前条件检查（与 DXE 相同的三项：CPUID ∈ 306F2/F3/F4，`IA32_BIOS_SIGN_ID` 高 32 位 = 0，MSR 0x194 bit20 = 0，且型号检查在 MSR 读写之前）；失败则若 `switched` 切回原 BSP 并返回 `EFI_SUCCESS`；
     * `package_leaders(n)` 使用与 DXE 相同的共享核心库枚举逻辑（slot 0 为 BSP 所在 package，其余按 package 号升序，过滤 disabled/unhealthy，无拓扑信息时回退 first/last）；
     * 按 slot 逐路编程：slot 0 为 BSP 所在 package；`k > 0` 切换到对应 leader 并检查该 package 的 OC_LOCK；跳过 identity slot；`program_socket` 复用与 DXE 相同的 `probe_steps`/`program_steps`/`run_steps`；最后仅在 `switched` 为真时切回原 BSP；
     * 若配置 beep 则鸣响；返回 `EFI_SUCCESS`。
   * **未找到 PI MP PPI**（由 `{01F34D25-…}` anchor 触发 dispatch）：
     * 确认 anchor PPI 在场（只探测，不调用接口）；
     * 在当前 BSP 做前条件检查；
     * 仅编程 socket 0（`cpus[0]`、`turbo[0]`、`lock[0]`），如果配置非空/开关打开；这正是 ser8989 PEI 模块的单路能力上限；
     * 若配置 beep 则鸣响；返回 `EFI_SUCCESS`。
4. PPI vtable 按 IA32 指针大小（4 字节）布局，偏移是 DXE x64 协议的一半：`+0x00` GetNumberOfProcessors、`+0x04` GetProcessorInfo、`+0x08` StartupAllAPs、`+0x0C` StartupThisAP、`+0x10` SwitchBSP、`+0x14` EnableDisableAP、`+0x18` WhoAmI；PPI 函数多一个首参：`(PeiServices, This, …)`。（DXE x64 的偏移才是 `+0x00/+0x08/+0x20/+0x30`；PEI 核心是 32 位时绝不能照搬 x64 偏移。）

### 11.4 与 ser8989 PEI 模块的差异

| 原始 `S3TurboHack`（ser8989） | `turboedge-pei` |
|---|---|
| FFS GUID = `PchS3Peim`（只能替换） | 自有 GUID——插入 PEI FV，`PchS3Peim` 保持完整 |
| 旋钮靠逐机器改写 opcode 字节（NOP/`wrmsr`、立即数） | `TECF` 参数块（`.tepara`），由 `bake --pei` / `tune` 改写 |
| 无 CPUID / 微码 / OC lock 检查，盲目编程 | 完整三项前条件检查（不满足则安全空操作） |
| 仅 socket 0（因为当时板子 PEI 无 MP-services 接口可用） | 双路径：有 PI-spec MP-services PPI 时按 package 逐路编程（与 DXE 同能力）；只有 `{01F34D25-…}` anchor 时退化为 BSP 单路（ser8989 上限） |
| DEPEX 仅依赖 `{01F34D25-…}` | `PUSH {EE16160A-…} OR PUSH {01F34D25-…} END`，任意一个在位即 dispatch |
| 每次启动 + `PchS3Peim` 伪装尾部 | 每次启动，无伪装（自有 GUID） |

### 11.5 构建、打包与使用位置

* 构建：`rustup target add i686-unknown-uefi` 后 `cargo pei`（别名 `build --release -p turboedge-pei --target i686-unknown-uefi`）。
* 带参：`dellimg bake --pei <out.ffs> [--] <params...>`（隔离 `target/bake`）；`dellimg tune` 同样支持 PEIM 模板；`dellimg params` 识别 DXE 与 PEIM。
* 注入：UEFITool 打开 BIOS，把 `turboedge-pei.ffs` 插入 PEI 卷（Insert after 任意 PEIM）；PEI 卷没有空位时也可对现有 `PchS3Peim` 做 Replace as is（优先插入，以免失去真正的 PCH S3 恢复模块）。前置：用微码工具（mmtool）移除 306F2 微码，否则前条件拒绝（安全空操作）。
* **使用位置**：非 Dell X99 可用 UEFITool 把 `turboedge-dxe.ffs` 注入 DXE 卷（正常启动解锁），并按需把 `turboedge-pei.ffs` 注入 PEI 卷覆盖 S3 resume（或单独使用 PEI）；两种路径都需先用微码工具移除 306F2 微码。Dell 不需要 PEI 模块：Dell 无 S3；`dellimg --ffs` 明确拒绝 PEIM，Dell 镜像管线不管理主板 PEI 卷。
* **与 DXE 同装**：PEI 先跑并设置 OC lock；DXE 随后看到 OC lock 已置位，前条件检查会使其跳过（正常启动时）。双装时建议 PEI 版 `beep off`，避免两声。只有 AMI anchor PPI 的板上 PEI 只编第一路（ser8989 PEI 模块的能力上限）。
  * 若希望由 DXE 在正常启动补齐其余路（按当前实现核对）：DXE 的前条件检查在当前 BSP（socket 0 所在 package）上执行；若 PEI 默认 `lock on` 已置位 socket 0 的 OC_LOCK，DXE 会因前条件失败整体返回，不会补齐其余路。需要依赖 DXE 补齐其余路时，PEI 版应设 `lock off`（或在双装场景下另行配置），使 DXE 能通过前条件并按完整 v7 参数逐路编程。
* **验证状态**：构建、FFS 容器、参数管线已结构验证；真机 S3-resume 验证尚待 X99/非 Dell 板用户回报。

## 12. 多路编程

### 12.1 概念

Haswell-EP 服务器可有多路（2 / 4 / 8 socket）。每一路都有自己的 packages、各自的 FIVR/mailbox 状态与 OC_LOCK。驱动不按机型硬编码路数，而是启动时经 MP Services 枚举在位 package 并逐路编程；`TECF` v7 参数块提供 8 个 socket slot。

### 12.2 枚举与逐路流程

* **当前 BSP 对齐**：DXE、PEI 与 UEFI Shell 应用都先 `WhoAmI`；`WhoAmI` 失败时安全退出/报错，不猜测当前 BSP。若当前不是 processor 0，则 `SwitchBSP(0, TRUE)` 并记录 `switched`；所有退出路径（前置条件失败、正常结束、Shell 应用提前返回）都只在确实切换过时切回原 BSP，包括 `orig == 0` 但循环中曾切到其他 package 的情况。
* **CPU 型号 gate**：三个前端都在访问 MP Services、PEI PPI 或任何型号相关 MSR 之前检查 `CPUID(1).EAX ∈ 306F2/F3/F4`；不匹配时直接安全空操作（PEI 与 Shell 应用也不会读写 0x8B/0x194 等 MSR）。
* **package 枚举**：共享核心库 `turboedge_core::mp::package_leaders` 使用 `GetProcessorInfo(processor)` 的 `Location.Package` 与 `StatusFlag`。扫描上限 1024；disabled/unhealthy 处理器不作为 leader 候选（`StatusFlag == 0` 视为固件未提供而按可用处理）。slot 0 固定为 processor 0（当前 BSP）所在 package；其余 package 按 package 号升序映射到 slot 1..7，不假设 package 号从 0 开始或连续。若固件完全不提供 package 信息，回退到 ser8989 first/last 方案（slot0=0、slot1=n-1）。
* **per-socket 配置**：
  * `cpus[k]`：每路 `CpuConfig`（偏移、VCCIN、SVID、uncore、ratio/ring、bins）；
  * `turbo[k]` / `lock[k]`：每路的解锁/OC lock 开关；
  * `svid[k]` 作为 `CpuConfig.svid_disable` 随该路 VCCIN 命令生效。
* **逐路执行**：slot 0 用当前 BSP；`k > 0` 切换到该 package 的 leader（`SwitchBSP(leader, EnableOldBSP = TRUE)`），若切换失败则跳过；成功后置 `switched` 并检查该 package 的 `MSR 0x194 bit20`——若本会话中已被锁定则跳过整路（例如 PEI 已经编程过）。
* **2 路机器**：slot 3..8 自然 `None`，直接跳过。
* **PEI 路径**：有 PI-spec MP PPI 时与 DXE 同能力（逐 package）；只有 `{01F34D25-…}` anchor 时只编 BSP 所在的第一路。
* **验证边界**：R730 真机上的双路参数生效记录来自旧 v6 路径（`SwitchBSP(n-1)`），早于 v7 的 `GetProcessorInfo` package 枚举路径；2026-12 的 R730XD 实验又受到 R620 12G non-EPP 电源 / iDRAC 不匹配干扰。因此当前 v7 路径需要在恢复正确 13G EPP 电源与健康 iDRAC 后重新做 stock/修复版 A/B 硬件验证；**4 路/8 路机的多路枚举也未做真机验证**（仅结构级测试）。公开示例里的 R930（4 路）/8 路 EX 板参数用于说明参数语法。
* **平台适用范围（Dell 专属 vs 通用 x86）**：
  * `EFI_PROCESSOR_INFORMATION` 的 48 字节布局、`StatusFlag` 语义、非连续/非零 package 号处理、BSP 保存/恢复与 `WhoAmI` 失败处理：**通用 UEFI/PI 规范与通用 x86 固件问题**，不是 Dell 专属。Dell 13G 的 `CpuMpDxe` 只填经典 24 字节前缀（所以旧 24 字节 DXE 缓冲不溢出，但把 APIC ID 当 package；旧 16 字节 PEI 缓冲在 Dell 上也会越界）；48 字节结构对新旧固件都安全。
  * x86_64 `cpuid` 的 EBX/RBX clobber：**通用 x86_64 ABI/编译器问题**，与平台无关（旧 IA32 代码已声明 clobber）。
  * “先查 CPUID 型号、再访问型号相关 MSR”：**通用 x86 安全模式**；其中受支持 CPUID 列表（306F2/F3/F4）与 0x8B/0x194/0x150 等具体 MSR 属于 Haswell-EP 专属。
  * 真正 Dell/AMI 专属的外围是：Dell 13G 镜像管线、PEI 的 AMI anchor PPI `{01F34D25-…}`，以及本项目的 Dell 注入/ServiceTag 工具；MP/BSP 健壮性修复本身应视为通用 x86 修复。

### 12.3 参数寻址规则

* 不带路号的旋钮作用于第 1 路。
* 未单独寻址的路默认**镜像第 1 路**（`cpu2..cpu8` 默认 `same`）；`off` 表示完全不碰该路；`custom` 使用该路自己的值（`core2`、`cache2`、`sa2`、`vccin2`、`uncore2`、`ratio2`、`ring2`、`bins2` 等，点任一路号参数即隐含该路 `custom`）。
* 带路号的旋钮（如 `core3`、`turbo5`）只作用该路。
* 未提到的旋钮保持模板原值（`tune`）或默认值（`bake`）；越界一律拒绝。

## 13. 参数块设计（`TECF`）

### 13.1 概念

驱动本身没有命令行：配置直接存进 PE 文件的独立节区 `.tepara`，是一个带校验和的 336 字节记录（`TECF` v7，8 路 slot）。驱动启动时读回这个块并以其为准（不是编译期常量），因此：

* `dellimg tune` 可以不改编译产物代码，只重写参数块和校验和，结果与 `dellimg bake` 用同样参数编译出的 FFS **逐字节相同**；
* 块损坏（校验和不对）时驱动/模块变成空操作，绝不会用错误参数编程；
* `dellimg params` 可读出任意驱动/镜像当前携带的参数；
* 同一组参数对应环境变量 `TURBOEDGE_*`（供 `cargo dxe` / `cargo pei` / `dellimg bake` 使用）。

### 13.2 v7 布局（336 字节，小端，无 padding）

```text
偏移    大小  字段
0x00    4     magic = "TECF"
0x04    2     version = 7
0x06    2     size = 336
0x08    4     flags：每 socket 一个 4-bit nibble（k 从 0 起）
              bit 4k+0 = turbo unlock
              bit 4k+1 = OC lock
              bit 4k+2 = SVID / FIVR bug disable（挂在该路 VCCIN 命令上）
              bit 4k+3 = 该路镜像 socket 1（"same"）
0x0C    2     beep：PIT divisor（0 = 静音；low 4000 / med 1000 / high 256）
0x0E    2     checksum：除本字段外块内所有字节求和（本字段按 0 计），小端 u16
0x10    40 × 8  cpu[0..7]，每个 CpuParams 40 字节：
               +0x00 i32 core_mv
               +0x04 i32 cache_mv
               +0x08 i32 sa_mv
               +0x0C u16 vccin_mv        （0 = 不写 VCCIN）
               +0x0E u8  uncore_min      （0/0 = 不碰 MSR 0x620）
               +0x0F u8  uncore_max
               +0x10 u8  core_ratio      （0 = 熔丝最大值）
               +0x11 u8  ring_ratio      （0 = 熔丝最大值）
               +0x12 [u8;18] bins        （1C..18C；0 = 该档默认）
               +0x24 [u8;4] reserved（补零，保证 40 字节无隐式 padding）
总大小 = 16 + 40 × 8 = 336 字节（const assert 检查布局）
```

未触碰的旋钮为零：`core/cache/sa = 0`，`vccin = 0`，`uncore = 0/0`，`ratio/ring = 0/0`，`bins = 0`。

### 13.3 v6 布局（96 字节，旧双路驱动）

* 旧 v6 双路驱动使用 96 字节块、2 路、扁平 flags：`TURBO_UNLOCK (bit0)`、`OC_LOCK (bit1)`、`CPU2_SAME (bit2)`、`SVID_DISABLE (bit3)`、`SVID_DISABLE_CPU2 (bit4)`、`TURBO_UNLOCK_CPU2 (bit5)`、`OC_LOCK_CPU2 (bit6)`。
* `dellimg params` / `info` 照常识别并显示 v6 块；`tune` 对 v6 模板**写回 v6**（其 PE 节区物理上只有 96 字节）并拒绝 `cpu3`..`cpu8`；`bake` 永远产出 v7。
* 新驱动默认参数在 ≤2 路机器上的行为与 v6 旧驱动完全一致（slot 3..8 不在位，自动跳过）。

### 13.4 默认值与语义规则

默认 = 真机验证过的 **R630 基线预设**：

| 旋钮 | 默认 |
|---|---|
| `core` | −25 mV |
| `cache` / `sa` | 0（不动） |
| `vccin` | 1800 mV |
| `svid` | on |
| `uncore` / `ratio` / `ring` / `bins` | 未设置 |
| `cpu2`..`cpu8` | same（全部镜像第 1 路） |
| `turbo` / `lock` | on / on（每路） |
| `beep` | off |

语义规则：

* 不带路号的旋钮作用于第 1 路；带路号的旋钮（路号 2..8）只作用该路并隐含 `custom`。
* 未单独寻址的路镜像第 1 路（`cpu2..cpu8` 默认 `same`）；板子上实际在位的路由驱动开机枚举决定。
* 未提到的旋钮保持模板原值（`tune`）或默认值（`bake`）；越界值一律拒绝，不做钳制。
* 参数块与 PEI/DXE 产物：两者使用同一套语法/格式，但 DXE 与 PEI 是两个独立产物，各自 `bake`/`tune`（不要把一个产物的参数块当作另一个产物的 FFS 使用）。
* 环境变量：`TURBOEDGE_*` 与参数一一对应（`cargo dxe` / `cargo pei` / `dellimg bake` 都认）；完整变量表见 [dellimg.md](dellimg.md)。`dellimg params <file>` 打印的 build knobs 就是这套变量的当前值。

## 14. 运行时行为与复位语义

### 14.1 单路执行顺序

```text
（前条件：CPUID ∈ 306F2/F3/F4；IA32_BIOS_SIGN_ID 高 32 位 = 0；MSR 0x194 bit20 = 0）
        │
        ▼
probe_steps：读 Core 最大倍频（0x80000001）、读 Cache/Ring 最大倍频（0x80000201）
        │
        ▼
program_steps（按配置省略）：
  Core 偏移 + 倍频请求     cmd 0x11
  Cache 偏移 + 倍频请求    cmd 0x211
  SA 偏移                  cmd 0x311
  VCCIN + SVID 屏蔽        cmd 0x13（不检查状态）
  uncore 窗口              MSR 0x620（保留高 32 位）
  Turbo 倍频 MSR           0x1AD / 0x1AE / 0x1AF（bit63 激活）
  OC lock                  MSR 0x194 |= bit20（若 lock on）
        │
        ▼
beep（若配置）→ 返回 EFI_SUCCESS
```

多路时对每个枚举到的 package 重复上述流程（各自检查 OC_LOCK）；每步仅按设计做一次状态检查；错误不阻断启动。

### 14.2 持久镜像改动 vs 易失运行时状态 vs 复位前保持

| 状态 | 持久性 | 说明 |
|---|---|---|
| Haswell-EP 家族微码擦除 + FIT 修复 | **永久微码前置改动（唯一）** | Turbo Unlock 所需的唯一永久微码前置改动；刷回官方镜像即还原。406F1（Broadwell）保持 |
| TurboEdge 驱动 / `TECF` 参数块 / NVMe 插入 / POST 品牌改名 | **持久镜像改动** | 同样属于修改后的 BIOS 镜像内容；刷回官方镜像即还原 |
| FIVR 偏移（Core/Cache/SA）、VCCIN、SVID 屏蔽、uncore 窗口、Turbo 倍频 MSR | **易失运行时硬件状态** | 写入 mailbox/MSR，复位即清零；每次启动由驱动/PEIM 按参数块重新应用 |
| OC_LOCK（MSR 0x194 bit 20） | **复位前保持** | 同一 boot 会话内阻断后续倍频/电压重编程；复位时清除，下次启动重新按参数应用 |
| FIVR "bug" 生效条件 | VCCIN = 1800 mV 时立即生效；其他 VCCIN 值需**完全断电**，热重启不行 | 硬件限制 |
| 确认音 beep | 每次驱动/模块成功执行后一声（若配置） | PIT ch2；low/med/high 对应 S3TurboTool 音高表 |

**持久性说明：** 唯一的永久微码前置改动是擦除 Haswell-EP 微码家族并修复 FIT；驱动注入、参数块、NVMe 驱动插入与 POST 品牌改名同样是持久镜像内容，全部通过刷回官方 BIOS 还原。FIVR、VCCIN、SVID、Uncore 与 Turbo Ratio 设置是易失运行时硬件状态，由驱动/PEIM 在每次启动时重新应用；OC_LOCK 在复位前保持。

### 14.3 重置语义与运行时调参

* 重启/复位清除 FIVR 偏移、uncore/倍频 MSR 与 OC_LOCK；驱动/PEIM 在下次启动重新按 `TECF` 块应用。若要临时降低偏移/倍频，改参数块后重刷（`tune` + `dellimg` + verify + SPI），或用 UEFI Shell `turboedge.efi apply` 在复位前调整。
* 若 OC_LOCK 已置位（默认 `lock on`），同一会话内运行时调参器无法再编程倍频/电压；重启重试（锁与易失偏移都清零，驱动重新应用）。
* FIVR 偏移是易失的；OC lock 在复位前保持。这解释了"为什么偏移重启就清零，而 OC_LOCK 要等到复位"：二者都在复位清零，但 OC_LOCK 在复位前持续阻断重写。
* 刷回官方镜像还原全部持久镜像改动（微码擦除、驱动/参数块、NVMe 驱动、品牌改名）。修改过的镜像无法通过 **iDRAC Normal Firmware Update** 的 Dell 固件校验，厂商在线升级流程不接受；安装修改镜像需外部 SPI 编程器离线刷写裸镜像（`.hdr` 签名失效，不要刷 `.hdr`）。

### 14.4 恢复路径与 E5 v4 应急启动

恢复路径三条相互独立（详述见 [getting-started.md](getting-started.md) 第 5 章与 [faq.md](faq.md)）：

1. **E5 v4 应急启动恢复**：修改过的 13G BIOS 移除 Haswell-EP 微码家族（306F2/F3/F4），保留 Broadwell 微码家族（含 406F1）；TurboEdge 驱动在解锁序列前检查 CPUID，因此 E5 v4 不会执行 Haswell-EP 解锁路径；换装受支持的 E5 v4 可正常启动，随后刷回官方 BIOS 或调整参数重刷。此机制适用于本文档描述的 13G 实现，不是任意主板/固件故障的通用方案。
2. **Dell 13G iDRAC BIOS Recovery**：iDRAC 的 **iDRAC BIOS Recovery** 官方恢复路径可用，且只接受官方 BIOS 镜像；**iDRAC Normal Firmware Update** 会拒绝修改过的镜像，但这不等于 iDRAC BIOS Recovery 不可用。修改镜像通过外部 SPI 编程器安装，官方 BIOS 可通过 iDRAC BIOS Recovery 恢复。
3. **外部 SPI 编程器（独立路线）**：既用于安装修改后的裸镜像，也可用原始镜像备份离线恢复（拆机、SOP-16 芯片、CH341A + 夹具），与上述两条独立。

### 14.5 验证边界

* 真机验证仅限 R730（双 E5-2643 v3，BIOS 2.19.0；ser8989 血统驱动与 Rust `turboedge-dxe` 先后验证）与 R720（12G NVMe 插入镜像）；OS 内确认了逐核心数档位、单路 SVID 屏蔽 + 单路固定 VCCIN、双路独立 uncore 窗口、核心电压偏置。
* 13G 167 个 BIOS 版本 / 12G·11G 200 个包（123 唯一镜像）是**固件管线与结构验证**，不等于物理机测试；4 路/8 路多路枚举仅结构验证；`turboedge-pei` 的构建/FFS/参数管线已结构验证，真机 S3 resume 未验证。
* 详细数据、金标准哈希、静态差异、未验证项见 [validation.md](validation.md)。
