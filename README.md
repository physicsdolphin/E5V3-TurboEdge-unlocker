[中文](README.md) | [English](README.en.md)

# E5V3-TurboEdge-unlocker

**🚀 全网首发 Dell 服务器鸡血补丁**（Dell PowerEdge × Xeon E5 v3 的全核解锁/降压，此前无公开可用方案）

**Intel Xeon E5 v3（Haswell-EP，CPUID 306F2/F3/F4——量产步进 + ES/QS 步进）在 Dell PowerEdge 13G 服务器上的全核倍频解锁、FIVR/SVID 降压与 uncore 调节 —— R430 / T430 / R630 / T630 / M630 / FC430 / FC630 / C4130 / C6320 及同门机型。**

范围说明：**解锁/降压仅适用于 13G + E5 v3**。12G（Rx20）/ 11G（Rx10）不参与解锁与降压——`dellimg` 对它们只做 `NvmExpressDxe` 插入（老式 BIOS + EFIL UEFI 兼容层，与超频无关）。

闭源 `ser8989` DXETurboHack 驱动（S3TurboTool 附带）的净室 Rust 重写，并在此基础上做了功能扩展与对 Dell PowerEdge 全系列机型的兼容处理：同一套硬件时序（每条 mailbox 载荷都与真机刷写过的完全一致）、**最多 8 路独立参数**（2 路/4 路/8 路机型同一套驱动，开机按在位 package 逐路编程）、逐核心数倍频档位，外加覆盖 13G/12G/11G 全系 BIOS 的纯 Rust 镜像管线。工作原理、验证细节与安全须知见 [docs/faq.md](docs/faq.md)，ser8989 逆向报告见 [docs/ser8989-re.md](docs/ser8989-re.md)。

<img width="1280" height="720" alt="photo_2026-12-18_23-50-03" src="https://github.com/user-attachments/assets/9c75afd0-725f-441b-998a-4dc488fc3d66" />

## 状态

* **真机验证**：R730（双 E5-2643 v3，BIOS 2.19.0）——ser8989 血统补丁驱动与本项目的 `turboedge-dxe` 驱动先后在同一台机器上验证；Rust 驱动的逐核心数倍频档位（CPU1 37/37/36/36/35/35，CPU2 34/34/33/33/32/32）、单路 SVID 屏蔽 + 单路固定 VCCIN、双路独立 uncore 窗口、核心电压偏置全部在 OS 内确认生效。R720（12G）的 NVMe 插入镜像已实机刷写运行。
* **结构验证**：13G 全系 **167 / 167** 版本、12G/11G 全系 **200 / 200** 版本通过完整管线（金标准镜像逐字节核对）。
* **未验证**：除上述机器之外的硬件；4 路/8 路机的多路枚举（参数块 v7 已结构级测试，2 路机行为与旧版完全一致）；`turboedge-pei` PEIM（构建、FFS 容器与参数管线已验证，真机 S3 唤醒验证等有 X99/非 Dell 板的用户回报）；与验证镜像存在静态差异的版本清单见 [docs/faq.md](docs/faq.md)。

## 组成

| 组件 | 说明 |
|---|---|
| `src/turboedge-core` | `no_std` 协议库：OC mailbox 命令、电压/SVID 编码、MSR 计划、前条件检查、`TECF` 参数块格式——24 个单元测试对齐真机验证过的载荷 |
| `src/turboedge-dxe` | UEFI boot-service 驱动，BIOS 注入用的 FFS 载荷。最多 8 路独立参数、**设计上不碰 ConOut**、DEPEX 仅依赖 MP Services |
| `src/turboedge-pei` | UEFI PEI 模块（**IA32** PEIM，面向 32 位 PEI core 的非 Dell 主板）：每次启动（含 S3 resume）重新应用参数，补上 DXE 驱动在睡眠唤醒后不被 dispatch 的缺口（[v3x4 #9](https://github.com/freecableguy/v3x4/issues/9) 的解法；ser8989 `S3TurboHack` 的净室重写，逆向见 [docs/ser8989-re.md](docs/ser8989-re.md) §10） |
| `src/turboedge-efi` | UEFI Shell 应用：从 U 盘做运行时调参与逐路诊断 |
| `tools/dellimg` | 跨平台 Rust 镜像管线，单一二进制：读官方升级包、提取镜像、插入 `NvmExpressDxe` / 驱动 FFS、擦除 306F2 微码并修复 FIT、`bake`（含 `--pei`）/`tune`/`verify`——30 个单元测试 |
| `tools/nvmexpressdxe` | 供 `dellimg --nvme` 选择的 `NvmExpressDxe` 驱动变体（[出处说明](tools/nvmexpressdxe/README.md)） |

## 快速开始

```bash
# 宿主机单元测试：turboedge-core 24 个，dellimg 30 个
cargo xt
cargo test --manifest-path tools/dellimg/Cargo.toml

# 构建 UEFI 前端（.cargo/config.toml 里的别名）；构建可复现
cargo uefi          # target/x86_64-unknown-uefi/release/turboedge-dxe.efi + turboedge-efi.efi
rustup target add i686-unknown-uefi
cargo pei           # target/i686-unknown-uefi/release/turboedge-pei.efi（IA32 PEIM，见「非 Dell 主板」）
# 构建镜像工具；一条命令即可带参编译驱动并打包
cargo build --release --manifest-path tools/dellimg/Cargo.toml
d=tools/dellimg/target/release/dellimg            # Windows 加 .exe
$d bake dist/turboedge-dxe.ffs                    # 默认 = 真机验证过的 R630 预设
$d bake my-driver.ffs -- core -50 cache -30 vccin 1850 uncore 12 33 beep low
$d bake --pei dist/turboedge-pei.ffs              # PEIM 同一套参数；供 UEFITool 注入非 Dell 主板

# 官方 Dell 包 -> 补丁镜像 -> 校验（固件永远不出你的机器）
$d BIOS_KM6P8_WN64_2.19.0.EXE --ffs dist/turboedge-dxe.ffs --out r630.bin                   # R630 / R730 / R730xd
$d BIOS_PVDNH_WN64_2.19.0.EXE --nvme 5 --ffs dist/turboedge-dxe.ffs --ffs-fv 1 --out r430.bin   # R430 / R530 / T430
$d verify r630.bin r430.bin
```

`dist/` 中的默认构建（相同源码必得相同字节；带其他参数的驱动恰好只差参数块 + 8 字节时间戳）：

| 文件 | sha256 |
|---|---|
| `turboedge-dxe.efi` | `17dc94f2551c58c22944ee6d1f25506a83c4d239e5a9e4ab0cc0ca06dab7b439` |
| `turboedge-dxe.ffs` | `8958a3998be45ede4c17d111390a29e6743a480ac39ac6e31ac7756365f04814` |
| `turboedge.efi` | `8ba6a6eb515ac2f959dfd15e7c994fe12ef29982bc7aa0e9cdc8eab6556c3e8a` |
| `turboedge-pei.efi` | `e71d5fe3b0398a200ea5ace7280bd9af8d1581d7d648b37433d34d3c9fa95234` |
| `turboedge-pei.ffs` | `ce13a37b9c86f87f13b5741905c24f8046f94715adb4e523551176c72befc384` |

### 驱动参数

驱动没有命令行：配置是一个 336 字节参数块（`TECF` v7，带校验和，8 路 slot），开机读回，损坏的块让驱动变成空操作。旧 v6 双路驱动（96 字节块）仍被 `tune`/`params` 支持和显示。带参 FFS 有两种等价做法：

```bash
$d bake my-driver.ffs -- core -50 cache -30 vccin 1850 uncore 12 33          # 编译时带参
$d tune dist/turboedge-dxe.ffs my-driver.ffs -- core -50 cache -30 ...       # 重写参数块，无需编译器
```

`tune` 只改参数块和校验和，其余与 `bake` 逐字节相同。`dellimg params <file>` 查看任意驱动/镜像当前携带的参数。

| 参数 | 含义 |
|---|---|
| `core`、`cache`、`sa` `<mV>` | FIVR 电压偏移，−1000…1000（0 = 不动） |
| `vccin` `<mV\|none>` | 固定 VCCIN，1000…2500 |
| `svid` `[1..8]` `on\|off` | SVID 遥测 "FIVR bug" 位，每路一个；挂在该路的 VCCIN 命令上——`svid on` 会给没给 VCCIN 的路配上验证过的 1800 mV，除非点名了它的 `vccin` |
| `uncore` `<min> <max>\|none` | uncore 倍频窗口，8…63（MSR 0x620）；不合适的值硬件自行钳制 |
| `cpu2`…`cpu8` `same\|off\|custom` | 每一路：与第一路相同（默认）/ 不碰 / 自己的值——4 路 R930、8 路 EX 板用 |
| `core2`…`core8`、`cache2`…、`sa2`…、`vccin2`…、`uncore2`… | 各路自己的值（隐含该路 `custom`） |
| `ratio` `[1..8]` `<n\|none>` | 全核倍频请求，代替熔丝单核最大值（8…120）；不带路号 = 熔丝最大值（ser8989 式解锁） |
| `ring` `[1..8]` `<n\|none>` | 缓存域倍频请求（8…120），默认同上 |
| `bins` `[1..8]` `<list\|none>` | 按活跃核心数的倍频，1C 到 18C：1..=18 个逗号分隔值（如 `bins 36,35,34,32`），尾部档位继承最后一个值，0 = 默认；写入 MSR 0x1AD/0x1AE/0x1AF 的 18 个通道 |
| `turbo` `[1..8]` `on\|off` | 全核解锁，每路一个开关 |
| `lock` `[1..8]` `on\|off` | 编程后锁定（MSR 0x194 bit 20），每路一个开关 |
| `beep` `off\|low\|med\|high` | 一声确认音 |

不带路号的旋钮作用于第 1 路，未单独寻址的路镜像第 1 路（`cpu2..cpu8` 默认 `same`）；未提到的旋钮保持原值；越界一律拒绝。同一组参数也是 `cargo dxe` 的环境变量（`TURBOEDGE_*`，`dellimg params` 打印确切集合）。

### `dellimg`

| 参数 | 作用 |
|---|---|
| `<package.exe \| .BIN \| .hdr \| image.bin> --out <file>` | 从官方 Dell 包 / `payload/*.hdr` / 裸镜像按内容识别读出 BIOS 镜像；无变换时输出 = 提取结果 |
| `--nvme 5\|4\|small\|min` | 插入该 `NvmExpressDxe` 变体；镜像里已有的 `NvmExpressDxe` 先移除 |
| `--nvme-fv <N>` / `--ffs-fv <N>` | 接收 `--nvme` / `--ffs` 的卷（13G：压缩 DXE 卷 1/2 + 外层 FV 0；12G/11G：内嵌 DXE 卷 1） |
| `--ffs <path>` | 插入驱动 FFS；已有 TurboEdge DXE 会列出参数并经确认后替换 |
| `--fit-patch` | 13G：擦 Haswell-EP 家族微码（306F2/F3/F4）+ 修 FIT（`--ffs` 隐含） |
| `--brand` / `--no-brand` | POST 横幅型号行 `PowerEdge` → `TurboEdge`，等长原位、**默认开启**（见 [docs/faq.md](docs/faq.md)） |
| `--hdr-out <path>` | 同时写 `$RBU` `.hdr` 包装（Dell 签名失效，请刷裸镜像） |
| `--yes` | 脚本模式自动确认覆盖 |
| `bake` / `tune` / `pack` / `pack-pei` / `params` / `info` / `verify` | 见上方说明与 `dellimg --help`；`--ffs` 会拒绝 PEIM（Dell 镜像不需要它） |

### 非 Dell 主板（PEI 模块）

`turboedge-pei.ffs` 与 Dell 镜像管线无关——它是给**手动改装的非 Dell 主板**（X99 工作站等）准备的第二个产物：DXE 驱动只在正常启动被 dispatch，S3 唤醒后整机回到锁死状态；PEIM 在 PEI 阶段跑，唤醒路径也逃不掉。这是 [v3x4 #9](https://github.com/freecableguy/v3x4/issues/9) 讨论并验证过的方案（上游用 S3TurboTool 的 PEI 模块 + UEFITool 注入），也是 miyconst 指南里单路用户「只注一个 PEI 模块」的用法。

* **注入**：UEFITool 打开 BIOS，把 `turboedge-pei.ffs` 插入 PEI 卷（Insert after 任意 PEIM）；PEI 卷没有空位时也可以对现有 `PchS3Peim` 做 Replace as is（我们的模块用**自己的 GUID**，不依赖替换位；替换会让平台失去真正的 PCH S3 恢复模块，优先选插入）。与 `turboedge-dxe.ffs` 同装没有冲突：PEI 先跑，DXE 看到 OC lock 已置位会自动跳过。
* **前置**：与 X99 鸡血改板一致——微码工具移除 306F2 微码，否则模块按前条件礼貌拒绝（安全空操作）。
* **单路/多路**：装有 PI 规范 MP-services PPI（`EE16160A-…`）的板子按 package 逐路编程，与 DXE 驱动同能力；只装 AMI 变体 PPI 的板子按 BSP 只编程第一路——这正是 ser8989 PEI 模块的能力上限，其余各路由 DXE 驱动在正常启动补齐。
* **Dell 不需要它**：Dell PowerEdge 无 S3（R730 实测 `powercfg /a` 全部睡眠状态固件不支持），`dellimg --ffs` 因此明确拒绝 PEIM。
* **注意**：IA32 PEIM 在 64 位 PEI core 的固件上不会被 dispatch（X99 时代 AMI 固件几乎都是 32 位 PEI）；双产物同装时建议 PEI 版 `beep off`，免得一声变两声。真机 S3 验证待社区回报（见「状态」）。

镜像已处理过可以再喂回来增量操作（顺序任意、分步与一次执行等价）；已生效的变换报告 `ALREADY DONE` 且不动镜像；镜像里永远不会出现两个 TurboEdge 驱动。原理、压缩流与可复现性说明见 [docs/faq.md](docs/faq.md)。

## 文档

* [docs/faq.md](docs/faq.md) —— 工作原理（微码与 OC mailbox）、验证机器与两轮真机验证、13G 167 版本 / 12G·11G 200 版本的结构验证细节、压缩流与可复现性、安全须知
* [docs/dellimg.md](docs/dellimg.md) —— dellimg 全量参数说明：命令、镜像变换、驱动参数（bake/tune）、`TURBOEDGE_*` 环境变量与默认值、典型工作流
* [docs/ser8989-re.md](docs/ser8989-re.md) —— ser8989 DXETurboHack 完整逆向报告，附 S3TurboHack PEI 模块分析（§10；本项目实现的规范）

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
