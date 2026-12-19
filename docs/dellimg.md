# dellimg 全量参数说明

[中文](../README.md) | [English](../README.en.md)

`dellimg` 是一个单一二进制的镜像管线：读官方 Dell 升级包（或裸镜像 / 芯片读出），提取 4/8/16 MiB BIOS 镜像，按需做变换（NVMe 驱动插入、TurboEdge 驱动注入 + 306F2 微码擦除 + FIT 修复、POST 横幅改名），写出校验完好的镜像。本文是它的完整参数参考；工作原理与验证数据见 [faq.md](faq.md)。

本文与 `dellimg --help` 内容一致（帮助文本即从同一规范生成）。

## 命令总览

```
dellimg <package.exe|package.BIN|payload.hdr|image.bin> --out <out.bin> [transforms...]
dellimg bake <out.ffs> [--repo <dir>] [--] <parameters...>
dellimg tune <template.ffs> <out.ffs> [--] <parameters...>
dellimg pack <in.efi> <out.ffs>
dellimg params <file>...
dellimg info [--tsv] <file>...
dellimg verify <image.bin>...
```

| 命令 | 作用 |
|---|---|
| `<输入> --out <输出>` | 提取镜像并应用变换。输入按**内容**识别（不按扩展名）：官方 `.exe` 安装包、`payload/*.hdr`、带 `$RBU` 包装的 `.BIN`、裸镜像均可。没有变换时输出 = 提取结果。已处理过的镜像可以喂回来继续增量操作（如从芯片读出构建、保留 NVRAM） |
| `bake` | 带参数编译 TurboEdge DXE 并包进 FFS（需要仓库源码；用隔离的 `target/bake` 目录，不污染共享构建缓存）。`--repo` 指定源码仓库位置（默认上溯当前目录） |
| `tune` | 不需要编译器：读模板 FFS，只重写 96 字节 `TECF` 参数块及其校验和，其余与 `bake` 产出逐字节相同 |
| `pack` | 把一个 PE 驱动（`.efi`）包进 FFS 容器 |
| `params` | 显示驱动（`.efi`/`.ffs`）、安装包或镜像内 TurboEdge DXE 携带的参数（无参数块则如实报告） |
| `info` | 报告镜像构成（架构、卷布局、已做的变换、驱动参数），不改任何东西；`--tsv` 输出制表符格式（表头 `INFO_TSV_HEADER`）便于脚本处理 |
| `verify` | 重新解析成品镜像，逐项校验和检查，输出 PASS/FAIL。**每次刷写前务必跑** |

**退出码**：`0` 成功，`1` 错误，`2` 用法错误（打印帮助），`3` 镜像里已有 TurboEdge DXE 且未被替换（提示模式下回答了否）。

## 镜像变换选项

| 选项 | 说明 |
|---|---|
| `--nvme 5\|4\|small\|min` | 插入指定的 `NvmExpressDxe` 变体；镜像里已有的任何 `NvmExpressDxe` **先移除**再插入。变体差异与适用机型见 [tools/nvmexpressdxe/README.md](../tools/nvmexpressdxe/README.md) |
| `--nvme-fv <N>` | 接收 `--nvme` 的卷（默认 1）。13G 镜像：1、2、… 是压缩 DXE 卷，0 是外层 FV；12G/11G EFIL 镜像：1、… 是内嵌 DXE 卷（通常只有卷 1） |
| `--ffs <path>` | 把驱动 FFS 插入 `--ffs-fv`（放在已有文件之后的自由空间）。镜像里已有 TurboEdge DXE 时：先列出其参数，确认后替换（`--yes` 跳过询问）。13G 上隐含 `--fit-patch` |
| `--ffs-fv <N>` | 接收 `--ffs` 的卷（13G 默认 2，EFIL 默认 1） |
| `--fit-patch` | 擦除 306F2 微码 + 修复 FIT 表（仅 13G；`--ffs` 隐含此步）。这是唯一的永久 flash 改动，刷回官方镜像即还原 |
| `--brand` / `--no-brand` | 平台表（`DpiPlatformIdPei`，POST 横幅行——与 BIOS 版本、iDRAC IP 同行显示——的字符串来源）里 `PowerEdge` → `TurboEdge`：等长原位覆写，**默认开启**；`--no-brand` 保持原样。其余任何模块的字符串一律不动（PK 证书里的 ASCII "Dell UEFI PK PowerEdge" 也不碰） |
| `--hdr-out <path>` | 额外写出改后的 `$RBU` `.hdr` 包装（原始头 + 改后镜像 + 原始尾）。**Dell 签名失效**——请刷裸镜像，别指望厂商升级流程接受 `.hdr`。需要输入本身带 `$RBU` 包装 |
| `--nvme-dir <dir>` | `NvmExpressDxe` 变体目录。默认自动发现：当前目录或可执行文件上溯路径里的 `tools/nvmexpressdxe`（即仓库布局） |
| `--yes` | 替换已有 TurboEdge DXE 时不再询问（脚本模式） |
| `--extract` | 显式无变换（等价于省略所有变换）：只提取 |

### 卷放置与回填规则

* **13G**：文件进入你指定的卷；该卷放不下时自动尝试下一个有空间的卷（另一个压缩 DXE 卷，再不行外层 FV），并在输出里注明。
* **12G/11G EFIL**：改后的 DXE 卷必须重压缩回原描述符槽——新压缩流**不得大于**旧流，槽内剩余空间填 `0xFF`；EFIL 总大小、`Efildr64` 模块大小、末尾 `0x20000` 字节 boot block 全部保持不变。实测全系列余量见 [faq.md](faq.md)。
* **幂等**：重复的变换会被报告（`ALREADY DONE`）而不是重做——相同的 `NvmExpressDxe`、已擦除的 306F2、逐字节相同的 TurboEdge DXE 都让镜像原样通过。镜像里**永远不会**出现两个 TurboEdge DXE。分步做与一次做完产出相同镜像（顺序任意）。

## 驱动参数（`bake` / `tune` 共用）

驱动本身没有命令行：配置是 96 字节参数块（`TECF`，带校验和），开机读回；块损坏时驱动变成空操作。参数语法与 `turboedge.efi` Shell 应用的运行时命令相同。

**语义规则**：

* 不带 `2` 的旋钮在 `cpu2 same` 时作用于两路；带 `2` 的旋钮只作用第二路（并隐含 `cpu2 custom`）。
* 未提到的旋钮**保持模板原值**（`tune` 从模板块读出再改；`bake` 从默认值出发）。
* 任何越界值一律拒绝，不做钳制。

### 参数表

| 参数 | 值域 | 说明 |
|---|---|---|
| `core` / `cache` / `sa` `<mV>`（+ `core2`…） | −1000…1000 | FIVR 电压偏置（mV）；0 = 不动 |
| `vccin` `<mV\|none>`（+ `vccin2`） | 1000…2500 | 固定 VCCIN 输入电压；`none` = 不写 VCCIN 命令 |
| `svid` `[1\|2]` `on\|off` | — | SVID 遥测屏蔽（"FIVR bug" 位），每路一个。挂在**该路的 VCCIN 命令**上：`svid on` 的路若没给 `vccin`，自动配验证过的 1800 mV（除非点名了它的 `vccin`）。硬件限制：该位只在 VCCIN = 1800 mV 时生效；其他 VCCIN 值需**完全断电**后生效，热重启不行 |
| `uncore` `<min> <max>` / `uncore none`（+ `uncore2`） | 8…63 | uncore（ring/cache 域）倍频窗口（MSR 0x620）；硬件会自行钳掉不喜欢的值 |
| `ratio` `<n\|none>`（+ `ratio2`） | 8…120 | 全核倍频请求，代替熔丝单核最大值；`none` = 不写（ser8989 式默认） |
| `ring` `<n\|none>`（+ `ring2`） | 8…120 | ring/cache 域倍频请求，默认同上 |
| `bins` `<list\|none>`（+ `bins2`） | 1…18 个值 | 逐活跃核心数的倍频档位，1C 到 18C：逗号分隔（如 `bins 36,35,34,32`）；**尾部档位继承最后一个值**；`0` = 该档用默认；写入 MSR 0x1AD/0x1AE/0x1AF 的 18 个通道（bit63 激活信号量） |
| `turbo` `[1\|2]` `on\|off` | — | 全核解锁开关，每路一个；裸 `turbo` = 两路 |
| `lock` `[1\|2]` `on\|off` | — | 编程后置 OC lock（MSR 0x194 bit20），每路一个。**置位后运行时调参器无法再编程倍频/电压**——重启重试；复位即清除 |
| `cpu2` `same\|off\|custom` | — | 第二路：与第一路相同 / 完全不碰 / 自己的值 |
| `beep` `off\|low\|med\|high` | — | 解锁成功确认音（POST 一声；S3TurboTool 音高表：low/med/high） |

### 默认值（真机验证过的 R630 基线预设）

| 旋钮 | 默认 |
|---|---|
| `core` | −25 mV |
| `cache` / `sa` | 0（不动） |
| `vccin` | 1800 mV |
| `svid` | on |
| `uncore` / `ratio` / `ring` / `bins` | 未设置 |
| `cpu2` | same（两路完全相同） |
| `turbo` / `lock` | on / on（两路） |
| `beep` | off |

### `TURBOEDGE_*` 环境变量（`bake` 编译时）

与参数一一对应（`cargo dxe` / `dellimg bake` 都认）：

| 变量 | 对应参数 |
|---|---|
| `TURBOEDGE_CORE_MV` / `CACHE_MV` / `SA_MV` | `core` / `cache` / `sa` |
| `TURBOEDGE_VCCIN_MV` | `vccin`（空 = 不写） |
| `TURBOEDGE_SVID` / `TURBOEDGE_SVID2` | `svid` / 第二路（`all` = 跟随第一路） |
| `TURBOEDGE_UNCORE_MIN` / `_MAX` | `uncore`（`none` = 不设） |
| `TURBOEDGE_RATIO` / `RING` / `BINS` | 同名（`none` = 不设） |
| `TURBOEDGE_CPU2` | `same` / `off` / `custom` |
| `TURBOEDGE_CPU2_CORE_MV` / `_CACHE_MV` / `_SA_MV` / `_VCCIN_MV` / `_UNCORE_MIN` / `_UNCORE_MAX` / `_RATIO` / `_RING` / `_BINS` | 第二路各自的值（设了任一即 `custom`） |
| `TURBOEDGE_TURBO` / `TURBOEDGE_TURBO2` | `turbo` / 第二路（`all` = 跟随） |
| `TURBOEDGE_OC_LOCK` / `TURBOEDGE_OC_LOCK2` | `lock` / 第二路（`all` = 跟随） |
| `TURBOEDGE_BEEP` | `off` / `low` / `med` / `high` |

`dellimg params <file>` 打印的 build knobs 就是这套变量的当前值。

## 典型工作流

```bash
d=tools/dellimg/target/release/dellimg        # Windows 加 .exe

# 13G：官方包 -> 注入 NVMe + 驱动 -> 校验
$d BIOS_KM6P8_WN64_2.19.0.EXE --nvme 5 --ffs dist/turboedge-dxe.ffs --out r730.bin
$d verify r730.bin

# 13G：带参驱动（复现验证机配置）再注入
$d tune dist/turboedge-dxe.ffs my.ffs -- \
    bins 37,37,36,36,35,35 bins2 34,34,33,33,32,32 uncore 30 30 uncore2 10 35 beep low
$d BIOS_KM6P8_WN64_2.19.0.EXE --ffs my.ffs --out r730.bin && $d verify r730.bin

# 从芯片读出镜像增量改（保留 NVRAM 设置）：读出文件直接当输入
$d R730_CHIP_READOUT.BIN --ffs my.ffs --no-brand --out modded.bin && $d verify modded.bin

# 12G/11G：插 NVMe（原生从 PCIe NVMe 启动 OS）
$d BIOS_XXX_WN64_2.9.0.EXE --nvme 4 --out r720.bin && $d verify r720.bin

# 诊断：镜像里是什么、驱动带了什么参数
$d info r730.bin
$d params r730.bin
```

硬件生效语义（哪些易失、哪些永久、OC lock 的粘性、VCCIN 1800 的特殊性）见 [faq.md](faq.md) 安全须知与工作原理章节；变砖恢复（SOP-16 编程器、iDRAC 带外救砖、v4 应急亮机）见安全须知。
