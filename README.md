[中文](README.md) | [English](README.en.md)

# E5V3-TurboEdge-unlocker

**Intel Xeon E5 v3（Haswell-EP，CPUID 0x306F2）在 Dell PowerEdge 13G 服务器上的全核倍频解锁、FIVR/SVID 降压与 uncore 调节 —— R430 / T430 / R630 / T630 / M630 / FC430 / FC630 / C4130 / C6320 及同门机型。**

范围说明：**解锁/降压仅适用于 13G + E5 v3**。12G（Rx20）/ 11G（Rx10）不参与解锁与降压——`dellimg` 对它们只做 `NvmExpressDxe` 插入（老式 BIOS + EFIL UEFI 兼容层，与超频无关）。

闭源 `ser8989` DXETurboHack 驱动（S3TurboTool 附带）的净室 Rust 重写：同一套硬件时序（每条 mailbox 载荷都与真机刷写过的完全一致），没有任何黑箱。本项目实现的逆向报告见 [docs/ser8989-re.md](docs/ser8989-re.md)。

## 状态

* **两台机器真机验证**：
  * Dell R630（双 E5-2678 v3，BIOS 2.19.0），使用本项目所源自的 ser8989 补丁驱动——原始解锁时序与 Dell 特有发现（过早 dispatch、ConOut 卡死、DEPEX）记录在 [docs/ser8989-re.md](docs/ser8989-re.md)。
  * Dell R730（双 E5-2643 v3，BIOS 2.19.0，镜像从该机自己的芯片读出构建，NVRAM 设置得以保留），运行 Rust `turboedge-dxe` 驱动：逐核心数倍频档位（CPU1 37/37/36/36/35/35，CPU2 34/34/33/33/32/32）、单路 SVID 屏蔽 + 单路固定 VCCIN、双路独立 uncore 窗口（一路钉死 30，另一路 10..35 仍可闲时降频）、核心电压偏置——全部在 OS 内确认生效。
* **12G NVMe 已实机验证**：R720（12G，EFIL 兼容层）的 `NvmExpressDxe` 插入镜像已在实机刷写并正常工作。
* **结构验证**：完整管线跑过 **Dell 本世代列出的全部 BIOS 版本——7 条 13G 产品线共 167 个版本**（见[下文](#13g-产品线验证)）。驱动在每一个里都放得下，且每一份固件都携带它依赖的结构。编码对照真机验证过的载荷做了单元测试。
* **12G/11G EFI 兼容层**：`dellimg` 同样支持 12G（Rx20，8 MiB LZMA）与 11G（Rx10，4 MiB Tiano）的老式 BIOS 镜像及其 `EFIL` UEFI 兼容层。14 条 12G 与 8 条 11G 产品线的**全部 200 个官方 BIOS 版本**都携带该层与其 `DXEMain` DXE 卷；`--nvme 4` 在 200/200 中插入并校验通过（raw + `.hdr`），R720/R420 2.9.0 的输出与金标准镜像逐字节一致（见[下文](#12g11g-产品线验证efi-兼容层)）。其中 R720 已实机验证；其余为静态/结构验证。
* **未验证**：除上述机器之外的任何硬件，以及固件与已验证镜像存在静态差异的 BIOS 版本（见下文清单）。

## 组成

| 组件 | 说明 |
|---|---|
| `src/turboedge-core` | `no_std` 协议库：OC mailbox 命令、电压/SVID 编码、MSR 计划、前条件检查、`TECF` 参数块格式——23 个单元测试对齐真机验证过的载荷。链接进两个前端，不单独部署 |
| `src/turboedge-dxe` | UEFI boot-service 驱动，BIOS 注入用的 FFS 载荷。双路、**设计上不碰 ConOut**、DEPEX 仅依赖 MP Services；其配置是带校验和的参数块，开机时读回 |
| `src/turboedge-efi` | UEFI Shell 应用：从 U 盘做运行时调参与逐路诊断 |
| `tools/dellimg` | 跨平台 Rust 镜像管线，单一二进制：读官方升级包（Windows/Linux）、提取 13G/12G/11G BIOS 镜像、插入 `NvmExpressDxe` / 驱动 FFS（含 12G/11G EFIL 兼容层 DXE 卷）、13G 上擦除 306F2 微码并修复 FIT、可选写 `$RBU` `.hdr` 包装、打包 FFS、报告、校验、`bake`/`tune`——24 个单元测试 |
| `tools/nvmexpressdxe` | 供 `dellimg --nvme` 选择的 `NvmExpressDxe` 驱动变体 |

## 工作原理

Haswell-EP 内置基础微码 ROM；BIOS 还会从 flash 加载一份补丁（306F2），它——除其他作用外——堵住了超频 mailbox 的口子。若 306F2 补丁不在 flash/FIT 里，CPU 跑基础 ROM 微码（`IA32_BIOS_SIGN_ID` 读到 0），OC mailbox（MSR 0x150）接受电压/倍频命令，且 MSR 0x194 bit 20（OC lock）未被固件置位。驱动从 mailbox 读每路的最大倍频，编程 Core/Cache/SA 电压偏移、固定 VCCIN（± SVID 遥测 "FIVR bug" 位）、uncore 倍频窗口（MSR 0x620），把最大倍频复制进 MSR 0x1AD/0x1AE 并在 0x1AF 置激活信号量，然后按配置决定是否设 OC lock。除微码删除外一切皆易失、重启即清零；306F2 删除是唯一的永久 flash 改动，刷回官方镜像即可还原。

## 快速开始

```bash
# 宿主机单元测试：turboedge-core 23 个，dellimg 24 个
cargo xt
cargo test --manifest-path tools/dellimg/Cargo.toml

# 构建 UEFI 前端（.cargo/config.toml 里的别名）；构建可复现
cargo uefi          # target/x86_64-unknown-uefi/release/turboedge-dxe.efi + turboedge-efi.efi
cargo dxe           # 或单独构建（cargo efi）
# 构建镜像工具；一条命令即可带参编译驱动并打包
cargo build --release --manifest-path tools/dellimg/Cargo.toml
d=tools/dellimg/target/release/dellimg            # Windows 加 .exe
$d bake dist/turboedge-dxe.ffs                    # 默认 = 真机验证过的 R630 预设
$d bake my-driver.ffs -- core -50 cache -30 vccin 1850 uncore 12 33 beep low

# 官方 Dell 包 -> 补丁镜像 -> 校验（固件永远不出你的机器）
$d BIOS_KM6P8_WN64_2.19.0.EXE --ffs dist/turboedge-dxe.ffs --out r630.bin                   # R630 / R730 / R730xd
$d BIOS_PVDNH_WN64_2.19.0.EXE --nvme 5 --ffs dist/turboedge-dxe.ffs --ffs-fv 1 --out r430.bin   # R430 / R530 / T430
$d verify r630.bin r430.bin
```

另外两个交付物是编译好的 PE 镜像：`turboedge-dxe.efi`（裸驱动，也可在 UEFI Shell 里 `load`）和 `turboedge.efi`（Shell 应用）。`dist/` 存放默认构建：

| 文件 | sha256 |
|---|---|
| `turboedge-dxe.efi` | `adca93c91b3ee92d3ac5007c6add036123b21e65827ad7cfc1578e20e1ecc709` |
| `turboedge-dxe.ffs` | `5a9a090b067199836cb1f104e581d01e315550a5e695167a3dc92254eb5438ab` |
| `turboedge.efi` | `e973878320bd78abde439d4252583589cb04df601959d1b665430b330f534881` |

相同源码必得相同字节（`/Brepro`：PE 时间戳是内容哈希），因此重建默认驱动必须复现这些哈希。带其他参数构建的驱动恰好只在其 96 字节参数块和 8 字节时间戳上不同。

### 驱动参数

驱动没有命令行。它的配置是一个 96 字节参数块（`TECF`，独立 `.tepara` 节，带校验和），开机读回：参数块是这些值的**唯一**存放处——代码不依赖它们。损坏的块（校验失败）会让驱动变成空操作，而不是应用未知值。

得到带指定参数的 FFS 有两种方式，结果等价：

```bash
# 1. bake：把参数放命令行上编译
$d bake my-driver.ffs -- core -50 cache -30 vccin 1850 uncore 12 33

# 2. tune：重写任意已构建驱动的参数块（默认或 bake 的都行）——不需要编译器
$d tune dist/turboedge-dxe.ffs my-driver.ffs -- core -50 cache -30 vccin 1850 uncore 12 33
```

`tune` 只改参数块的 96 字节和它的校验和，别的都不动：结果与 `bake` 相比只差 8 字节内容哈希时间戳（固件从不读它）。从默认构建起步，或从已调的镜像继续调（`dellimg params <file>` 可看驱动/镜像当前携带的参数）。

| 参数 | 含义 |
|---|---|
| `core`、`cache`、`sa` `<mV>` | FIVR 电压偏移，−1000…1000（0 = 不动） |
| `vccin` `<mV\|none>` | 固定 VCCIN，1000…2500 |
| `svid` `[1\|2]` `on\|off` | SVID 遥测 "FIVR bug" 位，每路一个；挂在该路的 VCCIN 命令上——`svid on` 会给没给 VCCIN 的路配上验证过的 1800 mV，除非点名了它的 `vccin` |
| `uncore` `<min> <max>\|none` | uncore 倍频窗口，8…63（MSR 0x620）；不合适的值硬件自行钳制 |
| `cpu2` `same\|off\|custom` | 第二路：与第一路相同 / 不碰 / 自己的值 |
| `core2`、`cache2`、`sa2`、`vccin2`、`uncore2` | 第二路自己的值（隐含 `cpu2 custom`） |
| `ratio` `[1\|2]` `<n\|none>` | 全核倍频请求，代替熔丝单核最大值（8…120）：写入 mailbox 请求字节和 MSR 0x1AD/0x1AE/0x1AF 的每个档位。`ratio` 不带核数 = 熔丝最大值（ser8989 式解锁） |
| `ring` `[1\|2]` `<n\|none>` | 缓存域 mailbox 请求的 ring / cache 倍频（8…120），默认同上 |
| `bins` `[1\|2]` `<list\|none>` | 按活跃核心数的倍频，1C 到 18C：1..=18 个逗号分隔值放进一个 token（如 `bins 36,35,34,32`），尾部档位继承最后一个值，0 = `ratio` / 熔丝默认。写入 MSR 0x1AD（1–8C）、0x1AE（9–16C）、0x1AF（17–18C + 激活信号量）的 18 个字节通道 |
| `turbo` `[1\|2]` `on\|off` | 全核解锁（MSR 0x1AD/0x1AE/0x1AF），每路一个开关 |
| `lock` `[1\|2]` `on\|off` | 编程完成后锁定覆盖（MSR 0x194 bit 20），每路一个开关 |
| `beep` `off\|low\|med\|high` | 一声确认音 |

不带 `2` 的旋钮在 `cpu2` 为 `same` 时作用于两路。未提到的旋钮保持原值（`bake` 从默认出发，`tune` 从模板出发）；越界的值一律拒绝。

同一组参数也是 `cargo dxe` 的环境变量——`TURBOEDGE_CORE_MV`、`TURBOEDGE_CACHE_MV`、`TURBOEDGE_SA_MV`、`TURBOEDGE_VCCIN_MV`、`TURBOEDGE_SVID`、`TURBOEDGE_UNCORE_MIN`、`TURBOEDGE_UNCORE_MAX`、`TURBOEDGE_CPU2`，`TURBOEDGE_CPU2=custom` 时另有 `TURBOEDGE_CPU2_CORE_MV`、`TURBOEDGE_CPU2_CACHE_MV`、`TURBOEDGE_CPU2_SA_MV`、`TURBOEDGE_CPU2_VCCIN_MV`、`TURBOEDGE_CPU2_UNCORE_MIN`、`TURBOEDGE_CPU2_UNCORE_MAX`，以及 `TURBOEDGE_TURBO`、`TURBOEDGE_TURBO2`、`TURBOEDGE_OC_LOCK`、`TURBOEDGE_OC_LOCK2`（`all` 跟随第一路）、`TURBOEDGE_BEEP`；`dellimg params` 会打印某个驱动编译时的确切参数集。`bake` 就是把这一步打包成一条命令。

### `dellimg`

| 参数 | 作用 |
|---|---|
| `<package.exe \| package.BIN \| payload.hdr \| image.bin> --out <file>` | 从官方 Dell Update Package（Windows `.exe` 或 Linux `.BIN`）、其内含的 `payload/*.hdr`、或 4/8/16 MB 裸镜像中读出 BIOS 镜像——按内容识别，从不看文件名。不带变换时输出就是提取出的镜像，逐字节一致 |
| `--nvme 5\|4\|small\|min` | 把该 `NvmExpressDxe` 变体放进 `--nvme-fv`；镜像里已有的 `NvmExpressDxe` 无论在哪都会被移除 |
| `--nvme-fv <N>` | 接收 `--nvme` 的卷（默认 1）。13G 镜像的 `1`/`2` 是压缩 DXE 卷，`0` 是外层 FV；12G/11G EFIL 镜像的 `1..` 是内嵌 DXE 卷（通常只有 `1`） |
| `--ffs <path>` | 把驱动 FFS 插入 `--ffs-fv`（13G：最后一个 DXE 驱动之后；12G/11G EFIL：现有文件之后的自由空间起点）。镜像里已有 TurboEdge DXE 时会列出其参数，经确认后才替换 |
| `--ffs-fv <N>` | 接收 `--ffs` 的卷（13G 默认 2，12G/11G EFIL 默认 1） |
| `--fit-patch` | 13G 镜像上擦除 306F2 微码并修复 FIT；`--ffs` 隐含触发（EFIL 镜像上显式给出会被拒绝） |
| `--brand` / `--no-brand` | POST 横幅的型号行从 `PowerEdge` 变为 `TurboEdge` —— 等长原位改写，**默认开启**。字符串位于 `DpiPlatformIdPei`（微码后面的裸区平台表）；它们是压缩卷之外仅有的明文 `PowerEdge`，所以补丁恰好只碰那些字节（仅 UTF-16——PK 证书是 ASCII，不会匹配），不需要重压缩任何卷，开屏 logo 是图片、字符串替换够不着 |
| `--hdr-out <path>` | 同时写出改过的 `$RBU` `.hdr` 包装（原 0x54 字节头 + 改后镜像 + 原尾部）。需要输入包/`.hdr` 带 `$RBU` 包装；Dell 的 `.hdr` 签名随之失效，请刷裸镜像（或用编程器） |
| `--yes` | 脚本模式下自动答 yes（覆盖提示）；拒绝或未应答则不写任何输出并以退出码 3 结束 |
| `--nvme-dir <dir>` | `NvmExpressDxe*.ffs` 变体所在目录（默认与工具同目录） |
| `bake <out.ffs> [-- <parameters...>]` | 带参编译 TurboEdge DXE 并打包（需要源码；不在源码树内时用 `--repo <dir>`） |
| `tune <template.ffs> <out.ffs> [-- <parameters...>]` | 无编译器版本：重写已构建驱动的参数块 |
| `pack <in.efi> <out.ffs>` | 把 PE 驱动装进 FFS 容器（DEPEX 仅 MP Services） |
| `params <file>...` | 打印驱动（`.efi`/`.ffs`）、升级包或镜像内的 TurboEdge 参数 |
| `info [--tsv] <file>...` | 镜像的构成：13G 的卷/FIT/微码，或 12G/11G EFIL 描述符/DXEMain 卷，自由空间、校验和、boot block、找到的 TurboEdge / NvmExpressDxe 文件。不做任何修改 |
| `verify <image>...` | 从磁盘重新解析镜像：FFS 校验和、每条压缩流（13G GUIDed-LZMA、12G LZMA-alone、11G Tiano）、描述符槽、boot block、13G 微码/FIT、补丁状态。任何缺陷都以非零退出 |

卷按位置编号：13G 上 `1`、`2` 是压缩 DXE 卷，`0` 是容纳它们的外层固件卷（未压缩）。12G（8 MB）和 11G（4 MB）镜像是带 `EFIL` UEFI 兼容层的老式固件：描述符表指向 EfiLdr、DxeIpl/DxeCore 和一个内嵌 `DXEMain` DXE 卷，编号为 `1`。13G 上文件优先进入指定的卷；没有空间时自动落到下一个有空间的——另一个压缩卷、然后外层 FV——并给出说明。12G/11G 上改过的 DXE 卷重压缩后写回原描述符槽；新流必须不大于旧流（槽内剩余填 `0xFF`），从而保持 EFIL 总大小、Efildr64 各模块大小和 boot block 不变。

**增量使用。** 已经过 `dellimg` 处理的镜像可以再喂回来做下一步，顺序任意；分步执行与一次执行结果相同。已生效的变换会被报告且不动镜像，镜像里也永远不会出现两个 TurboEdge 驱动：

```
--nvme 5: ALREADY DONE - the image already carries that identical driver (NvmExpressDxe_5.ffs) in FV2 @ 0xa3ace8; nothing changed
--ffs: NOTICE - this image already contains a TurboEdge DXE:
  TurboEdgeDxe in FV2 @ 0xa35ee8 (4706 bytes, sha256[..12] 6249a797b423)
    parameter block at PE+0x1000:
      CPU1: core -25 mV, cache 0 mV, SA 0 mV; VCCIN 1800 mV (SVID disable on); uncore untouched
      ...
--ffs: overwrite it with my-driver.ffs? [y/N]
--fit-patch: ALREADY DONE - the 306F2 microcode is absent and no FIT entry refers to it (erased by an earlier run, or never present); FIT untouched
```

`dellimg` 从头到尾是纯 Rust——不需要 C 工具链和外部 `lzma` 二进制——并写出标准的 EDK2/Tiano 流格式。13G 用真机验证过的 GUIDed-LZMA 参数（16 MiB 词典、lc3/lp0/pb2、64 fast bytes）；12G 用按 7-Zip `-mx=9` 归一化的 LZMA-alone（273 fast bytes、152 match cycles），与 R720/R420 金标准镜像逐字节一致；11G 用内置 Tiano/EFI 5-bit Huffman 压缩器。每条重压缩的流都会再解码（LZMA 用独立解码器，Tiano 用 EDK2 兼容解码器）比对后才写出。

## 13G 产品线验证

Dell 支持站上 13G Xeon E5 服务器仍在列的每个 BIOS 版本都下载并跑过管线（SHA-256 与官网核对）：**167 个版本，1.0.x 到 2.19.0**——R630/R730/R730xd（26）、R430/R530/T430（22）、T630（24）、M630/FC630（24）、FC430（22）、C4130（27）、C6320（22）。

**驱动对固件的要求**（`dellimg info`，静态）：

| 前条件 | 版本 |
|---|---|
| 0x310000 处的外层固件卷带两个压缩 DXE 卷 | 167 / 167 |
| `CpuMpDxe` 在场并产生驱动等待的 MP Services 协议 | 167 / 167 |
| `CpuMpDxe` 使用 MSR 0x1AD/0x1AE/0x1AF/0x8B、`PpmInitialize` 使用 MSR 0x194/0x1AD/0x1AE/0x1AF——与验证镜像相同的寄存器组 | 167 / 167 |
| 306F2 补丁微码在场且带 FIT 表项（13 个偏移上的 15 个修订版） | 167 / 167 |
| DXE 卷内不存在会躲过擦除的第二份 306F2 | 167 / 167 |
| 放得下 4706 字节的驱动 | 167 / 167 |

**完整管线**（`--nvme 5 --ffs turboedge-dxe.ffs`，167 / 167）：输出重新解析时所有校验和完好（`verify` PASS）；对输出重跑同样变换是逐字节空操作且每步都报告已做过；从提取的 `payload/*.hdr` 出发与从 `.exe` 出发得到相同镜像。Linux 包的读取也验证过：其中 19 个（每产品线 3 个）与 Windows 包产出完全相同的镜像。

**默认参数下文件的落位**：`NvmExpressDxe_5` 在 147 个版本进卷 1，20 个版本进卷 2（卷 1 太小）；TurboEdge 驱动在 144 个版本进卷 2——即验证过的落位——21 个版本进卷 1（卷 2 几乎满），2 个版本进外层卷（M630 2.1.5 与 2.18.1，放入 NVMe 驱动后没有压缩卷还有空间）。

**与验证镜像的差异。** 105 个版本与 R630 2.19.0 用完全相同的模块引用驱动所用的寄存器。其余 62 个仅在下述模块上有差异：

* 35 个版本（全部 1.x，覆盖每条产品线）：`PerformanceControlDxe` 也引用倍频寄存器 0x1AD/0x1AE/0x1AF。它跑在驱动之前还是之后、是否会撤销解锁，未做考察。
* 9 个版本（2.0.1 – 2.4.2）：`DellHiiSetup` 引用 uncore 寄存器 0x620——只在构建了 uncore 窗口的驱动时相关。
* 1 个版本（FC430 2.16.0）：`PchSpiSmm` 引用 0x194。
* 其余是反方向——比 2.19.0 引用更少这些寄存器的模块（57 个版本的 `DellBdsDxe`、46 个版本的 `DapcSmm`）。

寄存器引用是静态指纹（同一模块里 `wrmsr`/`rdmsr` 旁边的 MSR 立即数），不是运行追踪；本节内容不属于硬件测试。第一次刷请用 R630/R730/R730xd 或 R430 的 2.19.0——与验证镜像最接近的版本。

## 12G/11G 产品线验证（EFI 兼容层）

Dell 12G（Rx20，8 MiB 镜像）和 11G（Rx10，4 MiB 镜像）PowerEdge 的 BIOS 是带 UEFI 兼容层的老式固件：一个 `EFIL` 容器装着 `Efildr64` 加载模块加四个 `0x40` 字节描述符——裸 `EfiLdr` PE、压缩的 DxeIpl 与 DxeCore PE、以及压缩的 `DXEMain` DXE 卷（12G：LZMA-alone；11G：Tiano/EFI 5-bit Huffman）。`dellimg` 把 `NvmExpressDxe`（或驱动 FFS）插入该 DXE 卷的自由空间起点，把改后的卷重压缩回原描述符槽（新流必须不大于旧流；剩余填 `0xFF`），只改描述符里的存储大小字段，并保持 EFIL 总大小、`Efildr64` 模块大小和最后 `0x20000` 字节 boot block 不变。`--hdr-out` 把改后镜像写回原 `$RBU` 包装；其 Dell 签名不再有效，请刷裸镜像（编程器/SPI），别指望厂商升级流程接受 `.hdr`。

**覆盖**：Dell 列出的 14 个 12G 产品（**151 个版本**，1.0.4–2.9.0；R720xd 与 R720 共用包，XC720xd 无独立 BIOS 条目）和 8 个 11G 产品（**49 个版本**，1.0.5–6.6.0；PE VRTX 用 M520/M620/M820 刀片包）：**200 个包、123 个唯一镜像，200/200 含带一个 `DXEMain` DXE 卷的 EFIL 层。** 该集合中不存在无 UEFI 层的纯 legacy 镜像。

| 系列 | 版本 | 唯一镜像 | EFIL + DXEMain | `--nvme 4` OK + 校验 raw/.hdr | 流余量（旧 − 新） | 改后最小自由空间 |
|---|---:|---:|---:|---:|---:|---:|
| 12G（Rx20，LZMA） | 151 | 91 | 151/151 | 151/151 | 0x23ce..0x3555 | 0x356b0 |
| 11G（Rx10，Tiano） | 49 | 32 | 49/49 | 49/49 | 0x2b6f..0x438a | 0x149238 |
| **合计** | **200** | **123** | **200/200** | **200/200** | **0x23ce..0x438a** | **0x356b0** |

**金标准核对**：R720 2.9.0 输出 SHA-256 为 `68e3216906b43221e050a3ddcd7bc2e9e4f4b31a3d7021e62c0331a79d37a3f1`（与金标准精确一致；R620/T620 2.9.0 共用同一输入镜像、产出相同输出）；R420 2.9.0 输出 SHA-256 为 `993915dd7682a9b2cfae4bae6a19ce460914e6636d5fa819fc8c5da9627b3d82`（与金标准精确一致；R320/R520 2.9.0 共用）。金标准 FFS 偏移保持不变（R720 `0x7c57f0`、R420 `0x7c3610`）。对改后裸镜像重跑同一 `--nvme 4` 报告 `ALREADY DONE` 并写出逐字节相同的镜像。

**变体扫描**：每条产品线的最新 BIOS（14 个唯一镜像、22 个型号条目）上，`5`、`4`、`small`、`min` 四个变体全部插入且 `verify` PASS：56/56 唯一镜像变体运行、88/88 型号-变体行。

## 安全须知

* 刷写有变砖风险。动手前备好编程器（CH341A + 夹具）或第二条已知可用的恢复路径，并对任何要刷的镜像跑 `dellimg verify`。
* FIVR 偏移是易失的（重启即清零）；OC lock 在复位前保持。锁置位后，运行时调参器无法再编程倍频——重启重试。
* FIVR "bug"（SVID 遥测屏蔽）只在 VCCIN 1800 mV 时生效；其他 VCCIN 值需要**完全断电**后生效，热重启不行。
* Dell PowerEdge 不支持 S3 待机，因此故意不包含 ser8989 的 S3-resume DEPEX 路径。
* 仅支持 E5 **v3** CPU。v4（Broadwell，406F1）不受底层硬件漏洞支持——驱动检查 CPUID 后会礼貌拒绝。

## 致谢

* **ser8989 (Sergey Bakaev)** —— 原始 S3TurboHack/DXETurboHack/RAWTurboHack 驱动与 S3TurboTool v1.53。没有他的工作就没有本项目；其闭源二进制的行为为互操作目的做了逆向并记录于 [docs/ser8989-re.md](docs/ser8989-re.md)。此处不分发任何原始代码或二进制。
* `freecableguy/v3x4`（GPL-3.0）—— 独立的开源 Haswell-EP 实现；参考过其对同一组 OC mailbox 命令的公开文档（仅文档，无代码）。
* Win-Raid X99 社区与 Huananzhi BIOS 改装圈。

## 许可证

MIT OR Apache-2.0，任选其一。Dell 固件镜像与 ser8989 二进制**不属于**本仓库——请从 support.dell.com 下载官方包并用 `dellimg` 在本地提取。`tools/nvmexpressdxe/` 下的 `NvmExpressDxe*.ffs` 是从既有固件镜像中收集的预编译驱动文件（EDK2 衍生的 `NvmExpressDxe` 构建），是仓库中仅有的二进制。
