# NvmExpressDxe_5.efi 逆向分析教学笔记

> 分析对象：`target\nvme-re\pe\NvmExpressDxe_5.efi`
> 对应 FFS：`tools/nvmexpressdxe/NvmExpressDxe_5.ffs`（FFS FILE_GUID 为 `5BE3BDF4-53CF-46A3-A6A9-73C34A6E5EE3`）
> 文件格式：PE32+ / x86-64 UEFI Boot Services Driver
> 地址约定：下文所有地址均为 **ImageBase = 0 时的 RVA/VA 数值**；即 IDA 中看到的地址就是文件内 RVA。
> 阅读提示：伪代码为了可读性做过变量重命名与简化，关键常量、偏移和函数地址均按二进制实际内容注明。

---

## 0. 摘要：这个驱动到底做了什么

`NvmExpressDxe_5.efi` 是一个体积只有 17.5 KB 的 EDK2 风格 UEFI NVMe 驱动。它的职责链条非常经典：

```text
PCI Bus Driver 发现 NVMe 控制器（PCI Class 01/08/02）
        |
        v
DriverBinding.Supported()  检查剩余 DevicePath + PCI ClassCode
        |
        v
DriverBinding.Start()
  1. Open DevicePath / PciIo (BY_DRIVER)
  2. 分配 6 页 DMA 公共缓冲区（Admin SQ/CQ + 两个 I/O SQ/CQ）
  3. NvmeControllerInit()
       - PciIo 属性配置（IO|MEM|BUS_MASTER|DAC）
       - CAP.CSS 检查
       - 关闭控制器（CC.EN=0，轮询 CSTS.RDY=0）
       - 配置 AQA/ASQ/ACQ
       - 打开控制器（CC = 0x00460001，轮询 CSTS.RDY=1）
       - Admin Identify Controller
       - 创建两个 I/O CQ 和两个 I/O SQ
  4. 创建 1ms 周期定时器，驱动异步完成处理
  5. InstallMultipleProtocolInterfaces(PassThru)
  6. 枚举 namespace（Identify Namespace）
       - 为每个有效 namespace 创建 child handle
       - child 上安装 DevicePath、BlockIo、BlockIo2、DiskInfo
       - 若 Identify Controller 的 OACS bit0=1，再安装 StorageSecurity
  7. 注册 ResetNotification 回调，关机/复位前发送 NVMe Shutdown
        |
        v
UEFI 存储栈通过 BlockIo/BlockIo2 读写磁盘
        |
        v
BlockIo 核心 -> PassThru -> NVMe SQE -> 门铃 -> 轮询/异步定时器处理 CQE
```

一句话总结：**这个驱动不做中断，不做 SGL，不做 vendor 白名单；它用 3 个轮询队列（Admin、同步 I/O、异步 I/O）和 1ms 定时器实现了 UEFI BlockIo/BlockIo2、NVM Express PassThru、DiskInfo、StorageSecurity 与 ResetNotification。**

---

## 1. 概览：PE、段、字符串与 GUID

### 1.1 文件基本信息

| 项目 | 值 |
|---|---|
| 文件路径 | `target\nvme-re\pe\NvmExpressDxe_5.efi` |
| 文件大小 | 0x4600 = 17920 字节 |
| MD5 | `b7eca97a75607d9f969e6da591344e45` |
| SHA-256 | `55eb838a1f15da509e7e8f2ea8a8853b3c41dcc527efbc2969e6fb99b8de2fdc` |
| 架构 | PE32+，Machine = 0x8664（AMD64） |
| 子系统 | 11 = `EFI_BOOT_SERVICE_DRIVER` |
| 入口点 | 0x300（`_ModuleEntryPoint`） |
| 函数数量 | 38 个实质函数（IDA 自动分析只识别了 4 个，原因见 5.1） |
| 导入表 | 无（PE 没有 IAT；UEFI 服务全部通过 `gBS` 指针调用） |

### 1.2 PE 头细节

| 字段 | 值 | 说明 |
|---|---|---|
| DOS Header | `MZ`，`e_lfanew = 0x40` | 标准 DOS/PE 头 |
| PE Signature | `PE\0\0` | 位于 0x40 |
| NumberOfSections | 3 | `.text`、`.data`、`.reloc` |
| TimeDateStamp | 0 | 没有时间戳，UEFI 固件构建常见 |
| Characteristics | 0x2022 | `DLL | LARGE_ADDRESS_AWARE | EXECUTABLE_IMAGE` |
| OptionalHeader Magic | 0x20B | PE32+ |
| AddressOfEntryPoint | 0x300 | `_ModuleEntryPoint` |
| BaseOfCode | 0x1C0 | 代码段起始 |
| ImageBase | 0 | EFI 镜像常用基址，运行时重定位 |
| SectionAlignment / FileAlignment | 0x20 / 0x20 | UEFI PE 常见紧凑对齐 |
| SizeOfImage | 0x4600 | 与文件大小相同 |
| SizeOfHeaders | 0x1C0 | 头正好到 `.text` 起点 |
| CheckSum | 0 | 未填写 |
| Subsystem | 11 | `EFI_BOOT_SERVICE_DRIVER` |
| DllCharacteristics | 0 | 无 |
| NumberOfRvaAndSizes | 16 | 只有下方一个有效目录 |
| DataDirectory[5] | RVA 0x45C0，Size 0x2C | `IMAGE_DIRECTORY_ENTRY_BASERELOC` |

说明：镜像没有 `IMPORT`、`EXPORT`、`DEBUG`、`CERTIFICATE` 等目录。UEFI 驱动不通过 Windows 导入表调用系统服务，而是由固件把 `EFI_BOOT_SERVICES *` 指针放在 `SystemTable->BootServices` 中传入入口点，驱动自己把 `gBS` 指针保存到 `.data` 全局变量（0x45B0）再间接调用。

### 1.3 Section 表

| 名称 | VirtualAddress | VirtualSize | PointerToRawData | SizeOfRawData | Characteristics |
|---|---:|---:|---:|---:|---|
| `.text` | 0x1C0 | 0x41B3 | 0x1C0 | 0x41C0 | 0x68000020（代码/可执行/可读等） |
| `.data` | 0x4380 | 0x240 | 0x4380 | 0x240 | 0xC8000040（已初始化数据/可读/可写等） |
| `.reloc` | 0x45C0 | 0x2C | 0x45C0 | 0x40 | 0x42000040（重定位/可读等） |

IDA 额外识别出的 `GAP`（0x4600–0x5000）不在文件里，只是 IDA 为地址对齐补出的空段，不属于实际镜像内容。

### 1.4 重定位表

`.reloc` 只有一个块，页 RVA = 0x4000，共 17 个 `IMAGE_REL_BASED_DIR64` 重定位，目标地址为：

```text
0x4440, 0x4448, 0x4450,
0x4480, 0x4488, 0x4490, 0x4498,
0x44A0, 0x44A8, 0x44B0,
0x44B8, 0x44C0, 0x44C8,
0x44D0, 0x44D8,
0x44F0, 0x44F8
```

它们全部落在 `.data` 的协议虚表和 Unicode 字符串表指针上，的原因很直接：PE 里这些 qword 是**绝对虚拟地址**（例如 `0x0000000000000714`），镜像被固件加载到任意地址时必须重定位；代码部分使用 RIP-relative 寻址，不需要在代码段里放绝对地址重定位。

### 1.5 字符串与“内嵌常量字符串”

IDA 的字符串缓存只找到 7 个，因为这个驱动本来就没有多少可读字符串。手工扫描 `.data` 后，真正有意义的字符串只有下面这些：

| 地址 | 编码 | 内容 | 用途 |
|---|---|---|---|
| 0x4510 | ASCII | `"eng"` | `gNvmExpressComponentName.SupportedLanguages`（旧 ComponentName 协议，ISO 639-2） |
| 0x4514 | ASCII | `"en"` | `gNvmExpressComponentName2.SupportedLanguages`（ComponentName2，RFC 4646） |
| 0x4518 | ASCII | `"eng;en"` | 两个 Unicode 名称表中的 Language 字段，`LookupUnicodeString2` 会按 `;` 拆分匹配 |
| 0x4520 | UTF-16LE | `L"NVM Express Driver"` | 驱动名（Driver Name） |
| 0x4548 | UTF-16LE | `L"NVM Express Controller"` | 控制器默认名（Controller Name） |

除此之外，还有几个被当作 **32 位签名常量** 嵌入指令立即数、因此不会出现在字符串表里的标记：

| 立即数/地址 | 字节序列 | ASCII | 用途 |
|---|---|---|---|
| 0x454D564E | `4E 56 4D 45` | `NVME` | `NVME_CONTROLLER_PRIVATE_DATA.Signature` |
| 0x44535358 | `58 53 53 44` | `XSSD` | `NVME_DEVICE_PRIVATE_DATA.Signature` |
| 0x5232424E | `4E 42 32 52` | `NB2R` | `NVME_BLKIO2_REQUEST.Signature` |
| 0x5332424E | `4E 42 32 53` | `NB2S` | `NVME_BLKIO2_SUBTASK.Signature` |
| 0x5241504E | `4E 50 41 52` | `NPAR` | `NVME_PASS_THRU_ASYNC_REQ.Signature` |
| 0x00101703 | `03 17 10 00` | — | NVMe Namespace DevicePath Node 头：Type=3、SubType=0x17、Length=16 |

其中 `0x00101703` 按 UEFI Device Path 节点格式拆开是：

```text
byte 0: Type    = 0x03 = MESSAGING_DEVICE_PATH
byte 1: SubType = 0x17 = 23 = MSG_NVME_NAMESPACE_DP
byte 2..3: Length = 0x0010 = 16
```

注意：`0x03` 是 **Messaging Device Path**，不是 Media Device Path。NVMe namespace 节点是 16 字节：头 4 字节 + NamespaceId 4 字节 + EUI64 8 字节。

### 1.6 GUID 常量表（按二进制字节解码，不是猜测）

GUID 在 PE 中的存储格式为：Data1/Data2/Data3 小端，Data4 8 字节原顺序。比如 0x4380 的字节 `A1 31 1B 5B 62 95 D2 11 8E 3F ...` 解码为 `5B1B31A1-9562-11D2-8E3F-...`。

| 地址 | 标准 GUID 字符串 | 协议/常量身份 | 使用位置 |
|---|---|---|---|
| 0x4380 | `5B1B31A1-9562-11D2-8E3F-00A0C969723B` | `EFI_LOADED_IMAGE_PROTOCOL_GUID` | 入口点 `HandleProtocol` 获取 `LoadedImage`，并改写 `LoadedImage->Unload` |
| 0x4390 | `D432A67F-14DC-484B-B3BB-3F0291849327` | `EFI_DISK_INFO_PROTOCOL_GUID` | 子设备安装 DiskInfo |
| 0x43A0 | `6A7A5CFF-E8D9-4F70-BADA-75AB3025CE14` | `EFI_COMPONENT_NAME2_PROTOCOL_GUID` | 入口点未安装；Unload/Stop 中作为可选清理对象检查 |
| 0x43B0 | `A77B2472-E282-4E9F-A245-C2C0E27BBCC1` | `EFI_BLOCK_IO2_PROTOCOL_GUID` | 子设备安装 BlockIo2 |
| 0x43C0 | `52C78312-8EDC-4233-98F2-1A1AA5E388A5` | `EFI_NVM_EXPRESS_PASS_THRU_PROTOCOL_GUID` | 控制器上安装；Unload/Stop/ResetNotification 用它找控制器 |
| 0x43D0 | `09576E91-6D3F-11D2-8E39-00A0C969723B` | `EFI_DEVICE_PATH_PROTOCOL_GUID` | Supported/Start/Stop 打开控制器和子设备的 DevicePath |
| 0x43E0 | `4CF5B200-68B8-4CA5-9EEC-B23E3F50029A` | `EFI_PCI_IO_PROTOCOL_GUID` | Supported/Start/Stop 打开 PCI I/O；ResetNotification 枚举已打开的 PciIo |
| 0x43F0 | `9DA34AE0-EAF9-4BBF-8EC3-FD60226C44BE` | `EFI_RESET_NOTIFICATION_PROTOCOL_GUID` | Start/Stop 查询并注册/反注册关机回调 |
| 0x4400 | `18A031AB-B443-4D1A-A5C0-0C09261E9F71` | `EFI_DRIVER_BINDING_PROTOCOL_GUID` | 入口点安装 DriverBinding；Unload 卸载 |
| 0x4410 | `C88B0B6D-0DFC-49A7-9CB4-49074B4C3A78` | `EFI_STORAGE_SECURITY_COMMAND_PROTOCOL_GUID` | OACS bit0 支持时安装到子设备；Stop 条件卸载 |
| 0x4420 | `107A772C-D5E1-11D4-9A46-0090273FC14D` | `EFI_COMPONENT_NAME_PROTOCOL_GUID` | 入口点安装旧 ComponentName；Unload 卸载 |
| 0x4430 | `964E5B21-6459-11D2-8E39-00A0C969723B` | `EFI_BLOCK_IO_PROTOCOL_GUID` | 子设备安装 BlockIo |
| 0x4470 | `3AB14680-5D3F-4A4D-BCDC-CC380018C7F7` | `EFI_DISK_INFO_NVME_INTERFACE_GUID`（接口 GUID，不是协议 GUID） | DiskInfo 结构内的 `InterfaceGuid` 字段 |

结论：这个二进制里出现的协议 GUID 与 NVMe 相关的有 `NvmExpressPassThru`、`BlockIo`、`BlockIo2`、`DiskInfo`、`StorageSecurity`、`ResetNotification`；没有 `MediaSanitize`、`DriverSupportedEfiVersion`、`SimpleFileSystem`、`ExitBootServices` 等 GUID。

### 1.7 `.data` 总体布局

| 地址 | 大小 | 内容 |
|---|---:|---|
| 0x4380–0x443F | 0xC0 | 12 个协议 GUID（见上表，0x4430 是最后一个） |
| 0x4440 | 0x30 | `EFI_DRIVER_BINDING_PROTOCOL gNvmExpressDriverBinding` |
| 0x4470 | 0x30 | `EFI_DISK_INFO_PROTOCOL` 模板（被复制到每个子设备） |
| 0x44A0 | 0x18 | `EFI_COMPONENT_NAME2_PROTOCOL gNvmExpressComponentName2`（**未安装**） |
| 0x44B8 | 0x18 | `EFI_COMPONENT_NAME_PROTOCOL gNvmExpressComponentName`（**已安装**） |
| 0x44D0 | 0x20 | 控制器默认名 Unicode 表：首项 + 全零终止项 |
| 0x44F0 | 0x20 | 驱动名 Unicode 表：首项 + 全零终止项 |
| 0x4510–0x4575 | — | 字符串区（`eng`、`en`、`eng;en`、两个 UTF-16 字符串） |
| 0x45A0 | 0x8 | `mNvmeControllerNumber`（UINTN，初值 0） |
| 0x45A8 | 0x8 | `gST`（EFI_SYSTEM_TABLE *，入口点写入；之后未见读取） |
| 0x45B0 | 0x8 | `gBS`（EFI_BOOT_SERVICES *，入口点写入；全局服务调用都走它） |
| 0x45B8 | 0x8 | `gImageHandle`（入口点写入；ResetNotification 匹配 AgentHandle 用） |

注意 `0x44D0` 和 `0x44F0` 的 Unicode 表每个条目是 **16 字节**（`CHAR8 *Language; CHAR16 *UnicodeString;`，没有链表 Next 指针；源码里用 `{NULL, NULL}` 作为终止项）：

```text
0x44D0: Language -> 0x4518 "eng;en"
0x44D8: UnicodeString -> 0x4548 L"NVM Express Controller"
0x44E0: 0, 0  (终止项)
0x44F0: Language -> 0x4518 "eng;en"
0x44F8: UnicodeString -> 0x4520 L"NVM Express Driver"
0x4500: 0, 0  (终止项)
```

---

## 2. 入口点与 UEFI Driver Model

### 2.1 UEFI 驱动模型回顾

UEFI Driver Model 中，一个设备驱动通常：

1. 在入口点向自己的 `ImageHandle` 安装 `EFI_DRIVER_BINDING_PROTOCOL`（以及可选的 ComponentName/ComponentName2、DriverSupportedEfiVersion）。
2. 固件调用 `DriverBinding.Supported(Controller, RemainingDevicePath)` 判断是否能管理某个控制器。
3. 决定 Start 后调用 `DriverBinding.Start(Controller, RemainingDevicePath)`，驱动打开控制器上的 `DevicePath`、`PciIo` 等协议并初始化硬件，然后通过 `InstallMultipleProtocolInterfaces` 在控制器句柄或子句柄上安装 BlockIo 等 I/O 抽象。
4. 卸载/停止时调用 `DriverBinding.Stop(...)`，最后通过 `LoadedImage->Unload` 卸载驱动本身。

### 2.2 入口点 `_ModuleEntryPoint`（0x300，长度 0x93）

实际反编译（简化命名）：

```c
EFI_STATUS _ModuleEntryPoint(EFI_HANDLE ImageHandle, EFI_SYSTEM_TABLE *SystemTable)
{
    EFI_BOOT_SERVICES *BootServices = SystemTable->BootServices;
    EFI_LOADED_IMAGE_PROTOCOL *LoadedImage;

    /* 0x30F / 0x320 / 0x327：保存 UEFI 服务表指针 */
    gST          = SystemTable;          /* .data:0x45A8 */
    gImageHandle = ImageHandle;          /* .data:0x45B8 */
    gBS          = BootServices;         /* .data:0x45B0 */

    gBS->HandleProtocol(ImageHandle, &gEfiLoadedImageProtocolGuid /* 0x4380 */, &LoadedImage);
    LoadedImage->Unload = NvmExpressUnload;  /* 0x1C0；EFI_LOADED_IMAGE_PROTOCOL.Unload 偏移 0x58 */

    gNvmExpressDriverBinding.ImageHandle         = ImageHandle; /* 0x4460 */
    gNvmExpressDriverBinding.DriverBindingHandle = ImageHandle; /* 0x4468 */

    return gBS->InstallMultipleProtocolInterfaces(
               &gNvmExpressDriverBinding.DriverBindingHandle,   /* &0x4468 */
               &gEfiDriverBindingProtocolGuid,  &gNvmExpressDriverBinding, /* 0x4440 */
               &gEfiComponentNameProtocolGuid,  &gNvmExpressComponentName,  /* 0x44B8 */
               NULL);
}
```

要点：

- 入口点相当于把 EDK2 的 `UefiDriverEntryPoint`、`UefiBootServicesTableLib` 构造器和 `EfiLibInstallDriverBindingComponentName2` 内联/合并在一起。`gST/gBS/gImageHandle` 这三个全局量就是 EDK2 常见库缓存的全局指针。
- `HandleProtocol(LoadedImage)` 的返回值没有检查（正常情况下固件一定提供 LoadedImage），直接写 `Unload` 字段。
- `gNvmExpressDriverBinding` 的 `Version` 字段为 0x10（at 0x4458）。
- 只安装了 `DriverBinding` 和旧的 `ComponentName`，**没有安装 `ComponentName2`**，也没有安装 `DriverSupportedEfiVersion`。
  - `.data` 中明明有 `gNvmExpressComponentName2`（0x44A0，GetDriverName/GetControllerName 与旧协议共用 0x2D7C/0x2DB0，SupportedLanguages="en"），但入口点没有任何代码引用它。
  - 这与 EDK2 `EfiLibInstallDriverBindingComponentName2` 在 FeaturePcd `PcdComponentName2Disable = TRUE` 时的分支一致：只安装旧 ComponentName。对系统的外部表现是：只对外暴露 `EFI_COMPONENT_NAME_PROTOCOL`，但内部仍使用 ComponentName2 的 "en" 语言表向子设备名称表里追加 "en" 条目。
  - 当前上游 `NvmExpressDxe` 还会安装 `EFI_DRIVER_SUPPORTED_EFI_VERSION_PROTOCOL`（`gNvmExpressDriverSupportedEfiVersion`）；这个二进制里既没有对应 GUID 也没有安装代码，说明其源码基线较早或做了裁剪。
- 入口点没有检查 `InstallMultipleProtocolInterfaces` 失败后的 `ASSERT`（release 构建下 ASSERT 被裁掉），直接返回状态。

### 2.3 驱动绑定协议中的三个入口（以及卸载）

| 函数 | 地址 | 长度 | 角色 |
|---|---:|---:|---|
| `Supported` | 0x714 | 0x159 | 判断 Controller 是否为 NVMe 控制器 |
| `Start` | 0x870 | 0xA1E | 初始化控制器、安装 PassThru、创建 namespace 子设备 |
| `Stop` | 0x1290 | 0x445 | 拆除子设备或整个控制器 |
| `Unload` | 0x1C0 | 0x13D | 通过 `LoadedImage->Unload` 调用，断开所有控制器并卸载协议 |

#### Supported（0x714）详细逻辑

```c
EFI_STATUS NvmExpressDriverBindingSupported(
    EFI_DRIVER_BINDING_PROTOCOL *This,
    EFI_HANDLE Controller,
    EFI_DEVICE_PATH_PROTOCOL *RemainingDevicePath)
{
    if (RemainingDevicePath != NULL && !IsDevicePathEnd(RemainingDevicePath)) {
        /* 必须是 Messaging DevicePath, SubType = 0x17 (MSG_NVME_NAMESPACE_DP), Length = 16 */
        if (RemainingDevicePath->Type != 3 ||
            RemainingDevicePath->SubType != 0x17 ||
            DevicePathNodeLength(RemainingDevicePath) != 16)
            return EFI_UNSUPPORTED;
    }

    /* 先打开 DevicePath，用于确认所有权/占用关系 */
    Status = gBS->OpenProtocol(Controller, &gEfiDevicePathProtocolGuid,
                               &ParentDevicePath, This->DriverBindingHandle,
                               Controller, EFI_OPEN_PROTOCOL_BY_DRIVER);
    if (Status == EFI_ALREADY_STARTED) return EFI_SUCCESS;  /* 已由本驱动开始 */
    if (EFI_ERROR(Status)) return Status;

    /* Supported 只看不使用 DevicePath，立即关闭 */
    gBS->CloseProtocol(Controller, &gEfiDevicePathProtocolGuid,
                       This->DriverBindingHandle, Controller);

    /* 再打开 PciIo */
    Status = gBS->OpenProtocol(Controller, &gEfiPciIoProtocolGuid,
                               &PciIo, This->DriverBindingHandle,
                               Controller, EFI_OPEN_PROTOCOL_BY_DRIVER);
    if (Status == EFI_ALREADY_STARTED) return EFI_SUCCESS;
    if (EFI_ERROR(Status)) return Status;

    /* 只读 PCI Configuration Space 的 offset 0x09 开始的 3 字节 ClassCode */
    Status = PciIo->Pci.Read(PciIo, EfiPciIoWidthUint8, 0x09, 3, ClassCode);
    if (!EFI_ERROR(Status)) {
        /* ClassCode[0] = Programming Interface (offset 0x09)
           ClassCode[1] = Sub Class           (offset 0x0A)
           ClassCode[2] = Base Class          (offset 0x0B) */
        if (ClassCode[0] != 0x02 ||   /* PCI_IF_NVMHCI */
            ClassCode[1] != 0x08 ||   /* PCI_CLASS_MASS_STORAGE_NVM */
            ClassCode[2] != 0x01)     /* PCI_CLASS_MASS_STORAGE */
            Status = EFI_UNSUPPORTED;
    }

    gBS->CloseProtocol(Controller, &gEfiPciIoProtocolGuid,
                       This->DriverBindingHandle, Controller);
    return Status;
}
```

教学要点：

- NVMe 控制器的 PCI 标识是 **Base Class 0x01 Mass Storage、Sub Class 0x08 NVM、ProgIF 0x02 NVMHCI**。二进制里比较的常量是 `0x0802`（低 16 位）和 byte2=1，正好对应这个组合。
- **没有 vendor ID / device ID 白名单，也没有任何型号 quirk**。任何符合 01/08/02 的 PCI 设备都会被绑定。
- `RemainingDevicePath` 如果非空且不是 End Node，必须正好是 16 字节的 NVMe namespace 节点；否则直接 `EFI_UNSUPPORTED`。这是为了让总线驱动支持按 namespace 单独 start 子设备。
- 如果 `OpenProtocol(DevicePath)` 或 `OpenProtocol(PciIo)` 返回 `EFI_ALREADY_STARTED`，直接返回 `EFI_SUCCESS`。这是 EDK2 的常见写法：已由同一驱动打开时不重复做类码检查。

### 2.4 入口点安装/使用的协议汇总

| 协议 | 谁产生/谁使用 | 安装/打开位置 | 属性/说明 |
|---|---|---|---|
| `EFI_LOADED_IMAGE_PROTOCOL` | 固件产生，驱动使用 | 入口点 `HandleProtocol`（0x4380） | 修改 `Unload` 回调为 0x1C0 |
| `EFI_DRIVER_BINDING_PROTOCOL` | 本驱动产生 | 入口点 `InstallMultipleProtocolInterfaces` 到 ImageHandle（GUID 0x4400，结构 0x4440） | Supported/Start/Stop 0x714/0x870/0x1290，Version 0x10 |
| `EFI_COMPONENT_NAME_PROTOCOL` | 本驱动产生 | 入口点安装到 ImageHandle（GUID 0x4420，结构 0x44B8） | 支持语言 `"eng"` |
| `EFI_COMPONENT_NAME2_PROTOCOL` | 本驱动结构存在但**未安装** | 结构 0x44A0，GUID 0x43A0 | 支持语言 `"en"`；`PcdComponentName2Disable` 效果 |
| `EFI_DEVICE_PATH_PROTOCOL` | 固件/父总线产生，驱动使用 | Supported/Start 打开控制器上的 BY_DRIVER（0x43D0） | 还用于子设备 DevicePath 安装与 `LocateDevicePath` |
| `EFI_PCI_IO_PROTOCOL` | 固件 PCI Bus Driver 产生，驱动使用 | Supported/Start 打开控制器上的 BY_DRIVER（0x43E0） | 寄存器访问、DMA 映射、PCI 配置空间读取 |
| `EFI_NVM_EXPRESS_PASS_THRU_PROTOCOL` | 本驱动产生 | Start 在控制器句柄上安装（GUID 0x43C0，结构 Private+0x48） | 同步/异步 NVMe 命令提交接口 |
| `EFI_BLOCK_IO_PROTOCOL` | 本驱动产生 | Start 在 namespace 子句柄上安装（GUID 0x4430，偏移 Device+0x70） | Revision 0x20001（REVISION2） |
| `EFI_BLOCK_IO2_PROTOCOL` | 本驱动产生 | Start 在 namespace 子句柄上安装（GUID 0x43B0，偏移 Device+0xA0） | 支持异步读写 token |
| `EFI_DISK_INFO_PROTOCOL` | 本驱动产生 | Start 在 namespace 子句柄上安装（GUID 0x4390，偏移 Device+0xC8） | InterfaceGuid=NVMe，Identify 返回 NamespaceData |
| `EFI_STORAGE_SECURITY_COMMAND_PROTOCOL` | 本驱动产生（条件） | 仅当 Identify Controller 的 `OACS & 1` 时安装（GUID 0x4410，偏移 Device+0xF8） | Security Send/Receive |
| `EFI_RESET_NOTIFICATION_PROTOCOL` | 平台产生，驱动使用 | Start 第一次成功时 `LocateProtocol` 并 `RegisterResetNotify(0x1ED8)` | 关机/复位前执行 NVMe Shutdown |

### 2.5 Stop（0x1290）概要

`Stop` 有两种调用形态：

```c
EFI_STATUS Stop(This, ControllerHandle, NumberOfChildren, ChildHandleBuffer)
```

#### 情况 A：`NumberOfChildren == 0` —— 停止整个控制器

1. 打开控制器上的 PassThru（GET_PROTOCOL），得到 `Private = Interface - 0x48`。
2. 等待两个异步链表为空：
   - `Private->AsyncPassThruQueue`（+0x128）
   - `Private->UnsubmittedSubtasks`（+0x138）
   - 做法是循环 `RaiseTPL(TPL_NOTIFY)` 检查 `IsListEmpty`，`RestoreTPL`，`gBS->Stall(100)` 微秒；两个表都空才继续。
3. 卸载控制器上的协议：`UninstallMultipleProtocolInterfaces(Controller, PassThruGuid, &Private->PassThru, NULL)`。
4. 释放私有资源：
   - `CloseEvent(Private->TimerEvent)`（+0x120）
   - `PciIo->Unmap(Private->Mapping)`（+0x118）
   - `PciIo->FreeBuffer(PciIo, 6, Private->Buffer)`（+0x78）
   - `FreePool(Private->ControllerData)`（+0x70）
   - `FreePool(Private)`
5. `CloseProtocol` 控制器上的 `PciIo`（GUID 0x43E0）和 `DevicePath`（GUID 0x43D0）。
6. `--mNvmeControllerNumber`（0x45A0）；如果变成 0，`LocateProtocol(ResetNotification)` 成功后调用 `UnregisterResetNotify(0x1ED8)`。

#### 情况 B：`NumberOfChildren > 0` —— 只停止指定子设备

遍历 `ChildHandleBuffer[0..NumberOfChildren-1]`，对每个 child：

1. `OpenProtocol(Child, BlockIoGuid, &BlockIo, DriverBindingHandle, Child, GET_PROTOCOL)` 拿到 `Device = BlockIo - 0x70`。
2. 等待 `Device->AsyncQueue`（Device+0x108）为空，同样用 `TPL_NOTIFY + Stall(100)` 循环。
3. `CloseProtocol(Controller, PassThruGuid, DriverBindingHandle, Child)` 解除父子打开关系。
4. `UninstallMultipleProtocolInterfaces(Child, DevicePathGuid, Device->DevicePath, BlockIoGuid, &Device->BlockIo, BlockIo2Guid, &Device->BlockIo2, DiskInfoGuid, &Device->DiskInfo, NULL)`。
5. 如果该 child 上存在 `StorageSecurity` 协议（`OpenProtocol`成功），再 `UninstallProtocolInterface(Child, StorageSecurityGuid, &Device->StorageSecurity)`。
6. `FreePool(Device->DevicePath)`（Device+0x20）。
7. 释放 `Device->ControllerNameTable`：遍历 Unicode string table 的每个 entry，先 `FreePool(Language)`，再 `FreePool(UnicodeString)`，最后 `FreePool(表头)`；这部分是 EDK2 的 `FreeUnicodeStringTable` 被内联。
8. `FreePool(Device)`。
9. 任意一个 child 失败则最终返回 `EFI_DEVICE_ERROR`；每个 child 成功返回 0。

### 2.6 Unload（0x1C0）概要

`Unload(ImageHandle)` 通过 `LoadedImage->Unload` 被调用：

1. `LocateHandleBuffer(ByProtocol, PassThruGuid /*0x43C0*/, NULL, &HandleCount, &HandleBuffer)` 找出所有安装了 NVM Express PassThru 协议的控制器句柄。
2. 对每个句柄调用 `DisconnectController(Handle, ImageHandle, NULL)`；一旦某个返回错误，提前返回（不会继续卸载 DriverBinding）。
3. `UninstallMultipleProtocolInterfaces(ImageHandle, DriverBindingGuid, &gNvmExpressDriverBinding, NULL)`。
4. 如果返回值成功：
   - `HandleProtocol(ImageHandle, ComponentNameGuid /*0x4420*/, &Interface)` 成功则 `UninstallProtocolInterface(ImageHandle, ComponentNameGuid, Interface)`。
   - 同样尝试 `ComponentName2Guid /*0x43A0*/`（实际上入口点没安装它，通常分支不会命中）。
5. `FreePool(HandleBuffer)`（如果分配过）。
6. 返回状态。

注意：`Unload` 没有调用 `Stop` 去显式卸载每个控制器，而是用 `DisconnectController` 让驱动模型触发 `Stop`；如果 `DisconnectController` 失败，`Unload` 会提前返回错误。

---

## 3. 核心流程与关键伪代码

### 3.1 `Start`（0x870，长度 0xA1E）总览

`Start` 是整个驱动最大的函数，内联了上游的 `EnumerateNvmeDevNamespace`、`DiscoverAllNamespaces` 等工作，流程大致分为 7 段：

```text
Start(This, ControllerHandle, RemainingDevicePath)
 ├─ A. 打开 DevicePath / PciIo，判断是否已经初始化过
 │    ├─ 若 PciIo 打开返回 ALREADY_STARTED：
 │    │     打开 PassThru(GET_PROTOCOL)，Private = PassThru - 0x48
 │    │     goto 枚举阶段（不重新初始化控制器）
 │    └─ 否则：分配 328 字节 NVME_CONTROLLER_PRIVATE_DATA 并清零
 ├─ B. 分配 6 页 DMA 公共缓冲区并 Map
 │    ├─ AllocateBuffer(AllocateAnyPages, EfiBootServicesData, 6)
 │    ├─ Map(CommonBuffer, 0x6000) -> BufferPciAddr、Mapping
 │    └─ 检查 MapLength == 0x6000
 ├─ C. 初始化 Private 中的字段和 PassThru 协议结构
 │    ├─ Signature="NVME"; ControllerHandle/ImageHandle/DriverBindingHandle/PciIo/DevicePath
 │    ├─ PassThruMode = { Attributes=0xF, IoAlign=8, NvmeVersion=0x10100 }
 │    ├─ PassThru = { Mode, PassThru=0x2F60, GetNextNamespace=0x3A34,
 │    │               BuildDevicePath=0x3B90, GetNamespace=0x3B30 }
 │    └─ 初始化 AsyncPassThruQueue(+0x128) 和 UnsubmittedSubtasks(+0x138)
 ├─ D. NvmeControllerInit(Private)（0x1788）
 ├─ E. 创建 1ms 周期定时器 ProcessAsyncTaskList(0x394)
 ├─ F. 安装 PassThru 协议到 ControllerHandle；注册 ResetNotification
 └─ G. 枚举 namespace，创建子设备（DevicePath+BlockIo+BlockIo2+DiskInfo[+StorageSecurity]）
```

#### A. 协议打开与“已经初始化”分支

```c
Status = gBS->OpenProtocol(ControllerHandle, &gEfiDevicePathProtocolGuid,
                           &ParentDevicePath, This->DriverBindingHandle,
                           ControllerHandle, EFI_OPEN_PROTOCOL_BY_DRIVER);
if (EFI_ERROR(Status) && Status != EFI_ALREADY_STARTED)
    return Status;   /* 注：此时若 DevicePath 已打开成功而后续失败，早期错误路径没有关闭 DevicePath */

Status = gBS->OpenProtocol(ControllerHandle, &gEfiPciIoProtocolGuid,
                           &PciIo, This->DriverBindingHandle,
                           ControllerHandle, EFI_OPEN_PROTOCOL_BY_DRIVER);
if (Status == EFI_ALREADY_STARTED) {
    /* 控制器已经被本驱动 Start 过一次（例如调用方传入 RemainingDevicePath 只 start 某个 namespace） */
    Status = gBS->OpenProtocol(ControllerHandle, &gEfiNvmExpressPassThruProtocolGuid,
                               &PassThru, This->DriverBindingHandle,
                               NULL, 0, EFI_OPEN_PROTOCOL_GET_PROTOCOL);
    if (EFI_ERROR(Status)) goto ErrorExit;
    Private = (NVME_CONTROLLER_PRIVATE_DATA *)((UINT8 *)PassThru - 0x48);
    goto EnumerateNamespaces;
}
if (EFI_ERROR(Status)) return Status;
```

`Private = PassThru - 0x48` 这一行直接体现了 `NVME_CONTROLLER_PRIVATE_DATA` 中 `PassThru` 字段的偏移是 **0x48**（0x70 十进制 72）。

#### B. 分配 6 页 DMA 缓冲区

```c
Private = AllocatePool(sizeof(NVME_CONTROLLER_PRIVATE_DATA));   /* 328 = 0x148 */
if (Private == NULL) { Status = EFI_OUT_OF_RESOURCES; goto ErrorExit; }
ZeroMem(Private, sizeof(*Private));

Status = PciIo->AllocateBuffer(PciIo,
                               AllocateAnyPages,           /* 0 */
                               EfiBootServicesData,        /* 4 */
                               6,                          /* 0x6000 bytes */
                               (VOID **)&Private->Buffer,
                               0);
if (EFI_ERROR(Status)) goto ErrorExit;

Bytes = 0x6000;
Status = PciIo->Map(PciIo,
                    EfiPciIoOperationBusMasterCommonBuffer, /* 2 */
                    Private->Buffer,
                    &Bytes,
                    &MappedAddr,
                    &Private->Mapping);
if (EFI_ERROR(Status) || Bytes != 0x6000) goto ErrorExit;
Private->BufferPciAddr = MappedAddr;
```

6 页缓冲区的用途是固定的（与上游一致）：

```text
Page 0 (offset 0x0000): Admin Submission Queue  (4KB)
Page 1 (offset 0x1000): Admin Completion Queue  (4KB)
Page 2 (offset 0x2000): I/O Submission Queue #1 (同步队列)
Page 3 (offset 0x3000): I/O Completion Queue #1
Page 4 (offset 0x4000): I/O Submission Queue #2 (异步队列)
Page 5 (offset 0x5000): I/O Completion Queue #2
```

`PciIo->AllocateBuffer` 保证缓冲区可用于共同缓冲区映射（CommonBuffer），`Map` 返回设备侧总线地址（`BufferPciAddr`）。后续寄存器和 PRP 使用的都是 `BufferPciAddr` 偏移。

#### C. Private 字段初始化

```c
Private->Signature          = 0x454D564E;  /* 'NVME' */
Private->ControllerHandle   = ControllerHandle;          /* +0x08 */
Private->ImageHandle        = This->DriverBindingHandle; /* +0x10 */
Private->DriverBindingHandle= This->DriverBindingHandle; /* +0x18 */
Private->PciIo              = PciIo;                     /* +0x20 */
Private->ParentDevicePath   = ParentDevicePath;          /* +0x30 */
Private->PassThru.Mode             = &Private->PassThruMode; /* +0x48 -> +0x38 */
Private->PassThru.PassThru         = NvmExpressPassThru;       /* +0x50 = 0x2F60 */
Private->PassThru.GetNextNamespace = NvmExpressGetNextNamespace; /* +0x58 = 0x3A34 */
Private->PassThru.BuildDevicePath  = NvmExpressBuildDevicePath;  /* +0x60 = 0x3B90 */
Private->PassThru.GetNamespace     = NvmExpressGetNamespace;     /* +0x68 = 0x3B30 */
InitializeListHead(&Private->AsyncPassThruQueue);  /* +0x128 */
InitializeListHead(&Private->UnsubmittedSubtasks); /* +0x138 */
```

`PassThruMode` 的实际值为：

| 字段 | 偏移（Private 内） | 值 |
|---|---:|---:|
| `Attributes` | 0x38 | 0x0000000F（PHYSICAL\|LOGICAL\|NONBLOCKIO\|CMD_SET_NVM） |
| `IoAlign` | 0x3C | 8 |
| `NvmeVersion` | 0x40 | 0x00010100（NVMe 1.1） |

#### D/E/F. 控制器初始化、定时器和协议安装

```c
Status = NvmeControllerInit(Private);   /* 0x1788 */
if (EFI_ERROR(Status)) goto ErrorExit;

Status = gBS->CreateEvent(EVT_TIMER | EVT_NOTIFY_SIGNAL,  /* 0x80000200 */
                          TPL_NOTIFY,                     /* 16 */
                          ProcessAsyncTaskList,           /* 0x394 */
                          Private,
                          &Private->TimerEvent);          /* +0x120 */
if (EFI_ERROR(Status)) goto ErrorExit;

gBS->SetTimer(Private->TimerEvent, TimerPeriodic, 10000); /* 10000 * 100ns = 1ms */

Status = gBS->InstallMultipleProtocolInterfaces(
             &ControllerHandle,
             &gEfiNvmExpressPassThruProtocolGuid, &Private->PassThru, /* 0x43C0 */
             NULL);
if (EFI_ERROR(Status)) goto ErrorExit;

if (++mNvmeControllerNumber == 1) {
    if (!EFI_ERROR(gBS->LocateProtocol(&gEfiResetNotificationProtocolGuid /*0x43F0*/,
                                       NULL, &ResetNotify))) {
        ResetNotify->RegisterResetNotify(ResetNotify, NvmeShutdownAllControllers /*0x1ED8*/);
    }
}
```

注意：

- `CreateEvent` 的回调是 `ProcessAsyncTaskList`（0x394），属性为 `EVT_TIMER | EVT_NOTIFY_SIGNAL`，notify TPL 为 `TPL_NOTIFY`。每 1ms 触发一次，用于推进 BlockIo2 异步任务和异步 PassThru 的完成队列。
- `mNvmeControllerNumber` 是全局计数（0x45A0），只有从 0 变 1 时注册 ResetNotification，从 1 变 0 时反注册。说明该驱动认为一个平台只需要一个全局关机回调，回调内部再遍历所有由本驱动管理的控制器。

#### G. Namespace 枚举与子设备创建

枚举入口分为两条路径：

```c
if (RemainingDevicePath == NULL) {
    UINT32 NamespaceId = 0xFFFFFFFF;
    while (!EFI_ERROR(NvmExpressGetNextNamespace(&Private->PassThru, &NamespaceId))) {
        /* 对 NamespaceId 调用 NvmeIdentifyNamespace 并创建子设备 */
    }
    return EFI_SUCCESS;
} else {
    if (IsDevicePathEnd(RemainingDevicePath))
        return EFI_SUCCESS;   /* 只要求 End Node，不创建子设备 */
    Status = NvmExpressGetNamespace(&Private->PassThru, RemainingDevicePath, &NamespaceId);
    if (EFI_ERROR(Status)) return EFI_SUCCESS;
    /* 只创建这一个 namespace 的子设备 */
}
```

每个 namespace 的处理：

1. 分配 4096 字节 `NamespaceData`（`NVME_ADMIN_NAMESPACE_DATA`），清零。
2. 调用内部函数 `NvmeIdentifyNamespace(Private, NamespaceId, NamespaceData)`（0x16D8）：
   - 构造 56 字节 `EFI_NVM_EXPRESS_PASS_THRU_COMMAND_PACKET`
   - `NvmeCmd->Cdw0.Opcode = 0x06`（Identify）
   - `Nsid = NamespaceId`
   - `Cdw10 = 0`（CNS=0，Identify Namespace）
   - `Flags = CDW10_VALID`（0x04）
   - `TransferLength = 0x1000`
   - `CommandTimeout = 50,000,000`（5s）
   - `QueueType = NVME_ADMIN_QUEUE`（0）
   - 通过 `Private->PassThru.PassThru(..., NULL)` 同步执行
3. 若 Identify 失败：释放临时缓冲区并跳过该 NSID（继续下一个）。
4. 检查 `NamespaceData->Ncap`（偏移 8）：如果为 0（namespace 没有容量/非活动），状态置为 `EFI_DEVICE_ERROR`，同样跳过该 NSID。
5. 分配 4552 字节（0x11C8）`NVME_DEVICE_PRIVATE_DATA` 并清零，填充字段（详见第 4 节）：
   - `Signature = 'XSSD'`
   - `DeviceHandle = 0`
   - `ControllerHandle = Private->ControllerHandle`
   - `DriverBindingHandle = Private->DriverBindingHandle`
   - `Controller = Private`（+0x11C0）
   - `NamespaceId = NamespaceId`（+0x30）
   - `NamespaceUuid = *(UINT64 *)(NamespaceData + 0x78)`（EUI64）
   - 构造 `EFI_BLOCK_IO_MEDIA Media`：
     - `MediaId = 0`
     - `MediaPresent = TRUE`（在 +0x44 写入 DWORD 0x00000100：RemovableMedia=0, MediaPresent=1, LogicalPartition=0, ReadOnly=0）
     - `WriteCaching = FALSE`
     - `BlockSize = 1 << Lbads`，其中 `Lbads` 来自 `LBAF[FLBAS & 0xF]`
     - `IoAlign = Private->PassThruMode.IoAlign = 8`
     - `LastBlock = NSZE - 1`
     - `LowestAlignedLba = 1`
     - `LogicalBlocksPerPhysicalBlock = 1`
   - 填充 `BlockIo`、`BlockIo2`、`DiskInfo`、`StorageSecurity` 的函数指针（见 4.2）
   - 把 4096 字节 Identify Namespace 数据复制到 `Device->NamespaceData`（+0x1C0）
   - 把 `.data:0x4470` 的 48 字节 DiskInfo 模板复制到 `Device->DiskInfo`（+0xC8）
   - `InitializeListHead(&Device->AsyncQueue)`（+0x108）
6. 调用 `Private->PassThru.BuildDevicePath(&Private->PassThru, NamespaceId, &NewDevicePathNode)`（0x3B90）：
   - 分配 16 字节节点，写 `0x00101703` 节点头
   - 写入 NamespaceId 到 +4
   - 为读取 EUI64，再发一次 Identify Namespace，把 `EUI64`（+0x78）写到节点 +8
7. 拼接完整 DevicePath：
   - 找到父 DevicePath 的 End Node，计算 `ParentLength`
   - 分配 `ParentLength + 16 + 4`
   - 若父路径非空先拷贝父路径（不含 End Node），再拷贝 NVMe 节点，最后写 End Node（4 字节 `7f ff 04 00`）
   - 若父路径为空，直接 `NVMe节点 + End Node`
8. 检查是否已存在相同 DevicePath 的设备：
   - `gBS->LocateDevicePath(&gEfiDevicePathProtocolGuid, &DevicePath, &DeviceHandle)`
   - 如果找到 handle 且剩余路径已是 End Node：说明设备已经枚举过，返回 `EFI_ALREADY_STARTED`，释放完整 DevicePath，跳过安装。
9. 安装子设备协议：

```c
Device->DeviceHandle = 0;
Status = gBS->InstallMultipleProtocolInterfaces(
             &Device->DeviceHandle,
             &gEfiDevicePathProtocolGuid, FullDevicePath,
             &gEfiBlockIoProtocolGuid,    &Device->BlockIo,
             &gEfiBlockIo2ProtocolGuid,   &Device->BlockIo2,
             &gEfiDiskInfoProtocolGuid,   &Device->DiskInfo,
             NULL);
```

10. 如果 `Private->ControllerData->Oacs & 1`（OACS 偏移 0x100，bit0 = Security Send/Receive 支持）：

```c
Status = gBS->InstallProtocolInterface(&Device->DeviceHandle,
                                       &gEfiStorageSecurityCommandProtocolGuid,
                                       EFI_NATIVE_INTERFACE, /* 0 */
                                       &Device->StorageSecurity);
if (EFI_ERROR(Status)) {
    gBS->UninstallMultipleProtocolInterfaces(
             Device->DeviceHandle,
             &gEfiDevicePathProtocolGuid, FullDevicePath,
             &gEfiBlockIoProtocolGuid,    &Device->BlockIo,
             &gEfiBlockIo2ProtocolGuid,   &Device->BlockIo2,
             &gEfiDiskInfoProtocolGuid,   &Device->DiskInfo,
             NULL);
}
```

11. 在父控制器与子设备之间建立 `BY_CHILD_CONTROLLER` 打开关系：

```c
gBS->OpenProtocol(Private->ControllerHandle,
                  &gEfiNvmExpressPassThruProtocolGuid,
                  &DummyInterface,
                  Private->DriverBindingHandle,
                  Device->DeviceHandle,
                  EFI_OPEN_PROTOCOL_BY_CHILD_CONTROLLER /* 0x08 */);
/* 返回值被忽略 */
```

这个步骤让固件的驱动模型把 child handle 记录为 controller 的子设备，`DisconnectController`/`Stop` 时才能按父子关系处理。

12. 生成 Controller Name（自定义实现，详见 6.4）：

```c
/* ControllerData->Mn（偏移 0x18，40 字节）去掉尾部空格，转成 Unicode */
/* 加一个空格 */
/* ControllerData->Sn（偏移 0x04，20 字节）去掉尾部空格，转成 Unicode */
/* 末尾 NUL；结果存入 Device->ModelName[80]（+0x120） */
AddUnicodeString2("eng", gNvmExpressComponentName.SupportedLanguages,
                  &Device->ControllerNameTable, Device->ModelName, TRUE);
AddUnicodeString2("en",  gNvmExpressComponentName2.SupportedLanguages,
                  &Device->ControllerNameTable, Device->ModelName, FALSE);
```

注意 ModelName 的格式是 **"MN SN"**（型号 + 空格 + 序列号），既不是上游常见的 `"SN-MN-EUI64"`，也没有包含 namespace EUI64。这是二进制中非常明显的厂商定制/移植痕迹。

#### Start 错误清理路径

正常失败时（`ErrorExit` 标签）：

- 如果 `Private` 非空：
  - `Private->Mapping` 非空：`PciIo->Unmap(Private->Mapping)`
  - `Private->Buffer` 非空：`PciIo->FreeBuffer(PciIo, 6, Private->Buffer)`
  - `Private->ControllerData` 非空：`FreePool`
  - `Private->TimerEvent` 非空：`CloseEvent`
  - `FreePool(Private)`
- 对 `ControllerHandle` 执行 `CloseProtocol(PciIoGuid)` 和 `CloseProtocol(DevicePathGuid)`。

需要特别指出的细节：

- 在 PciIo/DevicePath 打开成功后、`Private` 分配前的某些错误分支（例如 PciIo Open 失败但不是 `ALREADY_STARTED`）会直接 `return Status`，**不会关闭已经成功打开的 DevicePath**。这是上游早期版本也存在过的资源泄漏模式，当前上游已经修复；本二进制保留了旧版行为。
- 如果子设备已经安装协议但后续 StorageSecurity 安装失败，会 `UninstallMultipleProtocolInterfaces` 回滚四个协议；失败后仍继续其他 namespace 枚举，Start 整体仍可能返回 `EFI_SUCCESS`。
- 枚举过程中单个 namespace 的 Identify 失败、NCAP=0、缓冲区分配失败等通常只是跳过该 namespace；只有控制器初始化、PassThru 安装等核心步骤失败才会让 Start 返回错误。

---

### 3.2 控制器初始化 `NvmeControllerInit`（0x1788，长度 0x74E）

这是理解 NVMe 控制器启动的关键函数。它没有拆成上游那样的多个小函数，而是把属性设置、控制器关闭/使能、Admin Queue、Identify Controller、创建 I/O CQ/SQ 全部内联在一起。

#### 3.2.1 PCI 属性与 CAP 检查

```c
PciIo = Private->PciIo;  /* +0x20 */

/* 1. 读取当前 PCI 属性并保存 */
Status = PciIo->Attributes(PciIo, EfiPciIoAttributeOperationGet, 0,
                           &Private->PciAttributes);  /* +0x28 */

/* 2. 读取控制器支持的属性 */
Status = PciIo->Attributes(PciIo, EfiPciIoAttributeOperationSupported, 0,
                           &SupportedAttributes);
SupportedAttributes &= 0x8700;   /* IO(0x100)|MEMORY(0x200)|BUS_MASTER(0x400)|DUAL_ADDRESS_CYCLE(0x8000) */

/* 3. 一次性使能 */
Status = PciIo->Attributes(PciIo, EfiPciIoAttributeOperationEnable,
                           SupportedAttributes, NULL);
```

观察：

- 掩码 `0x8700` 正好是 `EFI_PCI_DEVICE_ENABLE`（0x700 = IO|MEMORY|BUS_MASTER）加 `EFI_PCI_IO_ATTRIBUTE_DUAL_ADDRESS_CYCLE`（0x8000）。也就是说它尝试同时使能 IO/MEM/BUS_MASTER 和 64-bit DMA（DAC），如果控制器支持 DAC 才使能。
- 这一步在 `NvmeControllerInit` 中执行，意味着每次 `BlockIo.Reset` 或 PassThru 超时后的控制器重初始化都会重新走一次属性读取/使能。上游近年把 DAC 使能挪到了 `Start`，并在 `NvmeControllerInit` 只做控制器寄存器初始化；本二进制保持的是较老的结构。

#### 3.2.2 读取 CAP 并检查 CSS

```c
/* CAP 是 8 字节寄存器，位于 BAR0+0x00；
   PciIo->Mem.Read(EfiPciIoWidthUint32, Bar=0, Offset=0, Count=2, &Private->Cap)
   -> Private->Cap 位于 Private+0x10C，低 32 位在 +0x10C，高 32 位在 +0x110 */

/* CAP.CSS 在 CAP bits[44:37]；CAP bit37 对应高 32 位 bit5 (= byte[Private+0x110] & 0x20) */
if ((ByteAt(Private + 0x110) & 0x20) == 0) {
    return EFI_UNSUPPORTED;   /* 不支持 NVM command set */
}
```

CAP 中本驱动用到的字段：

| CAP 字段 | 位置（Private 内） | 说明 |
|---|---|---|
| `Mqes`（Maximum Queue Entries Supported） | +0x10C 低 16 位 | 队列深度上限（0-based） |
| `To`（Timeout） | +0x10F（CAP byte3） | 超时时间，单位 500ms |
| `Dstrd`（Doorbell Stride） | +0x110 低 4 位 | 门铃步长，门铃偏移计算用 |
| `Css` bit0 | +0x110 bit5（CAP bit37） | NVM command set 支持；为 0 直接 `EFI_UNSUPPORTED` |
| `Mpsmin`（Memory Page Size Minimum） | +0x112 低 4 位 | 用于 MDTS 计算；本驱动不改变 CC.MPS（固定 4KB） |

`Cap.Css & 1` 检查与 2022 年之后的上游修复一致，而其他部分仍较老，说明其来源可能是选择性合入过安全/健壮性修复的厂商代码。

#### 3.2.3 清零队列索引

```c
Private->Cid[0..2]  = 0;      /* +0x106, +0x108, +0x10A */
Private->Pt[0..2]   = 0;      /* +0x103, +0x104, +0x105 */
Private->SqTdbl[0..2].Sqt = 0;/* +0xE8, +0xEC, +0xF0 */
Private->CqHdbl[0..2].Cqh = 0;/* +0xF4, +0xF8, +0xFC */
Private->AsyncSqHead = 0;     /* +0x100 */
```

#### 3.2.4 关闭控制器（Disable）

```c
/* 读 CC（BAR0+0x14），清除 EN(bit0)，写回 */
Status = PciIo->Mem.Read(PciIo, EfiPciIoWidthUint32, 0, 0x14, 1, &Cc);
Cc &= ~1u;
Status = PciIo->Mem.Write(PciIo, EfiPciIoWidthUint32, 0, 0x14, 1, &Cc);

/* 等待 CSTS.RDY(bit0) = 0 */
Timeout = 5000000 * (Private->Cap.To ? Private->Cap.To : 1);
Status = PciIo->PollMem(PciIo, EfiPciIoWidthUint32, 0, 0x1C,
                        0x00000001, 0x00000000, Timeout, &Result);
if (Status == EFI_TIMEOUT) Status = EFI_DEVICE_ERROR;
```

时间单位说明：`PciIo->PollMem` 的 `Delay` 参数单位是 **100ns**；CAP.TO 的单位是 **500ms**。`5,000,000 * 100ns = 500ms`，乘以 CAP.TO 就是“CAP 规定的控制器超时上限”。因此：

```text
PollMem(..., Delay = 5,000,000 * TO)
              = TO × 500ms
```

如果 CAP.TO=0，则按 1 个单位（500ms）处理。超时返回 `EFI_DEVICE_ERROR`。

#### 3.2.5 配置 Admin Queue（AQA/ASQ/ACQ）

```c
/* AQA: BAR0+0x24，32 位：ASQS[11:0] | ACQS[27:16] */
UINT32 Aqa = (1 << 0) | (1 << 16);  /* ASQS=1, ACQS=1 -> 2 entries each */
PciIo->Mem.Write(PciIo, EfiPciIoWidthUint32, 0, 0x24, 1, &Aqa);

/* ASQ: BAR0+0x28，64 位；ACQ: BAR0+0x30，64 位 */
UINT64 Asq = (UINT64)Private->BufferPciAddr & ~0xFFFULL;              /* page 0 */
UINT64 Acq = ((UINT64)Private->BufferPciAddr + 0x1000) & ~0xFFFULL;   /* page 1 */
PciIo->Mem.Write(PciIo, <64-bit width>, 0, 0x28, ..., &Asq);
PciIo->Mem.Write(PciIo, <64-bit width>, 0, 0x30, ..., &Acq);

/* 清零 6 页缓冲区 */
ZeroMem(Private->Buffer, 0x6000);

/* 绑定 host 指针与设备地址，建立 3 个队列 */
Private->SqBuffer[0] = Buffer;            Private->SqBufferPciAddr[0] = BufferPciAddr;            /* Admin SQ */
Private->CqBuffer[0] = Buffer + 0x1000;   Private->CqBufferPciAddr[0] = BufferPciAddr + 0x1000;   /* Admin CQ */
Private->SqBuffer[1] = Buffer + 0x2000;   Private->SqBufferPciAddr[1] = BufferPciAddr + 0x2000;   /* I/O SQ #1 (sync) */
Private->CqBuffer[1] = Buffer + 0x3000;   Private->CqBufferPciAddr[1] = BufferPciAddr + 0x3000;   /* I/O CQ #1 */
Private->SqBuffer[2] = Buffer + 0x4000;   Private->SqBufferPciAddr[2] = BufferPciAddr + 0x4000;   /* I/O SQ #2 (async) */
Private->CqBuffer[2] = Buffer + 0x5000;   Private->CqBufferPciAddr[2] = BufferPciAddr + 0x5000;   /* I/O CQ #2 */
```

这里固定 `ASQS=1`、`ACQS=1`，即 Admin SQ/CQ 都只有 2 个表项。因为每次 Admin 命令都是同步提交并等待完成，2 个表项足够。

#### 3.2.6 使能控制器（Enable）

```c
/* CC = 0x00460001 */
UINT32 Cc = 0;
Cc |= (1u << 0);    /* EN = 1 */
/* CSS = 0b000 at bits[13:11]: NVM command set */
/* MPS = 0b0000 at bits[10:7]: 4KB memory page size */
/* AMS = 0b000 at bits[6:4]: Round Robin arbitration */
Cc |= (6u << 16);   /* IOSQES = 6 -> 64-byte SQ entry */
Cc |= (4u << 20);   /* IOCQES = 4 -> 16-byte CQ entry */
PciIo->Mem.Write(PciIo, EfiPciIoWidthUint32, 0, 0x14, 1, &Cc);

/* 等待 CSTS.RDY(bit0)=1，超时计算同上 */
Status = PciIo->PollMem(PciIo, EfiPciIoWidthUint32, 0, 0x1C,
                        0x00000001, 0x00000001, Timeout, &Result);
/* 返回 PollMem 的状态；超时即 EFI_TIMEOUT */
```

`CC = 0x00460001` 的逐位解释：

| 位域 | 值 | 含义 |
|---|---|---|
| `EN` [0] | 1 | Enable controller |
| `CSS` [13:11] | 0 | NVM command set |
| `MPS` [10:7] | 0 | Memory Page Size = 2^(12+0) = 4KB |
| `AMS` [6:4] | 0 | Round Robin arbitration |
| `SHN` [15:14] | 0 | 不触发 shutdown |
| `IOSQES` [19:16] | 6 | SQ entry size = 2^6 = 64 bytes |
| `IOCQES` [23:20] | 4 | CQ entry size = 2^4 = 16 bytes |

注意：本驱动**没有检查 CAP.MPSMIN**，始终按 4KB 页配置 CC.MPS=0 并在 PRP 代码中使用 4096 常量。NVMe 规范中 4KB 页通常是必须支持的基线，因此实际兼容性风险较小，但从代码审计角度这是一个未验证的假设。

#### 3.2.7 Identify Controller（Admin 命令 0x06，CNS=1）

```c
if (Private->ControllerData == NULL) {  /* +0x70 */
    Private->ControllerData = AllocatePool(4096);  /* EfiBootServicesData */
    if (!Private->ControllerData) return EFI_OUT_OF_RESOURCES;
    ZeroMem(Private->ControllerData, 4096);
}

ZeroMem(&Packet, 56);
ZeroMem(&Cmd, 44);
ZeroMem(&Completion, 16);

Packet.CommandTimeout = 50,000,000;  /* 5s，100ns 单位 */
Packet.TransferBuffer = Private->ControllerData;
Packet.TransferLength = 0x1000;
Packet.QueueType     = NVME_ADMIN_QUEUE; /* 0 */
Packet.NvmeCmd       = &Cmd;
Packet.NvmeCompletion= &Completion;

Cmd.Cdw0.Opcode = 0x06;  /* Identify */
Cmd.Nsid        = 0;
Cmd.Cdw10       = 1;     /* CNS = 001b: Identify Controller */
Cmd.Flags       = CDW10_VALID; /* 0x04 */

Status = Private->PassThru.PassThru(&Private->PassThru, 0, &Packet, NULL);
if (EFI_ERROR(Status)) {
    FreePool(Private->ControllerData);
    Private->ControllerData = NULL;
    return EFI_NOT_FOUND;
}
```

Identify Controller 数据结构中本项目用到的字段：

| 字段 | 在 4096 字节 ControllerData 中的偏移 | 用途 |
|---|---:|---|
| `Sn`（Serial Number，ASCII 20B） | 0x04 | ModelName 的第二部分；`NvmeControllerInit` 中还有一段被裁掉 DEBUG 后留下的快照复制 |
| `Mn`（Model Number，ASCII 40B） | 0x18 | ModelName 的第一部分 |
| `Mdts`（Maximum Data Transfer Size） | 0x4D | BlockIo 分片大小、PassThru 最大传输长度 |
| `Oacs`（Optional Admin Command Support） | 0x100 | bit0 决定是否安装 StorageSecurity |
| `Nn`（Number of Namespaces） | 0x204 | NamespaceId 上限检查 |

`NvmeControllerInit` 中在 Identify 成功后出现了两段非常可疑的 `CopyMem`：

```c
CopyMem(Local, ControllerData + 0x04, 20);  /* Sn */
CopyMem(Local, ControllerData + 0x18, 40);  /* Mn */
```

目的地址是栈上的局部缓冲区，后续没有其他逻辑使用。这几乎可以确定是上游 `DEBUG((DEBUG_INFO, "... Serial Number: %a ..."))` 打印代码被编译掉之后，编译器保留/未完全消除的复制（或源码中保留了显式快照但 DebugLib 被裁）。它不影响驱动功能，但解释了反编译出来的“死代码”。

#### 3.2.8 创建两个 I/O Completion Queue

```c
Private->CreateIoQueue = TRUE;  /* +0x102，允许 PassThru 接受内部创建队列命令 */

for (UINT16 i = 1; i <= 2; i++) {
    ZeroMem(&Packet, 56); ZeroMem(&Cmd, 44); ZeroMem(&Completion, 16);

    Packet.CommandTimeout = 50,000,000;
    Packet.QueueType      = NVME_ADMIN_QUEUE;
    Packet.TransferBuffer = Private->CqBufferPciAddr[i]; /* +0xD0/+0xD8/+0xE0 数组 */
    Packet.TransferLength = 0x1000;
    Packet.NvmeCmd        = &Cmd;
    Packet.NvmeCompletion = &Completion;

    Cmd.Cdw0.Opcode = 0x05;  /* Admin Create I/O Completion Queue */
    Cmd.Nsid        = 0;

    UINT16 QueueSize;
    if (i == 1) {
        QueueSize = 1;                       /* 0-based，2 个表项 */
    } else {
        QueueSize = MIN(Private->Cap.Mqes, 255); /* 异步 CQ 最大 256 项 */
    }
    Cmd.Cdw10 = (UINT32)i | ((UINT32)QueueSize << 16); /* QID | QSIZE */
    Cmd.Cdw11 = 1;                           /* PC = 1，物理连续 */
    Cmd.Flags = CDW10_VALID | CDW11_VALID;   /* 0x0C */

    Status = Private->PassThru.PassThru(&Private->PassThru, 0, &Packet, NULL);
    if (EFI_ERROR(Status)) break;
}
Private->CreateIoQueue = FALSE;

if (EFI_ERROR(Status)) return Status;
```

#### 3.2.9 创建两个 I/O Submission Queue

```c
Private->CreateIoQueue = TRUE;

for (UINT16 j = 1; j <= 2; j++) {
    /* 初始化 Packet/Cmd/Completion 同上 */
    Packet.TransferBuffer = Private->SqBufferPciAddr[j]; /* +0xB8/+0xC0/+0xC8 数组 */
    Packet.TransferLength = 0x1000;

    Cmd.Cdw0.Opcode = 0x01;  /* Admin Create I/O Submission Queue */
    Cmd.Nsid        = 0;

    UINT16 QueueSize;
    if (j == 1) {
        QueueSize = 1;                       /* 同步 SQ：2 个表项 */
    } else {
        QueueSize = MIN(Private->Cap.Mqes, 63); /* 异步 SQ 最大 64 项 */
    }

    Cmd.Cdw10 = (UINT32)j | ((UINT32)QueueSize << 16);          /* QID | QSIZE */
    /* NVME_ADMIN_CRIOSQ 的 CDW11：bit0=PC，bits[31:16]=CQID */
    Cmd.Cdw11 = ((UINT32)j << 16) | 1;                           /* CQID=j, PC=1 */
    Cmd.Flags = CDW10_VALID | CDW11_VALID;                       /* 0x0C */

    Status = Private->PassThru.PassThru(&Private->PassThru, 0, &Packet, NULL);
    if (EFI_ERROR(Status)) break;
}
Private->CreateIoQueue = FALSE;

return Status;
```

队列尺寸与用途总结：

| QueueId | 用途 | SQ 深度（entries） | CQ 深度（entries） | 备注 |
|---:|---|---:|---:|---|
| 0 | Admin | 2 | 2 | AQA = 0x00010001 |
| 1 | 同步 I/O（BlockIo、BlockIo2 阻塞路径、flush 等） | 2 | 2 | 同步命令串行提交，2 项足够 |
| 2 | 异步 I/O（Async PassThru、BlockIo2 异步子任务） | `MIN(Cap.Mqes,63)+1`，最大 64 | `MIN(Cap.Mqes,255)+1`，最大 256 | 完成队列比提交队列大，减少异步完成溢出 |

`CreateIoQueue` 标志的作用：

- 内部初始化时设为 TRUE，以便 `NvmExpressPassThru` 接受 Admin opcode `0x01`（Create I/O SQ）和 `0x05`（Create I/O CQ）。
- 初始化完成后设为 FALSE；此后外部通过 PassThru 试图创建 I/O 队列（0x01 Create I/O SQ / 0x05 Create I/O CQ）时，会在 PassThru 入口直接返回 `EFI_UNSUPPORTED`。这与上游行为一致，因为驱动只使用自己预先建立的两个 I/O 队列。

#### 3.2.10 初始化失败路径

`NvmeControllerInit` 中的错误基本直接向上返回：

- 属性读取/使能失败：返回 PciIo 错误状态。
- CAP.CSS 不支持：`EFI_UNSUPPORTED`。
- CC disable PollMem 超时：转成 `EFI_DEVICE_ERROR`。
- Enable PollMem 超时：返回 `EFI_TIMEOUT`。
- Admin Queue / Create CQ / Create SQ 命令失败：返回 PassThru 状态（通常是 `EFI_DEVICE_ERROR` 或 `EFI_TIMEOUT`）。
- Identify Controller 失败时特意清理 `ControllerData` 并返回 `EFI_NOT_FOUND`。

---

### 3.3 PassThru 协议（0x2F60，长度 0xAD4）

`EFI_NVM_EXPRESS_PASS_THRU_PROTOCOL` 是驱动暴露给上层（例如 `NvmExpressDxe` 之上其它工具或管理驱动）的通用 NVMe 命令接口。其结构位于 `Private+0x48`：

```c
typedef struct {
    EFI_NVM_EXPRESS_PASS_THRU_MODE    *Mode;              /* Private+0x48 -> Private+0x38 */
    EFI_NVM_EXPRESS_PASS_THRU_PASSTHRU PassThru;          /* Private+0x50 -> 0x2F60 */
    EFI_NVM_EXPRESS_PASS_THRU_GET_NEXT_NAMESPACE GetNextNamespace; /* Private+0x58 -> 0x3A34 */
    EFI_NVM_EXPRESS_PASS_THRU_BUILD_DEVICE_PATH  BuildDevicePath;  /* Private+0x60 -> 0x3B90 */
    EFI_NVM_EXPRESS_PASS_THRU_GET_NAMESPACE      GetNamespace;     /* Private+0x68 -> 0x3B30 */
} EFI_NVM_EXPRESS_PASS_THRU_PROTOCOL;
```

#### 3.3.1 参数校验

`0x2F60` 的对应函数：

```c
EFI_STATUS NvmExpressPassThru(This, NamespaceId, Packet, Event)
```

按顺序检查：

1. `This == NULL || Packet == NULL` -> `EFI_INVALID_PARAMETER`。
2. `Packet->NvmeCmd == NULL || Packet->NvmeCompletion == NULL` -> `EFI_INVALID_PARAMETER`。
3. `Packet->QueueType` 必须是 `NVME_ADMIN_QUEUE(0)` 或 `NVME_IO_QUEUE(1)`，否则 `EFI_INVALID_PARAMETER`。
4. `This->Mode->Attributes` 必须同时至少设置了 `PHYSICAL(0x1)` 或 `LOGICAL(0x2)` 之一，否则 `EFI_INVALID_PARAMETER`。
5. 对齐检查：
   - 若 `IoAlign > 0`，`TransferBuffer` 必须按 `IoAlign` 对齐。
   - 若 `IoAlign > 0`，`MetadataBuffer` 也必须按 `IoAlign` 对齐。
   - 失败返回 `EFI_INVALID_PARAMETER`。
6. `Private = CONTAINING_RECORD(This, NVME_CONTROLLER_PRIVATE_DATA, PassThru)`；因为偏移是 0x48，就是 `This - 0x48`（汇编中直接减 72）。
7. NamespaceId 合法性：`NamespaceId > Private->ControllerData->Nn` 且 `NamespaceId != 0xFFFFFFFF` -> `EFI_INVALID_PARAMETER`。
8. MDTS 检查：

```c
if (Private->ControllerData->Mdts != 0) {
    MaxTransLen = (1 << Mdts) * (1 << (Private->Cap.Mpsmin + 12));
    if (Packet->TransferLength > MaxTransLen) {
        Packet->TransferLength = MaxTransLen;  /* 截断 */
        return EFI_BAD_BUFFER_SIZE;             /* 0x4 */
    }
}
```

#### 3.3.2 队列选择与异步队列满检查

```c
QueueSize = MIN(Private->Cap.Mqes, 63) + 1;  /* 异步 SQ 深度 */

if (Packet->QueueType == NVME_ADMIN_QUEUE) {
    QueueId = 0;
} else {
    if (Event == NULL) {
        QueueId = 1;   /* 同步 I/O 队列 */
    } else {
        QueueId = 2;   /* 异步 I/O 队列 */
        /* 队列满：(Sqt + 1) % QueueSize == AsyncSqHead */
        if ((Private->SqTdbl[2].Sqt + 1) % QueueSize == Private->AsyncSqHead) {
            return EFI_NOT_READY;  /* 让调用者/定时器稍后重试 */
        }
    }
}
```

这里 `AsyncSqHead` 由完成处理路径持续更新为 `Cq->SqHead`，从而知道控制器已经消费了哪些 SQ 项；`SqTdbl[2].Sqt` 是驱动写入的下一个 SQ 尾部索引。这个“满判断”是 2019 年末上游针对异步提交队列溢出加入的修复，二进制已经包含。

#### 3.3.3 SQE 构造

```c
Sq = Private->SqBuffer[QueueId] + Private->SqTdbl[QueueId].Sqt; /* 每个 SQE 64 字节 */
Cq = Private->CqBuffer[QueueId] + Private->CqHdbl[QueueId].Cqh; /* 每个 CQE 16 字节 */

if (Packet->NvmeCmd->Nsid != NamespaceId)
    return EFI_INVALID_PARAMETER;

ZeroMem(Sq, 64);

Sq->Opc  = Packet->NvmeCmd->Cdw0.Opcode;       /* byte 0 */
Sq->Fuse = Packet->NvmeCmd->Cdw0.FusedOperation; /* byte 1 的低 2 位 */
Sq->Cid  = Private->Cid[QueueId]++;            /* 16-bit command id，循环递增 */
Sq->Nsid = Packet->NvmeCmd->Nsid;

Sq->Psdt = 0;   /* 仅支持 PRP，SGL 未实现 */
```

`NVME_SQ`（64 字节）关键布局：

| SQE 偏移 | 字段 | 写入来源 |
|---:|---|---|
| 0x00 | `Opc`, `Fuse`, `Psdt`, `Cid` | 低字节 Opcode，byte1 位 1:0 Fuse，byte2-3 Cid |
| 0x04 | `Nsid` | `Packet->NvmeCmd->Nsid` |
| 0x08 | `Rsvd2`（CDW2/CDW3） | `NvmeCmd->Cdw2/Cdw3`，受 `CDW2_VALID`/`CDW3_VALID` 控制 |
| 0x10 | `Mptr`（Metadata Pointer） | `MetadataBuffer` 映射后的物理地址 |
| 0x18 | `Prp[0]` | `TransferBuffer` 的物理地址（或直接物理地址值，见下） |
| 0x20 | `Prp[1]` | 第二个 PRP 项或 PRP List 地址 |
| 0x28–0x3F | `Payload.Raw.Cdw10..Cdw15` | `NvmeCmd->Cdw10..Cdw15`，受 `CDW10_VALID`..`CDW15_VALID` 控制 |

`Flags` 位定义（与 UEFI 规范一致）：

```text
CDW2_VALID  = 0x01
CDW3_VALID  = 0x02
CDW10_VALID = 0x04
CDW11_VALID = 0x08
CDW12_VALID = 0x10
CDW13_VALID = 0x20
CDW14_VALID = 0x40
CDW15_VALID = 0x80
```

#### 3.3.4 拒绝外部创建 I/O 队列

```c
if (Packet->QueueType == NVME_ADMIN_QUEUE &&
    (Sq->Opc == 0x01 || Sq->Opc == 0x05)) {
    if (!Private->CreateIoQueue)
        return EFI_UNSUPPORTED;
}
```

即只有驱动内部 `NvmeControllerInit` 期间（`CreateIoQueue=TRUE`）才能通过 Admin 队列发 Create I/O SQ/CQ；外部调用者发这两个 opcode 会被拒绝。

#### 3.3.5 数据缓冲区 DMA 映射与 PRP 构造

上游/本二进制在 SQE 构造时先执行：

```c
Sq->Prp[0] = (UINT64)(UINTN)Packet->TransferBuffer;  /* 初始值直接使用调用者给的地址 */
```

然后分两条分支：

```c
if (Packet->QueueType == NVME_ADMIN_QUEUE &&
    (Sq->Opc == 0x01 || Sq->Opc == 0x05)) {
    /* Create I/O SQ/CQ：TransferBuffer 已经是驱动内部的队列物理地址，
       不进行 DMA Map，也不走下方数据映射分支；仅检查 CreateIoQueue 标志 */
    if (!Private->CreateIoQueue)
        return EFI_UNSUPPORTED;
} else if ((Sq->Opc & 0x03) != 0) {  /* 其他带数据传输的命令 */
    /* 长度和缓冲区必须同时为 0 或同时非 0 */
    if ((Packet->TransferLength != 0 && Packet->TransferBuffer == NULL) ||
        (Packet->TransferLength == 0 && Packet->TransferBuffer != NULL))
        return EFI_INVALID_PARAMETER;

    /* 写命令（opcode bit0=1）是 host -> controller，用 BusMasterRead；
       读命令（bit0=0）是 controller -> host，用 BusMasterWrite */
    if (Sq->Opc & 0x01)
        Flag = EfiPciIoOperationBusMasterRead;   /* 0 */
    else
        Flag = EfiPciIoOperationBusMasterWrite;  /* 1 */

    if (Packet->TransferLength != 0) {
        MapLength = Packet->TransferLength;
        Status = PciIo->Map(PciIo, Flag, Packet->TransferBuffer,
                            &MapLength, &PhyAddr, &MapData);
        if (EFI_ERROR(Status) || MapLength != Packet->TransferLength)
            return EFI_OUT_OF_RESOURCES;
        Sq->Prp[0] = PhyAddr;
        Sq->Prp[1] = 0;
    }

    if (Packet->MetadataLength != 0 && Packet->MetadataBuffer != NULL) {
        MapLength = Packet->MetadataLength;
        Status = PciIo->Map(PciIo, Flag, Packet->MetadataBuffer,
                            &MapLength, &PhyAddr, &MapMeta);
        if (EFI_ERROR(Status) || MapLength != Packet->MetadataLength) {
            PciIo->Unmap(PciIo, MapData);
            return EFI_OUT_OF_RESOURCES;
        }
        Sq->Mptr = PhyAddr;
    }
}
```

PRP 规则（这段逻辑被内联在 PassThru 中）：

```c
Offset = ((UINT16)Sq->Prp[0]) & 0xFFF;   /* 首个数据页内偏移 */
Bytes  = Packet->TransferLength;

if (Offset + Bytes > 0x2000) {
    /* 跨过 2 个 4KB 页：需要 PRP List */
    Sq->Prp[1] = NvmeCreatePrpList(PciIo,
                       (Sq->Prp[0] + 0x1000) & ~0xFFFULL,
                       EFI_SIZE_TO_PAGES(Offset + Bytes) - 1,
                       &PrpListHost, &PrpListNo, &MapPrpList);
    if (Sq->Prp[1] == 0) { Status = EFI_OUT_OF_RESOURCES; goto Cleanup; }
} else if (Offset + Bytes > 0x1000) {
    /* 跨 1 个页边界：第二个 PRP 直接指向下一页 */
    Sq->Prp[1] = (Sq->Prp[0] + 0x1000) & ~0xFFFULL;
} else {
    Sq->Prp[1] = 0;
}
```

`NvmeCreatePrpList`（二进制中内联在 0x2F60 内）的页面分配与链式 PRP 算法：

- 一个 PRP List 页有 512 个 8 字节表项。
- 为避免列表项既被当数据页又被当下一级列表指针，EDK2 的链式方案每页放 511 个数据页地址，最后一项（第 511 项）放下一页 PRP List 的物理地址。
- 因此需要根据 `Pages` 计算 PRP List 页数 `PrpListNo`；二进制使用 `DivU64x64Remainder(Pages, 511, &Rem)`：
  - `Pages / 511` 为商；如果余数既不是 0 也不是 1，则额外加一页；
  - 余数为 1 时按 512 处理（因为最后一个数据页地址放不进“511 数据 + 1 链接”中的第 512 项，必须再开一页）；
  - 余数为 0 时最后一页按 511 处理。
- 为每个 PRP List 页 `PciIo->AllocateBuffer`（`EfiBootServicesData`）+ `Map(CommonBuffer)`，清零；
- 逐页填充：每一页填 511 个数据页物理地址，最后一项填下一 PRP List 页的物理地址；最后一页填剩余的 `Rem` 个数据页地址；
- 返回第一页 PRP List 的物理地址给 `Sq->Prp[1]`。

#### 3.3.6 CDW 填充与门铃

```c
if (Packet->NvmeCmd->Flags & CDW2_VALID)
    Sq->Rsvd2 = (UINT64)Packet->NvmeCmd->Cdw2;
if (Packet->NvmeCmd->Flags & CDW3_VALID)
    Sq->Rsvd2 |= (UINT64)Packet->NvmeCmd->Cdw3 << 32;

if (Packet->NvmeCmd->Flags & CDW10_VALID) Sq->Payload.Raw.Cdw10 = Packet->NvmeCmd->Cdw10;
if (Packet->NvmeCmd->Flags & CDW11_VALID) Sq->Payload.Raw.Cdw11 = Packet->NvmeCmd->Cdw11;
if (Packet->NvmeCmd->Flags & CDW12_VALID) Sq->Payload.Raw.Cdw12 = Packet->NvmeCmd->Cdw12;
if (Packet->NvmeCmd->Flags & CDW13_VALID) Sq->Payload.Raw.Cdw13 = Packet->NvmeCmd->Cdw13;
if (Packet->NvmeCmd->Flags & CDW14_VALID) Sq->Payload.Raw.Cdw14 = Packet->NvmeCmd->Cdw14;
if (Packet->NvmeCmd->Flags & CDW15_VALID) Sq->Payload.Raw.Cdw15 = Packet->NvmeCmd->Cdw15;
```

门铃偏移公式：

```text
SQ0TDBL = 0x1000
CQ0HDBL = 0x1004
SQTDBL(q) = 0x1000 + (2 * q)     * (4 << Cap.Dstrd)
CQHDBL(q) = 0x1000 + (2 * q + 1) * (4 << Cap.Dstrd)
```

当 `Dstrd=0` 时：Admin SQ doorbell=0x1000，Admin CQ doorbell=0x1004；队列 1 SQ=0x1008，CQ=0x100C；队列 2 SQ=0x1010，CQ=0x1014。这正是 NVMe 规范中的默认布局。驱动通过 `PciIo->Mem.Write(EfiPciIoWidthUint32, 0, offset, 1, &Data)` 写入 32 位门铃值，其中 `Data` 是 `SqTdbl[QueueId]` 的 32 位表示。

尾部指针更新策略：

```c
if (Event != NULL && QueueId != 0) {
    /* 异步 I/O 队列：环形递增 */
    Private->SqTdbl[QueueId].Sqt =
        (Private->SqTdbl[QueueId].Sqt + 1) % QueueSize;
} else {
    /* Admin 队列或同步 I/O 队列：每次只有一个未完成项，0/1 翻转即可 */
    Private->SqTdbl[QueueId].Sqt ^= 1;
}
```

#### 3.3.7 异步提交路径

```c
if (Event != NULL && QueueId != 0) {
    AsyncRequest = AllocateZeroPool(sizeof(NVME_PASS_THRU_ASYNC_REQ)); /* 88 = 0x58 */
    if (!AsyncRequest) { Status = EFI_DEVICE_ERROR; goto Cleanup; }

    AsyncRequest->Signature   = 'NPAR';       /* 0x5241504E */
    AsyncRequest->Packet      = Packet;
    AsyncRequest->CommandId   = Sq->Cid;
    AsyncRequest->CallerEvent = Event;
    AsyncRequest->MapData     = MapData;
    AsyncRequest->MapMeta     = MapMeta;
    AsyncRequest->MapPrpList  = MapPrpList;
    AsyncRequest->PrpListNo   = PrpListNo;
    AsyncRequest->PrpListHost = PrpListHost;

    OldTpl = gBS->RaiseTPL(TPL_NOTIFY);
    InsertTailList(&Private->AsyncPassThruQueue, &AsyncRequest->Link);
    gBS->RestoreTPL(OldTpl);

    return EFI_SUCCESS;   /* 立即返回，完成由 1ms 定时器后续处理 */
}
```

异步语义：

- 调用者传入非空 `Event` 且 QueueType 是 IO 队列时，`PassThru` 只负责把命令写入 SQ 并敲门铃，然后返回 `EFI_SUCCESS`。
- `AsyncRequest` 记录需要解映射的所有 DMA 映射（数据、元数据、PRP List），以及调用者的 `Event`。
- 完成处理由 `ProcessAsyncTaskList`（0x394）轮询队列 2 的 CQ 完成；当 CQE 的 CID 匹配某个 `AsyncRequest->CommandId` 时：
  1. `CopyMem(AsyncRequest->Packet->NvmeCompletion, Cqe, 16)`
  2. `PciIo->Unmap(MapData/MapMeta/MapPrpList)`
  3. `PciIo->FreeBuffer(PrpListNo, PrpListHost)`
  4. `RemoveEntryList(&AsyncRequest->Link)`
  5. `gBS->SignalEvent(AsyncRequest->CallerEvent)`
  6. `FreePool(AsyncRequest)`
- 如果队列 2 满（`(Sqt+1)%QueueSize == AsyncSqHead`），`PassThru` 直接返回 `EFI_NOT_READY`；调用者（BlockIo2 子任务，由定时器回调）会把这个子任务重新放回链表头部并结束本轮处理，等待下一次 1ms 定时器。

#### 3.3.8 同步阻塞路径与 CQE 处理

```c
/* 创建 EVT_TIMER 相对定时器，超时时间由 Packet->CommandTimeout 指定（100ns 单位，通常 5s） */
gBS->CreateEvent(EVT_TIMER, TPL_CALLBACK, NULL, NULL, &TimerEvent);
gBS->SetTimer(TimerEvent, TimerRelative, Packet->CommandTimeout);

Status = EFI_TIMEOUT;
while (EFI_ERROR(gBS->CheckEvent(TimerEvent))) {
    /* 阶段位 P 与软件期望的 Pt[QueueId] 不同，说明有新完成项 */
    if (Cq->Pt != Private->Pt[QueueId]) {
        Status = EFI_SUCCESS;
        break;
    }
}

if (Status != EFI_TIMEOUT) {
    /* CQE DW3 的 Status 字段在中间 16 位：
       低 16 位 word 中 bit0=P，bits[8:1]=SC，bits[11:9]=SCT */
    if ((Cq->StatusWord & 0x0E00) || (Cq->StatusWord & 0x01FE))
        Status = EFI_DEVICE_ERROR;
    else
        Status = EFI_SUCCESS;

    CopyMem(Packet->NvmeCompletion, Cq, 16);   /* 拷贝 16 字节 CQE */

    /* CQ 头指针前进 + 翻 phase */
    Private->CqHdbl[QueueId].Cqh ^= 1;
    if (Private->CqHdbl[QueueId].Cqh == 0)
        Private->Pt[QueueId] ^= 1;

    /* 写 CQHDBL 门铃 */
    Data = *(UINT32 *)&Private->CqHdbl[QueueId];
    Status = PciIo->Mem.Write(PciIo, EfiPciIoWidthUint32, 0,
                              CQHDBL_OFFSET(QueueId, Private->Cap.Dstrd),
                              1, &Data);
    /* 之前若已有错误，不让门铃写失败覆盖原错误 */
    if (PreviousStatus != EFI_SUCCESS)
        Status = PreviousStatus;

    if (Event != NULL) {
        /* Admin 队列不支持非阻塞，但若传了 Event 则同步完成后信号一次 */
        gBS->SignalEvent(Event);
    }
}
```

超时处理（`Status == EFI_TIMEOUT`）：

```c
/* 1. 取消 1ms 异步处理定时器，防止它和控制器复位并发 */
gBS->SetTimer(Private->TimerEvent, TimerCancel, 0);

/* 2. 重新初始化控制器（复位队列和硬件） */
Status = NvmeControllerInit(Private);
if (!EFI_ERROR(Status)) {
    /* 3. AbortAsyncPassThruTasks：清理未提交的 BlockIo2 子任务和已排队异步 PassThru */
    /* 4. 恢复 1ms 定时器 */
    Status = gBS->SetTimer(Private->TimerEvent, TimerPeriodic, 10000);
    if (!EFI_ERROR(Status))
        Status = EFI_TIMEOUT;   /* 对调用者报告超时 */
} else {
    Status = EFI_DEVICE_ERROR;
}
```

`AbortAsyncPassThruTasks`（被内联在 0x2F60 超时路径里）的行为：

- 在 `TPL_NOTIFY` 下遍历 `Private->UnsubmittedSubtasks`：
  - 对每个 subtask，找到所属 `NVME_BLKIO2_REQUEST`；
  - 减少 `Request->UnsubmittedSubtaskNum`；
  - 若 `Subtask->IsLast`，设置 `Request->LastSubtaskSubmitted = TRUE`；
  - 将 `Token->TransactionStatus` 置为 `EFI_ABORTED`（0x15）；
  - 把 subtask 移动到 `Request->SubtasksQueue` 尾部；
  - `gBS->SignalEvent(Subtask->Event)`，让 `AsyncIoCallback` 去释放对象。
- 遍历 `Private->AsyncPassThruQueue`：
  - 解映射 `MapData/MapMeta/MapPrpList`，释放 `PrpListHost`；
  - 从链表移除；
  - `gBS->SignalEvent(CallerEvent)`；
  - `FreePool(AsyncRequest)`。
- 若两个队列最终都为空，返回 `EFI_SUCCESS`；否则返回 `EFI_DEVICE_ERROR`。

清理阶段（`Cleanup`）：

- 如果 `MapData/MapMeta/MapPrpList` 非空，逐一 `PciIo->Unmap`；
- 如果 `PrpListHost` 非空，`PciIo->FreeBuffer(PciIo, PrpListNo, PrpListHost)`；
- 如果 `TimerEvent` 非空，`gBS->CloseEvent(TimerEvent)`；
- 返回 `Status`。

#### 3.3.9 PassThru 的最小教学例子

以 `BlockIo` 的同步读为例，最终构造出的 NVMe SQE（队列 1）大致为：

```text
Opc       = 0x02 (NVMe Read)
Fuse      = 0
Cid       = Private->Cid[1]++
Nsid      = Device->NamespaceId
Prp1      = PciIo->Map(Buffer, BusMasterWrite) 返回的物理地址
Prp2      = 0 / 下一页地址 / PRP List 地址
CDW10     = LBA 低 32 位
CDW11     = LBA 高 32 位
CDW12     = (NumberOfBlocks - 1) & 0xFFFF  (读不设 FUA)
Flags     = CDW10_VALID | CDW11_VALID | CDW12_VALID
QueueType = 1 (I/O queue)
Timeout   = 5,000,0000 (50,000,000 * 100ns = 5s)
```

写入队列 1 的 SQ doorbell 后，循环检查 `Cq->Pt != Pt[1]`；完成后把 16 字节 CQE 拷贝到 `Packet->NvmeCompletion`，检查 SCT/SC 非零则 `EFI_DEVICE_ERROR`，翻转 `CqHdbl[1].Cqh` 和 `Pt[1]`，更新 CQ doorbell。

---

### 3.4 Namespace 相关 PassThru 成员函数

#### `NvmExpressGetNextNamespace`（0x3A34，长度 0xFB）

```c
EFI_STATUS GetNextNamespace(This, UINT32 *NamespaceId)
{
    if (This == NULL || NamespaceId == NULL) return EFI_INVALID_PARAMETER;
    Private = This - 0x48;

    if (*NamespaceId == 0xFFFFFFFF) {
        Next = 1;
    } else {
        if (*NamespaceId > Private->ControllerData->Nn) return EFI_INVALID_PARAMETER;
        Next = *NamespaceId + 1;
        if (Next > Private->ControllerData->Nn) return EFI_NOT_FOUND;
    }

    NamespaceData = AllocateZeroPool(4096);
    if (!NamespaceData) return EFI_NOT_FOUND;

    Status = NvmeIdentifyNamespace(Private, Next, NamespaceData);
    if (!EFI_ERROR(Status))
        *NamespaceId = Next;   /* 仅在 Identify 成功时更新 */

    FreePool(NamespaceData);
    return Status;
}
```

行为特征：

- 它**不会循环跳过非活动 namespace**。它只对 `Next` 发一次 Identify Namespace；如果失败或返回错误，就把错误交给调用者。因此如果某些 NSID 是稀疏的（中间存在无效 ID），Start 的枚举循环遇到 GetNextNamespace 返回错误就会结束枚举，后续 NSID 可能不会被扫描到。
- 上游旧版也是这个行为；严格说这是 EDK2 NvmExpressDxe 的一个传统限制，而不是本二进制独有。

#### `NvmExpressGetNamespace`（0x3B30，长度 0x5E）

未出现在 IDA 自动函数列表里，只能通过 `Private->PassThru.GetNamespace` 指针（0x68）找到。逻辑：

```c
EFI_STATUS GetNamespace(This, EFI_DEVICE_PATH_PROTOCOL *DevicePath, UINT32 *NamespaceId)
{
    if (This == NULL || DevicePath == NULL || NamespaceId == NULL)
        return EFI_INVALID_PARAMETER;

    if (DevicePath->Type != 3 || DevicePath->SubType != 0x17)
        return EFI_UNSUPPORTED;

    if (DevicePathNodeLength(DevicePath) != 16)
        return EFI_NOT_FOUND;

    UINT32 Id = *(UINT32 *)((UINT8 *)DevicePath + 4);
    Private = This - 0x48;
    if (Id == 0 || Id > Private->ControllerData->Nn)
        return EFI_NOT_FOUND;

    *NamespaceId = Id;
    return EFI_SUCCESS;
}
```

它只解析节点里的 NamespaceId，不访问硬件；用于 Start 时把 `RemainingDevicePath` 映射成一个 NSID。

#### `NvmExpressBuildDevicePath`（0x3B90，长度 0x12C）

```c
EFI_STATUS BuildDevicePath(This, UINT32 NamespaceId, EFI_DEVICE_PATH_PROTOCOL **DevicePath)
{
    if (This == NULL || DevicePath == NULL) return EFI_INVALID_PARAMETER;
    Private = This - 0x48;

    if (NamespaceId == 0 || NamespaceId > Private->ControllerData->Nn)
        return EFI_NOT_FOUND;

    Node = AllocateZeroPool(16);
    if (!Node) return EFI_OUT_OF_RESOURCES;

    /* 节点头：03 17 10 00 */
    WriteUnaligned32(Node, 0x00101703);
    WriteUnaligned32(Node + 4, NamespaceId);

    NamespaceData = AllocateZeroPool(4096);
    if (!NamespaceData) { FreePool(Node); return EFI_OUT_OF_RESOURCES; }

    Status = NvmeIdentifyNamespace(Private, NamespaceId, NamespaceData);
    if (EFI_ERROR(Status)) { FreePool(NamespaceData); FreePool(Node); return Status; }

    WriteUnaligned64(Node + 8, *(UINT64 *)(NamespaceData + 0x78)); /* EUI64 */
    *DevicePath = (EFI_DEVICE_PATH_PROTOCOL *)Node;

    FreePool(NamespaceData);
    return EFI_SUCCESS;
}
```

`BuildDevicePath` 为了填充 EUI64 会额外发一次 Identify Namespace，这是 Start 枚举每个 namespace 时看到两次 Identify Namespace（一次在枚举主流程，一次在 BuildDevicePath）的原因。EUI64 为零时它不会检查或改用 NGUID；直接把 8 字节复制进节点。

#### `NvmeIdentifyNamespace` 内部辅助函数（0x16D8，长度 0xAE）

```c
Status = IdentifyNamespace(Private, NamespaceId, Buffer)  /* 4096 字节输出缓冲由调用者提供 */
{
    ZeroMem(&Packet, 56); ZeroMem(&Cmd, 44); ZeroMem(&Completion, 16);
    Packet.CommandTimeout = 50,000,000;
    Packet.TransferBuffer = Buffer;
    Packet.TransferLength = 0x1000;
    Packet.QueueType      = NVME_ADMIN_QUEUE;
    Packet.NvmeCmd        = &Cmd;
    Packet.NvmeCompletion = &Completion;

    Cmd.Cdw0.Opcode = 0x06;  /* Identify */
    Cmd.Nsid        = NamespaceId;
    Cmd.Cdw10       = 0;     /* CNS=0: Identify Namespace */
    Cmd.Flags       = CDW10_VALID; /* 0x04 */

    return Private->PassThru.PassThru(&Private->PassThru, NamespaceId, &Packet, NULL);
}
```

注意第二个参数 `NamespaceId` 同时也写到 Cmd.Nsid 和 PassThru 的 NamespaceId 校验参数；对于 Identify Namespace 这是正确的。

---

### 3.5 BlockIo 与 BlockIo2

#### 3.5.1 协议实例与函数表

每个子设备在 `NVME_DEVICE_PRIVATE_DATA` 中内嵌两个 Block 协议结构。

`EFI_BLOCK_IO_PROTOCOL`（Device+0x70，长度 0x30）：

| 字段 | Device 偏移 | 函数/值 |
|---|---:|---|
| `Revision` | 0x70 | `0x00020001`（`EFI_BLOCK_IO_PROTOCOL_REVISION2`） |
| `Media` | 0x78 | `&Device->Media` = Device+0x40 |
| `Reset` | 0x80 | 0x21AC `NvmeBlockIoReset` |
| `ReadBlocks` | 0x88 | 0x28C4 `NvmeBlockIoReadBlocks`（wrapper） |
| `WriteBlocks` | 0x90 | 0x28F0 `NvmeBlockIoWriteBlocks`（wrapper） |
| `FlushBlocks` | 0x98 | 0x291C `NvmeBlockIoFlushBlocks`（stub） |

`EFI_BLOCK_IO2_PROTOCOL`（Device+0xA0，长度 0x28）：

| 字段 | Device 偏移 | 函数/值 |
|---|---:|---|
| `Media` | 0xA0 | `&Device->Media` = Device+0x40 |
| `ResetEx` | 0xA8 | 0x2934 `NvmeBlockIoResetEx` |
| `ReadBlocksEx` | 0xB0 | 0x29F8 `NvmeBlockIoReadBlocksEx` |
| `WriteBlocksEx` | 0xB8 | 0x2A24 `NvmeBlockIoWriteBlocksEx` |
| `FlushBlocksEx` | 0xC0 | 0x2A50 `NvmeBlockIoFlushBlocksEx` |

四个读写 wrapper（0x28C4/0x28F0/0x29F8/0x2A24）都只是把参数整理成统一入口 `0x2218`：

```c
/* 读 wrapper */
return NvmeReadWrite(This, MediaId, Lba,
                     Token /* BlockIo 传 NULL */, BufferSize, Buffer,
                     0x02 /* Read */, IsBlockIo2 /* 0 或 1 */);

/* 写 wrapper */
return NvmeReadWrite(This, MediaId, Lba,
                     Token, BufferSize, Buffer,
                     0x01 /* Write */, IsBlockIo2);

/* ReadBlocksEx/WriteBlocksEx 额外传入 Token 参数，IsBlockIo2=1 */
```

#### 3.5.2 统一读写核心 `0x2218`（长度 0x6AA）

函数合并了上游的 `NvmeRead`、`NvmeWrite`、`NvmeAsyncRead`、`NvmeAsyncWrite`，入口参数可以理解为：

```c
NvmeReadWrite(EFI_BLOCK_IO_PROTOCOL *This 或 EFI_BLOCK_IO2_PROTOCOL *This,
              UINT32 MediaId, EFI_LBA Lba, EFI_BLOCK_IO2_TOKEN *Token,
              UINTN BufferSize, VOID *Buffer, UINT8 Opcode, BOOLEAN IsBlockIo2)
```

##### 参数与边界检查

1. `This == NULL` -> `EFI_INVALID_PARAMETER`。
2. 根据 `IsBlockIo2` 选择 Media 指针：
   - BlockIo2：`Media = *(EFI_BLOCK_IO_MEDIA **)This`（BlockIo2 偏移 0）
   - BlockIo：`Media = *(EFI_BLOCK_IO_MEDIA **)(This + 8)`（BlockIo.Media）
3. `MediaId != Media->MediaId` -> `EFI_MEDIA_CHANGED`（0x0D）。
4. `Buffer == NULL` -> `EFI_INVALID_PARAMETER`。
5. `BufferSize == 0`：
   - 如果是异步请求且 `Token != NULL && Token->Event != NULL`，把 `Token->TransactionStatus = EFI_SUCCESS` 并 `SignalEvent(Token->Event)`；
   - 返回 `EFI_SUCCESS`。
6. `BufferSize % Media->BlockSize != 0` -> `EFI_BAD_BUFFER_SIZE`（0x04）。
7. `NumberOfBlocks = BufferSize / BlockSize`；若 `Lba + NumberOfBlocks - 1 > Media->LastBlock` -> `EFI_INVALID_PARAMETER`。
8. `Media->IoAlign > 0 && ((UINTN)Buffer & (IoAlign - 1)) != 0` -> `EFI_INVALID_PARAMETER`。

##### 设备指针与分片大小

```c
OldTpl = gBS->RaiseTPL(TPL_CALLBACK);  /* 8 */

Device = (NVME_DEVICE_PRIVATE_DATA *)((UINT8 *)This - (IsBlockIo2 ? 0xA0 : 0x70));
Private = Device->Controller;          /* Device+0x11C0 */

if (Private->ControllerData->Mdts != 0) {
    MaxTransferBlocks = (1 << Mdts) *
                        (1 << (Private->Cap.Mpsmin + 12)) / BlockSize;
} else {
    MaxTransferBlocks = 1024;   /* 没有 MDTS 限制时按 1024 块分片 */
}
```

`MaxTransferBlocks` 是按当前 `BlockSize` 折算后的单次 NVMe 命令最大块数。`Mdts` 的含义是 `2^Mdts × 内存页大小` 字节；页大小由 `Cap.Mpsmin` 计算（本驱动固定 CC.MPS=0，但这里仍用 CAP.Mpsmin 计算，和上游一致）。

##### 异步路径

条件：`Token != NULL && Token->Event != NULL`。

```c
Token->TransactionStatus = EFI_SUCCESS;

Request = AllocateZeroPool(sizeof(NVME_BLKIO2_REQUEST)); /* 64 字节 */
Request->Signature = 'NB2R';
Request->Token = Token;

OldTpl = gBS->RaiseTPL(TPL_NOTIFY);
InsertTailList(&Device->AsyncQueue, &Request->Link);   /* Device+0x108 */
gBS->RestoreTPL(OldTpl);

for (UINTN Remaining = NumberOfBlocks; Remaining > 0; ) {
    UINT32 Chunk = MIN(Remaining, MaxTransferBlocks);

    Subtask = AllocateZeroPool(sizeof(NVME_BLKIO2_SUBTASK)); /* 56 字节 */
    Subtask->Signature = 'NB2S';
    Subtask->IsLast = (Remaining <= MaxTransferBlocks);
    Subtask->NamespaceId = Device->NamespaceId;
    Subtask->BlockIo2Request = Request;

    gBS->CreateEvent(EVT_NOTIFY_SIGNAL /* 0x200 */,
                     TPL_NOTIFY /* 16 */,
                     AsyncIoCallback /* 0x20B8 */,
                     Subtask,
                     &Subtask->Event);      /* Subtask+0x20 */

    CommandPacket = AllocateZeroPool(56);
    Command       = AllocateZeroPool(44);
    Completion    = AllocateZeroPool(16);

    /* 构造 I/O 命令（见下） */
    Command->Cdw0.Opcode = Opcode;   /* 0x02 read / 0x01 write */
    Command->Nsid        = Device->NamespaceId;
    CommandPacket->TransferBuffer = Buffer;
    CommandPacket->TransferLength = Chunk * BlockSize;
    CommandPacket->CommandTimeout = 50,000,000;
    CommandPacket->QueueType      = NVME_IO_QUEUE;
    Command->Cdw10 = (UINT32)Lba;
    Command->Cdw11 = (UINT32)(Lba >> 32);
    Command->Cdw12 = ((Chunk - 1) & 0xFFFF);
    if (Opcode != 0x02)  /* Write */
        Command->Cdw12 |= 0x40000000;  /* bit30 FUA：Force Unit Access */
    Command->Flags = CDW10_VALID | CDW11_VALID | CDW12_VALID; /* 0x1C */

    CommandPacket->NvmeCmd        = Command;
    CommandPacket->NvmeCompletion = Completion;

    OldTpl = gBS->RaiseTPL(TPL_NOTIFY);
    InsertTailList(&Private->UnsubmittedSubtasks, &Subtask->Link);
    Request->UnsubmittedSubtaskNum++;
    gBS->RestoreTPL(OldTpl);

    Buffer += Chunk * BlockSize;
    Lba += Chunk;
    Remaining -= Chunk;
}

gBS->RestoreTPL(OldTpl);
return EFI_SUCCESS;
```

异步子任务生命周期：

1. BlockIo2 调用返回后，调用者拿到 `EFI_SUCCESS`，`Request` 已挂在 `Device->AsyncQueue`，所有 `Subtask` 挂在 `Private->UnsubmittedSubtasks`。
2. 1ms 定时器回调 `ProcessAsyncTaskList`（0x394）每次取 `UnsubmittedSubtasks` 中的子任务：
   - 从链表移除；
   - 递减 `Request->UnsubmittedSubtaskNum`；
   - 如果 `Token->TransactionStatus != EFI_SUCCESS`（前面子任务已经失败），直接清理该子任务；
   - 否则调用 `Private->PassThru.PassThru(..., Subtask->NamespaceId, Subtask->CommandPacket, Subtask->Event)`；
   - 返回 `EFI_NOT_READY`（异步 SQ 满）：把 subtask 放回链表头，恢复计数，结束本轮；
   - 返回其他错误：设置 `Token->TransactionStatus = EFI_DEVICE_ERROR`，清理；
   - 返回成功：把 subtask 移到 `Request->SubtasksQueue` 尾部；如果 `Subtask->IsLast` 则设置 `Request->LastSubtaskSubmitted = TRUE`。
3. 每个子任务完成时，异步 PassThru 的 CQ 处理会用 `Subtask->Event`（CreateEvent 创建，回调 `AsyncIoCallback` 0x20B8）来 `SignalEvent`，从而调用 `AsyncIoCallback`：
   - `CloseEvent(Event)`
   - 检查 CQE 状态：若 `Token->TransactionStatus == EFI_SUCCESS` 且 SCT/SC 非零，置 `EFI_DEVICE_ERROR`
   - 把 subtask 从 `Request->SubtasksQueue` 移除
   - 如果 `Request->SubtasksQueue` 为空且 `LastSubtaskSubmitted` 为真：移除 `Request->Link`，释放 Request，`SignalEvent(Token->Event)` 通知 BlockIo2 调用者
   - 释放 CommandPacket/Command/Completion/Subtask
4. 如果某个子任务失败，Token 置错误，剩余子任务被定时器清理；当所有子任务都被处理且 LastSubtaskSubmitted 后同样释放 Request 并信号调用者事件。

##### 同步阻塞路径

条件：`Token == NULL` 或 `Token->Event == NULL`。

1. 先等待 `Device->AsyncQueue`（Device+0x108）为空，避免和同一 namespace 的异步请求并发：
```c
while (!IsListEmpty(&Device->AsyncQueue)) {
    OldTpl = gBS->RaiseTPL(TPL_NOTIFY);
    IsEmpty = IsListEmpty(&Device->AsyncQueue);
    gBS->RestoreTPL(OldTpl);
    if (IsEmpty) break;
    gBS->Stall(100);
}
```
2. 按 `MaxTransferBlocks` 分片，循环：
   - 在栈上准备 56 字节 `CommandPacket`、44 字节 `Command`、16 字节 `Completion`
   - 填充与异步路径相同的 I/O 命令字段（Opcode、Nsid、TransferBuffer/Length、Timeout=5s、QueueType=1、Cdw10/11 LBA、Cdw12=(Chunk-1)|(write?FUA:0)、Flags=0x1C）
   - 调用 `Private->PassThru.PassThru(&Private->PassThru, Device->NamespaceId, &CommandPacket, NULL)` 同步提交
   - 成功后推进 Buffer/Lba；失败则 break
3. `RestoreTPL`，返回最后状态。

由于 `ReadBlocks`/`WriteBlocks` 的内部调用都可能拆成多条 5s 超时的 NVMe 命令，一次非常大的请求总耗时可能超过 5s，但每条命令有独立超时定时器。

#### 3.5.3 BlockIo Reset 与 ResetEx

`NvmeBlockIoReset`（0x21AC，长度 0x6B）：

```c
if (This == NULL) return EFI_INVALID_PARAMETER;
OldTpl = gBS->RaiseTPL(TPL_CALLBACK);
Device = (NVME_DEVICE_PRIVATE_DATA *)((UINT8 *)This - 0x70);
Private = Device->Controller;       /* Device+0x11C0 == This+0x1150 */
Status = NvmeControllerInit(Private);
gBS->RestoreTPL(OldTpl);
return EFI_ERROR(Status) ? EFI_DEVICE_ERROR : Status;
```

`NvmeBlockIoResetEx`（0x2934，长度 0xC3）：

```c
if (This == NULL) return EFI_INVALID_PARAMETER;
Device = (NVME_DEVICE_PRIVATE_DATA *)((UINT8 *)This - 0xA0);
Private = Device->Controller;

/* 等待控制器级异步队列和未提交子任务都清空 */
while (Private->AsyncPassThruQueue 非空 || Private->UnsubmittedSubtasks 非空) {
    OldTpl = gBS->RaiseTPL(TPL_NOTIFY);
    IsEmpty = IsListEmpty(&Private->AsyncPassThruQueue) &&
              IsListEmpty(&Private->UnsubmittedSubtasks);
    gBS->RestoreTPL(OldTpl);
    if (IsEmpty) break;
    gBS->Stall(100);
}

OldTpl = gBS->RaiseTPL(TPL_CALLBACK);
Status = NvmeControllerInit(Private);
gBS->RestoreTPL(OldTpl);
return EFI_ERROR(Status) ? EFI_DEVICE_ERROR : Status;
```

注意两者的差异：

- `BlockIo.Reset` 只检查 This，然后直接重新初始化控制器；不专门等待异步队列。
- `BlockIo2.ResetEx` 明确等待控制器级的 `AsyncPassThruQueue` 和 `UnsubmittedSubtasks` 都清空后才 reinit。
- 两者都把 `NvmeControllerInit` 的任何错误统一转换成 `EFI_DEVICE_ERROR`。
- `NvmeControllerInit` 会重新执行 CC disable/enable、重建 Admin 队列和两个 I/O 队列，因此 Reset 后队列状态重新从 0 开始。

#### 3.5.4 FlushBlocks（0x291C，长度 0x17）—— 重要定制点

原始字节（从 0x291C 开始）：

```text
48 f7 d9                  neg    rcx
48 b9 02 00 00 00 00 00 00 80  movabs rcx, 0x8000000000000002
48 1b c0                  sbb    rax, rax
48 f7 d0                  not    rax
48 23 c1                  and    rax, rcx
c3                        ret
```

用伪代码表示：

```c
if (This == NULL)
    return EFI_INVALID_PARAMETER;   /* 0x8000000000000002 */
else
    return EFI_SUCCESS;             /* 0 */
```

也就是说：

- **它不检查 Media、不检查是否有异步请求、不发 NVMe Flush 命令（opcode 0x00），直接返回 SUCCESS。**
- 这与上游 `NvmeBlockIoFlushBlocks` 不同：上游会构造 NVMe I/O Flush 命令并走 PassThru 提交。
- 但结合该驱动在每次写命令里都设置 `CDW12 bit30 = FUA`（Force Unit Access），每次写请求实际上都是强制写穿到非易失介质，因此 FlushBlocks 置空在功能上不会导致数据丢失，只是省掉了一次显式 flush 命令。这是很合理的“以 FUA 换实现简化”的定制。

#### 3.5.5 FlushBlocksEx（0x2A50，长度 0x9F）

```c
if (This == NULL) return EFI_INVALID_PARAMETER;
Device = (NVME_DEVICE_PRIVATE_DATA *)((UINT8 *)This - 0xA0);

/* 等待 Device->AsyncQueue 为空，做法同上（This+0x68 就是 Device+0x108） */
while (!IsListEmpty(&Device->AsyncQueue)) {
    OldTpl = gBS->RaiseTPL(TPL_NOTIFY);
    IsEmpty = IsListEmpty(&Device->AsyncQueue);
    gBS->RestoreTPL(OldTpl);
    if (IsEmpty) break;
    gBS->Stall(100);
}

if (Token != NULL && Token->Event != NULL) {
    Token->TransactionStatus = EFI_SUCCESS;
    gBS->SignalEvent(Token->Event);
}
return EFI_SUCCESS;
```

与上游 `NvmeBlockIoFlushBlocksEx` 行为一致：它不发送 NVMe Flush，只等待该 namespace 的异步 I/O 队列排空并信号 Token。

---

### 3.6 StorageSecurity（Security Send/Receive）

`StorageSecurity` 只在 `Identify Controller` 的 `OACS & 1` 时安装。其协议结构在设备对象 Device+0xF8：

```c
EFI_STORAGE_SECURITY_COMMAND_PROTOCOL {
    ReceiveData = 0x2BF4;
    SendData    = 0x2C90;
};
```

#### 3.6.1 公共辅助函数 `TrustTransferNvmeDevice`（0x2AF0，长度 0x102）

该函数把 UEFI Storage Security 参数转成 NVMe Admin Security Send (0x81) / Security Receive (0x82) 命令：

```c
TrustTransferNvmeDevice(Private, Buffer, SecurityProtocolId,
                        SecurityProtocolSpecificData, TransferLength,
                        IsSend, Timeout, TransferLengthOut)
{
    ZeroMem(&Packet, 56); ZeroMem(&Cmd, 44); ZeroMem(&Completion, 16);

    Packet.CommandTimeout = Timeout;
    Packet.TransferBuffer = Buffer;
    Packet.TransferLength = TransferLength;
    Packet.QueueType      = NVME_ADMIN_QUEUE;
    Packet.NvmeCmd        = &Cmd;
    Packet.NvmeCompletion = &Completion;

    /* opcode: send=0x81, receive=0x82 */
    Cmd.Cdw0.Opcode = IsSend ? 0x81 : 0x82;
    Cmd.Nsid = 0;

    /* CDW10: bits[31:24] = SECP, bits[23:8] = byte-swapped SPSP */
    Cmd.Cdw10 = ((UINT32)SecurityProtocolId << 24) |
                ((UINT32)SwapBytes16(SecurityProtocolSpecificData) << 8);
    /* CDW11: TransferLength */
    Cmd.Cdw11 = TransferLength;
    Cmd.Flags = CDW10_VALID | CDW11_VALID;  /* 0x0C */

    Status = Private->PassThru.PassThru(&Private->PassThru, 0, &Packet, NULL);

    if (TransferLengthOut != NULL) {
        *TransferLengthOut = EFI_ERROR(Status) ? 0 : TransferLength;
    }
    return Status;
}
```

说明：

- `SecurityProtocolId` 是 UEFI 的 Security Protocol ID（如 TCG、IEEE 1667 等），放在 NVMe Security Send/Receive 的 CDW10 bits[31:24] 的 `SECP` 字段。
- `SecurityProtocolSpecificData` 是 16 位值；NVMe 的 `SPSC` 字段要求大端字节序（相对于 UEFI 参数），所以二进制用 `SwapBytes16`（汇编中 `rol r11w, 8`）后左移 8 位放到 CDW10 bits[23:8]。
- `TransferLength` 同时写入 CDW11 和 CommandPacket.TransferLength；`Timeout` 由上层传入（不是固定 5s）。
- 由于 opcode 0x81/0x82 都是奇数/偶数？0x81/0x82 发送方向由 opcode bit0 决定：0x81 (bit0=1) 是 host->controller，PassThru 选 BusMasterRead；0x82 (bit0=0) 是 controller->host，选 BusMasterWrite，符合 Security Send/Receive 方向。

#### 3.6.2 `NvmeStorageSecurityReceiveData`（0x2BF4，长度 0x99）

```c
/* 参数校验：PayloadBuffer 或 PayloadTransferSize 为空，或 PayloadBufferSize 为 0 */
if (PayloadBuffer == NULL || PayloadTransferSize == NULL || PayloadBufferSize == 0)
    return EFI_INVALID_PARAMETER;

/* This 是 Device+0xF8（StorageSecurity 内嵌在 Device 中）；
   BlockIo.Media 指针位于 Device+0x78，因此 This-0x80 正好指向 Media 指针 */
Media = *(EFI_BLOCK_IO_MEDIA **)((UINT8 *)This - 0x80);

if (MediaId != Media->MediaId) return EFI_MEDIA_CHANGED;
if (!Media->MediaPresent)     return EFI_NO_MEDIA;        /* 0x0C */

return TrustTransferNvmeDevice(...,
                               IsSend = FALSE,
                               Timeout,
                               PayloadTransferSize);
```

#### 3.6.3 `NvmeStorageSecuritySendData`（0x2C90，长度 0x85）

```c
/* 参数校验：PayloadBuffer 为空但 PayloadBufferSize 非 0 时非法 */
if (PayloadBuffer == NULL && PayloadBufferSize != 0)
    return EFI_INVALID_PARAMETER;

Media = *(EFI_BLOCK_IO_MEDIA **)((UINT8 *)This - 0x80);
if (MediaId != Media->MediaId) return EFI_MEDIA_CHANGED;
if (!Media->MediaPresent)     return EFI_NO_MEDIA;

return TrustTransferNvmeDevice(...,
                               IsSend = TRUE,
                               Timeout,
                               NULL /* 无输出长度 */);
```

注意 Receive/Send 的 `Media` 校验使用了 `This-0x80` 的指针：StorageSecurity=0xF8，Media 指针位于 Device+0x78（BlockIo.Media），差 0x80，因此 `This-0x80` 正好是 Device+0x78 的 qword（Media 指针）；这个负偏移的硬编码进一步说明这些协议结构是内嵌在 Device 对象里的。

---

### 3.7 异步定时器与 BlockIo2 回调

#### 3.7.1 `ProcessAsyncTaskList`（0x394，长度 0x37F）

创建位置：Start 中 `CreateEvent(EVT_TIMER|EVT_NOTIFY_SIGNAL, TPL_NOTIFY, 0x394, Private, &Private->TimerEvent)`，周期 1ms（10000 × 100ns）。

回调主要做两件事：

**第一部分：推进未提交的 BlockIo2 子任务**

```c
while (!IsListEmpty(&Private->UnsubmittedSubtasks)) {
    Link = RemoveHeadList(&Private->UnsubmittedSubtasks);
    Subtask = NVME_BLKIO2_SUBTASK_FROM_LINK(Link);
    Request = Subtask->BlockIo2Request;
    Request->UnsubmittedSubtaskNum--;

    if (Request->Token->TransactionStatus != EFI_SUCCESS) {
        /* 前序子任务已失败，直接清理本 subtask */
        CleanupSubtask(Subtask);
        continue;
    }

    Status = Private->PassThru.PassThru(&Private->PassThru,
                                         Subtask->NamespaceId,
                                         Subtask->CommandPacket,
                                         Subtask->Event);
    if (Status == EFI_NOT_READY) {
        /* 异步 SQ 满，放回链表头等待下一轮 */
        InsertHeadList(&Private->UnsubmittedSubtasks, &Subtask->Link);
        Request->UnsubmittedSubtaskNum++;
        break;
    } else if (EFI_ERROR(Status)) {
        Request->Token->TransactionStatus = EFI_DEVICE_ERROR;
        CleanupSubtask(Subtask);
    } else {
        InsertTailList(&Request->SubtasksQueue, &Subtask->Link);
        if (Subtask->IsLast)
            Request->LastSubtaskSubmitted = TRUE;
    }
}
```

**第二部分：收割队列 2 的 CQ**

```c
Cq = Private->CqBuffer[2] + Private->CqHdbl[2].Cqh;  /* 16 字节 CQE */
while (Cq->Pt != Private->Pt[2]) {
    HasNewItem = TRUE;
    /* 在 Private->AsyncPassThruQueue 中按 Cq->Cid 找匹配的 AsyncRequest */
    for (Entry = AsyncPassThruQueue.Flink; Entry != &AsyncPassThruQueue;
         Entry = Entry->Flink) {
        AsyncRequest = NVME_PASS_THRU_ASYNC_REQ_FROM_THIS(Entry);
        if (AsyncRequest->CommandId == Cq->Cid) {
            CopyMem(AsyncRequest->Packet->NvmeCompletion, Cq, 16);
            Unmap(MapData/MapMeta/MapPrpList);
            FreeBuffer(PrpListNo, PrpListHost);
            RemoveEntryList(&AsyncRequest->Link);
            gBS->SignalEvent(AsyncRequest->CallerEvent);
            FreePool(AsyncRequest);
            break;
        }
    }

    Private->AsyncSqHead = Cq->SqHead;   /* 更新控制器已消费的 SQ 头 */
    Private->CqHdbl[2].Cqh++;
    if (Private->CqHdbl[2].Cqh > MIN(Cap.Mqes, 255)) {
        Private->CqHdbl[2].Cqh = 0;
        Private->Pt[2] ^= 1;
    }

    /* 下一个 CQE */
    Cq = Private->CqBuffer[2] + Private->CqHdbl[2].Cqh;
}

if (HasNewItem) {
    /* 写队列 2 的 CQHDBL 门铃 */
    Data = *(UINT32 *)&Private->CqHdbl[2];
    PciIo->Mem.Write(... CQHDBL_OFFSET(2, Cap.Dstrd), 1, &Data);
}
```

`AsyncSqHead` 的更新来自 CQE 中控制器报告的 `SqHead`，这是异步 SQ 满判断的基础。由于每次定时器只处理到当前已完成的 CQE，`AsyncPassThruQueue` 可能同时有多个异步命令在等待完成，按 CID 匹配即可。

#### 3.7.2 `AsyncIoCallback`（0x20B8，长度 0xF4）

由每个 BlockIo2 子任务的 `Subtask->Event`（EVT_NOTIFY_SIGNAL, TPL_NOTIFY）触发：

```c
gBS->CloseEvent(Event);
Subtask    = (NVME_BLKIO2_SUBTASK *)Context;
Completion = (NVME_CQ *)Subtask->CommandPacket->NvmeCompletion;
Request    = Subtask->BlockIo2Request;
Token      = Request->Token;

if (Token->TransactionStatus == EFI_SUCCESS) {
    /* CQE 状态字：bits[11:9] SCT 或 bits[8:1] SC 非零 */
    if ((Completion->Status & 0x0E00) || (Completion->Status & 0x01FE))
        Token->TransactionStatus = EFI_DEVICE_ERROR;
}

RemoveEntryList(&Subtask->Link);  /* 从 Request->SubtasksQueue 移除 */

if (IsListEmpty(&Request->SubtasksQueue) && Request->LastSubtaskSubmitted) {
    RemoveEntryList(&Request->Link);  /* 从 Device->AsyncQueue 移除 */
    FreePool(Request);
    gBS->SignalEvent(Token->Event);
}

FreePool(Subtask->CommandPacket->NvmeCmd);
FreePool(Subtask->CommandPacket->NvmeCompletion);
FreePool(Subtask->CommandPacket);
FreePool(Subtask);
```

注意：`AsyncIoCallback` 由事件通知触发，TPL 是 `TPL_NOTIFY`。它不直接操作硬件寄存器，只负责清理子任务和完成 BlockIo2 request。

---

### 3.8 ResetNotification：关机/复位前的 NVMe Shutdown

`NvmeShutdownAllControllers`（0x1ED8，长度 0x1DE）是 ResetNotification 的回调（注意函数签名应接收 ResetType/ResetStatus/DataSize/ResetData，但二进制实现没有使用这些参数）。

```c
VOID NvmeShutdownAllControllers(EFI_RESET_TYPE ResetType, EFI_STATUS ResetStatus,
                                UINTN DataSize, VOID *ResetData)
{
    Status = gBS->LocateHandleBuffer(ByProtocol, &gEfiPciIoProtocolGuid,
                                     NULL, &HandleCount, &Handles);
    if (EFI_ERROR(Status)) HandleCount = 0;

    for (i = 0; i < HandleCount; i++) {
        Status = gBS->OpenProtocolInformation(Handles[i], &gEfiPciIoProtocolGuid,
                                              &OpenInfos, &OpenInfoCount);
        if (EFI_ERROR(Status)) continue;

        for (j = 0; j < OpenInfoCount; j++) {
            /* 找 AgentHandle==gImageHandle 且以 BY_DRIVER 打开的 PciIo 记录 */
            if ((OpenInfos[j].Attributes & EFI_OPEN_PROTOCOL_BY_DRIVER /*0x10*/) &&
                OpenInfos[j].AgentHandle == gImageHandle /*0x45B8*/) {
                Status = gBS->OpenProtocol(OpenInfos[j].ControllerHandle,
                                           &gEfiNvmExpressPassThruProtocolGuid,
                                           &NvmePassThru, NULL, NULL,
                                           EFI_OPEN_PROTOCOL_GET_PROTOCOL /*2*/);
                if (EFI_ERROR(Status)) continue;

                Private = (NVME_CONTROLLER_PRIVATE_DATA *)((UINT8 *)NvmePassThru - 0x48);
                PciIo = Private->PciIo;  /* 从 PassThru-0x28 取出 */

                /* 读 CC (0x14)，设置 SHN = 01b (normal shutdown) */
                PciIo->Mem.Read(PciIo, EfiPciIoWidthUint32, 0, 0x14, 1, &Cc);
                Cc = (Cc & 0xFFFF3FFF) | 0x4000;  /* bit15=0, bit14=1 */
                PciIo->Mem.Write(PciIo, EfiPciIoWidthUint32, 0, 0x14, 1, &Cc);

                /* 轮询 CSTS.SHST 直到 == 10b (bits[3:2] = 2) */
                PciIo->PollMem(PciIo, EfiPciIoWidthUint32, 0, 0x1C,
                               0x0000000C /* mask SHST */,
                               0x00000008 /* value 10b */,
                               450000000 /* 45s, 100ns units */,
                               &Result);
            }
        }
        if (OpenInfos) gBS->FreePool(OpenInfos);
    }
    if (Handles) gBS->FreePool(Handles);
}
```

与上游对比：

- 上游（2017–2019）的实现是用 `gBS->Stall(10ms)` 循环 4500 次轮询 CSTS.SHST；当前上游（2026）进一步改成两轮遍历，第一轮写所有控制器 SHN，第二轮再轮询。
- 本二进制使用 `PciIo->PollMem` 一次调用、Mask=0x0C、Value=0x08、Delay=450,000,000（100ns 单位 = 45 秒），是单轮简化版。这是二进制中另一个明显的厂商定制/移植差异。
- 注意 `CC.SHN` 位域是 bits[15:14]：`(CC & 0xFFFF3FFF) | 0x4000` 清 bit15 置 bit14，即 `SHN=01b`（Normal shutdown）。写入后控制器开始把数据刷到非易失介质；CSTS.SHST=10b 表示 shutdown processing completed。

---

### 3.9 ComponentName / ComponentName2 / DiskInfo

#### 3.9.1 ComponentName 函数

`gNvmExpressComponentName`（0x44B8）与 `gNvmExpressComponentName2`（0x44A0）共享同一对实现函数：

- `GetDriverName`（0x2D7C，长度 0x33）
- `GetControllerName`（0x2DB0，长度 0x1B0）

`GetDriverName`：

```c
return LookupUnicodeString2(
    Language,
    This->SupportedLanguages,
    mNvmExpressDriverNameTable,      /* .data 0x44F0 */
    DriverName,
    (BOOLEAN)(This == &gNvmExpressComponentName) /* 旧协议用 ISO 639 匹配 */
);
```

`GetControllerName` 逻辑较复杂（0x2DB0）：

1. 检查 This、ControllerHandle、ControllerName 参数。
2. 尝试 `OpenProtocol(ControllerHandle, PciIoGuid, &PciIo, DriverBindingHandle, ControllerHandle, EFI_OPEN_PROTOCOL_BY_DRIVER)`：
   - 如果成功（说明此前没有以 BY_DRIVER 打开该控制器，即该控制器不是由本驱动管理的）：`CloseProtocol`，返回 `EFI_UNSUPPORTED`。
   - 如果返回 `EFI_ALREADY_STARTED`：说明控制器已由本驱动以 BY_DRIVER 打开，继续查询名称。
   - 其他错误：返回 `EFI_UNSUPPORTED`。
3. 如果 `ChildHandle == NULL`：使用默认控制器名表 `mNvmExpressControllerNameTable`（0x44D0，L"NVM Express Controller"）。
4. 如果 `ChildHandle != NULL`：
   - `gBS->OpenProtocolInformation(ControllerHandle, PciIoGuid, &OpenInfos, &Count)`；
   - 遍历 entries，找 `ControllerHandle == ChildHandle` 且 `(Attributes & EFI_OPEN_PROTOCOL_BY_CHILD_CONTROLLER /*0x08*/)` 的项，确认 ChildHandle 确实是本控制器管理的子设备；
   - `OpenProtocol(ChildHandle, BlockIoGuid, &BlockIo, DriverBindingHandle, ChildHandle, EFI_OPEN_PROTOCOL_GET_PROTOCOL /*2*/)`；
   - 通过 `Device = (NVME_DEVICE_PRIVATE_DATA *)((UINT8 *)BlockIo - 0x70)` 找到设备对象；
   - `ControllerNameTable = Device->ControllerNameTable`（Device+0x28）。
5. 用 `LookupUnicodeString2` 查表返回名称；`Iso639` 标志同样是 `This == &gNvmExpressComponentName`。

`LookupUnicodeString2`/`IsLanguageSupported`/`AddUnicodeString2` 这些 UefiLib 函数被链接进来（0x3F58/0x3FEC/0x4124），并没有使用外部库 IAT。

#### 3.9.2 DiskInfo

DiskInfo 模板（.data 0x4470）被复制到每个子设备 Device+0xC8：

| DiskInfo 字段 | Device 偏移 | 模板指针值 | 实现地址 | 行为 |
|---|---:|---:|---:|---|
| `InterfaceGuid` | 0xC8 | 0x4470 | `3AB14680-5D3F-4A4D-BCDC-CC380018C7F7` | NVMe interface |
| `Inquiry` | 0xD8 | 0x4480 | 0x2D18 | 恒返 `EFI_NOT_FOUND` |
| `Identify` | 0xE0 | 0x4488 | 0x2D24 | `*IdentifyDataSize >= 0x1000` 时复制 4096 字节 NamespaceData，然后总是设置 `*IdentifyDataSize = 0x1000`；空间不足返回 `EFI_BUFFER_TOO_SMALL` |
| `SenseData` | 0xE8 | 0x4490 | 0x2D18 | 恒返 `EFI_NOT_FOUND` |
| `WhichIde` | 0xF0 | 0x4498 | 0x2D70 | 恒返 `EFI_UNSUPPORTED` |

0x2D24 的反编译非常直接：

```c
Status = EFI_BUFFER_TOO_SMALL;
if (*IdentifyDataSize >= 0x1000) {
    Status = EFI_SUCCESS;
    CopyMem(IdentifyData, (UINT8 *)This + 0xF8, 0x1000); /* This+0xF8 = Device+0x1C0 NamespaceData */
}
*IdentifyDataSize = 0x1000;
return Status;
```

注意 `This + 0xF8`：DiskInfo 在 Device+0xC8，NamespaceData 在 Device+0x1C0，差 0xF8，正好对应。

---

## 4. 数据结构还原

本节列出逆向还原的私有结构体、协议虚表和异步对象。所有偏移均来自反编译中的实际访问。

### 4.1 `NVME_CONTROLLER_PRIVATE_DATA`（大小 328 = 0x148 字节）

| 偏移 | 大小 | 字段名 | 说明 |
|---:|---:|---|---|
| 0x00 | 4 | `Signature` | `'NVME'` = 0x454D564E |
| 0x08 | 8 | `ControllerHandle` | 控制器句柄 |
| 0x10 | 8 | `ImageHandle` | 本驱动 ImageHandle（Start 时写入 `This->DriverBindingHandle`） |
| 0x18 | 8 | `DriverBindingHandle` | 本驱动 DriverBindingHandle |
| 0x20 | 8 | `PciIo` | `EFI_PCI_IO_PROTOCOL *` |
| 0x28 | 8 | `PciAttributes` | `Attributes(Get)` 保存的原始 PCI 属性 |
| 0x30 | 8 | `ParentDevicePath` | 控制器 DevicePath |
| 0x38 | 12 | `PassThruMode` | `EFI_NVM_EXPRESS_PASS_THRU_MODE`：Attributes(0x38)=0xF；IoAlign(0x3C)=8；NvmeVersion(0x40)=0x10100 |
| 0x44 | 4 | padding | 对齐到 8 字节 |
| 0x48 | 0x28 | `Passthru` | 5 个函数指针，见下表 |
| 0x70 | 8 | `ControllerData` | 4096 字节 Identify Controller 数据 |
| 0x78 | 8 | `Buffer` | 6 页 DMA 缓冲区 host 地址 |
| 0x80 | 8 | `BufferPciAddr` | 6 页 DMA 缓冲区 device 地址 |
| 0x88 | 8×3 | `SqBuffer[3]` | 0x88/0x90/0x98：三队列 SQ host 指针 |
| 0xA0 | 8×3 | `CqBuffer[3]` | 0xA0/0xA8/0xB0：三队列 CQ host 指针 |
| 0xB8 | 8×3 | `SqBufferPciAddr[3]` | 0xB8/0xC0/0xC8：三队列 SQ 物理地址 |
| 0xD0 | 8×3 | `CqBufferPciAddr[3]` | 0xD0/0xD8/0xE0：三队列 CQ 物理地址 |
| 0xE8 | 4×3 | `SqTdbl[3]` | 0xE8/0xEC/0xF0：每队列 SQ tail doorbell（含 UINT16 Sqt） |
| 0xF4 | 4×3 | `CqHdbl[3]` | 0xF4/0xF8/0xFC：每队列 CQ head doorbell（含 UINT16 Cqh） |
| 0x100 | 2 | `AsyncSqHead` | 异步 SQ head（来自 CQE SqHead） |
| 0x102 | 1 | `CreateIoQueue` | 内部创建队列标志 |
| 0x103 | 1×3 | `Pt[3]` | 0x103/0x104/0x105：CQ phase tag 缓存 |
| 0x106 | 2×3 | `Cid[3]` | 0x106/0x108/0x10A：每队列 16 位 CID 计数器 |
| 0x10C | 8 | `Cap` | 64 位 CAP：低 32 在 0x10C，高 32 在 0x110；TO 在 0x10F；DSTRD/CSS 在 0x110；MPSMIN 在 0x112 |
| 0x114 | 4 | padding | 对齐到 8 |
| 0x118 | 8 | `Mapping` | 6 页缓冲区的 PciIo Map cookie |
| 0x120 | 8 | `TimerEvent` | 1ms 周期定时器事件 |
| 0x128 | 16 | `AsyncPassThruQueue` | 异步 PassThru 请求链表头 |
| 0x138 | 16 | `UnsubmittedSubtasks` | 尚未提交给 PassThru 的 BlockIo2 子任务链表头 |

`Private+0x48` 的 PassThru 协议指针表：

| 偏移 | 字段 | 值 |
|---:|---|---:|
| 0x48 | `Mode` | `Private+0x38` |
| 0x50 | `PassThru` | 0x2F60 |
| 0x58 | `GetNextNamespace` | 0x3A34 |
| 0x60 | `BuildDevicePath` | 0x3B90 |
| 0x68 | `GetNamespace` | 0x3B30 |

注意 `Private->PassThru.PassThru`（+0x50）是函数指针，调用它时 `This` 参数要传 `&Private->PassThru`（即 Private+0x48）。因此内部函数里计算 `Private = This - 0x48`。

### 4.2 `NVME_DEVICE_PRIVATE_DATA`（大小 4552 = 0x11C8 字节）

| 偏移 | 大小 | 字段名 | 说明 |
|---:|---:|---|---|
| 0x00 | 4 | `Signature` | `'XSSD'` = 0x44535358 |
| 0x08 | 8 | `DeviceHandle` | 子设备句柄（安装协议时由 gBS 写入） |
| 0x10 | 8 | `ControllerHandle` | 父控制器句柄 |
| 0x18 | 8 | `DriverBindingHandle` | 本驱动 DriverBindingHandle |
| 0x20 | 8 | `DevicePath` | 完整子设备 DevicePath（父路径 + NVMe 节点 + End） |
| 0x28 | 8 | `ControllerNameTable` | `EFI_UNICODE_STRING_TABLE *`（ModelName 表） |
| 0x30 | 4 | `NamespaceId` | NSID |
| 0x38 | 8 | `NamespaceUuid` | EUI64（来自 NamespaceData+0x78） |
| 0x40 | 0x30 | `Media` | `EFI_BLOCK_IO_MEDIA`（布局见下） |
| 0x70 | 0x30 | `BlockIo` | `EFI_BLOCK_IO_PROTOCOL` |
| 0xA0 | 0x28 | `BlockIo2` | `EFI_BLOCK_IO2_PROTOCOL` |
| 0xC8 | 0x30 | `DiskInfo` | `EFI_DISK_INFO_PROTOCOL` |
| 0xF8 | 0x10 | `StorageSecurity` | `EFI_STORAGE_SECURITY_COMMAND_PROTOCOL` |
| 0x108 | 0x10 | `AsyncQueue` | 该 namespace 的 BlockIo2 Request 队列 |
| 0x118 | 8 | `NumBlocks` | 被清零但未使用的遗留字段（上游也有类似字段） |
| 0x120 | 0xA0 | `ModelName[80]` | 160 字节 UTF-16 控制器显示名 |
| 0x1C0 | 0x1000 | `NamespaceData` | 4096 字节 Identify Namespace 数据副本 |
| 0x11C0 | 8 | `Controller` | 指回 `NVME_CONTROLLER_PRIVATE_DATA` |
| 0x11C8 | — | 结束 | 总大小 4552 字节 |

#### Media 字段布局（Device+0x40）

| 偏移（Device 内） | Media 内偏移 | 字段 | 实际值 |
|---:|---:|---|---|
| 0x40 | 0x00 | `MediaId` | 0 |
| 0x44 | 0x04 | `RemovableMedia` | 0（DWORD 0x00000100 低位） |
| 0x45 | 0x05 | `MediaPresent` | 1（DWORD 0x00000100 次低字节） |
| 0x46 | 0x06 | `LogicalPartition` | 0 |
| 0x47 | 0x07 | `ReadOnly` | 0 |
| 0x48 | 0x08 | `WriteCaching` | 0 |
| 0x4C | 0x0C | `BlockSize` | `1 << Lbads`（LBAF[FLBAS&0xF]） |
| 0x50 | 0x10 | `IoAlign` | 8 |
| 0x58 | 0x18 | `LastBlock` | `NSZE - 1` |
| 0x60 | 0x20 | `LowestAlignedLba` | 1 |
| 0x68 | 0x28 | `LogicalBlocksPerPhysicalBlock` | 1 |
| 0x6C | 0x2C | `OptimalTransferLengthGranularity` | 0（Revision=REVISION2，不要求） |

注意 Media ID 为 0，MediaPresent=TRUE；块大小从 Identify Namespace 的 LBA Format 表中取 `Lbads`，即 `2^Lbads` 字节，支持 512/4096 等格式；写缓存标志为 FALSE，ReadOnly 为 FALSE。

#### Device 内嵌协议函数指针

| 协议字段 | Device 偏移 | 函数地址 | 推断函数名 |
|---|---:|---:|---|
| `BlockIo.Reset` | 0x80 | 0x21AC | `NvmeBlockIoReset` |
| `BlockIo.ReadBlocks` | 0x88 | 0x28C4 | `NvmeBlockIoReadBlocks`（wrapper） |
| `BlockIo.WriteBlocks` | 0x90 | 0x28F0 | `NvmeBlockIoWriteBlocks`（wrapper） |
| `BlockIo.FlushBlocks` | 0x98 | 0x291C | `NvmeBlockIoFlushBlocks`（stub） |
| `BlockIo2.ResetEx` | 0xA8 | 0x2934 | `NvmeBlockIoResetEx` |
| `BlockIo2.ReadBlocksEx` | 0xB0 | 0x29F8 | `NvmeBlockIoReadBlocksEx`（wrapper） |
| `BlockIo2.WriteBlocksEx` | 0xB8 | 0x2A24 | `NvmeBlockIoWriteBlocksEx`（wrapper） |
| `BlockIo2.FlushBlocksEx` | 0xC0 | 0x2A50 | `NvmeBlockIoFlushBlocksEx` |
| `DiskInfo.Inquiry` | 0xD8 | 0x2D18 | `NvmExpressDiskInfoInquiry` |
| `DiskInfo.Identify` | 0xE0 | 0x2D24 | `NvmExpressDiskInfoIdentify` |
| `DiskInfo.SenseData` | 0xE8 | 0x2D18 | `NvmExpressDiskInfoSenseData`（共享 stub） |
| `DiskInfo.WhichIde` | 0xF0 | 0x2D70 | `NvmExpressDiskInfoWhichIde` |
| `StorageSecurity.ReceiveData` | 0xF8 | 0x2BF4 | `NvmeStorageSecurityReceiveData` |
| `StorageSecurity.SendData` | 0x100 | 0x2C90 | `NvmeStorageSecuritySendData` |

### 4.3 异步对象结构

#### `NVME_BLKIO2_REQUEST`（64 = 0x40 字节，Signature `'NB2R'`）

| 偏移 | 大小 | 字段 | 说明 |
|---:|---:|---|---|
| 0x00 | 4 | `Signature` | `'NB2R'` |
| 0x08 | 16 | `Link` | 挂在 `Device->AsyncQueue` 上的 LIST_ENTRY |
| 0x18 | 8 | `Token` | 调用者提供的 `EFI_BLOCK_IO2_TOKEN *` |
| 0x20 | 8 | `UnsubmittedSubtaskNum` | 尚未提交的 subtask 数量 |
| 0x28 | 1 | `LastSubtaskSubmitted` | 最后一个 subtask 是否已经提交（用于判断何时释放 Request） |
| 0x30 | 16 | `SubtasksQueue` | 已提交 subask 的等待完成队列 |

#### `NVME_BLKIO2_SUBTASK`（56 = 0x38 字节，Signature `'NB2S'`）

| 偏移 | 大小 | 字段 | 说明 |
|---:|---:|---|---|
| 0x00 | 4 | `Signature` | `'NB2S'` |
| 0x08 | 16 | `Link` | 挂在 `UnsubmittedSubtasks` 或 `Request->SubtasksQueue` |
| 0x18 | 1 | `IsLast` | 是否为该 Request 的最后一个子任务 |
| 0x1C | 4 | `NamespaceId` | 子任务目标 namespace |
| 0x20 | 8 | `Event` | `CreateEvent(EVT_NOTIFY_SIGNAL, TPL_NOTIFY, AsyncIoCallback, Subtask, &Event)` |
| 0x28 | 8 | `CommandPacket` | `EFI_NVM_EXPRESS_PASS_THRU_COMMAND_PACKET *`（56 字节） |
| 0x30 | 8 | `BlockIo2Request` | 指回所属 Request |

#### `NVME_PASS_THRU_ASYNC_REQ`（88 = 0x58 字节，Signature `'NPAR'`）

| 偏移 | 大小 | 字段 | 说明 |
|---:|---:|---|---|
| 0x00 | 4 | `Signature` | `'NPAR'` |
| 0x08 | 16 | `Link` | 挂在 `Private->AsyncPassThruQueue` |
| 0x18 | 8 | `Packet` | 调用者传入的 `EFI_NVM_EXPRESS_PASS_THRU_COMMAND_PACKET *` |
| 0x20 | 2 | `CommandId` | SQE CID，用于匹配 CQE |
| 0x28 | 8 | `MapPrpList` | PRP List 的 PciIo Map cookie |
| 0x30 | 8 | `PrpListNo` | PRP List 页数 |
| 0x38 | 8 | `PrpListHost` | PRP List host 地址（释放用） |
| 0x40 | 8 | `MapData` | TransferBuffer 的 Map cookie |
| 0x48 | 8 | `MapMeta` | MetadataBuffer 的 Map cookie |
| 0x50 | 8 | `CallerEvent` | 调用者传入的完成事件 |

### 4.4 NVMe 命令/完成数据结构与寄存器结构

#### `NVME_SQ`（64 字节 SQE）

```text
偏移 0x00: CDW0: Opc[7:0] | Fuse[9:8] | PSDT[15:14]? | CID[31:16]
实际代码写入: Opc=byte0, Fuse=byte1低2位, Cid=word at +2
偏移 0x04: Nsid (UINT32)
偏移 0x08: Rsvd2 (UINT64，CDW2/CDW3)
偏移 0x10: Mptr (UINT64，Metadata 物理地址)
偏移 0x18: Prp[0] (UINT64)
偏移 0x20: Prp[1] (UINT64)
偏移 0x28: Payload.Raw.Cdw10
偏移 0x2C: Payload.Raw.Cdw11
偏移 0x30: Payload.Raw.Cdw12
偏移 0x34: Payload.Raw.Cdw13
偏移 0x38: Payload.Raw.Cdw14
偏移 0x3C: Payload.Raw.Cdw15
```

由于 `CC.IOSQES=6`，每条 SQE 正好 2^6=64 字节，一个 4KB 队列页可容纳 64 个 SQE；异步 SQ 最大深度 `MIN(Mqes,63)+1` 也是基于 4KB 页最多 64 项。

#### `NVME_CQ`（16 字节 CQE）

```text
偏移 0x00: Dword0 (Command Specific Result)
偏移 0x04: Dword1 (Reserved)
偏移 0x08: SqHead (UINT16) | SqId (UINT16)  (NVMe DW2)
偏移 0x0C: Cid (UINT16)                     (NVMe DW3 低 16 位)
偏移 0x0E: Status word (UINT16):
    bit0     = Phase Tag (P)
    bits1-8  = Status Code (SC)
    bits9-11 = Status Code Type (SCT)
```

代码判断完成项的两种常见写法：

```c
/* phase 比较：byte[CQE + 14] & 1 */
if ((Cqe->Status & 1) != Private->Pt[QueueId]) { ... }

/* 错误判断：SCT != 0 或 SC != 0 */
if ((Cqe->Status & 0x0E00) || (Cqe->Status & 0x01FE)) {
    Status = EFI_DEVICE_ERROR;
}
```

#### Admin/I/O 命令 opcode（本驱动实际使用的）

| Opcode | 命令 | 使用位置 |
|---:|---|---|
| 0x01 | Admin Create I/O Submission Queue | `NvmeControllerInit` 创建 SQ |
| 0x02 | I/O Read | BlockIo 读 |
| 0x01 | I/O Write | BlockIo 写 |
| 0x05 | Admin Create I/O Completion Queue | `NvmeControllerInit` 创建 CQ |
| 0x06 | Admin Identify | Identify Controller (CNS=1) / Identify Namespace (CNS=0) |
| 0x81 | Admin Security Send | StorageSecurity.SendData |
| 0x82 | Admin Security Receive | StorageSecurity.ReceiveData |

#### 协议/队列常量

| 常量 | 值 | 含义 |
|---|---:|---|
| `EFI_NVM_EXPRESS_PASS_THRU_MODE.Attributes` | 0x0F | PHYSICAL(1)\|LOGICAL(2)\|NONBLOCKIO(4)\|CMD_SET_NVM(8) |
| `IoAlign` | 8 | 传输缓冲区/元数据缓冲区对齐要求 |
| `NvmeVersion` | 0x10100 | NVMe 1.1 |
| `NVME_MAX_QUEUES` | 3 | Admin + 同步 I/O + 异步 I/O |
| 同步 SQ/CQ 深度 | 2 entries | `QSIZE=1`（0-based） |
| 异步 SQ 最大深度 | 64 entries | `QSIZE=MIN(Mqes,63)`（0-based） |
| 异步 CQ 最大深度 | 256 entries | `QSIZE=MIN(Mqes,255)`（0-based） |
| Admin/Blocking 通用超时 | 50,000,000 × 100ns = 5s | `Packet->CommandTimeout` |
| 异步处理定时器周期 | 10,000 × 100ns = 1ms | `SetTimer(TimerPeriodic, 10000)` |
| Shutdown 超时 | 450,000,000 × 100ns = 45s | ResetNotification PollMem Delay |

### 4.5 `.data` 中的协议结构与函数指针（逐一列举）

#### DriverBinding（0x4440，48 字节）

| 偏移 | 字段 | 值/指向 |
|---:|---|---|
| 0x4440 | `Supported` | 0x714 |
| 0x4448 | `Start` | 0x870 |
| 0x4450 | `Stop` | 0x1290 |
| 0x4458 | `Version` | 0x10 |
| 0x4460 | `ImageHandle` | 入口点写为 ImageHandle |
| 0x4468 | `DriverBindingHandle` | 入口点写为 ImageHandle |

#### DiskInfo 模板（0x4470，48 字节）

| 地址 | 字段 | 值 |
|---:|---|---:|
| 0x4470 | `InterfaceGuid` | `3AB14680-5D3F-4A4D-BCDC-CC380018C7F7` |
| 0x4480 | `Inquiry` | 0x2D18 |
| 0x4488 | `Identify` | 0x2D24 |
| 0x4490 | `SenseData` | 0x2D18 |
| 0x4498 | `WhichIde` | 0x2D70 |

#### ComponentName2（0x44A0，未安装）与 ComponentName（0x44B8，已安装）

| 地址 | 字段 | 值 |
|---:|---|---:|
| 0x44A0 | `ComponentName2.GetDriverName` | 0x2D7C |
| 0x44A8 | `ComponentName2.GetControllerName` | 0x2DB0 |
| 0x44B0 | `ComponentName2.SupportedLanguages` | 0x4514 `"en"` |
| 0x44B8 | `ComponentName.GetDriverName` | 0x2D7C |
| 0x44C0 | `ComponentName.GetControllerName` | 0x2DB0 |
| 0x44C8 | `ComponentName.SupportedLanguages` | 0x4510 `"eng"` |

### 4.6 子设备安装的协议/结构汇总

| 协议 | 安装位置 | 结构（Device 内偏移） |
|---|---|---|
| `DevicePath` | 子设备句柄 | 堆上分配，指针 `Device->DevicePath`（+0x20） |
| `BlockIo` | 子设备句柄 | Device+0x70 |
| `BlockIo2` | 子设备句柄 | Device+0xA0 |
| `DiskInfo` | 子设备句柄 | Device+0xC8 |
| `StorageSecurity`（条件 OACS bit0） | 子设备句柄 | Device+0xF8 |
| `DevicePath` 节点 | 完整路径末尾 | NVMe 节点：Type=3, SubType=0x17, Length=16, NamespaceId(+4), EUI64(+8)；最后由 End Node `7f ff 04 00` 结束 |

---

## 5. 全函数表（38 个实质函数）

### 5.1 为什么 IDA 只自动识别了 4 个函数

这个 PE 没有导入表，几乎所有的调用都是通过 `gBS->...` 函数表间接调用，协议函数指针也多放在 `.data` 里的结构体或运行时堆上的协议实例中。因此 IDA 的自动递归下降只识别了入口点、Unload 和两个被数据指针直接引用的函数（0x291C、0x3B30），其余函数需要手工根据 `.data` 函数指针、调用图、16 字节对齐和 `CC` padding 补定义。

本报告通过以下方式重建了完整函数集合：

- 从 `.data` 0x4440 DriverBinding、0x4470 DiskInfo 模板、0x44A0/0x44B8 ComponentName、子设备协议函数指针出发；
- 从入口 `InstallMultipleProtocolInterfaces`、PassThru 结构、调用指令的目标等反向追踪；
- 用 IDA 定义函数后反编译/反汇编确认边界；
- 用 PE 文件中的 `0xCC` 对齐填充验证每个函数的结尾。

最终得到 **38 个实质函数**（不含纯 padding；0x291C 和 0x3B30 不在 IDA 自动列表中）。

### 5.2 函数总表

> 说明：`长度` 为去掉尾部 0xCC padding 后的字节数；`类型` 中 `T` = thunk/wrapper，`S` = stub/空实现，`I` = 被内联吸收的上游逻辑。

| 地址 | 长度 | 推断 EDK2/驱动名称 | 类型 | 一句话职责 | 关键调用/关系 |
|---:|---:|---|---|---|---|
| 0x1C0 | 0x13D | `NvmExpressUnload` | — | 响应 LoadedImage->Unload，断开控制器并卸载 DriverBinding/ComponentName | gBS LocateHandleBuffer、DisconnectController、UninstallMultipleProtocolInterfaces、UninstallProtocolInterface、FreePool |
| 0x300 | 0x93 | `_ModuleEntryPoint` / DriverEntryPoint | I | 保存 gST/gBS/gImageHandle，设置 Unload，安装 DriverBinding+ComponentName | HandleProtocol(LoadedImage)、InstallMultipleProtocolInterfaces；写 0x1C0 到 LoadedImage+0x58 |
| 0x394 | 0x37F | `ProcessAsyncTaskList` | — | 1ms 定时器回调：提交未提交 BlockIo2 子任务、收割异步队列 2 的 CQE 并信号调用者 | 调用 0x2F60（异步 PassThru）、gBS SignalEvent/FreePool、PciIo Unmap/FreeBuffer |
| 0x714 | 0x159 | `NvmExpressDriverBindingSupported` | — | 检查 RemainingDevicePath 类型和 PCI ClassCode 01/08/02 | gBS OpenProtocol/CloseProtocol；PciIo->Pci.Read |
| 0x870 | 0xA1E | `NvmExpressDriverBindingStart` | I | 初始化控制器/队列/PassThru，枚举 namespace 并创建子设备 | 0x1788、0x16D8、0x3A34、0x3B30、0x3B90、0x3EE4/0x3CBC/0x3D30、0x4124；PciIo Map/AllocateBuffer；InstallMultipleProtocolInterfaces；LocateDevicePath；CreateEvent/SetTimer |
| 0x1290 | 0x445 | `NvmExpressDriverBindingStop` | I | 停止整个控制器或指定子设备，清理协议/内存/定时器/ResetNotification | 0x1788 不直接调用；gBS OpenProtocol/CloseProtocol/RaiseTPL/RestoreTPL/Stall/UninstallMultipleProtocolInterfaces；内联 FreeUnicodeStringTable |
| 0x16D8 | 0xAE | `NvmeIdentifyNamespace`（内部 helper） | — | 构造 Identify Namespace Admin 命令（CNS=0）并同步执行 | 0x3CBC ZeroMem、0x3D30 CopyMem；通过 Private+0x50 调 0x2F60 |
| 0x1788 | 0x74E | `NvmeControllerInit` | I | PCI 属性、CAP.CSS、控制器关闭/使能、AQA/ASQ/ACQ、Identify Controller、创建 I/O CQ/SQ | PciIo Attributes/Mem.Read/Mem.Write/PollMem；0x3EE4/0x3CBC/0x3D30；通过 Private+0x50 调 0x2F60；内联队列/寄存器 helper |
| 0x1ED8 | 0x1DE | `NvmeShutdownAllControllers` | — | ResetNotification 回调：遍历本驱动控制器，设置 CC.SHN=01b 并轮询 CSTS.SHST=10b | gBS LocateHandleBuffer/OpenProtocolInformation/OpenProtocol/FreePool；PciIo Mem.Read/Mem.Write/PollMem |
| 0x20B8 | 0xF4 | `AsyncIoCallback` | — | BlockIo2 子任务事件回调：检查 CQE 状态、移除子任务、完成 Request 并信号 Token | gBS CloseEvent/SignalEvent/FreePool；无硬件访问 |
| 0x21AC | 0x6B | `NvmeBlockIoReset` | — | BlockIo Reset：RaiseTPL(TPL_CALLBACK) 后调用 `NvmeControllerInit` 重置控制器 | 0x1788；gBS RaiseTPL/RestoreTPL |
| 0x2218 | 0x6AA | `NvmeBlockIoReadWrite` / `NvmeReadWrite` | I | BlockIo/BlockIo2 统一读写核心：参数校验、MDTS 分片、同步/异步提交、构造 I/O 命令 | 0x2F60、0x3EE4、0x3CBC；gBS RaiseTPL/RestoreTPL/Stall/CreateEvent；内联 NvmeRead/NvmeWrite/NvmeAsyncRead/NvmeAsyncWrite |
| 0x28C4 | 0x2A | `NvmeBlockIoReadBlocks` | T | BlockIo ReadBlocks 包装：传 Token=NULL、opcode=0x02、IsBlockIo2=0 调 0x2218 | → 0x2218 |
| 0x28F0 | 0x2A | `NvmeBlockIoWriteBlocks` | T | BlockIo WriteBlocks 包装：Token=NULL、opcode=0x01、IsBlockIo2=0 | → 0x2218 |
| 0x291C | 0x17 | `NvmeBlockIoFlushBlocks` | S | BlockIo FlushBlocks 空实现：This 为空返回 INVALID_PARAMETER，否则直接 SUCCESS；不发 NVMe Flush | 无调用 |
| 0x2934 | 0xC3 | `NvmeBlockIoResetEx` | — | BlockIo2 ResetEx：等待控制器异步队列清空后调用 `NvmeControllerInit` | 0x1788；gBS RaiseTPL/RestoreTPL/Stall |
| 0x29F8 | 0x2C | `NvmeBlockIoReadBlocksEx` | T | BlockIo2 ReadBlocksEx 包装：传 Token、opcode=0x02、IsBlockIo2=1 | → 0x2218 |
| 0x2A24 | 0x2C | `NvmeBlockIoWriteBlocksEx` | T | BlockIo2 WriteBlocksEx 包装：传 Token、opcode=0x01、IsBlockIo2=1 | → 0x2218 |
| 0x2A50 | 0x9F | `NvmeBlockIoFlushBlocksEx` | — | FlushBlocksEx：等待 Device->AsyncQueue 为空，向 Token->Event 发完成信号，不发 NVMe Flush | gBS RaiseTPL/RestoreTPL/Stall/SignalEvent |
| 0x2AF0 | 0x102 | `TrustTransferNvmeDevice` | — | 构造 Admin Security Send(0x81)/Receive(0x82) 命令并同步执行，处理 SPSP 字节序 | 0x3CBC/0x3D30；通过 Private+0x50 调 0x2F60 |
| 0x2BF4 | 0x99 | `NvmeStorageSecurityReceiveData` | — | StorageSecurity ReceiveData：校验参数和 Media，调用 TrustTransfer(IsSend=0) 并写回传输长度 | → 0x2AF0 |
| 0x2C90 | 0x85 | `NvmeStorageSecuritySendData` | — | StorageSecurity SendData：校验参数和 Media，调用 TrustTransfer(IsSend=1) | → 0x2AF0 |
| 0x2D18 | 0x0B | `NvmExpressDiskInfoInquiry` / `SenseData` | S | 恒返回 EFI_NOT_FOUND | 无 |
| 0x2D24 | 0x4B | `NvmExpressDiskInfoIdentify` | — | 若缓冲区 >= 4KB，复制 Device->NamespaceData；总是把 size 写为 4096，空间不足返 BUFFER_TOO_SMALL | → 0x3D30 CopyMem |
| 0x2D70 | 0x0B | `NvmExpressDiskInfoWhichIde` | S | 恒返回 EFI_UNSUPPORTED | 无 |
| 0x2D7C | 0x33 | `NvmExpressComponentNameGetDriverName` | — | 通过 LookupUnicodeString2 查询驱动名 "NVM Express Driver" | → 0x3FEC |
| 0x2DB0 | 0x1B0 | `NvmExpressComponentNameGetControllerName` | — | 验证控制器所有权/子设备关系，返回默认控制器名或子设备 ModelName | gBS OpenProtocol/CloseProtocol/OpenProtocolInformation/FreePool；→ 0x3FEC |
| 0x2F60 | 0xAD4 | `NvmExpressPassThru` | I | PassThru 核心：校验、队列选择、SQE 填充、DMA 映射/PRP 构造、门铃、异步/同步等待、CQE 处理、超时重初始化与 abort | 0x3CBC/0x3D30/0x3EE4；PciIo Map/Unmap/AllocateBuffer/FreeBuffer/Mem.Write；gBS CreateEvent/SetTimer/CheckEvent/CloseEvent/SignalEvent/RaiseTPL/RestoreTPL；0x1788；内联 NvmeCreatePrpList/AbortAsyncPassThruTasks |
| 0x3A34 | 0xFB | `NvmExpressGetNextNamespace` | — | 从 0xFFFFFFFF 或给定 NSID 求下一个 NSID，发 Identify Namespace 验证 | 0x3EE4/0x3CBC/0x3D30、0x16D8 |
| 0x3B30 | 0x5E | `NvmExpressGetNamespace` | — | 解析 NVMe DevicePath 节点（Type=3/SubType=0x17/len=16）得到 NamespaceId | 无子调用 |
| 0x3B90 | 0x12C | `NvmExpressBuildDevicePath` | — | 为指定 NSID 分配/构造 16 字节 NVMe DevicePath 节点（含 EUI64） | 0x3EE4/0x3CBC/0x16D8；gBS FreePool |
| 0x3CBC | 0x71 | `ZeroMem`（BaseMemoryLib） | — | 清零内存，按 8/4/1 字节优化 | 无 |
| 0x3D30 | 0x1B3 | `CopyMem`（BaseMemoryLib） | — | 内存复制，按 8/4/1 字节优化 | 无 |
| 0x3EE4 | 0x2E | `AllocatePool` wrapper | — | 调 gBS->AllocatePool(EfiBootServicesData, Size, &Buf)，失败返回 NULL | gBS+0x40 |
| 0x3F14 | 0x43 | `AllocateCopyPool` wrapper | — | 分配并复制（UefiLib/MemoryAllocationLib 风格） | → 0x3EE4、0x3D30 |
| 0x3F58 | 0x94 | `IsLanguageSupported` | — | 检查语言代码是否出现在 `;` 分隔的语言列表中（UefiLib） | 无子调用（字符串比较内联） |
| 0x3FEC | 0x138 | `LookupUnicodeString2` | — | 在 Unicode string table 中按语言查找字符串（UefiLib） | → 0x3F58 |
| 0x4124 | 0x24F | `AddUnicodeString2` | — | 向动态 Unicode string table 添加语言/字符串条目（UefiLib） | gBS AllocatePool/FreePool；0x3EE4/0x3D30（字符串复制内联） |

### 5.3 函数关系图（简化）

```text
Entry 0x300
 ├─ LoadedImage.Unload -> 0x1C0 NvmExpressUnload
 └─ gBS->InstallMultipleProtocolInterfaces
        ├─ DriverBinding 0x4440
        │    ├─ Supported 0x714
        │    ├─ Start 0x870
        │    │    ├─ 0x1788 NvmeControllerInit
        │    │    │    ├─ PciIo->Attributes/Mem.Read/Write/PollMem
        │    │    │    └─ Private->PassThru.PassThru -> 0x2F60
        │    │    ├─ 0x16D8 IdentifyNamespace
        │    │    ├─ 0x3A34 GetNextNamespace
        │    │    ├─ 0x3B30 GetNamespace
        │    │    ├─ 0x3B90 BuildDevicePath
        │    │    ├─ TimerEvent -> 0x394 ProcessAsyncTaskList
        │    │    │    ├─ 0x2F60 async PassThru (queue 2)
        │    │    │    └─ 0x20B8 AsyncIoCallback (event notify)
        │    │    └─ child protocols:
        │    │         ├─ BlockIo 0x70 -> 0x28C4/0x28F0/0x291C/0x21AC
        │    │         ├─ BlockIo2 0xA0 -> 0x29F8/0x2A24/0x2A50/0x2934
        │    │         ├─ DiskInfo 0xC8 -> 0x2D18/0x2D24/0x2D70
        │    │         └─ StorageSecurity 0xF8 -> 0x2BF4/0x2C90 -> 0x2AF0
        │    └─ Stop 0x1290
        └─ ComponentName 0x44B8 -> 0x2D7C/0x2DB0 -> 0x3FEC
```

---

## 6. 与原版 tianocore/edk2 `NvmExpressDxe` 的对比

### 6.1 代码来源与年代估计

综合特征来看，这个二进制不是直接从某一个干净的上游 tag 编译出来的，而是**在 EDK2 NvmExpressDxe 基础上做过厂商定制/裁剪**。最接近的上游基线是 **2019 年末到 2020 年左右**，依据如下：

- 包含 2019-10/11 之后才有的修复特征：
  - 异步 PassThru SQ 满检查 `(Sqt+1) % QueueSize == AsyncSqHead`；
  - Stop/Start 中 `UninstallMultipleProtocolInterfaces` 参数顺序为正确的 `(Handle, Guid, Interface, ..., NULL)`；
  - PassThru 中 CreateIoQueue 外部创建 I/O 队列拒绝逻辑；
  - BlockIo2 异步请求/子任务结构和 ResetNotification 处理框架。
- 不包含 2022 年之后上游的若干改动：
  - 没有把 PCI 属性设置挪到 Start 的新结构（仍放在 `NvmeControllerInit`）；
  - 没有 2022 年加入的元数据 `Ms != 0` 检查；
  - 没有 2024 年加入的 MediaSanitize 协议；
  - 没有当前上游 DriverSupportedEfiVersion 的安装；
  - 没有当前上游 2026 年对 shutdown 的两轮轮询/Stall 重构、Start 错误路径关闭 DevicePath 的修复等。
- 但包含 `Cap.Css & 1` 检查（该检查常见于 2022 年后的上游修复），可能是厂商自行合入的安全修复或从更新版本回移。

因此结论是：**骨架年代约 2019–2020，厂商在此基础上做了裁剪和功能替换；不能简单标记为某个官方 tag 的原样编译。**

### 6.2 功能对照表

| 功能/行为 | 本二进制 | 上游 EDK2 NvmExpressDxe | 备注 |
|---|---|---|---|
| UEFI Driver Model（Supported/Start/Stop） | 有 | 有 | 基本相同 |
| ComponentName（旧协议） | 安装，语言 `"eng"` | 通常 ComponentName + ComponentName2 都安装 | 本二进制 `PcdComponentName2Disable` 效果 |
| ComponentName2 | 结构存在，但不安装 | 通常安装 | `.data` 0x44A0 未被入口引用 |
| DriverSupportedEfiVersion | 无 | 当前上游有 | GUID 0x... 不存在 |
| LoadedImage.Unload | 有，0x1C0 | 有 | 通过 `DisconnectController` 触发 Stop |
| 64-bit DMA / DAC | `0x8700` 一次使能（IO/MEM/BM/DAC） | 老版分步 Enable，新版在 Start 处理 | 本二进制在 `NvmeControllerInit` 内 |
| CAP.CSS 检查 | 检查 bit0（bit37） | 有 | 匹配新修正 |
| CC 关闭/使能 | 有 | 有 | CC=0x00460001 |
| Admin Queue 深度 | 2/2 | 2/2 | 相同 |
| I/O 队列数量 | 2（同步 + 异步） | 2（同步 + 异步） | 相同 |
| 异步 SQ/CQ 深度 | 最大 64/256 | 最大 64/256 | 相同 |
| BlockIo Revision | 0x20001（REVISION2） | 0x20001 | 没有 REVISION3 的 OptimalTransferLengthGranularity |
| BlockIo2 | 支持（同步/异步 token） | 支持 | 相同框架 |
| BlockIo.FlushBlocks | **stub，直接返回 SUCCESS** | 发送 NVMe Flush | **明显定制差异** |
| 写命令 FUA | 所有写命令 CDW12 bit30=1 | 相同 | 所以 FlushBlocks 置空在数据一致性上可接受 |
| StorageSecurity | 条件安装（OACS bit0） | 条件安装 | 相同 |
| DiskInfo | Inquiry/SenseData NOT_FOUND，Identify 返回 4KB，WhichIde UNSUPPORTED | 相同 | 实现一致 |
| MediaSanitize | 无 | 当前上游有 | 旧基线/裁剪 |
| ResetNotification | 有，单轮 PollMem 45s | 老版 Stall 10ms 循环；新版两轮 | **定制简化** |
| PassThru 仅 PRP | 是（Psdt=0） | 是 | 无 SGL |
| PassThru 外部创建 I/O 队列 | 拒绝 | 拒绝 | 相同 |
| MDTS 截断 | 截断 TransferLength 并返 EFI_BAD_BUFFER_SIZE | 相同 | 相同 |
| PRP List 算法 | 511 数据项/页链式 | 相同 | 内联实现 |
| ModelName | 去空格 `MN + " " + SN`，无 EUI64 | `"%a-%a-%lx"`（SN-MN-EUI64） | **明显定制** |
| 异步定时器 | 1ms，EVT_TIMER\|EVT_NOTIFY_SIGNAL，TPL_NOTIFY | 相同 | `NVME_HC_ASYNC_TIMER = 10000` |
| 中断/MSI-X | 无 | 无 | 纯轮询 |
| CSTS.CFS fatal 检查 | 无 | 无/有限 | 超时依靠 PollMem 和重初始化 |
| S3/ExitBootServices 回调 | 无 | 无/无 | 只有 ResetNotification |
| 编译器/链接优化 | 大量函数内联，仅 38 函数 | 未内联时函数数量更多 | 可能 LTO/链接时优化；DEBUG 字符串被裁剪 |

### 6.3 具体“厂商定制”证据

1. **FlushBlocks 是 0x17 字节的极简桩**（字节序列见 3.5.4），既不查 Media 也不发 NVMe Flush。上游同名函数会构造 `NVME_IO_FLUSH_OPC` 命令走 PassThru。
2. **ModelName 生成逻辑不同**：二进制把 ControllerData->Mn 去尾部空格转 Unicode，追加一个空格，再把 ControllerData->Sn 去尾部空格转 Unicode，最后 NUL；不含 NamespaceUuid/EUI64。上游是 `UnicodeSPrintAsciiFormat("%a-%a-%lx", Sn, Mn, Eui64)`。
3. **ResetNotification 关机实现是单次 PollMem**：`PollMem(CSTS, Mask=0x0C, Value=0x08, Delay=450000000)`；上游老版是 `Stall(10ms)` 循环 4500 次，新版两轮遍历。
4. **PCI 属性掩码合并为 0x8700 且在 `NvmeControllerInit` 里设置**：上游旧版分 `EFI_PCI_DEVICE_ENABLE` 与 DAC 两次调用；新版把 DAC 移到 Start。
5. **没有安装 DriverSupportedEfiVersion**：当前上游会在入口点安装；二进制里连该协议 GUID 都没有。
6. **ComponentName2 结构未安装**：二进制里 ComponentName2 的代码和数据完整保留（0x44A0），但入口仅安装旧 ComponentName，像是 PCD 禁用而非删除代码。
7. **LTO/内联痕迹明显**：`Start` 里内联了 `DiscoverAllNamespaces`/`EnumerateNvmeDevNamespace`，`NvmeControllerInit` 里内联了寄存器/队列 helper，`PassThru` 里内联了 PRP list 和 abort，`Stop` 里内联了 FreeUnicodeStringTable；入口点内联了 EfiLibInstallDriverBindingComponentName2。这也是它只有 38 个函数、17.5 KB 的原因。

### 6.4 已知缺陷/风险点

- **Start 早期错误路径泄漏 DevicePath**：DevicePath 打开成功后，若 PciIo Open 返回非 ALREADY_STARTED 错误，Start 直接 `return Status`，没有 `CloseProtocol(DevicePath)`。这是旧版上游也出现过的问题，当前上游已补。
- **MPSMIN 不校验**：固定按 4KB 页配置 CC.MPS=0、使用 4096 常量构造 PRP/队列；如果控制器不满足 4KB 最小页假设（规范上很少见），行为未定义。
- **SGL 不支持**：`Psdt=0`，只能 PRP；调用者若期望 SGL 会失败或行为未定义。
- **稀疏 namespace 枚举**：`GetNextNamespace` 对每个候选 NSID 只发一次 Identify，失败就返回错误，Start 外层循环收到错误就结束。若 namespace ID 不连续且中间 ID 的 Identify 返回错误，后面的 namespace 可能不会被扫描到。
- **无 CSTS.CFS 显式检查**：控制器 Fatal 状态通常通过命令超时体现；超时路径会 reinit 控制器并 abort 异步任务，但没有专门读取 CFS 或上报更细错误。
- **`NumBlocks` 字段未使用**：Device+0x118 只在分配/清零时存在，后续未写入或读取，属于遗留结构字段。
- **`gST` 保存未使用**：0x45A8 被入口写入但没有任何 xref 读取；实际所有服务都走 `gBS`。
- **`GetNextNamespace` 不检查 `Ncap==0`**：它只验证 Identify 成功；`Ncap==0` 的过滤在 Start 主枚举流程中做，所以直接调用 PassThru.GetNextNamespace 的外部调用者可能拿到零容量 namespace。
- **安全命令的 SPSP 字节序**：`SwapBytes16` 是依据 NVMe Security Send/Receive 的 SPSC 字段要求；如果上层传入的 SPSP 字节序理解不一致，可能产生协议字段不匹配，这是实现细节需要保持与协议栈一致的地方。

---

## 7. 特别关注：平台/quirk 与 UEFI/EDK2 版本特征

### 7.1 平台/固件层面的 hack 与 quirk 总结

1. **只做 PCI class code 匹配，不做 vendor/device 白名单**：对“伪装成 NVMe 的异常设备”没有防护，完全是标准类驱动做法。Dell 13G R630/R730 等机器上任何 01/08/02 控制器都会被接管。
2. **没有专属 quirk 表**：没有针对特定 SSD/控制器型号的延迟、复位、队列深度、DMA 掩码修正。所有控制器走同一路径。
3. **BlockIo FlushBlocks 空实现**：通过所有写命令强制 FUA（CDW12 bit30）来保证写穿，从而省掉显式 NVMe Flush 命令。这是对“UEFI BlockIo Flush 语义”的实用简化，但对依赖 FlushBlocks 触发设备缓存刷新的上层（尤其非 FUA 场景如果有外部写入混合）需要知道此实现不发命令。
4. **ModelName 直接使用 Identify 的 MN/SN，格式简化**：去掉了 EUI64，适合在 UEFI Shell/Setup 中显示成 “型号 序列号”，但会在多 namespace 时导致同一控制器下不同 namespace 的显示名可能相同（如果上层按控制器名而非 namespace DevicePath 区分）。
5. **ResetNotification 单轮 PollMem 45s**：简化了上游的多控制器两轮扫描，在关机/复位场景只需靠 `gImageHandle` 找到本驱动控制器并写 CC.SHN；如果平台有多个 NVMe 控制器，会依次写并各自等他 45s，最坏总时间线性增加。
6. **ComponentName2 被裁掉**：只安装旧 ComponentName，兼容旧式查询。`GetDriverName`/`GetControllerName` 通过 `This == &gNvmExpressComponentName` 决定 ISO 639 与 RFC 4646 匹配模式。
7. **十分依赖 `DriverBindingHandle == ImageHandle`**：入口把 `ImageHandle` 同时写入 DriverBinding 的 ImageHandle 和 DriverBindingHandle，ResetNotification 用 `AgentHandle == gImageHandle`（0x45B8）来识别自己的 PciIo 打开记录。如果平台在别处复用 ImageHandle/驱动模型改变了 DriverBindingHandle，这个匹配会失效。这是 UEFI 驱动常见假设。
8. **DMA 缓冲区位宽假设**：`PciIo->Attributes` 尝试同时开启 IO/MEM/BUS_MASTER/DAC；若平台不支持 DAC（Supported 不含 0x8000），设备侧地址/PRP 仅使用 32 位可寻址的 CommonBuffer（取决于 PciIo 实现）。驱动本身没有单独的 32-bit bounce buffer 逻辑，依赖 PciIo 层的 DMA 抽象。

### 7.2 UEFI/EDK2 版本特征

#### 使用的 Boot Services（全部通过 `gBS` 偏移调用）

- 协议/句柄：`InstallMultipleProtocolInterfaces`、`UninstallMultipleProtocolInterfaces`、`InstallProtocolInterface`、`UninstallProtocolInterface`、`HandleProtocol`、`OpenProtocol`、`CloseProtocol`、`OpenProtocolInformation`、`LocateHandleBuffer`、`LocateProtocol`、`LocateDevicePath`、`DisconnectController`
- 内存：`AllocatePool`、`FreePool`
- 事件/定时：`CreateEvent`、`SetTimer`、`CheckEvent`、`CloseEvent`、`SignalEvent`
- TPL/延时：`RaiseTPL`、`RestoreTPL`、`Stall`

没有使用：
- `InstallProtocolInterface` 以外的旧式驱动配置协议；
- `ExitBootServices` 事件、`SetVirtualAddressMap`、`ConvertPointer` 等运行时服务；
- 中断相关协议（MSI/MSI-X、PciIo 中断注册）；
- `AllocatePages`/`FreePages`（队列缓冲区由 PciIo->AllocateBuffer 管理）；
- `GetMemoryMap`/`ExitBootServices`/`ResetSystem`（关机只写 NVMe 寄存器）。

#### 使用的协议/UEFI 版本相关结构

- **UEFI 2.x NVM Express Pass Thru**：
  - `EFI_NVM_EXPRESS_PASS_THRU_MODE` 三个字段（Attributes、IoAlign、NvmeVersion=0x10100）；
  - `EFI_NVM_EXPRESS_PASS_THRU_COMMAND_PACKET`（CommandTimeout、TransferBuffer/Length、MetadataBuffer/Length、QueueType、NvmeCmd、NvmeCompletion）；
  - `EFI_NVM_EXPRESS_COMMAND` 的 CDW0/FusedOperation、Flags、CDW2/3/10..15；
  - 属性值 `CMD_SET_NVM=0x8` 和 `NONBLOCKIO=0x4`，属于 UEFI 2.5 前后引入的 NVM Express Pass Thru 结构；`NvmeVersion=0x10100` 指向 NVMe 1.1。
- **BlockIo2 / BlockIo2 Token**：支持异步读写 token；BlockIo 版本仍是 REVISION2；未使用 REVISION3 的 `OptimalTransferLengthGranularity`。
- **StorageSecurity**：仅在 `OACS bit0` 时安装，使用 UEFI Storage Security 命令协议结构；未安装 MediaSanitize。
- **ResetNotification**：使用 `EFI_RESET_NOTIFICATION_PROTOCOL`（UEFI 2.5+），通过 `LocateProtocol` 可选地获取；没有该协议也不影响驱动加载，只是没有关机回调。
- **DiskInfo**：使用 `EFI_DISK_INFO_PROTOCOL` 的 NVMe Interface GUID，属于 UEFI 2.3+ 的存储信息接口。

#### 没有实现/没有使用的特性

- 没有 S3 resume、Suspend/Resume 回调；
- 没有 ExitBootServices 事件（因此 OS loader 调 ExitBootServices 前，本驱动不会自动 shutdown 控制器；只有 ResetNotification 在固件复位路径被调用）；
- 没有 MediaSanitize（2024+ 上游加入）；
- 没有 DriverSupportedEfiVersion 协议（当前上游入口安装）；
- 没有中断/MSI-X 完成通知，所有完成都是轮询或 1ms 定时器；
- 没有 SGL（Scatter-Gather List）支持；
- 没有多命名空间 fusing、namespace write protect、Format NVM 等高级管理命令封装；
- 没有 AER/DPC、PCIe 错误恢复逻辑。

### 7.3 教学总结：一个最小可用的 UEFI NVMe 驱动需要什么

从这份二进制可以抽出 UEFI NVMe 驱动的最小闭环：

1. **总线识别**：PCI class 01/08/02，`PciIo` 读配置空间；
2. **控制器初始化**：CAP/CC/CSTS/AQA/ASQ/ACQ 六个寄存器 + 4KB 对齐队列页 + Admin Identify Controller；
3. **I/O 队列**：至少 1 个 CQ + 1 个 SQ，通过 Admin Create I/O CQ/SQ 命令建立，CQ/SQ 深度来自 MQES；
4. **命令提交**：64 字节 SQE 填入 opcode/NSID/PRP/CDW，写 SQ tail doorbell；16 字节 CQE 轮询 phase tag，读 SQ head/status，写 CQ head doorbell；
5. **数据传送**：PRP1/PRP2 + PRP List，DMA Map/Unmap，DMA 方向根据 opcode 奇偶选择 BusMasterRead/Write；
6. **块设备抽象**：BlockIo 把 LBA/块数转换成 NVMe Read(0x02)/Write(0x01)，MDTS 分片，FUA 保证写穿；Identify Namespace 得到 NSZE、LBAF、EUI64；
7. **设备树**：每个 namespace 建 child handle，安装 DevicePath（Messaging 3/SubType 0x17）和 BlockIo/BlockIo2/DiskInfo；
8. **热路径与容错**：Admin/I/O 命令超时 -> 重新初始化控制器并 abort 异步任务；ResetNotification 关机前写 CC.SHN 并等 CSTS.SHST；
9. **异步扩展**：BlockIo2/Async PassThru 用请求-子任务分层，1ms 定时器充当“软件完成中断”。

这正是 UEFI 固件中 NVMe 支持的典型实现方式：**没有 OS 的中断/调度器生态，驱动用轮询和少量定时器，把 NVMe 的多队列命令协议压缩成一个足够启动系统的块设备栈。**

---

## 8. 关键结论与报告文件信息

- 完整函数表：38 个实质函数；入口 0x300，DriverBinding 0x4440，PassThru 0x2F60，ControllerInit 0x1788，BlockIo 核心 0x2218，异步定时器 0x394，ResetNotification 0x1ED8。
- 协议 GUID：见 1.6 节（全部直接从二进制字节解码验证）。
- 本二进制的核心定制：FlushBlocks 置空、ModelName 格式简化、ResetNotification 单轮 PollMem、PCI 属性合并/位置较老、ComponentName2 未安装、无 DriverSupportedEfiVersion。
- 与上游的关系：骨架最接近 2019–2020 年 EDK2 NvmExpressDxe，带有部分后续修复（CAP.CSS 检查等），但绝非原样 tag 编译，属于厂商裁剪/内联优化构建。
- 报告路径：`target\nvme-re\reports\NvmExpressDxe_5.md`
