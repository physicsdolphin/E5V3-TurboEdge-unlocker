# NvmExpressDxe_Small.efi 逆向分析报告

> 目标文件：`target\nvme-re\pe\NvmExpressDxe_Small.efi`
> 对应 FFS：`tools\nvmexpressdxe\NvmExpressDxe_Small.ffs`
> 分析方式：IDA Pro（idalib MCP，imagebase = 0，RVA 即 VA）+ 手工读取 PE/原始字节 + 与 TianoCore EDK2 `MdeModulePkg/Bus/Pci/NvmExpressDxe` 上游源码对照
> 说明：下文函数名均为“推断名”，IDA 中原始名多为 `sub_XXXX`。字段名/协议名保留英文，便于对照 UEFI 规范与 EDK2。

---

## 0. 结论摘要（先看这里）

1. **这不是普通 EDK2 完整版 NvmExpressDxe 的直接 strip，而是一个高度精简/重写过的独立实现**，行为与 **UEFI 2.5 PassThru 协议公开之前（约 2013–early 2015）的 EDK2 `NvmExpressDxe`** 高度一致：
   - `Supported()` 的 DevicePath/PCI class 判定、`Start()` 打开 DevicePath + PciIo `BY_DRIVER`、`gEfiCallerIdGuid` 私有 controller 协议、4 页队列 DMA buffer、2-entry admin/IO 队列、`BlockIo` + `DiskInfo` 子协议、`LowestAlignedLba=1`、所有写命令带 FUA 等，都能在 2015 年 EDK2 源码中找到对应实现。
   - 但它**去掉了 PassThru 协议接口、异步/BlockIo2、ComponentName2、MediaSanitize、StorageSecurity、DriverSupportedEfiVersion、Unload、Shutdown Notification、DEBUG/字符串**，并把所有逻辑压缩成 20 个函数、单节 5952 字节的极端紧凑镜像。
2. **PE 特征极简**：AMD64 PE32+，1 个无名字节（RWX + `MEM_NOT_PAGED`），`ImageBase=0`，入口 `0xb54`，**没有 `.reloc`、没有 import/export、没有 exception/debug 目录、没有任何 ASCII/UTF-16 字符串**（PE 内完全无字符串，只有 6 个 GUID 常量和机器码）。FFS 容器内另有一个 UI section 给出文件名 `NvmExpressDxe_Small`。
3. **安装的协议**：
   - 入口：`EFI_DRIVER_BINDING_PROTOCOL`（仅此一个）。
   - Controller handle（Start 成功）：一个私有 GUID `40cb850d-2033-4636-ba14-66790571757e`，接口是 136 字节的 controller 私有数据结构。从用法看等价于旧 EDK2 的 **`gEfiCallerIdGuid`（模块 FILE_GUID）**，不是标准协议 GUID。**本驱动不安装 `EFI_NVM_EXPRESS_PASS_THRU_PROTOCOL`**（`52c78312-8edc-4233-98f2-1a1aa5e388a5` 在 PE 中不存在），也没有 PassThru 成员函数。
   - 每个 namespace child handle：`EFI_DEVICE_PATH_PROTOCOL`、`EFI_BLOCK_IO_PROTOCOL`、`EFI_DISK_INFO_PROTOCOL`（Interface GUID 为 `EFI_DISK_INFO_NVME_INTERFACE_GUID`，以立即数形式写在代码里）。
4. **核心能力**：
   - 仅支持**同步阻塞**命令提交；admin queue 与 IO queue 各固定 **2 个 entry**（QSIZE=1），IO 仅一个 queue pair（QID=1）。
   - 支持多个 namespace（循环 NSID 1..NN，逐个 `Identify Namespace` 后建立 child handle），但共享同一个 I/O queue，且 `Identify Namespace` 任一失败即中止后续枚举并返回成功。
   - BlockIo Read/Write 按 MDTS 分块，支持完整 PRP1/PRP2/链式 PRP List（每 list page 511 个数据页指针 + 1 个下一级 list 指针）；所有写命令设置 CDW12 bit30 (FUA)，`FlushBlocks` 为空实现（只检查 `This != NULL` 后返回 `EFI_SUCCESS`）。
   - 不使用 `PciIo->Mem` 映射 BAR，直接通过 `PciIo->Mem.Read/Write` 和 `PciIo->PollMem` 访问 BAR0 MMIO；NVMe 寄存器超时/门铃步长全部从 `CAP` 现场解析。
5. **精简的本质**：从完整 EDK2 驱动（~18–21KB、3 个 section、带 `.reloc`、ComponentName2 字符串、标准 PassThru 协议、异步队列、BlockIo2 等）压缩为 6KB 的“能读能写能枚举 namespace 的最小 NVMe BlockIo 驱动”。教学上非常适合研究“一个 UEFI NVMe 驱动最低限度要做什么”。

样本哈希：

| 项目 | 值 |
|---|---|
| PE 文件大小 | 5952 bytes (`0x1740`) |
| MD5 | `fc4ad0bd0940991cf6fe4f11faf9fed5` |
| SHA-256 | `e9e252caf3e9dce716fb239a152fcf09ce6d2ca6d1b648a017d03ff79853c130` |
| FFS 大小 | 6024 bytes (`0x1788`)，SHA-256 `acbd71d99a948f4b2c18580775d85343fa8e6ca4aa00c69ae855fffa52339230` |
| `NvmExpressDxe_Small_Compressed.efi` | 与 `NvmExpressDxe_Small.efi` 字节完全相同（同 MD5/SHA-256） |

---

## 1. FFS 容器、PE 头与地址空间

### 1.1 FFS 容器（`NvmExpressDxe_Small.ffs`，6024 字节）

解析结果：

- FFS File Header（24 字节）：
  - Name GUID 原始字节：`f4 bd e3 5b cf 53 a3 46 a6 a9 73 c3 4a 6e 5e e3`
  - 按 UEFI GUID 混合端序解码：**`5BE3BDF4-53CF-46A3-A6A9-73C34A6E5EE3`**
  - 这是上游 `MdeModulePkg/Bus/Pci/NvmExpressDxe/NvmExpressDxe.inf` 的 `FILE_GUID`（上游原版 NvmExpressDxe 的模块 GUID）。
  - FFS Type = `0x07`（`EFI_FV_FILETYPE_DRIVER`），Attributes = `0x40`，State = `0xF8`，Size = `0x1788` (6024)。
- Section 1（偏移 24）：`EFI_SECTION_PE32`（type `0x10`），size `0x1744` = 4 字节 section header + **5952 字节 PE 镜像**（`MZ...`）。
- Section 2（偏移 5980）：`EFI_SECTION_USER_INTERFACE`（type `0x15`），size `0x2c` (44)，UTF-16LE 字符串 **`NvmExpressDxe_Small`**（38 字节 + 2 字节 NUL，加 4 字节头 = 44）。
  - 这解释了“PE 内没有字符串但驱动有名字”：唯一可读名称在 FFS 的 UI section 中，PE 本身没有任何 UI/ComponentName 字符串。

> 注意：FFS 文件名 GUID 是上游 `NvmExpressDxe` 的 `5BE3BDF4...`，但 PE 内使用的私有 controller 协议 GUID 是 `40cb850d...`。通常 EDK2 中 `gEfiCallerIdGuid` 等于该模块 INF 的 `FILE_GUID`，两者不一致说明该 PE 很可能按另一个模块 FILE_GUID 编译，随后被重新封装进沿用上游 NvmExpressDxe 文件 GUID 的 FFS 中，作为 drop-in 替换件。

`NvmExpressDxe_Small_Compressed.ffs`（3829 字节）只在 `0x18` 偏移处放的是 `EFI_SECTION_COMPRESSION`（type `0x01`，size `0xedd`），解压后得到同一 PE；`target/nvme-re/pe/NvmExpressDxe_Small_Compressed.efi` 已验证与 `NvmExpressDxe_Small.efi` 完全相同。

### 1.2 PE/COFF 头

`e_lfanew = 0x40`，DOShdr 仅 `MZ` + 指向 PE 头的 0x40 偏移，其余几乎全 0。

| 字段 | 值 | 说明 |
|---|---|---|
| Machine | `0x8664` | AMD64 |
| NumberOfSections | `1` | 仅一个 section，且名字为空 |
| TimeDateStamp | `0` | 无时间戳 |
| PointerToSymbolTable / NumberOfSymbols | `0` / `0` | 无 COFF 符号表 |
| SizeOfOptionalHeader | `0xF0` | PE32+ 标准 |
| Characteristics | `0x2022` | `EXECUTABLE_IMAGE`(0x2) + `LARGE_ADDRESS_AWARE`(0x20) + `DLL`(0x2000) |
| Optional Magic | `0x20B` | PE32+ |
| AddressOfEntryPoint | `0xB54` | `_ModuleEntryPoint`（IDA 自动命名） |
| BaseOfCode | `0x180` | 与 section VA 相同 |
| ImageBase | `0x0` | 所以全报告地址 RVA = VA |
| SectionAlignment | `0x20` | 很小；按 0x20 对齐 |
| FileAlignment | `0x20` | 同上 |
| OS/Image/Subsystem Version | 全部 `0` | 精简/剥离了版本号 |
| SizeOfImage | `0x1740` | 5952，等于文件总大小 |
| SizeOfHeaders | `0x180` | 头部 384 字节 |
| CheckSum | `0` | 未计算校验和 |
| Subsystem | `0xB` (11) | `IMAGE_SUBSYSTEM_EFI_BOOT_SERVICE_DRIVER` |
| DllCharacteristics | `0` | 无 DYNAMIC_BASE / NX_COMPAT |
| SizeOfStack/Heap Reserve/Commit | 全 `0` | UEFI 不使用 |
| NumberOfRvaAndSizes | `16` | 但 16 个 DataDirectory 全为 `0` |

**DataDirectory 全部为 0**：

- `export` / `import` / `resource` / `exception(.pdata)` / `security` / `basereloc(.reloc)` / `debug` / `arch` / `globalptr` / `tls` / `loadconfig` / `boundimport` / `iat` / `delayimport` / `clr` / `reserved` 都是 0。
- 因此：**没有重定位表、没有导入表、没有导出表、没有异常展开表、没有调试信息**。

唯一的 Section Header：

| 字段 | 值 |
|---|---|
| Name | 空（8 字节全 0；不是 `.text`） |
| VirtualSize | `0x15B0` (5552) |
| VirtualAddress | `0x180` |
| SizeOfRawData | `0x15C0` (5568) |
| PointerToRawData | `0x180` |
| Characteristics | `0xE8000020` = `CNT_CODE`(0x20) \| `MEM_EXECUTE`(0x20000000) \| `MEM_READ`(0x40000000) \| `MEM_WRITE`(0x80000000) \| `MEM_NOT_PAGED`(0x08000000) |

即：**一个 RWX、不可分页的“代码 + 数据 + GUID 表”大节**，文件偏移 = 内存 RVA（`0x180` 起始）。

### 1.3 镜像内部布局（imagebase = 0）

| 地址范围 | 内容 |
|---|---|
| `0x0000–0x017F` | PE 头（DOS + PE + optional + section header，0x180 字节） |
| `0x0180–0x01DF` | 6 个 GUID 常量（每个 16 字节，共 0x60 字节） |
| `0x01E0–0x16F7` | 全部代码（20 个实质函数 + 对齐填充） |
| `0x16F8–0x1737` | 运行期初始化数据（DriverBinding 结构 + 全局句柄/服务指针，文件内全 0） |
| `0x1738–0x173F` | 末尾填充 0（VirtualSize 只到 `0x1730`，但 raw 到 `0x1740`） |

具体全局数据（`0x16F8` 起）：

| 地址 | 大小 | 含义 |
|---|---|---|
| `0x16F8` | 8 | `DriverBinding.Supported` = `0x1E0`（入口运行时写入） |
| `0x1700` | 8 | `DriverBinding.Start` = `0x33C` |
| `0x1708` | 8 | `DriverBinding.Stop` = `0x900` |
| `0x1710` | 4 | `DriverBinding.Version` = `0x10`（EFI_DRIVER_BINDING_PROTOCOL_VERSION） |
| `0x1718` | 8 | ImageHandle（入口写入，后未读取，可作为冗余保存） |
| `0x1720` | 8 | `DriverBinding.DriverBindingHandle` = ImageHandle；同时作为 `InstallMultipleProtocolInterfaces(&Handle)` 的 Handle 变量 |
| `0x1728` | 8 | `EFI_BOOT_SERVICES *`（所有 Boot Services 调用的基址；全文件通过 RIP-relative 访问） |
| `0x1730–0x173F` | 16 | 0（未使用/填充） |

这些指针在文件中是 0，入口点运行时才写入绝对地址。**代码中不包含任何绝对虚拟地址**（全部是 RIP-relative 寻址 + 运行期赋值），这是镜像可以完全不要 `.reloc` 的根本原因：UEFI loader 把镜像加载到任意地址都能直接运行。

### 1.4 字符串扫描

对整文件做 ASCII（`[ -~]{4,}`）和 UTF-16LE（`(?:[ -~]\x00){3,}`）扫描：

- **PE 内 ASCII 命中的只是机器码里巧合形成的短串**（如 `"UVWATAUAVAWH"` 是 push rbx/rsi/rdi/r12.. 的字节序列），不是真实字符串。
- **PE 内没有任何有意义的 ASCII 或 UTF-16 字符串**；没有 `NVM Express`、`ComponentName`、`NvmExpressDxe`、`%a`、DEBUG 文本等。
- 唯一的人读名称来自 FFS UI section（不在 PE 中）：`NvmExpressDxe_Small`。

---

## 2. GUID 常量（原始 16 字节、UEFI 混合端序解码）

### 2.1 头部 6 个 GUID（`0x180–0x1DF`）

UEFI GUID 在内存中为 `Data1(LE32), Data2(LE16), Data3(LE16), Data4[8]`。用 Python `uuid.UUID(bytes_le=raw16)` 解码：

| 地址 | 原始 16 字节 (hex) | 解码 GUID | 判定/用途 |
|---|---|---|---|
| `0x180` | `7fa632d4 dc144b48 b3bb3f0291849327`（连续：`7fa632d4dc144b48b3bb3f0291849327`） | **`d432a67f-14dc-484b-b3bb-3f0291849327`** | `gEfiDiskInfoProtocolGuid`（`EFI_DISK_INFO_PROTOCOL_GUID`），Start 中安装到 child handle |
| `0x190` | `916e5709 3f6dd211 8e3900a0c969723b` | **`09576e91-6d3f-11d2-8e39-00a0c969723b`** | `gEfiDevicePathProtocolGuid`；Supported/Start/Stop/Enumerate 打开、安装、关闭 |
| `0x1A0` | `00b2f54c b868a54c 9eecb23e3f50029a` | **`4cf5b200-68b8-4ca5-9eec-b23e3f50029a`** | `gEfiPciIoProtocolGuid`；Supported 读 PCI class、Start 做 DMA、Stop 关闭、child 关联 |
| `0x1B0` | `ab31a018 43b41a4d a5c00c09261e9f71` | **`18a031ab-b443-4d1a-a5c0-0c09261e9f71`** | `gEfiDriverBindingProtocolGuid`；入口点安装 Driver Binding |
| `0x1C0` | `215b4e96 5964d211 8e3900a0c969723b` | **`964e5b21-6459-11d2-8e39-00a0c969723b`** | `gEfiBlockIoProtocolGuid`；child 安装/卸载、Stop 中通过它取回 Device 私有数据 |
| `0x1D0` | `0d85cb40 33203646 ba1466790571757e` | **`40cb850d-2033-4636-ba14-66790571757e`** | **非标准协议 GUID**；Start 成功后在 controller handle 上以 `InstallMultipleProtocolInterfaces(&Controller, guid, controller_private, NULL)` 安装；Stop/再次 Start 用 `GET_PROTOCOL` 取回 controller 私有数据。用法等价于旧 EDK2 源码中的 `gEfiCallerIdGuid`（模块 FILE_GUID）充当“controller private data protocol” |

### 2.2 标准协议 GUID 的缺失（判断“精简了什么”的关键）是多少

在 PE 中搜索以下标准 GUID 原始字节，全部**不存在**：

- `EFI_NVM_EXPRESS_PASS_THRU_PROTOCOL_GUID` = `52c78312-8edc-4233-98f2-1a1aa5e388a5`（EDK2 `MdePkg/Include/Protocol/NvmExpressPassthru.h`）：**不存在**。
- `EFI_BLOCK_IO2_PROTOCOL_GUID`：不存在。
- `EFI_COMPONENT_NAME_PROTOCOL` / `EFI_COMPONENT_NAME2_PROTOCOL` GUID：不存在（也没有任何字符串）。
- `EFI_DRIVER_SUPPORTED_EFI_VERSION_PROTOCOL` GUID：不存在。
- `EFI_STORAGE_SECURITY_COMMAND_PROTOCOL` / `MEDIA_SANITIZE_PROTOCOL` GUID：不存在。

### 2.3 代码内嵌的 GUID（立即数，不是独立 16 字节常量）

`Start()` 填充 child 的 DiskInfo 结构时，用 4 条 `mov dword ptr [rbx+0x78..0x84], imm32` 写入 `EFI_DISK_INFO_PROTOCOL.Interface`：

| 立即数（LE bytes） | 整体 GUID |
|---|---|
| `3AB14680` / `4A4D5D3F` / `38CCDCBC` / `F7C71800` | **`3ab14680-5d3f-4a4d-bcdc-cc380018c7f7`** = `EFI_DISK_INFO_NVME_INTERFACE_GUID`（DiskInfo.h） |

代码中还有两个“设备路径/节点”常量（不是 GUID）：

- `mov dword [path], 0x00101703`：内存字节 `03 17 10 00` → Type `0x03` (MESSAGING_DEVICE_PATH), SubType `0x17` (MSG_NVME_NAMESPACE_DP), Length `0x0010` (16)。
- `mov dword [path+16], 0x0004FF7F`：内存字节 `7f ff 04 00` → Type `0x7F` (END_DEVICE_PATH_TYPE), SubType `0xFF` (END_ENTITY_SUBTYPE), Length `0x0004`。

---

## 3. 入口点与 UEFI Driver Model

### 3.1 `_ModuleEntryPoint`（`0xB54`, 108 字节）

反编译结果（保持原意）：

```c
EFI_STATUS ModuleEntryPoint(EFI_HANDLE ImageHandle, EFI_SYSTEM_TABLE *SystemTable)
{
  EFI_BOOT_SERVICES *BS = SystemTable->BootServices;   // SystemTable+0x60
  *(void **)0x1718 = ImageHandle;                      // DriverBinding.ImageHandle
  *(void **)0x16F8 = sub_1E0;                          // Supported
  *(void **)0x1720 = ImageHandle;                      // DriverBindingHandle
  *(void **)0x1700 = sub_33C;                          // Start
  *(void **)0x1728 = BS;                               // 缓存 BootServices 指针
  *(void **)0x1708 = sub_900;                          // Stop
  *(UINT32 *)0x1710 = 0x10;                            // Version
  return BS->InstallMultipleProtocolInterfaces(
             (EFI_HANDLE *)0x1720,                     // &DriverBindingHandle
             (EFI_GUID *)0x1B0 /* gEfiDriverBindingProtocolGuid */,
             (void *)0x16F8 /* &DriverBinding */,
             NULL);
}
```

汇编上，入口最后以 `jmp qword ptr [rax+0x148]` 尾调用 `BootServices->InstallMultipleProtocolInterfaces`（`0x148` 是 `EFI_BOOT_SERVICES` 表内该成员的偏移，与 EDK2 `UefiSpec.h` 一致）。

关键点：

- **只安装了 `EFI_DRIVER_BINDING_PROTOCOL` 一个协议**，没有 `EfiLibInstallDriverBindingComponentName2` 那一套安装（所以没有 ComponentName / ComponentName2 / DriverSupportedEfiVersion）。
- DriverBinding 的 6 个成员布局：`Supported`(+0)、`Start`(+8)、`Stop`(+16)、`Version`(+24, UINT32=0x10)、`ImageHandle`(+32)、`DriverBindingHandle`(+40)；对应 `0x16F8, 0x1700, 0x1708, 0x1710, 0x1718, 0x1720`。
- 驱动内所有 Boot Services 调用都不走 EDK2 的 `UefiBootServicesTableLib` 导入，而是通过全局 `0x1728`（BS 指针）用固定偏移间接调用。驱动中用到的 `EFI_BOOT_SERVICES` 偏移：

| BS 偏移 | 成员 | 使用位置 |
|---|---|---|
| `0x18` / `0x20` | `RaiseTPL` / `RestoreTPL` | `sub_1048`（BlockIo R/W）、`sub_FDC`（Reset） |
| `0x40` / `0x48` | `AllocatePool` / `FreePool` | `sub_BE4` / `sub_C28` |
| `0x50` / `0x58` / `0x70` / `0x78` | `CreateEvent` / `SetTimer` / `CloseEvent` / `CheckEvent` | `sub_1258`（命令超时轮询） |
| `0xB8` | `LocateDevicePath` | `Start`（namespace child 防重复） |
| `0x118` / `0x120` | `OpenProtocol` / `CloseProtocol` | Supported/Start/Stop |
| `0x148` / `0x150` | `InstallMultipleProtocolInterfaces` / `UninstallMultipleProtocolInterfaces` | 入口/Start/Stop |
| `0x160` / `0x168` | `CopyMem` / `SetMem` | `sub_BC0` / `sub_BD0` |

（这些偏移与 UEFI 规范/EDK2 x64 表结构完全吻合；该驱动把 BS 成员当作硬编码偏移直接调用，进一步减小代码。）

### 3.2 安装/打开的协议与接口汇总

| 时机 | Handle | Protocol GUID | 接口/备注 |
|---|---|---|---|
| 入口 | ImageHandle (`0x1720`) | `gEfiDriverBindingProtocolGuid` (`0x1B0`) | `&DriverBinding` (`0x16F8`) |
| Start 成功后 | ControllerHandle | 私有 GUID `40cb850d-...` (`0x1D0`) | controller 私有结构（136B）；作为“已启动”标记供再次 `Start` / `Stop` 用 `GET_PROTOCOL` 取回 |
| Start 创建 namespace | ChildHandle | `gEfiDevicePathProtocolGuid` (`0x190`) | 父 DevicePath + NVMe namespace node (Type 3 / SubType 0x17 / Len 16 + EUI64) + End node |
| 同上 | ChildHandle | `gEfiBlockIoProtocolGuid` (`0x1C0`) | `DEV+0x48`（Revision 2.1） |
| 同上 | ChildHandle | `gEfiDiskInfoProtocolGuid` (`0x180`) | `DEV+0x78`（NVMe interface GUID） |
| Start 中关联父子 | ControllerHandle | `gEfiPciIoProtocolGuid` (`0x1A0`) | `OpenProtocol(Controller, PciIo, ..., ImageHandle, ChildHandle, EFI_OPEN_PROTOCOL_BY_CHILD_CONTROLLER=8)` |

**关键结论**：这个 Small 驱动**没有任何标准的 NVMe PassThru 接口**，也没有任何 UI/ComponentName 协议；上层能用的只有 `BlockIo` 和 `DiskInfo`。

---

## 4. 核心私有数据结构（由反编译 + 偏移访问复原）

### 4.1 Controller 私有结构 `CTRL`（分配大小 `0x88` = 136 字节，即 `v39`）

`Start()` 用 `sub_BE4(136)` 分配并清零；`sub_D4C` 和 `sub_1258` 使用这些字段。

| 偏移 | 类型 | 字段 | 来源/说明 |
|---|---|---|---|
| `+0x00` | `EFI_PCI_IO_PROTOCOL *` | `PciIo` | Start 打开 PciIo 后写入 |
| `+0x08` | `VOID *` | `Buffer` | PciIo->AllocateBuffer 得到的 host VA，16KB (4 pages) |
| `+0x10` | `UINT64` | `BufferPciAddr` | PciIo->Map（CommonBuffer）得到的 DMA 总线地址 |
| `+0x18` | `VOID *` | `Mapping` | PciIo->Map 的 mapping cookie；Stop/失败清理时 `Unmap` |
| `+0x20` | `UINT64` | `Cap` | 从 BAR0 offset 0 读出的 8 字节 CAP（低 dword @+0x20, 高 dword @+0x24） |
| `+0x28` | `NVME_SQ *` | `SqBuffer[0]` | Admin SQ host VA = `Buffer` |
| `+0x30` | `NVME_SQ *` | `SqBuffer[1]` | I/O SQ host VA = `Buffer + 0x2000` |
| `+0x38` | `NVME_CQ *` | `CqBuffer[0]` | Admin CQ host VA = `Buffer + 0x1000` |
| `+0x40` | `NVME_CQ *` | `CqBuffer[1]` | I/O CQ host VA = `Buffer + 0x3000` |
| `+0x48` | `UINT64` | `SqPciAddr[0]` | Admin SQ DMA = `BufferPciAddr` |
| `+0x50` | `UINT64` | `SqPciAddr[1]` | I/O SQ DMA = `BufferPciAddr + 0x2000` |
| `+0x58` | `UINT64` | `CqPciAddr[0]` | Admin CQ DMA = `BufferPciAddr + 0x1000` |
| `+0x60` | `UINT64` | `CqPciAddr[1]` | I/O CQ DMA = `BufferPciAddr + 0x3000` |
| `+0x68` | `UINT32[2]` (仅低 16 位用) | `SqTail[2]` | 队列尾指针；因队列仅 2 entry，用 `xor 1` 翻转（见 `sub_1258`） |
| `+0x70` | `UINT32[2]` (仅低 16 位用) | `CqHead[2]` | 队列头指针；同样 `xor 1` |
| `+0x78` | `UINT8[2]` | `Pt[2]` | 每个队列期望的 completion phase bit（+0x78 admin, +0x79 I/O） |
| `+0x7A` | `UINT16[2]` | `Cid[2]` | 每个队列的命令 ID 计数器（+0x7A admin, +0x7C I/O），自增后写入 SQE dword0[31:16] |
| `+0x7E` | `UINT8` | `Mdts` | Identify Controller byte 77 (MDTS) |
| `+0x7F` | `UINT8` | padding | |
| `+0x80` | `UINT32` | `Nn` | Identify Controller dword 516 (NN, Number of Namespaces) |
| `+0x84` | 4 | padding | 结构总大小 0x88 |

注意：与完整 EDK2 的 `NVME_CONTROLLER_PRIVATE_DATA` 相比，Small **没有保存** `ControllerHandle`、`ImageHandle`、`ParentDevicePath`、`ControllerData`、`PassThru` 结构、`TimerEvent`/异步链表、`PciAttributes` 等字段；只保留完成同步 BlockIo 所需的裸数据。

4 页 DMA buffer 的分割（`sub_D4C` 中完成）：

| 页偏移 | 用途 | 大小 | 与完整 EDK2 对应 |
|---|---|---|---|
| `+0x0000` | Admin SQ（64B/entry） | 4KB (实际只用 2 entries) | 第 1 页 |
| `+0x1000` | Admin CQ（16B/entry） | 4KB (实际只用 2 entries) | 第 2 页 |
| `+0x2000` | I/O SQ #1 | 4KB (实际只用 2 entries) | 第 3 页 |
| `+0x3000` | I/O CQ #1 | 4KB (实际只用 2 entries) | 第 4 页 |

（上游 2015 之前的 EDK2 也正好是 4 页；现代完整版增加异步 I/O queue #2，因此是 6 页。）

### 4.2 Namespace/Device 私有结构 `DEV`（分配大小 `0x10A8` = 4264 字节，即 `v14`/`rbx`）

| 偏移 | 类型 | 字段 | 说明 |
|---|---|---|---|
| `+0x00` | `CTRL *` | `Controller` | 所属 controller 私有结构 |
| `+0x08` | `EFI_DEVICE_PATH_PROTOCOL *` | `DevicePath` | 分配并构造的完整 child device path（父路径 + NVMe node + end node） |
| `+0x10` | `UINT32` | `NamespaceId` | 当前 NSID |
| `+0x14` | 4 | padding | |
| `+0x18` | `EFI_BLOCK_IO_MEDIA` (48B) | `Media` | 见下 |
| `+0x48` | `EFI_BLOCK_IO_PROTOCOL` (48B) | `BlockIo` | Revision=`0x00020001` (REVISION2) |
| `+0x78` | `EFI_DISK_INFO_PROTOCOL` (48B) | `DiskInfo` | Interface GUID=`3ab14680-...`；函数指针见 §7.4 |
| `+0xA8` | `NVME_ADMIN_NAMESPACE_DATA` (4096B) | `NamespaceData` | 内联保存的 `Identify Namespace` 原始 4096 字节；DiskInfo.Identify 直接从中拷贝 |

`Media` 字段实际赋值（由 Start 的 `0x675–0x6fc` 区域）：

| 字段 | 值 | 说明 |
|---|---|---|
| `MediaId` | 0 | 结构体清零 |
| `RemovableMedia` | FALSE | |
| `MediaPresent` | TRUE | `*(BYTE*)(DEV+0x1D)=1` |
| `LogicalPartition` | FALSE | |
| `ReadOnly` | FALSE | 不检查 NS 属性 |
| `WriteCaching` | FALSE | 但写使用 FUA（见下） |
| `BlockSize` | `1 << LBADS` | `LBADS = NamespaceData[130 + 4*(FLBAS & 0xF)]` (`Identify NS` 的 LBAF[n].LBADS) |
| `IoAlign` | 8 | 与上游 x64 `PassThruMode.IoAlign = sizeof(UINTN)` 一致 |
| `LastBlock` | `NSZE - 1` | `Identify NS` offset 0 的 64 位 NSZE 减 1 |
| `LowestAlignedLba` | 1 | 与 EDK2 上游实现一致（虽然语义上常被讨论） |
| `LogicalBlocksPerPhysicalBlock` | 1 | |
| `OptimalTransferLengthGranularity` | 0 | 未赋值，保持清零 |

`BlockIo` 的函数指针：

| BlockIo 偏移 | 字段 | 值（函数地址） |
|---|---|---|
| `+0x00` (DEV+0x48) | `Revision` | `0x00020001` |
| `+0x08` (DEV+0x50) | `Media` | `DEV+0x18` |
| `+0x10` (DEV+0x58) | `Reset` | `sub_FDC` (`0xFDC`) |
| `+0x18` (DEV+0x60) | `ReadBlocks` | `sub_1200` (`0x1200`) |
| `+0x20` (DEV+0x68) | `WriteBlocks` | `sub_1220` (`0x1220`) |
| `+0x28` (DEV+0x70) | `FlushBlocks` | `loc_1240` (`0x1240`) |

`DiskInfo` 的函数指针：

| DiskInfo 偏移 | 字段 | 值（函数地址） | 返回行为 |
|---|---|---|---|
| `+0x00` (DEV+0x78) | `Interface` | GUID `3ab14680-...` | NVMe interface |
| `+0x10` (DEV+0x88) | `Inquiry` | `sub_C34` | `EFI_NOT_FOUND` |
| `+0x18` (DEV+0x90) | `Identify` | `sub_C40` | 拷贝 4096B Identify Namespace 数据到调用者 buffer |
| `+0x20` (DEV+0x98) | `SenseData` | `sub_C34` | `EFI_NOT_FOUND` |
| `+0x28` (DEV+0xA0) | `WhichIde` | `sub_C8C` | `EFI_UNSUPPORTED` |

### 4.3 命令请求结构（栈上传给 `sub_1258`，至少使用 `0x1E` 字节）

```c
typedef struct {
  UINT64 Buffer;      // +0x00 host buffer VA（Create/Delete Queue 特例时传 DMA 地址）
  UINT32 Length;      // +0x08 传输字节数（Map 时 in/out）
  UINT32 Nsid;        // +0x0C Namespace ID
  UINT32 Cdw10;       // +0x10
  UINT32 Cdw11;       // +0x14
  UINT32 Cdw12;       // +0x18
  UINT8  QueueId;     // +0x1C 0=Admin Queue, 1=I/O Queue
  UINT8  Opcode;      // +0x1D NVMe Opcode
} NVME_REQ;           // 实际只用 0x1E 字节（其余栈空间未初始化/不用）
```

`sub_1258` 只写 SQE 的 opcode/CID/NSID/PRP1/PRP2/CDW10/CDW11/CDW12，不设置 `PSDT`/`FUSE`（均为 0，即使用 PRP、非 fused 命令）。

---

## 5. Driver Binding: Supported / Start / Stop

### 5.1 `Supported()` — `sub_1E0` (`0x1E0`, size `0x159`)

逻辑（与 2015 上游 EDK2 `NvmExpressDriverBindingSupported` 几乎逐条对应）：

```c
EFI_STATUS Supported(This, ControllerHandle, RemainingDevicePath)
{
  if (RemainingDevicePath != NULL) {
    if (!(RemainingDevicePath[0] == 0x7F && RemainingDevicePath[1] == 0xFF)) {
      // 不是 End Device Path Node，则必须是 NVMe namespace node
      if (!(Type == MESSAGING_DEVICE_PATH(0x03) &&
            SubType == MSG_NVME_NAMESPACE_DP(0x17) &&
            Length == sizeof(NVME_NAMESPACE_DEVICE_PATH) == 0x10))
        return EFI_UNSUPPORTED;
    }
  }

  // 1) 打开 DevicePath (BY_DRIVER)
  Status = BS->OpenProtocol(ControllerHandle, gEfiDevicePathProtocolGuid,
                            &ParentDevicePath, This->ImageHandle,
                            ControllerHandle, EFI_OPEN_PROTOCOL_BY_DRIVER(0x10));
  if (Status == EFI_ALREADY_STARTED) return EFI_SUCCESS;
  if (EFI_ERROR(Status)) return Status;
  BS->CloseProtocol(ControllerHandle, gEfiDevicePathProtocolGuid, ...);

  // 2) 打开 PciIo (BY_DRIVER)
  Status = BS->OpenProtocol(ControllerHandle, gEfiPciIoProtocolGuid,
                            &PciIo, This->ImageHandle,
                            ControllerHandle, 0x10);
  if (Status == EFI_ALREADY_STARTED) return EFI_SUCCESS;
  if (EFI_ERROR(Status)) return Status;

  // 3) 读 PCI config 0x09..0x0B 三个字节
  UINT8 ClassCode[3];
  Status = PciIo->Pci.Read(PciIo, EfiPciIoWidthUint8(0), 9, 3, ClassCode);
  if (EFI_ERROR(Status)) goto Done;

  if (ClassCode[0] != 0x02 /* ProgIF: NVMe */ ||
      ClassCode[1] != 0x08 /* SubClass: NVM */ ||
      ClassCode[2] != 0x01 /* BaseClass: Mass Storage */)
    Status = EFI_UNSUPPORTED;

Done:
  BS->CloseProtocol(ControllerHandle, gEfiPciIoProtocolGuid, ...);
  return Status;
}
```

要点：

- **没有白名单、没有 quirks、不检查 vendor/device ID、不检查 PCIe/MSI/DMA 能力**，只看标准 PCI class/subclass/progIF (`0x01/0x08/0x02`)。
- RemainingDevicePath 接受 End node (`0x7f/0xff`) 或 16 字节 NVMe namespace node；否则直接 `EFI_UNSUPPORTED`。
- 先打开 DevicePath 再关闭（仅用于探测），再打开 PciIo 读 class code；两个 OpenProtocol 都把 `EFI_ALREADY_STARTED` 当成功返回。
- 注意：DevicePath `OpenProtocol` 若返回 `EFI_ALREADY_STARTED`，直接返回 `EFI_SUCCESS`，不再检查 PCI class（这是 2015 上游的原始行为）。

### 5.2 `Start()` — `sub_33C` (`0x33C`, size `0x5C4`)

整体控制流：

```text
Start(This, ControllerHandle, RemainingDevicePath)
├─ OpenProtocol(Controller, DevicePath, BY_DRIVER)
│    ├─ error && != ALREADY_STARTED → return error
│    └─ 成功 → v24 = ParentDevicePath；ALREADY_STARTED → v24 = NULL 继续
├─ OpenProtocol(Controller, PciIo, BY_DRIVER)
│    ├─ status < 0 && != ALREADY_STARTED → return status   // 注意：此分支未 Close DevicePath
│    └─ status == ALREADY_STARTED:
│         ├─ OpenProtocol(Controller, privateGuid 0x1D0, &ctrl, GET_PROTOCOL)
│         └─ 成功 → goto Enumerate（复用已有 ctrl）
├─ 首次启动（PciIo 打开成功）:
│    ├─ ctrl = AllocateZeroPool(0x88)
│    ├─ PciIo->AllocateBuffer(AllocateAnyPages=0, EfiBootServicesData=4, Pages=4, &ctrl->Buffer, 0)
│    ├─ PciIo->Map(CommonBuffer=2, ctrl->Buffer, &Bytes=0x4000, &ctrl->BufferPciAddr, &ctrl->Mapping)
│    │    └─ 若失败或返回 Bytes != 0x4000 → 清理并返回
│    ├─ sub_D4C(ctrl)  // Reset/Disable/Enable + Admin Queue + Identify Controller + Create IO CQ/SQ
│    │    └─ 失败 → 清理（Unmap/FreeBuffer/FreePool + CloseProtocol）返回 EFI_DEVICE_ERROR
│    ├─ BS->InstallMultipleProtocolInterfaces(&ControllerHandle,
│    │        privateGuid 0x1D0, ctrl, NULL)
│    └─ 失败 → 清理并返回
└─ Enumerate（v10=ParentDevicePath, v11=ctrl）
     ├─ RemainingDevicePath == NULL:
     │      nsid = 1；循环 nsid = 1..ctrl->Nn
     ├─ RemainingDevicePath 为 NVMe node 且 NamespaceId != 0:
     │      仅处理该 nsid
     └─ 其它（End node 或 nsid==0 等）→ return EFI_SUCCESS
```

每个 namespace 的枚举逻辑（`LABEL_29`，`0x619–0x8D9`）：

1. 若 `nsid > ctrl->Nn`（`ctrl+0x80`），结束循环，返回 `EFI_SUCCESS`。
2. `dev = AllocateZeroPool(0x10A8)`（`sub_BE4`）。失败则直接返回 `EFI_SUCCESS`（`loc_8E3`），不再继续。
3. 发 **Identify Namespace**（admin 命令）：
   - `QueueId=0`, `Opcode=0x06`, `Nsid=nsid`, `Cdw10=0`（CNS=0），`Cdw11=Cdw12=0`
   - `Buffer = dev + 0xA8`, `Length = 4096`
   - 调用 `sub_1258(ctrl, &req)`。
   - **如果失败：`FreePool(dev)` 然后直接 `return EFI_SUCCESS`（中止整个枚举）**。
4. 检查 `*(UINT64 *)(dev+0xB0) != 0`，即 `Identify Namespace` offset 8 的 **NCAP != 0**；若为 0：`FreePool(dev)`，跳过本 nsid。
5. 填充 `DEV` 字段：
   - `dev->Controller = ctrl` (`+0`)
   - `dev->NamespaceId = nsid` (`+0x10`)
   - `MediaPresent = 1` (`+0x1D`)
   - `FLBAS & 0xF` (`Identify NS` byte 26) → `LbaFmtIdx`
   - `BlockSize = 1 << IdentifyNS[130 + 4*LbaFmtIdx]`（LBAF[idx].LBADS）
   - `IoAlign = 8` (`+0x28`)
   - `LastBlock = NSZE - 1`（`Identify NS` offset 0 的 u64）
   - `LowestAlignedLba = 1`, `LogicalBlocksPerPhysicalBlock = 1`
   - `BlockIo.Revision = 0x00020001`, `Media = dev+0x18`, 安装 Reset/Read/Write/Flush
   - 填写 `DiskInfo`（Interface GUID 立即数 + 4 个函数指针）
6. 构造 child device path（大小 `parent_len + 20`）：
   - 若 `parentDP != NULL`：遍历 parent device path，从头累加每个 node 的长度 `v4`，直到遇到 End node；验证每个 node length >= 4 且不溢出；要求 End node length == 4；否则丢弃该 namespace（`v4=0` 并 free `dev`）。
   - `newDP = AllocateZeroPool(v4 + 20)`
   - `CopyMem(newDP, parentDP, v4)`（若 v4 > 0）
   - 在 `newDP + v4` 写入 NVMe namespace node：
     - `DWORD 0x00101703` = bytes `03 17 10 00` (Type=3, SubType=0x17, Length=16)
     - `DWORD NamespaceId` at `+4`
     - `QWORD NamespaceUuid = EUI64` at `+8`（`Identify NS` offset 120, `dev+0x120`）
   - 在 `newDP + v4 + 16` 写入 End node：`DWORD 0x0004FF7F` = bytes `7f ff 04 00`。
   - `dev->DevicePath (dev+8) = newDP`
7. 去重检查：`BS->LocateDevicePath(&gEfiDevicePathProtocolGuid, &newDP_copy, &Handle)`（BS `+0xB8`）：
   - 若返回成功且 Handle != 0 且剩余 path 指向 End node（`*p==0x7F && p[1]==0xFF`）→ 说明该 child 已存在，**不安装**，`FreePool(newDP)`，随后 `FreePool(dev)`，跳过。
   - 否则需要安装：
     - `child = 0; BS->InstallMultipleProtocolInterfaces(&child,
            gEfiDevicePathProtocolGuid, newDP,
            gEfiBlockIoProtocolGuid, &dev->BlockIo,
            gEfiDiskInfoProtocolGuid, &dev->DiskInfo,
            NULL)`
     - 失败：`FreePool(newDP)`、`FreePool(dev)`、跳过。
     - 成功：`BS->OpenProtocol(ControllerHandle, gEfiPciIoProtocolGuid, &tmp,
                            ImageHandle, child, EFI_OPEN_PROTOCOL_BY_CHILD_CONTROLLER(8))`
       （不检查返回值；这是建立 parent-child 关系、便于 Stop 时 CloseProtocol 的标准做法）
8. 循环推进：
   - 如果 `RemainingDevicePath == NULL`：`nsid++`（不 wrap 则继续）；
   - 如果 `RemainingDevicePath != NULL`：处理完一个后直接 `return EFI_SUCCESS`。

注意：

- 若 `RemainingDevicePath` 是 `MSG_NVME_NAMESPACE_DP` 且 `NamespaceId == 0`（即以 UUID 描述），此实现直接返回成功不创建 child；它只使用 `NamespaceId`，不从 node 读取 UUID。
- 后续再次 `Start`（`PciIo` 返回 `ALREADY_STARTED`）时，因 `DevicePath` 的 `BY_DRIVER` 打开会返回 `ALREADY_STARTED`，局部 `v24` 保持 NULL，`CTRL` 中也没有保存 `ParentDevicePath` 字段；因此此时新建 child 的 device path 会缺少父路径部分。正常首次启动不受影响。
- Start 对 `PciIo` 打开失败的 return 路径未关闭已成功打开的 DevicePath（与 2015 上游相同）。

### 5.3 `Stop()` — `sub_900` (`0x900`, size `0x252`)

`NumberOfChildren == 0`（`a3 == 0`）路径：

```c
OpenProtocol(Controller, privateGuid 0x1D0, &ctrl, GET_PROTOCOL(2))
if (成功) {
  BS->UninstallMultipleProtocolInterfaces(Controller, privateGuid 0x1D0, ctrl, NULL);
  if (ctrl->Mapping)    ctrl->PciIo->Unmap(ctrl->PciIo, ctrl->Mapping);
  if (ctrl->Buffer)     ctrl->PciIo->FreeBuffer(ctrl->PciIo, 4, ctrl->Buffer);
  FreePool(ctrl);
}
CloseProtocol(Controller, PciIoGuid, ...);
CloseProtocol(Controller, DevicePathGuid, ...);
return EFI_SUCCESS;
```

要点：

- 忽略 `UninstallMultipleProtocolInterfaces` 的返回值；若 `OpenProtocol(Controller, privateGuid, GET_PROTOCOL)` 失败，则直接跳过卸载/释放分支，但仍返回 `EFI_SUCCESS`。
- **不向 NVMe controller 发送 Disable（CC.EN=0），也不删除 I/O queue**；只是卸载私有协议、Unmap/Free DMA buffer、FreePool 控制器结构。这与 2015 上游 EDK2 Stop 行为一致，但留下“controller 仍 enabled 且 DMA buffer 已释放”的隐患。

`NumberOfChildren != 0` 路径（对每个 ChildHandleBuffer[i]，累计是否全部成功）：

```c
for (i=0; i<NumberOfChildren; i++) {
  child = ChildHandleBuffer[i];
  if (OpenProtocol(child, gEfiBlockIoProtocolGuid, &blockio,
                   ImageHandle, Controller, GET_PROTOCOL(2)) 失败) {
     allOk = FALSE; continue;
  }
  CloseProtocol(Controller, gEfiPciIoProtocolGuid, ImageHandle, child); // 关闭 BY_CHILD_CONTROLLER
  Status = BS->UninstallMultipleProtocolInterfaces(child,
             gEfiDevicePathProtocolGuid, *(VOID **)(blockio - 0x40),
             gEfiBlockIoProtocolGuid, blockio,
             gEfiDiskInfoProtocolGuid, blockio + 0x30,
             NULL);
  if (EFI_ERROR(Status)) {
     // 恢复父子关联关系
     OpenProtocol(Controller, gEfiPciIoProtocolGuid, &tmp,
                  ImageHandle, child, EFI_OPEN_PROTOCOL_BY_CHILD_CONTROLLER(8));
     allOk = FALSE;
  } else {
     if (*(VOID **)(blockio - 0x40)) FreePool(*(VOID **)(blockio - 0x40)); // DevicePath
     FreePool((UINT8 *)blockio - 0x48);                                  // dev 起点
  }
}
return allOk ? EFI_SUCCESS : EFI_DEVICE_ERROR;
```

这里通过 `BlockIo` 指针减固定偏移找回 `DEV`：`BlockIo` 在 `DEV+0x48`，`DevicePath` 指针在 `DEV+0x08`；`DiskInfo` 在 `DEV+0x78 = BlockIo+0x30`。没有维护 controller 级的 children 链表（完全依赖 Stop 传入的 ChildHandleBuffer）。

---

## 6. Controller 初始化：`sub_D4C` (`0xD4C`, size `0x28D`)

`sub_D4C(CTRL *ctrl)` 返回 `bool`（`al` = 1 成功 / 0 失败），是驱动的心脏。流程：

```text
1. PciIo->Attributes(Supported, 0, &supports)
   supports &= 0x8700
   PciIo->Attributes(Enable, supports, NULL)
   0x8700 = EFI_PCI_IO_ATTRIBUTE_IO(0x100)
           | EFI_PCI_IO_ATTRIBUTE_MEMORY(0x200)
           | EFI_PCI_IO_ATTRIBUTE_BUS_MASTER(0x400)
           | EFI_PCI_IO_ATTRIBUTE_DUAL_ADDRESS_CYCLE(0x8000)

2. PciIo->Mem.Read(Uint32 width=2, BarIndex=0, Offset=0, Count=2) → ctrl->Cap (8B)
   校验 CAP 支持 NVM command set：
     ((u32)(ctrl->Cap >> 32) & 0x1E0) == 0x20
     // CAP high dword bits 5..8 == 0x20 -> CAP[37..40] 中仅 CAP.CSS.NVM(bit37)=1

3. 清零队列状态：
   Cid[0..1] = 0; Pt[0..1] = 0; SqTail[0..1] = 0; CqHead[0..1] = 0;

4. 关闭 controller：
   CC = 0; sub_CC4(ctrl, &CC);  // 写 BAR0+0x14，并 PollMem CSTS.RDY == 0

5. 清空 16KB DMA buffer（SetMem(ctrl->Buffer, 0x4000, 0)）
   设置队列指针（VA 和 DMA 均按 4KB 页切分）：
     Admin SQ = Buffer / BufferPciAddr
     Admin CQ = +0x1000
     I/O SQ #1 = +0x2000
     I/O CQ #1 = +0x3000

6. 写 Admin Queue 寄存器（全部经 sub_C98 -> PciIo->Mem.Write Uint32，BAR0）：
   AQA (0x24) = 0x00010001   // ASQS=1, ACQS=1 -> 各 2 entries
   ASQ (0x28) = (BufferPciAddr) & ~0xFFF，64-bit（count=2）
   ACQ (0x30) = (BufferPciAddr+0x1000) & ~0xFFF，64-bit（count=2）

7. 使能 controller：
   CC = 0x00460001
       EN=1
       CSS=0 (NVM)
       MPS=0 (4KB)
       AMS=0
       SHN=0
       IOSQES=6 (bits 19:16) -> SQE = 64 bytes
       IOCQES=4 (bits 23:20) -> CQE = 16 bytes
   sub_CC4(ctrl, &CC);  // PollMem CSTS.RDY == 1

8. 分配 4096B pool 作为 Identify Controller buffer（sub_BE4(0x1000)）
   构造 NVME_REQ:
     Buffer = idbuf, Length = 4096, Nsid = 0,
     Cdw10 = 1 (CNS = Identify Controller), Cdw11 = 0, Cdw12 = 0,
     QueueId = 0, Opcode = 0x06 (Identify)
   sub_1258(ctrl, &req)
   读取并保存：
     ctrl->Mdts = ((UINT8 *)idbuf)[77]        // Identify Controller MDTS
     ctrl->Nn   = ((UINT32 *)idbuf)[129]       // offset 516 = NN
   FreePool(idbuf)
   若 Identify 失败 → return false

9. 创建 I/O Completion Queue（admin 命令）：
   Opcode = 0x05 (Create I/O CQ), QueueId = 0 (admin queue)
   Buffer = ctrl->CqPciAddr[1] (DMA 地址，不经 Map)
   Length = 4096
   Cdw10 = 0x00010001   // QID=1, QSIZE=1 (2 entries)
   Cdw11 = 0x00000001   // PC (Physically Contiguous)=1
   sub_1258(ctrl, &req) → 失败则 false

10. 创建 I/O Submission Queue（admin 命令）：
   Opcode = 0x01 (Create I/O SQ), QueueId = 0
   Buffer = ctrl->SqPciAddr[1] (DMA 地址)
   Length = 4096
   Cdw10 = 0x00010001   // QID=1, QSIZE=1 (2 entries)
   Cdw11 = 0x00010001   // PC=1, QPRIO=0, CQID=1
   return sub_1258(ctrl, &req)
```

本驱动实际访问的 NVMe BAR0 寄存器：

| NVMe 寄存器 | BAR0 偏移 | 访问方式 | 用途 |
|---|---:|---|---|
| CAP | `0x00` | `PciIo->Mem.Read` width Uint32，count=2（读 8B） | 取全 64-bit CAP；校验 CSS.NVM、取 TO/DSTRD/MPSMIN |
| VS | `0x08` | **未访问** | 不校验 NVMe 版本 |
| CC | `0x14` | `PciIo->Mem.Write` width Uint32，count=1 | 禁能/使能 controller（`0` / `0x460001`） |
| CSTS | `0x1C` | `PciIo->PollMem` width Uint32，mask=1 | 轮询 `RDY` 位（目标值 = CC.EN） |
| AQA | `0x24` | `PciIo->Mem.Write` Uint32，count=1 | 写 `0x00010001`（Admin SQ/CQ 各 2 entries） |
| ASQ | `0x28` | `PciIo->Mem.Write` Uint32，count=2 | Admin SQ DMA 基址（页对齐） |
| ACQ | `0x30` | `PciIo->Mem.Write` Uint32，count=2 | Admin CQ DMA 基址（页对齐） |
| SQ0/CQ0/SQ1/CQ1 Doorbell | `0x1000 + (2q / 2q+1) * (4 << DSTRD)` | `PciIo->Mem.Write` Uint32，count=1 | 提交队列 tail / 完成队列 head |

注意：`CAP.MQES`（bits 15:0）虽然包含在读取的 8 字节里，但没有被解析/检查；队列固定为 2 entries。`CC` 的 `CSS` 固定 0 (NVM)、`MPS` 固定 0 (4KB)、`AMS` 固定 0、`SHN` 固定 0。

### 6.1 `sub_CC4`：写 CC 并等待 CSTS.RDY

`sub_CC4(CTRL *ctrl, UINT32 *cc_value)`：

1. `sub_C98(ctrl, 0x14, 1, cc_value)` → `PciIo->Mem.Write(Width=Uint32, BAR0, offset=0x14(CC), count=1, cc_value)`。
2. 从 `ctrl+0x23` 取 `CAP.TO` 字节（CAP[31:24]）；`timeout = (TO ? TO : 1) * 0x4C4B40`。`0x4C4B40 = 5,000,000`，即 100ns 单位下 `500ms * TO`（TO=0 按 500ms）。
3. `PciIo->PollMem(Width=Uint32, BAR0, Offset=0x1C(CSTS), Mask=1, Value = (*cc_value & 1), Delay=timeout, &result)`；即写 CC 后轮询 `CSTS.RDY` 是否等于 `CC.EN`。
4. 返回 PollMem 是否成功（`status >= 0`）。`Mem.Write` 失败则返回 false。

注意：Small 没有检查 `CAP.MPSMIN` 是否 <= 4KB（上游现代版会检查），也没有检查 `CAP.MQES` 是否 >= 1（固定 2 entries）。对极端 controller（要求 8KB/16KB page，或 MQES=0）兼容性会下降。

---

## 7. 命令/队列引擎：`sub_1258` (`0x1258`, size `0x499`)

`bool sub_1258(CTRL *ctrl, NVME_REQ *req)` 是**所有 NVMe 命令的唯一同步发送入口**（admin Identify/Create Queue 和 BlockIo Read/Write 都走它）。

### 7.1 选队列与填写 SQE（64 字节）

```text
q = req->QueueId (0=admin, 1=IO)
tail  = (u16)ctrl->SqTail[q]                 // ctrl+0x68+4q
head  = (u16)ctrl->CqHead[q]                 // ctrl+0x70+4q
sqe   = ctrl->SqBuffer[q] + tail*64          // ctrl+0x28+8q
cqe   = ctrl->CqBuffer[q] + head*16          // ctrl+0x38+8q (预取用于之后轮询)

SetMem(sqe, 64, 0);                          // sub_BD0
sqe->CDW0.Opcode = req->Opcode;              // byte [sqe+0]
sqe->CDW0.CID    = ctrl->Cid[q]++;           // word [sqe+2] = counter++
sqe->NSID        = req->Nsid;                // [sqe+4]
sqe->CDW10       = req->Cdw10;               // [sqe+0x28]
sqe->CDW11       = req->Cdw11;               // [sqe+0x2C]
sqe->CDW12       = req->Cdw12;               // [sqe+0x30]
```

#### SQE(64B) 偏移速查（实际写入字段）

| SQE 偏移 | 字段 | 写入值 |
|---|---|---|
| `0x00` | CDW0.Opcode | `req->Opcode` |
| `0x02` | CDW0.CID (16-bit) | `ctrl->Cid[q]++` |
| `0x04` | NSID | `req->Nsid` |
| `0x18` | PRP1 | 映射后的 DMA 地址 / 特殊命令直接传 DMA 地址 |
| `0x20` | PRP2 | 第二页地址或 PRP List 地址 |
| `0x28` | CDW10 | `req->Cdw10` |
| `0x2C` | CDW11 | `req->Cdw11` |
| `0x30` | CDW12 | `req->Cdw12` |

其余字节由 `SetMem(..., 0x40, 0)` 清零（MPTR=0, CDW13-15=0, PSDT=0 等）。

### 7.2 PRP1 / PRP2 / PRP List 处理

关键判定（`0x1305–0x1316`）：

```c
// 哪些命令跳过 PciIo->Map，直接把 req->Buffer 当 DMA 地址写入 PRP1？
// 条件：(opcode & 3) == 0  -> opcode 是 4 的倍数（如 Delete SQ 0x00, Delete CQ 0x04）
//   或 (queue == ADMIN && ((opcode - 1) & 0xFB) == 0)
//      -> admin 的 Create SQ(0x01) 或 Create CQ(0x05)
// 其余命令（Identify 0x06、Read 0x02、Write 0x01 等）都需要 Map
if ((opcode & 3) != 0 &&
    (q != 0 || (((opcode - 1) & 0xFB) != 0)))
{
    Operation = (~opcode) & 1;  // 偶数 opcode -> 1 = EfiPciIoOperationBusMasterWrite
                                // 奇数 opcode -> 0 = EfiPciIoOperationBusMasterRead
    Status = PciIo->Map(PciIo, Operation, req->Buffer, &len, &phy, &map);
    if (EFI_ERROR(Status) || len != req->Length) return false;
    sqe->PRP1 = phy;
} else {
    sqe->PRP1 = req->Buffer;    // 已经是 DMA 地址（队列内存）
}
```

方向的推导：NVMe Read (`0x02`, even) 是设备写 host memory → `BusMasterWrite(1)`；Write (`0x01`, odd) 是设备读 host memory → `BusMasterRead(0)`；Identify (`0x06`, even) → `BusMasterWrite(1)`。完全正确。

PRP 页数处理（`PRP1` 低 12 位为页内 offset）：

```text
offset = PRP1 & 0xFFF
sum    = offset + Length
if sum <= 0x1000:
    // 单页内完成：只填 PRP1，PRP2 = 0
elif sum <= 0x2000:
    // 跨两页：PRP2 = (PRP1 + 0x1000) & ~0xFFF
else:
    // > 2 页，需要 PRP List 页链
    PhysicalAddr = (PRP1 + 0x1000) & ~0xFFF   // 从第二页开始
    Pages = ceil(sum / 4096) - 1              // 第一页之外的数据页数
    PrpListNo = ceil(Pages / 511) 并修正余数
        // 每页 512 个 64-bit 表项：
        //   [0..510] 指向数据页
        //   [511]    指向下一个 PRP List 页（仅非最后一页）
        // 最后一页可放 Remainder 个指针；余数 0/1 的边界按 EDK2 算法修正
    PciIo->AllocateBuffer(AllocateAnyPages, EfiBootServicesData, PrpListNo,
                          &PrpListHost, 0)
    PciIo->Map(CommonBuffer=2, PrpListHost, &Bytes=PrpListNo*4096,
               &PrpListPhy, &MapPrpList)
    SetMem(PrpListHost, Bytes, 0)
    // 填充非最后 list 页：0..510 填 PhysicalAddr，并每次 +0x1000；511 填下一 list 页 DMA
    // 填充最后 list 页：0..Remainder-1 填剩余数据页地址
    sqe->PRP2 = PrpListPhy
```

- 与上游 EDK2 `NvmeCreatePrpList` 相比，这里是**内联进 `sub_1258` 的优化版本**，且使用修正后的 511-entry 分页公式（`PrpEntryNo - 1 = 511`，因为每个非最后 PRP list 页要留最后一个 entry 做链指针）。
- 清理时（`0x1624` 起）：若 Map 了数据 buffer → `Unmap`；若 Map 了 PRP list → `Unmap`；若 `PrpListHost != 0` → `PciIo->FreeBuffer(..., PrpListNo, PrpListHost)`；最后 `CloseEvent`。
- 这里没有 metadata buffer 的 PRP 处理（没有 MapMeta / MetadataBuffer 字段），说明本驱动根本不支持带 metadata 的传输（也不拒绝 metadata 非 0 的 namespace，见后文）。

### 7.3 提交、完成轮询与超时（`0x1576–0x169E`）

```c
// 1) 更新软件 tail 并写 SQ doorbell
ctrl->SqTail[q] ^= 1;                    // 队列 2 entries，+1 等价于翻转 bit0
// doorbell stride = 4 << CAP.DSTRD (CAP[35:32])
stride = 4 << (ctrl->Cap >> 32 & 0xF);
sq_doorbell_offset = 0x1000 + (2*q) * stride;
sub_C98(ctrl, sq_doorbell_offset, 1, &ctrl->SqTail[q]);  // Mem.Write Uint32 BAR0

// 2) 创建单次 timer event，超时 = 5 秒
UINT64 timeout = 0x2FAF080;   // 50,000,000 * 100ns = 5s
BS->CreateEvent(EVT_TIMER(0x80000000), TPL_CALLBACK(8),
                NULL /*NotifyFunction*/, NULL /*Context*/, &event);
BS->SetTimer(event, TimerRelative(2), timeout);

// 3) 轮询 CQE phase bit
for (;;) {
  // cqe = ctrl->CqBuffer[q] + ctrl->CqHead[q]*16
  if ((cqe->Status & 1) != ctrl->Pt[q])   // phase 不等于期望 phase -> 有完成项
      break;
  if (CheckEvent(event) >= 0) {           // event signaled -> 超时
      sub_D4C(ctrl);                      // 重新初始 controller（reset 逻辑）
      result = FALSE;
      goto cleanup;
  }
}
```

完成状态检查与 CQ head/doorbell：

```c
// CQE offset 0x0E 是 16-bit Status 字段低字：
//   bit0 = Phase Tag (P)
//   bits 8:1 = Status Code (SC)
//   bits 11:9 = Status Code Type (SCT)
// 逻辑：SCT(0xE00) == 0 且 SC(0x1FE) == 0 才算成功
if (((*(UINT16 *)(cqe+0x0E)) & 0xE00) == 0 &&
    ((*(UINT16 *)(cqe+0x0E)) & 0x1FE) == 0)
    result = TRUE;
else
    result = FALSE;

ctrl->CqHead[q] ^= 1;                    // head 前进（2-entry ring -> 翻转 bit0）
if ((UINT16)ctrl->CqHead[q] == 0)
    ctrl->Pt[q] ^= 1;                    // 绕回 0 时翻转期望 phase

cq_doorbell_offset = 0x1000 + (2*q + 1) * stride;
sub_C98(ctrl, cq_doorbell_offset, 1, &ctrl->CqHead[q]); // 写 CQ head doorbell
```

超时策略：

- **固定 5 秒**（`0x2FAF080` × 100ns），不读取 `CommandTimeout`（请求结构里没有此字段），与 `CAP.TO` 无关（CAP.TO 只用于 CC.EN/RDY 的 `sub_CC4` 轮询）。
- 超时后调用 `sub_D4C(ctrl)` 试图重置/重建 controller，然后返回 false。
- 由于 `sub_D4C` 内部又会用 `sub_1258` 发 admin 命令，如果设备完全无响应，可能递归触发 `sub_1258` 超时 → `sub_D4C` → ...（潜在递归/栈风险）。
- 每次命令都 `CreateEvent`/`CloseEvent` 一个 timer event；没有任何持久 timer 或异步队列。

#### 门铃偏移公式核对

NVMe 标准 doorbell：`SQ0TDBL = 0x1000 + 0*stride`, `CQ0HDBL = 0x1000 + 1*stride`, `SQ1TDBL = 0x1000 + 2*stride`, `CQ1HDBL = 0x1000 + 3*stride`，其中 `stride = 4 << CAP.DSTRD`。驱动公式完全一致：`0x1000 + 2*q*stride`（SQ）和 `0x1000 + (2q+1)*stride`（CQ）。通过 `PciIo->Mem.Write`（`sub_C98`）完成，不直接操作 BAR 虚拟地址。

### 7.4 管理命令（Admin Commands）汇总

| 命令 | Opcode | Queue | CDW10 | CDW11 | 数据/PRP | 调用位置 |
|---|---|---|---|---|---|---|
| Identify Controller | `0x06` | Admin (0) | `0x1` (CNS=1) | 0 | 4096B pool buffer（需 Map） | `sub_D4C` |
| Identify Namespace | `0x06` | Admin (0) | `0x0` (CNS=0) | 0 | `DEV+0xA8` 4096B（需 Map） | `Start` 每 nsid |
| Create I/O CQ | `0x05` | Admin (0) | `0x00010001` (QID=1, QSIZE=1) | `0x1` (PC=1) | `ctrl->CqPciAddr[1]`（直接 DMA） | `sub_D4C` |
| Create I/O SQ | `0x01` | Admin (0) | `0x00010001` (QID=1, QSIZE=1) | `0x00010001` (PC=1, CQID=1) | `ctrl->SqPciAddr[1]`（直接 DMA） | `sub_D4C` |

没有发送：Set Features（Number of Queues / Arbitration / Async Event / Keep Alive）、Get Features、Delete I/O SQ/CQ、Flush、Write Zeroes、Deallocate、Format NVM、Firmware 等。

---

## 8. BlockIo / DiskInfo 实现

### 8.1 `sub_1048` (`0x1048`, size `0x1B8`)：Read/Write 公共实现

调用约定（被 `sub_1200` Read 与 `sub_1220` Write 包装）：

```c
UINT64 sub_1048(EFI_BLOCK_IO_PROTOCOL *This, UINT32 MediaId, EFI_LBA Lba,
                UINTN BufferSize, VOID *Buffer, UINT8 NvmeOpcode);
```

其中 `This` 指向 `DEV+0x48` 的 BlockIo，因此：

- `*(UINT32 *)(This - 0x24)` = `DEV+0x24` = `Media.BlockSize`
- `*(UINT64 *)(This - 0x18)` = `DEV+0x30` = `Media.LastBlock`
- `*(UINT32 *)(This - 0x38)` = `DEV+0x10` = `NamespaceId`
- `*(CTRL **)(This - 0x48)` = `DEV+0x00` = `Controller`

流程：

```c
if (This == NULL) return EFI_INVALID_PARAMETER;        // 0x8000000000000002
if (MediaId != 0) return EFI_MEDIA_CHANGED;            // 0x800000000000000D (MediaId 固定为 0)
if (Buffer == NULL) return EFI_INVALID_PARAMETER;
if (BufferSize == 0) return EFI_SUCCESS;

BlockSize = Media.BlockSize;                           // 1<<LBADS
blocks = BufferSize / BlockSize;
if (BufferSize % BlockSize != 0) return EFI_BAD_BUFFER_SIZE;  // 0x8000000000000004

if (Lba + blocks - 1 > Media.LastBlock)                 // 用 (Lba-1)+blocks 实现，Lba=0 靠无符号回绕成立
    return EFI_INVALID_PARAMETER;
if (((UINTN)Buffer & 7) != 0)                           // 只要求 8 字节对齐
    return EFI_INVALID_PARAMETER;

OldTpl = BS->RaiseTPL(TPL_CALLBACK(8));

// 按 MDTS 计算单次最大块数：
// CAP.Mpsmin = *(UINT16 *)(CTRL+0x26) & 0xF (CAP[51:48])
// MDTS = CTRL+0x7E (Identify Controller byte 77)
if (MDTS != 0) {
    maxBytes = (1u << MDTS) << (MPSMIN + 12);
    MaxBlocks = maxBytes / BlockSize;
} else {
    MaxBlocks = 1024;
}

status = EFI_SUCCESS;
while (blocks > 0) {
    chunk = min(blocks, MaxBlocks);
    // 构造 NVME_REQ：
    req.Buffer = Buffer;
    req.Length = chunk * BlockSize;
    req.Nsid   = *(UINT32 *)(This - 0x38);
    req.Cdw10  = (UINT32)Lba;              // SLBA low
    req.Cdw11  = (UINT32)(Lba >> 32);      // SLBA high
    req.Cdw12  = (chunk - 1) & 0xFFFF;
    if (NvmeOpcode != 2)                   // opcode 2 = Read; 1 = Write
        req.Cdw12 |= BIT30;                // FUA=1 (write-through)
    req.QueueId = 1;                       // I/O queue
    req.Opcode  = NvmeOpcode;              // 2=Read, 1=Write

    if (!sub_1258(controller, &req)) {
        status = EFI_DEVICE_ERROR;         // 0x8000000000000007
        break;
    }
    if (blocks > MaxBlocks) {
        blocks -= MaxBlocks;
        Buffer += MaxBlocks * BlockSize;
        Lba    += MaxBlocks;
    } else {
        blocks = 0;
    }
}
BS->RestoreTPL(OldTpl);
return status;
```

备注：

- **FUA 处理**：`Write` (opcode 1) 设置 CDW12 bit30；`Read` (opcode 2) 不设置。与上游 EDK2 `WriteSectors` 的“use write-through behaviour”一致，这是为什么 FlushBlocks 可以做成 no-op 的原因。
- `req.Length = chunk * BlockSize` 是 32-bit 计算（BlockSize*chunk 通常 < 4GB；由 `UINT32 Length` 承载）。
- `chunk - 1` 写入 CDW12 前实际被 `movzx edx, ax` 截成 16 位；若 `MaxBlocks > 65536`（如 MDTS 字段极大）会有截断风险，常规设备 MDTS 0..7 不会触发。
- Buffer 对齐检查是 `Buffer & 7`，与 `Media.IoAlign = 8` 一致；上游 BlockIo 用 `Buffer & (IoAlign-1)`，等价。
- MediaId 强制为 0（`Media.MediaId` 从未被赋值，保持 0）。

### 8.2 `ReadBlocks` / `WriteBlocks` 包装

- `sub_1200` (`0x1200`, 0x1D)：把参数放到栈上，`a6=2` 调 `sub_1048` → **Read**（NVMe opcode `0x02`）。
- `sub_1220` (`0x1220`, 0x1D)：`a6=1` 调 `sub_1048` → **Write**（NVMe opcode `0x01`）。
- 两者的第 5 个参数 `Buffer` 从栈 `arg_20` 取出，转发为 `sub_1048` 的 `a5`。

### 8.3 `Reset` — `sub_FDC` (`0xFDC`, 0x6A)

```c
if (This == NULL) return EFI_INVALID_PARAMETER;
CTRL *ctrl = *(CTRL **)((UINT8 *)This - 0x48);   // DEV+0
OldTpl = BS->RaiseTPL(TPL_CALLBACK);
bool ok = sub_D4C(ctrl);                          // 完整重新初始化 controller（禁用/使能/重建队列/Identify Controller）
BS->RestoreTPL(OldTpl);
return ok ? EFI_SUCCESS : EFI_DEVICE_ERROR;
```

- 忽略 `ExtendedVerification` 参数（`sub_FDC` 只接收 `This`，未使用第二个参数）。
- Reset 不会重新枚举 namespace 或更新 `NamespaceData`/Media；只重置 controller 队列与计数器。
- 由于 `sub_D4C` 会重新写 CC=0 再 CC=0x460001 并创建 I/O CQ/SQ，设备端队列被重建；`DEV` 中的 inline Identify Namespace 数据不变。

### 8.4 `FlushBlocks` — `loc_1240` (`0x1240`, 23 字节，IDA 未定义成独立函数)

反汇编：

```asm
1240: neg  rcx
1243: mov  rcx, 8000000000000002h     ; EFI_INVALID_PARAMETER
124d: sbb  rax, rax                    ; rcx!=0 -> CF=1 -> rax=-1; rcx==0 -> 0
1250: not  rax                         ; rcx!=0 -> 0; rcx==0 -> ~0
1253: and  rax, rcx                    ; rcx!=0 -> 0; rcx==0 -> 0x800...02
1256: ret
```

即：

```c
if (This == NULL) return EFI_INVALID_PARAMETER;
return EFI_SUCCESS;                    // 不发送 NVMe Flush (opcode 0x00)
```

IDA 的自动函数识别漏掉了这个 23 字节函数（位于 `0x123D` 的 `align 20h` 之后、`0x1258` 之前），但 Start 的 BlockIo.FlushBlocks 明确指向 `0x1240`。**注意：这是真正的 no-op，不是遗漏反编译。**

### 8.5 DiskInfo 协议函数

- `sub_C34` (`0xC34`, 0xB)：`return 0x800000000000000E` = `EFI_NOT_FOUND`。被 `Inquiry` 与 `SenseData` 共用（一个函数合并两个 stub）。
- `sub_C40` (`0xC40`, 0x4B)：`DiskInfoIdentify(This, IdentifyData, IdentifyDataSize)`
  - `This` 是 `DEV+0x78`，`This+48` = `DEV+0xA8` = inline `NamespaceData`。
  - 若 `*IdentifyDataSize >= 0x1000`：`CopyMem(IdentifyData, This+48, 4096)` 并返回 `EFI_SUCCESS`；
  - 否则返回 `EFI_BUFFER_TOO_SMALL` (`0x8000000000000005`)；
  - 无论成功与否，最后都 `*IdentifyDataSize = 4096`。
  - 未做 `This`/`IdentifyData`/`IdentifyDataSize` 的 NULL 检查（上游会由调用者保证，DiskInfoIdentify 中也有 CR 宏但通常不判 NULL）。
- `sub_C8C` (`0xC8C`, 0xB)：`return 0x8000000000000003` = `EFI_UNSUPPORTED`（WhichIde）。

---

## 9. 精简之处：与完整版/上游 EDK2 对照

### 9.1 上游版本谱系判断

从行为与常量看，Small 与 **2015-05-04 之前（`NvmExpressPassthru` 协议公开前）的 EDK2 `MdeModulePkg/Bus/Pci/NvmExpressDxe`** 高度同源，证据包括：

1. `NvmExpressDriverBindingSupported` 的逻辑、ClassCode 检查、`ALREADY_STARTED -> EFI_SUCCESS` 处理完全一致。
2. 2015-04-10 的 EDK2 `NvmExpressDriverBindingStart` 正是：
   - 分配 `Private`；
   - **4 pages** `PciIo->AllocateBuffer` + `Map(CommonBuffer)`（注释列出 4×4KB：Admin SQ/CQ + I/O SQ #1/CQ #1）；
   - 初始化 `NvmeControllerInit`；
   - `InstallMultipleProtocolInterfaces(&Controller, &gEfiCallerIdGuid, Private, NULL)`；
   - 再次 `Start` 时用 `OpenProtocol(Controller, &gEfiCallerIdGuid, &Private, GET_PROTOCOL)`。
   Small 的 controller 私有 GUID 用法与此逐行对应（只是用私有 GUID `40cb850d...` 取代 `gEfiCallerIdGuid`）。
3. `EnumerateNvmeDevNamespace` 的字段赋值与 Small 一致：`Ncap==0` 判断、`Flbas & 0xF`、`Lbads`、`BlockSize=1<<Lbads`、`LastBlock=Nsze-1`、`LogicalBlocksPerPhysicalBlock=1`、`LowestAlignedLba=1`、`BlockIo Revision2`、`DiskInfo` 模板（Inquiry/SenseData=NOT_FOUND, Identify 拷贝 4096B NamespaceData, WhichIde=UNSUPPORTED）。
4. `UnregisterNvmeNamespace` 与 Small 的 `Stop` children 分支逐条对应：Open BlockIo GET_PROTOCOL → CloseProtocol(PciIo, BY_CHILD) → UninstallMultipleProtocolInterfaces(DevicePath/BlockIo/DiskInfo) → 失败时重新 OpenProtocol(PciIo, BY_CHILD) → 释放 DevicePath 与 Device。
5. BlockIo 写命令设置 `BIT30` FUA、MDTS 计算公式 `(1 << MDTS) * (1 << (Mpsmin+12)) / BlockSize`（MDTS=0 时 1024 blocks）、`NvmeFlush` 在上游是真正发 `NVME_IO_FLUSH_OPC`，Small 改成了空实现。
6. PRP List 的 511-entry 分页算法与较新 EDK2 `NvmeCreatePrpList` 的修正版一致（有 `PrpEntryNo - 1` 和余数 0/1 修正），Small 将其内联/优化进 `sub_1258`；这表明其源码至少吸收了 2016+ 的 PRP 修正，或作者自行修正，不能简单等同于某个单一旧 tag。

综合判断：**它是从 EDK2 `NvmExpressDxe`（约 2013–2015 的同步 BlockIo 时代版本）派生并做“按字节重写/裁剪”的社区精简版**，不是单纯用编译选项从现代完整版裁出来的（结构体布局、函数划分、私有协议 GUID、没有 PassThru 等均与直接 strip 不符）。

### 9.2 精简清单（与完整 EDK2 上游 `NvmExpressDxe` 对比）

| 特性 | 完整上游 EDK2 NvmExpressDxe | NvmExpressDxe_Small | 证据 |
|---|---|---|---|
| DriverBinding | 有 | 有 | 入口/`0x16F8..0x1720` |
| ComponentName / ComponentName2 | 有（"NVM Express Driver"/"NVM Express Controller" UTF-16 字符串） | **无** | PE 无字符串；FFS UI section 只有模块名 |
| DriverSupportedEfiVersion | 有 | **无** | 无 GUID/字符串 |
| Unload | 有 (`NvmExpressUnload`) | **无** | 无 Unload 逻辑/字符串 |
| PassThru 协议 | 有 `EFI_NVM_EXPRESS_PASS_THRU_PROTOCOL`（`52c78312-...`），含 PassThru/GetNextNamespace/BuildDevicePath/GetNamespace | **完全没有** | PE 无该 GUID；无对应函数 |
| Controller 私有协议 | 现代版安装 PassThru；旧版安装 `gEfiCallerIdGuid` | 安装私有 GUID `40cb850d-...`（用法=旧版 gEfiCallerIdGuid） | `0x1D0` |
| BlockIo | 有 | 有 | DEV+0x48 |
| BlockIo2（异步 `ReadBlocksEx`/`WriteBlocksEx`/`FlushBlocksEx`） | 有 | **无** | 无相关函数/GUID/结构 |
| MediaSanitizeProtocol | 有 | **无** | 无 GUID/函数 |
| StorageSecurityCommandProtocol | 有（按 OACS 支持安装） | **无** | 无 GUID/函数 |
| DiskInfo | 有（NVMe VPDS；Inquiry/Sense/WhichIde 等） | 有（仅 Identify 真实现，其余 stub） | DEV+0x78 / `sub_C40` 等 |
| Shutdown Notification（CC.SHN / ResetSystem 事件） | 有（`NvmeRegisterShutdownNotification`） | **无** | 无事件注册代码；PE 无对应常量 |
| ControllerData（完整 4096B Identify Controller） | 保留供查询/调试/兼容性 | **不保留**，只取 `MDTS`(+0x7E) 与 `NN`(+0x80) 后 FreePool | `sub_D4C` `0xF4F–0xF61` |
| 队列 buffer | 6 pages = Admin+Sync IO+Async IO 三对队列 | 4 pages = Admin + IO#1 两对队列，无 Async 队列 | Start `AllocateBuffer(..., 4, ...)`；`sub_D4C` 页切分 |
| 队列深度 | Admin/Sync SQ/CQ = 2 entries；Async SQ=64/CQ=256 entries（0-based 63/255） | 全部 2 entries | AQA=`0x10001`；Create CQ/SQ QSIZE=1 |
| 异步/非阻塞 I/O | 有（`AsyncPassThruQueue`、周期 timer `ProcessAsyncTaskList`、TPL_NOTIFY、事件回调、`UnsubmittedSubtasks`） | **无**，全同步阻塞 | 无链表/timer 成员；`sub_1258` 单线程轮询 |
| 命令超时 | `Packet->CommandTimeout`（调用者给，BlockIo 用 `NVME_GENERIC_TIMEOUT` = 5s）；每次阻塞命令也创建临时 timer event | 固定 5s（`0x2FAF080`），每次命令临时 CreateEvent/SetTimer/CheckEvent/CloseEvent | `sub_1258` `0x15a9–0x1664` |
| PassThru 命令参数 | 支持 metadata buffer、SGL/PRP 判断、Flags/CDW2..15 校验、QueueType 选择、Async | 仅固定构造 SQE；无 metadata/SGL；只填 CDW10-12 | `NVME_REQ` 结构、`sub_1258` |
| Namespace 枚举 | `DiscoverAllNamespaces` → `GetNextNamespace`（循环 1..NN，调 `NvmeIdentifyNamespace`）；现代版有 UUID 参数 | 直接在 Start 里循环 1..NN，调 `sub_1258` 发 Identify Namespace；**不实现 GetNextNamespace API** | Start `0x5c9–0x8d9` |
| Namespace UUID 处理 | 通过 `NamespaceData->Eui64`，PassThru GetNextNamespace/GetNamespace 支持 UUID | 仅 child device path 写 `Eui64`；`RemainingDevicePath` 只读 NamespaceId，不读 UUID | Start `0x5ec–0x610` / `0x75e` |
| Metadata (Ms/DPS) | 现代版 `EnumerateNvmeDevNamespace` 检查 `LbaFormat[idx].Ms != 0` 返回 `EFI_UNSUPPORTED` | **不检查、不支持**（忽略 metadata；直接按 LBADS 计算 BlockSize） | Start `0x675–0x6b6` 无 Ms 检查 |
| CAP.Mpsmin 检查 | 现代版检查 `Mpsmin+12 > EFI_PAGE_SHIFT` 返回 `EFI_UNSUPPORTED` | **不检查**，固定 `CC.MPS=0`(4KB) | `sub_D4C` |
| CAP.MQES 检查 | 上游部分版本按 `Mqes` 限制队列深度 | **不检查**，固定 2 entries | `sub_D4C` |
| PCI Attributes 保存/恢复 | 现代版 Start `Get` 保存 `PciAttributes`（Stop/Exit 恢复）；Start 单独 Enable DAC | 不保存；`sub_D4C` 直接 `Supported & 0x8700` 后 Enable，Stop 不恢复 | `sub_D4C` `0xD70–0xD9A` |
| `FlushBlocks` | 发送 NVMe Flush (`NVME_IO_FLUSH_OPC=0x00`) 到 I/O queue | **no-op stub**（只判空），依赖所有写 FUA=1 | `0x1240`；Write CDW12 `|BIT30` |
| `Reset` | BlockIo Reset（Modern 可能有 ResetEx） | `sub_D4C` 重初始化 controller；忽略 ExtendedVerification | `sub_FDC` |
| 错误状态传播 | NVMe SCT/SC 映射到 EFI 状态、DEBUG 状态码、DNR 等 | 仅 `SCT==0 && SC==0` 视为成功；统一 `EFI_DEVICE_ERROR` | `sub_1258` `0x167B–0x169E`；`sub_1048` |
| DEBUG/日志/ASSERT | 大量 DEBUG 宏/SERIAL 字符串 | **全部移除** | 无字符串 |
| 接口安装 | 入口安装 DriverBinding + ComponentName2（`EfiLibInstallDriverBindingComponentName2`）及 DriverSupportedEfiVersion；Start 安装标准 PassThru；child 安装 DevicePath+BlockIo+BlockIo2+DiskInfo+MediaSanitize+SEC | 入口只装 DriverBinding；controller 装私有 GUID；child 装 DevicePath+BlockIo+DiskInfo | 见 §3.2 |
| Stop 清理 | 现代版等待异步队列清空、关闭 timer、Uninstall PassThru、Free 6 pages、`FreePool(ControllerData)`、注销 shutdown | 直接 Uninstall 私有 GUID、Unmap/Free 4 pages、FreePool；**不禁用 controller、不删队列** | `sub_900` |
| 代码/镜像大小 | `NvmExpressDxe_4` 20,768B / `NvmExpressDxe_5` 17,920B，3 sections `.text/.data/.reloc` | 5,952B，1 section，无 `.reloc`，无字符串 | PE 头解析 |

### 9.3 `NvmExpressDxe_4.efi` / `_5.efi` 对照（同目录现成完整版特征）

对同目录两个完整版镜像的快速检查：

| 文件 | 大小 | Sections | 入口 | UTF-16 字符串 | 标准 PassThru GUID (`52c78312...`) |
|---|---:|---|---:|---|---|
| `NvmExpressDxe_4.efi` | 20,768 | `.text` (0x4c96 @0x1c0), `.data` (0x270 @0x4e60), `.reloc` (0x34 @0x50e0) | `0x314` | `NVM Express Driver`, `NVM Express Controller` | 存在（偏移 20144） |
| `NvmExpressDxe_5.efi` | 17,920 | `.text` (0x41b3 @0x1c0), `.data` (0x240 @0x4380), `.reloc` (0x2c @0x45c0) | `0x300` | `NVM Express Driver`, `NVM Express Controller` | 存在（偏移 17344） |
| `NvmExpressDxe_Small.efi` | 5,952 | 1 个无名 RWX section (0x15b0 @0x180) | `0xb54` | **无** | **不存在** |

这说明同目录的 `_4`/`_5` 是标准 EDK2 完整构建（带重定位、ComponentName2、PassThru），而 Small 是彻底剥离后的精简体。

### 9.4 代码大小优化手法

1. **单节合并 + 去除节名**：把 `.text` + `.data` + GUID 常量全部放进一个未命名的 RWX section（`0x180–0x1740`）；不在文件里放任何初始化的绝对指针。
2. **完全位置无关**：
   - 所有内部函数/全局常量引用使用 RIP-relative（x64 默认）；
   - DriverBinding 函数指针、BootServices 指针、句柄都在入口点/Start 运行时写入 `0x16F8–0x1728`；
   - 因此没有 `.reloc`，PE loader 不需要处理重定位。
3. **无导入/导出/字符串**：
   - 不链接 CRT/PrintLib/DebugLib；不用任何字符串；
   - 所有 UEFI 服务通过全局 `BootServices` 指针 + 硬编码表偏移访问（`0x118`, `0x148` 等）；
   - `PciIo`、`BlockIo` 等通过结构体 vtable 偏移直接调用。
4. **函数合并/复用**：
   - `sub_1258` 一个函数同时承担 Admin Identify/Create Queue 和 BlockIo Read/Write 的 SQE 构造、PRP 映射、门铃、轮询、超时；
   - `sub_1048` 一个函数同时实现 ReadBlocks 与 WriteBlocks（由 `a6` 区分 opcode/FUA）；
   - `sub_1200`/`sub_1220` 只有 29 字节的薄包装；
   - `sub_C34` 被 DiskInfo Inquiry 和 SenseData 两个成员共用；
   - `sub_BC0`/`sub_BD0`/`sub_C28` 是 BootServices CopyMem/SetMem/FreePool 的尾调用 thunk；
   - `sub_BE4` 封装 `AllocatePool + SetMem(0)` 为 calloc。
5. **小函数/内联与紧凑代码**：
   - `sub_1240` Flush 只有 23 字节（`neg/sbb/not/and` 无分支判空）；
   - 多用途 `sub_CC4` 写 CC 后直接用 `PciIo->PollMem` 轮询 CSTS.RDY，替代循环 `Stall+Mem.Read`；
   - 队列深度固定 2 → tail/head 用 `xor 1` 代替取模；省去 queue-size 参数；
   - 页对齐 PRP List 页数计算直接编译成 magic multiply（除法常量 511 的强度削减，`0x80402010080403`），说明是编译器优化或手工算术。
6. **剥离编译产物元数据**：
   - `TimeDateStamp=0`, `CheckSum=0`, OS/Image/Subsystem version=0, Stack/Heap size=0, DllCharacteristics=0；
   - 无 `.pdata`/exception、`.reloc`、debug、export/import；
   - 无 MSVC `/GS` stack cookie（若为 MSVC 风格编译）；代码风格（`mov [rsp+8], rbx; push rdi; sub rsp, ...`）非常像 MSVC x64 或 clang-cl 的优化输出。
7. **无 UI 字符串**：把驱动名称留给 FFS 的 UI section（type 0x15），PE 内部不携带任何字符串。

---

## 10. 全函数表与调用关系

IDA 自动识别 19 个函数（`list_funcs`），另有一个 23 字节函数 `0x1240` 因位于对齐区之后被 IDA 标成 `loc_1240`、未纳入函数列表；按代码边界手动补全后共 **20 个实质函数**。代码区从 `0x1E0` 到 `0x16F0`，中间的对齐填充已计入各函数起始差异。

### 10.1 全函数表

| # | 地址 | 长度(hex/dec) | IDA 名 | 推断名称/角色 | 调用者（主要） | 被调用/调用目标（主要） |
|---:|---:|---:|---|---|---|---|
| 1 | `0x1E0` | `0x159` / 345 | `sub_1E0` | **NvmExpressDriverBindingSupported** | 入口 DriverBinding.Supported | BS.OpenProtocol/CloseProtocol (`+0x118/+0x120`)、PciIo->Pci.Read (`+0x30`) |
| 2 | `0x33C` | `0x5C4` / 1476 | `sub_33C` | **NvmExpressDriverBindingStart** | 入口 DriverBinding.Start | `sub_BE4`, `sub_BC0`, `sub_C28`, `sub_D4C`, `sub_1258`；PciIo AllocateBuffer/Map/Unmap/FreeBuffer；BS OpenProtocol/CloseProtocol/InstallMultipleProtocolInterfaces/LocateDevicePath |
| 3 | `0x900` | `0x252` / 594 | `sub_900` | **NvmExpressDriverBindingStop** | 入口 DriverBinding.Stop | BS OpenProtocol/UninstallMultipleProtocolInterfaces/CloseProtocol；PciIo Unmap/FreeBuffer；`sub_C28` |
| 4 | `0xB54` | `0x6C` / 108 | `_ModuleEntryPoint` | **NvmExpressDriverEntry / `_ModuleEntryPoint`** | UEFI loader 入口 | 填充 DriverBinding/全局变量；尾调用 BS.InstallMultipleProtocolInterfaces (`+0x148`) |
| 5 | `0xBC0` | `0xE` / 14 | `sub_BC0` | **BsCopyMem thunk** | `sub_33C` (Start 拷贝父 device path)、`sub_C40` (DiskInfo Identify) | 尾调用 `BS->CopyMem` (`+0x160`) |
| 6 | `0xBD0` | `0x11` / 17 | `sub_BD0` | **BsSetMemZero thunk** | `sub_BE4`, `sub_D4C`, `sub_1258` | 尾调用 `BS->SetMem(ptr,len,0)` (`+0x168`) |
| 7 | `0xBE4` | `0x41` / 65 | `sub_BE4` | **AllocateZeroPool**（AllocatePool + SetMem 0） | `sub_33C`, `sub_D4C` | `BS->AllocatePool` (`+0x40`), `sub_BD0`；失败返回 NULL |
| 8 | `0xC28` | `0xB` / 11 | `sub_C28` | **BsFreePool thunk** | `sub_33C`, `sub_900`, `sub_D4C` | 尾调用 `BS->FreePool` (`+0x48`) |
| 9 | `0xC34` | `0xB` / 11 | `sub_C34` | **DiskInfoInquiry + DiskInfoSenseData stub** | `sub_33C` 填入 DiskInfo Inquiry/SenseData | 返回 `EFI_NOT_FOUND` (`0x800...00E`) |
| 10 | `0xC40` | `0x4B` / 75 | `sub_C40` | **DiskInfoIdentify** | `sub_33C` 填入 DiskInfo.Identify | `sub_BC0`；检查 `*Size >= 4096`，拷贝 `This+48` 的 4096B Identify Namespace 数据，`*Size=4096` |
| 11 | `0xC8C` | `0xB` / 11 | `sub_C8C` | **DiskInfoWhichIde stub** | `sub_33C` 填入 DiskInfo.WhichIde | 返回 `EFI_UNSUPPORTED` (`0x800...003`) |
| 12 | `0xC98` | `0x2C` / 44 | `sub_C98` | **PciIoMemWrite32**（BAR0 MMIO 写） | `sub_CC4`, `sub_D4C`, `sub_1258` | `PciIo->Mem.Write(Width=Uint32, Bar0, Offset, Count, Buffer)` (`PciIo+0x18`)；返回 `status>=0` |
| 13 | `0xCC4` | `0x86` / 134 | `sub_CC4` | **NvmeSetCcAndWaitReady** | `sub_D4C` | `sub_C98` 写 CC (`0x14`)；读 `CAP.TO` 计算超时；`PciIo->PollMem` (`PciIo+0x00`) 轮询 CSTS (`0x1C`) RDY |
| 14 | `0xD4C` | `0x28D` / 653 | `sub_D4C` | **NvmeControllerInit** | `sub_33C`、`sub_FDC`、`sub_1258`（超时重初始） | PciIo Attributes/Mem.Read (`+0x78/+0x10`)、`sub_CC4`、`sub_BD0`、`sub_C98`、`sub_BE4`、`sub_1258`、`sub_C28` |
| 15 | `0xFDC` | `0x6A` / 106 | `sub_FDC` | **NvmeBlockIoReset** | Start 填入 `BlockIo.Reset`；BlockIo 调用者 | BS.RaiseTPL/RestoreTPL (`+0x18/+0x20`)、`sub_D4C` |
| 16 | `0x1048` | `0x1B8` / 440 | `sub_1048` | **NvmeBlockIoReadWrite**（Read/Write 公共实现） | `sub_1200`, `sub_1220` | BS.RaiseTPL/RestoreTPL、`sub_1258` |
| 17 | `0x1200` | `0x1D` / 29 | `sub_1200` | **NvmeBlockIoReadBlocks**（`opcode=2`） | Start 填入 `BlockIo.ReadBlocks` | `sub_1048(..., a6=2)` |
| 18 | `0x1220` | `0x1D` / 29 | `sub_1220` | **NvmeBlockIoWriteBlocks**（`opcode=1`） | Start 填入 `BlockIo.WriteBlocks` | `sub_1048(..., a6=1)` |
| 19 | `0x1240` | `0x17` / 23 | `loc_1240`（IDA 未列函数） | **NvmeBlockIoFlushBlocks**（no-op stub） | Start 填入 `BlockIo.FlushBlocks` | 仅判 `This != NULL`；非空返回 `EFI_SUCCESS` |
| 20 | `0x1258` | `0x499` / 1177 | `sub_1258` | **NvmeSubmitCommandSync**（核心同步命令/PRP/门铃/完成轮询） | `sub_33C`、`sub_D4C`、`sub_1048` | `sub_BD0`、PciIo Map/Unmap/AllocateBuffer/FreeBuffer (`+0x48/+0x50/+0x58/+0x60`)、BS CreateEvent/SetTimer/CheckEvent/CloseEvent (`+0x50/+0x58/+0x78/+0x70`)、`sub_C98`、`sub_D4C` |

### 10.2 主要调用关系图（文字版）

```text
_ModuleEntryPoint (0xB54)
  └─ BS.InstallMultipleProtocolInterfaces(gEfiDriverBinding, &DriverBinding)

DriverBinding.Supported (0x1E0)
  ├─ BS.OpenProtocol(DevicePath, BY_DRIVER) / CloseProtocol
  ├─ BS.OpenProtocol(PciIo, BY_DRIVER) / CloseProtocol
  └─ PciIo->Pci.Read(offset 9, 3)

DriverBinding.Start (0x33C)
  ├─ BS.OpenProtocol(DevicePath, PciIo, privateGuid)
  ├─ allocate CTRL (0xBE4) ; PciIo AllocateBuffer(4 pages) ; PciIo Map(CommonBuffer)
  ├─ NvmeControllerInit (0xD4C)
  │    ├─ PciIo.Attributes(Supported/Enable 0x8700)
  │    ├─ PciIo.Mem.Read CAP
  │    ├─ NvmeSetCcAndWaitReady (0xCC4) -> PciIo.Mem.Write(CC) + PciIo.PollMem(CSTS.RDY)
  │    ├─ PciIo.Mem.Write(AQA/ASQ/ACQ)
  │    ├─ NvmeSetCcAndWaitReady (0xCC4) enable
  │    ├─ NvmeSubmitCommandSync (0x1258) Identify Controller
  │    ├─ NvmeSubmitCommandSync (0x1258) Create I/O CQ
  │    └─ NvmeSubmitCommandSync (0x1258) Create I/O SQ
  ├─ BS.InstallMultipleProtocolInterfaces(controller, privateGuid, CTRL)
  └─ for nsid 1..NN:
       ├─ allocate DEV (0xBE4)
       ├─ NvmeSubmitCommandSync (0x1258) Identify Namespace
       ├─ fill Media/BlockIo/DiskInfo
       ├─ construct DevicePath (CopyMem thunk 0xBC0)
       ├─ BS.LocateDevicePath (duplication check)
       ├─ BS.InstallMultipleProtocolInterfaces(child, DevicePath/BlockIo/DiskInfo)
       └─ BS.OpenProtocol(controller, PciIo, BY_CHILD_CONTROLLER)

DriverBinding.Stop (0x900)
  ├─ no children: Open privateGuid -> Uninstall -> PciIo Unmap/FreeBuffer -> FreePool -> Close PciIo/DevicePath
  └─ children: per child Open BlockIo(GET_PROTOCOL) -> Close PciIo(child) -> Uninstall 3 protocols
                -> on failure reopen PciIo(BY_CHILD) -> on success Free DevicePath + Free DEV

BlockIo.ReadBlocks (0x1200) / WriteBlocks (0x1220)
  └─ NvmeBlockIoReadWrite (0x1048)
       ├─ RaiseTPL(TPL_CALLBACK)
       ├─ loop chunks: NvmeSubmitCommandSync (0x1258)  [opcode 2/1, queue 1]
       └─ RestoreTPL

BlockIo.Reset (0xFDC)
  ├─ RaiseTPL / RestoreTPL
  └─ NvmeControllerInit (0xD4C)

BlockIo.FlushBlocks (0x1240)
  └─ return This ? EFI_SUCCESS : EFI_INVALID_PARAMETER

NvmeSubmitCommandSync (0x1258)
  ├─ SetMem SQE (0xBD0)
  ├─ optional PciIo->Map(data)
  ├─ optional PciIo->AllocateBuffer/Map(PRP list)
  ├─ PciIo->Mem.Write(SQ doorbell) via 0xC98
  ├─ BS.CreateEvent(EVT_TIMER) + SetTimer(5s)
  ├─ poll CQE phase + BS.CheckEvent; timeout -> NvmeControllerInit (0xD4C)
  ├─ check SCT/SC; toggle CqHead/Pt; PciIo->Mem.Write(CQ doorbell)
  └─ Unmap data/PRP list; FreeBuffer PRP list; CloseEvent
```

### 10.3 全部错误码常量（解码自代码立即数）

| 原始 64-bit 值 | UEFI 名称 | 出现场景 |
|---|---|---|
| `0x8000000000000002` | `EFI_INVALID_PARAMETER` | `sub_1048`/`sub_FDC` This/Buffer null；LBA 越界/对齐；`sub_1240` This null |
| `0x8000000000000003` | `EFI_UNSUPPORTED` | Supported class 不符/无效 RemainingDevicePath；`sub_C8C` WhichIde |
| `0x8000000000000004` | `EFI_BAD_BUFFER_SIZE` | `BufferSize % BlockSize != 0` |
| `0x8000000000000005` | `EFI_BUFFER_TOO_SMALL` | DiskInfo Identify `*Size < 4096` |
| `0x8000000000000007` | `EFI_DEVICE_ERROR` | controller init 失败；BlockIo I/O 失败；Stop 部分 child 失败 |
| `0x8000000000000009` | `EFI_OUT_OF_RESOURCES` | `sub_BE4(136)` 失败；Map 返回长度不等于 0x4000 |
| `0x800000000000000D` | `EFI_MEDIA_CHANGED` | BlockIo `MediaId != 0` |
| `0x800000000000000E` | `EFI_NOT_FOUND` | DiskInfo Inquiry / SenseData |
| `0x8000000000000014` | `EFI_ALREADY_STARTED` | Supported/Start 中 OpenProtocol 的复用判断 |

---

## 11. 关键伪代码/汇编摘录（教学重点）

### 11.1 入口点（`0xB54`）

```c
// SystemTable->BootServices 位于 EFI_SYSTEM_TABLE + 0x60
rax = SystemTable->BootServices;
// DriverBinding 结构在 0x16F8（文件初值全 0，运行期写入）
*(void **)0x16F8 = sub_1E0;    // Supported
*(void **)0x1700 = sub_33C;    // Start
*(void **)0x1708 = sub_900;    // Stop
*(u32 *)0x1710   = 0x10;       // Version
*(void **)0x1718 = ImageHandle;
*(void **)0x1720 = ImageHandle;
*(void **)0x1728 = BootServices;
return BootServices->InstallMultipleProtocolInterfaces(
           (EFI_HANDLE *)0x1720,              // &DriverBindingHandle
           (EFI_GUID *)0x1B0,                 // gEfiDriverBindingProtocolGuid
           (void *)0x16F8,                    // &DriverBinding
           NULL);
// 寄存器参数：rcx=&0x1720, rdx=&GUID@0x1B0, r8=&DriverBinding@0x16F8, r9=0
```

### 11.2 Controller 初始化常数解码

| 表达式 | 值 | 解码 |
|---|---|---|
| `CC = 0x460001` | `0x00460001` | `EN=1`, `CSS=0`(NVM), `MPS=0`(4KB), `AMS=0`, `SHN=0`, `IOSQES=6` (64B SQE), `IOCQES=4` (16B CQE) |
| `AQA = 0x10001` | `0x00010001` | `ASQS=1`, `ACQS=1` → Admin SQ/CQ 各 **2 entries** |
| Create CQ `CDW10=0x00010001` | | `QID=1`, `QSIZE=1` → I/O CQ **2 entries** |
| Create CQ `CDW11=0x1` | | `PC=1`（Physically Contiguous） |
| Create SQ `CDW10=0x00010001` | | `QID=1`, `QSIZE=1` → I/O SQ **2 entries** |
| Create SQ `CDW11=0x00010001` | | `CQID=1` (bits 31:16), `PC=1` (bit0) |
| Identify Controller `CDW10=1` | | `CNS=1` (Identify Controller) |
| Identify Namespace `CDW10=0` | | `CNS=0` (Identify Namespace) |
| PCI attribute mask `0x8700` | | `IO(0x100) \| MEMORY(0x200) \| BUS_MASTER(0x400) \| DUAL_ADDRESS_CYCLE(0x8000)` |
| CAP CSS check `(CAP_hi & 0x1E0)==0x20` | | 要求 CAP[37:40] = `0b0001`（CAP.CSS.NVM 位为 1，且低位其他 command set 位为 0） |
| `0x4C4B40` | 5,000,000 | 100ns 单位 → 0.5s（TO=0 时 ×1，否则 ×CAP.TO） |
| `0x2FAF080` | 50,000,000 | 100ns 单位 → 5s 命令超时 |
| `0x101703` | bytes `03 17 10 00` | DevicePath Type=3 (Messaging), SubType=0x17 (NVMe namespace), Length=16 |
| `0x4FF7F` | bytes `7f ff 04 00` | End DevicePath Node (Type=0x7F, SubType=0xFF, Length=4) |

### 11.3 SQE / CQE 关键字段示意

SQE（64B，`sub_1258` 写入）：

```text
Byte 0:       Opcode (req->Opcode)
Bytes 2..3:   CID (16-bit, per-queue counter)
Bytes 4..7:   NSID
Bytes 0x18..1F: PRP1
Bytes 0x20..27: PRP2 / PRP List 地址
Bytes 0x28..2B: CDW10
Bytes 0x2C..2F: CDW11
Bytes 0x30..33: CDW12
其余为 0（PSDT=0，使用 PRP）
```

CQE（16B，`sub_1258` 读取）：

```text
Offset 0x0E..0x0F: Status word
    bit 0      Phase Tag (P) —— 与 ctrl->Pt[q] 比较
    bits 1..8  Status Code (SC)      —— & 0x1FE 必须为 0
    bits 9..11 Status Code Type (SCT) —— & 0xE00 必须为 0
Offset 0x08..0x0B: DW2 (SQHD | SQID) —— 本驱动未使用
Offset 0x0C..0x0D: CID（本驱动未解析匹配；因为严格同步单命令）
```

### 11.4 BlockIo 读写请求构造（示例：512 字节块、写 2 blocks）

```c
// Submit 1 chunk:
req.Buffer = UserBuffer;
req.Length = 2 * 512;          // = 1024
req.Nsid   = DEV->NamespaceId;
req.Cdw10  = (UINT32)Lba;      // SLBA[31:0]
req.Cdw11  = (UINT32)(Lba>>32);// SLBA[63:32]
req.Cdw12  = (2 - 1) | (1<<30); // NLB=1 (2 blocks), FUA=1 (write)
req.QueueId = 1;               // I/O SQ #1
req.Opcode  = 0x01;            // NVMe Write
// sub_1258: 填 SQE，Map buffer 为 BusMasterRead(0)，映射 PRP，敲门铃，轮询 CQE
```

读同理，`Opcode=0x02`, `Cdw12 = (blocks-1)`（无 FUA），Map 方向 `BusMasterWrite(1)`。

---

## 12. 可能的问题、限制与逆向不确定性

### 12.1 行为上的注意点/缺陷（按代码实际行为列出，不代表一定会在实际硬件触发）

1. **无 metadata 支持且不校验**：不检查 `Identify Namespace.LbaFormat[idx].Ms`，如果 namespace 带 metadata（DPS/MS != 0），BlockIo 仍按 `LBADS` 搬运纯数据，PRP 没有 metadata 指针，会导致数据解析/布局错误。
2. **Identify Namespace 失败中止整个枚举**：循环中 `sub_1258` 失败会 `FreePool(DEV)` 并直接 `return EFI_SUCCESS`（不再检查后续 nsid）。如果 NSID 1 是无效/不活跃 namespace（NCAP=0 会正常跳过，但 Identify 命令返回错误则中止），后面有效 namespace 都不会被发现。
3. **只按 NSID 1..NN 线性扫描**：依赖 Identify Controller 的 `NN` 字段；如果固件/设备 `NN=0` 或最大 ID 大于 NN（稀疏 namespace），会漏掉 namespace；也没有使用 Identify Namespace List（CNS=2）或 Active NSID 列表。
4. **RemainingDevicePath 只读取 NamespaceId，忽略 UUID**：type 3/0x17/len16 node 中若 NamespaceId=0（按规范可能用 UUID 寻址），Start 直接返回成功不创建 child；上游可能支持通过 UUID 匹配。
5. **Start 的 ALREADY_STARTED 分支不保留父 DevicePath**：`CTRL` 里没有 `ParentDevicePath` 字段；若设备再次 Start 时 DevicePath 打开返回 ALREADY_STARTED，新建 child 的 path 只有 NVMe node + End node，缺父路径。
6. **PciIo OpenProtocol 失败时未关闭 DevicePath**：Start 中若 PciIo 打开失败（非 ALREADY_STARTED）直接 return，之前成功打开的 DevicePath BY_DRIVER 未 CloseProtocol，存在协议引用泄漏（与旧版上游一致）。
7. **Stop 不禁用 controller / 不删除 I/O 队列**：释放 DMA buffer 后 controller 可能仍处于 CC.EN=1 状态，设备可能继续对已释放内存做 DMA（若此时还有未完成命令或设备的队列状态仍活跃），存在潜在风险。
8. **命令超时后的重初始化可能递归**：`sub_1258` 超时 → `sub_D4C` → 内部再调用 `sub_1258` 发 Identify/Create Queue；若设备永远不响应，会层层递归/重复等待 5 秒，且可能栈增长。
9. **CQE 不校验 CID/SQHD**：因为严格同步、一次只发一条命令，每次都检查当前 head 的 CQE；没有检查 CQ 是否属于当前队列或 CID 是否匹配；如果设备返回乱序/残留 CQE 可能误判。
10. **BlockIo FlushBlocks 为空**：完全依赖每条写命令的 FUA=1（CDW12 bit30）。如果设备不遵守 FUA 或固件缓存行为异常，缺少显式 Flush 可能影响掉电一致性。不过上游 EDK2 写路径也使用 FUA，Small 在此基础上进一步把 Flush 省掉。
11. **无 PCI 属性恢复**：`sub_D4C` 将 `Supported & 0x8700` 对应的 IO/MEM/BusMaster/DAC 使能后，Stop 不恢复原 PCI command/attribute 状态。
12. **无 CAP.MPSMIN / CAP.MQES 兼容性检查**：`CC.MPS=0` 假设 4KB page；队列固定 2 entries。
13. **`sub_1048` 中 NLB 截断**：`movzx edx, ax` 只保留低 16 位；如果计算出的 `MaxBlocks > 65536` 或调用者传超大 BlockSize，CDW12.NLB 会被截断。
14. **DiskInfoIdentify 未判空指针**：若 `IdentifyDataSize == NULL` 会解引用崩溃。
15. **Reset 不更新 namespace/media 数据**：`sub_FDC` 只重建 controller 队列与 Identify Controller（取 MDTS/NN），`DEV` 中的 `NamespaceData`/Media 缓存不变；如果 reset 后 namespace 容量变化，BlockIo 仍用旧值。

### 12.2 不确定性与限制

- 无法从 PE 中恢复原始 C 文件名/编译选项/符号；推断编译器风格为 MSVC x64 或 clang-cl 优化代码（大量 `mov [rsp+8], rbx` 保存模式、无 stack cookie、无 unwind 表）。无法确定具体工具链和 `/O1` vs `/Os`。
- 私有 GUID `40cb850d-2033-4636-ba14-66790571757e` 在 UEFI 标准/EDK2 上游/常见 GUID 数据库中未检索到；从代码用法看它是 controller 私有数据协议，最可能是自定义 INF 的 `FILE_GUID`（旧 EDK2 的 `gEfiCallerIdGuid` 用法）。
- 具体对应哪个 EDK2 SVN revision 无法精确确定：功能与 2015-04-10 前后版本高度一致，但 PRP List 余数/511 修正与后续版本一致，可能是社区基于旧版结构 + 新 PRP 算法的手工精简/重写，或使用裁剪 patch 的自定义分支。
- 未执行动态仿真/实机测试；所有结论基于静态反编译、汇编阅读与上游源码对照。

---

## 13. 附：快速对照表（UEFI NVMe 学习要点）

| 概念 | 本驱动中的体现 | 教学说明 |
|---|---|---|
| UEFI Driver Model | 入口装 `EFI_DRIVER_BINDING_PROTOCOL`；`Supported` 看 PCI class；`Start` 打开 PciIo 建 child；`Stop` 反向清理 | 一个 UEFI 存储驱动最骨架的模型；无 ComponentName2 时固件 UI 不显示驱动名（仅 FFS UI 名） |
| PCI I/O 抽象 | 不映射 BAR 虚拟地址，使用 `PciIo->Pci.Read` 读 class、`Mem.Read/Write` 访问 BAR0、`PollMem` 轮询 CSTS、`AllocateBuffer/Map` 做 DMA | UEFI 驱动不需要自己管理 PCI 配置空间/BAR 页表，PciIo 提供全部抽象 |
| NVMe Controller Bring-up | Disable(CC=0,RDY=0) → AQA/ASQ/ACQ → Enable(CC=0x460001,RDY=1) → Identify Controller → Create I/O CQ/SQ | 与 NVMe 规范一致的最小初始化序列；Small 省略 MPS/MQES 校验、Shutdown Notification |
| Admin Queue | 2 entries，仅用于 Identify Controller/Identify Namespace/Create I/O CQ/SQ | 队列深度 1-based QSIZE=1 表示 2 个 entry；tail/head 用 XOR 1 |
| I/O Queue | 1 对（QID=1），2 entries，BlockIo Read/Write 独占 | 无异步队列、无多队列、无中断；全部轮询完成 |
| SQE/CQE 与阶段位 | 64B SQE、16B CQE；CQE phase bit 翻转，软件 `Pt[q]` 期望值比对 | 环形队列的核心机制；Small 以 2-entry 最小化实现 |
| PRP/DMA | PciIo->Map 得 DMA 地址；>2 页构造 PRP List 页链（511 数据指针 + 1 链指针） | NVMe 不使用 scatter-gather 列表，需精确 PRP 构造；本驱动完整实现 |
| 超时机制 | 每条命令 CreateEvent(EVT_TIMER)+SetTimer(5s)+CheckEvent 轮询 | 阻塞式驱动最简单的超时实现；睡眠/效率差但代码小 |
| BlockIo 语义 | Media 描述块大小/最后 LBA/对齐；Read/Write 校验 MediaId/边界/对齐，按 MDTS 分块；FUA 写；Flush stub | 上层文件系统依赖的抽象；Small 只支持同步 BlockIo 1.x |
| DiskInfo | 提供 NVMe Interface GUID 与 Identify Namespace 原始 4096B 数据 | 供上层查询 namespace 识别信息；Inquiry/Sense 等非 NVMe 接口返回错误 |
| 精简代价 | 无 PassThru/BlockIo2/ComponentName2/异步/metadata/多队列/Shutdown/Unload/错误码细分 | 换来 5,952 字节且无重定位、无字符串的极小镜像，适合空间受限固件替换场景 |

---

*报告完。*
