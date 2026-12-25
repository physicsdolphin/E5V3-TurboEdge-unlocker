# dellimg 全量参数说明

[中文](dellimg.md) | [English](dellimg.en.md) | [README](../README.md) | [README (EN)](../README.en.md)

`dellimg` 是一个单一二进制的镜像管线：读官方 Dell 升级包（或裸镜像 / 芯片读出），提取 4/8/16 MiB BIOS 镜像，按需做变换（NVMe 驱动插入、TurboEdge 驱动注入 + 306F2/F3/F4 微码擦除 + FIT 修复、POST 横幅改名），写出校验完好的镜像。本文是它的完整参数参考；工作原理见 [architecture.md](architecture.md)，验证数据见 [validation.md](validation.md)，按步骤操作见 [getting-started.md](getting-started.md)，常见问题见 [faq.md](faq.md)。

本文与 `dellimg --help` 内容一致（帮助文本即从同一规范生成）。

## 命令总览

```
dellimg <package.exe|package.BIN|payload.hdr|image.bin> --out <out.bin> [transforms...]
dellimg bake [--pei] <out.ffs> [--repo <dir>] [--] <parameters...>
dellimg tune <template.ffs> <out.ffs> [--] <parameters...>
dellimg servicetag <image.bin> <TAG> --out <out.bin>
dellimg pack <in.efi> <out.ffs>
dellimg pack-pei <in.efi> <out.ffs>
dellimg params <file>...
dellimg info [--tsv] <file>...
dellimg verify <image.bin>...
```

| 命令 | 作用 |
|---|---|
| `<输入> --out <输出>` | 提取镜像并应用变换。输入按**内容**识别（不按扩展名）：官方 `.exe` 安装包、`payload/*.hdr`、带 `$RBU` 包装的 `.BIN`、裸镜像均可。没有变换时输出 = 提取结果。已处理过的镜像可以喂回来继续增量操作（如从芯片读出构建、保留 NVRAM） |
| `bake` | 带参数编译 TurboEdge DXE 并包进 FFS（需要仓库源码；用隔离的 `target/bake` 目录，不污染共享构建缓存）。产出 v7 参数块（8 路 slot）。`--repo` 指定源码仓库位置（默认上溯当前目录）。**`--pei`**（作为第一个参数）改为编译 `turboedge-pei`（`i686-unknown-uefi`，需要 `rustup target add i686-unknown-uefi`）并打包成 PEIM FFS（type `0x06`）：同一套参数、同一套默认值，供 UEFITool 注入非 Dell 主板的 PEI 卷（覆盖 S3 resume / 每次启动；非 Dell X99 同样可用普通 DXE 产物手动注入 DXE 卷）（PEI depex = `PUSH {PI-spec MP-services PPI} OR PUSH {AMI 变体} END`）。PEI 与 DXE 使用同一套参数语法与 `TECF` 块格式，但两者是独立产物、各自 `bake`/`tune`（不能把 DXE 产物的参数块直接当作 PEI 产物使用） |
| `tune` | 不需要编译器：读模板 FFS，只重写 `TECF` 参数块及其校验和，其余与 `bake` 产出逐字节相同。v7 模板写回 v7（336 字节，8 路）；旧 v6 双路模板（96 字节节区装不下 336）写回 v6 并拒绝 `cpu3`..`cpu8`——8 路参数请 `bake` 新驱动。对 PEIM 模板同样适用（类型无关，按 `TECF` 定位） |
| `servicetag` | 只修改镜像里的 Dell ServiceTag（7 位字母/数字，自动转大写）：按固件更新变量的方式改两个 Dell NVRAM attribute store（主存储 + 备份）中 `ServiceTag` 的活跃记录；其余字节逐字节不变。详见下文“ServiceTag（`servicetag` 子命令）” |
| `pack` | 把一个 PE 驱动（`.efi`）包进 DXE 驱动 FFS 容器（type `0x07`，DEPEX 仅 MP Services） |
| `pack-pei` | 把一个 PE 模块（`.efi`）包进 PEIM FFS 容器（type `0x06`，PEI depex = 两个 MP-services PPI 的 OR） |
| `params` | 显示驱动（`.efi`/`.ffs`）、安装包或镜像内 TurboEdge 携带的参数（DXE 与 PEIM 一视同仁；无参数块则如实报告） |
| `info` | 报告镜像构成（架构、卷布局、已做的变换、驱动参数），不改任何东西；`--tsv` 输出制表符格式（表头 `INFO_TSV_HEADER`）便于脚本处理 |
| `verify` | 重新解析成品镜像，逐项校验和检查，输出 PASS/FAIL。**每次刷写前务必跑** |

**退出码**：`0` 成功，`1` 错误，`2` 用法错误（打印帮助），`3` 镜像里已有 TurboEdge DXE 且未被替换（提示模式下回答了否）。

## 镜像变换选项

| 选项 | 说明 |
|---|---|
| `--nvme 5\|4\|small\|min` | 插入指定的 `NvmExpressDxe` 变体；镜像里已有的任何 `NvmExpressDxe` **先移除**再插入。适用于 13G（原厂 BIOS 不支持从任意 NVMe 启动，可与 `--ffs` 解锁同时执行）与 12G/11G EFIL 镜像。变体差异与适用机型见 [tools/nvmexpressdxe/README.md](../tools/nvmexpressdxe/README.md) |
| `--nvme-fv <N>` | 接收 `--nvme` 的卷（默认 1）。13G 镜像：1、2、… 是压缩 DXE 卷，0 是外层 FV；12G/11G EFIL 镜像：1、… 是内嵌 DXE 卷（通常只有卷 1） |
| `--ffs <path>` | 把驱动 FFS 插入 `--ffs-fv`（放在已有文件之后的自由空间）。镜像里已有 TurboEdge DXE 时：先列出其参数，确认后替换（`--yes` 跳过询问）。13G 上隐含 `--fit-patch`。**给 PEIM 会直接拒绝**——PEI 模块属于主板 PEI 卷，用 UEFITool 注入，Dell 镜像不需要它（Dell 无 S3） |
| `--ffs-fv <N>` | 接收 `--ffs` 的卷（13G 默认 2，EFIL 默认 1） |
| `--fit-patch` | 擦除 Haswell-EP 家族微码（306F2 量产步进 + 306F3/F4 ES/QS 步进）+ 修复 FIT 表（仅 13G；`--ffs` 隐含此步）。这是 Turbo Unlock 所需的唯一永久微码前置改动，刷回官方镜像即还原。驱动/参数块/NVMe 插入/品牌改名同样是镜像中的持久改动，也随刷回官方镜像还原。406F1（Broadwell）补丁不动——那是 v4 应急亮机的机制 |
| `--brand` / `--no-brand` | 平台表（`DpiPlatformIdPei`，POST 横幅行——与 BIOS 版本、iDRAC IP 同行显示——的字符串来源）里 `PowerEdge` → `TurboEdge`：等长原位覆写，**默认开启**；`--no-brand` 保持原样。其余任何模块的字符串一律不动（PK 证书里的 ASCII "Dell UEFI PK PowerEdge" 也不碰） |
| `--hdr-out <path>` | 额外写出改后的 `$RBU` `.hdr` 包装（原始头 + 改后镜像 + 原始尾）。**Dell 签名失效**——请刷裸镜像，别指望厂商升级流程接受 `.hdr`。需要输入本身带 `$RBU` 包装 |
| `--nvme-dir <dir>` | `NvmExpressDxe` 变体目录。默认自动发现：当前目录或可执行文件上溯路径里的 `tools/nvmexpressdxe`（即仓库布局） |
| `--yes` | 替换已有 TurboEdge DXE 时不再询问（脚本模式） |
| `--extract` | 显式无变换（等价于省略所有变换）：只提取 |

### 卷放置与回填规则

* **13G**：文件进入你指定的卷；该卷放不下时自动尝试下一个有空间的卷（另一个压缩 DXE 卷，再不行外层 FV），并在输出里注明。
* **12G/11G EFIL**：改后的 DXE 卷必须重压缩回原描述符槽——新压缩流**不得大于**旧流，槽内剩余空间填 `0xFF`；EFIL 总大小、`Efildr64` 模块大小、末尾 `0x20000` 字节 boot block 全部保持不变。实测全系列余量见 [validation.md](validation.md) 第 7.2 节。
* **幂等**：重复的变换会被报告（`ALREADY DONE`）而不是重做——相同的 `NvmExpressDxe`、已擦除的 306F2、逐字节相同的 TurboEdge DXE 都让镜像原样通过。镜像里**永远不会**出现两个 TurboEdge DXE。分步做与一次做完产出相同镜像（顺序任意）。

### ServiceTag（`servicetag` 子命令）

13G 的 BIOS 设置变量（`ServiceTag`、`AssetTag`、密码、`AesNi`、`SlpMarkerState` 等）不在 DXE 卷里，而在两个 0x20000 字节的 Dell NVRAM attribute store 中：主存储 @`0x870000`（全部设置变量）和备份 @`0x890000`（`DellNvramAttributeSmm` 同步的关键变量子集）。每个 store 由 32 字节头和追加式记录序列组成；记录头 15 字节，其中 `+5` 的 16 位状态字 bit0=1 表示活跃（`0xFFFF` 活跃、`0xFFFE` 已被取代），随后是 ASCIIZ 变量名与数据。`ServiceTag` 是 7 字符 UTF-16LE 字符串（16 字节，含结尾 NUL）。

`dellimg servicetag <image.bin> <TAG> --out <out.bin>` 完全按固件更新变量的做法改两个 store：把旧的活跃 `ServiceTag` 记录状态位清零，在 store 尾部追加一条新的活跃记录（空间不足时先压缩掉非活跃记录）；`TAG` 必须为 7 位字母/数字（小写自动转大写）；两个 store 已是目标值时报告 `ALREADY DONE` 且输出与输入逐字节相同。命令**只改** ServiceTag 记录，不碰品牌、微码、DXE 卷或其它变量；`dellimg info` 会显示两个 store 当前生效的 ServiceTag。

## 驱动参数（`bake` / `tune` 共用）

驱动本身没有命令行：配置是 336 字节参数块（`TECF` v7，带校验和，8 路 slot），开机读回；块损坏时驱动变成空操作。参数语法与 `turboedge.efi` Shell 应用的运行时命令相同。

**语义规则**：

* 不带路号的旋钮作用于第 1 路；带路号的旋钮（`core3`、`turbo5`…，路号 2..8）只作用该路（并隐含该路 `custom`）。
* 未单独寻址的路**镜像第 1 路**（`cpu2..cpu8` 默认 `same`）；板子上实际在位的路由驱动开机枚举决定——2 路机器上 slot 3..8 自然闲置。
* 未提到的旋钮**保持模板原值**（`tune` 从模板块读出再改；`bake` 从默认值出发）。
* 任何越界值一律拒绝，不做钳制。

### 参数表

| 参数 | 值域 | 说明 |
|---|---|---|
| `core` / `cache` / `sa` `<mV>`（+ `core2`..`core8` 等） | −1000…999 | FIVR 电压偏置（mV）；0 = 不动 |
| `vccin` `<mV\|none>`（+ `vccin2`..`vccin8`） | 1000…2500 | 固定 VCCIN 输入电压；`none` = 不写 VCCIN 命令 |
| `svid` `[1..8]` `on\|off` | — | SVID 遥测屏蔽（"FIVR bug" 位），每路一个。挂在**该路的 VCCIN 命令**上：`svid on` 的路若没给 `vccin`，自动配验证过的 1800 mV（除非点名了它的 `vccin`）。硬件限制：该位只在 VCCIN = 1800 mV 时生效；其他 VCCIN 值需**完全断电**后生效，热重启不行 |
| `uncore` `<min> <max>` / `uncore none`（+ `uncore2`..`uncore8`） | 8…63 | uncore（ring/cache 域）倍频窗口（MSR 0x620）；硬件会自行钳掉不喜欢的值 |
| `ratio` `<n\|none>`（+ `ratio2`..`ratio8`） | 8…120 | 全核倍频请求，代替熔丝单核最大值；`none` = 不写（ser8989 式默认） |
| `ring` `<n\|none>`（+ `ring2`..`ring8`） | 8…120 | ring/cache 域倍频请求，默认同上 |
| `bins` `<list\|none>`（+ `bins2`..`bins8`） | 1…18 个值 | 逐活跃核心数的倍频档位，1C 到 18C：逗号分隔（如 `bins 36,35,34,32`）；**尾部档位继承最后一个值**；`0` = 该档用默认；写入 MSR 0x1AD/0x1AE/0x1AF 的 18 个通道（bit63 激活信号量） |
| `turbo` `[1..8]` `on\|off` | — | 全核解锁开关，每路一个；裸 `turbo` = 第 1 路（其余路镜像） |
| `lock` `[1..8]` `on\|off` | — | 编程后置 OC lock（MSR 0x194 bit20），每路一个。**置位后运行时调参器无法再编程倍频/电压**——重启重试；复位即清除 |
| `cpu2`..`cpu8` `same\|off\|custom` | — | 每路：与第 1 路相同（默认）/ 完全不碰 / 自己的值——4 路 R930、8 路 EX 板用 |
| `beep` `off\|low\|med\|high` | — | 解锁成功确认音（POST 一声；S3TurboTool 音高表：low/med/high） |

### 默认值（真机验证过的 R630 基线预设）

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

### `TURBOEDGE_*` 环境变量（`bake` 编译时）

与参数一一对应（`cargo dxe` / `dellimg bake` 都认）。k = 2..8 的那组变量与 CPU2 完全同构：

| 变量 | 对应参数 |
|---|---|
| `TURBOEDGE_CORE_MV` / `CACHE_MV` / `SA_MV` | `core` / `cache` / `sa` |
| `TURBOEDGE_VCCIN_MV` | `vccin`（`none` 或空 = 不写） |
| `TURBOEDGE_SVID` / `TURBOEDGE_SVIDk` | `svid` / 第 k 路（`all` = 跟随第 1 路） |
| `TURBOEDGE_UNCORE_MIN` / `_MAX` | `uncore`（`none` = 不设） |
| `TURBOEDGE_RATIO` / `RING` / `BINS` | 同名（`none` = 不设） |
| `TURBOEDGE_CPUk`（k = 2..8） | `same`（默认）/ `off` / `custom` |
| `TURBOEDGE_CPUk_CORE_MV` / `_CACHE_MV` / `_SA_MV` / `_VCCIN_MV` / `_UNCORE_MIN` / `_UNCORE_MAX` / `_RATIO` / `_RING` / `_BINS` | 第 k 路各自的值（未显式设 `TURBOEDGE_CPUk` 时，设了任一即隐含 `custom`） |
| `TURBOEDGE_TURBO` / `TURBOEDGE_TURBOk` | `turbo` / 第 k 路（`all` = 跟随） |
| `TURBOEDGE_OC_LOCK` / `TURBOEDGE_OC_LOCKk` | `lock` / 第 k 路（`all` = 跟随） |
| `TURBOEDGE_BEEP` | `off` / `low` / `med` / `high` |

`dellimg params <file>` 打印的 build knobs 就是这套变量的当前值。

### 参数块版本（v6 / v7）

* **v7**（当前）：336 字节，8 路 slot，每路一个 4 位 nibble（turbo/lock/svid/same）。
* **v6**（旧双路驱动）：96 字节，2 路，扁平 flags。`params`/`info` 照常识别显示；`tune` 对 v6 模板**写回 v6**（其 PE 节区物理上只有 96 字节）并拒绝 `cpu3`..`cpu8`；`bake` 永远产出 v7。新驱动的默认参数在 ≤2 路机器上的行为与 v6 旧驱动完全一致（slot 3..8 不在位，自动跳过）。

## 典型工作流

以下示例假设 `dist/` 是存放 Release 下载或本地构建产物的本地工作目录——仓库不提交 `dist/` 目录（`.gitignore` 排除 `*.efi` / `*.ffs` / `*.bin`）；预编译产物见 [Release v0.2.0](https://github.com/physicsdolphin/E5V3-TurboEdge-unlocker/releases/tag/v0.2.0) 与 [getting-started.md](getting-started.md) 第 7.1 节。`$d` 指向 `dellimg` 可执行文件（发布版为 `dellimg.exe` / `dellimg`，源码构建为下方路径）。

```bash
d=tools/dellimg/target/release/dellimg        # Windows 加 .exe

# 13G：官方包 -> 注入 NVMe + 驱动 -> 校验
$d BIOS_KM6P8_WN64_2.19.0.EXE --nvme 5 --ffs dist/turboedge-dxe.ffs --out r730.bin
$d verify r730.bin

# 13G：带参驱动（复现验证机配置）再注入
$d tune dist/turboedge-dxe.ffs my.ffs -- \
    bins 37,37,36,36,35,35 bins2 34,34,33,33,32,32 uncore 30 30 uncore2 10 35 beep low
$d BIOS_KM6P8_WN64_2.19.0.EXE --ffs my.ffs --out r730.bin && $d verify r730.bin

# 4 路 R930 / 8 路板：每路自己的参数（默认全部镜像第 1 路）
$d tune dist/turboedge-dxe.ffs r930.ffs -- \
    bins 36,35,34,33,32,31,30,29,28 bins2 34,33,32,31,30 core2 -40 cpu4 off cpu8 custom core8 -20 uncore8 12 33
$d BIOS_R930_WN64_2.5.2.EXE --ffs r930.ffs --out r930.bin && $d verify r930.bin

# 从芯片读出镜像增量改（保留 NVRAM 设置）：读出文件直接当输入
$d R730_CHIP_READOUT.BIN --ffs my.ffs --no-brand --out modded.bin && $d verify modded.bin

# 只改 ServiceTag（7 位字母/数字；其余字节逐字节不变）
$d servicetag r730.bin NEWTAG7 --out r730_newtag.bin && $d verify r730_newtag.bin

# 12G/11G：插 NVMe（原生从 PCIe NVMe 启动 OS）
$d BIOS_XXX_WN64_2.9.0.EXE --nvme 4 --out r720.bin && $d verify r720.bin

# 诊断：镜像里是什么、驱动带了什么参数
$d info r730.bin
$d params r730.bin

# 非 Dell 主板（X99 等）：DXE 产物同样可用（turboedge-dxe.ffs，手动注入 DXE 卷，正常启动解锁）
# PEI 模块为可选路径（覆盖 S3 resume），供 UEFITool 注入 PEI 卷（Dell 镜像不用它）
rustup target add i686-unknown-uefi
$d bake --pei dist/turboedge-pei.ffs -- core -50 uncore 12 33     # 默认预设省略参数即可
$d tune dist/turboedge-pei.ffs pei.ffs -- core -50 uncore 12 33   # 无编译器改参，同样适用
$d params dist/turboedge-pei.ffs
```

硬件生效语义（哪些是持久镜像改动、哪些是易失运行时状态、OC lock 的粘性、VCCIN 1800 的特殊性）见 [architecture.md](architecture.md) 第 8、14 节与 [faq.md](faq.md)；变砖与刷写恢复（外部 SPI 编程器、Dell 13G 的 **iDRAC BIOS Recovery** 官方恢复路径、E5 v4 应急启动）见 [getting-started.md](getting-started.md) 第 5、12 章与 [README.md](../README.md) 的重要安全信息。
