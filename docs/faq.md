# 常见问题（FAQ）

[中文](faq.md) | [English](faq.en.md) | [README](../README.md) | [README (EN)](../README.en.md)

本页以问答形式回答使用与理解本项目时最常见的问题。每个回答先给出直接结论，再给必要的技术细节；更深入的机制见 [architecture.md](architecture.md)，完整验证数据见 [validation.md](validation.md)，操作步骤见 [getting-started.md](getting-started.md)，命令行参考见 [dellimg.md](dellimg.md)，逆向报告见 [ser8989-re.md](ser8989-re.md)。

## 机制与兼容性

### TurboEdge 实际上改变了什么？

**一句话：** 它在修改过的 Dell PowerEdge 13G BIOS 中擦除 Haswell-EP 微码补丁、注入一个在启动时编程 OC mailbox/MSR 的驱动，使 E5 v3 可以全核解锁、FIVR/SVID 降压与 uncore 调节；另外为 13G/12G/11G 提供 NVMe 驱动插入（13G 原厂 BIOS 不支持从任意 NVMe 启动，可与解锁同时使用）、可在非 Dell X99 上使用的 DXE 驱动，以及面向非 Dell 主板的可选 PEI 模块（覆盖 S3 resume）。

具体改动分两类：

* **修改后 BIOS 镜像中的持久内容**：13G 上 `dellimg --ffs` 注入 `turboedge-dxe.ffs` 并隐含 `--fit-patch`——擦除 Haswell-EP 家族微码（306F2/F3/F4）并修复 FIT，这是 Turbo Unlock 所需的唯一永久微码前置改动（406F1 保留）。驱动注入、`TECF` 参数块、可选 `--nvme` 插入 NVMe 驱动（原厂 BIOS 不支持从任意 NVMe 启动，可与解锁同时执行）以及 `--brand`（默认开）把 POST 横幅型号行的 `PowerEdge` 改成 `TurboEdge`，同样是镜像中的持久改动；刷回官方镜像即可全部还原。
* **易失的运行时硬件状态**：驱动每次启动从 `TECF` 参数块读取配置，通过 OC mailbox（MSR 0x150）与 MSR 设置 Core/Cache/SA 电压偏移、固定 VCCIN、SVID 遥测屏蔽、uncore 窗口、Turbo 倍频 MSR，并可选置 OC_LOCK。FIVR 偏移、VCCIN、SVID、uncore 与倍频设置在复位时清零，由驱动/PEIM 在启动时重新应用；OC_LOCK 在复位前保持。详见 [architecture.md](architecture.md) 第 3–8、14 节。

### 为什么 Xeon E5 v3 默认 Turbo 倍频受限？

**一句话：** Xeon 的熔丝只定义了一个按活跃核心数递减的 Turbo 倍频表，且服务器 BIOS 加载的微码补丁封堵了超频 mailbox。

Haswell-EP 在熔丝里定义单核最大倍频与多核较低档位。没有解锁时，CPU 在所有核心满载时只能运行较低的多核倍频；BIOS 加载的微码补丁（如 306F2）使 OC mailbox 不接受超频写入，并可能由固件设置 OC lock。解锁的原理是让 CPU 运行基础微码 ROM（`IA32_BIOS_SIGN_ID` 读到 0）从而开放 OC mailbox，再把熔丝单核最大倍频请求到全部核心档位（或按 `bins` 逐档指定）。详见 [architecture.md](architecture.md) 第 1、2、6 节。

### 为什么必须移除 Haswell-EP 微码？

**一句话：** 因为 306F2（以及 ES/QS 的 306F3/F4）微码补丁会堵住超频 mailbox；不移除它，驱动的前条件检查会让它安全空操作，不会进行解锁编程。

Haswell-EP 内置基础微码 ROM；BIOS 还会从 flash 加载补丁微码。若 Haswell-EP 家族补丁仍在 flash/FIT 中，OC mailbox 不接受电压/倍频命令。`dellimg --fit-patch` 擦除整个 Haswell-EP 家族（306F2 量产 + 306F3/F4 ES/QS），删除其 FIT 表项并修复 FIT 表——只擦 306F2 不够，否则 ES/QS 芯片还会加载 306F3/F4 补丁。这是 Turbo Unlock 所需的唯一永久微码前置改动；刷回官方镜像即可还原，406F1（Broadwell）补丁保留不动。驱动注入、参数块、NVMe 驱动插入与 POST 品牌改名同样是镜像中的持久改动，也都随刷回官方镜像还原。驱动在编程前会检查 CPUID ∈ {306F2, 306F3, 306F4}、`IA32_BIOS_SIGN_ID`（MSR 0x8B）高 32 位为 0、MSR 0x194 bit20 为 0。详见 [architecture.md](architecture.md) 第 2 节与 [ser8989-re.md](ser8989-re.md) §5、§7。

### 修改在重启后仍然生效吗？

**一句话：** 分三类：微码前置改动和其他镜像改动持久保存在 BIOS 镜像中；FIVR 电压偏移等运行时硬件状态是易失的，重启清零后由驱动/PEIM 重新应用；OC_LOCK 在复位前保持。

* **永久微码前置改动**：Haswell-EP 家族微码擦除 + FIT 修复——Turbo Unlock 所需的唯一永久微码前置改动；406F1（Broadwell）补丁保留。
* **其他持久镜像改动**：驱动注入、`TECF` 参数块、NVMe 驱动插入、POST 品牌改名；它们同样保存在修改后的 BIOS 镜像中，刷回官方镜像即可全部还原。
* **易失运行时硬件状态**：FIVR 偏移（重启即清零）、固定 VCCIN、SVID 屏蔽、uncore 窗口、Turbo 倍频设置；每次启动由 `turboedge-dxe`（正常启动）或 `turboedge-pei`（每次启动，含 S3 resume）按参数块重新应用。
* **复位前保持**：OC lock（MSR 0x194 bit 20）在同一 boot 会话内保持置位，直到复位；置位后运行时调参器无法再编程倍频/电压，重启重试。
* FIVR "bug"（SVID 遥测屏蔽）只在 VCCIN 1800 mV 时生效；其他 VCCIN 值需要完全断电后生效，热重启不行。

详见 [architecture.md](architecture.md) 第 8、14 节。

### 为什么电压偏移可以复位，而 OC_LOCK 要保持到复位？

**一句话：** 两者都在复位时清除；区别是 OC_LOCK 在**复位前**持续阻断重写，而 FIVR 偏移是易失状态、复位时清零但本身不构成锁。

FIVR 偏移写入 FIVR 状态，重启/复位即清零；OC_LOCK 是 `MSR 0x194`（`MSR_FLEX_RATIO`）bit 20，置位后在当前 boot 会话内保持（sticky），并阻断后续的倍频/电压邮箱重编程。因此：在没有复位的情况下用运行时调参器改参数会因锁而失败；重启后锁和易失偏移一起清零，驱动/PEIM 在下次启动按 `TECF` 参数块重新应用。详见 [architecture.md](architecture.md) 第 8、14 节。

### VCCIN 和 SVID 是什么关系？

**一句话：** SVID 遥测屏蔽位（"FIVR bug" 位）挂在固定 VCCIN 的命令（cmd 0x13）载荷上；没有 VCCIN 命令就没有可挂载的载荷。

* `vccin <mV|none>`（1000…2500）通过 OC mailbox cmd `0x8000_0013` 设置固定 VCCIN；low 16 位是以 SVID quanta 表示的电压：`quanta = trunc(mV / 0.97) = (mV * 100) / 97`（1800 mV → 1855 = `0x73F`；1850 mV → 1907 = `0x773`）。
* `svid [1..8] on|off` 设置该命令 payload 的 bit31（SVID 遥测/FIVR "bug" 屏蔽）。
* `svid on` 的路若没有显式给 `vccin`，自动配置验证过的 **1800 mV**（除非点名了它的 `vccin`）；`vccin none` 时 SVID 位无法生效。
* 默认预设是 `vccin 1800`、`svid on`，即载荷 `0x8000_073F`。

详见 [architecture.md](architecture.md) 第 5 节与 [ser8989-re.md](ser8989-re.md) §5.2。

### 为什么 VCCIN 有特殊的 1800 mV 行为？

**一句话：** 硬件只在 VCCIN = 1800 mV 时立即启用 FIVR "bug"（SVID 遥测屏蔽）；其他 VCCIN 值需要完全断电后才生效。

这是 S3TurboTool 帮助文档也记载的硬件限制（见 [ser8989-re.md](ser8989-re.md) §5.2）：FIVR "bug" 只在 VCCIN 1800 mV 时生效；如果你设置 `svid on` 且 VCCIN 是其他值，该位要等到**完全断电**才生效，热重启不行。`svid on` 的路未指定 `vccin` 时自动配 1800 mV 就是为了命中这个验证过的生效点。详见 [architecture.md](architecture.md) 第 5、14 节。

### 为什么支持 E5 v3 而拒绝 E5 v4？

**一句话：** 底层可用的 OC mailbox/电压漏洞属于 Haswell-EP（E5 v3，CPUID 306F2/F3/F4）；E5 v4 是 Broadwell-EP（CPUID 406F1），不受这套硬件机制支持，驱动做 CPUID 检查后会礼貌拒绝。

驱动前条件要求 `CPUID(1).EAX ∈ {0x306F2, 0x306F3, 0x306F4}`（量产与 ES/QS 步进，门槛与 freecableguy/v3x4 一致）；其他任何 CPUID（包括 Broadwell 406F1）都返回 `EFI_SUCCESS` 空操作而不编程。拒绝 v4 也正是 v4 能安全用于应急启动的原因。详见 [architecture.md](architecture.md) 第 2.3、14.4 节。

### E5 v4 能用于应急启动恢复吗？

**一句话：** 能——这是已确立的机制，适用于本文档描述的 13G 实现；换上一颗受支持的 E5 v4 即可在修改过的固件下启动，然后恢复官方 BIOS 或重配修改。

机制步骤：

1. 修改过的 13G BIOS 移除 Haswell-EP 微码家族（CPUID 306F2/F3/F4）。
2. Broadwell 微码家族（包括 CPUID 406F1）保留。
3. TurboEdge 驱动在执行解锁序列前检查 CPUID。
4. 因此 E5 v4 处理器不会执行 Haswell-EP 解锁路径。
5. 装上受支持的 E5 v4 处理器，系统即可在修改过的固件下正常启动。
6. 启动后可刷回官方 BIOS 镜像，或重新配置修改（例如降低降压参数后重刷）。

适用范围限于本文档描述的 13G 实现，不是任意主板/固件故障的通用恢复方案。常见场景是降压过多导致死机：换 E5 v4 亮机后刷回官方镜像或降低降压参数重刷。详见 [getting-started.md](getting-started.md) 第 5.2 节。

### iDRAC BIOS Recovery 能恢复官方 BIOS 吗？

**一句话：** 能。Dell PowerEdge 13G 的 **iDRAC BIOS Recovery**（iDRAC 带外管理的官方 BIOS 恢复路径）可用，它只接受官方 BIOS 镜像，可用于重新刷新最新版官方 BIOS；这与 **iDRAC Normal Firmware Update**（正常固件更新，会拒绝修改过的镜像）是不同操作。

| 操作 | 结果 |
|---|---|
| 修改镜像 + **iDRAC Normal Firmware Update** | 正常 Dell 固件校验拒绝 |
| 官方镜像 + **iDRAC BIOS Recovery**（Dell 13G） | 可用；只接受官方镜像，可恢复官方 BIOS |
| 修改镜像 + 外部 SPI 编程器 | 可用（安装修改镜像的方式） |
| 原始镜像备份 + 外部 SPI 编程器 | 可用（恢复原始备份） |

务必区分：

* **修改过的 BIOS 镜像无法通过 iDRAC Normal Firmware Update / Dell 正常固件签名校验**——所以厂商在线升级流程不接受它，也不能通过正常更新上传；
* **iDRAC BIOS Recovery（13G）**——这是独立可用的官方恢复路径，只接受官方镜像，可用于恢复官方 BIOS / 救砖；
* **外部 SPI 编程器**——可离线安装修改后的裸镜像，也可用原始备份恢复；与上述两条独立。

修改镜像不能通过正常校验，并不意味着 iDRAC BIOS Recovery 不可用。详见 [getting-started.md](getting-started.md) 第 5.2 节与 [README.md](../README.md) 的重要安全信息。

### 修改过的 BIOS 能通过常规 Dell 更新流程升级吗？

**一句话：** 不能。修改过的镜像无法通过 **iDRAC Normal Firmware Update**（以及常规 Dell 固件校验），厂商在线升级流程不接受它。

13G 上安装修改后的 BIOS 镜像必须拆下主板，在背面找到 BIOS 芯片（SOP-16 封装），用外部 SPI 编程器（CH341A + 夹具）离线刷写**裸镜像**（`--out` 的 `.bin`）；**iDRAC BIOS Recovery** 只接受官方镜像，只能用于恢复官方 BIOS，不能用于刷入修改镜像。`--hdr-out` 写出的 `$RBU` `.hdr` 包装其 Dell 签名已经失效，不要指望厂商升级流程接受 `.hdr`，也别去刷它。刷写前务必 `dellimg verify` 并保留原始镜像备份。详见 [getting-started.md](getting-started.md) 第 5、6、9、10 章。

### DXE 和 PEI 有什么区别？

**一句话：** 它们是 UEFI 启动的两个不同阶段：PEI 是早期初始化阶段（PEIM 按 PEI DEPEX 分发，通过 PPI 通信），DXE 是驱动执行阶段（DXE 驱动按 DEPEX 分发，通过 Protocol 通信）；**S3 resume 会重新走 PEI，但不会重新 dispatch DXE 驱动**。

* **PEI（Pre-EFI Initialization）**：内存/芯片组早期初始化；PEI core 按 section type `0x1B` 的 PEI DEPEX 分发 PEIM，PEIM 之间通过 PPI 通信。`turboedge-pei` 是一个 IA32 PEIM。
* **DXE（Driver Execution Environment）**：DXE core 按 section type `0x13` 的 DEPEX 分发 DXE 驱动，驱动通过 Protocol 通信，提供 Boot/Runtime Services。`turboedge-dxe` 是一个 UEFI boot-service DXE 驱动，DEPEX 仅依赖 MP Services。
* 正常启动两者都经过；S3 睡眠唤醒路径走 PEI 恢复，**不会重新 dispatch DXE 驱动**。因此 Dell 13G 无 S3，DXE 驱动足够；非 Dell X99 也可用 DXE 驱动完成正常启动解锁，若需要 S3 唤醒后保持解锁才需要（或叠加）PEI 模块。详见 [architecture.md](architecture.md) 第 9、10、11 节。

### 为什么 S3 resume 需要 PEI 模块？

**一句话：** 因为 DXE 驱动只在正常启动被 dispatch，S3 唤醒时不会重新运行 DXE，睡眠后解锁会丢失；PEIM 在 PEI 阶段每次启动（包括 resume）都会执行。非 Dell X99 并非必须用 PEI：DXE 驱动可用于正常启动，PEI 只是覆盖 S3 resume 的可选路径。

这是 [v3x4 #9](https://github.com/freecableguy/v3x4/issues/9) 讨论并验证过的痛点与解法：上游与 ser8989 的解法都是在 PEI 阶段再放一个模块（`S3TurboHack`，逆向见 [ser8989-re.md](ser8989-re.md) §10）。我们的 `turboedge-pei.ffs` 与 DXE 驱动共用同一套参数语法/`TECF` 块格式与前条件，每次启动（含 resume）重新应用；它是 **IA32** PEIM（X99 时代 AMI 固件为 32 位 PEI core；64 位 PEI 固件会静默跳过它）。注入方法见 [getting-started.md](getting-started.md) 第 8.3 节。真机 S3 唤醒验证尚待社区回报；目前构建、FFS 容器与参数管线已验证。

### 非 Dell X99 一定要用 PEI 模块吗？

**一句话：** 不一定。非 Dell X99 同样可以使用与 Dell 13G 相同的 DXE 驱动（`turboedge-dxe.ffs`，手动注入 DXE 卷）；PEI 模块（`turboedge-pei.ffs`，IA32）是可选的补充或替代方案，用于覆盖 S3 resume（DXE 只在正常启动被 dispatch，S3 唤醒后不会重新运行）。

* **只用 DXE**：用微码工具（如 mmtool）移除 306F2 微码，把 `turboedge-dxe.ffs` 注入 DXE 卷；正常启动时解锁生效，S3 唤醒后参数丢失（重启正常启动时 DXE 才重新应用）。
* **只用 PEI**：把 `turboedge-pei.ffs` 注入 PEI 卷（也需移除 306F2 微码）；每次启动（含 S3 resume）重新应用，单路/多路能力取决于板子暴露的 PPI（见 [getting-started.md](getting-started.md) 第 8.3 节）。
* **两者同装**：PEI 先跑并设 OC_LOCK，DXE 随后跳过；建议 PEI 版 `beep off`。只有 AMI anchor PPI 且希望 DXE 补齐其余路时，注意 PEI 默认 `lock on` 会让 DXE 整体跳过，需 PEI 设 `lock off`。
* 非 Dell 镜像不走 `dellimg --ffs` 的 Dell 镜像管线，使用 UEFITool 手动注入；真机 S3 验证尚待社区回报。详见 [getting-started.md](getting-started.md) 第 8.3 节与 [architecture.md](architecture.md) 第 11 节。

### 为什么 Dell PowerEdge 的工作流和 X99 主板不同？

**一句话：** Dell 13G 没有 S3、BIOS 是带签名的官方镜像，且 `dellimg` 管理的是完整 13G/12G/11G 官方镜像管线；X99 主板是手动改装，需要 UEFITool 注入 DXE 卷（以及可选的 PEI 卷）并自行移除微码，所以走独立的非 Dell 手动注入路径。

* **Dell 13G**：官方 BIOS 升级包 → `dellimg` 提取、擦 Haswell-EP 家族微码并修 FIT、注入 `turboedge-dxe.ffs`、按需插入 NVMe 驱动 → `verify` → SPI 离线刷裸镜像。Dell 不支持 S3（R730 实测 `powercfg /a` 报告 S1/S2/S3/休眠/S0 低电量待机全部“系统固件不支持此待机状态”），所以 Dell 镜像管线不含 S3-resume DEPEX 路径，也不注入 PEI 模块；`dellimg --ffs` 会拒绝 PEIM。
* **非 Dell X99**：手动改装路线——用微码工具（如 mmtool）移除 306F2 微码；可先用 UEFITool 把 `turboedge-dxe.ffs` 注入 DXE 卷（与 Dell 13G 同一套驱动，正常启动解锁），若需覆盖 S3 resume 再把 `turboedge-pei.ffs` 注入 PEI 卷（Insert after 任意 PEIM；没有空位时可 Replace as is `PchS3Peim`，但会失去真正的 PCH S3 恢复模块，优先插入），也可只注 PEI 模块。与 `turboedge-dxe.ffs` 同装时：PEI 先跑设 OC lock，DXE 看到锁已置位自动跳过；双装时建议 PEI 版 `beep off`。若只有 AMI anchor PPI 且希望 DXE 在正常启动补齐其余路，注意 DXE 在 BSP 上做前条件检查：PEI 默认 `lock on` 置位 socket 0 的 OC_LOCK 会让 DXE 整体跳过，需将 PEI 版设为 `lock off` 才能让 DXE 通过前条件并逐路编程。两者均与 Dell 镜像管线无关。详见 [getting-started.md](getting-started.md) 第 8.3 节与 [architecture.md](architecture.md) 第 11 节。

## 安全与恢复

### 如果刷写失败或系统无法启动，有哪些恢复路径？

**一句话：** 三条相互独立、机理不同的路径：E5 v4 应急启动、13G **iDRAC BIOS Recovery**、外部 SPI 编程器（原始备份）；按故障类型选择，不要合并成一个通用流程。

1. **E5 v4 应急启动**：适用于设置/降压导致的不稳定或死机；换 E5 v4 亮机（Broadwell 406F1 微码保留，驱动 CPUID 检查跳过 Haswell-EP 路径），随后刷回官方 BIOS 或降低参数重刷。范围限于本文档描述的 13G 实现。
2. **iDRAC BIOS Recovery（Dell 13G）**：使用 iDRAC 带外管理重新刷新最新版官方 BIOS；**iDRAC BIOS Recovery** 只接受官方镜像，不能用于上传修改过的镜像（那是 **iDRAC Normal Firmware Update** 会拒绝的）。修改镜像无法通过正常 Dell 签名校验不等于 iDRAC BIOS Recovery 不可用。这是独立的官方恢复路径。
3. **SPI 编程器恢复**：拆机、背面 SOP-16 BIOS 芯片、CH341A + 夹具，用原始镜像备份离线重刷；外部 SPI 编程器也用于安装修改后的裸镜像。与上述两条独立。

详见 [getting-started.md](getting-started.md) 第 5.2、12 章。

### 为什么驱动设计上不碰 ConOut？

**一句话：** Dell PowerEdge 13G 固件缺少 S3 Save State DXE 协议，ser8989 原驱动的 5 依赖 DEPEX 无法满足、不能运行；移除该依赖后驱动会被过早 dispatch（控制台栈尚未建立），其无条件 `ConOut->OutputString` 会在 "Loading BIOS Drivers" 卡死 POST；TurboEdge 因此完全不碰 ConOut，只用 PC 扬声器 beep 报告状态。

ser8989 驱动的 DEPEX 依赖 5 个协议（含 S3 Save State 等）；Dell 13G 上缺少 S3 Save State DXE 协议，原驱动因此无法运行。已验证的做法是移除 S3 Save State GUID 让它能运行，但移除后驱动会过早 dispatch，所以还必须 NOP 两处 print 调用（两者都必须做；只移除 GUID 不够）。本项目重写的设计约束：DEPEX 仅依赖 MP Services、不碰 ConOut、失败一律返回 `EFI_SUCCESS`（调优驱动绝不阻断启动）。详见 [architecture.md](architecture.md) 第 9.3、10 节与 [ser8989-re.md](ser8989-re.md) §2、§3。

## 使用与参数

### 我的机器/BIOS 是否受支持？验证到了什么程度？

**一句话：** 解锁/降压仅限 Dell 13G + E5 v3（CPUID 306F2/F3/F4）；真机验证只在 R730 双 E5-2643 v3 BIOS 2.19.0 与 R720（12G NVMe）上做过，167/200 是固件管线/结构验证，不是机器数量。

* **真机硬件验证**：Dell R730（双 E5-2643 v3，BIOS 2.19.0）——ser8989 血统驱动与 `turboedge-dxe` 先后验证；逐核心数档位 CPU1 `37/37/36/36/35/35`、CPU2 `34/34/33/33/32/32`，单路 SVID 屏蔽 + 固定 VCCIN，双路独立 uncore 窗口（一路钉死 30，另一路 10..35 可闲时降频），核心电压偏置全部在 OS 内确认。R720（12G）NVMe 插入镜像已实机刷写运行。
* **13G 固件管线验证**：167 个 BIOS 版本（1.0.x–2.19.0）通过静态分析/变换/完整性/金标准核对（167/167，含 `--nvme 5 --ffs` 完整管线）——**不代表 167 台物理机测试**。
* **11G/12G 固件管线验证**：200 个包、123 个唯一镜像，NVMe 插入结构验证（200/200）——**不代表 Turbo Unlock 在这些机器上可用**。
* **未验证**：其他硬件/BIOS 版本；4 路/8 路机多路枚举（v7 参数块仅结构测试，2 路行为与旧版一致）；非 Dell X99 真机验证；`bins` 9C–18C 通道写入（已按 architecture.md §6.3 布局实现并有单元测试覆盖；真机验证样本 ≤6C，平坦倍频不受影响）；`turboedge-pei` 真机 S3 resume（构建/FFS/参数管线已验证）。
* 首次刷写建议用 R630/R730/R730xd 或 R430 的 2.19.0（与验证镜像最接近）；静态差异见 [validation.md](validation.md) 第 8 节。

详见 [validation.md](validation.md)。

### 为什么要区分真机验证、固件管线验证和单元测试？

**一句话：** 因为它们证明的范围完全不同：真机验证证明实际启动与 OS 内生效；固件管线验证只证明官方镜像被正确解析、变换并逐字节核对；单元/结构测试只证明代码逻辑与格式正确。

例如 167/167 表示 167 个官方 BIOS 版本都成功经过镜像管线，**不表示** 167 台机器被刷过；200/200 表示 12G/11G 200 个包的 NVMe 驱动插入结构完整，**不表示** 12G/11G 支持 Turbo Unlock（它们本来就不参与解锁/降压）。详见 [validation.md](validation.md) 第 1 节。

### 13G 原厂支持 NVMe 启动吗？

**一句话：** 不支持从任意 NVMe 硬盘启动；用 `dellimg --nvme` 向 13G 镜像插入 `NvmExpressDxe` 后即可从 PCIe NVMe 硬盘原生启动操作系统，且可与解锁驱动同时注入。

13G + E5 v3 的 BIOS 镜像同样支持 `--nvme 5`（或其他 `NvmExpressDxe` 变体）插入：原厂 BIOS 不支持从任意 NVMe 启动，这一变换可在 13G 上单独使用，也可与 `--ffs` 解锁驱动在同一次镜像变换中完成（见 [getting-started.md](getting-started.md) 第 8.2 节）。13G 全系 167 个 BIOS 版本在 `--nvme 5 --ffs` 完整管线下 **167/167** 通过；真机 NVMe 刷写验证记录为 R720（12G），其余为固件管线/结构验证。12G/11G 则是原生不认识 NVMe 的老式 EFIL BIOS，同样用 `--nvme 4`。

### 12G/11G 为什么只支持 NVMe？

**一句话：** 它们的 BIOS 是带 EFIL UEFI 兼容层的老式固件，改造只针对 NVMe 启动——`dellimg` 向 `DXEMain` DXE 卷插入 `NvmExpressDxe` 并重压缩回原描述符槽；这一代不参与 Turbo Unlock/降压。

12G（Rx20，8 MiB）/11G（Rx10，4 MiB）BIOS 原生不认识 NVMe；插入 `NvmExpressDxe` 后可从 PCIe NVMe 硬盘（PCIe 转接卡、U.2 背板）原生启动 OS，无需引导链额外软件。200 个包 / 123 个唯一镜像中 200/200 含 EFIL + `DXEMain`（无纯 legacy 镜像）。注意：NVMe 功能与超频无关，不代表 Turbo Unlock 在这些机器上可用。详见 [validation.md](validation.md) 第 7、11 节。

### 4 路 / 8 路机支持吗？验证过吗？

**一句话：** 软件支持最多 8 路独立参数（`TECF` v7 8 slot，同一套驱动开机按在位 package 逐路编程）；旧 v6 双路路径已在 R730 真机验证，当前 v7 `GetProcessorInfo`/`StatusFlag` 路径需在正确 13G EPP 电源与健康 iDRAC 下重新验证；4 路/8 路多路枚举尚未真机验证，仅结构级测试。

* `cpu2..cpu8 same|off|custom` 与 `core2`..`uncore8`、`bins2`..`bins8` 等参数可为每路设置独立值；R930（4 路）/8 路 EX 板在 [dellimg.md](dellimg.md) 有参数示例。
* slot 3..8 在 2 路机上自然不在位（`None`）被跳过；R730 真机双路验证记录来自旧 v6 路径，2026-12 的 v7/R730XD 实验受 R620 12G non-EPP 电源 / iDRAC 失配干扰，不作为当前 v7 路径的验证结论。
* 真机未覆盖 4 路/8 路多路枚举；不要假设 R930/EX 板已经有硬件验证结论。详见 [validation.md](validation.md) 第 5.3、12 节与 [architecture.md](architecture.md) 第 12 节。

### 驱动的配置在哪里？怎么改参数而不重新编译？

**一句话：** 配置是驱动 PE 节 `.tepara` 中的 336 字节 `TECF` v7 参数块（带校验和，8 路 slot）；`dellimg tune` 只改写参数块和校验和，无需编译器，结果与 `bake` 逐字节相同。

```bash
$d bake my-driver.ffs -- core -50 cache -30 vccin 1850 uncore 12 33 beep low
$d tune turboedge-dxe.ffs my-driver.ffs -- core -50 cache -30 ...
$d params turboedge-dxe.ffs
```

（`turboedge-dxe.ffs` 从 Release 下载或由本地构建得到；`dist/` 只是本地工作/构建目录，仓库不提交它——见 [getting-started.md](getting-started.md) 第 7.1 节。）

* 驱动没有命令行；开机读回参数块，块损坏（校验和不对）则驱动变为空操作；块是唯一真相来源（不比较编译期常量），所以 `tune` 改块有效。
* 旧 v6 双路驱动（96 字节块）仍被 `tune`/`params` 识别显示；`tune` 对 v6 模板写回 v6 并拒绝 `cpu3`..`cpu8`（节区只有 96 字节），8 路参数用 `bake` 新建 v7 驱动。
* 不带路号的旋钮作用于第 1 路；未单独寻址的路镜像第 1 路（`cpu2..cpu8` 默认 `same`）；未提到的旋钮保持模板原值/默认值；越界拒绝。
* 同一组参数作为 `TURBOEDGE_*` 环境变量供 `cargo dxe` / `cargo pei` / `dellimg bake` 使用；`dellimg params` 打印确切集合。PEI 与 DXE 使用相同参数语法/格式，但是两个独立产物，各自 `bake`/`tune`。

完整参数表、值域、默认值与典型工作流见 [dellimg.md](dellimg.md)；参数块布局见 [architecture.md](architecture.md) 第 13 节。

### `turbo-unlock.ini` 是什么？`turboedge.efi` 会自动启动系统吗？

**一句话：** `turboedge.efi` 无参数启动时会读取自身所在卷根目录的 `\turbo-unlock.ini`，一次性执行其中全部多路参数，然后按 nv-uefi-unlocker 的顺序用 `LoadImage/StartImage` chainload OS loader；没有 INI 时按“无参数”继续 chainload（逐路诊断改用 `turboedge info`）。

* 模板与语法见 [turbo-unlock.ini](turbo-unlock.ini) 与 [getting-started.md](getting-started.md) 第 11 节；支持全部参数（`core/cache/sa/vccin/svid/uncore/ratio/ring/bins/turbo/lock/beep`），裸键作用于全部 8 路 slot，`core2` 等后缀或 `[cpu1]..[cpu8]` 节按路覆盖；`svid = on` 未显式给 `vccin` 自动补 1800 mV，显式 `vccin = none` 不自动补且该路 SVID 位被屏蔽。
* `chainload = on`（默认）时执行完依次尝试 `chain_target` 钉死路径 → 固件 BootOrder（支持完整卷前缀/空路径 bulk 扫描、短格式 HD 分区身份+尾节点、短格式 FILE 全卷搜索且本卷最后；跳过 BootCurrent 与本卷）→ 内置 `bootmgfw`/Linux 候选 → 其他卷上的通用 `\EFI\BOOT\BOOTX64.EFI`（5 秒任意键中止留 Shell）；选定目标后不再回退其他候选；`chainload = off` 留在 Shell；`turboedge info` 只诊断，`turboedge apply <params...>` 只命令行编程、不 chainload。
* 解析/取值/重复键错误整份拒绝（不写入任何硬件，也不 chainload，交还固件启动管理器）；未知键警告后忽略。INI 模式与 DXE 共用相同前条件：CPUID 306F2/F3/F4、微码 rev 0、MSR 0x194 bit20 为 0；其中只擦微码的镜像在 Shell 时刻的 OC lock 状态需先用 `turboedge info` 确认。

### `svid on` 会自动设置 1800 mV 吗？

**一句话：** 会——`svid` 位挂在该路 VCCIN 命令上；若 `svid on` 的路没有显式给 `vccin`，会自动配验证过的 1800 mV，除非点名了它的 `vccin`。

同样，如果该路 `vccin none`，则没有 VCCIN 命令可挂，SVID 位不生效。硬件上只有 VCCIN=1800 mV 时 FIVR "bug" 立即生效；其他值需要完全断电。详见 [architecture.md](architecture.md) 第 5 节与 [dellimg.md](dellimg.md) 参数表。

### 为什么 `--ffs` 会拒绝 PEI 模块？

**一句话：** 因为 PEIM 属于主板 PEI 卷，而 `dellimg` 只管理 Dell 镜像的 DXE 卷；Dell 无 S3，不需要 PEI 模块。

`dellimg --ffs` 明确拒绝 PEIM（type `0x06`）；非 Dell X99 主板可用 UEFITool 手动把 `turboedge-dxe.ffs` 注入 DXE 卷（正常启动解锁）与/或把 `turboedge-pei.ffs` 插入 PEI 卷（覆盖 S3 resume）。详见 [getting-started.md](getting-started.md) 第 8.3 节与 [architecture.md](architecture.md) 第 11 节。

### `--brand` 改了什么？

**一句话：** 默认开启的 `--brand` 把平台表（`DpiPlatformIdPei`，POST 横幅型号行的字符串来源）里的 `PowerEdge` 等长原位改成 `TurboEdge`；其余模块字符串（包括 PK 证书里的 ASCII `Dell UEFI PK PowerEdge`）一律不动，`--no-brand` 保持原样。

这是默认行为，所以默认修改后的 BIOS 启动横幅型号行显示 `TurboEdge`；它不是解锁机制的一部分，不需要时用 `--no-brand`。详见 [dellimg.md](dellimg.md) 与 [validation.md](validation.md) 第 11.1 节。

### 怎么确认镜像和驱动类型没问题？

**一句话：** 每次刷写前跑 `dellimg verify <image.bin>`（重新解析、逐项校验和，必须 PASS），并可用 `dellimg info` / `dellimg params` 查看镜像构成、已做变换与驱动携带的参数。

```bash
$d verify r630.bin r430.bin
$d info r730.bin
$d params r730.bin
```

`verify` 不替代原始镜像备份；退出码 `0` 成功、`1` 错误、`2` 用法错误、`3` 已有 TurboEdge DXE 未被替换（提示模式答否）。完整说明见 [dellimg.md](dellimg.md) 与 [getting-started.md](getting-started.md) 第 9 章。

### 为什么 `tune` 在旧 v6 模板上拒绝 `cpu3`..`cpu8`？

**一句话：** 因为 v6 双路驱动 PE 节区物理上只有 96 字节参数块，装不下 336 字节的 v7 块。

`tune` 对 v6 模板写回 v6 并拒绝 `cpu3`..`cpu8`；`bake` 永远产出 v7（336 字节、8 路 slot）。新驱动默认参数在 ≤2 路机器上的行为与 v6 旧驱动完全一致（slot 3..8 不在位，自动跳过）。详见 [architecture.md](architecture.md) 第 13.3 节与 [dellimg.md](dellimg.md)。

### 降压过多导致死机怎么办？

**一句话：** 换上 E5 v4 CPU 应急亮机（所有鸡血补丁不影响 v4：只擦除了 Haswell-EP 家族 306F2/F3/F4 微码，v4 的 406F1 保留，驱动 CPUID 检查后直接空操作），亮机后刷回官方镜像或降低降压参数重刷。

该机制适用范围限于本文档描述的 13G 实现，不是任意固件/主板故障的通用恢复方案。其它恢复路径（**iDRAC BIOS Recovery**、SPI 编程器恢复）相互独立，见 [getting-started.md](getting-started.md) 第 5.2、12 章。
