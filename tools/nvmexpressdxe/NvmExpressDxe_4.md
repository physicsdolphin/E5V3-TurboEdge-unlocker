# NvmExpressDxe_4.efi 逆向分析报告

> 教学向逆向笔记：UEFI 里的 NVMe 支持到底怎么实现
>
> 分析对象：`target\nvme-re\pe\NvmExpressDxe_4.efi`
> 对应 FFS：`tools\nvmexpressdxe\NvmExpressDxe_4.ffs`
> IDA MCP session：`5a7bfd5c`（imagebase = 0，RVA = 文件偏移）
> 分析日期：2026-12-20

---

## 0. 样本指纹与分析方法

### 0.1 文件指纹

| 项目 | 值 |
|---|---|
| PE 文件大小 | `0x5120`（20768 字节） |
| PE MD5 | `089c453a40c621ec88b6a5a60236626f` |
| PE SHA-256 | `057d6bd7050523e64ce53abc70394afa88d48fb83e7c3dfe49def39215542e9a` |
| FFS 文件大小 | `0x5160`（20832 字节） |
| FFS MD5 | `a74efb965565a6f48498ed1c7b7c2a8b` |
| FFS File GUID (Name) | `5be3bdf4-53cf-46a3-a6a9-73c34a6e5ee3`（即 EDK2 `NvmExpressDxe` 的 `FILE_GUID`） |

FFS 容器结构（`NvmExpressDxe_4.ffs`）：

| 偏移 | 内容 | 说明 |
|---|---|---|
| `0x00` | `f4 bd e3 5b cf 53 a3 46 a6 a9 73 c3 4a 6e 5e e3` | Name GUID `5be3bdf4-53cf-46a3-a6a9-73c34a6e5ee3` |
| `0x10` | `90 f2` | IntegrityCheck = `0xf290` |
| `0x12` | `07` | Type = `EFI_FFS_FILE_TYPE_DRIVER (0x07)` |
| `0x13` | `40` | Attributes = `0x40` |
| `0x14` | `60 51 00` | Size = `0x5160`（24 字节头 + 20832） |
| `0x17` | `f8` | State = `0xf8` |
| `0x18` | `24 51 00 10` | Section：Size `0x5124`，Type `0x10` = `EFI_SECTION_PE32` |
| `0x1c` | `4d 5a ...` | PE32+ 镜像，长 `0x5120`，与提取出的 `.efi` **逐字节一致** |
| `0x513c` | `24 00 00 15` | Section：Size `0x24`，Type `0x15` = `EFI_SECTION_USER_INTERFACE` |
| `0x5140` | UTF-16LE `L"NvmExpressDxe_4\0"` | 模块 UI 名（30 字节文本 + 2 字节 NUL） |

注意：FFS 里额外的 36 字节不是填充，而是第二个 Section（USER_INTERFACE）。这也解释了文件名里的 `_4` 来自 UI 名 `NvmExpressDxe_4`（EDK2 标准模块名是 `NvmExpressDxe`）。

### 0.2 分析方法说明（重要）

1. 用 IDA MCP 打开并自动分析后，IDA 只识别出 **22 个函数**——它漏掉了大量真实函数（例如 `0xc9c` 的 `Supported`、`0xdf8` 的 `Start`、`0x2044` 的 `NvmeRead`、`0x3420` 的 `TrustTransferNvmeDevice` 等），原因是该 PE 无重定位到 `.text` 的入口符号、大量 `int3` 对齐、且 `cdq`/查表跳转让自动流分析中断。
2. 因此我们从 PE 头解析出 `.text` 范围 `0x1c0..0x4e56`，用 Capstone 线性反汇编整个 `.text`（5034 条指令），再根据：
   - `ret` 后紧跟 `int3` 填充、
   - 直接 `call` 目标、
   - `.data` 中的函数指针/重定位项（`DIR64`）、
   - EDK2 `NvmExpressDxe` 上游源码对照
   人工确定函数边界，然后用 `define_func` 把所有函数补进 IDB。
3. 最终识别出 **46 个代码函数**（35 个驱动逻辑函数 + 11 个内联/编译器外提的库辅助函数）。所有 46 个函数都被实际反汇编阅读；关键路径同时反编译/对照伪代码与 EDK2 源码。
4. 字符串扫描：IDA strings cache 只有 7 条，因此用 Python 对 `.data`/`.text` 全量扫描 ASCII 与 UTF-16LE，结果见 1.3 节。
5. GUID 全部按二进制 16 字节 dump 后按 UEFI 混合端序解码，并与 EDK2 头文件逐一核对；**没有凭记忆猜测**（早期确实把 `d432a67f...` 误当成 DriverBinding、把 `5c198761...` 误当成 PassThru，后来都用 EDK2 头文件纠正，以下表格为最终核对结果）。
6. `.reloc` 表也被完整解码：整个镜像只有 19 个 `DIR64` 重定位项，全部位于 `.data` 的协议/字符串表区域，没有 32 位绝对地址，符合纯 64 位 EFI 驱动的特征。

### 0.3 与上游 EDK2 的总体关系（先给结论）

- 该二进制是 **tianocore/edk2 `MdeModulePkg/Bus/Pci/NvmExpressDxe`** 的衍生构建，FFS GUID 与源文件名都能对应上。
- 从代码特征看，源码年代落在 **2018-01-23 之后、2018-04-23 之前**（详见第 6 节）。它包含 2018-01-23 的 `NvmExpressPassThru` 数据缓冲区映射条件修复，但没有 2018-04-23 的 “`NvmeCreatePrpList` 失败时返回错误码” 修复；PRP 列表分配失败时返回 `EFI_SUCCESS` 的 bug 在二进制里清晰可见。
- 同时它又**明显不是上游原样编译**：它用 `PciIo->PollMem()` 取代了上游的 `gBS->Stall()` 轮询循环；把 PCI 属性 `0x700 | 0x8000` 合成一次 `Enable(0x8700)`；`ModelName` 改成自己拼 `"Mn Sn"` 而不是上游的 `"%a-%a-%x"`；没有 `DEBUG`/`PrintLib`；没有安装 `ComponentName2`；也没有任何 import 表（整个 UEFI 库与入口都被 LTCG 内联/合并）。这些更像平台/固件厂商为缩小体积而重编或改写的版本，具体见 6.3 节。

---

## 目录

1. 概览：FFS/PE 头、section、字符串、GUID 常量、`.data` 表
2. 入口点与 UEFI Driver Model
3. 核心流程：Supported / Start / Stop / ControllerInit / Namespace / PassThru / 队列 / BlockIo / 错误处理
4. 数据结构还原与协议 vtable
5. 全函数表
6. EDK2 版本判定、特性矩阵、定制差异与已知 bug
7. 平台/固件 hack 排查、UEFI 版本特征
8. 附录：重定位表、地址速查

---

## 1. 概览

### 1.1 PE 头（PE32+ x86-64 EFI）

镜像基址 `ImageBase = 0`，因此下文所有 RVA 直接等于文件偏移/运行地址（`0x1c0` 就是 `.text` 起始）。

| 字段 | 偏移/位置 | 值 | 说明 |
|---|---|---|---|
| DOS Header | `0x00..0x3f` | 除 `e_magic='MZ'`、`e_lfanew=0x40` 外全 0 | 极简 DOS stub，无 `This program cannot be run in DOS mode` 文本 |
| `e_lfanew` | `0x3c` | `0x40` | PE 头起始 |
| Signature | `0x40` | `"PE\0\0"` | |
| Machine | FileHeader+0 | `0x8664` | `IMAGE_FILE_MACHINE_AMD64` |
| NumberOfSections | FileHeader+2 | `3` | `.text` / `.data` / `.reloc` |
| TimeDateStamp | FileHeader+4 | `0` | 时间戳被清 0（可复现构建/后处理特征） |
| SizeOfOptionalHeader | FileHeader+16 | `0xF0` | PE32+ 标准 |
| Characteristics | FileHeader+18 | `0x2022` | `EXECUTABLE_IMAGE (0x2) \| LARGE_ADDRESS_AWARE (0x20) \| DLL (0x2000)`（EFI 驱动按 DLL 形态链接） |
| OptionalHeader.Magic | `0x58` | `0x020B` | PE32+ |
| AddressOfEntryPoint | `0x68` | `0x314` | 入口 `_ModuleEntryPoint`（在 `.text` 内） |
| BaseOfCode | `0x6c` | `0x1c0` | |
| ImageBase | `0x70` | `0x0` | 重定位型镜像（EFI 加载器可放任意地址） |
| SectionAlignment | `0x78` | `0x20` | EFI 典型 32 字节对齐 |
| FileAlignment | `0x7c` | `0x20` | |
| SizeOfImage | `0x90` | `0x5120` | |
| SizeOfHeaders | `0x94` | `0x1c0` | `.text` 从 `0x1c0` 开始，无节区前间隙 |
| Checksum | `0x98` | `0x0` | 未填 |
| Subsystem | `0x9c`（`0x58+0x44`） | `11` | `IMAGE_SUBSYSTEM_EFI_APPLICATION` |
| DllCharacteristics | `0x9e` | `0x0` | |
| NumberOfRvaAndSizes | `0xc4`（OptionalHeader + 0x6c） | `16` | |
| DataDirectory[0..15] | `0xc8..0x147`（OptionalHeader + 0x70） | 仅 `[5]` 非零：RVA `0x50e0`，Size `0x34` | 只有 Base Relocation Table；**无 Import Table、无 Export、无 Debug、无 TLS/Resource/Exception** |
| LinkerVersion | `0x5a` | `0.0` | 链接器版本被抹掉（MSVC 常见，LTCG 优化） |
| OS/Image/SubsystemVersion | `0x80..0x8b` | 全 0 | 固件构建常见 |
| SizeOfStackReserve/Commit、HeapReserve/Commit、LoaderFlags | `0xa0..0xc3` | 全 0 | EFI 镜像不使用 |

**Section 表**（Section Header 从 `0x148` 开始：`0x58 + 0xF0`，40 字节 × 3）：

| Name | VirtualSize | VirtualAddress | SizeOfRawData | PointerToRawData | Characteristics | 含义 |
|---|---|---|---|---|---|---|
| `.text` | `0x4c96` | `0x1c0` | `0x4ca0` | `0x1c0` | `0x68000020` | `CODE \| EXECUTE \| READ \| ALIGN_32BYTES`（末 0x0a 字节 0 填充） |
| `.data` | `0x270` | `0x4e60` | `0x280` | `0x4e60` | `0xc8000040` | `INITIALIZED_DATA \| READ \| WRITE` |
| `.reloc` | `0x34` | `0x50e0` | `0x40` | `0x50e0` | `0x42000040` | `INITIALIZED_DATA \| DISCARDABLE \| READ` |

`.text` 结束于 `0x1c0 + 0x4c96 = 0x4e56`，最后一个函数 `0x4e24` 正好结束在 `0x4e56`——**没有未分析的代码空洞**。

### 1.2 函数总数

- **代码函数 46 个**（见第 5 节全表）。其中：
  - 驱动自身逻辑 35 个（`0x1c0..0x4490`）；
  - 由 EDK2 基础库内联/外提而来的辅助函数 11 个（`0x45bc..0x4e24`：`CopyMem`、`ZeroMem`、`AllocateZeroPool` 的分配桩、DevicePathLib  helper、`LookupUnicodeString2`、`AddUnicodeString2`、`AsciiStrnCmp` 类比较）。
- 无显式 thunk（没有 `jmp` 跳板）；但有大量**上游函数的代码被内联进调用者**，例如：
  - `NvmExpressDriverEntry` 与 `EfiLibInstallDriverBindingComponentName2` 内联进 `_ModuleEntryPoint (0x314)`；
  - `DiscoverAllNamespaces` 内联进 `NvmExpressDriverBindingStart`；
  - `UnregisterNvmeNamespace` 内联进 `NvmExpressDriverBindingStop`；
  - `NvmeDisableController` / `NvmeEnableController` / `ReadNvmeControllerCapabilities` / `Read/WriteNvmeControllerConfiguration` / `ReadNvmeControllerStatus` / `Read/WriteNvmeAdminQueueAttributes` / `Read/WriteNvmeAdminSubmissionQueueBaseAddress` / `Read/WriteNvmeAdminCompletionQueueBaseAddress` / `NvmeIdentifyController` / `NvmeCreateIoCompletionQueue` / `NvmeCreateIoSubmissionQueue` 全部内联进 `NvmeControllerInit (0x1728)`；
  - `NvmeRegisterShutdownNotification` / `NvmeUnregisterShutdownNotification` 内联进 Start / Stop；
  - `ReadSectors` / `WriteSectors` 内联进 `NvmeRead (0x2044)` / `NvmeWrite (0x21f8)`；
  - `AsyncReadSectors` / `AsyncWriteSectors` 内联进 `NvmeAsyncRead (0x24ac)` / `NvmeAsyncWrite (0x28e4)`；
  - `NvmeFlush` 内联进 `NvmeBlockIoFlushBlocks (0x2f6c)`；
  - `NvmeCreatePrpList` 内联进 `NvmExpressPassThru (0x3890)`；
  - `AbortAsyncPassThruTasks` 内联进 `NvmExpressPassThru` 的超时分支；
  - `InitializeDiskInfo` 内联进 `EnumerateNvmeDevNamespace (0x3dc)`。

这也解释了为什么函数数量看起来比上游 `.c` 文件里的函数少：不是功能缺失，而是 LTO/LTCG 全内联。

### 1.3 字符串（手动 ASCII + UTF-16LE 扫描结果）

整个镜像**只有 5 个有意义的字符串**，全部在 `.data`：

| 地址 | 编码 | 字节（十六进制） | 内容 | 用途 |
|---|---|---|---|---|
| `0x5020` | ASCII | `65 6e 67 00` | `"eng"` | `EFI_COMPONENT_NAME_PROTOCOL.SupportedLanguages`（0x4fd0 指向它） |
| `0x5024` | ASCII | `65 6e 00` | `"en"` | `EFI_COMPONENT_NAME2_PROTOCOL.SupportedLanguages`（0x4fb8 指向它；CN2 协议本身未安装，但该字符串仍被 `AddUnicodeString2` 使用） |
| `0x5028` | ASCII | `65 6e 67 3b 65 6e 00` | `"eng;en"` | Unicode string table 的语言键（Driver/Controller Name Table） |
| `0x5030` | UTF-16LE | `4e 00 56 00 4d 00 20 00 ...` | `L"NVM Express Driver"` | Driver 名称（`0x5000` 指向） |
| `0x5058` | UTF-16LE | `4e 00 56 00 4d 00 20 00 ...` | `L"NVM Express Controller"` | Controller/Namespace 名称（`0x4fe0` 指向） |

其余：
- `0x5018..0x501f` 为 0 填充；
- `0x5088` 为 Device Path End 节点 `7f ff 04 00`；
- `.data` 其余为 GUID、协议结构、指针表和 BSS 风格全局变量（`0x50b0`、`0x50b8`、`0x50c0`、`0x50c8` 在文件中为 0，运行时写入）。

**没有**：
- 任何 `DEBUG` 格式化字符串、文件名/行号（说明 `MDEPKG_NDEBUG` 且未链接 DebugLib 的字符串）——上游快照里的大量 `DEBUG ((EFI_D_INFO, ...))` 被完全剔除；
- 任何 `PrintLib`/`UnicodeSPrintAsciiFormat` 的格式串；
- 任何错误消息文本。
这使得该镜像非常小（20 KB），对 Option ROM/固件紧凑空间很友好。

### 1.4 GUID 常量完整表（.data 中实际 16 字节 + 解码）

UEFI GUID 的二进制布局为：`Data1` 小端 32 位、`Data2` 小端 16 位、`Data3` 小端 16 位、`Data4[8]` 按字节原序。下表的 16 进制字节即镜像中从地址开始的 16 字节，标准 GUID 字符串由脚本按该规则解码，并已逐个在 EDK2 头文件里核对。

| 地址 | 16 字节（hex） | 解码为标准 GUID | 对应 UEFI/EDK2 协议 | 在二进制中的用途 |
|---|---|---|---|---|
| `0x4e60` | `a1 31 1b 5b 62 95 d2 11 8e 3f 00 a0 c9 69 72 3b` | `5b1b31a1-9562-11d2-8e3f-00a0c969723b` | `EFI_LOADED_IMAGE_PROTOCOL_GUID` | `_ModuleEntryPoint` 用 `HandleProtocol` 取 `LoadedImage`，写 `LoadedImage->Unload (offset 0x58) = 0x1c0` |
| `0x4e70` | `7f a6 32 d4 dc 14 4b 48 b3 bb 3f 02 91 84 93 27` | `d432a67f-14dc-484b-b3bb-3f0291849327` | `EFI_DISK_INFO_PROTOCOL_GUID` | Enumerate 安装 child `DiskInfo`；Unload/失败回滚时卸载 |
| `0x4e80` | `61 87 19 5c a8 16 69 4e 97 2c 89 d6 79 54 f8 1d` | `5c198761-16a8-4e69-972c-89d67954f81d` | `EFI_DRIVER_SUPPORTED_EFI_VERSION_PROTOCOL_GUID` | Entry 在 ImageHandle 上安装 `0x4f70`；Unload 卸载 |
| `0x4e90` | `ff 5c 7a 6a d9 e8 70 4f ba da 75 ab 30 25 ce 14` | `6a7a5cff-e8d9-4f70-bada-75ab3025ce14` | `EFI_COMPONENT_NAME2_PROTOCOL_GUID` | 仅 Unload 时尝试 `HandleProtocol` + `UninstallProtocolInterface`（因为启动时没装，通常找不到）；`0x4fa8` 结构体本身是死数据 |
| `0x4ea0` | `72 24 7b a7 82 e2 9f 4e a2 45 c2 c0 e2 7b bc c1` | `a77b2472-e282-4e9f-a245-c2c0e27bbcc1` | `EFI_BLOCK_IO2_PROTOCOL_GUID` | Enumerate 安装 child `BlockIo2`；Unload child 时卸载 |
| `0x4eb0` | `12 83 c7 52 dc 8e 33 42 98 f2 1a 1a a5 e3 88 a5` | `52c78312-8edc-4233-98f2-1a1aa5e388a5` | `EFI_NVM_EXPRESS_PASS_THRU_PROTOCOL_GUID`（UEFI 2.5） | Start 在 ControllerHandle 安装 `Private->Passthru`；Stop/Unload/Reset 回调/ComponentName 用；`Supported` 的 child 路径间接使用 |
| `0x4ec0` | `91 6e 57 09 3f 6d d2 11 8e 39 00 a0 c9 69 72 3b` | `09576e91-6d3f-11d2-8e39-00a0c969723b` | `EFI_DEVICE_PATH_PROTOCOL_GUID` | Supported/Start 打开父设备路径；Enumerate 安装 child DevicePath；AppendDevicePathNode 等 |
| `0x4ed0` | `00 b2 f5 4c b8 68 a5 4c 9e ec b2 3e 3f 50 02 9a` | `4cf5b200-68b8-4ca5-9eec-b23e3f50029a` | `EFI_PCI_IO_PROTOCOL_GUID` | Supported 打开并读 PCI class；Start 打开；ResetNotification 回调枚举；ComponentName 检查 managed device |
| `0x4ee0` | `e0 4a a3 9d f9 ea bf 4b 8e c3 fd 60 22 6c 44 be` | `9da34ae0-eaf9-4bbf-8ec3-fd60226c44be` | `EFI_RESET_NOTIFICATION_PROTOCOL_GUID`（UEFI 2.7） | Start 在第一个控制器时 `LocateProtocol` 并 `RegisterResetNotify(0x1e64)`；Stop 归零时 `UnregisterResetNotify` |
| `0x4ef0` | `ab 31 a0 18 43 b4 1a 4d a5 c0 0c 09 26 1e 9f 71` | `18a031ab-b443-4d1a-a5c0-0c09261e9f71` | `EFI_DRIVER_BINDING_PROTOCOL_GUID` | Entry 安装 `0x4f30`；Unload 卸载 |
| `0x4f00` | `6d 0b 8b c8 fc 0d a7 49 9c b4 49 07 4b 4c 3a 78` | `c88b0b6d-0dfc-49a7-9cb4-49074b4c3a78` | `EFI_STORAGE_SECURITY_COMMAND_PROTOCOL_GUID` | 若 Identify Controller 的 `Oacs & 1`，Enumerate 在 child 上安装 `Device->StorageSecurity`；Stop/Unload 卸载 |
| `0x4f10` | `2c 77 7a 10 e1 d5 d4 11 9a 46 00 90 27 3f c1 4d` | `107a772c-d5e1-11d4-9a46-0090273fc14d` | `EFI_COMPONENT_NAME_PROTOCOL_GUID` | Entry 安装 `0x4fc0`（`gNvmExpressComponentName`）；Unload 卸载 |
| `0x4f20` | `21 5b 4e 96 59 64 d2 11 8e 39 00 a0 c9 69 72 3b` | `964e5b21-6459-11d2-8e39-00a0c969723b` | `EFI_BLOCK_IO_PROTOCOL_GUID` | Enumerate 安装 child `BlockIo`；Stop/ComponentName 打开/卸载 |
| `0x4f78` | `80 46 b1 3a 3f 5d 4d 4a bc dc cc 38 00 18 c7 f7` | `3ab14680-5d3f-4a4d-bcdc-cc380018c7f7` | `EFI_DISK_INFO_NVME_INTERFACE_GUID` | DiskInfo 结构体 `Interface` 字段（不是协议 GUID，是接口类型标识） |

> 特别提醒：候选列表里常被误认的几个：
> - `d432a67f-14dc-484b-b3bb-3f0291849327` 是 **DiskInfo** 协议 GUID，不是 DriverBinding；
> - `5c198761-16a8-4e69-972c-89d67954f81d` 是 **DriverSupportedEfiVersion**，不是 PassThru；
> - `52c78312-8edc-4233-98f2-1a1aa5e388a5` 才是 **NVM Express Pass Thru**（UEFI 2.5）；
> - `18a031ab-b443-4d1a-a5c0-0c09261e9f71` 才是 **DriverBinding**；
> - `3ab14680-5d3f-4a4d-bcdc-cc380018c7f7` 是 DiskInfo 的 **NVMe interface 子类型 GUID**，不是独立协议。

### 1.5 `.data` 中的静态协议实例与全局变量

`.data` 从 `0x4e60` 到 `0x50d0`（VSZ `0x270`），布局可完全还原：

| 地址 | 大小 | 符号（推断） | 内容/说明 |
|---|---|---|---|
| `0x4e60..0x4f2f` | 0xd0 | 13 个协议 GUID | 见 1.4 表（按上面顺序排列） |
| `0x4f30` | 0x28 | `gNvmExpressDriverBinding` (`EFI_DRIVER_BINDING_PROTOCOL`) | `Supported = 0xc9c`；`Start = 0xdf8`；`Stop = 0x1230`；`Version = 0x10`；`ImageHandle`(0x4f50) 与 `DriverBindingHandle`(0x4f58) 运行时在 Entry 写入 |
| `0x4f60` | 0x0c | `gNvmExpressPassThruMode` (`EFI_NVM_EXPRESS_PASS_THRU_MODE`) | `Attributes = 0x0000000F`（`PHYSICAL(1) \| LOGICAL(2) \| NONBLOCKIO(4) \| CMD_SET_NVM(8)`）；`IoAlign = 8`；`NvmeVersion = 0x00010100`（NVMe 1.1） |
| `0x4f70` | 0x08 | `gNvmExpressDriverSupportedEfiVersion` | `Length = 8`（0x4f70）；`FirmwareVersion`（0x4f74）在 Entry 写入 `0x00020028`（UEFI 2.40） |
| `0x4f78` | 0x30 | `gNvmExpressDiskInfoTemplate` (`EFI_DISK_INFO_PROTOCOL`) | `Interface @0x4f78` = `3ab14680-...`；`Inquiry @0x4f88` = `0x3648`；`Identify @0x4f90` = `0x3654`；`SenseData @0x4f98` = `0x3648`；`WhichIde @0x4fa0` = `0x36a0`。Enumerate 时整块 CopyMem 到 `Device->DiskInfo (Device+0xc8)` |
| `0x4fa8` | 0x18 | `gNvmExpressComponentName2` (`EFI_COMPONENT_NAME2_PROTOCOL`) | `GetDriverName = 0x36ac`；`GetControllerName = 0x36e0`；`SupportedLanguages = 0x5024`（`"en"`）。**整个镜像没有代码引用 `0x4fa8`，从未安装**（文件里还留着结构体，属于 `PcdComponentName2Disable = TRUE` 编译结果的典型特征；其 SupportedLanguages 指针 `0x4fb8` 仍被 AddUnicodeString2 引用） |
| `0x4fc0` | 0x18 | `gNvmExpressComponentName` (`EFI_COMPONENT_NAME_PROTOCOL`) | `GetDriverName = 0x36ac`；`GetControllerName = 0x36e0`；`SupportedLanguages = 0x5020`（`"eng"`）。Entry 安装，`0x36b0`/`0x3858` 用它判断 “This 是否为 ComponentName” |
| `0x4fd8` | 0x10 | `mNvmExpressControllerNameTable` | `{ 0x5028 "eng;en", 0x5058 L"NVM Express Controller" }`；末尾 `0x4fe8`、`0x4ff0` 为 NULL 终止 |
| `0x4ff8` | 0x10 | `mNvmExpressDriverNameTable` | `{ 0x5028 "eng;en", 0x5030 L"NVM Express Driver" }`；`0x5008`、`0x5010` 为 NULL 终止（`0x5008` 还在 .reloc 表里有一个值为 0 的项） |
| `0x5018..0x5087` | 0x70 | 字符串区 | 见 1.3 |
| `0x5088` | 0x04 | Device Path End 节点 | `7f ff 04 00`；`AppendDevicePathNode (0x49d4)` 用它拼 End Node |
| `0x508c..0x50af` | 0x24 | 0 填充 | 对齐/保留 |
| `0x50b0` | 0x08 | `mNvmeControllerNumber`（`UINTN`） | Start 成功安装 PassThru 后 `++`；Stop 销毁控制器时 `--`；用于只在 0→1 时注册、1→0 时注销 ResetNotification |
| `0x50b8` | 0x08 | `gST`（`EFI_SYSTEM_TABLE *`） | `_ModuleEntryPoint` 从 `SystemTable` 参数保存（自身未使用，但 UefiBootServicesTableLib 构造的全局）；仅被写入 |
| `0x50c0` | 0x08 | `gBS`（`EFI_BOOT_SERVICES *`） | 从 `SystemTable->BootServices`（offset 0x60）保存；全驱动所有 Boot Services 调用均通过它 |
| `0x50c8` | 0x08 | `gImageHandle` | `_ModuleEntryPoint` 保存 ImageHandle；ResetNotification 回调里用来匹配 `OpenProtocolInformation.AgentHandle`；Unload 里也用（作为 AgentHandle 参数） |

`.reloc` 攻击面/意义：19 个 `DIR64` 项分别对应：
`0x4f30, 0x4f38, 0x4f40`（DriverBinding 3 个函数指针），`0x4f88, 0x4f90, 0x4f98, 0x4fa0`（DiskInfo 4 个函数指针），`0x4fa8, 0x4fb0, 0x4fb8`（CN2 3 个字段），`0x4fc0, 0x4fc8, 0x4fd0`（CN 3 个字段），`0x4fd8, 0x4fe0`（Controller name table 两个指针），`0x4ff8, 0x5000`（Driver name table 两个指针），`0x5008`（name table 的 NULL 项）。
这说明：**代码里所有对函数/协议/表/字符串的引用都是相对 RIP 的，真正需要重定位的只有这些 64 位指针数据**；`.text` 自身没有绝对地址，非常适合被 EFI 加载器搬移。

---

## 2. 入口点与 UEFI Driver Model

### 2.1 `_ModuleEntryPoint` @ `0x314`（长度至下一函数 0xc8，含填充）

参数：`RCX = ImageHandle`，`RDX = SystemTable`（EFIAPI x64）。

伪代码（来自 `0x314..0x3d8` 反汇编）：

```c
EFI_STATUS EFIAPI _ModuleEntryPoint (EFI_HANDLE ImageHandle, EFI_SYSTEM_TABLE *SystemTable)
{
    EFI_LOADED_IMAGE_PROTOCOL *LoadedImage;

    // 1) UefiBootServicesTableLib 构造器（被内联）：
    gST         = SystemTable;                     // [0x50b8] = rdx
    gImageHandle = ImageHandle;                    // [0x50c8] = rcx
    gBS         = SystemTable->BootServices;       // [0x50c0] = [rdx + 0x60]

    // 2) 取 LoadedImage，挂 Unload 钩子
    gBS->HandleProtocol (ImageHandle, &gEfiLoadedImageProtocolGuid /*0x4e60*/,
                         (VOID **)&LoadedImage);   // gBS vtable +0x98
    LoadedImage->Unload = NvmExpressUnload;        // [LoadedImage + 0x58] = 0x1c0

    // 3) NvmExpressDriverEntry + EfiLibInstallDriverBindingComponentName2 内联：
    gNvmExpressDriverBinding.ImageHandle         = ImageHandle; // [0x4f50]
    gNvmExpressDriverBinding.DriverBindingHandle = ImageHandle; // [0x4f58]
    gBS->InstallMultipleProtocolInterfaces (       // gBS +0x148
        &gNvmExpressDriverBinding.DriverBindingHandle, // RCX = &0x4f58
        &gEfiDriverBindingProtocolGuid,                // 0x4ef0
        &gNvmExpressDriverBinding,                     // 0x4f30
        &gEfiComponentNameProtocolGuid,                // 0x4f10
        &gNvmExpressComponentName,                     // 0x4fc0
        NULL);
    // 注意：这里没有传 ComponentName2！等价于 UefiLib 在
    // PcdComponentNameDisable=FALSE, PcdComponentName2Disable=TRUE 时的分支：
    //   只装 DriverBinding + ComponentName

    // 4) 安装 DriverSupportedEfiVersion（UEFI 2.40）
    gNvmExpressDriverSupportedEfiVersion.FirmwareVersion = 0x00020028; // [0x4f74]
    gBS->InstallMultipleProtocolInterfaces (
        &ImageHandle,                                  // 局部变量（rsp+0x48）
        &gEfiDriverSupportedEfiVersionProtocolGuid,    // 0x4e80
        &gNvmExpressDriverSupportedEfiVersion,         // 0x4f70
        NULL);
    return Status; // 实际返回最后一次 InstallMultipleProtocolInterfaces 的结果
}
```

细节与教学要点：

- **为什么 `InstallMultipleProtocolInterfaces(&DriverBindingHandle, ...)` 的第一个参数是 `0x4f58`？** 因为 `EFI_DRIVER_BINDING_PROTOCOL` 的最后一个字段 `DriverBindingHandle` 就是 “本驱动绑定实例所在的 handle”。UEFI 允许 `InstallMultipleProtocolInterfaces` 接收一个初始为 `NULL` 的 `EFI_HANDLE*` 来自动创建新 handle；这里传的是已设置成 `ImageHandle` 的 `&gNvmExpressDriverBinding.DriverBindingHandle`，于是这些协议都被安装到 `ImageHandle` 上。
- **`ImageHandle` 与 `DriverBindingHandle` 相同**：这是 EDK2 驱动的常规做法（通过 `EfiLibInstallDriverBindingComponentName2` 的 `DriverBindingHandle = ImageHandle` 参数）。后续 `OpenProtocol/CloseProtocol` 的 `AgentHandle` 一律使用 `This->DriverBindingHandle`，在 ResetNotification 回调中则与 `gImageHandle` 比较。
- **`HandleProtocol(ImageHandle, LoadedImage)` 得到 `LoadedImage->Unload`**：这样固件（或 shell 的 `unload` 命令）卸载驱动时调用 `0x1c0`；反过来也说明该驱动有完整的卸载路径。
- **`DriverSupportedEfiVersion` 的 `Length` 字段** 在静态数据里是 8；`FirmwareVersion` 在 Entry 里才写 `0x00020028`。`0x00020028` 对应 EDK2 宏 `EFI_2_40_SYSTEM_TABLE_REVISION`：高 16 位 `0x0002` 为主版本 2，低 16 位 `0x0028`（十进制 40）为次版本，即 UEFI 2.40。这是常见的“告诉平台此驱动按 UEFI 2.4 接口编译”的写法。
- **为什么没有 `gBS->InstallProtocolInterface` 装 ComponentName2？** 见 1.5 与 2.7：`0x4fa8` 从未被引用；但 Unload 仍然会尝试 `HandleProtocol` + `UninstallProtocolInterface` 卸载 CN2——这在上游 `NvmExpressUnload` 里本来就是“逐个尝试卸载 CN/CN2”的容错写法，即使 CN2 没装也无害。
- **没有使用 `gST->RuntimeServices`**；入口只使用了 `gST->BootServices` 与 `SystemTable` 本身。

### 2.2 `NvmExpressUnload` @ `0x1c0`（长度至 `0x314` 为 0x154，含填充；实际函数体到 `0x312`）

直接对应上游 `NvmExpressUnload` + 可选卸载逻辑：

```c
EFI_STATUS EFIAPI NvmExpressUnload (EFI_HANDLE ImageHandle)
{
    EFI_HANDLE *Handles = NULL;
    UINTN       HandleCount = 0;
    EFI_COMPONENT_NAME_PROTOCOL  *ComponentName;
    EFI_COMPONENT_NAME2_PROTOCOL *ComponentName2;
    EFI_STATUS Status;

    // 1) 找出所有装了 NvmExpressPassThru 的控制器 handle
    Status = gBS->LocateHandleBuffer (
                     ByProtocol,                              // 2
                     &gEfiNvmExpressPassThruProtocolGuid,     // 0x4eb0
                     NULL,
                     &HandleCount,
                     &Handles);                               // gBS +0x138
    if (!EFI_ERROR (Status)) {
        for (i = 0; i < HandleCount; i++) {
            // 以 ImageHandle 为 Agent，断开所有子设备
            Status = gBS->DisconnectController (Handles[i], ImageHandle, NULL); // gBS +0x110
            if (EFI_ERROR (Status)) goto EXIT;
        }
    }

    // 2) 卸载 Entry 安装的 DriverBinding + DriverSupportedEfiVersion
    Status = gBS->UninstallMultipleProtocolInterfaces (
                 ImageHandle,
                 &gEfiDriverBindingProtocolGuid,               // 0x4ef0
                 &gNvmExpressDriverBinding,                    // 0x4f30
                 &gEfiDriverSupportedEfiVersionProtocolGuid,   // 0x4e80
                 &gNvmExpressDriverSupportedEfiVersion,        // 0x4f70
                 NULL);                                       // gBS +0x150
    if (EFI_ERROR (Status)) goto EXIT;

    // 3) 逐个尝试卸载 ComponentName（以及可能存在的 ComponentName2）
    if (!EFI_ERROR (gBS->HandleProtocol (ImageHandle, &gEfiComponentNameProtocolGuid /*0x4f10*/,
                                         (VOID **)&ComponentName))) {
        gBS->UninstallProtocolInterface (ImageHandle, &gEfiComponentNameProtocolGuid, ComponentName); // +0x90
    }
    if (!EFI_ERROR (gBS->HandleProtocol (ImageHandle, &gEfiComponentName2ProtocolGuid /*0x4e90*/,
                                         (VOID **)&ComponentName2))) {
        gBS->UninstallProtocolInterface (ImageHandle, &gEfiComponentName2ProtocolGuid, ComponentName2);
    }
    Status = EFI_SUCCESS;

EXIT:
    if (Handles != NULL) gBS->FreePool (Handles);
    return Status;
}
```

- 注意：Unload 在**所有** PassThru handle 上调用 `DisconnectController(Controller, ImageHandle, NULL)`，这会触发驱动自己的 `Stop`（`0x1230`），从而卸载所有 child（BlockIo/BlockIo2/DiskInfo/StorageSecurity/DevicePath）、关闭定时器、释放 DMA 缓冲和私有结构。因此 `Stop` 的清理逻辑不仅用于正常热拔/断开，也是 Unload 的主要工作路径。
- 如果没有找到任何 PassThru handle（未 Start 过或已被拆掉），`LocateHandleBuffer` 失败会跳过 Disconnect，仍继续卸载 Entry 装的协议。
- 任何 `DisconnectController` 失败会立即返回该错误，不再继续卸载；`UninstallMultipleProtocolInterfaces` 失败同理。

### 2.3 `EFI_DRIVER_BINDING_PROTOCOL` @ `0x4f30`

| 字段 | 偏移 | 值 | 地址 |
|---|---|---|---|
| Supported | +0x00 | `0xc9c` | `0x4f30` |
| Start | +0x08 | `0xdf8` | `0x4f38` |
| Stop | +0x10 | `0x1230` | `0x4f40` |
| Version | +0x18 | `0x00000010`（UEFI 2.0 Driver Binding 版本号，固定为 0x10） | `0x4f48` |
| ImageHandle | +0x20 | 运行时写入 `ImageHandle` | `0x4f50` |
| DriverBindingHandle | +0x28 | 运行时写入 `ImageHandle` | `0x4f58` |

### 2.4 `NvmExpressDriverBindingSupported` @ `0xc9c`

u64 参数：`RCX = This`，`RDX = ControllerHandle`，`R8 = RemainingDevicePath`。反汇编要点：

```c
EFI_STATUS EFIAPI NvmExpressDriverBindingSupported (
    EFI_DRIVER_BINDING_PROTOCOL *This,
    EFI_HANDLE ControllerHandle,
    EFI_DEVICE_PATH_PROTOCOL *RemainingDevicePath)
{
    // 1) 如果指定了 RemainingDevicePath，它必须是：
    //    - End 节点（Type=0x7f, SubType=0xff），或
    //    - NVMe Namespace 节点：Type=3 (MESSAGING_DEVICE_PATH), SubType=0x17,
    //      Length=16 (sizeof NVME_NAMESPACE_DEVICE_PATH)
    if (RemainingDevicePath != NULL) {
        if (!(RemainingDevicePath->Type == 0x7f && RemainingDevicePath->SubType == 0xff)) {
            if (!(RemainingDevicePath->Type == 3 &&
                  RemainingDevicePath->SubType == 0x17 &&
                  *(UINT16 *)((UINT8 *)RemainingDevicePath + 2) == 0x10))
                return EFI_UNSUPPORTED; // 0x8000000000000003
        }
    }

    // 2) Open DevicePath BY_DRIVER (attr=0x10)
    Status = gBS->OpenProtocol (ControllerHandle, &gEfiDevicePathProtocolGuid /*0x4ec0*/,
                                &ParentDevicePath, This->DriverBindingHandle,
                                ControllerHandle, EFI_OPEN_PROTOCOL_BY_DRIVER /*0x10*/);
    if (Status == EFI_ALREADY_STARTED) return EFI_SUCCESS; // 0x8000000000000014 → 直接成功
    if (EFI_ERROR (Status)) return Status;
    gBS->CloseProtocol (ControllerHandle, &gEfiDevicePathProtocolGuid,
                        This->DriverBindingHandle, ControllerHandle);

    // 3) Open PciIo BY_DRIVER
    Status = gBS->OpenProtocol (ControllerHandle, &gEfiPciIoProtocolGuid /*0x4ed0*/,
                                &PciIo, This->DriverBindingHandle,
                                ControllerHandle, EFI_OPEN_PROTOCOL_BY_DRIVER);
    if (Status == EFI_ALREADY_STARTED) return EFI_SUCCESS;
    if (EFI_ERROR (Status)) return Status;

    // 4) 读 PCI Configuration Space 的 3 个 class code 字节
    //    PciIo vtable +0x30 = Pci.Read
    Status = PciIo->Pci.Read (PciIo,
                              EfiPciIoWidthUint8 /*0*/,
                              PCI_CLASSCODE_OFFSET /*9*/,
                              sizeof(ClassCode) /*3*/,
                              ClassCode);
    if (EFI_ERROR (Status)) goto Done;

    // ClassCode[0] = 0x09 Programming Interface
    // ClassCode[1] = 0x0A Sub Class
    // ClassCode[2] = 0x0B Base Class
    if (ClassCode[0] != 0x02 ||   // PCI_IF_NVMHCI
        ClassCode[1] != 0x08 ||   // PCI_CLASS_MASS_STORAGE_NVM
        ClassCode[2] != 0x01) {   // PCI_CLASS_MASS_STORAGE
        Status = EFI_UNSUPPORTED;
    }
Done:
    gBS->CloseProtocol (ControllerHandle, &gEfiPciIoProtocolGuid,
                        This->DriverBindingHandle, ControllerHandle);
    return Status;
}
```

关键结论：

- **没有 vendor ID / device ID 白名单，也没有平台 quirk**。它只按 PCI Base Class `0x01`（Mass Storage）、Sub Class `0x08`（Non-Volatile Memory）、Prog IF `0x02`（NVMHCI）识别 NVMe 控制器。任何符合这三字节的 PCI 设备都会被绑定。
- 打开 DevicePath 时若得到 `EFI_ALREADY_STARTED`（说明本驱动的另一个实例或同一实例已打开），直接返回 `EFI_SUCCESS`——这是 EDK2 驱动的标准写法，避免 `Supported()` 干扰已打开的状态。
- 如果 `PciIo->Pci.Read` 失败，直接 `goto Done` 关闭 PciIo 并返回该错误；如果 class code 不匹配，返回 `EFI_UNSUPPORTED`。
- `RemainingDevicePath` 只用于 bus 驱动的 child 过滤：本驱动是 bus driver（controller handle 上创建 namespace child），所以支持两种 RemainingDevicePath：End 节点（表示“不限定/枚举全部”）或一个合法的 NVMe Namespace 节点（表示只创建这个 child）。`Start` 中对应逻辑见 2.5/3.2。

### 2.5 `NvmExpressDriverBindingStart` @ `0xdf8`

`RCX = This`，`RDX = ControllerHandle`，`R8 = RemainingDevicePath`。

这是整个驱动的主初始化流程。按二进制执行顺序整理为伪代码：

```c
EFI_STATUS EFIAPI NvmExpressDriverBindingStart (
    EFI_DRIVER_BINDING_PROTOCOL *This,
    EFI_HANDLE ControllerHandle,
    EFI_DEVICE_PATH_PROTOCOL *RemainingDevicePath)
{
    EFI_STATUS Status;
    EFI_DEVICE_PATH_PROTOCOL *ParentDevicePath = NULL;
    EFI_PCI_IO_PROTOCOL *PciIo = NULL;
    EFI_NVM_EXPRESS_PASS_THRU_PROTOCOL *PassThru = NULL;
    NVME_CONTROLLER_PRIVATE_DATA *Private = NULL;
    UINT32 NamespaceId;

    // 1) 打开父设备路径（BY_DRIVER）
    Status = gBS->OpenProtocol (ControllerHandle, &gEfiDevicePathProtocolGuid,
                 (VOID **)&ParentDevicePath, This->DriverBindingHandle,
                 ControllerHandle, EFI_OPEN_PROTOCOL_BY_DRIVER);
    if (EFI_ERROR (Status) && Status != EFI_ALREADY_STARTED) {
        return Status; // 打开失败直接返回（这里尚未打开任何协议，无泄漏）
    }

    // 2) 打开 PciIo（BY_DRIVER）
    Status = gBS->OpenProtocol (ControllerHandle, &gEfiPciIoProtocolGuid,
                 (VOID **)&PciIo, This->DriverBindingHandle,
                 ControllerHandle, EFI_OPEN_PROTOCOL_BY_DRIVER);
    if (EFI_ERROR (Status)) {
        if (Status == EFI_ALREADY_STARTED) {
            // 说明同一控制器已被另一个实例 Start，复用已有 Private：
            Status = gBS->OpenProtocol (ControllerHandle,
                         &gEfiNvmExpressPassThruProtocolGuid, (VOID **)&PassThru,
                         This->DriverBindingHandle, ControllerHandle,
                         EFI_OPEN_PROTOCOL_GET_PROTOCOL /*2*/);
            if (EFI_ERROR (Status)) goto Cleanup;
            Private = NVME_CONTROLLER_PRIVATE_DATA_FROM_PASS_THRU (PassThru); // PassThru - 0x48
            goto Enumerate; // 复用已有控制器，仅做 namespace 枚举
        }
        return Status; // 非 ALREADY_STARTED 的直接错误返回（上面提到的 DevicePath 泄漏点）
    }

    // 3) 为控制器私有数据分配内存（0x148 字节，AllocateZeroPool）
    Private = AllocateZeroPool (sizeof(NVME_CONTROLLER_PRIVATE_DATA)); // 0x148
    if (Private == NULL) { Status = EFI_OUT_OF_RESOURCES; goto Cleanup; }

    // 4) 分配 6 页 DMA 公共缓冲（24 KB）并映射为 CommonBuffer
    Status = PciIo->AllocateBuffer (PciIo,
                 EfiAllocateAnyPages /*0*/,
                 EfiBootServicesData /*4*/,
                 6,                         // Pages = 6 (0x6000 字节)
                 (VOID **)&Private->Buffer, // +0x78
                 NULL);                     // PhysicalAddress optional
    if (EFI_ERROR (Status)) goto Cleanup;

    MapLength = 0x6000;
    Status = PciIo->Map (PciIo,
                 EfiPciIoOperationBusMasterCommonBuffer /*2*/,
                 Private->Buffer,
                 &MapLength,                // in: 0x6000; out: 实际映射长度
                 &Private->BufferPciAddr,   // +0x80，设备可见地址
                 &Private->Mapping);        // +0x118
    if (EFI_ERROR (Status)) goto Cleanup;
    if (MapLength != 0x6000) { Status = EFI_OUT_OF_RESOURCES; goto Cleanup; }

    // 5) 填充控制器私有数据
    Private->Signature           = SIGNATURE_32('N','V','M','E'); // 'NVME' = 0x454d564e
    Private->ControllerHandle    = ControllerHandle;              // +0x08
    Private->ImageHandle         = This->DriverBindingHandle;     // +0x10 （= 0x4f58 的值；实际等于 ImageHandle）
    Private->DriverBindingHandle = This->DriverBindingHandle;     // +0x18
    Private->PciIo               = PciIo;                         // +0x20
    Private->ParentDevicePath    = ParentDevicePath;              // +0x30
    CopyMem (&Private->PassThruMode, &gNvmExpressPassThruMode /*0x4f60*/,
             sizeof(EFI_NVM_EXPRESS_PASS_THRU_MODE));             // +0x38 .. +0x43
    Private->Passthru.Mode              = &Private->PassThruMode; // +0x48
    Private->Passthru.PassThru          = NvmExpressPassThru;     // +0x50 = 0x3890
    Private->Passthru.GetNextNamespace  = NvmExpressGetNextNamespace; // +0x58 = 0x4334
    Private->Passthru.BuildDevicePath   = NvmExpressBuildDevicePath;  // +0x60 = 0x4490
    Private->Passthru.GetNamespace      = NvmExpressGetNamespace;     // +0x68 = 0x4430
    InitializeListHead (&Private->AsyncPassThruQueue);           // +0x128
    InitializeListHead (&Private->UnsubmittedSubtasks);          // +0x138

    // 6) 控制器硬件初始化（占 0x1728 的全部逻辑，见 3.1）
    Status = NvmeControllerInit (Private);
    if (EFI_ERROR (Status)) goto Cleanup;

    // 7) 创建 1ms 周期定时器，用于推进异步命令
    Status = gBS->CreateEvent (
                 EVT_TIMER | EVT_NOTIFY_SIGNAL /*0x80000200*/,
                 TPL_NOTIFY /*0x10*/,
                 ProcessAsyncTaskList,   // 0x930
                 Private,
                 &Private->TimerEvent);  // +0x120
    if (EFI_ERROR (Status)) goto Cleanup;

    Status = gBS->SetTimer (Private->TimerEvent, TimerPeriodic /*1*/,
                            EFI_TIMER_PERIOD_MILLISECONDS(1) /*0x2710*/);
    if (EFI_ERROR (Status)) goto Cleanup;

    // 8) 安装 NVM Express Pass Thru 协议到 ControllerHandle
    Status = gBS->InstallMultipleProtocolInterfaces (
                 &ControllerHandle,
                 &gEfiNvmExpressPassThruProtocolGuid,  // 0x4eb0
                 &Private->Passthru,                   // &Private->0x48
                 NULL);
    if (EFI_ERROR (Status)) goto Cleanup;

    // 9) 引用计数 + ResetNotification 注册
    if (++mNvmeControllerNumber /*0x50b0*/ == 1) {
        Status = gBS->LocateProtocol (&gEfiResetNotificationProtocolGuid /*0x4ee0*/,
                                      NULL, (VOID **)&ResetNotify);
        if (!EFI_ERROR (Status)) {
            ResetNotify->RegisterResetNotify (ResetNotify, NvmeShutdownAllControllers /*0x1e64*/);
            // RegisterResetNotify 是 ResetNotification vtable +0x0
        }
    }

    // 10) namespace 枚举（DiscoverAllNamespaces + DiscoverAllNamespaces 的 inline）
Enumerate:
    if (RemainingDevicePath == NULL) {
        NamespaceId = 0xFFFFFFFF;
        do {
            Status = Private->Passthru.GetNextNamespace (&Private->Passthru, &NamespaceId);
            if (EFI_ERROR (Status)) break;
            // 注意：忽略 EnumerateNvmeDevNamespace 的返回值，继续下一个
            EnumerateNvmeDevNamespace (Private, NamespaceId);
        } while (TRUE);
        Status = EFI_SUCCESS;
    } else if (!(RemainingDevicePath->Type == 0x7f && RemainingDevicePath->SubType == 0xff)) {
        Status = Private->Passthru.GetNamespace (&Private->Passthru,
                                                 RemainingDevicePath, &NamespaceId);
        if (!EFI_ERROR (Status)) {
            EnumerateNvmeDevNamespace (Private, NamespaceId);
        }
    }
    return EFI_SUCCESS;

Cleanup:
    // 逆序清理（与上游 Start 的 Exit 标签一致）：
    if (Private != NULL) {
        if (Private->Mapping != NULL) PciIo->Unmap (PciIo, Private->Mapping);       // +0x50
        if (Private->Buffer  != NULL) PciIo->FreeBuffer (PciIo, 6, Private->Buffer); // +0x60
        if (Private->ControllerData != NULL) gBS->FreePool (Private->ControllerData); // +0x48
        if (Private->TimerEvent != NULL) gBS->CloseEvent (Private->TimerEvent);      // +0x70
        gBS->FreePool (Private);                                                     // +0x48
    }
    // 关闭 PciIo 与 DevicePath（上游同版本也是无条件关闭；正常路径下二者都由本次 Start 打开。
    // 边界情况：若 PciIo 返回 ALREADY_STARTED 后又因 PassThru GET_PROTOCOL 失败跳到 Cleanup，
    // 这里会关闭并非本次打开的引用——属于上游遗留的不平衡处理，常规热插拔/绑定流程不会触发）
    gBS->CloseProtocol (ControllerHandle, &gEfiPciIoProtocolGuid,
                        This->DriverBindingHandle, ControllerHandle);
    gBS->CloseProtocol (ControllerHandle, &gEfiDevicePathProtocolGuid,
                        This->DriverBindingHandle, ControllerHandle);
    return Status;
}
```

对理解这段代码很关键的几个“二进制事实”：

1. **打开顺序**：先 `DevicePath`，后 `PciIo`。如果 `PciIo` 的 `OpenProtocol` 返回的不是 `ALREADY_STARTED` 而是其它错误，代码在 `0xe9e` 直接跳到 epilogue 返回，**不会关闭前面已打开的 DevicePath**——这是内存/协议引用泄漏的小 bug（上游同版本也存在类似写法；见第 6 节）。
2. **`ALREADY_STARTED` 复用路径**（`0xe9b..0xed7` → `0x11c5`）：尝试以 `GET_PROTOCOL`（不是 `BY_DRIVER`）打开 `NvmExpressPassThru`，从接口指针减 `0x48`（`EFI_NVM_EXPRESS_PASS_THRU_PROTOCOL` 在 `NVME_CONTROLLER_PRIVATE_DATA` 内的偏移）得到 `Private`，然后跳到 `Enumerate` —— 不再重复分配/初始化控制器，也不再注册 ResetNotification（引用计数不变）。这种场景通常是同一控制器 handle 被 `ConnectController` 多次调用 Start（例如针对同一个 RemainingDevicePath 再次 Start）。
3. **`Private->ImageHandle` 与 `Private->DriverBindingHandle` 都取自 `This->DriverBindingHandle`**（即 `0x4f58` 的值，等于 `ImageHandle`）。二进制里两条 `mov rax,[r14+0x28]` 写 `+0x10` 和 `+0x18`，不是 `This->ImageHandle`。
4. **`PassThruMode` 是复制模板**（`0x4f60` → `Private+0x38`），不是直接指向全局模板；所以每个控制器有自己的一份（虽然值相同）。`Also` `Private->Passthru.Mode` 指向 `Private+0x38`。`IoAlign = 8` 意味着 BlockIo/PassThru 对调用者缓冲区做 8 字节对齐检查；`Attributes = 0x0F` 表示同时宣称 Physical、Logical、NonBlockIO、NVM command set；`NvmeVersion = 0x00010100` 表示 NVMe 1.1。
5. **6 页缓冲的划分**（在 `NvmeControllerInit` 里完成，见 3.1）是理解队列的钥匙：
   - 第 1 页：Admin Submission Queue (ASQ)
   - 第 2 页：Admin Completion Queue (ACQ)
   - 第 3 页：I/O Submission Queue #1（同步 I/O）
   - 第 4 页：I/O Completion Queue #1（同步 I/O）
   - 第 5 页：I/O Submission Queue #2（异步 I/O）
   - 第 6 页：I/O Completion Queue #2（异步 I/O）
   之所以用 `EfiPciIoOperationBusMasterCommonBuffer` 一起映射 24 KB：这样 CPU 虚拟地址（`Buffer`）和总线地址（`BufferPciAddr`）都已知，且每个 4 KB 页自然对齐，满足 NVMe 队列基址必须 4 KB 对齐（`ASQ/ACQ` 低 12 位被硬件忽略/要求为 0，代码用 `& ~0xFFF`）以及 Create I/O Queue 命令要求队列物理地址页对齐。
6. **定时器**：`EVT_TIMER | EVT_NOTIFY_SIGNAL`（0x80000200）+ `TPL_NOTIFY`（0x10）+ 回调 `ProcessAsyncTaskList (0x930)` + 周期 `0x2710`（100 ns 单位 = 1 ms）。这是非阻塞 I/O 的“心脏”：每次 1 ms 触发一次，提交排队中的异步命令并从 queue 2 收割完成项。
7. **ResetNotification 回调注册**只在 `mNvmeControllerNumber` 从 0 变 1 时执行一次；`ResetNotify->RegisterResetNotify`（vtable +0x00）注册的回调是 `NvmeShutdownAllControllers (0x1e64)`，用于系统 Reset/Shutdown 前给 NVMe 控制器发正常关机通知。没有 `ExitBootServices` 事件、没有 S3 通知。
8. **枚举分支**：`RemainingDevicePath == NULL` 走全量扫描；否则若是 End 节点则什么都不做直接返回成功；否则把一个设备路径节点交给 `GetNamespace` 得到 `NamespaceId`，再只枚举那一个 namespace。`EnumerateNvmeDevNamespace` 的失败被忽略（`Start` 仍返回成功）。这与上游 `DiscoverAllNamespaces` 的行为一致。

### 2.6 `NvmExpressDriverBindingStop` @ `0x1230`

`RCX = This`，`RDX = ControllerHandle`，`R8 = NumberOfChildren`，`R9 = ChildHandleBuffer`。

二进制把“无 child”和“有 child”两种情况分开处理：

```
Stop(This, ControllerHandle, NumberOfChildren, ChildHandleBuffer)
├─ if (NumberOfChildren == 0):
│    ├─ OpenProtocol(ControllerHandle, PassThru, GET_PROTOCOL)  // 拿 Private 以验证身份
│    ├─ while (TRUE) {
│    │        OldTpl = RaiseTPL(TPL_NOTIFY=16);
│    │        IsEmpty = IsListEmpty(&Private->AsyncPassThruQueue /*+0x128*/) &&
│    │                  IsListEmpty(&Private->UnsubmittedSubtasks /*+0x138*/);
│    │        RestoreTPL(OldTpl);
│    │        if (IsEmpty) break;
│    │        gBS->Stall(100); // 100 微秒
│    │   }
│    ├─ UninstallMultipleProtocolInterfaces(ControllerHandle, PassThruGuid, &Private->Passthru, NULL)
│    ├─ CloseEvent(Private->TimerEvent)
│    ├─ PciIo->Unmap(Private->Mapping)
│    ├─ PciIo->FreeBuffer(PciIo, 6, Private->Buffer)
│    ├─ FreePool(Private->ControllerData)
│    ├─ FreePool(Private)
│    ├─ CloseProtocol(ControllerHandle, PciIo, DriverBindingHandle, ControllerHandle)
│    ├─ CloseProtocol(ControllerHandle, DevicePath, DriverBindingHandle, ControllerHandle)
│    ├─ if (--mNvmeControllerNumber == 0) {
│    │       LocateProtocol(ResetNotification, &iface); if (ok)
│    │           iface->UnregisterResetNotify(iface, NvmeShutdownAllControllers); // vtable +0x08
│    │   }
│    └─ return EFI_SUCCESS (or the first error encountered)
└─ else (NumberOfChildren > 0):
     ├─ for (i = 0; i < NumberOfChildren; i++):
     │     Status = UnregisterNvmeNamespace(This, ControllerHandle, ChildHandleBuffer[i]); // 内联
     │     if (EFI_ERROR(Status)) ErrorFlag = TRUE; // 继续处理其余 child
     ├─ return ErrorFlag ? EFI_DEVICE_ERROR : EFI_SUCCESS
```

内联的 `UnregisterNvmeNamespace(This, Controller, ChildHandle)`（对应上游同名函数）执行：

1. `OpenProtocol(ChildHandle, BlockIo, GET_PROTOCOL)` 得到 `BlockIo`；从 `BlockIo - 0x70` 得到 `Device`（`NVME_DEVICE_PRIVATE_DATA`；`BlockIo` 在 Device 的 +0x70）。
2. 等待该 namespace 的所有异步 I/O 完成：循环 `RaiseTPL(TPL_NOTIFY)` → 检查 `IsListEmpty(&Device->AsyncQueue)`（`Device+0x108`）→ `RestoreTPL`；若非空 `gBS->Stall(100)`（100 µs）。
3. `CloseProtocol(Controller, PassThruGuid, DriverBindingHandle, ChildHandle)` —— 关闭 Enumerate 时以 `BY_CHILD_CONTROLLER` 建立的父子关系。
4. `UninstallMultipleProtocolInterfaces (ChildHandle, DevicePath, Device->DevicePath, BlockIo, &Device->BlockIo, BlockIo2, &Device->BlockIo2, DiskInfo, &Device->DiskInfo, NULL)`。
   - 若卸载失败：重新 `OpenProtocol(Controller, PassThru, &Dummy, DriverBindingHandle, ChildHandle, BY_CHILD_CONTROLLER=8)` 恢复父子链接，并返回错误。
5. 尝试 `OpenProtocol(ChildHandle, StorageSecurityGuid /*0x4f00*/, GET_PROTOCOL)`；若存在则 `UninstallProtocolInterface(ChildHandle, StorageSecurityGuid, &Device->StorageSecurity)`；失败同样恢复 PassThru 链接并返回错误。
6. `FreePool(Device->DevicePath)`（若非空）。
7. 释放 `Device->ControllerNameTable`（`FreeUnicodeStringTable` 逻辑内联：遍历 `EFI_UNICODE_STRING_TABLE` 直到 `UnicodeString == NULL`，对每项释放 `Language` 与 `UnicodeString`，最后释放表本身）。注意 `Device->ControllerNameTable` 表由 `AddUnicodeString2` 在 Enumerate 中建立（最多两项：`eng` 与 `en`）。`AddUnicodeString2` 每次都会用 `AllocateCopyPool` 复制语言串与 `UnicodeString` 到独立缓冲，并分配新的表数组、释放旧表；因此两项各自持有一份 `ModelName` 的拷贝，`Device->ModelName` 本身不作为表内字符串被引用。
8. `FreePool(Device)`。

**注意 `Stop` 无 child 时的清理顺序**：先卸载协议、关闭 timer，再 unmap/free DMA、free 私有结构，最后 close PciIo/DevicePath，并递减/注销 ResetNotification。这个顺序保证了异步回调（timer）不会再触碰已释放的内存。`Stall(100)` 的等待条件同时包含 `AsyncPassThruQueue`（非阻塞 PassThru 的 `NPAR` 请求）和 `UnsubmittedSubtasks`（BlockIo2 的 `NB2S` 子任务），说明 Stop 会等所有非阻塞操作彻底结束后才释放控制器。
`Stop` 在 `NumberOfChildren == 0` 时直接卸载整个控制器；在 `NumberOfChildren > 0` 时只卸载列出的 child，**不会**卸载控制器本身（这与 UEFI Driver Model 的语义一致：只有当所有 child 都已被移除后，`ConnectController`/`DisconnectController` 才会再以 0 child 调用一次 Stop）。

### 2.7 ComponentName / ComponentName2、DiskInfo、DriverSupportedEfiVersion

#### 2.7.1 协议实例与安装情况

| 协议 | 静态实例 | 是否安装 | 安装位置 | 说明 |
|---|---|---|---|---|
| `EFI_COMPONENT_NAME_PROTOCOL` | `0x4fc0` | **是** | ImageHandle（Entry，与 DriverBinding 一起） | `SupportedLanguages = "eng"` |
| `EFI_COMPONENT_NAME2_PROTOCOL` | `0x4fa8` | **否**（死数据） | — | `SupportedLanguages = "en"`；没有任何 `lea` 引用 `0x4fa8`；Unload 的 `HandleProtocol(0x4e90)` 找不到它，静默跳过 |
| `EFI_DRIVER_SUPPORTED_EFI_VERSION_PROTOCOL` | `0x4f70` | 是 | ImageHandle（Entry） | `Length=8, FirmwareVersion=0x00020028` |
| `EFI_DISK_INFO_PROTOCOL` | 模板 `0x4f78` | 每个 child 一份 | child handle（Enumerate） | `Interface = 3ab14680-...`（NVMe） |

为什么 CN2 没装：Entry 的 `InstallMultipleProtocolInterfaces` 只传了 DriverBinding + ComponentName；`0x4fa8` 的 vtable 虽然存在但未被任何代码引用。这与 EDK2 `UefiLib` 的 `EfiLibInstallDriverBindingComponentName2()` 在 `PcdComponentName2Disable = TRUE` 时的生成结果完全一致（只安装 DriverBinding 和 ComponentName），只是 `NvmExpressUnload` 仍然按“CN/CN2 都可能存在”的模板逐个尝试卸载（上游 Unload 如此，即使 CN2 未装也不会出错）。

#### 2.7.2 `NvmExpressComponentNameGetDriverName` @ `0x36ac`

```c
EFI_STATUS EFIAPI NvmExpressComponentNameGetDriverName (
    EFI_COMPONENT_NAME_PROTOCOL *This,
    CHAR8 *Language,
    CHAR16 **DriverName)
{
    // 0x36ac: 判断 This == &gNvmExpressComponentName (0x4fc0) 作为 IsCompatible 标志
    return LookupUnicodeString2 (
               Language,                 // RCX
               This->SupportedLanguages, // [This+0x10]：CN 为 0x5020 "eng"，若 CN2 为 0x5024 "en"
               mNvmExpressDriverNameTable, // 0x4ff8
               DriverName,
               (BOOLEAN)(This == &gNvmExpressComponentName) // 0x4fc0 → TRUE
           ); // 0x4ab0
}
```

- `IsCompatible`（EDK2 里叫 `Iso639Language` 的反向语义标志，在 `LookupUnicodeString2` 内部用于语言匹配策略：`TRUE` 时把 `eng`/`en` 视为兼容）。二进制将 `This == 0x4fc0` 的布尔值作为第 5 个参数传给 `0x4ab0`，与上游 `NvmExpressComponentNameGetDriverName` 的写法完全一致。
- 返回值来自 `LookupUnicodeString2`（成功返回 `EFI_SUCCESS`，语言不匹配返回 `EFI_UNSUPPORTED`，参数 NULL 返回 `EFI_INVALID_PARAMETER`）。

#### 2.7.3 `NvmExpressComponentNameGetControllerName` @ `0x36e0`

```c
EFI_STATUS EFIAPI NvmExpressComponentNameGetControllerName (
    EFI_COMPONENT_NAME_PROTOCOL *This,
    EFI_HANDLE ControllerHandle,
    EFI_HANDLE ChildHandle OPTIONAL,
    CHAR8 *Language,
    CHAR16 **ControllerName)
{
    EFI_UNICODE_STRING_TABLE *NameTable = mNvmExpressControllerNameTable; // 0x4fd8
    EFI_STATUS Status;

    // 1) 确认 ControllerHandle 由本驱动管理：
    //    用 BY_DRIVER 打开 PciIo，如果返回 EFI_ALREADY_STARTED 则说明已被本驱动（或别的
    //    BY_DRIVER agent）打开；如果成功打开则立即关闭并返回 UNSUPPORTED。
    Status = gBS->OpenProtocol (ControllerHandle, &gEfiPciIoProtocolGuid,
                 &PciIo, gNvmExpressDriverBinding.DriverBindingHandle /*0x4f58*/,
                 ControllerHandle, EFI_OPEN_PROTOCOL_BY_DRIVER /*0x10*/);
    if (!EFI_ERROR (Status)) {
        gBS->CloseProtocol (ControllerHandle, &gEfiPciIoProtocolGuid,
                            gNvmExpressDriverBinding.DriverBindingHandle, ControllerHandle);
        return EFI_UNSUPPORTED;
    }
    if (Status != EFI_ALREADY_STARTED) return EFI_UNSUPPORTED;

    if (ChildHandle == NULL) {
        // 控制器自身的名字："NVM Express Controller"
        goto Lookup;
    }

    // 2) 有 ChildHandle：通过 OpenProtocolInformation 验证它是本控制器的 child
    //    并且是被本驱动以 BY_CHILD_CONTROLLER 打开的。
    Status = gBS->OpenProtocolInformation (ControllerHandle,
                 &gEfiNvmExpressPassThruProtocolGuid /*0x4eb0*/,
                 &OpenInfos, &OpenInfoCount);
    if (EFI_ERROR (Status)) return EFI_UNSUPPORTED;
    // 每条 EFI_OPEN_PROTOCOL_INFORMATION_ENTRY（0x18 字节）：
    //   +0x00 AgentHandle
    //   +0x08 ControllerHandle   <-- 二进制用 [entry+0x8] 与 ChildHandle 比较
    //   +0x10 Attributes         <-- 检查 & 0x08 (BY_CHILD_CONTROLLER)
    //   +0x14 OpenCount（UINT32）
    found = FALSE;
    for (i = 0; i < OpenInfoCount; i++) {
        if (entry[i].ControllerHandle == ChildHandle &&
            (entry[i].Attributes & EFI_OPEN_PROTOCOL_BY_CHILD_CONTROLLER /*0x08*/)) {
            found = TRUE; break;
        }
    }
    gBS->FreePool (OpenInfos);
    if (!found) return EFI_UNSUPPORTED;

    // 3) 通过 child 的 BlockIo 找回 Device，再取 ControllerNameTable
    Status = gBS->OpenProtocol (ChildHandle, &gEfiBlockIoProtocolGuid /*0x4f20*/,
                 (VOID **)&BlockIo, DriverBindingHandle, ChildHandle,
                 EFI_OPEN_PROTOCOL_GET_PROTOCOL /*2*/);
    if (EFI_ERROR (Status)) return EFI_UNSUPPORTED;
    NameTable = ((NVME_DEVICE_PRIVATE_DATA *)((UINT8 *)BlockIo - 0x70))->ControllerNameTable; // BlockIo-0x48 = Device+0x28

Lookup:
    return LookupUnicodeString2 (
               Language,
               This->SupportedLanguages,
               NameTable,
               ControllerName,
               (BOOLEAN)(This == &gNvmExpressComponentName) // 0x4fc0
           );
}
```

- 对于 `ChildHandle != NULL` 的情况，`NameTable` 是每个 namespace 各自的 `Device->ControllerNameTable`（由 Enumerate 用 `AddUnicodeString2` 建立，内容为 `"eng"`→`"Mn Sn"`、`"en"`→`"Mn Sn"`）。
- 对于 `ChildHandle == NULL`，`NameTable = 0x4fd8`（`"eng;en"` → `L"NVM Express Controller"`）。
- 注意 `OpenProtocolInformation` 项的实际大小/字段偏移：二进制中 `entry` 步进为 `0x18`，`+0x08` 比较 `ChildHandle`，`+0x10` 测试 `& 0x08`。这与 EDK2 `EFI_OPEN_PROTOCOL_INFORMATION_ENTRY`（`AgentHandle` +0x0, `ControllerHandle` +0x8, `Attributes` +0x10, `OpenCount` +0x14，共 0x18 字节）吻合。
- 这个函数还展示了一个重要技巧：**利用 `OpenProtocol(..., BY_DRIVER)` 返回 `EFI_ALREADY_STARTED` 来判定“设备被本驱动管理”**（EDK2 的 `EfiTestManagedDevice` 风格），无需额外状态。

#### 2.7.4 DiskInfo、StorageSecurity、BlockIo 安装时机概览

- `DiskInfo`、`BlockIo`、`BlockIo2` 在每个 namespace 的 child handle 上安装（Enumerate，见 3.2）。
- `StorageSecurity` 条件安装：仅当 `Private->ControllerData->Oacs & 0x0001`（Identify Controller 的 Optional Admin Command Support bit0 = Security Send/Receive supported）非零。
- `DevicePath` 节点：由 `Private->Passthru.BuildDevicePath` 构造 `NVME_NAMESPACE_DEVICE_PATH`（Type 3 Messaging、SubType 0x17、Length 16、NamespaceId、Eui64），再 `AppendDevicePathNode(ParentDevicePath, node)` 追加到父设备路径末尾。
- `NvmExpressPassThru` 安装在 ControllerHandle 上（不是 child），并且 Enumerate 时对每个 child 调用 `OpenProtocol(ControllerHandle, PassThru, &Dummy, DriverBindingHandle, DeviceHandle, EFI_OPEN_PROTOCOL_BY_CHILD_CONTROLLER)` 建立父子打开关系——这是 UEFI Driver Model 里 bus driver 让子设备“引用”父控制器协议的标准做法，也是 Stop/Unload/GetControllerName 能找到 child 的依据。

## 3. 核心流程

### 3.1 NVMe 寄存器模型速查（本驱动实际触碰的寄存器）

| 寄存器 | BAR0 偏移 | 宽度 | 关键位域（本驱动相关） |
|---|---|---|---|
| `CAP` | `0x00` | 64-bit | `Mqes [15:0]`（最大队列项数-1）；`To [31:24]`（超时单位 500 ms）；`Dstrd [35:32]`（doorbell stride）；`Css [40:37]`（Command Sets Supported；注意 UDK2018 `Nvme.h` 把它定义成 4 bit，所以二进制只检查这 4 位）；`Mpsmin [51:48]`（最小页大小，2^Mpsmin × 4 KB） |
| `VS` | `0x08` | 32-bit | 驱动**不读**版本寄存器（不校验 NVMe 1.1/1.2 等） |
| `CC` | `0x14` | 32-bit | `En [0]`；`Css [6:4]`；`Mps [10:7]`；`Ams [13:11]`；`Shn [15:14]`；`Iosqes [19:16]`；`Iocqes [23:20]` |
| `CSTS` | `0x1C` | 32-bit | `Rdy [0]`；`Cfs [1]`（Controller Fatal Status）；`Shst [3:2]`（Shutdown Status） |
| `AQA` | `0x24` | 32-bit | `Asqs [11:0]`（0-based）；`Acqs [27:16]`（0-based） |
| `ASQ` | `0x28` | 64-bit | Admin SQ 物理基址，4 KB 对齐 |
| `ACQ` | `0x30` | 64-bit | Admin CQ 物理基址，4 KB 对齐 |
| SQy Tail Doorbell | `0x1000 + (2*y) * (4 << Dstrd)` | 32-bit | 写 `SqTdbl[y].Sqt`（db[0] 为 admin，db[1] 为同步 I/O，db[2] 为异步 I/O） |
| CQy Head Doorbell | `0x1000 + (2*y + 1) * (4 << Dstrd)` | 32-bit | 写 `CqHdbl[y].Cqh` |

本驱动建立 3 个队列（`NVME_MAX_QUEUES = 3`，index 0/1/2）：

| 队列 ID | 用途 | 深度（0-based 参数 / 实际项数） | 位置（6 页缓冲内） | 对应 Private 数组 |
|---|---|---|---|---|
| 0 | Admin（同步） | AQA.Asqs=1 / Acqs=1 → 2 项 | page0 = ASQ，page1 = ACQ | `SqBuffer[0]`/`CqBuffer[0]` |
| 1 | 同步 I/O（BlockIo 阻塞调用） | QSIZE=1 → 2 项 | page2 = SQ1，page3 = CQ1 | `SqBuffer[1]`/`CqBuffer[1]` |
| 2 | 异步 I/O（BlockIo2/非阻塞 PassThru） | SQ：`min(Cap.Mqes, 63)`（0-based，最多 64 项）；CQ：`min(Cap.Mqes, 255)`（0-based，最多 256 项） | page4 = SQ2，page5 = CQ2 | `SqBuffer[2]`/`CqBuffer[2]` |

> 备注：`SqTdbl`/`CqHdbl` 每个元素占 4 字节（`UINT16 Sqt/Cqh` + 2 字节保留），所以 `+0xe8/+0xec/+0xf0` 分别是 `SqTdbl[0..2]`，`+0xf4/+0xf8/+0xfc` 分别是 `CqHdbl[0..2]`。Doorbell 寄存器本身是 32 位，代码用 `EfiPciIoWidthUint32`、Count=1 写整个 4 字节结构（低位包含 Sqt/Cqh，高位保留 0）。
>
> `Dstrd` 来自 `Cap` 高 32 位 `& 0xF`（二进制 `0x3e6b: mov ecx,[rsi+0x110]; and ecx,0xf`），乘以 4 得到 doorbell 步长，所以 offset 公式为 `0x1000 + (2*y)*(4 << Dstrd)`（SQ tail）与 `0x1000 + (2*y+1)*(4 << Dstrd)`（CQ head）。标准控制器 Dstrd=0 时就是 `0x1000 + 4*(2y)` / `0x1000 + 4*(2y+1)`。

### 3.2 `NvmeControllerInit` @ `0x1728`（含所有 HCI 内联代码）

对应上游 `NvmeControllerInit` + `ReadNvmeControllerCapabilities` / `ReadNvmeControllerConfiguration` / `WriteNvmeControllerConfiguration` / `ReadNvmeControllerStatus` / `ReadNvmeAdminQueueAttributes` / `WriteNvmeAdminQueueAttributes` / `ReadNvmeAdminSubmissionQueueBaseAddress` / `WriteNvmeAdminSubmissionQueueBaseAddress` / `ReadNvmeAdminCompletionQueueBaseAddress` / `WriteNvmeAdminCompletionQueueBaseAddress` / `NvmeDisableController` / `NvmeEnableController` / `NvmeIdentifyController` / `NvmeCreateIoCompletionQueue` / `NvmeCreateIoSubmissionQueue` 全部内联后的结果。

#### 3.2.1 伪代码（按二进制地址顺序）

```c
EFI_STATUS NvmeControllerInit (NVME_CONTROLLER_PRIVATE_DATA *Private)
{
    EFI_PCI_IO_PROTOCOL *PciIo = Private->PciIo; // +0x20
    UINT64 Supports;
    UINT64 Cap;
    UINT32 Cc, Csts;
    UINT32 Aqa = 0x00010001;       // 见 3.2.2
    UINT64 Asq, Acq;
    UINT32 Data;
    EFI_STATUS Status;

    // --- 1. 保存并打开 PCI 属性 ---
    Status = PciIo->Attributes (PciIo, EfiPciIoAttributeOperationGet /*0*/, 0,
                                &Private->PciAttributes); // +0x28，vtable+0x78
    if (EFI_ERROR (Status)) return Status;

    Status = PciIo->Attributes (PciIo, EfiPciIoAttributeOperationSupported /*4*/, 0, &Supports);
    if (!EFI_ERROR (Status)) {
        Supports &= 0x8700ULL; // IO(0x100)|MEMORY(0x200)|BUS_MASTER(0x400)|DUAL_ADDRESS_CYCLE(0x8000)
        Status = PciIo->Attributes (PciIo, EfiPciIoAttributeOperationEnable /*2*/, Supports, NULL);
    }
    if (EFI_ERROR (Status)) return Status;

    // --- 2. 读 CAP 并检查 NVM command set ---
    Status = PciIo->Mem.Read (PciIo, EfiPciIoWidthUint32 /*2*/, NVME_BAR /*0*/,
                              offsetof(CAP) /*0x00*/, 2 /*UINT64*/,
                              &Private->Cap); // +0x10c，vtable+0x10
    if (EFI_ERROR (Status)) return Status;

    // (Cap >> 37) & 0xF == 1，即 Cap.Css == NVME_CSS_NVM
    if ((*(UINT32 *)((UINT8 *)&Private->Cap + 4) & 0x1E0) != 0x20)
        return EFI_UNSUPPORTED;

    // --- 3. 清零软件队列状态 ---
    Private->Cid[0..2] = 0;      // +0x106..+0x10b
    Private->Pt[0..2]  = 0;      // +0x102..+0x104
    Private->SqTdbl[0..2].Sqt = 0; // +0xe8/+0xec/+0xf0
    Private->CqHdbl[0..2].Cqh = 0; // +0xf4/+0xf8/+0xfc
    Private->AsyncSqHead = 0;    // +0x100

    // --- 4. 禁用控制器 (NvmeDisableController) ---
    PciIo->Mem.Read (PciIo, EfiPciIoWidthUint32, 0, 0x14 /*CC*/, 1, &Cc);
    Cc &= ~1u;                    // 清 CC.En
    PciIo->Mem.Write (PciIo, EfiPciIoWidthUint32, 0, 0x14, 1, &Cc);
    {
        UINT64 Timeout = 5000000ULL * (Private->Cap.To ? Private->Cap.To : 1);
        // 5,000,000 × 100ns = 0.5s，乘 Cap.To → 与上游 Cap.To*500ms 等价的轮询总时长
        Status = PciIo->PollMem (PciIo, EfiPciIoWidthUint32, 0, 0x1C /*CSTS*/,
                                 /*Mask*/1 /*RDY*/, /*Value*/0, Timeout, &Csts);
        if (Status == EFI_TIMEOUT) Status = EFI_DEVICE_ERROR;
        if (EFI_ERROR (Status)) return Status;
    }

    // --- 5. 编程 Admin Queue ---
    Asq = (UINT64)(UINTN)Private->BufferPciAddr & ~0xFFFULL;
    Acq = (UINT64)(UINTN)(Private->BufferPciAddr + 0x1000) & ~0xFFFULL;
    ZeroMem (Private->Buffer, 0x6000);

    // 6 页缓冲的划分
    Private->SqBuffer[0]        = (NVME_SQ *)Private->Buffer;
    Private->SqBufferPciAddr[0] = (NVME_SQ *)Private->BufferPciAddr;
    Private->CqBuffer[0]        = (NVME_CQ *)(Private->Buffer + 0x1000);
    Private->CqBufferPciAddr[0] = (NVME_CQ *)(Private->BufferPciAddr + 0x1000);
    Private->SqBuffer[1]        = (NVME_SQ *)(Private->Buffer + 0x2000);
    Private->SqBufferPciAddr[1] = (NVME_SQ *)(Private->BufferPciAddr + 0x2000);
    Private->CqBuffer[1]        = (NVME_CQ *)(Private->Buffer + 0x3000);
    Private->CqBufferPciAddr[1] = (NVME_CQ *)(Private->BufferPciAddr + 0x3000);
    Private->SqBuffer[2]        = (NVME_SQ *)(Private->Buffer + 0x4000);
    Private->SqBufferPciAddr[2] = (NVME_SQ *)(Private->BufferPciAddr + 0x4000);
    Private->CqBuffer[2]        = (NVME_CQ *)(Private->Buffer + 0x5000);
    Private->CqBufferPciAddr[2] = (NVME_CQ *)(Private->BufferPciAddr + 0x5000);

    PciIo->Mem.Write (PciIo, EfiPciIoWidthUint32, 0, 0x24 /*AQA*/, 1, &Aqa);
    PciIo->Mem.Write (PciIo, EfiPciIoWidthUint32, 0, 0x28 /*ASQ*/, 2, &Asq); // 2 × UINT32
    PciIo->Mem.Write (PciIo, EfiPciIoWidthUint32, 0, 0x30 /*ACQ*/, 2, &Acq);

    // --- 6. 使能控制器 (NvmeEnableController) ---
    Cc = 0x00460001; // En=1, Css=0(NVM), Mps=0(4KB), Ams=0, Shn=0,
                     // Iosqes=6(64B), Iocqes=4(16B)
    PciIo->Mem.Write (PciIo, EfiPciIoWidthUint32, 0, 0x14 /*CC*/, 1, &Cc);
    {
        UINT64 Timeout = 5000000ULL * (Private->Cap.To ? Private->Cap.To : 1);
        // 注意：使能路径没有把 EFI_TIMEOUT 改写成 EFI_DEVICE_ERROR，会原样返回 EFI_TIMEOUT
        Status = PciIo->PollMem (PciIo, EfiPciIoWidthUint32, 0, 0x1C /*CSTS*/,
                                 /*Mask*/1 /*RDY*/, /*Value*/1, Timeout, &Csts);
        if (EFI_ERROR (Status)) return Status;
    }

    // --- 7. Identify Controller (Admin opcode 6, CNS=1) ---
    if (Private->ControllerData /*+0x70*/ == NULL) {
        Private->ControllerData = AllocateZeroPool (0x1000); // NVME_ADMIN_CONTROLLER_DATA 大小按 4 KB 分配
        if (Private->ControllerData == NULL) return EFI_OUT_OF_RESOURCES;
    }
    ZeroMem(&Packet, 0x38); ZeroMem(&Cmd, 0x2c); ZeroMem(&Completion, 0x10);
    Cmd.Cdw0.Opcode = 6;                 // NVME_ADMIN_IDENTIFY_OPC
    Cmd.Nsid        = 0;                 // controller 级 Identify
    Cmd.Flags       = CDW10_VALID /*0x04*/;
    Cmd.Cdw10       = 1;                 // CNS=1 → Identify Controller
    Packet.NvmeCmd        = &Cmd;
    Packet.NvmeCompletion = &Completion;
    Packet.TransferBuffer = Private->ControllerData;
    Packet.TransferLength = 0x1000;
    Packet.CommandTimeout = 50000000;    // NVME_GENERIC_TIMEOUT = EFI_TIMER_PERIOD_SECONDS(5)
    Packet.QueueType      = NVME_ADMIN_QUEUE /*0*/;
    Status = Private->Passthru.PassThru (&Private->Passthru, 0, &Packet, NULL);
    if (EFI_ERROR (Status)) {
        gBS->FreePool (Private->ControllerData);
        Private->ControllerData = NULL;
        return EFI_NOT_FOUND;            // 注意：任何 Identify Controller 失败都被映射成 NOT_FOUND
    }

    // 这里残留了一段“死代码”：把 SN(20B)/MN(40B) 拷到局部栈缓冲，但之后不再使用
    // （上游 DEBUG 打印块被删除后的编译器残留）：0x1c13..0x1c4e
    CopyMem (SnBuf, (UINT8 *)Private->ControllerData + 4, 20);
    CopyMem (SnBuf, (UINT8 *)Private->ControllerData + 0x18, 40);

    // --- 8. 创建 2 个 I/O Completion Queue（QID 1、2）---
    for (Index = 1; Index < 3; Index++) {
        ZeroMem(&Packet, 0x38); ZeroMem(&Cmd, 0x2c); ZeroMem(&Completion, 0x10);
        ZeroMem(&CrIoCq, 8);
        Cmd.Cdw0.Opcode = 5;             // NVME_ADMIN_CRIOCQ_CMD
        Packet.NvmeCmd        = &Cmd;
        Packet.NvmeCompletion = &Completion;
        Packet.TransferBuffer = Private->CqBufferPciAddr[Index];
        Packet.TransferLength = 0x1000;
        Packet.CommandTimeout = 50000000;
        Packet.QueueType      = NVME_ADMIN_QUEUE;
        if (Index == 1) QueueSize = 1;   // NVME_CCQ_SIZE，同步队列 2 项
        else            QueueSize = Min (Private->Cap.Mqes, 255); // 异步 CQ 最多 256 项
        CrIoCq.Qid   = Index;
        CrIoCq.Qsize = QueueSize;
        CrIoCq.Pc    = 1;                // Physically Contiguous
        // 直接组装 CDW10/CDW11（8 字节）：
        //   CDW10 = Qid | (Qsize << 16)
        //   CDW11 = 1 (PC=1；本版本 IEN/IV 均未设置)
        Cmd.Flags = CDW10_VALID | CDW11_VALID /*0x0c*/;
        Status = Private->Passthru.PassThru (&Private->Passthru, 0, &Packet, NULL);
        if (EFI_ERROR (Status)) return Status;
    }

    // --- 9. 创建 2 个 I/O Submission Queue（QID 1、2）---
    for (Index = 1; Index < 3; Index++) {
        ZeroMem(&Packet, 0x38); ZeroMem(&Cmd, 0x2c); ZeroMem(&Completion, 0x10);
        ZeroMem(&CrIoSq, 8);
        Cmd.Cdw0.Opcode = 1;             // NVME_ADMIN_CRIOSQ_CMD
        Packet.NvmeCmd        = &Cmd;
        Packet.NvmeCompletion = &Completion;
        Packet.TransferBuffer = Private->SqBufferPciAddr[Index];
        Packet.TransferLength = 0x1000;
        Packet.CommandTimeout = 50000000;
        Packet.QueueType      = NVME_ADMIN_QUEUE;
        if (Index == 1) QueueSize = 1;   // NVME_CSQ_SIZE，同步队列 2 项
        else            QueueSize = Min (Private->Cap.Mqes, 63); // 异步 SQ 最多 64 项
        CrIoSq.Qid   = Index;
        CrIoSq.Qsize = QueueSize;
        CrIoSq.Pc    = 1;                // Physically Contiguous
        CrIoSq.Cqid  = Index;            // 绑定到同号 CQ
        CrIoSq.Qprio = 0;                // 优先级 0（Urgent/Normal/... 未用）
        // CDW10 = Qid | (Qsize << 16)
        // CDW11 = PC(bit0) | (CQID << 16)
        Cmd.Flags = CDW10_VALID | CDW11_VALID /*0x0c*/;
        Status = Private->Passthru.PassThru (&Private->Passthru, 0, &Packet, NULL);
        if (EFI_ERROR (Status)) return Status;
    }

    return Status; // 最后一个 Create IO SQ 的状态（成功时为 EFI_SUCCESS）
}
```

#### 3.2.2 关键常量与取值的解释

1. **`CC = 0x00460001`**：
   - `En = 1`（bit0）
   - `Css = 0`（bits 6:4 = 0，选择 NVM command set；控制器 CAP.Css 只有 bit0 置 1）
   - `Mps = 0`（bits 10:7 = 0，内存页大小 2^0 × 4 KB = 4 KB；与驱动假设的 `EFI_PAGE_SIZE = 4096` 一致；上游有 `ASSERT ((Cap.Mpsmin + 12) <= EFI_PAGE_SHIFT)`，但本镜像 NDEBUG 后 ASSERT 被删掉，未做运行时检查）
   - `Ams = 0`（bits 13:11 = 0，Round Robin 仲裁）
   - `Shn = 0`（bits 15:14 = 0）
   - `Iosqes = 6`（bits 19:16 = 6 → 2^6 = 64 字节 SQE；代码赋值 0x00060000）
   - `Iocqes = 4`（bits 23:20 = 4 → 2^4 = 16 字节 CQE；代码赋值 0x00400000）
   - 两者合成 `0x00460001`。NVMe 规范中 SQE/CQE 大小分别固定为 64/16 字节，因此 CC 必须写 `Iosqes=6`、`Iocqes=4`；驱动直接硬编码这两个值，未读取 `CAP.MQES`（MQES 只约束队列项数）或 Identify Controller 的 `SQES/CQES` 字段做交叉检查。
2. **AQA = 0x00010001**：
   - `Asqs`（bits 11:0）= 1 → 2 个 Admin SQ 项
   - `Acqs`（bits 27:16）= 1 → 2 个 Admin CQ 项
   - 二进制在栈上写 `dword [rbp+0x6f] = 0x10001`，用 `Uint32` 宽度写 AQA 寄存器（0x24）。
   - 注意：这个版本**没有**对 `CAP.MQES` 做上下限校验（MQES 肯定 >= 1）；AQA 深度写死。
3. **CAP 检查用 `Cap.Css`（4-bit）而不是 8-bit**：这是 EDK2 旧 `Nvme.h` 的历史定义（`UINT16 Css:4;`），对应二进制 `(CapHigh & 0x1E0) == 0x20`。实际 NVMe 规范 CSS 是 8 位（bits 44:37），这里等价于只检查低 4 位中仅 NVM(bit0) 被支持；高 4 位未检查（当时规范保留为 0）。
4. **PCI 属性掩码 `0x8700`**：
   - `0x0100 IO | 0x0200 MEMORY | 0x0400 BUS_MASTER`（`EFI_PCI_DEVICE_ENABLE = 0x700`）
   - 加上 `0x8000 EFI_PCI_IO_ATTRIBUTE_DUAL_ADDRESS_CYCLE`（使能 64 位 DMA）
   - 上游分两步：先 `Enable(Supports & 0x700)`，再单独 `Enable(0x8000)` 并忽略失败（只打印 DEBUG warn）。二进制把两步合成一步 `Enable(Supports & 0x8700)`，因此若平台不支持 DAC，就不会尝试去 Enable，也不会报错。两者都能正常在支持 DAC 的平台工作，但行为略有差异（见 6.3）。
5. **PollMem 轮询**：`NvmeDisableController` 与 `NvmeEnableController` 在上游使用 `while (Index--) { gBS->Stall(1000); Read CSTS; }`（最多 `Cap.To * 500` 次，每次 1 ms）；二进制改为 `PciIo->PollMem`，Mask=1、Value=0/1、Timeout=`5,000,000 × max(Cap.To,1)`（100 ns 单位，即 `Cap.To × 500 ms`）。`PollMem` 是 `PciIo` vtable 的第 0 项（offset 0）。这说明它是定制构建（或者来自某个以 PollMem 优化的 EDK2 分支）。
6. **使能超时错误码**：`Disable` 的 PollMem 返回 `EFI_TIMEOUT` 被 `cmove` 成 `EFI_DEVICE_ERROR`；`Enable` 则直接返回 `EFI_TIMEOUT`。两者都符合 UEFI 对控制器状态转换失败的语义（`EFI_DEVICE_ERROR` / `EFI_TIMEOUT`）。
7. **Identify Controller 失败 → `EFI_NOT_FOUND`**：`0x1bf0` 分支先 `FreePool(ControllerData)`、置 NULL，再返回 `EFI_NOT_FOUND`（不是 `EFI_DEVICE_ERROR`）。这是上游行为（`if (EFI_ERROR(Status)) { FreePool; ControllerData=NULL; return EFI_NOT_FOUND; }`），值得注意：调用者/用户看到 `NotFound` 实际可能意味着控制器在 Identify 阶段无响应。
8. **创建 I/O 队列的队列大小**：
   - 同步 CQ/SQ：QSIZE=1（2 项）。之所以这么小，是因为同步队列一次只发一条命令并等待完成（阻塞式），2 项足够（利用 phase tag 轮转）。
   - 异步 CQ：`min(Cap.Mqes, 255)`；异步 SQ：`min(Cap.Mqes, 63)`。这与 4 KB 队列页大小一致：CQE 16B × 256 = 4 KB；SQE 64B × 64 = 4 KB。`Cap.Mqes` 是 0-based 最大值（例如 2047 表示 2048 项），所以 `min` 之后 QSIZE 的上限分别是 255/63；再大就需要多页，而驱动只给了每队列 1 页。
   - **注意**：这里用 `Cap.Mqes` 而不是 `Cap.Mqes + 1` 做上限，这在 `Mqes < 63` 时会让队列比 MQES 允许的最大值小 1 项（上游 2018 同期也如此，后来才有相关修复/讨论）。不过对正常 NVMe 控制器（Mqes=0x7FF 等）没影响。
   - 队列创建顺序：先 CQ 后 SQ（NVMe 规范要求 SQ 绑定 CQ 时 CQ 必须已存在），且每个 CQ/SQ 都是通过 Admin 队列的 PassThru 命令提交并同步等待完成。
9. **`Private->ControllerData` 分配 0x1000 字节**（`NVME_ADMIN_CONTROLLER_DATA` 是 4096 字节结构）；分配出的内存首次全 0，Identify Controller 写入后由后续 Enumerate 使用。注意 `NvmeControllerInit` 在每次 Reset/`NvmeBlockIoReset`/超时重置时都会被重新调用；若 `ControllerData` 已存在则**复用**（`if == NULL` 才分配），不会重复分配。

#### 3.2.3 Identify Controller 结构里被驱动实际使用的字段

`Private->ControllerData` 是 NVMe Identify Controller 4096 字节数据，驱动只读取以下偏移：

| 偏移 | 字段 | 大小 | 用途 |
|---|---|---|---|
| `0x00` | `Vid` | 2 | 未使用（上游 DEBUG 打印用） |
| `0x02` | `Ssvid` | 2 | 未使用 |
| `0x04` | `Sn`（Serial Number） | 20 | 自定义 `ModelName` 拼接（见 3.3.3） |
| `0x18` | `Mn`（Model Number） | 40 | 同上 |
| `0x4d` | `Mdts` | 1 | Maximum Data Transfer Size；PassThru/BlockIo 分片/上限计算 |
| `0x100` | `Oacs` | 2 | bit0=1 表示支持 Security Send/Receive → 才安装 StorageSecurity 协议 |
| `0x204` | `Nn` | 4 | Number of Namespaces（NSID 上限，用于 PassThru 校验、GetNextNamespace、BuildDevicePath） |

其余字段（`Fr`、`Rab`、`Ieee`、`Aerl`、`Sqes`、`Cqes` 等）在该镜像里没有任何引用（DEBUG 块已删）。

### 3.3 Namespace 识别与枚举

#### 3.3.1 `NvmeIdentifyNamespace` @ `0x1678`

```c
EFI_STATUS NvmeIdentifyNamespace (
    NVME_CONTROLLER_PRIVATE_DATA *Private,
    UINT32 NamespaceId,
    VOID *Buffer)
{
    EFI_NVM_EXPRESS_PASS_THRU_COMMAND_PACKET Packet;
    EFI_NVM_EXPRESS_COMMAND Cmd;
    EFI_NVM_EXPRESS_COMPLETION Completion;

    ZeroMem(&Packet, 0x38); ZeroMem(&Cmd, 0x2c); ZeroMem(&Completion, 0x10);
    Cmd.Cdw0.Opcode = 6;          // NVME_ADMIN_IDENTIFY_OPC
    Cmd.Nsid        = NamespaceId;
    Cmd.Flags       = CDW10_VALID /*0x04*/;
    Cmd.Cdw10       = 0;          // CNS=0 → Identify Namespace
    Packet.NvmeCmd        = &Cmd;
    Packet.NvmeCompletion = &Completion;
    Packet.TransferBuffer = Buffer;
    Packet.TransferLength = 0x1000;  // 4096 字节
    Packet.CommandTimeout = 50000000; // NVME_GENERIC_TIMEOUT (5 s)
    Packet.QueueType      = NVME_ADMIN_QUEUE; // 0
    return Private->Passthru.PassThru (&Private->Passthru, NamespaceId, &Packet, NULL);
}
```

- **同步**调用：`Event = NULL`，因此 PassThru 使用 Admin 队列（QueueId 0），创建定时器并自旋检查 CQE phase。
- 返回的 Namespace 数据结构 `NVME_ADMIN_NAMESPACE_DATA`（4096 字节）被调用者解析：
  - `+0x00 Nsze`（Namespace Size，LBA 数）
  - `+0x08 Ncap`（Namespace Capacity；**0 表示 namespace 未激活/无容量**）
  - `+0x10 Nuse`（Namespace Utilization）
  - `+0x1A Flbas`（Formatted LBA Size；低 4 位 `LbaFmtIdx`）
  - `+0x20..0x77` 保留区（EDK2 UDK2018 `Nvme.h` 中为 `Rsvd1[88]`；NVMe 1.2 以后这里才出现 NGUID 等字段）
  - `+0x78` `Eui64`（8 字节，IEEE Extended Unique Identifier）——二进制在 `EnumerateNvmeDevNamespace` 与 `BuildDevicePath` 中均直接读 `qword [NamespaceData + 0x78]`
  - `+0x80` `LbaFormat[16]`，每项 4 字节：`Ms` 2 字节、`Lbads` 1 字节、`Rp` 1 字节；`LbaFormat[idx].Lbads` 位于 `0x82 + idx*4`。二进制按 `Flbas & 0xF` 取 `idx`，计算 `BlockSize = 1 << Lbads`（支持 512、4096 等）。

#### 3.3.2 `EnumerateNvmeDevNamespace` @ `0x3dc`（含 `InitializeDiskInfo` 与 `DiscoverAllNamespaces` 内联）

这是把命名空间变成 UEFI child handle 的核心。伪代码（按二进制 `0x3dc..0x930` 整理）：

```c
EFI_STATUS EnumerateNvmeDevNamespace (
    NVME_CONTROLLER_PRIVATE_DATA *Private,
    UINT32 NamespaceId)
{
    NVME_ADMIN_NAMESPACE_DATA *NamespaceData = NULL;
    NVME_DEVICE_PRIVATE_DATA  *Device = NULL;
    EFI_DEVICE_PATH_PROTOCOL  *NewDevicePathNode = NULL;
    EFI_DEVICE_PATH_PROTOCOL  *DevicePath = NULL;
    EFI_DEVICE_PATH_PROTOCOL  *RemainingDevicePath;
    EFI_HANDLE DeviceHandle = NULL;
    EFI_STATUS Status;

    // 1) 分配 4096 字节并做 Identify Namespace
    NamespaceData = AllocateZeroPool (0x1000);
    if (NamespaceData == NULL) return EFI_OUT_OF_RESOURCES;

    Status = NvmeIdentifyNamespace (Private, NamespaceId, NamespaceData);
    if (EFI_ERROR (Status)) goto Exit;

    // 2) 活跃性检查：NCAP == 0 表示 namespace 未激活（inactive），不创建 child
    if (NamespaceData->Ncap == 0) { // [NamespaceData + 8]
        Status = EFI_DEVICE_ERROR;
        goto Exit;
    }

    // 3) 分配 Device 私有结构（0x11c8 字节）
    Device = AllocateZeroPool (0x11c8);
    if (Device == NULL) { Status = EFI_OUT_OF_RESOURCES; goto Exit; }

    // 4) 基础字段
    Device->Signature           = SIGNATURE_32('X','S','S','D'); // 'XSSD'
    Device->NamespaceId         = NamespaceId;                    // +0x30
    Device->NamespaceUuid      = NamespaceData->Eui64;            // +0x38 ← [NamespaceData + 0x78]
    Device->ControllerHandle    = Private->ControllerHandle;      // +0x10
    Device->DriverBindingHandle = Private->DriverBindingHandle;   // +0x18
    Device->Controller          = Private;                        // +0x11c0

    // 5) 构造 BlockIo Media
    Device->Media.MediaId         = 0;                       // +0x40
    Device->Media.RemovableMedia  = FALSE;                   // +0x44
    Device->Media.MediaPresent    = TRUE;                    // +0x45
    Device->Media.LogicalPartition = FALSE;                  // +0x46
    Device->Media.ReadOnly        = FALSE;                   // +0x47
    Device->Media.WriteCaching    = FALSE;                   // +0x48
    Device->Media.IoAlign         = Private->PassThruMode.IoAlign; // Private+0x3c = 8 → Media+0x10
    {
        UINT8 Flbas     = NamespaceData->Flbas;             // [NamespaceData + 0x1a]
        UINT8 LbaFmtIdx = Flbas & 0xF;
        UINT8 Lbads     = *(UINT8 *)((UINT8 *)NamespaceData + 0x82 + LbaFmtIdx*4);
        Device->Media.BlockSize = (UINT32)1 << Lbads;       // Media+0x0c
    }
    Device->Media.LastBlock                      = NamespaceData->Nsze - 1; // Media+0x18
    Device->Media.LogicalBlocksPerPhysicalBlock  = 1;                        // Media+0x28
    Device->Media.LowestAlignedLba               = 1;                        // Media+0x20
    // 注意：驱动未检查 Lbads 范围 / LbaFmtIdx 是否 <= Nlbaf；对正常设备 Lbads=9 或 12。

    // 6) BlockIo (Rev 2) / BlockIo2 函数指针
    Device->BlockIo.Revision    = EFI_BLOCK_IO_PROTOCOL_REVISION2; // 0x00020001，Device+0x70
    Device->BlockIo.Media       = &Device->Media;                  // +0x78
    Device->BlockIo.Reset       = NvmeBlockIoReset;                // +0x80 = 0x2d20
    Device->BlockIo.ReadBlocks  = NvmeBlockIoReadBlocks;           // +0x88 = 0x2d8c
    Device->BlockIo.WriteBlocks = NvmeBlockIoWriteBlocks;          // +0x90 = 0x2e7c
    Device->BlockIo.FlushBlocks = NvmeBlockIoFlushBlocks;          // +0x98 = 0x2f6c

    Device->BlockIo2.Media         = &Device->Media;               // Device+0xa0
    Device->BlockIo2.Reset         = NvmeBlockIoResetEx;           // +0xa8 = 0x303c
    Device->BlockIo2.ReadBlocksEx  = NvmeBlockIoReadBlocksEx;      // +0xb0 = 0x3100
    Device->BlockIo2.WriteBlocksEx = NvmeBlockIoWriteBlocksEx;     // +0xb8 = 0x3240
    Device->BlockIo2.FlushBlocksEx = NvmeBlockIoFlushBlocksEx;     // +0xc0 = 0x3380
    InitializeListHead (&Device->AsyncQueue);                      // Device+0x108

    // 7) StorageSecurity 函数指针（是否安装取决于 Oacs）
    Device->StorageSecurity.ReceiveData = NvmeStorageSecurityReceiveData; // Device+0xf8 = 0x3524
    Device->StorageSecurity.SendData    = NvmeStorageSecuritySendData;    // +0x100 = 0x35c0

    // 8) DiskInfo：直接拷贝 .data 模板 0x4f78（0x30 字节）到 Device+0xc8
    CopyMem (&Device->DiskInfo, &gNvmExpressDiskInfoTemplate /*0x4f78*/, 0x30);

    // 9) 把 Identify Namespace 结果复制到 Device->NamespaceData（Device+0x1c0，0x1000 字节）
    CopyMem (&Device->NamespaceData, NamespaceData, 0x1000);

    // 10) 构造 namespace 设备路径节点并追加到父设备路径
    Status = Private->Passthru.BuildDevicePath (&Private->Passthru, NamespaceId, &NewDevicePathNode);
    if (EFI_ERROR (Status)) goto Exit;
    DevicePath = AppendDevicePathNode (Private->ParentDevicePath, NewDevicePathNode);
    if (DevicePath == NULL) { Status = EFI_OUT_OF_RESOURCES; goto Exit; }

    // 11) 若这个完整设备路径已存在 → 该 namespace 已被枚举过，跳过
    DeviceHandle = NULL;
    RemainingDevicePath = DevicePath;
    Status = gBS->LocateDevicePath (&gEfiDevicePathProtocolGuid, &RemainingDevicePath, &DeviceHandle); // gBS+0xb8
    if (!EFI_ERROR (Status) && DeviceHandle != NULL && IsDevicePathEnd (RemainingDevicePath)) {
        Status = EFI_ALREADY_STARTED;
        gBS->FreePool (DevicePath);
        goto Exit;
    }
    Device->DevicePath = DevicePath; // +0x20

    // 12) 在 child handle 上安装 DevicePath + BlockIo + BlockIo2 + DiskInfo
    Device->DeviceHandle = NULL;
    Status = gBS->InstallMultipleProtocolInterfaces (
                 &Device->DeviceHandle,
                 &gEfiDevicePathProtocolGuid, Device->DevicePath,
                 &gEfiBlockIoProtocolGuid,     &Device->BlockIo,
                 &gEfiBlockIo2ProtocolGuid,    &Device->BlockIo2,
                 &gEfiDiskInfoProtocolGuid,    &Device->DiskInfo,
                 NULL);
    if (EFI_ERROR (Status)) goto Exit;

    // 13) 若控制器支持 Security Send/Receive（Oacs bit0），再安装 StorageSecurity
    if ((Private->ControllerData->Oacs & 0x0001) != 0) { // [ControllerData + 0x100]
        Status = gBS->InstallProtocolInterface (
                     &Device->DeviceHandle,
                     &gEfiStorageSecurityCommandProtocolGuid, // 0x4f00
                     EFI_NATIVE_INTERFACE /*0*/,
                     &Device->StorageSecurity);               // Device+0xf8
        if (EFI_ERROR (Status)) {
            gBS->UninstallMultipleProtocolInterfaces (
                 &Device->DeviceHandle,
                 &gEfiDevicePathProtocolGuid, Device->DevicePath,
                 &gEfiBlockIoProtocolGuid,     &Device->BlockIo,
                 &gEfiBlockIo2ProtocolGuid,    &Device->BlockIo2,
                 &gEfiDiskInfoProtocolGuid,    &Device->DiskInfo,
                 NULL);
            goto Exit;
        }
    }

    // 14) 建立 ControllerHandle ↔ ChildHandle 父子打开关系
    gBS->OpenProtocol (Private->ControllerHandle,
                       &gEfiNvmExpressPassThruProtocolGuid, // 0x4eb0
                       &DummyInterface, Private->DriverBindingHandle,
                       Device->DeviceHandle, EFI_OPEN_PROTOCOL_BY_CHILD_CONTROLLER /*8*/);
    // 返回值未检查

    // 15) 生成 ModelName（自定义实现，见 3.3.3）
    BuildModelName (Device->ModelName /* Device+0x120, CHAR16[80] */, Private->ControllerData);

    // 16) 为 child 建立 ComponentName 字符串表
    AddUnicodeString2 ("eng", gNvmExpressComponentName.SupportedLanguages /*0x5020*/,
                       &Device->ControllerNameTable /* Device+0x28 */, Device->ModelName, TRUE);
    AddUnicodeString2 ("en",  gNvmExpressComponentName2.SupportedLanguages /*0x5024*/,
                       &Device->ControllerNameTable, Device->ModelName, FALSE);

Exit:
    if (NamespaceData != NULL) gBS->FreePool (NamespaceData);
    if (NewDevicePathNode != NULL) gBS->FreePool (NewDevicePathNode);
    if (EFI_ERROR (Status) && Device != NULL && Device->DevicePath != NULL) {
        gBS->FreePool (Device->DevicePath);
    }
    if (EFI_ERROR (Status) && Device != NULL) gBS->FreePool (Device);
    return Status;
}
```

易忽略细节：

- **Ncap 检查**：`NamespaceData->Ncap == 0` 被视为未激活 namespace，返回 `EFI_DEVICE_ERROR` 且不建 child；外层循环忽略该错误继续下一个 NSID。
- **重复路径检测**：`LocateDevicePath` 用完整路径（父设备路径 + 新节点）查找；若返回的 handle 非空且剩余路径恰好到达 End 节点，说明已存在该 namespace 设备，返回 `EFI_ALREADY_STARTED`；此时 `DevicePath` 是刚 `AllocatePool` 出来的，立即 `FreePool`。
- **StorageSecurity 条件**：`(ControllerData->Oacs & 1) != 0`；安装失败会回滚卸载刚装的 4 个协议，但已创建的 child handle 本身留在 handle 数据库中（空 handle）。
- **`OpenProtocol(..., BY_CHILD_CONTROLLER)` 返回值被忽略**：若失败，child 与控制器之间的父子打开关系缺失，会影响到 Stop/GetControllerName 对 child 的识别。
- **`Device->NamespaceData` 整块复制 4096 字节**：使 `DiskInfo->Identify` 无需重新发命令，直接从内存拷贝。
- **两个 `AddUnicodeString2` 调用**：`eng` 用 `gNvmExpressComponentName.SupportedLanguages`（0x5020 `"eng"`），`en` 用 `gNvmExpressComponentName2.SupportedLanguages`（0x5024 `"en"`）。尽管 CN2 协议没安装，但它的字符串指针仍被用于给 `en` 语言键，这与上游 `NvmExpress.c` 一致。
- **错误传播**：`Start` 的枚举循环忽略 `EnumerateNvmeDevNamespace` 的返回值。

#### 3.3.3 自定义 `ModelName` 生成（二进制 vs 上游）

二进制在 `0x7c5..0x876`（Enumerate 内联段）中实现：

```c
CHAR16 *p = Device->ModelName; // Device+0x120，80 个 CHAR16（160 字节）

// 1) 取 Mn（Identify Controller + 0x18，最多 40 字节）
len = 0;
while (len < 40 && ControllerData->Mn[len] != 0) len++;
while (len > 0 && ControllerData->Mn[len - 1] == 0x20 /*' '*/) len--;
for (i = 0; i < len; i++) *p++ = (CHAR16)(UINT8)ControllerData->Mn[i]; // ASCII → UTF-16

// 2) 分隔符（空格）
*p++ = (CHAR16)' ';

// 3) 取 Sn（Identify Controller + 0x04，最多 20 字节）
len = 0;
while (len < 20 && ControllerData->Sn[len] != 0) len++;
while (len > 0 && ControllerData->Sn[len - 1] == 0x20) len--;
for (i = 0; i < len; i++) *p++ = (CHAR16)(UINT8)ControllerData->Sn[i];

// 4) 终止
*p = 0;
```

即结果为 `"<Model Number> <Serial Number>"`（Mn 在前、Sn 在后，中间一个空格，尾部空格被 trim）。

上游（2018-01-23 快照）为：

```c
Sn[20] = 0; Mn[40] = 0;
UnicodeSPrintAsciiFormat (Device->ModelName, sizeof(Device->ModelName),
                          "%a-%a-%x", Sn, Mn, NamespaceData->Eui64);
// 即 "<Sn>-<Mn>-<Eui64 hex>"
```

当前最新 EDK2 用 `"%a-%a-%lx"`。对比可见二进制：

- 只用 Mn/Sn，**Mn 在前**，空格分隔；
- **不包含 Eui64**；
- 不用 `UnicodeSPrintAsciiFormat`/PrintLib，手写 ASCII→UTF-16，因此镜像里没有格式字符串、也不用链接 PrintLib；
- 对字段尾部 0x20 空格做了 trim。

这是本镜像除 `PollMem` 外第二明显的非上游定制点。

#### 3.3.4 多 namespace 扫描（DiscoverAllNamespaces / GetNextNamespace / GetNamespace / BuildDevicePath）

**全量扫描**（Start 内联 `DiscoverAllNamespaces`）：

```c
NamespaceId = 0xFFFFFFFF;
while (TRUE) {
    Status = Private->Passthru.GetNextNamespace (&Private->Passthru, &NamespaceId);
    if (EFI_ERROR (Status)) break;
    EnumerateNvmeDevNamespace (Private, NamespaceId); // 错误被忽略
}
```

**`NvmExpressGetNextNamespace` @ `0x4334`**：

```c
if (This == NULL || NamespaceId == NULL) return EFI_INVALID_PARAMETER;
Private = CR(This, NVME_CONTROLLER_PRIVATE_DATA, Passthru, 'NVME');

if (*NamespaceId == 0xFFFFFFFF) {
    NextNamespaceId = 1;
    NamespaceData = AllocateZeroPool (0x1000);
    if (NamespaceData == NULL) return EFI_NOT_FOUND;
    Status = NvmeIdentifyNamespace (Private, 1, NamespaceData);
    if (EFI_ERROR (Status)) goto Done;
    *NamespaceId = 1;
} else {
    if (*NamespaceId > Private->ControllerData->Nn)   // ControllerData+0x204
        return EFI_INVALID_PARAMETER;
    NextNamespaceId = *NamespaceId + 1;
    if (NextNamespaceId > Private->ControllerData->Nn)
        return EFI_NOT_FOUND;
    NamespaceData = AllocateZeroPool (0x1000);
    if (NamespaceData == NULL) return EFI_NOT_FOUND;
    Status = NvmeIdentifyNamespace (Private, NextNamespaceId, NamespaceData);
    if (EFI_ERROR (Status)) goto Done;
    *NamespaceId = NextNamespaceId;
}
Done:
    if (NamespaceData != NULL) FreePool (NamespaceData);
    return Status;
```

- **NSID 遍历方式**：严格从 1 到 `ControllerData->Nn` 逐个 `Identify Namespace (CNS=0)`；每次调用都新分配 4 KB 临时缓冲。
- **活跃判定**：`GetNextNamespace` 本身**不检查 Ncap**，Identify 命令成功就返回该 NSID；真正判断在 `EnumerateNvmeDevNamespace` 的 `Ncap == 0`。
- **扫描停止条件**：如果某个 NSID 的 Identify 命令本身失败（控制器返回 NVMe 错误状态），`GetNextNamespace` 返回错误、外层循环 `break`，**后续 NSID 不再探测**。对正常控制器，所有 `1..Nn` 上的 Identify Namespace 都应成功（inactive 返回 Ncap=0），所以可完整遍历；对行为不规范的固件，可能漏掉后面的 namespace。
- **命令次数**：每个 active NSID 在枚举阶段至少 3 次 Identify Namespace：`GetNextNamespace` 1 次 + `EnumerateNvmeDevNamespace` 1 次 + `BuildDevicePath` 1 次；inactive NSID 为 2 次。
- 上游的 `GetNextNamespace` 分配失败返回 `EFI_NOT_FOUND`（有点怪，但二进制确实用 `0x800000000000000e`，与上游一致）。

**`NvmExpressGetNamespace` @ `0x4430`**：

```c
if (This == NULL || DevicePath == NULL || NamespaceId == NULL)
    return EFI_INVALID_PARAMETER;
if (DevicePath->Type != 3 /*MESSAGING_DEVICE_PATH*/) return EFI_UNSUPPORTED;
if (DevicePath->SubType != 0x17 /*MSG_NVME_NAMESPACE_DP*/) return EFI_UNSUPPORTED;
if (DevicePathNodeLength(DevicePath) != 16) return EFI_NOT_FOUND;
Id = *(UINT32 *)((UINT8 *)DevicePath + 4);
if (Id == 0 || Id > Private->ControllerData->Nn) return EFI_NOT_FOUND;
*NamespaceId = Id;
return EFI_SUCCESS;
```

- 设备路径节点类型必须 `Type=3`（Messaging Device Path）、`SubType=0x17`（NVMe Namespace）；长度必须 16；NSID 必须 `1..Nn`。否则分别返回 `EFI_UNSUPPORTED` / `EFI_NOT_FOUND`。

**`NvmExpressBuildDevicePath` @ `0x4490`**：

- 参数校验：`This == NULL || DevicePath == NULL` → `EFI_INVALID_PARAMETER`；`NamespaceId == 0 || NamespaceId > Nn` → `EFI_NOT_FOUND`。
- 分配 16 字节节点并清零；写：
  - `dword @0x00 = 0x00101703`（小端字节 `03 17 10 00` → Type=3, SubType=0x17, Length=0x0010）
  - `dword @0x04 = NamespaceId`
- 再分配 4 KB，调用 `NvmeIdentifyNamespace` 取 `Eui64`（`[NamespaceData+0x78]`），写入 `Node+0x08`；成功后把节点指针写入 `*DevicePath`。
- 若 Identify 失败则释放节点并返回该错误；分配失败返回 `EFI_OUT_OF_RESOURCES`。
- 该节点就是 `NVME_NAMESPACE_DEVICE_PATH`（16 字节：4 字节 DevicePath 头 + 4 字节 NamespaceId + 8 字节 Eui64）。

#### 3.3.5 PassThru 成员函数一览

| `EFI_NVM_EXPRESS_PASS_THRU_PROTOCOL` 成员 | 在 Passthru 结构中的偏移 | 在 Private 中的偏移 | 函数地址 | 名称 |
|---|---|---|---|---|
| `Mode` | +0x00 | Private+0x48 | `&Private->PassThruMode`（Private+0x38，模板 0x4f60 的拷贝） | — |
| `PassThru` | +0x08 | Private+0x50 | `0x3890` | `NvmExpressPassThru` |
| `GetNextNamespace` | +0x10 | Private+0x58 | `0x4334` | `NvmExpressGetNextNamespace` |
| `BuildDevicePath` | +0x18 | Private+0x60 | `0x4490` | `NvmExpressBuildDevicePath` |
| `GetNamespace` | +0x20 | Private+0x68 | `0x4430` | `NvmExpressGetNamespace` |

---

### 3.4 队列与命令执行

#### 3.4.1 队列数据结构（SQE/CQE）与软件状态

**NVME_SQ（64 字节 SQE，`0x40`）**：

| 偏移 | 字段 | 宽度 | 说明 |
|---|---|---|---|
| `0x00` | `Opc` | 1 | Command Opcode（Admin: 6 Identify, 5 Create IO CQ, 1 Create IO SQ, 0x82 Security Receive, 0x81 Security Send；I/O: 0 Flush, 1 Write, 2 Read） |
| `0x01` | `Fuse` | 1 | Fused Operation（取 `NvmeCmd->Cdw0.FusedOperation`，本驱动总是 0） |
| `0x02` | `Cid` | 2 | Command Identifier，来自 `Private->Cid[QueueId]++`（u16，每队列独立） |
| `0x04` | `Nsid` | 4 | Namespace Identifier |
| `0x08` | `Rsvd2` / `Cdw2-3` | 8 | 当 `Flags` 有 `CDW2_VALID`/`CDW3_VALID` 时填入 `Cdw2 | (Cdw3 << 32)`；否则 0 |
| `0x10` | `Mptr` | 8 | Metadata 物理地址（MetadataBuffer 经 Map 后填） |
| `0x18` | `Prp[0]` | 8 | 数据起始物理地址（初始为 `TransferBuffer`，Map 后替换为 `PhyAddr`） |
| `0x20` | `Prp[1]` | 8 | 第二段物理地址或 PRP List 物理地址 |
| `0x28` | `Cdw10` | 4 | 当 `CDW10_VALID` 时填 `NvmeCmd->Cdw10` |
| `0x2c` | `Cdw11` | 4 | `CDW11_VALID` |
| `0x30` | `Cdw12` | 4 | `CDW12_VALID` |
| `0x34` | `Cdw13` | 4 | `CDW13_VALID` |
| `0x38` | `Cdw14` | 4 | `CDW14_VALID` |
| `0x3c` | `Cdw15` | 4 | `CDW15_VALID`（二进制用 `Flags` 符号位 < 0 判断 bit7） |

**NVME_CQ（16 字节 CQE，`0x10`）**：

| 偏移 | 字段 | 宽度 | 说明 |
|---|---|---|---|
| `0x00` | `Dword0` | 4 | Command Specific（DW0） |
| `0x04` | `Rsvd1` | 4 | 保留 |
| `0x08` | `Sqhd` | 2 | Submission Queue Head Pointer（异步路径用它更新 `Private->AsyncSqHead`） |
| `0x0a` | `Sqid` | 2 | Submission Queue Identifier（断言用；二进制未实际校验） |
| `0x0c` | `Cid` | 2 | Command Identifier（异步路径按它匹配 `NPAR->CommandId`） |
| `0x0e` | `Status` | 2 | bit0 = Phase Tag（P）；bits 8:1 = Status Field（SC）；bits 11:9 = Status Code Type（SCT）；二进制用 `& 0x1FE` 和 `& 0xE00` 判非零 |

**软件队列状态**（都在 Private 中）：

- `SqBuffer[3] @0x88`（CPU 虚拟 SQ 数组），`CqBuffer[3] @0xa0`，`SqBufferPciAddr[3] @0xb8`（设备物理 SQ 数组），`CqBufferPciAddr[3] @0xd0`；
- `SqTdbl[3] @0xe8`（每个 `NVME_SQTDBL` 4 字节：`Sqt` u16 + 保留 u16），`CqHdbl[3] @0xf4`；
- `AsyncSqHead @0x100`（u16），`Pt[3] @0x102`（每个队列的期望 Phase Tag），`Cid[3] @0x106`（u16）；
- 补齐/边界：`SqTdbl[2]` 位于 `0xe8 + 2*4 = 0xf0`，`CqHdbl[2]` 位于 `0xf4 + 2*4 = 0xfc`，`Pt[2]` 位于 `0x104`——在 ProcessAsyncTaskList 中都能看到这些具体偏移。
- 队列选择规则（`NvmExpressPassThru`）：
  - `Packet->QueueType == 0 (NVME_ADMIN_QUEUE)` → `QueueId = 0`；
  - `QueueType == 1` 且 `Event == NULL` → `QueueId = 1`（同步 I/O）；
  - `QueueType == 1` 且 `Event != NULL` → `QueueId = 2`（异步 I/O）；提交前检查 SQ2 是否满：`((SqTdbl[2].Sqt + 1) & 0x3F) == AsyncSqHead` → 返回 `EFI_NOT_READY (0x6)`；
  - `QueueType >= 2` → `EFI_INVALID_PARAMETER`。

#### 3.4.2 `NvmExpressPassThru` @ `0x3890` —— 驱动里最复杂的函数

伪代码（按 `0x3890..0x4334` 整理；关键顺序与错误码均与二进制一致）：

```c
EFI_STATUS EFIAPI NvmExpressPassThru (
    EFI_NVM_EXPRESS_PASS_THRU_PROTOCOL *This,
    UINT32 NamespaceId,
    EFI_NVM_EXPRESS_PASS_THRU_COMMAND_PACKET *Packet,
    EFI_EVENT Event OPTIONAL)
{
    NVME_CONTROLLER_PRIVATE_DATA *Private = CR(This, ..., Passthru, 'NVME');
    EFI_STATUS Status = EFI_SUCCESS, PreviousStatus;
    NVME_SQ *Sq; NVME_CQ *Cq;
    UINT16 QueueId;
    UINT32 Bytes;
    UINT16 Offset;
    EFI_PCI_IO_PROTOCOL_OPERATION Flag;
    EFI_PHYSICAL_ADDRESS PhyAddr;
    VOID *MapData = NULL, *MapMeta = NULL, *MapPrpList = NULL;
    UINTN MapLength;
    UINT64 *Prp = NULL;
    VOID *PrpListHost = NULL;
    UINTN PrpListNo = 0;
    EFI_EVENT TimerEvent = NULL;
    UINT32 Data;

    // ---------- 1. 参数校验 ----------
    if (This == NULL || Packet == NULL) return EFI_INVALID_PARAMETER;
    if (Packet->NvmeCmd == NULL || Packet->NvmeCompletion == NULL) return EFI_INVALID_PARAMETER;
    if (Packet->QueueType >= 2) return EFI_INVALID_PARAMETER; // 只允许 0/1

    UINT32 Attributes = This->Mode->Attributes;  // 0x0F
    if ((Attributes & (PHYSICAL|LOGICAL)) == 0) return EFI_INVALID_PARAMETER; // (Attributes & 3)==0
    UINT32 IoAlign = This->Mode->IoAlign;        // 8
    if (IoAlign != 0 &&
        (((UINTN)Packet->TransferBuffer & (IoAlign - 1)) != 0 ||
         ((UINTN)Packet->MetadataBuffer & (IoAlign - 1)) != 0))
        return EFI_INVALID_PARAMETER;

    // NamespaceId 必须 <= Nn 或为 0xFFFFFFFF（广播/控制器级）
    if (NamespaceId > Private->ControllerData->Nn && NamespaceId != 0xFFFFFFFF)
        return EFI_INVALID_PARAMETER;

    // Mdts 限流：最大传输长度 = (1 << Mdts) * (1 << (Mpsmin + 12))
    if (Private->ControllerData->Mdts != 0) {
        UINT32 MaxTransLen = (1U << Mdts) * (1U << (Mpsmin + 12)); // Mpsmin = (Cap >> 48) & 0xF（Private+0x112 低 4 位）
        if (Packet->TransferLength > MaxTransLen) {
            Packet->TransferLength = MaxTransLen;
            return EFI_BAD_BUFFER_SIZE;
        }
    }

    // ---------- 2. 队列选择与指针 ----------
    if (Packet->QueueType == NVME_ADMIN_QUEUE) QueueId = 0;
    else if (Event == NULL) QueueId = 1;
    else {
        QueueId = 2;
        if (((Private->SqTdbl[2].Sqt + 1) & 0x3F) == Private->AsyncSqHead)
            return EFI_NOT_READY;
    }
    Sq = Private->SqBuffer[QueueId] + Private->SqTdbl[QueueId].Sqt; // SQE 64B
    Cq = Private->CqBuffer[QueueId] + Private->CqHdbl[QueueId].Cqh; // CQE 16B

    if (Packet->NvmeCmd->Nsid != NamespaceId) return EFI_INVALID_PARAMETER;

    // ---------- 3. 构造 SQE ----------
    ZeroMem (Sq, 0x40);
    Sq->Opc  = (UINT8)Packet->NvmeCmd->Cdw0.Opcode;
    Sq->Fuse = (UINT8)Packet->NvmeCmd->Cdw0.FusedOperation;
    Sq->Cid  = Private->Cid[QueueId]++;
    Sq->Nsid = Packet->NvmeCmd->Nsid;
    Sq->Prp[0] = (UINT64)(UINTN)Packet->TransferBuffer;
    // Psdt/SGL 不支持：SQE 被清零，驱动没有任何设置 SGL 描述符的代码，也没有显式检查 Psdt。

    // ---------- 4. 数据缓冲区映射（DMA Map）----------
    // 需要映射的条件（2018-01-23 后上游逻辑）：
    //   ((Opcode & 3) != 0) &&
    //   !(QueueType == Admin && (Opcode == 0x01 /*CRIOSQ*/ || Opcode == 0x05 /*CRIOCQ*/))
    // 即读(2)/写(1)等有数据传输的命令要 Map；Admin 的 Create IO SQ(1)/CQ(5) 例外，
    // 因为它们的缓冲区是驱动预先 AllocateBuffer+CommonBuffer 映射好的队列页（无需再 Map）。
    if (need_map(Sq->Opc, Packet->QueueType)) {
        if (Packet->TransferLength == 0 || Packet->TransferBuffer == NULL)
            return EFI_INVALID_PARAMETER; // 旧版检查（2018-10 之后上游才改为允许 len=0/未映射）

        // 读方向：Opcode bit0=1（Read/Receive）→ BusMasterRead；
        // 写方向：Opcode bit0=0（Write/Send）→ BusMasterWrite
        Flag = (Sq->Opc & 1) ? EfiPciIoOperationBusMasterRead    /*0*/
                             : EfiPciIoOperationBusMasterWrite   /*1*/;
        MapLength = Packet->TransferLength;
        Status = PciIo->Map (PciIo, Flag, Packet->TransferBuffer,
                             &MapLength, &PhyAddr, &MapData); // PciIo vtable+0x48
        if (EFI_ERROR (Status) || Packet->TransferLength != MapLength) {
            // 二进制在 0x3bed 直接返回 EFI_OUT_OF_RESOURCES（不经过 EXIT 清理；
            // 若 Map 成功但长度不匹配，MapData 不会被 Unmap，属于上游同源的清理缺陷）
            return EFI_OUT_OF_RESOURCES;
        }
        Sq->Prp[0] = PhyAddr;
        Sq->Prp[1] = 0;

        if (Packet->MetadataLength != 0 && Packet->MetadataBuffer != NULL) {
            MapLength = Packet->MetadataLength;
            Status = PciIo->Map (PciIo, Flag, Packet->MetadataBuffer,
                                 &MapLength, &PhyAddr, &MapMeta);
            if (EFI_ERROR (Status) || Packet->MetadataLength != MapLength) {
                if (MapData != NULL) PciIo->Unmap (PciIo, MapData); // 0x3be2：只 Unmap 了数据缓冲
                return EFI_OUT_OF_RESOURCES; // 不经过 EXIT；若 MapMeta 已建立则此处不会 Unmap 它
            }
            Sq->Mptr = PhyAddr;
        }
    }

    // ---------- 5. PRP1/PRP2/PRP List 构造 ----------
    Offset = ((UINT16)Sq->Prp[0]) & 0xFFF;   // 首地址页内偏移
    Bytes  = Packet->TransferLength;

    if ((Offset + Bytes) > 0x2000) {         // 跨超过 2 个页 → 需要 PRP List
        PhyAddr = (Sq->Prp[0] + 0x1000) & ~0xFFFULL; // 第二页起始物理地址
        // 内联 NvmeCreatePrpList(PciIo, PhyAddr,
        //     EFI_SIZE_TO_PAGES(Offset + Bytes) - 1, &PrpListHost, &PrpListNo, &MapPrpList)
        // ——详细算法见 3.4.3
        Prp = NvmeCreatePrpList (...);
        if (Prp == NULL) goto EXIT;          // ⚠ 此处 Status 仍是 EFI_SUCCESS（bug，见 6.4）
        Sq->Prp[1] = (UINT64)(UINTN)Prp;
    } else if ((Offset + Bytes) > 0x1000) {  // 跨 2 页但不超过 2 页 → Prp[1] 直接填第二页
        Sq->Prp[1] = (Sq->Prp[0] + 0x1000) & ~0xFFFULL;
    }
    // 否则单页/空传输：Prp[1] 保持 0

    // ---------- 6. 填充 CDW2/3 与 CDW10..15（按 Flags 位）----------
    if (Flags & CDW2_VALID /*0x01*/)  Sq->Rsvd2  = (UINT64)Cmd->Cdw2;
    if (Flags & CDW3_VALID /*0x02*/)  Sq->Rsvd2 |= (UINT64)Cmd->Cdw3 << 32;
    if (Flags & CDW10_VALID /*0x04*/) Sq->Payload.Raw.Cdw10 = Cmd->Cdw10; // Sq+0x28
    if (Flags & CDW11_VALID /*0x08*/) Sq->Payload.Raw.Cdw11 = Cmd->Cdw11;
    if (Flags & CDW12_VALID /*0x10*/) Sq->Payload.Raw.Cdw12 = Cmd->Cdw12;
    if (Flags & CDW13_VALID /*0x20*/) Sq->Payload.Raw.Cdw13 = Cmd->Cdw13;
    if (Flags & CDW14_VALID /*0x40*/) Sq->Payload.Raw.Cdw14 = Cmd->Cdw14;
    if (Flags & CDW15_VALID /*0x80*/) Sq->Payload.Raw.Cdw15 = Cmd->Cdw15;

    // ---------- 7. 更新 SQ tail 并敲 SQ doorbell ----------
    if (Event != NULL && QueueId != 0)
        Private->SqTdbl[QueueId].Sqt = (Private->SqTdbl[QueueId].Sqt + 1) & 0x3F; // 异步 SQ 0..63
    else
        Private->SqTdbl[QueueId].Sqt ^= 1; // admin/同步队列只有 2 项，0/1 翻转

    // doorbell 写：Width=Uint32, Bar=0, Offset=0x1000+2*Q*(4<<Dstrd), Count=1, Data=&SqTdbl[Q]
    Status = PciIo->Mem.Write (PciIo, EfiPciIoWidthUint32, 0,
                               NVME_SQTDBL_OFFSET(QueueId, Private->Cap.Dstrd),
                               1, &Private->SqTdbl[QueueId]);
    if (EFI_ERROR (Status)) goto EXIT;

    // ---------- 8a. 异步路径：入队后立即返回 ----------
    if (Event != NULL && QueueId != 0) {
        NVME_PASS_THRU_ASYNC_REQ *AsyncRequest = AllocateZeroPool (0x58);
        if (AsyncRequest == NULL) { Status = EFI_DEVICE_ERROR; goto EXIT; }
        AsyncRequest->Signature     = SIGNATURE_32('N','P','A','R'); // 'NPAR'
        AsyncRequest->Packet        = Packet;            // +0x18
        AsyncRequest->CommandId     = Sq->Cid;           // +0x20 (u16)
        AsyncRequest->MapPrpList    = MapPrpList;        // +0x28
        AsyncRequest->PrpListNo     = PrpListNo;         // +0x30
        AsyncRequest->PrpListHost   = PrpListHost;       // +0x38
        AsyncRequest->MapData       = MapData;           // +0x40
        AsyncRequest->MapMeta       = MapMeta;           // +0x48
        AsyncRequest->CallerEvent   = Event;             // +0x50
        OldTpl = gBS->RaiseTPL (TPL_NOTIFY /*16*/);      // gBS+0x18
        InsertTailList (&Private->AsyncPassThruQueue, &AsyncRequest->Link); // +0x128
        gBS->RestoreTPL (OldTpl);                        // gBS+0x20
        return EFI_SUCCESS; // 注意：直接返回，不执行 EXIT 清理（映射/PRP 由收割路径释放）
    }

    // ---------- 8b. 同步路径：定时器 + 轮询 Phase Tag ----------
    Status = gBS->CreateEvent (EVT_TIMER /*0x80000000*/, TPL_CALLBACK /*8*/,
                               NULL, NULL, &TimerEvent); // gBS+0x50
    if (EFI_ERROR (Status)) goto EXIT;
    Status = gBS->SetTimer (TimerEvent, TimerRelative /*2*/, Packet->CommandTimeout); // gBS+0x58
    if (EFI_ERROR (Status)) goto EXIT;

    // 轮询：先看 CQE 的 Phase 是否与期望 Pt[QueueId] 不同；不同 → 已完成
    //       相同 → CheckEvent(Timer)；CheckEvent 返回 EFI_NOT_READY (<0) 则继续轮询
    //       CheckEvent 返回成功 (0) = 定时器到期 → 保持 EFI_TIMEOUT，进入超时路径
    Status = EFI_TIMEOUT;
    while (TRUE) {
        if ((Cq->Status & 1) != Private->Pt[QueueId]) { Status = EFI_SUCCESS; break; }
        if (!EFI_ERROR (gBS->CheckEvent (TimerEvent))) break; // 定时器到期 → 超时
    }

    if (Status == EFI_TIMEOUT) { // 超时
        // 暂停 1 ms 异步定时器，防止在重置过程中继续推进异步队列
        if (EFI_ERROR (gBS->SetTimer (Private->TimerEvent, TimerCancel /*0*/, 0))) goto EXIT;
        Status = NvmeControllerInit (Private); // 重置控制器以中止未完成命令
        if (!EFI_ERROR (Status)) {
            Status = AbortAsyncPassThruTasks (Private); // 内联：把队列中的异步任务置错并通知
            if (!EFI_ERROR (Status)) {
                Status = gBS->SetTimer (Private->TimerEvent, TimerPeriodic /*1*/,
                                        EFI_TIMER_PERIOD_MILLISECONDS(1) /*0x2710*/);
                if (!EFI_ERROR (Status)) Status = EFI_TIMEOUT;
            }
        } else {
            Status = EFI_DEVICE_ERROR;
        }
        goto EXIT;
    }

    // 完成状态判定（CQE Status 的 SCT/SC）
    if ((Cq->Status & 0xE00) == 0 && (Cq->Status & 0x1FE) == 0) {
        Status = EFI_SUCCESS;
    } else {
        Status = EFI_DEVICE_ERROR;
        if (Packet->NvmeCompletion != (EFI_NVM_EXPRESS_COMPLETION *)Cq) {
            // 注意：2018-10-18 之前上游只在错误路径把 CQE 拷给调用者；成功路径不拷贝！
            CopyMem (Packet->NvmeCompletion, Cq, 0x10);
        }
    }

    // 更新 CQ head 并敲 CQ head doorbell
    if ((Private->CqHdbl[QueueId].Cqh ^= 1) == 0)
        Private->Pt[QueueId] ^= 1; // 2 项 CQ：0→1→0 时翻转 phase

    PreviousStatus = Status;
    Status = PciIo->Mem.Write (PciIo, EfiPciIoWidthUint32, 0,
                               NVME_CQHDBL_OFFSET(QueueId, Private->Cap.Dstrd),
                               1, &Private->CqHdbl[QueueId]);
    // 上一个错误优先：doorbell 写失败不覆盖命令本身的错误
    Status = EFI_ERROR (PreviousStatus) ? PreviousStatus : Status;

    // Admin 队列：若 Event != NULL，则在这里 SignalEvent（Admin 不支持非阻塞提交）
    if (Event != NULL) {
        // 注意：只有 QueueId==0 才可能走到这里（QueueId!=0 且 Event!=NULL 已在 8a 返回）
        gBS->SignalEvent (Event); // gBS+0x68
    }

EXIT:
    if (MapData    != NULL) PciIo->Unmap (PciIo, MapData);    // PciIo+0x50
    if (MapMeta    != NULL) PciIo->Unmap (PciIo, MapMeta);
    if (MapPrpList != NULL) PciIo->Unmap (PciIo, MapPrpList);
    if (Prp / PrpListHost != NULL) PciIo->FreeBuffer (PciIo, PrpListNo, PrpListHost); // PciIo+0x60
    if (TimerEvent != NULL) gBS->CloseEvent (TimerEvent);     // gBS+0x70
    return Status;
}
```

**关键点解释**：

1. **为什么 `Create IO SQ/CQ` 命令不需要 Map 数据缓冲区，而 `NVM Write (opcode 1)` 需要？**
   - Admin `Create I/O Submission Queue` 的 opcode 是 `0x01`（`NVME_ADMIN_CRIOSQ_CMD`），`Create I/O Completion Queue` 是 `0x05`（`NVME_ADMIN_CRIOCQ_CMD`）；它们的 transfer buffer 是驱动在 `NvmeControllerInit` 里已经用 `PciIo->AllocateBuffer + Map(CommonBuffer)` 映射好的 4 KB 页（`SqBufferPciAddr[Index]` / `CqBufferPciAddr[Index]`），所以不能再 Map，否则会重复映射/破坏地址。
   - NVM 命令集的 `Write` opcode 也是 `0x01`——2018-01 之前上游条件只判断 `Opc != 1 && Opc != 5`，会误把 NVM Write 也跳过映射，导致写到错误地址。2018-01-23 的修复（commit `748cd9a680`）把条件改成“仅当 `QueueType == NVME_ADMIN_QUEUE` 时才豁免 opcode 1/5”。二进制 `0x3a45..0x3a5d` 正是这个逻辑：`(Opc & 3) != 0 && !(QueueType == 0 && ((Opc - 1) & 0xFB) == 0)`。这是判定源码年代的关键证据之一。
2. **方向选择**：二进制计算 `Flag = (Opc & 1) ? EfiPciIoOperationBusMasterRead : EfiPciIoOperationBusMasterWrite`（`r13b = ~opc & 1`）。按 EDK2/UEFI 定义，`BusMasterRead`（值 0）表示设备从系统内存读（host→device），`BusMasterWrite`（值 1）表示设备向系统内存写（device→host）。因此：
   - NVMe Read（opcode 2，bit0=0）→ `BusMasterWrite`：控制器把读出的数据写入主机 Buffer；
   - NVMe Write（opcode 1，bit0=1）→ `BusMasterRead`：控制器从主机 Buffer 读取要写的数据；
   - Security Send（0x81，bit0=1）→ `BusMasterRead`；Security Receive（0x82，bit0=0）→ `BusMasterWrite`。
   与 NVMe 命令的数据方向完全一致。
3. **PRP 规则**：
   - 如果 `页内偏移 + 长度 <= 0x1000`（不跨页）→ `Prp[0]` 指向映射后的物理地址即可，`Prp[1]=0`。
   - 如果 `> 0x1000` 但 `<= 0x2000`（跨一页，但第二段小于一页）→ `Prp[1] = (Prp[0] + 0x1000) & ~0xFFF`，即第二页起始物理地址。
   - 如果 `> 0x2000`（跨超过 2 页）→ 需要 PRP List：`Prp[1]` 指向一个 PRP List 页的物理地址，列表里每个 8 字节项指向一个数据页；每页列表 512 项，但最后一项（index 511）被用作“下一个 PRP List 页”的指针（链式扩展）。详见 3.4.3。
   - 注意这里的 `Offset` 取自 `Prp[0]` 的低 12 位，即**映射后的物理地址**的页内偏移（`Sq->Prp[0]` 已被 Map 改为 `PhyAddr`）。这要求 PCI 映射后的物理地址与虚拟地址页内偏移可能不同，但 PRP 规范要求首地址对齐到 `MPS`（4 KB）；驱动只是用低 12 位判断跨页。
4. **PRP 列表构建后**：`Sq->Prp[1]` 存的是 PRP List 本身的设备物理地址（`Prp` 返回值 = Map 后的 `DeviceAddress`），不是虚拟指针。List 的填充逻辑：
   - 先算出需要覆盖的数据页数：`EFI_SIZE_TO_PAGES(Offset + Bytes) - 1`（首地址所在页已由 `Prp[0]` 覆盖；PRP2 的直接页由列表第一项覆盖）。
   - 列表需要多少页由 EDK2 的 `NvmeCreatePrpList` 数学决定：`PrpListNo = ...`（用除以 511 的乘法魔法数 `0x80402010080403` 实现 `/511`；余数 r13 = pages % 511，特殊修正 r13==1→0x200、r13==0→0x1FF）。
   - 分配 `PrpListNo` 页的 `EfiBootServicesData` 非映射缓冲（`PciIo->AllocateBuffer(PciIo, AllocateAnyPages=0, EfiBootServicesData=4, PrpListNo, &PrpListHost, NULL)`），再 `Map(BusMasterCommonBuffer=2, PrpListHost, &MapLen(PrpListNo<<12), &DeviceAddr, &MapPrpList)`，清零后按 511+1 方式填 64 位物理页指针。
   - 每页 PRP List 的 512 个槽：`0..510` 存数据页物理地址（每次 +0x1000）；index 511（`offset 0xFF8`）存下一页 PRP List 的设备物理地址（`DeviceAddress + 0x1000 + pageOffset`）。
   - **Bug**：`AllocateBuffer` 失败或 `Map` 失败 / Map 长度不匹配时，`NvmeCreatePrpList` 返回 `NULL`，但调用处 `0x3c4b` / `0x3d53` 直接跳 `EXIT`，此时 `Status` 仍然是之前成功时的 `EFI_SUCCESS`（`0`），因此 **PassThru 会向调用者返回成功而实际未提交/未完成命令**。2018-04-23 上游 commit `67d3e63c2c` 修复了这一点（在 PRP 分配失败时将 `Status` 设为 `EFI_OUT_OF_RESOURCES` 或保留错误）；二进制没有这个修复。
5. **超时处理**：
   - `CommandTimeout` 是调用者传入的 100 ns 单位（例如 BlockIo 用 50,000,000 = 5 秒）；PassThru 创建 `EVT_TIMER` 相对定时器，`gBS->CheckEvent()` 循环检查。注意二进制先检查 CQE phase、再 CheckEvent；上游写法是 `while (EFI_ERROR(CheckEvent)) { if phase ≠ Pt break; }`，逻辑等价。
   - 超时后：`SetTimer(Private->TimerEvent, TimerCancel, 0)` 暂停 1 ms 异步定时器；`NvmeControllerInit(Private)` 重新初始化控制器（会重新禁用/使能/创建队列，从而中止所有未完成命令）；然后 `AbortAsyncPassThruTasks` 内联：
     - 遍历 `Private->UnsubmittedSubtasks`（BlockIo2 队列）：对每个 `NB2S`：`BlkIo2Request->UnsubmittedSubtaskNum--`；若 `Subtask->IsLast` 则置 `LastSubtaskSubmitted=TRUE`；`Token->TransactionStatus = EFI_ABORTED (0x15)`；从 `UnsubmittedSubtasks` 移到 `BlkIo2Request->SubtasksQueue` 尾部；`SignalEvent(Subtask->Event)`；注意同时会从链表中移除节点，并递减计数。
     - 遍历 `Private->AsyncPassThruQueue`（`NPAR`）：对每个 `NPAR`：Unmap `MapData/MapMeta/MapPrpList`；若 `PrpListHost != NULL` 则 `FreeBuffer(PrpListNo, PrpListHost)`；从链表移除；`SignalEvent(CallerEvent)`；`FreePool(AsyncRequest)`。
     - 若这两个链表都为空 → `Status=EFI_SUCCESS`；否则 `Status=EFI_DEVICE_ERROR`。
   - 随后恢复 `SetTimer(Private->TimerEvent, TimerPeriodic, 0x2710)`；若成功则最终返回 `EFI_TIMEOUT (0x12)`。若 `NvmeControllerInit` 失败 → `EFI_DEVICE_ERROR`；若 `SetTimer` 失败则返回该错误。
   - 注意超时重初始化会重建队列并清零 `Cid/Pt/SqTdbl/CqHdbl/AsyncSqHead`，所以正在使用旧队列的调用者理论上都已通过 `AbortAsyncPassThruTasks` 处理；但同步超时的那个调用者自身不再触碰 CQE。
6. **完成状态检查**：CQE 的 `Status` 字段：`SCT(11:9) / SC(8:1)` 只要有一个非零即错误。注意这里**没有**检查 CQE Phase Tag 是否真匹配（在循环里已经用 Phase 判定有完成项，然后直接按 CQE 内容判断，如果该 CQE 的 SCT/SC 恰好为 0 就成功）。也**没有**检查 `Sqid`/`Cid` 是否与请求匹配（同步路径只依赖队列 phase；因为每个队列一次只有一个未完成命令）。
7. **只有错误时才拷贝 CQE**：`Packet->NvmeCompletion` 只在 `Status != EFI_SUCCESS` 时被写入 16 字节 CQE；成功时调用者缓冲区保持原样（调用者通常不依赖 CQE 内容，但如果有自定义 PassThru 调用者想检查 CQE 的 DW0，在成功路径上取不到结果）。这是 2018-10-18 之前上游的老行为，后来改为成功也拷贝。
8. **Admin 队列的 `Event`**：`QueueType == Admin` 时，即使调用者传了 `Event`，也不会走异步提交路径（队列选择固定 `QueueId=0`，`Event != NULL && QueueId != 0` 才入 NPAR 队列），而是同步轮询等待完成，并在完成/出错后调用 `SignalEvent(Event)`。也就是说，本驱动中只有 I/O 队列 2 支持真正的非阻塞提交；Admin 队列的 `Event` 仅充当完成通知。
9. **幂等清理**：`MapData/MapMeta/MapPrpList` 只有在非空时 Unmap；`PrpListHost` 只有在 `Prp != NULL` 时 FreeBuffer（用 `[rbp-0x49]` 作为标志）；`TimerEvent` 只有创建过才 CloseEvent。异步路径提前返回，所以这些资源转交给 `NPAR`，由 ProcessAsyncTaskList 负责清理。

#### 3.4.3 PRP List 算法（`NvmeCreatePrpList` 内联）与那个著名的 bug

当 `页内偏移 + TransferLength > 0x2000`（即数据跨越超过 2 个内存页）时，NVMe 的 PRP[1] 必须指向一个 PRP List（页表）。二进制的实现（对应上游 `NvmeCreatePrpList`，被内联进 `0x3890` 的 `0x3b55..0x3d6f`）：

```c
// 输入：PhysicalAddr = (Sq->Prp[0] + 0x1000) & ~0xFFF（跳过首地址所在页后的下一页物理地址）
//       Pages = EFI_SIZE_TO_PAGES(Offset + Bytes) - 1
// 输出：*PrpListHost、*PrpListNo、*Mapping；返回值是 PRP List 的设备物理地址（或 NULL）

PrpEntryNo = 4096 / 8;          // 512 个 UINT64 槽
*PrpListNo = Pages / 511;       // 商（二进制用乘法魔法数 0x80402010080403 优化除以 511）
Remainder  = Pages % 511;
if (*PrpListNo == 0) {
    *PrpListNo = 1;
} else if (Remainder != 0 && Remainder != 1) {
    (*PrpListNo)++;
} else if (Remainder == 1) {
    Remainder = 512;            // 最后一页可以 512 个全用于数据（无“下一页”指针）
} else { // Remainder == 0
    Remainder = 511;            // 最后一页只用 511 个数据项
}

// 1) 分配 *PrpListNo 页的 EfiBootServicesData 非映射缓冲
Status = PciIo->AllocateBuffer (PciIo, AllocateAnyPages /*0*/, EfiBootServicesData /*4*/,
                                *PrpListNo, PrpListHost, NULL); // PciIo+0x58
if (EFI_ERROR(Status)) return NULL;                  // ⚠ 但调用方不会设置 Status

// 2) Map 成 CommonBuffer，使设备也能访问
Bytes = *PrpListNo * 4096;
Status = PciIo->Map (PciIo, EfiPciIoOperationBusMasterCommonBuffer /*2*/,
                     *PrpListHost, &Bytes, &PrpListPhyAddr, Mapping); // PciIo+0x48
if (EFI_ERROR(Status) || Bytes != *PrpListNo * 4096) {
    PciIo->FreeBuffer (PciIo, *PrpListNo, *PrpListHost);
    return NULL;                                     // ⚠ 调用方同样不设置 Status
}

ZeroMem (*PrpListHost, Bytes);

// 3) 填充中间的 PRP List 页（每页 511 个数据页指针 + 第 512 槽指向下一页列表）
for (idx = 0; idx < *PrpListNo - 1; idx++) {
    PrpListBase = (UINT64 *)((UINT8 *)*PrpListHost + idx * 4096);
    for (j = 0; j < 512; j++) {
        if (j != 511) {
            PrpListBase[j] = PhysicalAddr;
            PhysicalAddr += 4096;
        } else {
            PrpListBase[j] = PrpListPhyAddr + (idx + 1) * 4096; // 下一页列表的物理地址
        }
    }
}

// 4) 填充最后一页 PRP List（最多 512 项，全部是数据页地址）
PrpListBase = (UINT64 *)((UINT8 *)*PrpListHost + idx * 4096);
for (j = 0; j < Remainder; j++) {
    PrpListBase[j] = PhysicalAddr;
    PhysicalAddr += 4096;
}
return (VOID *)(UINTN)PrpListPhyAddr;
```

二进制与上面的源码逐点对应：
- `0x3b69..0x3ba7`：`EFI_SIZE_TO_PAGES` 与 `/511`、`%511` 的乘法魔法数计算；`[rbp-0x39]` 保存 `*PrpListNo`。
- `0x3c25..0x3c43`：`PciIo->AllocateBuffer`（PciIo+0x58，MemoryType=4，Pages=*PrpListNo，HostAddress=&PrpListHost，DeviceAddress=NULL）。
- `0x3c53..0x3c89`：`PciIo->Map`（PciIo+0x48，Operation=2，HostAddress=*PrpListHost，NumberOfBytes=&(*PrpListNo<<12)，DeviceAddress=&PrpListPhyAddr，Mapping=&MapPrpList）。
- `0x3cb4..0x3d4b`：填充循环；中间列表在 `offset 0xFF8`（第 511 槽）写下一页列表物理地址，最后一页用 `Remainder` 项全填数据页。注意二进制把 `PrpListPhyAddr` 存在 `[rbp+0x17]`，`PrpListHost` 在 `[rbp-0x41]`，`MapPrpList` 在 `[rbp-9]`，`*PrpListNo` 在 `[rbp-0x39]`。
- `0x3d68`：返回值（`[rbp-0x49]`）要么是 `PrpListPhyAddr`（成功），要么是 0（失败）；`0x3d6f je 0x42ae` 失败时直接跳到 `EXIT` 清理。

**Bug（上游 2018-04-23 之前）**：

- 若 `AllocateBuffer` 失败（`0x3c46..0x3c4b`）：`mov ebx, r10d`（r10=0），`jmp 0x42b2`（EXIT 清理），但 **`rdi`（最终返回状态）仍然是 0**。清理后 `0x4309 mov rax, rdi` → 返回 `EFI_SUCCESS`。
- 若 `Map` 失败或映射长度不等于请求长度（`0x3c8c..0x3c9d` → `0x3d53`）：先 `FreeBuffer`，把 `Prp` 置 0，然后 `je 0x42ae` → 同样 `rdi=0` → 返回 `EFI_SUCCESS`。
- 后果：调用者（例如 BlockIo Read/Write 或 BlockIo2）收到“成功”，但 SQE 根本没提交（`Sq->Prp[1]` 可能未写入/为 0，或命令已入队但数据地址不完整）。这属于严重错误处理缺陷，2018-04-23 的上游 commit `67d3e63c2c` 才修复为返回 `EFI_OUT_OF_RESOURCES`/错误码。
- 该 bug 在二进制的 `0x3c46..0x3c4b` 与 `0x3c8c..0x3c9d`/`0x3d53` 处可被直接观察到，是判定“源码早于 2018-04-23”的最强证据之一。

> 另外：PRP 列表的 `PrpListNo` 在 `EXIT` 清理中被用于 `PciIo->FreeBuffer(PciIo, PrpListNo, PrpListHost)`；但 `PrpListHost` 只有在 `Prp != NULL` 时才会被释放（`[rbp-0x49] != 0` 作为判断），所以失败路径不会重复释放 `PrpListHost`——不过如果 `AllocateBuffer` 成功而 `Map` 失败，函数内部已经 `FreeBuffer` 一次了，调用方这里 `Prp==NULL` 不再释放，反而正确。真正的问题只是状态码丢了。

#### 3.4.4 `ProcessAsyncTaskList` @ `0x930` —— 1 ms 定时器驱动异步 I/O

定时器回调签名：`VOID ProcessAsyncTaskList (EFI_EVENT Event, VOID *Context)`，其中 `Context = Private`（Start 的 `CreateEvent` 注册）。触发周期 1 ms，`TPL_NOTIFY` 级别。流程分两半：

**A. 提交 `UnsubmittedSubtasks`（BlockIo2 子任务）**

```c
PciIo = Private->PciIo;
Cq = Private->CqBuffer[2] + Private->CqHdbl[2].Cqh; // [Private+0xb0] + [Private+0xfc]*16

// 遍历 Private->UnsubmittedSubtasks（+0x138），逐个取链首
while (!IsListEmpty(&Private->UnsubmittedSubtasks)) {
    Link = RemoveHeadList; Subtask = CR(Link, NVME_BLKIO2_SUBTASK, Link, 'NB2S');
    BlkIo2Request = Subtask->BlockIo2Request;   // +0x30
    Token = BlkIo2Request->Token;               // +0x18
    BlkIo2Request->UnsubmittedSubtaskNum--;     // 先按“已从待提交队列取出”计数（0x9ab）

    // 若整个请求已失败/中止（例如前面某个 subtask 出错，或超时 Abort 置了 ABORTED）
    if (Token->TransactionStatus != EFI_SUCCESS) {
        if (IsListEmpty(&BlkIo2Request->SubtasksQueue) &&
            BlkIo2Request->LastSubtaskSubmitted &&
            BlkIo2Request->UnsubmittedSubtaskNum == 0) {
            // 从 Device->AsyncQueue 移除 Request，释放，并通知调用者的 Token->Event
            RemoveEntryList(&BlkIo2Request->Link); // Request 的 Link 在 +0x8
            gBS->FreePool(BlkIo2Request);
            gBS->SignalEvent(Token->Event);        // Token+0x0 是 Event
        }
        // 释放本 subtask 的命令/完成/包/结构
        gBS->FreePool(Subtask->CommandPacket->NvmeCmd);        // Packet+0x28
        gBS->FreePool(Subtask->CommandPacket->NvmeCompletion); // Packet+0x30
        gBS->FreePool(Subtask->CommandPacket);
        gBS->FreePool(Subtask);
        continue;
    }

    // 提交给硬件（队列 2）：Event = Subtask->Event（内部 EVT_NOTIFY_SIGNAL 事件）
    Status = Private->Passthru.PassThru (&Private->Passthru,
                 Subtask->NamespaceId,      // +0x1c
                 Subtask->CommandPacket,    // +0x28
                 Subtask->Event);           // +0x20

    if (Status == EFI_NOT_READY) {
        // 异步 SQ 满：把 subtask 放回 UnsubmittedSubtasks 头部，等待下一个 1 ms
        InsertHeadList(&Private->UnsubmittedSubtasks, &Subtask->Link);
        BlkIo2Request->UnsubmittedSubtaskNum++;
        break; // 不再提交后续 subtask，直接去收割 CQ
    } else if (EFI_ERROR(Status)) {
        Token->TransactionStatus = EFI_DEVICE_ERROR;
        if (IsListEmpty(&BlkIo2Request->SubtasksQueue) && Subtask->IsLast) {
            RemoveEntryList(&BlkIo2Request->Link);
            gBS->FreePool(BlkIo2Request);
            gBS->SignalEvent(Token->Event);
        }
        gBS->FreePool(Subtask->CommandPacket->NvmeCmd);
        gBS->FreePool(Subtask->CommandPacket->NvmeCompletion);
        gBS->FreePool(Subtask->CommandPacket);
        gBS->FreePool(Subtask);
    } else {
        // 成功提交：挂到 Request 的 SubtasksQueue（+0x30）等待完成回调
        InsertTailList(&BlkIo2Request->SubtasksQueue, &Subtask->Link);
        if (Subtask->IsLast) BlkIo2Request->LastSubtaskSubmitted = TRUE; // +0x28
    }
}
```

**B. 收割异步 CQ2（Queue 2 的 Completion Queue）**

```c
while ((Cq->Status & 1) != Private->Pt[2]) { // [Private+0x104]
    // 在 Private->AsyncPassThruQueue（+0x128）中按 CQE.Cid 查找 NPAR
    for (Link = GetFirstNode(&Private->AsyncPassThruQueue); !IsNull; Link = Next) {
        NPAR = CR(Link, NVME_PASS_THRU_ASYNC_REQ, Link, 'NPAR');
        if (NPAR->CommandId /* +0x20 */ == Cq->Cid /* CQE +0x0c */) {
            // 拷贝 16 字节 CQE 到调用者的 Packet->NvmeCompletion（异步路径总是拷贝）
            if (NPAR->Packet->NvmeCompletion != (EFI_NVM_EXPRESS_COMPLETION *)Cq)
                CopyMem(NPAR->Packet->NvmeCompletion, Cq, 16);

            // 释放提交时保留的映射与 PRP 列表
            if (NPAR->MapData != NULL)    PciIo->Unmap(PciIo, NPAR->MapData);    // NPAR+0x40
            if (NPAR->MapMeta != NULL)    PciIo->Unmap(PciIo, NPAR->MapMeta);    // NPAR+0x48
            if (NPAR->MapPrpList != NULL) PciIo->Unmap(PciIo, NPAR->MapPrpList); // NPAR+0x28
            if (NPAR->PrpListHost != NULL)
                PciIo->FreeBuffer(PciIo, NPAR->PrpListNo /*+0x30*/, NPAR->PrpListHost /*+0x38*/);

            RemoveEntryList(&NPAR->Link);
            gBS->SignalEvent(NPAR->CallerEvent); // NPAR+0x50；对 BlockIo2 这是 Subtask->Event
            gBS->FreePool(NPAR);

            Private->AsyncSqHead = Cq->Sqhd; // CQE+0x08，更新异步 SQ 的“硬件已消费”位置
            break;
        }
    }

    // 推进 CQ head：Cqh++；超过 255 → 归零并翻转 Pt[2]
    Private->CqHdbl[2].Cqh++;
    if (Private->CqHdbl[2].Cqh > 255) {
        Private->CqHdbl[2].Cqh = 0;
        Private->Pt[2] ^= 1;
    }
    Cq = Private->CqBuffer[2] + Private->CqHdbl[2].Cqh; // 重新计算当前 CQE 指针
}

// 如果本轮至少收割过一项（进入过 while），敲 CQ2 head doorbell：
//   Offset = 0x1000 + (2*2 + 1)*(4 << Dstrd) = 0x1000 + 5*(4 << Dstrd)
PciIo->Mem.Write(PciIo, EfiPciIoWidthUint32, 0,
                 NVME_CQHDBL_OFFSET(2, Private->Cap.Dstrd), 1, &Private->CqHdbl[2]);
```

**为什么需要 `AsyncSqHead`？**
- 异步 SQ 有 64 项（索引 0..63）。`SqTdbl[2].Sqt` 由软件维护，`AsyncSqHead` 来自硬件在 CQE 中回填的 `Sqhd`。每次提交前在 PassThru 里检查 `((Sqt + 1) & 0x3F) == AsyncSqHead` 判断队列是否满（留出一个空槽区分满/空）。ProcessAsyncTaskList 在收割 CQE 时把 `AsyncSqHead = Cq->Sqhd` 更新到硬件消费到的位置。`SqTdbl[2].Sqt` 在 PassThru 中「提交时」就递增，因此当硬件尚未消费时 `AsyncSqHead` 追不上 `Sqt`，检查生效。
- 注意 `Cq->Sqhd` 是硬件针对这条 CQE 所属 SQ 的 head；队列 2 只对应异步 SQ2，所以直接赋值没有问题。

**异步 I/O 的完整回调链**（以 BlockIo2 Read 为例）：

```text
NvmeBlockIoReadBlocksEx (Token!=NULL && Token->Event!=NULL)
  → Token->TransactionStatus = EFI_SUCCESS
  → NvmeAsyncRead (0x24ac)
      ├─ 分配 NVME_BLKIO2_REQUEST 'NB2R' (0x40 字节)，挂到 Device->AsyncQueue (+0x108)
      ├─ 根据 Mdts/1024 计算 MaxTransferBlocks，按块切分成多个 subtask
      │    (最后一块 IsLast=TRUE)
      ├─ AsyncReadSectors 内联 (0x24ac 内)：
      │    分配 'NB2S' Subtask (0x38)、EFI_NVM_EXPRESS_PASS_THRU_COMMAND_PACKET (0x40)、
      │    EFI_NVM_EXPRESS_COMMAND (0x2c)、EFI_NVM_EXPRESS_COMPLETION (0x10)；
      │    CreateEvent(EVT_NOTIFY_SIGNAL, TPL_NOTIFY, AsyncIoCallback /*0x23b8*/, Subtask, &Subtask->Event)；
      │    填 NVMe Read 命令（opcode 2, Cdw10/11=LBA, Cdw12=Blocks-1）；
      │    在 TPL_NOTIFY 下 InsertTailList(Private->UnsubmittedSubtasks, &Subtask->Link)，
      │    Request->UnsubmittedSubtaskNum++。
      └─ 返回 EFI_SUCCESS（已排队）
每 1 ms：ProcessAsyncTaskList (0x930)
  ├─ 从 UnsubmittedSubtasks 取 Subtask，PassThru(…, QueueType=1, Event=Subtask->Event)
  │    → QueueId=2，构建 SQE，敲 SQ2 tail doorbell，分配 'NPAR' 并挂入 AsyncPassThruQueue
  ├─ 检查 CQ2 phase，若硬件已完成：按 CQE.Cid 找 NPAR，CopyMem CQE → Packet->NvmeCompletion，
  │    Unmap/Free，SignalEvent(NPAR->CallerEvent = Subtask->Event)，FreePool(NPAR)，
  │    AsyncSqHead = CQE.Sqhd，推进 CqHdbl[2] 并敲 CQ2 head doorbell
  └─ SignalEvent(Subtask->Event) 触发 AsyncIoCallback (0x23b8)：
        ├─ gBS->CloseEvent(Event)（关闭这个一次性 subtask 事件）
        ├─ Token->TransactionStatus==0 时检查 CQE 的 SCT/SC，非 0 则设 EFI_DEVICE_ERROR
        ├─ 从 Request->SubtasksQueue 移除该 Subtask
        ├─ 若 SubtasksQueue 为空 && Request->LastSubtaskSubmitted：
        │     从 Device->AsyncQueue 移除 Request，FreePool(Request)，SignalEvent(Token->Event)
        └─ FreePool(Command/Completion/Packet/Subtask)
调用者的 Token->Event 被触发 → 通过 Token->TransactionStatus 取结果
```

这是 EDK2 经典的“软件模拟非阻塞 I/O”方案：没有硬件中断/MSI-X，用 1 ms 定时器轮询 CQ，靠 `Event`（`EVT_NOTIFY_SIGNAL`）在完成时把控制权交回调。`EVT_NOTIFY_SIGNAL` 通知函数在 `SignalEvent` 调用上下文执行（TPL_NOTIFY），而不是异步中断上下文。

#### 3.4.5 BlockIo / BlockIo2 协议实现与 NVMe 命令翻译

**BlockIo（UEFI 2.x，Revision `0x00020001`）**：

- `NvmeBlockIoReset (0x2d20)`：`This == NULL` → `EFI_INVALID_PARAMETER`；否则 `RaiseTPL(TPL_CALLBACK)` → `NvmeControllerInit(Private)` → 失败则映射为 `EFI_DEVICE_ERROR` → `RestoreTPL`。**不等待**异步队列清空（直接重置控制器）。
- `NvmeBlockIoReadBlocks (0x2d8c)` / `NvmeBlockIoWriteBlocks (0x2e7c)` 参数检查顺序（与上游一致）：
  1. `This == NULL` → `EFI_INVALID_PARAMETER`
  2. `Media = This->Media`；`MediaId != Media->MediaId` → `EFI_MEDIA_CHANGED (0xd)`
  3. `Buffer == NULL` → `EFI_INVALID_PARAMETER`
  4. `BufferSize == 0` → `EFI_SUCCESS`（注意此时不会访问硬件；写同样返回成功）
  5. `BufferSize % BlockSize != 0` → `EFI_BAD_BUFFER_SIZE (0x4)`
  6. `NumberOfBlocks = BufferSize / BlockSize`；`(Lba + NumberOfBlocks - 1) > Media->LastBlock` → `EFI_INVALID_PARAMETER`（二进制编译为 `(Lba - 1) + NumberOfBlocks > LastBlock` 的 64 位无符号比较，与源表达式等价，利用回绕正确处理 Lba=0）
  7. `IoAlign = Media->IoAlign`（= 8）；`IoAlign > 0 && ((UINTN)Buffer & (IoAlign - 1)) != 0` → `EFI_INVALID_PARAMETER`
  8. `RaiseTPL(TPL_CALLBACK)`（`8`；gBS+0x18）；`Device = This - 0x70`；调用 `NvmeRead (0x2044)` 或 `NvmeWrite (0x21f8)`；`RestoreTPL`。
- `NvmeBlockIoFlushBlocks (0x2f6c)`：`This == NULL` → `EFI_INVALID_PARAMETER`；`RaiseTPL(TPL_CALLBACK)`；内联 `NvmeFlush`：构造 `CommandPacket`（QueueType=1 同步 I/O，NvmeCmd.Opcode=`0` NVMe Flush，Nsid=Device->NamespaceId，CommandTimeout=50,000,000=5 s，无 TransferBuffer/TransferLength），调用 `PassThru(&Private->Passthru, Nsid, &Packet, NULL)`；`RestoreTPL`；返回状态。

**同步 `NvmeRead (0x2044)` / `NvmeWrite (0x21f8)`**（内联了 `ReadSectors`/`WriteSectors` 和分片循环）：

```c
// 1) 等待该 namespace 的所有异步 I/O 完成（Device->AsyncQueue 为空）
while (TRUE) {
    OldTpl = gBS->RaiseTPL(TPL_NOTIFY);
    IsEmpty = IsListEmpty(&Device->AsyncQueue); // Device+0x108
    gBS->RestoreTPL(OldTpl);
    if (IsEmpty) break;
    gBS->Stall(100); // 100 微秒
}

Private = Device->Controller; // +0x11c0
BlockSize = Device->Media.BlockSize; // +0x4c
if (Private->ControllerData->Mdts != 0) {
    MaxTransferBlocks = ((1 << Mdts) * (1 << (Mpsmin + 12))) / BlockSize;
    // Mpsmin = (Cap >> 48) & 0xF；
} else {
    MaxTransferBlocks = 1024; // 无 Mdts 时按 1024 块分片
}

OrginalBlocks = Blocks;
while (Blocks > 0) {
    UINTN Chunk = Min(Blocks, MaxTransferBlocks);
    // 填 Packet（CommandTimeout=50,000,000，QueueType=NVME_IO_QUEUE(1)）：
    //   Read:  Opcode=2; Write: Opcode=1
    //   Nsid = Device->NamespaceId
    //   Cdw10 = (UINT32)Lba; Cdw11 = (UINT32)(Lba >> 32)
    //   Cdw12 = (Chunk - 1) & 0xFFFF  [Write 额外 | BIT30 (FUA)]
    //   Flags = CDW10_VALID | CDW11_VALID | CDW12_VALID (0x1c)
    //   TransferBuffer = 当前虚拟地址; TransferLength = Chunk * BlockSize
    Status = Private->Passthru.PassThru(&Private->Passthru, Device->NamespaceId, &Packet, NULL);
    if (EFI_ERROR(Status)) break;
    Blocks -= Chunk; Lba += Chunk; Buffer += Chunk * BlockSize;
}
return Status;
```

- **FUA 位**：写命令 `Cdw12 = ((Blocks - 1) & 0xFFFF) | BIT30`（0x40000000）—— 打开 Force Unit Access，强制写穿到非易失介质；这是 EDK2 2016-03 加入的行为（为了数据一致性），读命令的 Cdw12 没有 FUA。
- **单条 NVMe 命令的块数上限**：`Cdw12[15:0]` 是 0-based `NLB`，所以一条命令最多 65536 块；而驱动还受 `Mdts`（最大数据传输大小）限制。若 `Mdts == 0`（控制器未声明限制），驱动自行限制为 1024 块（例如 512B 块 → 512 KB；4096B 块 → 4 MB）。注意 `MaxTransferBlocks` 是 `UINT32`，用除法按当前 `BlockSize` 算出；若 `Mdts` 很大导致 `1 << Mdts` 溢出有风险，但正常固件 Mdts ≤ 7 左右。
- **块大小**：`BlockSize = 1 << Lbads`，从 Identify Namespace 的 `Flbas` 选定 LBA Format 的 `Lbads` 得来；支持 512（Lbads=9）、4096（Lbads=12）等。NVMe 的 LBA 地址 `Lba` 是 `EFI_LBA`（64 位）拆成 `Cdw10`（低 32）和 `Cdw11`（高 32）。
- **BufferSize == 0**：BlockIo 直接返回成功，不调用 `NvmeRead/Write`（因此不会做队列等待/超时）。
- **对齐**：`Media.IoAlign = Private->PassThruMode.IoAlign = 8`；要求调用者缓冲区 8 字节对齐（来自 `PassThruMode.IoAlign`，不是 512/4096 对齐）。PRP 允许任意偏移，只要满足 8 字节；跨页由 PRP 逻辑处理。
- **DMA 映射**：由 `NvmExpressPassThru` 对 `TransferBuffer` 执行 `PciIo->Map`（BusMasterRead/Write），得到总线物理地址填 `Prp[0]`；BlockIo 层不直接接触 PciIo/DMA。`Media.LowestAlignedLba = 1`、`LogicalBlocksPerPhysicalBlock = 1` 是给上层分区工具的信息（非 4Kn 的 4K 物理块并未在这里体现）。
- **错误映射**：BlockIo 层不做额外错误转换（Reset 除外），直接返回 PassThru 的 `EFI_DEVICE_ERROR`/`EFI_TIMEOUT` 等；PassThru 超时返回 `EFI_TIMEOUT`（0x12），上层 BlockIo 调用者会看到 `EFI_TIMEOUT`（除非 Reset 映射为 `EFI_DEVICE_ERROR`）。

**BlockIo2（`Device+0xa0`）**：

- `NvmeBlockIoResetEx (0x303c)`：
  - `This == NULL` → `EFI_INVALID_PARAMETER`；
  - **先等待** `Private->AsyncPassThruQueue` 与 `Private->UnsubmittedSubtasks` 都为空（TPL_NOTIFY 下检查，`Stall(100)` 循环）；
  - `RaiseTPL(TPL_CALLBACK)` → `NvmeControllerInit` → 失败映射成 `EFI_DEVICE_ERROR` → `RestoreTPL`。
  - 与旧 BlockIo Reset 不同：ResetEx 会先等 `Private->AsyncPassThruQueue` 与 `Private->UnsubmittedSubtasks` 两个全局异步队列都变空再重置，而不是直接 Reset 或只等单个 `Device->AsyncQueue`。当这两个全局队列为空时，所有已提交到硬件的 NPAR 和尚未提交的 subtask 都已处理完毕，`Device->AsyncQueue` 中的请求也应已清空（请求只有在所有 subtask 完成/中止后才从 AsyncQueue 移除）。
- `NvmeBlockIoReadBlocksEx (0x3100)` / `NvmeBlockIoWriteBlocksEx (0x3240)`：
  - 参数检查与 BlockIo 基本一致（This/MediaId/Buffer/BufferSize==0/BlockSize 倍树/LBA 范围/IoAlign）；
  - **`BufferSize == 0` 且 Token 有效时**：`Token->TransactionStatus = EFI_SUCCESS; gBS->SignalEvent(Token->Event); return EFI_SUCCESS;`（异步调用者也收到事件）。
  - `RaiseTPL(TPL_CALLBACK)`；若 `Token != NULL && Token->Event != NULL`：`Token->TransactionStatus = EFI_SUCCESS; Status = NvmeAsyncRead/Write (Device, Buffer, Lba, NumberOfBlocks, Token)`；否则走同步 `NvmeRead/Write`；`RestoreTPL`。
  - 注意：BlockIo2 的 Token->Event 由调用者创建/拥有；驱动只负责 `SignalEvent`。若 `Token` 存在但 `Token->Event == NULL`，则同步执行（按 UEFI 规范，非 NULL Token 但 Event==NULL 时应同步）。
- `NvmeBlockIoFlushBlocksEx (0x3380)`：
  - `This == NULL` → `EFI_INVALID_PARAMETER`；
  - 等待 `Device->AsyncQueue`（+0x108）为空（TPL_NOTIFY 检查 + `Stall(100)`）；
  - 若 `Token != NULL && Token->Event != NULL`：`Token->TransactionStatus = EFI_SUCCESS; gBS->SignalEvent(Token->Event);`
  - 返回 `EFI_SUCCESS`。
  - **重要**：`FlushBlocksEx` **并不发送 NVMe Flush 命令**，只是等待 `Device->AsyncQueue` 为空并通知调用者；这与传统 `FlushBlocks`（发送 opcode 0）不同。该行为与 2018 快照一致。由于 BlockIo2 的写命令全部带 FUA（写穿），等待所有在途写完成即可保证数据已经写入非易失介质，因此这个“等待完成”语义对正确性足够。
- 异步路径的分片与回调链见 3.4.4。

#### 3.4.6 超时与错误处理汇总

| 场景 | 行为 | 相关代码/常量 |
|---|---|---|
| Controller Disable 后等待 CSTS.RDY=0 | `PciIo->PollMem(..., Mask=1, Value=0, Timeout=5,000,000 × max(Cap.To,1))`；`EFI_TIMEOUT → EFI_DEVICE_ERROR` | `0x1728` 内 `0x18c1..0x1905`；`0x4c4b40 = 5,000,000`（100 ns 单位 = 0.5 s） |
| Controller Enable 后等待 CSTS.RDY=1 | 同上但 Value=1；超时返回 `EFI_TIMEOUT`（不转换） | `0x1af2..0x1b23` |
| CAP.Css 不支持 NVM | `EFI_UNSUPPORTED` | `(CapHigh & 0x1E0) != 0x20` |
| Identify Controller 失败 | `FreePool(ControllerData)`、置 NULL、返回 `EFI_NOT_FOUND` | `0x1bf2..0x1c0e` |
| Create IO CQ/SQ 失败 | 传播 PassThru 的返回状态（通常是超时/设备错误） | `0x1d2a..0x1e4a` |
| 单条 PassThru 命令超时 | 暂停异步定时器；`NvmeControllerInit` 重置控制器；`AbortAsyncPassThruTasks` 中止异步任务（`Token->TransactionStatus=EFI_ABORTED (0x15)`、Signal CallerEvent、释放资源）；恢复 1 ms 定时器；返回 `EFI_TIMEOUT (0x12)`；若控制器重置失败→`EFI_DEVICE_ERROR`；若中止后仍有队列非空→`EFI_DEVICE_ERROR` | `0x4009..0x41d8`（同步路径）；`0x3f74` 等 |
| PassThru 完成但 CQE 状态非 0 | `EFI_DEVICE_ERROR`；仅此时把 16 字节 CQE 拷入 `Packet->NvmeCompletion`（除非调用者 buffer 与 Cqe 是同一指针） | `0x41e7..0x422a` |
| CQ head doorbell 写失败但命令本身出错 | 保留命令错误（`PreviousStatus` 优先） | `0x428e..0x4298` |
| PassThru 收到的 `NamespaceId > Nn` 且非 0xFFFFFFFF | `EFI_INVALID_PARAMETER` | `0x3921..0x3930` |
| `TransferLength > MaxTransLen(Mdts)` | 把 `Packet->TransferLength` 截短为最大允许值并返回 `EFI_BAD_BUFFER_SIZE (4)` | `0x3936..0x3967` |
| 异步 SQ2 满 | `EFI_NOT_READY (0x6)`；ProcessAsyncTaskList 把 subtask 放回 `UnsubmittedSubtasks` 头部等待下一 tick | `0x3bb4..0x3bdd`；`0xa78..0xab2` |
| `CreateEvent/SetTimer` 失败 | 走 EXIT 清理映射后返回该错误 | `0x3f83..0x3fab` |
| 数据缓冲 `Map` 失败/长度不匹配 | 直接返回 `EFI_OUT_OF_RESOURCES (9)`（不经过 EXIT；若 Map 成功但长度不匹配，则 MapData 泄漏） | `0x3aaa..0x3ac0` → `0x3bed` |
| Metadata 缓冲 `Map` 失败/长度不匹配 | 先 `Unmap(MapData)`（若已建立），再返回 `EFI_OUT_OF_RESOURCES (9)`；不 Unmap 可能已建立的 MapMeta | `0x3b08..0x3b1e` → `0x3be2` → `0x3bed` |
| PRP List 分配/映射失败 | **实际返回 `EFI_SUCCESS`（bug）** | `0x3c46..0x3c4b`、`0x3c8c..0x3c9d`、`0x3d53..0x3d6f` |
| CSTS.CFS（Controller Fatal Status） | **未检查**：驱动从不读取/测试 CSTS bit1；控制器致命错误只会在 PollMem 等待 RDY/SHST 超时或命令 CQE 错误中间接暴露 | — |
| `NvmeControllerInit` 里 `PciIo->PollMem` 失败（非超时） | 原样返回该错误（例如 `EFI_DEVICE_ERROR`/`EFI_INVALID_PARAMETER`） | `0x1905..0x1908`、`0x1b20..0x1b23` |
| `NvmeShutdownAllControllers` 的 PollMem 超时 | 忽略返回值，继续处理下一个控制器（不打印、不返回错误） | `0x1e64..0x2044` |
| BlockIo Read/Write 参数错误 | 按 3.4.5 规则返回 `INVALID_PARAMETER/MEDIA_CHANGED/BAD_BUFFER_SIZE` | `0x2d8c`/`0x2e7c`、`0x3100`/`0x3240` |
| BlockIo Reset 失败 | 映射为 `EFI_DEVICE_ERROR` | `0x2d20`、`0x303c` |
| 异步子任务失败 | `Token->TransactionStatus = EFI_DEVICE_ERROR`（`0x23b8` 检查 CQE 状态 / ProcessAsyncTaskList 提交失败）；后续未提交 subtask 被跳过，整个请求在最后一个 subtask 处理完后 Signal `Token->Event` | `0x23b8..0x24ac`、`0x930` |
| 超时重置时仍有未完成的 subtask | 被中止的 subtask：`Token->TransactionStatus = EFI_ABORTED (0x15)`，移入 `Request->SubtasksQueue` 并 Signal 该 subtask 的内部事件 → `AsyncIoCallback` 在 `CloseEvent` 后检查到 Token 已非 0，不再覆盖状态，然后释放资源；如果这是最后一个且 `LastSubtaskSubmitted`，会删除 Request 并 Signal `Token->Event` | `0x403c..0x4196`；`0x4069..0x40cd` |

**CSTS.CFS 说明**：整个 `.text` 中没有任何代码对 `CSTS bit1`（`0x02`）做测试。对比一些更现代的 NVMe 驱动会在 `CSTS.CFS` 置位时返回 `EFI_DEVICE_ERROR` 或触发重置；本驱动只等待 `RDY`（bit0）和 `SHST`（bits 3:2）。`VS`（Version）寄存器也完全没读，因此不检查 NVMe 主版本。

---

### 3.5 StorageSecurityCommand 协议实现

仅当 `Oacs & 1`（Identify Controller 的 `Optional Admin Command Support` bit0）为 1 时，child 上才安装 `EFI_STORAGE_SECURITY_COMMAND_PROTOCOL`（`Device+0xf8`）。

#### 3.5.1 `TrustTransferNvmeDevice` @ `0x3420`

```c
EFI_STATUS TrustTransferNvmeDevice (
    NVME_CONTROLLER_PRIVATE_DATA *Private,
    VOID *Buffer,
    UINT8 SecurityProtocolId,
    UINT16 SecurityProtocolSpecificData,
    UINTN TransferLength,
    BOOLEAN IsTrustSend,
    UINT64 Timeout,
    UINTN *TransferLengthOut)
{
    EFI_NVM_EXPRESS_PASS_THRU_COMMAND_PACKET Packet;
    EFI_NVM_EXPRESS_COMMAND Cmd;
    EFI_NVM_EXPRESS_COMPLETION Completion;

    ZeroMem(&Packet, 0x38); ZeroMem(&Cmd, 0x2c); ZeroMem(&Completion, 0x10);

    // 16 位字节序交换：SpecificData = bswap16(SecurityProtocolSpecificData)
    UINT16 SpecificData = (UINT16)((SecurityProtocolSpecificData << 8) |
                                   (SecurityProtocolSpecificData >> 8));

    Cmd.Cdw0.Opcode = IsTrustSend ? 0x81 /*NVME_ADMIN_SECURITY_SEND_CMD*/
                                  : 0x82 /*NVME_ADMIN_SECURITY_RECEIVE_CMD*/;
    Packet.NvmeCmd        = &Cmd;
    Packet.NvmeCompletion = &Completion;
    Packet.TransferBuffer = Buffer;
    Packet.TransferLength = (UINT32)TransferLength;
    Cmd.Nsid   = 0; // NVME_CONTROLLER_ID
    Cmd.Cdw10  = ((UINT32)SecurityProtocolId << 24) | ((UINT32)SpecificData << 8);
    Cmd.Cdw11  = (UINT32)TransferLength;
    Cmd.Flags  = CDW10_VALID | CDW11_VALID; // 0x0c
    Packet.CommandTimeout = Timeout;        // 调用者给的 100 ns 单位
    Packet.QueueType      = NVME_ADMIN_QUEUE; // 0

    Status = Private->Passthru.PassThru(&Private->Passthru, 0 /*NSID=0*/, &Packet, NULL);

    if (!IsTrustSend) {
        if (EFI_ERROR(Status)) *TransferLengthOut = 0;
        else                   *TransferLengthOut = TransferLength;
    }
    return Status;
}
```

- **CDW10 编码**：`SecurityProtocol (bits 31:24) | SpecificData (bits 23:8)`，其中 `SpecificData = bswap16(SecurityProtocolSpecificData)`（二进制显式交换高低字节，对应 EDK2 对该字段的字节序处理）；`CDW11 = TransferLength`。
- **NSID = 0**：Security Send/Receive 是 controller 级 Admin 命令。
- **同步与超时**：`QueueType=0`、`Event=NULL`，走 Admin 同步路径；`CommandTimeout` 直接取调用者传入的 `Timeout`（100 ns 单位）。注意 UEFI StorageSecurity 规范规定 `Timeout=0` 表示无限等待，但本驱动把 0 原样传给 `SetTimer(TimerRelative, 0)`，而 UEFI `SetTimer` 在 TriggerTime=0 时定时器立即到期，因此 `Timeout=0` 实际上会立即超时。这是该时期 EDK2 `TrustTransferNvmeDevice` 实现的共同偏差（2018 快照源码也是原样传递），不是本镜像独有的改动。

#### 3.5.2 `NvmeStorageSecurityReceiveData` @ `0x3524`

```c
if (PayloadBuffer == NULL || PayloadTransferSize == NULL || PayloadBufferSize == 0)
    return EFI_INVALID_PARAMETER;
Device = CR(This, NVME_DEVICE_PRIVATE_DATA, StorageSecurity, 'XSSD');
if (MediaId != Device->BlockIo.Media->MediaId) return EFI_MEDIA_CHANGED;
if (!Device->BlockIo.Media->MediaPresent) return EFI_NO_MEDIA;
return TrustTransferNvmeDevice (Device->Controller, PayloadBuffer,
         SecurityProtocolId, SecurityProtocolSpecificData, PayloadBufferSize,
         FALSE /*IsTrustSend*/, Timeout, PayloadTransferSize);
```

#### 3.5.3 `NvmeStorageSecuritySendData` @ `0x35c0`

```c
if (PayloadBuffer == NULL && PayloadBufferSize != 0) return EFI_INVALID_PARAMETER;
Device = CR(This, NVME_DEVICE_PRIVATE_DATA, StorageSecurity, 'XSSD');
if (MediaId != Device->BlockIo.Media->MediaId) return EFI_MEDIA_CHANGED;
if (!Device->BlockIo.Media->MediaPresent) return EFI_NO_MEDIA;
return TrustTransferNvmeDevice (Device->Controller, PayloadBuffer,
         SecurityProtocolId, SecurityProtocolSpecificData, PayloadBufferSize,
         TRUE /*IsTrustSend*/, Timeout, NULL);
```

注意差异：Receive 要求 `PayloadBuffer != NULL && PayloadTransferSize != NULL && PayloadBufferSize != 0`；Send 只要求 `!(PayloadBuffer == NULL && PayloadBufferSize != 0)`（即允许 `PayloadBuffer=NULL, Size=0`，也允许 `Buffer` 非空但 Size=0）。符合 UEFI 规范的参数要求。

---

### 3.6 DiskInfo 协议实现

模板 `0x4f78` 被拷贝到 `Device+0xc8`（`EFI_DISK_INFO_PROTOCOL`，0x30 字节）：

| 成员 | 偏移 | 函数地址 | 行为 |
|---|---|---|---|
| `Interface` (GUID) | +0x00 | `3ab14680-5d3f-4a4d-bcdc-cc380018c7f7`（`EFI_DISK_INFO_NVME_INTERFACE_GUID`） | 标识 NVMe 接口 |
| `Inquiry` | +0x10 | `0x3648` | 直接返回 `EFI_NOT_FOUND (0xe)`（`movabs rax, 0x800000000000000e; ret`） |
| `Identify` | +0x18 | `0x3654` | 见下 |
| `SenseData` | +0x20 | `0x3648` | 同 Inquiry，返回 `EFI_NOT_FOUND` |
| `WhichIde` | +0x28 | `0x36a0` | 返回 `EFI_UNSUPPORTED (3)`（`movabs rax, 0x8000000000000003; ret`） |

`NvmExpressDiskInfoIdentify (0x3654)`：

```c
// This 指向 Device+0xc8；This+0xf8 = Device+0x1c0 = Device->NamespaceData（4096 字节）
if (*IdentifyDataSize < 0x1000) {
    *IdentifyDataSize = 0x1000;
    return EFI_BUFFER_TOO_SMALL (0x5);
}
CopyMem(IdentifyBuffer, (UINT8 *)This + 0xf8, 0x1000);
*IdentifyDataSize = 0x1000;
return EFI_SUCCESS;
```

- 调用者先传 `*IdentifyDataSize` 为缓冲区大小；不足 4096 时返回 `EFI_BUFFER_TOO_SMALL` 并把所需大小写回 4096（UEFI DiskInfo 规范的标准两段式调用）。
- 返回的数据是 Enumerate 时保存的 `Device->NamespaceData`（Identify Namespace 原始 4096 字节），无需再发命令。
- `Inquiry`/`SenseData` 对 NVMe 不适用（NVMe 没有 SCSI INQUIRY/REQUEST SENSE），所以返回 `EFI_NOT_FOUND`；`WhichIde` 也是 ATA 专用，返回 `EFI_UNSUPPORTED`。二进制里这三个函数都只有 `movabs rax, imm64; ret`，是极简 stub。

---

### 3.7 `NvmeShutdownAllControllers` @ `0x1e64`（ResetNotification 回调）

```c
VOID EFIAPI NvmeShutdownAllControllers (
    EFI_RESET_TYPE ResetType, EFI_STATUS ResetStatus, UINTN DataSize, VOID *ResetData)
{
    EFI_STATUS Status;
    EFI_HANDLE *Handles; UINTN HandleCount;
    EFI_OPEN_PROTOCOL_INFORMATION_ENTRY *OpenInfos; UINTN OpenInfoCount;
    EFI_NVM_EXPRESS_PASS_THRU_PROTOCOL *NvmePassThru;
    NVME_CC Cc; NVME_CSTS Csts;
    NVME_CONTROLLER_PRIVATE_DATA *Private;

    // 1) 枚举所有带 PciIo 的 handle
    Status = gBS->LocateHandleBuffer(ByProtocol, &gEfiPciIoProtocolGuid /*0x4ed0*/,
                                     NULL, &HandleCount, &Handles);
    if (EFI_ERROR(Status)) HandleCount = 0;

    for (i = 0; i < HandleCount; i++) {
        Status = gBS->OpenProtocolInformation (Handles[i], &gEfiPciIoProtocolGuid,
                                               &OpenInfos, &OpenInfoCount); // gBS+0x128
        if (EFI_ERROR(Status)) continue;

        for (j = 0; j < OpenInfoCount; j++) {
            // 找到由本驱动（gImageHandle 作为 Agent）以 BY_DRIVER 打开的 PciIo
            if ((OpenInfos[j].Attributes & EFI_OPEN_PROTOCOL_BY_DRIVER /*0x10*/) != 0 &&
                OpenInfos[j].AgentHandle == gImageHandle /*0x50c8*/) {
                Status = gBS->OpenProtocol (OpenInfos[j].ControllerHandle,
                             &gEfiNvmExpressPassThruProtocolGuid,
                             (VOID **)&NvmePassThru, NULL, NULL,
                             EFI_OPEN_PROTOCOL_GET_PROTOCOL /*2*/); // gBS+0x118
                if (EFI_ERROR(Status)) continue;

                Private = NVME_CONTROLLER_PRIVATE_DATA_FROM_PASS_THRU(NvmePassThru);
                PciIo = Private->PciIo;

                // 2) 读 CC，设置 CC.SHN = 01b（normal shutdown）
                PciIo->Mem.Read (PciIo, EfiPciIoWidthUint32, 0, 0x14 /*CC*/, 1, &Cc);
                Cc = (Cc & ~(3u << 14)) | (1u << 14); // 二进制：btr bit15; bts bit14
                PciIo->Mem.Write (PciIo, EfiPciIoWidthUint32, 0, 0x14, 1, &Cc);

                // 3) 等待 CSTS.SHST == 10b（bits 3:2 = 0b10 → mask 0xC, value 8）
                //    Timeout = 0x1AD27480 = 450,000,000 ×100ns = 45 秒
                PciIo->PollMem (PciIo, EfiPciIoWidthUint32, 0, 0x1C /*CSTS*/,
                                0xC /*Mask*/, 8 /*Value*/, 450000000, &Csts);
                // 返回值忽略；若超时也不做额外处理、不打印
            }
        }
        // 注意：开头的 Handles 与每次的 OpenInfos 都没有 FreePool（上游同版本亦如此，属于已知泄漏）
    }
}
```

- **调用时机**：`ResetNotification` 协议是 UEFI 2.7 引入的，用于在系统 Reset/Shutdown 前通知设备做最后清理。Start 在第一个控制器安装 PassThru 后 `LocateProtocol(ResetNotification)` 并 `RegisterResetNotify`；Stop 在控制器计数回到 0 时 `UnregisterResetNotify`（内联在 Stop 里）。这个回调不接收控制器句柄，只能通过 `OpenProtocolInformation` 反查“由本驱动管理的 PciIo”。
- **识别本驱动管理的控制器的方法**：因为 `gImageHandle == DriverBindingHandle`（Entry 里两者相同），所以 `OpenInfos[j].AgentHandle == gImageHandle` 且属性含 `BY_DRIVER` 的那些 PciIo 记录就是本驱动的控制器。`OpenInfos[j].ControllerHandle` 即控制器 handle。
- **关机序列**：NVMe 规范要求 host 将 `CC.SHN` 置 `01b`（Normal Shutdown），控制器完成内部写回后将 `CSTS.SHST` 置 `10b`。二进制用 `btr bit15 / bts bit14` 实现 `CC = (CC & ~0x8000) | 0x4000`（先清 bits 15:14 再设 SHN=1），然后 `PollMem(CSTS, 0xC, 8, 45s)` 等 SHST=10b。轮询失败（45 秒超时）不报错、不重试、不关断电源——只继续处理下一个控制器。
- 该函数没有 `Event`/`Context` 参数（协议规定的 4 个参数：ResetType, ResetStatus, DataSize, ResetData），全部忽略。没有 S3 关机路径，没有 ExitBootServices 回调，因此正常运行时的 flush 依赖 OS/上层调用 `BlockIo.FlushBlocks` 或 ResetNotification。

---

## 4. 数据结构还原与协议 vtable

> 以下偏移均由二进制反汇编直接验证（例如 `AllocateZeroPool` 的大小、`lea`/`mov` 的常量偏移、EDK2 源码交叉核对）。签名（Signature）是 EDK2 常用的 `CR()` 宏安全校验：`CR(MemberPtr, Type, Member, Signature)` 用 `MemberPtr - offsetof(Member)` 得到对象指针并校验 `Signature`。

### 4.1 `NVME_CONTROLLER_PRIVATE_DATA`（大小 `0x148` = 328 字节，`AllocateZeroPool` 于 Start `0xf95`）

| 偏移 | 类型 | 字段名 | 说明 |
|---|---|---|---|
| `0x00` | `UINT32` | `Signature` | `SIGNATURE_32('N','V','M','E')` = `0x454d564e`；`CR()` 校验 |
| `0x04` | — | padding | 对齐到 8 字节 |
| `0x08` | `EFI_HANDLE` | `ControllerHandle` | Start 传入的控制器 handle |
| `0x10` | `EFI_HANDLE` | `ImageHandle` | Start 写入 `This->DriverBindingHandle`（= ImageHandle） |
| `0x18` | `EFI_HANDLE` | `DriverBindingHandle` | Start 写入 `This->DriverBindingHandle` |
| `0x20` | `EFI_PCI_IO_PROTOCOL *` | `PciIo` | Start 打开的 PciIo |
| `0x28` | `UINT64` | `PciAttributes` | `NvmeControllerInit` 中 `Attributes(Get)` 保存的原始属性（Stop 未恢复） |
| `0x30` | `EFI_DEVICE_PATH_PROTOCOL *` | `ParentDevicePath` | Start 打开的父设备路径 |
| `0x38` | `EFI_NVM_EXPRESS_PASS_THRU_MODE` | `PassThruMode` | 12 字节：`Attributes @0x38 = 0x0F`、`IoAlign @0x3c = 8`、`NvmeVersion @0x40 = 0x00010100`；从 `0x4f60` 模板复制 |
| `0x44` | — | padding | |
| `0x48` | `EFI_NVM_EXPRESS_PASS_THRU_PROTOCOL` | `Passthru` | 5 个指针：`Mode @0x48 = &PassThruMode (0x38)`；`PassThru @0x50 = 0x3890`；`GetNextNamespace @0x58 = 0x4334`；`BuildDevicePath @0x60 = 0x4490`；`GetNamespace @0x68 = 0x4430` |
| `0x70` | `NVME_ADMIN_CONTROLLER_DATA *` | `ControllerData` | Identify Controller 4 KB 缓冲（首次在 Init 里 AllocateZeroPool(0x1000)） |
| `0x78` | `UINT8 *` | `Buffer` | PciIo AllocateBuffer 得到的 6 页（0x6000）CPU 虚拟地址 |
| `0x80` | `UINT8 *` | `BufferPciAddr` | 上述 6 页 Map 后的设备物理地址 |
| `0x88` | `NVME_SQ *[3]` | `SqBuffer[3]` | CPU 虚拟 SQ 指针：`+0x88` Q0、`+0x90` Q1、`+0x98` Q2（指向 `Buffer+0/0x2000/0x4000`） |
| `0xa0` | `NVME_CQ *[3]` | `CqBuffer[3]` | CPU 虚拟 CQ 指针：`+0xa0` Q0、`+0xa8` Q1、`+0xb0` Q2（指向 `Buffer+0x1000/0x3000/0x5000`） |
| `0xb8` | `NVME_SQ *[3]` | `SqBufferPciAddr[3]` | 设备物理 SQ 指针（`BufferPciAddr+0/0x2000/0x4000`） |
| `0xd0` | `NVME_CQ *[3]` | `CqBufferPciAddr[3]` | 设备物理 CQ 指针（`BufferPciAddr+0x1000/0x3000/0x5000`） |
| `0xe8` | `NVME_SQTDBL[3]`（每个 4 字节：`UINT16 Sqt; UINT16 Rsvd`） | `SqTdbl[3]` | SQ tail 值：`+0xe8` Q0、`+0xec` Q1、`+0xf0` Q2 |
| `0xf4` | `NVME_CQHDBL[3]`（每个 4 字节：`UINT16 Cqh; UINT16 Rsvd`） | `CqHdbl[3]` | CQ head 值：`+0xf4` Q0、`+0xf8` Q1、`+0xfc` Q2 |
| `0x100` | `UINT16` | `AsyncSqHead` | Async SQ2 的硬件 head（来自 CQE.Sqhd） |
| `0x102` | `UINT8[3]` | `Pt[3]` | 每个队列当前期望的 Phase Tag：`+0x102` Q0、`+0x103` Q1、`+0x104` Q2 |
| `0x105` | — | padding | |
| `0x106` | `UINT16[3]` | `Cid[3]` | 每队列下一个 Command ID：`+0x106` Q0、`+0x108` Q1、`+0x10a` Q2 |
| `0x10c` | `NVME_CAP`（`UINT64`） | `Cap` | Mem.Read 2 × UINT32 读得：低 32 位在 `0x10c`，高 32 位在 `0x110`；`Cap.To` 字节位于 `0x10f`；`Cap.Dstrd` 位于 `0x110 & 0xF`；`Mpsmin` 位于 `0x112 & 0xF` |
| `0x114` | — | padding | |
| `0x118` | `VOID *` | `Mapping` | Map(6 页 CommonBuffer) 返回的 mapping token |
| `0x120` | `EFI_EVENT` | `TimerEvent` | 1 ms 周期定时器（回调 ProcessAsyncTaskList） |
| `0x128` | `LIST_ENTRY` | `AsyncPassThruQueue` | 非阻塞 PassThru 的 `NPAR` 请求链表头（16 字节） |
| `0x138` | `LIST_ENTRY` | `UnsubmittedSubtasks` | BlockIo2 尚未提交给硬件的 `NB2S` 子任务链表头（16 字节） |
| `0x148` | — | END | 结构总大小 0x148（0x138 + 0x10 = 0x148） |

**CR 换算**：`NVME_CONTROLLER_PRIVATE_DATA_FROM_PASS_THRU(p) = (NVME_CONTROLLER_PRIVATE_DATA *)((UINT8 *)p - 0x48)`，签名校验 `'NVME'`。二进制在多处直接 `lea rcx, [rbx + 0x48]` / `lea r14, [rcx - 0x48]`，完全吻合。

### 4.2 `NVME_DEVICE_PRIVATE_DATA`（大小 `0x11c8` = 4552 字节，`AllocateZeroPool` 于 Enumerate `0x45e`）

| 偏移 | 类型 | 字段名 | 说明 |
|---|---|---|---|
| `0x00` | `UINT32` | `Signature` | `'XSSD'` = `0x44535358`；`CR()` 校验 |
| `0x04` | — | padding | |
| `0x08` | `EFI_HANDLE` | `DeviceHandle` | child handle（由 `InstallMultipleProtocolInterfaces` 填充） |
| `0x10` | `EFI_HANDLE` | `ControllerHandle` | 父控制器 handle（= Private->ControllerHandle） |
| `0x18` | `EFI_HANDLE` | `DriverBindingHandle` | 父控制器 DriverBindingHandle |
| `0x20` | `EFI_DEVICE_PATH_PROTOCOL *` | `DevicePath` | 追加了 NVMe Namespace 节点的完整设备路径（堆） |
| `0x28` | `EFI_UNICODE_STRING_TABLE *` | `ControllerNameTable` | 两个 `AddUnicodeString2` 项（`"eng"` 与 `"en"` → ModelName） |
| `0x30` | `UINT32` | `NamespaceId` | NSID |
| `0x34` | — | padding | |
| `0x38` | `UINT64` | `NamespaceUuid` | 实际存放 `NamespaceData->Eui64`（不是 NGUID/UUID） |
| `0x40` | `EFI_BLOCK_IO_MEDIA` | `Media` | 0x30 字节；内部偏移见下表 |
| `0x70` | `EFI_BLOCK_IO_PROTOCOL` | `BlockIo` | `Revision @0x70 = 0x00020001`；`Media @0x78 = &Device->Media`；`Reset @0x80 = 0x2d20`；`ReadBlocks @0x88 = 0x2d8c`；`WriteBlocks @0x90 = 0x2e7c`；`FlushBlocks @0x98 = 0x2f6c` |
| `0xa0` | `EFI_BLOCK_IO2_PROTOCOL` | `BlockIo2` | `Media @0xa0 = &Device->Media`；`Reset @0xa8 = 0x303c`；`ReadBlocksEx @0xb0 = 0x3100`；`WriteBlocksEx @0xb8 = 0x3240`；`FlushBlocksEx @0xc0 = 0x3380` |
| `0xc8` | `EFI_DISK_INFO_PROTOCOL` | `DiskInfo` | 0x30 字节：`Interface @0xc8`（GUID `3ab14680-...`）；`Inquiry @0xd8 = 0x3648`；`Identify @0xe0 = 0x3654`；`SenseData @0xe8 = 0x3648`；`WhichIde @0xf0 = 0x36a0` |
| `0xf8` | `EFI_STORAGE_SECURITY_COMMAND_PROTOCOL` | `StorageSecurity` | `ReceiveData @0xf8 = 0x3524`；`SendData @0x100 = 0x35c0` |
| `0x108` | `LIST_ENTRY` | `AsyncQueue` | 该 namespace 的 `NB2R` 请求队列头（16 字节） |
| `0x118` | `EFI_LBA`（`UINT64`） | `NumBlocks` | 上游结构里有；本镜像未见读写（保持 0） |
| `0x120` | `CHAR16[80]` | `ModelName` | 160 字节（0xa0）：自定义 `"Mn Sn"` UTF-16 字符串，供 ComponentName 使用 |
| `0x1c0` | `NVME_ADMIN_NAMESPACE_DATA` | `NamespaceData` | 4096 字节（0x1000）：Identify Namespace 原始数据副本；DiskInfo Identify 返回它 |
| `0x11c0` | `NVME_CONTROLLER_PRIVATE_DATA *` | `Controller` | 回指所属控制器私有数据 |
| `0x11c8` | — | END | 0x11c0 + 8 = 0x11c8 |

**`EFI_BLOCK_IO_MEDIA`（Device+0x40，0x30 字节）实际布局**：

| Device 偏移 | Media 内偏移 | 字段 | 本镜像赋值 |
|---|---|---|---|
| `0x40` | `0x00` | `MediaId` (UINT32) | 0 |
| `0x44` | `0x04` | `RemovableMedia` (BOOLEAN) | FALSE |
| `0x45` | `0x05` | `MediaPresent` (BOOLEAN) | TRUE |
| `0x46` | `0x06` | `LogicalPartition` (BOOLEAN) | FALSE |
| `0x47` | `0x07` | `ReadOnly` (BOOLEAN) | FALSE |
| `0x48` | `0x08` | `WriteCaching` (BOOLEAN) | FALSE |
| `0x4c` | `0x0c` | `BlockSize` (UINT32) | `1 << LbaFormat[Flbas & 0xF].Lbads` |
| `0x50` | `0x10` | `IoAlign` (UINT32) | 8（来自 PassThruMode.IoAlign） |
| `0x58` | `0x18` | `LastBlock` (EFI_LBA) | `Nsze - 1` |
| `0x60` | `0x20` | `LowestAlignedLba` (EFI_LBA) | 1 |
| `0x68` | `0x28` | `LogicalBlocksPerPhysicalBlock` (UINT32) | 1 |
| `0x6c` | `0x2c` | padding | |

**CR 换算**：
- `NVME_DEVICE_PRIVATE_DATA_FROM_BLOCK_IO(b) = (Device *)((UINT8 *)b - 0x70)`
- `..._FROM_BLOCK_IO2(b2) = (Device *)((UINT8 *)b2 - 0xa0)`
- `..._FROM_DISK_INFO(d) = (Device *)((UINT8 *)d - 0xc8)`
- `..._FROM_STORAGE_SECURITY(s) = (Device *)((UINT8 *)s - 0xf8)`
- `DiskInfo->Identify` 中 `This + 0xf8 = Device + 0x1c0 = &Device->NamespaceData`。

### 4.3 异步 I/O 三个结构

#### 4.3.1 `NVME_PASS_THRU_ASYNC_REQ`（`NPAR`，0x58 = 88 字节，`0x3ec7` 处 AllocateZeroPool）

| 偏移 | 类型 | 字段名 | 说明 |
|---|---|---|---|
| `0x00` | `UINT32` | `Signature` | `'NPAR'` = `0x5241504e` |
| `0x04` | — | padding | |
| `0x08` | `LIST_ENTRY` | `Link` | 挂入 `Private->AsyncPassThruQueue` |
| `0x18` | `EFI_NVM_EXPRESS_PASS_THRU_COMMAND_PACKET *` | `Packet` | 调用者的 Packet 指针（用于回填 `NvmeCompletion`） |
| `0x20` | `UINT16` | `CommandId` | 来自 `Sq->Cid`；与 CQE.Cid 匹配 |
| `0x22` | — | padding | 到 0x28 |
| `0x28` | `VOID *` | `MapPrpList` | PRP List 的 Map token（需要 Unmap） |
| `0x30` | `UINTN` | `PrpListNo` | PRP List 页数（喂给 FreeBuffer） |
| `0x38` | `VOID *` | `PrpListHost` | PRP List 主机虚拟地址（喂给 FreeBuffer） |
| `0x40` | `VOID *` | `MapData` | 数据缓冲 Map token |
| `0x48` | `VOID *` | `MapMeta` | Metadata 缓冲 Map token |
| `0x50` | `EFI_EVENT` | `CallerEvent` | PassThru 的 `Event` 参数（BlockIo2 时为 Subtask->Event；外部非阻塞调用时为调用者 Event） |
| `0x58` | — | END | |

分配位置 `0x3ec7` 的 `edi=0x58`；填充偏移在 `0x3ef1..0x3f35` 与 `0x3f0d`（CallerEvent +0x50）等清晰可见。ProcessAsyncTaskList 中按 `Link(+0x08)` 遍历时，`[link+0x18]` 就是 CommandId、`[link+0x10]` 是 Packet（因为 link=NPAR+8），与反汇编一致。

#### 4.3.2 `NVME_BLKIO2_REQUEST`（`NB2R`，0x40 = 64 字节，`0x24e1`/`0x2919` 处分配）

| 偏移 | 类型 | 字段名 | 说明 |
|---|---|---|---|
| `0x00` | `UINT32` | `Signature` | `'NB2R'` = `0x5232424e` |
| `0x04` | — | padding | |
| `0x08` | `LIST_ENTRY` | `Link` | 挂入 `Device->AsyncQueue` |
| `0x18` | `EFI_BLOCK_IO2_TOKEN *` | `Token` | 调用者 Token（`Event` 在 Token+0，`TransactionStatus` 在 Token+8） |
| `0x20` | `UINTN` | `UnsubmittedSubtaskNum` | 尚未提交的 subtask 数量；提交流程与中止流程维护 |
| `0x28` | `BOOLEAN` | `LastSubtaskSubmitted` | 最后一个 subtask 已交给 ProcessAsyncTaskList/PassThru 后置 TRUE |
| `0x29` | — | padding | |
| `0x30` | `LIST_ENTRY` | `SubtasksQueue` | 已提交或待完成 subtask 的链表（用于判断何时能通知 Token） |
| `0x40` | — | END | |

#### 4.3.3 `NVME_BLKIO2_SUBTASK`（`NB2S`，0x38 = 56 字节，`0x24dc` 处分配）

| 偏移 | 类型 | 字段名 | 说明 |
|---|---|---|---|
| `0x00` | `UINT32` | `Signature` | `'NB2S'` = `0x5332424e` |
| `0x04` | — | padding | |
| `0x08` | `LIST_ENTRY` | `Link` | 在 `Private->UnsubmittedSubtasks`（未提交）或 `BlkIo2Request->SubtasksQueue`（已提交/待完成）间移动 |
| `0x18` | `BOOLEAN` | `IsLast` | 是否为该 BlockIo2 请求的最后一个分片 |
| `0x19` | — | padding | |
| `0x1c` | `UINT32` | `NamespaceId` | 传给 PassThru 的 NSID |
| `0x20` | `EFI_EVENT` | `Event` | 每个 subtask 的内部事件：`CreateEvent(EVT_NOTIFY_SIGNAL, TPL_NOTIFY, AsyncIoCallback, Subtask, &Event)` |
| `0x28` | `EFI_NVM_EXPRESS_PASS_THRU_COMMAND_PACKET *` | `CommandPacket` | 本 subtask 的 Packet（堆） |
| `0x30` | `NVME_BLKIO2_REQUEST *` | `BlockIo2Request` | 回指所属请求 |
| `0x38` | — | END | |

#### 4.3.4 相关 EDK2 公共结构（偏移用于 PassThru 代码）

**`EFI_NVM_EXPRESS_PASS_THRU_COMMAND_PACKET`（0x38 = 56 字节）**：

| 偏移 | 字段 | 宽度 | 说明 |
|---|---|---|---|
| `0x00` | `CommandTimeout` | UINT64 | 100 ns 单位；超时定时器 `SetTimer(TimerRelative, CommandTimeout)` |
| `0x08` | `TransferBuffer` | VOID * | 数据缓冲虚拟地址 |
| `0x10` | `TransferLength` | UINT32 | 数据长度；可能被 Mdts 截短 |
| `0x14` | padding | 4 | |
| `0x18` | `MetadataBuffer` | VOID * | 元数据缓冲 |
| `0x20` | `MetadataLength` | UINT32 | 元数据长度 |
| `0x24` | `QueueType` | UINT8 | 0=Admin，1=I/O；+0x25..0x27 padding |
| `0x28` | `NvmeCmd` | `EFI_NVM_EXPRESS_COMMAND *` | 命令结构 |
| `0x30` | `NvmeCompletion` | `EFI_NVM_EXPRESS_COMPLETION *` | 完成结构（16 字节） |

**`EFI_NVM_EXPRESS_COMMAND`（0x2c = 44 字节）**：

| 偏移 | 字段 | 说明 |
|---|---|---|
| `0x00` | `Cdw0`（`NVME_CDW0` 位域） | `Opcode [7:0]`，`FusedOperation [9:8]`，`Reserved [31:10]` |
| `0x04` | `Flags` | `CDW2_VALID 0x01, CDW3_VALID 0x02, CDW10_VALID 0x04, CDW11_VALID 0x08, CDW12_VALID 0x10, CDW13_VALID 0x20, CDW14_VALID 0x40, CDW15_VALID 0x80` |
| `0x08` | `Nsid` | 必须等于 PassThru 的 NamespaceId 参数 |
| `0x0c` | `Cdw2` | 写入 SQE `Rsvd2 @0x08` 低 32 位（`CDW2_VALID`） |
| `0x10` | `Cdw3` | 写入 SQE `Rsvd2 @0x0c` 高 32 位（`CDW3_VALID`） |
| `0x14` | `Cdw10` | 写入 SQE `+0x28` |
| `0x18` | `Cdw11` | 写入 SQE `+0x2c` |
| `0x1c` | `Cdw12` | 写入 SQE `+0x30` |
| `0x20` | `Cdw13` | 写入 SQE `+0x34` |
| `0x24` | `Cdw14` | 写入 SQE `+0x38` |
| `0x28` | `Cdw15` | 写入 SQE `+0x3c` |

**`EFI_NVM_EXPRESS_COMPLETION`（0x10 = 16 字节）**：`DW0`(+0)、`DW1`(+4)、`DW2`(+8)、`DW3`(+0xc)。它与硬件 CQE 16 字节布局一一对应：
- `DW0` = Command Specific
- `DW1` = Reserved
- `DW2` = `Sqhd`（低 16 位，+0x08）+ `Sqid`（高 16 位，+0x0a）
- `DW3` = `Cid`（低 16 位，+0x0c）+ `Status`（高 16 位，+0x0e；其中 bit0 为 Phase Tag，bits 8:1 为 Status Field，bits 11:9 为 Status Code Type）
二进制在同步/异步完成路径中把 16 字节 CQE 通过 `CopyMem` 整体复制到 `Packet->NvmeCompletion`（同步路径仅在错误时复制；异步路径总是复制），并直接按 `Cq+0x08`（Sqhd）、`Cq+0x0c`（Cid）、`Cq+0x0e`（Status，测试 `& 0x1FE`、`& 0xE00`、`& 1`）访问这些子字段。

**`EFI_NVM_EXPRESS_PASS_THRU_MODE`（12 字节）**：`Attributes @0x00 = 0x0F`、`IoAlign @0x04 = 8`、`NvmeVersion @0x08 = 0x00010100`。

**`EFI_BLOCK_IO_PROTOCOL` / `EFI_BLOCK_IO2_PROTOCOL` / `EFI_DISK_INFO_PROTOCOL` / `EFI_STORAGE_SECURITY_COMMAND_PROTOCOL`**：字段顺序与 UEFI 规范一致，具体地址已在 4.2 表中列出；`DiskInfo` 的 `Interface` GUID 是 `3ab14680-5d3f-4a4d-bcdc-cc380018c7f7`（NVMe 接口类型）。

**`NVME_CAP`（UDK2018 `Nvme.h` 位域，8 字节）**：

| 位 | 字段 | 大小 | 本驱动用途 |
|---|---|---|---|
| `15:0` | `Mqes` | 16 | 创建异步队列时限制 QSIZE（`min(Mqes,255)` / `min(Mqes,63)`）；读取位置是 Private+0x10c 低 16 位 |
| `16` | `Cqr` | 1 | 未用 |
| `18:17` | `Ams` | 2 | 未用 |
| `23:19` | 保留 | 5 | |
| `31:24` | `To` | 8 | PollMem 超时倍率（`To ? To : 1`）；字节位于 Private+0x10f |
| `35:32` | `Dstrd` | 4 | Doorbell stride；读取位置 `Private+0x110 & 0xF` |
| `36` | `Nssrs` | 1 | 未用 |
| `40:37` | `Css` | 4（历史定义） | 检查 `== 1`（仅 NVM command set）；读取位置 `Private+0x110 & 0x1E0` |
| `41` | `Bps` | 1 | 未用 |
| `43:42` | `Cps` | 2 | 未用 |
| `47:44` | 保留 | 4 | |
| `51:48` | `Mpsmin` | 4 | 计算最大传输长度 `1 << (Mpsmin + 12)`；读取位置 `Private+0x112 & 0xF` |
| `55:52` | `Mpsmax` | 4 | 未用 |
| `63:56` | 保留/PMRS/CMR | 8 | 未用 |

**`NVME_CC`（`0x14`，4 字节）与 `NVME_CSTS`（`0x1C`，4 字节）**：见 3.1 表；二进制对 `CC` 用 `Mem.Read/Write` 32 位，对 `CSTS` 用 `PollMem` 32 位（Mask/Value 只取 bit0/bit2-3）。

### 4.4 `.data` 协议 vtable / 函数指针表汇总

| .data 地址 | 结构 | 字段 | 值 | 安装位置/备注 |
|---|---|---|---|---|
| `0x4f30` | `gNvmExpressDriverBinding` | Supported | `0xc9c` | ImageHandle（Entry） |
| `0x4f38` | 同上 | Start | `0xdf8` | |
| `0x4f40` | 同上 | Stop | `0x1230` | |
| `0x4f48` | 同上 | Version | `0x00000010` | |
| `0x4f50` | 同上 | ImageHandle | 运行时写入 | Entry |
| `0x4f58` | 同上 | DriverBindingHandle | 运行时写入（= ImageHandle） | Entry |
| `0x4f60` | `gNvmExpressPassThruMode` | Attributes / IoAlign / NvmeVersion | `0x0F / 8 / 0x00010100` | 模板（Start 复制到 Private+0x38） |
| `0x4f70` | `gNvmExpressDriverSupportedEfiVersion` | Length / FirmwareVersion | `8 / 0x00020028`（后者运行时写） | ImageHandle（Entry） |
| `0x4f78` | `gNvmExpressDiskInfoTemplate` | Interface GUID | `3ab14680-5d3f-4a4d-bcdc-cc380018c7f7` | 模板（Enumerate 复制到 Device+0xc8） |
| `0x4f88` | 同上 | Inquiry | `0x3648` | |
| `0x4f90` | 同上 | Identify | `0x3654` | |
| `0x4f98` | 同上 | SenseData | `0x3648` | |
| `0x4fa0` | 同上 | WhichIde | `0x36a0` | |
| `0x4fa8` | `gNvmExpressComponentName2` | GetDriverName | `0x36ac` | **未安装**（无代码引用 0x4fa8） |
| `0x4fb0` | 同上 | GetControllerName | `0x36e0` | |
| `0x4fb8` | 同上 | SupportedLanguages | `0x5024`（`"en"`） | 被 Enumerate 的 AddUnicodeString2 引用 |
| `0x4fc0` | `gNvmExpressComponentName` | GetDriverName | `0x36ac` | ImageHandle（Entry） |
| `0x4fc8` | 同上 | GetControllerName | `0x36e0` | |
| `0x4fd0` | 同上 | SupportedLanguages | `0x5020`（`"eng"`） | |
| `0x4fd8` | `mNvmExpressControllerNameTable[0]` | Language / UnicodeString | `0x5028`（`"eng;en"`）/ `0x5058`（`L"NVM Express Controller"`） | `GetControllerName` 用于 ControllerHandle 自身 |
| `0x4fe8` | `mNvmExpressControllerNameTable[1]` | Language / UnicodeString | `0 / 0` | 结束项 |
| `0x4ff8` | `mNvmExpressDriverNameTable[0]` | Language / UnicodeString | `0x5028` / `0x5030`（`L"NVM Express Driver"`） | `GetDriverName` |
| `0x5008` | `mNvmExpressDriverNameTable[1]` | Language / UnicodeString | `0 / 0` | 结束项 |

**结构体内的 vtable 指针**（运行时填充）：

| 所在结构 | 字段 | 值 |
|---|---|---|
| `Private+0x48`（`Passthru`） | `Mode` / `PassThru` / `GetNextNamespace` / `BuildDevicePath` / `GetNamespace` | `&Private->PassThruMode` / `0x3890` / `0x4334` / `0x4490` / `0x4430` |
| `Device+0x70`（`BlockIo`） | Revision / Media / Reset / ReadBlocks / WriteBlocks / FlushBlocks | `0x00020001` / `&Device->Media` / `0x2d20` / `0x2d8c` / `0x2e7c` / `0x2f6c` |
| `Device+0xa0`（`BlockIo2`） | Media / Reset / ReadBlocksEx / WriteBlocksEx / FlushBlocksEx | `&Device->Media` / `0x303c` / `0x3100` / `0x3240` / `0x3380` |
| `Device+0xc8`（`DiskInfo`） | Interface / Inquiry / Identify / SenseData / WhichIde | 见上 / `0x3648` / `0x3654` / `0x3648` / `0x36a0` |
| `Device+0xf8`（`StorageSecurity`） | ReceiveData / SendData | `0x3524` / `0x35c0` |

**PciIo vtable 偏移（本驱动实际用到的）**：

| 偏移 | 成员 | 使用位置 |
|---|---|---|
| `0x00` | `PollMem` | ControllerInit 等 CSTS.RDY / Shutdown 等待 |
| `0x10` | `Mem.Read` | 读 CAP / CC |
| `0x18` | `Mem.Write` | 写 CC / AQA / ASQ / ACQ / doorbell |
| `0x30` | `Pci.Read` | Supported 读 PCI class code（offset 9, 3 bytes） |
| `0x48` | `Map` | Start 6 页 CommonBuffer、PassThru 数据/元数据/PRP List |
| `0x50` | `Unmap` | 对应清理 |
| `0x58` | `AllocateBuffer` | Start 6 页、PassThru PRP List |
| `0x60` | `FreeBuffer` | 对应清理 |
| `0x78` | `Attributes` | ControllerInit Get/Supported/Enable |

---

## 5. 全函数表

> 地址为 RVA（= 文件偏移，imagebase=0）；“大小”列是到下一个函数入口的差值，**包含函数尾部用于对齐的 `int3` 填充**（例如 0x1c0 函数体实际到 0x312，0x313 为填充）。EDK2 名称来自与上游 `MdeModulePkg/Bus/Pci/NvmExpressDxe` 的对照；“内联”表示上游独立函数在二进制里被合并进调用者。

| 地址 | 大小 | 推断名称 / EDK2 对应 | 角色与关键调用/备忘 |
|---|---|---|---|
| `0x1c0` | `0x154` | `NvmExpressUnload`（含 `EfiLibUninstall...` 逻辑） | LoadedImage->Unload 回调：`LocateHandleBuffer(PassThru)` → 逐个 `DisconnectController(h, ImageHandle, NULL)`；`UninstallMultipleProtocolInterfaces(ImageHandle, DriverBinding, DriverSupportedEfiVersion)`；逐个 `HandleProtocol + UninstallProtocolInterface` 卸载 ComponentName 与 ComponentName2；`FreePool(Handles)`。调用 gBS +0x138/+0x110/+0x150/+0x98/+0x90/+0x48 |
| `0x314` | `0xc8` | `_ModuleEntryPoint`（含 `NvmExpressDriverEntry` + `EfiLibInstallDriverBindingComponentName2` 内联） | 保存 gST/gBS/gImageHandle；`HandleProtocol(LoadedImage)` 并写 `Unload=0x1c0`；安装 DriverBinding + ComponentName（不含 CN2）；写 `DriverSupportedEfiVersion.FirmwareVersion=0x20028` 并安装；返回状态 |
| `0x3dc` | `0x554` | `EnumerateNvmeDevNamespace`（含 `InitializeDiskInfo` 等） | Identify Namespace → Ncap==0 拒绝 → 分配 0x11c8 Device → 填 Media/BlockIo/BlockIo2/DiskInfo/StorageSecurity/NamespaceData → BuildDevicePath + AppendDevicePathNode → `LocateDevicePath` 查重 → 安装接口（DevicePath/BlockIo/BlockIo2/DiskInfo，条件 StorageSecurity）→ `OpenProtocol(... BY_CHILD_CONTROLLER)` → 自定义 `"Mn Sn"` ModelName → `AddUnicodeString2`×2。调用 `0x1678`（IdentifyNamespace）、`0x4490`（BuildDevicePath）、`0x49d4`（AppendDevicePathNode）、`0x4be0`（AddUnicodeString2）、gBS +0xb8/+0x150/+0x80/+0x118 等 |
| `0x930` | `0x36c` | `ProcessAsyncTaskList` | 1 ms 定时器回调：提交 `UnsubmittedSubtasks`（`NB2S`）到 `Passthru.PassThru`（Event=Subtask->Event，满/`NOT_READY` 则回队首）；收割 CQ2：按 CQE.Cid 匹配 `NPAR`，拷贝 CQE、Unmap/Free、Signal CallerEvent、更新 `AsyncSqHead`、推进 `CqHdbl[2]`/`Pt[2]`、写 CQ2 head doorbell。调用 `0x3890`（PassThru）、gBS SignalEvent/FreePool/RaiseTPL/RestoreTPL |
| `0xc9c` | `0x15c` | `NvmExpressDriverBindingSupported` | RemainingDevicePath 校验（End 或 Type3/SubType0x17/Len16）；OpenProtocol DevicePath BY_DRIVER（ALREADY_STARTED→SUCCESS）→Close；OpenProtocol PciIo BY_DRIVER（ALREADY_STARTED→SUCCESS）；`PciIo->Pci.Read` class code（0x09..0x0b）判 `02/08/01`；Close PciIo |
| `0xdf8` | `0x438` | `NvmExpressDriverBindingStart`（含 `DiscoverAllNamespaces`/ResetNotification 注册内联） | 打开 DevicePath/PciIo（BY_DRIVER）；ALREADY_STARTED 时取 PassThru 复用 Private；分配 Private(0x148)、AllocateBuffer(6 页)、Map(CommonBuffer 0x6000)；初始化字段与 Passthru vtable；`NvmeControllerInit(0x1728)`；CreateEvent+SetTimer 1 ms（回调 0x930）；InstallMultipleProtocolInterfaces(PassThru)；`mNvmeControllerNumber` 0→1 时 LocateProtocol(ResetNotification)+RegisterResetNotify(0x1e64)；按 RemainingDevicePath 全量/单个枚举（调用 0x4334 / 0x4430 / 0x3dc）；失败清理 Unmap/FreeBuffer/FreePool/CloseEvent/CloseProtocol |
| `0x1230` | `0x448` | `NvmExpressDriverBindingStop`（含 `UnregisterNvmeNamespace` 内联） | 无 child：取 PassThru、等待 `AsyncPassThruQueue`/`UnsubmittedSubtasks` 清空（RaiseTPL/Stall100）、卸载 PassThru、CloseEvent、Unmap、FreeBuffer(6)、FreePool(ControllerData/Private)、CloseProtocol(PciIo/DevicePath)、`--mNvmeControllerNumber` 归零则 UnregisterResetNotify。有 child：逐个 `UnregisterNvmeNamespace`（取 BlockIo→Device、等 Device->AsyncQueue、CloseProtocol BY_CHILD_CONTROLLER、卸载 DevicePath/BlockIo/BlockIo2/DiskInfo、条件卸载 StorageSecurity、FreePool DevicePath/NameTable/Device），失败返回 DEVICE_ERROR |
| `0x1678` | `0xb0` | `NvmeIdentifyNamespace` | 构造 Admin Identify（opcode 6, Flags 0x04, Nsid=arg, Cdw10=0 CNS=0, Timeout 50M, len 4096, QueueType 0），调用 `Private->Passthru.PassThru(&Passthru, Nsid, &Packet, NULL)`；返回状态 |
| `0x1728` | `0x73c` | `NvmeControllerInit`（内联全部 HCI 寄存器/队列辅助函数） | Attributes Get/Supported 0x8700/Enable；Mem.Read CAP 8B；Cap.Css==1 校验；清软件队列状态；CC 清 En + PollMem CSTS.RDY=0（0.5s×To；TIMEOUT→DEVICE_ERROR）；AQA=0x10001、ASQ/ACQ、ZeroMem 0x6000、填 3 组队列指针；写 AQA/ASQ/ACQ；写 CC=0x00460001 + PollMem RDY=1；分配/复用 ControllerData(0x1000) 并 Identify Controller（失败 Free+NOT_FOUND）；死 CopyMem Sn/Mn；循环 QID1..2 Create IO CQ（opcode 5，QSIZE 1 / min(Mqes,255)，CDW11=1）；循环 QID1..2 Create IO SQ（opcode 1，QSIZE 1 / min(Mqes,63)，CDW11=1\|(QID<<16)） |
| `0x1e64` | `0x1e0` | `NvmeShutdownAllControllers` | ResetNotification 回调：LocateHandleBuffer(PciIo)→OpenProtocolInformation 过滤 Attributes&0x10 且 AgentHandle==gImageHandle→OpenProtocol(PassThru GET_PROTOCOL)→读 CC、置 SHN=1（清 bit15 设 bit14）、写 CC→PollMem(CSTS, Mask 0xC, Value 8, 45s=0x1AD27480)；不检查结果、不释放 Handles/OpenInfos |
| `0x2044` | `0x1b4` | `NvmeRead`（内联 `ReadSectors` + 分片循环） | 等 Device->AsyncQueue 清空（RaiseTPL(16)/Stall100）；Mdts 或 1024 块分片；构造 I/O Read（opcode 2, Nsid, Cdw10/11=LBA, Cdw12=(Chunk-1), Flags 0x1c, Timeout 50M, QueueType 1）；`PassThru` 同步提交；返回状态 |
| `0x21f8` | `0x1c0` | `NvmeWrite`（内联 `WriteSectors` + 分片循环） | 同 NvmeRead，但 opcode 1 且 `Cdw12 = ((Chunk-1)&0xFFFF) \| BIT30 (FUA)` |
| `0x23b8` | `0xf4` | `AsyncIoCallback` | Subtask 事件通知回调：CloseEvent；若 `Token->TransactionStatus==0`，检查 CQE SCT/SC（`&0xE00`/`&0x1FE`）非 0 则设 `EFI_DEVICE_ERROR`；从 `BlkIo2Request->SubtasksQueue` 移除 Subtask；若队列空且 `LastSubtaskSubmitted` 则移除并释放 Request、SignalEvent(Token->Event)；释放 Command/Completion/Packet/Subtask |
| `0x24ac` | `0x438` | `NvmeAsyncRead`（内联 `AsyncReadSectors`） | 分配 `NB2R`(0x40) 挂入 `Device->AsyncQueue`；初始化 `SubtasksQueue`；按 Mdts/1024 分片；每片分配 `NB2S`(0x38)、Packet(0x40)、Command(0x2c)、Completion(0x10)；CreateEvent(EVT_NOTIFY_SIGNAL, TPL_NOTIFY, 0x23b8, Subtask, &Subtask->Event)；填 Read 命令；InsertTailList(Private->UnsubmittedSubtasks) 并 `UnsubmittedSubtaskNum++`；Ensure IsLast 置 TRUE；失败时根据队列状态清理/置错误并可能 Signal Token |
| `0x28e4` | `0x43c` | `NvmeAsyncWrite`（内联 `AsyncWriteSectors`） | 同 AsyncRead，但 Write 命令（opcode 1，Cdw12 FUA bit30） |
| `0x2d20` | `0x6c` | `NvmeBlockIoReset` | This 空→INVALID；RaiseTPL(TPL_CALLBACK=8)；`NvmeControllerInit(Private)`；失败映射 DEVICE_ERROR；RestoreTPL |
| `0x2d8c` | `0xf0` | `NvmeBlockIoReadBlocks` | 参数检查（This/MediaId/Buffer 非空/BufferSize==0 成功/块大小整除/LBA 范围/IoAlign）；RaiseTPL(8)；调用 `0x2044 NvmeRead`；RestoreTPL |
| `0x2e7c` | `0xf0` | `NvmeBlockIoWriteBlocks` | 同上，调用 `0x21f8 NvmeWrite` |
| `0x2f6c` | `0xd0` | `NvmeBlockIoFlushBlocks`（内联 `NvmeFlush`） | This 空→INVALID；RaiseTPL(8)；填 Flush 命令（opcode 0, Nsid, Timeout 50M, QueueType 1, 无数据）；`PassThru`；RestoreTPL |
| `0x303c` | `0xc4` | `NvmeBlockIoResetEx` | 等 `Private->AsyncPassThruQueue` 与 `Private->UnsubmittedSubtasks` 清空（TPL_NOTIFY + Stall100）；RaiseTPL(8)；`NvmeControllerInit`；失败→DEVICE_ERROR；RestoreTPL |
| `0x3100` | `0x140` | `NvmeBlockIoReadBlocksEx` | 参数检查同 BlockIo；BufferSize==0 时若 Token&&Event 则 Token->TransactionStatus=0 + SignalEvent；RaiseTPL(8)；Token&&Event → `Token->TransactionStatus=0; NvmeAsyncRead`；否则 `NvmeRead`；RestoreTPL |
| `0x3240` | `0x140` | `NvmeBlockIoWriteBlocksEx` | 同上，AsyncWrite / Write |
| `0x3380` | `0xa0` | `NvmeBlockIoFlushBlocksEx` | This 空→INVALID；等 `Device->AsyncQueue` 清空（TPL_NOTIFY+Stall100）；若有 Token&&Event 则 Token->TransactionStatus=0 + SignalEvent；返回 EFI_SUCCESS（**不发 Flush 命令**） |
| `0x3420` | `0x104` | `TrustTransferNvmeDevice` | 构造 Security Send(0x81)/Receive(0x82) Admin 命令：Flags 0x0C、Cdw10=(ProtocolId<<24)\|(bswap16(Specific)<<8)、Cdw11=TransferLength、Nsid=0、Timeout、QueueType 0；调 PassThru；非 Send 时设置 *TransferLengthOut（失败 0，成功=长度） |
| `0x3524` | `0x9c` | `NvmeStorageSecurityReceiveData` | 参数检查（PayloadBuffer/PayloadTransferSize 非空且 Size!=0）；CR 取 Device；MediaId/MediaPresent 检查；调 `0x3420`（IsTrustSend=FALSE） |
| `0x35c0` | `0x88` | `NvmeStorageSecuritySendData` | 参数检查（PayloadBuffer 空且 Size!=0→INVALID）；CR 取 Device；MediaId/MediaPresent 检查；调 `0x3420`（IsTrustSend=TRUE） |
| `0x3648` | `0xc` | `NvmExpressDiskInfoInquiry` | stub：返回 `EFI_NOT_FOUND (0xE)` |
| `0x3654` | `0x4c` | `NvmExpressDiskInfoIdentify` | 若 `*IdentifyDataSize < 0x1000` → 写回 0x1000 并返回 `EFI_BUFFER_TOO_SMALL (5)`；否则从 `This+0xf8`（Device->NamespaceData）CopyMem 4096 字节并写 `*Size=0x1000`，返回 SUCCESS |
| `0x36a0` | `0xc` | `NvmExpressDiskInfoWhichIde` | stub：返回 `EFI_UNSUPPORTED (3)` |
| `0x36ac` | `0x34` | `NvmExpressComponentNameGetDriverName` | 调 `LookupUnicodeString2(Language, This->SupportedLanguages, 0x4ff8, DriverName, This==0x4fc0)`（0x4ab0） |
| `0x36e0` | `0x1b0` | `NvmExpressComponentNameGetControllerName` | 以 PciIo BY_DRIVER 返回 ALREADY_STARTED 判断 managed device；ChildHandle!=NULL 时 `OpenProtocolInformation(PassThru)` 找匹配 child 且 `Attributes&8` 的项，再 `OpenProtocol(Child,BlockIo,GET_PROTOCOL)` 取 `Device->ControllerNameTable`；ChildHandle==NULL 用 `0x4fd8` 表；调 `LookupUnicodeString2` |
| `0x3890` | `0xaa4` | `NvmExpressPassThru`（内联 `NvmeCreatePrpList`、`AbortAsyncPassThruTasks`） | 校验、Mdts 截断、三队列选择与 SQ2 满检查、SQE 构造、Map 数据/元数据、PRP/PRP List、CDW2/3 与 CDW10..15 填入、SQ doorbell、异步 NPAR 入队（TPL_NOTIFY）、同步定时器+phase 轮询、完成状态判定与仅错误时 CQE 拷贝、CQ head 推进/phase 翻转/CQ doorbell、Admin Event Signal、超时重置控制器+中止异步任务、EXIT 清理。详见 3.4.2 |
| `0x4334` | `0xfc` | `NvmExpressGetNextNamespace` | 参数检查；0xFFFFFFFF→从 1 Identify；否则检查 >Nn(INVALID) 和 next>Nn(NOT_FOUND)；分配 4096、`0x1678 IdentifyNamespace`，成功写回 *NamespaceId；FreePool；返回状态 |
| `0x4430` | `0x60` | `NvmExpressGetNamespace` | 校验指针；Type!=3→UNSUPPORTED；SubType!=0x17→UNSUPPORTED；Len!=16→NOT_FOUND；NSID==0 或 >Nn→NOT_FOUND；写 *NamespaceId，返回 SUCCESS |
| `0x4490` | `0x12c` | `NvmExpressBuildDevicePath` | 校验指针；NSID 0 或 >Nn→NOT_FOUND；分配 16B 节点（头 0x00101703，NSID@+4）；分配 4096 调 `0x1678` 取 Eui64（+0x78）写 Node+8；成功返回节点，失败 FreePool 并返回错误 |
| `0x45bc` | `0x1b4` | `CopyMem`（BaseMemoryLib，外提） | `memcpy(Dest=rcx, Src=rdx, Len=r8)`；大量用于 CopyMem（可能逐字节/逐 8 字节循环；实现由编译器生成，不影响语义） |
| `0x4770` | `0x74` | `ZeroMem`（BaseMemoryLib，外提） | `memset(Buffer=rcx, 0, Length=rdx)` |
| `0x47e4` | `0x30` | `AllocatePool` 桩（`AllocateZeroPool` 内联后的 `AllocatePool(EfiBootServicesData, size)`） | 特殊 ABI：size 在 `RDX`（`RCX` 被忽略/不使用），内部固定 `memoryType = 4` 调用 `gBS->AllocatePool`（gBS+0x40，参数 rcx=4, rdx=size, r8=&buf）；成功返回指针，失败返回 NULL。调用者随后通常调用 `0x4770 ZeroMem` |
| `0x4814` | `0x44` | `AllocateCopyPool`（MemoryAllocationLib，外提/裁剪） | 调用 `0x47e4`（size=rdx）分配；若成功且源非空且 dest != src，则 `CopyMem(dest, src=r8, len=rdx)`；返回指针（0/非 0 失败）。具体寄存器约定是编译器外提后的形态（rcx 未用、size 在 rdx、src 在 r8） |
| `0x4858` | `0x40` | Device Path 合法性检查 helper（`IsDevicePathValid` 风格） | 循环遍历节点：遇到 End（0x7f/0xff）检查 Length 是否为 4 并返回 TRUE；非 End 则检查 NodeLength >= 4、无溢出、总长不越界；否则 FALSE |
| `0x4898` | `0x48` | `GetDevicePathSize`（DevicePathLib，外提） | 先调 `0x4858` 验证；再走到 End 节点，返回 `End - Start + EndNodeLength`（即设备路径总字节数）；空/非法返回 0 |
| `0x48e0` | `0xf4` | `AppendDevicePath`（DevicePathLib，外提） | 计算两段 DevicePath 大小、分配合并缓冲、复制两段（去掉第一段的 End 节点），末尾写 End 节点；空输入/分配失败返回 NULL |
| `0x49d4` | `0xdc` | `AppendDevicePathNode`（DevicePathLib，外提） | 计算 `GetDevicePathSize(Parent)` + `NodeLength` + `sizeof(END)`，分配并复制父路径（去 End）、节点、End 节点（`0x5088` 的 `7f ff 04 00`）；返回新路径 |
| `0x4ab0` | `0x130` | `LookupUnicodeString2`（UefiLib，外提） | 参数 `(Language, SupportedLanguages, UnicodeStringTable, UnicodeString, Iso639Language)`；按语言（含 `eng`/`en` 兼容标志）在表里查找，返回 SUCCESS/UNSUPPORTED/INVALID_PARAMETER |
| `0x4be0` | `0x244` | `AddUnicodeString2`（UefiLib，外提） | 参数 `(Language, SupportedLanguages, &Table, UnicodeString, Iso639Language)`；查重后分配 `EFI_UNICODE_STRING_TABLE` 项，`AllocateCopyPool` 语言字符串与 Unicode 字符串并插入表尾；返回状态 |
| `0x4e24` | `0x32` | `AsciiStrnCmp` 类比较 helper（BaseLib，外提） | 按字节比较两个 ASCII 串最多 N（RCX/RDX/R8 语义由调用者 0x4ab0/0x4be0 使用）；返回差值/0 |

**函数数量核对**：表中共 **46 个函数**，覆盖 `.text` `0x1c0..0x4e56` 全部可执行字节；除 `int3` 对齐填充外无未识别代码。

**调用关系概览（主要边）**：

```text
0x314 _ModuleEntryPoint
  ├─ (inline) UefiBootServicesTableLib + EfiLibInstallDriverBindingComponentName2
  └─ LoadedImage->Unload = 0x1c0

DriverBinding 0x4f30
  ├─ Supported 0xc9c ── gBS OpenProtocol/CloseProtocol, PciIo->Pci.Read
  ├─ Start 0xdf8 ──┬─ NvmeControllerInit 0x1728 ──┬─ NvmeIdentifyNamespace 0x1678 ── PassThru 0x3890
  │                │                              └─ (Create IO CQ/SQ via PassThru 0x3890)
  │                ├─ ProcessAsyncTaskList 0x930 (timer)
  │                ├─ EnumerateNvmeDevNamespace 0x3dc ──┬─ IdentifyNamespace 0x1678
  │                │                                    ├─ BuildDevicePath 0x4490 ── IdentifyNamespace 0x1678
  │                │                                    ├─ AppendDevicePathNode 0x49d4 ── GetDevicePathSize 0x4898 / IsValid 0x4858
  │                │                                    └─ AddUnicodeString2 0x4be0
  │                ├─ GetNextNamespace 0x4334 ── IdentifyNamespace 0x1678
  │                ├─ GetNamespace 0x4430
  │                └─ NvmeShutdownAllControllers 0x1e64 (via ResetNotify callback)
  └─ Stop 0x1230 (child unregister inline; cleanup; ResetNotify unregister)

BlockIo wrappers: 0x2d20 Reset→0x1728; 0x2d8c Read→0x2044; 0x2e7c Write→0x21f8; 0x2f6c Flush→0x3890
BlockIo2 wrappers: 0x303c ResetEx→0x1728; 0x3100 ReadEx→0x24ac or 0x2044; 0x3240 WriteEx→0x28e4 or 0x21f8; 0x3380 FlushEx (wait only)
0x2044 NvmeRead / 0x21f8 NvmeWrite → 0x3890 PassThru
0x24ac NvmeAsyncRead / 0x28e4 NvmeAsyncWrite → (queue Subtasks) → 0x930 ProcessAsyncTaskList → 0x3890 PassThru
0x930 ProcessAsyncTaskList → SignalEvent → 0x23b8 AsyncIoCallback
StorageSecurity 0x3524/0x35c0 → 0x3420 TrustTransferNvmeDevice → 0x3890 PassThru
ComponentName 0x36ac/0x36e0 → 0x4ab0 LookupUnicodeString2
DiskInfo 0x3648/0x3654/0x36a0 (leaf stubs / memcpy)
```

---

## 6. EDK2 版本判定、特性矩阵、定制差异与已知 bug

### 6.1 源码年代判定（证据链）

| 证据 | 二进制表现 | 结论 |
|---|---|---|
| FFS Name GUID | `5be3bdf4-53cf-46a3-a6a9-73c34a6e5ee3` | 与 EDK2 `NvmExpressDxe.inf` 的 `FILE_GUID` 完全一致 |
| `PassThru` 数据缓冲映射条件（`0x3a3d..0x3a5d`） | `(Opc & 3) != 0 && !(QueueType == 0 && (Opc == 1 \|\| Opc == 5))` | 对应上游 commit `748cd9a680`（2018-01-23，“Fix data buffer not mapped for Write cmd”）之后的代码；此前旧代码会误跳过 NVM Write（opcode 1）的 Map |
| PRP List 分配/映射失败返回值（`0x3c46..0x3c4b`、`0x3d53..0x3d6f`） | 以 `rdi=0` 走到返回 → `EFI_SUCCESS` | 对应上游 commit `67d3e63c2c`（2018-04-23，“return error code in error path”）**之前**的代码 |
| 完成 CQE 拷贝策略（`0x41e7..0x422a`） | 仅错误时 CopyMem 到 `Packet->NvmeCompletion`；成功路径不拷贝 | 2018-10-18 之前上游行为（之后改为无论成功失败都拷贝） |
| 有数据传输命令的旧检查（`0x3a63..0x3a74`） | `TransferLength == 0 \|\| TransferBuffer == NULL` → `EFI_INVALID_PARAMETER`（位于 need_map 分支内，因此仅对需要映射的有数据命令生效） | 2018-10-17 之后上游才放宽/细化此检查（允许零长传输等）；二进制是旧逻辑 |
| 异步队列大小（`0x1ccf..0x1ce8` CQ / `0x1dcb..0x1de5` SQ / `0x3bb4..0x3bcd` SQ2 满检查 / `0x0c0f..0x0c28` CQ2 回绕） | 创建 CQ：`min(Mqes,255)`，SQ：`min(Mqes,63)`；但 PassThru 的 SQ2 满检查固定 `& 0x3F`、ProcessAsyncTaskList 的 CQ2 回绕固定 `>255` | 2019-09-03 上游“async queue size fix”之前的行为（后续版本会按 `Mqes` 动态处理） |
| `NVME_CONTROLLER_PRIVATE_DATA` 布局 | 没有 `CreateIoQueue` 字段；`Pt` 在 +0x102，`AsyncSqHead` +0x100，`Cid` +0x106；`Cap` +0x10c | 2018-10-23 “Add CreateIoQueue support”之前的布局；也没有 2019-02-11 的 StatusCode 字段 |
| 其他功能 | 无 MediaSanitize（2024 加入），无 `GetLogPage`/SMART 封装，无 StatusCode 上报 | 进一步确认是 2018 年早期代码 |

**结论**：这份驱动的源代码等价于 **tianocore/edk2 `MdeModulePkg/Bus/Pci/NvmExpressDxe` 在 2018-01-23 之后、2018-04-23 之前**的版本（大约 2018 年 2–4 月，UDK2018 同期/之后的 master 快照），并叠加了前述本地定制（PollMem、ModelName、去 DEBUG、不装 CN2、合并 PCI 属性 Enable 等）。它不是最新的 EDK2，也不是最早的 UDK2014/2015 版本（那些版本没有 ResetNotification、没有 UEFI 2.5 PassThru 的完整支持、没有非阻塞 BlockIo2 等）。

### 6.2 特性矩阵

| 特性 | 是否存在 | 二进制依据 / 说明 |
|---|---|---|
| UEFI Driver Model（Supported/Start/Stop + Unload） | ✅ | 0x4f30 binding、0x1c0 Unload、0x314 Entry |
| PCI class 判定（Base 0x01 / Sub 0x08 / PI 0x02） | ✅ | `0xc9c`：PciIo->Pci.Read offset 9 读 3 字节 |
| Vendor/Device ID 白名单或 quirk | ❌ | `c9c` 只检查 class code，不读 VID/DID |
| ComponentName | ✅ | 0x4fc0 安装（ImageHandle） |
| ComponentName2 | ⚠️ 代码存在但未安装 | 0x4fa8 结构体无任何引用；Entry 只装 CN；Unload 仍尝试卸载 CN2 |
| DriverSupportedEfiVersion（UEFI 2.40） | ✅ | 0x4f70；`0x00020028` |
| `EFI_NVM_EXPRESS_PASS_THRU_PROTOCOL`（UEFI 2.5） | ✅ | GUID 0x4eb0；Mode Attributes=0x0F、IoAlign=8、NvmeVersion=0x10100 |
| PassThru 非阻塞（Event） | ✅ | IO 队列 2 + NPAR + 1 ms timer；Admin 队列只同步+完成时 Signal |
| PRP 传输 | ✅ | PRP[0]/PRP[1]/PRP List（511+1 链式） |
| SGL 传输 | ❌ | SQE 清零，无 SGL 构造代码；无 Psdt 检查（ASSERT 被 NDEBUG 去掉） |
| CDW2/CDW3/CDW10..15 可定制 Qword flags | ✅ | `Flags` 位控制写入；Flags bit7 用符号判断 |
| Metadata Buffer 支持 | ✅ | Map MetadataBuffer → Mptr |
| Admin Queue（2 项） | ✅ | AQA=0x00010001 |
| 同步 I/O Queue（2 项） | ✅ | QID1 QSIZE=1；BlockIo 阻塞命令与 Admin 都走 2 项队列 |
| 异步 I/O Queue（SQ 最多 64 项，CQ 最多 256 项） | ✅ | QID2：min(Mqes,63)/min(Mqes,255)；1 ms timer 驱动（固定 4 KB 页） |
| 多 namespace | ✅ | 1..Nn 扫描；每个 active namespace 一个 child |
| 活跃 namespace 判定（Ncap） | ✅ | Enumerate 里 `Ncap == 0` → 跳过 |
| BlockIo（Revision 2） | ✅ | 0x70 结构体；Read/Write/Flush/Reset 均实现 |
| BlockIo2（非阻塞） | ✅ | 0xa0 结构体；ReadEx/WriteEx/FlushEx/ResetEx；Token/Event |
| FUA（Force Unit Access）写穿 | ✅ | WriteSectors/AsyncWriteSectors：Cdw12 \| BIT30 |
| Flush（NVMe opcode 0） | ✅（仅 BlockIo FlushBlocks） | 0x2f6c 构造 Flush 命令；BlockIo2 FlushBlocksEx 仅等待+Signal，不发命令 |
| Mdts 最大传输限制 | ✅ | BlockIo 分片（Mdts=0 用 1024 块）；PassThru 截断并返回 BAD_BUFFER_SIZE |
| DiskInfo（NVMe interface GUID） | ✅ | Identify 拷贝 Device->NamespaceData 4 KB；Inquiry/SenseData → NOT_FOUND；WhichIde → UNSUPPORTED |
| StorageSecurityCommand | ✅（条件） | `Oacs & 1` 时安装；Security Send 0x81 / Receive 0x82 |
| ResetNotification（UEFI 2.7） | ✅ | Start 注册 0x1e64；Stop 注销；CC.SHN=1 等 SHST=2（45 s PollMem） |
| S3/ExitBootServices 回调 | ❌ | 无相关事件/协议注册 |
| CSTS.CFS（Controller Fatal Status）处理 | ❌ | 未读取/测试 bit1 |
| NVMe Version 寄存器（VS）校验 | ❌ | 未读取；Mode 里声明 NVMe 1.1 |
| 队列优先级（Qprio）/仲裁（AMS） | ❌ | Qprio=0、CC.AMS=0、Round Robin |
| MediaSanitize / SMART / GetLogPage | ❌ | 无相关代码/协议 |
| 扩展状态（StatusCode / 详细 NVM 错误） | ❌ | 只有 EFI_DEVICE_ERROR / EFI_TIMEOUT 等通用码 |
| DEBUG / PrintLib | ❌ | 无格式字符串、无 DebugLib 调用（MDEPKG_NDEBUG 风格） |
| 64-bit DMA（Dual Address Cycle） | ✅（并入 0x8700 一次 Enable） | 若平台不支持 0x8000，则不尝试 Enable 也不报错 |
| 运行时服务（gRT） | ❌ | 未引用 RuntimeServices |
| 多控制器/多实例 | ✅ | 每个 PCI 控制器一份 Private；`mNvmeControllerNumber` 引用计数 |
| 卸载（Unload） | ✅ | 断开所有 PassThru handle、卸载协议、释放资源 |

### 6.3 与上游 EDK2 的定制差异（二进制 vs 源码）

| 差异点 | 上游（2018-01-23 快照） | 本二进制 | 影响/解释 |
|---|---|---|---|
| Entry/库链接方式 | 独立 `NvmExpressDriverEntry` 调用 `EfiLibInstallDriverBindingComponentName2`；链接 DebugLib/PrintLib/DebugLib 等，有 import 表 | 无 import 表，Entry 内联 UefiBootServicesTableLib ctor + DriverEntry + UefiLib install；所有库函数内联/外提 | MSVC/LTCG 全静态链接 + 库裁剪；体积仅 20 KB，适合固件空间 |
| Controller 禁用/使能等待 | `for (Index = To*500; Index; --Index) { gBS->Stall(1000); Mem.Read CSTS; }` | `PciIo->PollMem(CSTS, RDY, ...)`，超时 `5,000,000 × max(To,1)`（100 ns） | PollMem 可能在固件 PciIo 实现里具有更好精度/不占 CPU；Disable 的 TIMEOUT 映射为 DEVICE_ERROR，Enable 直接返回 TIMEOUT |
| Shutdown 等待 | 4500 次循环：`Mem.Read CSTS` + `gBS->Stall(10ms)` | `PciIo->PollMem(CSTS, 0xC, 8, 450,000,000)`（45 s） | 等价语义；失败静默忽略 |
| PCI Attributes 使能 | `Enable(Supports & EFI_PCI_DEVICE_ENABLE /*0x700*/)`；再单独 `Enable(DUAL_ADDRESS_CYCLE /*0x8000*/)` 并忽略失败（DEBUG warn） | 一次 `Enable(Supports & 0x8700)` | 若平台不支持 DAC，不尝试也不报错；行为更干净但少了上游的警告 |
| Namespace ModelName | `UnicodeSPrintAsciiFormat("%a-%a-%x", Sn, Mn, Eui64)`（或新版 `%lx`） | 手写循环生成 `"<Mn> <Sn>"`，trim 0x20，无 Eui64，无 PrintLib | 显示格式不同；少链接 PrintLib |
| DEBUG 代码 | 大量 `DEBUG((EFI_D_INFO/VERBOSE/ERROR,...))`，含 `NvmeDumpStatus`、Identify Controller/Namespace 字段 dump | 全部删除；无 `NvmeDumpStatus` 函数；无调试字符串 | 这也导致 `ControllerInit` 里残留了两个无用 CopyMem（Sn/Mn 到栈缓冲） |
| ComponentName2 | `EfiLibInstallDriverBindingComponentName2` 传 CN 和 CN2，通常两者都安装 | 只安装 CN（等于 `PcdComponentName2Disable=TRUE` 的分支）；CN2 结构体 0x4fa8 为死数据；Unload 仍按通用方式尝试卸载 CN2 | 可能为了省体积/平台 PCD 设定；UEFI Shell 仍能显示 CN 名称 |
| DriverSupportedEfiVersion 初始化 | 静态初始化 `{8, 0x20028}` | 静态 Length=8，0x4f74=0；Entry 运行时 `mov dword [0x4f74], 0x20028` | 可能是编译器/链接器把非常量写回或源码改动；观察到二进制事实如此 |
| UefiLib 辅助函数 | 库函数独立存在 | `LookupUnicodeString2`/`AddUnicodeString2`、DevicePath 函数、CopyMem/ZeroMem 被 LTCG 裁剪/外提为 0x45bc..0x4e24，寄存器约定由编译器决定（如 0x47e4 的 size 在 RDX） | 不影响协议行为；但逆向时容易误判函数签名（0x47e4 看起来像“rcx 无用”的怪异函数） |
| 编译期 ASSERT | 有 DEBUG/ASSERT 宏 | NDEBUG 下全部消失（如 `ASSERT ((Cap.Mpsmin + 12) <= EFI_PAGE_SHIFT)`、`ASSERT (Sq->Psdt == 0)`、`ASSERT (Cq->Sqid == QueueId)` 都不在） | 运行期少了这些检查 |

> 这些差异中，`PollMem`、`ModelName`、`0x8700` 一次 Enable 是最可能来自“平台/ODM 定制或后期补丁”的改动；其余（去 DEBUG、无 import、LTCG 内联、CN2 关闭）更像编译配置（如 `MDEPKG_NDEBUG`、`PcdComponentName2Disable=TRUE`、MSVC LTCG + 静态 UefiLib）的结果。

### 6.4 二进制中确认的 bug / 怪癖清单

1. **PRP List 分配/映射失败返回 `EFI_SUCCESS`**（严重）：`0x3c46..0x3c4b`、`0x3c8c..0x3c9d` → `0x3d53..0x3d6f`。调用者收到“成功”但命令实际未按预期提交。
2. **成功路径不回填 CQE**：`0x41e7..0x422a` 只在错误时把 CQE 拷到 `Packet->NvmeCompletion`；成功时调用者读到的 `NvmeCompletion` 是旧值/未初始化（对只关心状态码的调用者无影响；但对通过 PassThru 执行自定义命令、需要 CQE DW0 的调用者是缺陷）。异步路径（ProcessAsyncTaskList）倒是**无条件**拷贝 CQE。
3. **有数据传输的命令强制要求非零长度和非空 Buffer**：`0x3a63..0x3a74`。例如对 Admin 的 Write/Read 类命令传 `TransferLength=0` 会返回 `INVALID_PARAMETER`；上游 2018-10 之后对此有调整。
4. **异步队列大小与 `Mqes` 不一致时的潜在越界**：
   - 创建 QID2 的 CQ/SQ 时 QSIZE = `min(Mqes, 255/63)`；
   - PassThru 的 SQ2 满判断固定为 `((Sqt+1) & 0x3F) == AsyncSqHead`（假定 64 项）；
   - ProcessAsyncTaskList 的 CQ2 回绕固定为 `Cqh > 255`（假定 256 项）。
   若控制器 `Cap.Mqes < 63`（极少见），驱动仍按 64/256 项逻辑管理，可能向硬件提交超过其队列大小的命令/写越界 CQ head；2019-09-03 上游修复了相关异步队列大小逻辑。
5. **Start 的 DevicePath 引用泄漏**：若 OpenProtocol(DevicePath, BY_DRIVER) 成功（不是 ALREADY_STARTED）但随后 OpenProtocol(PciIo, BY_DRIVER) 失败（非 ALREADY_STARTED），代码直接返回错误，不 CloseProtocol(DevicePath)。下次 Supported/Connect 可能受影响（DevicePath 处于被本驱动 BY_DRIVER 打开状态）。
6. **全量枚举在第一个 Identify 失败的 NSID 处停止**：`GetNextNamespace` 以 `NvmeIdentifyNamespace` 的返回状态决定是否继续；若控制器对某个 NSID 返回错误状态（而不是返回 Ncap=0 的成功 Identify），后续 NSID 不再扫描。
7. **`GetNextNamespace` 分配 4 KB 失败返回 `EFI_NOT_FOUND`**（而非 `EFI_OUT_OF_RESOURCES`）；每探测一个 NSID 都分配/释放一次 4 KB，且一个 active namespace 在枚举阶段最多触发 3 次 Identify Namespace（性能不佳）。
8. **`OpenProtocol(..., BY_CHILD_CONTROLLER)` 返回值在 Enumerate 中被忽略**：若失败，child 与 ControllerHandle 的父子链接缺失。
9. **StorageSecurity 的 `Timeout=0`**：`TrustTransferNvmeDevice` 直接把 `Timeout` 传给 `PassThru` 的 `SetTimer(TimerRelative, Timeout)`；按 UEFI 规范 `Timeout=0` 表示无限等待，但 EDK2 `SetTimer` 的 `TriggerTime=0` 表示立即到期，所以调用者传 0 会立刻超时（上游同期同样如此）。
10. **BlockIo2 `FlushBlocksEx` 不发送 NVMe Flush 命令**：只等待 `Device->AsyncQueue` 为空并 Signal 调用者 Event；由于所有 Write 都带 FUA，数据一致性通常没问题，但若调用者期望显式 Flush 到设备，它实际上依赖了 FUA 语义。
11. **ResetNotification 回调不释放 `Handles`/`OpenInfos`**：每处理一个 PciIo handle 的 `OpenProtocolInformation` 结果都未 `FreePool`，属于关机路径上的少量内存泄漏（上游同版本亦如此）。
12. **`PciAttributes` 只保存、不恢复**：Stop 时没有 `Attributes(Set/Disable)` 恢复原始 PCI 属性；上游同样未恢复（一般由 PCI bus 驱动/平台负责）。
13. **无 CSTS.CFS 处理**：Controller Fatal Status 置位不会立即被检测；只会在后续 PollMem RDY/SHST 超时或 CQE 错误中间接体现。
14. **Lbads/Flbas 未做范围校验**：`LbaFmtIdx = Flbas & 0xF` 直接乘 4 加到 `0x82`；若控制器返回 `Nlbaf` 较小而 `Flbas` 索引越界，会读到保留区域计算错误 BlockSize；`1 << Lbads` 对 Lbads ≥ 32 是 UB。
15. **`NvmeControllerInit` Identify Controller 失败统一返回 `EFI_NOT_FOUND`**：丢失了底层超时/设备错误信息，诊断时容易误判。
16. **`NvmeIdentifyNamespace` / `NvmeControllerInit` 的 50,000,000 超时**：单位是 100 ns，即 5 秒；对某些慢速设备（大容量盘首次 Identify/Format 场景）可能偏短，但这是 EDK2 通用值 `NVME_GENERIC_TIMEOUT`。
17. **`NvmeShutdownAllControllers` 的 `gBS->LocateHandleBuffer` 返回 0 个 handle 或失败时静默返回**；`OpenProtocolInformation` 失败 `continue`；全部不打印、不返回错误（ResetNotification 回调是 VOID，无法返回）。
18. **`Private->NumBlocks` 字段未使用**（保持 0）；`NamespaceUuid` 保存的是 Eui64，命名略有误导（但不影响功能，因为设备路径节点也用 Eui64）。
19. **PassThru 的缓冲区 Map 失败/长度不匹配路径清理不完整**：数据缓冲 `Map` 返回错误或 `MapLength != TransferLength` 时直接 `return EFI_OUT_OF_RESOURCES`，若 Map 已成功但长度不匹配则 `MapData` 未 Unmap；Metadata 缓冲失败时只 Unmap `MapData`，不 Unmap 可能已建立的 `MapMeta`（`0x3aaa..0x3ac0`、`0x3b08..0x3b1e`、`0x3be2`、`0x3bed`）。上游同版本源码也是直接 return，属于继承的清理缺陷。

### 6.5 使用的 Boot Services / UEFI 版本特征

#### 6.5.1 gBS 服务使用表（按 vtable 偏移）

| gBS 偏移 | 服务 | 使用位置（示例） |
|---|---|---|
| `0x18` | `RaiseTPL` | 队列/链表的临界区：TPL_NOTIFY(16)（ProcessAsync、Stop、ResetEx、NvmeRead/Write 等待等）；TPL_CALLBACK(8)（BlockIo 读写/Flush/Reset） |
| `0x20` | `RestoreTPL` | 与上配对 |
| `0x40` | `AllocatePool` | `0x47e4` 桩（总是 EfiBootServicesData） |
| `0x48` | `FreePool` | 释放 Private/Device/ControllerData/NamespaceData/NPAR/请求/子任务/名称表/Handles 等 |
| `0x50` | `CreateEvent` | Start 的 1 ms timer；AsyncRead/Write 的每个 Subtask 事件（`EVT_NOTIFY_SIGNAL`, TPL_NOTIFY）；PassThru 同步超时定时器（`EVT_TIMER`, TPL_CALLBACK） |
| `0x58` | `SetTimer` | Start `TimerPeriodic` 1 ms；PassThru `TimerRelative` CommandTimeout / `TimerCancel` / 恢复 `TimerPeriodic`；超时路径暂停/恢复 `Private->TimerEvent` |
| `0x68` | `SignalEvent` | ProcessAsyncTaskList 通知 NPAR->CallerEvent；AsyncIoCallback 通知 Token->Event；超时 Abort 通知 Subtask->Event / CallerEvent；Admin PassThru 的 Event |
| `0x70` | `CloseEvent` | Start 清理；PassThru EXIT 关闭 TimerEvent；AsyncIoCallback 关闭 Subtask Event；Stop 关闭 TimerEvent |
| `0x78` | `CheckEvent` | PassThru 同步等待完成（轮询定时器是否到期） |
| `0x80` | `InstallProtocolInterface` | Enumerate 条件安装 StorageSecurity |
| `0x90` | `UninstallProtocolInterface` | Unload 尝试卸载 CN/CN2；Stop child 卸载 StorageSecurity |
| `0x98` | `HandleProtocol` | Entry 取 LoadedImage；Unload 探测 CN/CN2 |
| `0xb8` | `LocateDevicePath` | Enumerate 用完整路径查重 |
| `0xf8` | `Stall` | 100 µs 忙等：NvmeRead/NvmeWrite 等 AsyncQueue；ResetEx 等全局异步队列；FlushEx 等 Device AsyncQueue；Stop/Unregister 等异步清空 |
| `0x110` | `DisconnectController` | Unload 断开所有 PassThru 控制器 |
| `0x118` | `OpenProtocol` | Supported（DevicePath/PciIo）；Start（同上 + PassThru GET_PROTOCOL）；Enumerate（PassThru BY_CHILD_CONTROLLER）；Stop（PassThru GET_PROTOCOL/恢复父子链接）；ComponentNameGetControllerName；Shutdown（PassThru GET_PROTOCOL）等 |
| `0x120` | `CloseProtocol` | Supported/Start 清理/Stop/Unload |
| `0x128` | `OpenProtocolInformation` | ComponentNameGetControllerName（验证 ChildHandle 是否被 BY_CHILD_CONTROLLER 打开）、NvmeShutdownAllControllers（按 AgentHandle==gImageHandle 找本驱动管理的 PciIo） |
| `0x138` | `LocateHandleBuffer` | Unload（PassThru handles）；NvmeShutdownAllControllers（PciIo handles） |
| `0x140` | `LocateProtocol` | Start 查找 ResetNotification；Stop 查找 ResetNotification 注销 |
| `0x148` | `InstallMultipleProtocolInterfaces` | Entry（DriverBinding+ComponentName；DriverSupportedEfiVersion）；Start（PassThru）；Enumerate（DevicePath+BlockIo+BlockIo2+DiskInfo） |
| `0x150` | `UninstallMultipleProtocolInterfaces` | Unload（DriverBinding+DriverSupportedEfiVersion）；Stop（PassThru / child 协议）；Enumerate StorageSecurity 安装失败回滚 |

未使用的 gBS 服务：`ConnectController`（由固件核心/平台调用驱动，而不是驱动自身调用）、`ReinstallProtocolInterface`、`ExitBootServices`、`RegisterProtocolNotify`、`WaitForEvent`、`AllocatePages`（改用 `PciIo->AllocateBuffer`）等。未使用任何 `gRT->*`（Runtime Services）。

#### 6.5.2 UEFI / EDK2 版本特征

- **UEFI 2.5** 的 `EFI_NVM_EXPRESS_PASS_THRU_PROTOCOL`（GUID `52c78312-8edc-4233-98f2-1a1aa5e388a5`）：
  - 使用 UEFI 2.5 的 `EFI_NVM_EXPRESS_PASS_THRU_MODE`、`EFI_NVM_EXPRESS_COMMAND`（44 字节）、`EFI_NVM_EXPRESS_COMPLETION`（16 字节）、`EFI_NVM_EXPRESS_PASS_THRU_COMMAND_PACKET`（56 字节）；
  - `Attributes = PHYSICAL | LOGICAL | NONBLOCKIO | CMD_SET_NVM = 0x0F`；`NvmeVersion = 0x00010100`（NVMe 1.1）；
  - 提供 `GetNextNamespace` / `BuildDevicePath` / `GetNamespace` / `PassThru` 全部成员。
- **UEFI 2.7** 的 `EFI_RESET_NOTIFICATION_PROTOCOL`（GUID `9da34ae0-eaf9-4bbf-8ec3-fd60226c44be`）：
  - `Start` 中 `LocateProtocol` 取接口 → `ResetNotify->RegisterResetNotify`（vtable +0x0）注册 `NvmeShutdownAllControllers`；
  - `Stop` 中 `UnregisterResetNotify` 注销；
  - 回调使用 `OpenProtocolInformation` 反查自己管理的 PciIo，通过 `CC.SHN=01b` 触发 NVMe normal shutdown 并等 `CSTS.SHST=10b` 45 秒。
- **UEFI 2.4**：`DriverSupportedEfiVersion` 声明 `0x00020028`；`BlockIo2`（UEFI 2.3.1/2.4）、`StorageSecurityCommand`（UEFI 2.4）、`DiskInfo`（UEFI 2.3+ 的 NVMe interface GUID）。
- **没有**：
  - `EFI_EVENT_GROUP_READY_TO_BOOT` / `EXIT_BOOT_SERVICES` 事件注册；
  - S3 休眠回调、`EFI_S3_SAVE_STATE_PROTOCOL`；
  - `EFI_DRIVER_HEALTH_PROTOCOL`、HII、`EFI_STORAGE_*` security 之外的新协议；
  - ACPI/DSDT 操作、变量服务、Runtime Services；
  - UEFI 2.8+ 新特性（如 NVM Express PassThru 的新 flags/队列语义——这里版本到 1.1 为止）。
- `ComponentName2` 虽在源码/数据结构中存在（`0x4fa8`），但未安装——属于编译配置（`PcdComponentName2Disable`）而非 UEFI 版本差异。

---

## 7. 平台/固件 hack 排查与背景

### 7.1 有无平台 hack / quirk？

排查结果：**没有发现针对特定平台/固件/闪存芯片的 hack 或异常逻辑**：

- `Supported` 不看 Vendor ID/Device ID，也没有任何 PCI config 写（除了 class code 读），没有 `SubsystemVendorId` 白名单或黑名单。
- 没有任何 `gRT->GetVariable`/`SetVariable` 读取平台标志；没有 ACPI/DSDT/NVS 访问；没有 `gST->FirmwareVendor` 检查；没有 `EFI_PCI_IO_ATTRIBUTE_*` 特殊平台位（除了标准的 0x8700）。
- 没有写控制器私有寄存器（如 vendor-specific 寄存器、PCIe extended capability、ASPM 等）；没有 `PciIo->Pci.Write` 调用。
- 没有非标准的 GUID（全部 GUID 都能在 EDK2 头文件中找到对应定义）。
- 唯一的“非上游”逻辑都是通用优化/裁剪（PollMem 等待、ModelName 拼接、合并 Enable、去 DEBUG、不装 CN2），不针对某个平台型号。
- 控制器识别完全依赖 PCI class code `01/08/02`（Mass Storage / NVM / NVMHCI），这意味着它也会绑定任何其他符合该 class code 的 NVMe 控制器；不绑定非 NVMe 的 storage（AHCI/SCSI 等）。
- ResetNotification 的 `OpenProtocolInformation` 按 `AgentHandle == gImageHandle` 过滤，依赖“ImageHandle 等于 DriverBindingHandle”的 EDK2 惯例；这是通用的 EDK2 写法，不是平台 hack。
- FFS 容器本身没有 DEPEX/VERSION/FREEFORM section（只有 PE32 + UI），所以没有平台依赖表达式或版本约束；`NvmExpressDxe_4` 的 UI 名可能只是集成商/社区的命名习惯（例如第 4 个修订/4K 版），与驱动内部逻辑无关。
- 与仓库背景对照：`tools/nvmexpressdxe/README.md` 说明这批 FFS 来自社区 Win-Raid 的 EDK2 NvmExpressDxe 移植/构建，供 Dell 12G/11G EFIL 层（通过 `--nvme 4` 选用）使用；13G 用 `--nvme 5`。从二进制看，这个 `_4` 版本确实就是 2018 年早期 EDK2 源码的定制精简构建，不含任何 Dell 专用寄存器 tweak。

### 7.2 安全性/可信度提示（教学向）

- 由于整个镜像没有 import 表、所有库函数被内联、链接器版本/时间戳/Checksum 都是 0，它不像是官方原样构建的二进制，更像经过平台构建系统（MSVC + LTCG、GenFfs 重封装）的产物；分析时不能假定它与 tianocore 官方发布完全一致。
- 因为所有 CQE 完成判定只检查 `SCT/SC` 非零而不检查具体错误码，并且同步成功路径不回填 CQE，调用者无法从 BlockIo 层获得 NVMe 具体错误（如 LBA out of range、Invalid Namespace or Format、Unrecovered Read Error 等）。
- 没有 CFS（Controller Fatal Status）处理和错误恢复策略（除了超时触发 NvmeControllerInit），意味着严重的控制器内部错误可能延迟暴露。
- PRP 分配失败返回成功的 bug 在内存压力大（Boot Services 内存碎片/不足）时可能导致静默 I/O 失败或数据损坏，对于固件更新/引导场景风险较高。

---

## 8. 附录

### 8.1 `.reloc` 重定位表完整解码

PE Base Relocation Table 位于 `0x50e0`，大小 `0x34`，两个块：

| 块页 RVA | 块大小 | 项（Type=0xA DIR64） | 目标 RVA | 目标值（镜像内 8 字节内容） |
|---|---|---|---|---|
| `0x4000` | `0x28` | 17 项 | `0x4f30` | `0xc9c`（Supported） |
| | | | `0x4f38` | `0xdf8`（Start） |
| | | | `0x4f40` | `0x1230`（Stop） |
| | | | `0x4f88` | `0x3648`（DiskInfo Inquiry） |
| | | | `0x4f90` | `0x3654`（DiskInfo Identify） |
| | | | `0x4f98` | `0x3648`（DiskInfo SenseData） |
| | | | `0x4fa0` | `0x36a0`（DiskInfo WhichIde） |
| | | | `0x4fa8` | `0x36ac`（CN2 GetDriverName） |
| | | | `0x4fb0` | `0x36e0`（CN2 GetControllerName） |
| | | | `0x4fb8` | `0x5024`（CN2 "en"） |
| | | | `0x4fc0` | `0x36ac`（CN GetDriverName） |
| | | | `0x4fc8` | `0x36e0`（CN GetControllerName） |
| | | | `0x4fd0` | `0x5020`（CN "eng"） |
| | | | `0x4fd8` | `0x5028`（Controller name table language "eng;en"） |
| | | | `0x4fe0` | `0x5058`（L"NVM Express Controller"） |
| | | | `0x4ff8` | `0x5028`（Driver name table language "eng;en"） |
| | | | `0x5000` | `0x5030`（L"NVM Express Driver"） |
| `0x5000` | `0x0c` | 2 项 | `0x5008` | `0x0`（Driver name table NULL 项） |

原始字节（供校验）：
- 块1：`00 40 00 00 28 00 00 00 30 af 38 af 40 af 88 af 90 af 98 af a0 af a8 af b0 af b8 af c0 af c8 af d0 af d8 af e0 af f8 af`
- 块2：`00 50 00 00 0c 00 00 00 00 a0 00 00 00 00 00 00 00 00 00 00`
（每项为 `(offset << 12) | 0xA` 的 UINT16 小端编码后偏移；例如 `0xaf30` → RVA `0x4000 + 0x0f30 = 0x4f30`。）

### 8.2 常用 UEFI 错误码速查（二进制中出现的）

| 宏 | 值（64 位） | 出现场景 |
|---|---|---|
| `EFI_SUCCESS` | `0` | 正常 |
| `EFI_INVALID_PARAMETER` | `0x8000000000000002` | 参数校验失败、`GetNextNamespace` 越界 |
| `EFI_UNSUPPORTED` | `0x8000000000000003` | class code 不匹配、Cap.Css 不对、类型不支持、DiskInfo WhichIde |
| `EFI_BAD_BUFFER_SIZE` | `0x8000000000000004` | BufferSize 非 BlockSize 倍数、PassThru 超过 Mdts |
| `EFI_BUFFER_TOO_SMALL` | `0x8000000000000005` | DiskInfo Identify 输出缓冲 < 4 KB |
| `EFI_NOT_READY` | `0x8000000000000006` | 异步 SQ2 满 |
| `EFI_DEVICE_ERROR` | `0x8000000000000007` | CQE SCT/SC 非零、Identify 后无 Ncap、Reset 失败、Disable 超时映射、Abort 后队列非空 |
| `EFI_OUT_OF_RESOURCES` | `0x8000000000000009` | 内存/Map/长度不匹配 |
| `EFI_MEDIA_CHANGED` | `0x800000000000000d` | MediaId 不匹配 |
| `EFI_NOT_FOUND` | `0x800000000000000e` | Identify Controller 失败、GetNextNamespace 结束/分配失败、BuildDevicePath NSID 非法、DiskInfo Inquiry/SenseData |
| `EFI_TIMEOUT` | `0x8000000000000012` | PassThru 命令超时、Controller Enable 超时 |
| `EFI_ALREADY_STARTED` | `0x8000000000000014` | Enumerate 重复设备路径、OpenProtocol BY_DRIVER 检测 |
| `EFI_ABORTED` | `0x8000000000000015` | 超时重置时把未完成 BlockIo2 subtask 的 Token->TransactionStatus 置此值 |

### 8.3 关键地址速查

| 项目 | 地址/值 |
|---|---|
| PE 入口 `_ModuleEntryPoint` | `0x314` |
| `NvmExpressUnload` | `0x1c0` |
| `gNvmExpressDriverBinding` | `0x4f30`（Supported `0xc9c` / Start `0xdf8` / Stop `0x1230`） |
| `NvmExpressDriverBindingSupported` | `0xc9c` |
| `NvmExpressDriverBindingStart` | `0xdf8` |
| `NvmExpressDriverBindingStop` | `0x1230` |
| `EnumerateNvmeDevNamespace` | `0x3dc` |
| `ProcessAsyncTaskList` | `0x930` |
| `NvmeIdentifyNamespace` | `0x1678` |
| `NvmeControllerInit` | `0x1728` |
| `NvmeShutdownAllControllers` | `0x1e64` |
| `NvmeRead` / `NvmeWrite` | `0x2044` / `0x21f8` |
| `AsyncIoCallback` | `0x23b8` |
| `NvmeAsyncRead` / `NvmeAsyncWrite` | `0x24ac` / `0x28e4` |
| BlockIo Reset/Read/Write/Flush | `0x2d20` / `0x2d8c` / `0x2e7c` / `0x2f6c` |
| BlockIo2 ResetEx/ReadEx/WriteEx/FlushEx | `0x303c` / `0x3100` / `0x3240` / `0x3380` |
| `TrustTransferNvmeDevice` | `0x3420` |
| StorageSecurity Receive/Send | `0x3524` / `0x35c0` |
| DiskInfo Inquiry/Identify/SenseData/WhichIde | `0x3648` / `0x3654` / `0x3648` / `0x36a0` |
| ComponentName GetDriverName/GetControllerName | `0x36ac` / `0x36e0` |
| `NvmExpressPassThru` | `0x3890` |
| `NvmExpressGetNextNamespace` | `0x4334` |
| `NvmExpressGetNamespace` | `0x4430` |
| `NvmExpressBuildDevicePath` | `0x4490` |
| `CopyMem` / `ZeroMem` | `0x45bc` / `0x4770` |
| `AllocatePool` 桩 / `AllocateCopyPool` | `0x47e4` / `0x4814` |
| `GetDevicePathSize` / `AppendDevicePath` / `AppendDevicePathNode` | `0x4898` / `0x48e0` / `0x49d4` |
| `LookupUnicodeString2` / `AddUnicodeString2` / `AsciiStrnCmp` | `0x4ab0` / `0x4be0` / `0x4e24` |
| `NVME_CONTROLLER_PRIVATE_DATA` 大小 / 签名 | `0x148` / `'NVME'` (`0x454d564e`) |
| `NVME_DEVICE_PRIVATE_DATA` 大小 / 签名 | `0x11c8` / `'XSSD'` (`0x44535358`) |
| `NVME_PASS_THRU_ASYNC_REQ` 大小 / 签名 | `0x58` / `'NPAR'` (`0x5241504e`) |
| `NVME_BLKIO2_REQUEST` 大小 / 签名 | `0x40` / `'NB2R'` (`0x5232424e`) |
| `NVME_BLKIO2_SUBTASK` 大小 / 签名 | `0x38` / `'NB2S'` (`0x5332424e`) |
| `PassThruMode` 模板 / 值 | `0x4f60` / `Attributes=0xF, IoAlign=8, NvmeVersion=0x10100` |
| `ResetNotification` 回调等待超时 | `0x1AD27480` = 450,000,000 × 100 ns = 45 s；Mask `0xC`，Value `8`（SHST=2） |
| Controller 通用超时 `NVME_GENERIC_TIMEOUT` | `50,000,000`（5 s，100 ns 单位）= `0x2FAF080` |
| Async timer 周期 `NVME_HC_ASYNC_TIMER` | `10,000`（1 ms，100 ns 单位，`0x2710`） |
| Controller Disable/Enable PollMem 基数 | `5,000,000`（0.5 s，`0x4C4B40`）× `max(To,1)` |
| 异步 SQ 大小 / CQ 大小（0-based） | 63 / 255（`NVME_ASYNC_CSQ_SIZE` / `NVME_ASYNC_CCQ_SIZE`） |
| 同步队列大小（0-based） | 1（`NVME_CSQ_SIZE` / `NVME_CCQ_SIZE`），Admin 同样 1（`NVME_ASQ_SIZE` / `NVME_ACQ_SIZE`） |
| 队列缓冲总大小 | 6 页 = `0x6000`（ASQ/ACQ/SQ1/CQ1/SQ2/CQ2 各 4 KB） |
| 关键 NVMe 命令 opcode | Admin：Identify=6、Create IO CQ=5、Create IO SQ=1、Security Send=0x81、Security Receive=0x82；I/O：Flush=0、Write=1、Read=2 |

### 8.4 分析过程与限制

- 使用 IDA MCP（`idb_open` 重新打开 session `5a7bfd5c`，`imagebase=0`，Hex-Rays 可用）进行反编译；但由于自动分析只识别出 22 个函数，许多函数（包括 `Supported`、`Start`、`NvmeRead/Write` 等）是先用 Capstone 对 `.text` 全量线性反汇编 + 人工边界识别后，再用 `mcp__idalib__define_func` 补全并反编译/阅读的。
- 由于 `Start`、`Enumerate` 等部分函数的反编译出现 “bad sp value at call” 错误（LTCG 内联+异常栈布局所致），这些函数的细节以原始反汇编 + EDK2 上游源码对照为准；本报告中所有特征值、偏移、地址、GUID 都直接取自二进制字节/指令，未盲信伪代码。
- 上游源码对照使用 tianocore/edk2 的 `MdeModulePkg/Bus/Pci/NvmExpressDxe` 2018-01-23 快照（commit `748cd9a680` 之后的状态）以及 GitHub 上的 commit patch（`748cd9a680`、`67d3e63c2c` 等）；GUID 全部与 EDK2 `MdePkg`/`MdeModulePkg` 头文件核对。
- 本报告只写入 `target\nvme-re\reports\NvmExpressDxe_4.md`，未修改仓库内任何已有文件；分析过程中生成的临时反汇编脚本/中间文件均放在系统临时目录（系统临时目录 等），不属于仓库内容。
- 已知未展开的细枝末节：`0x45bc CopyMem`、`0x4770 ZeroMem`、`0x4ab0 LookupUnicodeString2`、`0x4be0 AddUnicodeString2` 的具体循环实现（它们是编译器/库代码，语义已在函数表中说明）；`0x4814`/`0x4858`/`0x4898`/`0x48e0`/`0x49d4` 等外提 DevicePath/Memory 库函数的逐指令实现（调用关系与行为已核对）。

---

*报告完。*




