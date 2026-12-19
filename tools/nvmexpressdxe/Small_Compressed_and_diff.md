# NvmExpressDxe 第 4 变体（Small_Compressed）容器分析、跨变体对照与来源判定

分析日期：2026-12-20  
分析对象（绝对路径）：

- `tools\nvmexpressdxe\NvmExpressDxe_4.ffs`
- `tools\nvmexpressdxe\NvmExpressDxe_5.ffs`
- `tools\nvmexpressdxe\NvmExpressDxe_Small.ffs`
- `tools\nvmexpressdxe\NvmExpressDxe_Small_Compressed.ffs`
- 已解压 PE：`target\nvme-re\pe\*.efi`
- Tiano 流：`target\nvme-re\compressed.tiano`
- 解压后的内层 section 流：`target\nvme-re\pe\Small_Compressed.raw`

本报告没有修改仓库内任何已有文件，仅写入本报告文件。

---

## 0. 结论速览

1. **4 个 `.ffs` 的 FFS 文件头完全同源**：File GUID 都是标准上游 `NvmExpressDxe.inf` 的 `5BE3BDF4-53CF-46A3-A6A9-73C34A6E5EE3`，Type 都是 `0x07`（`EFI_FV_FILETYPE_DRIVER`），Attributes 都是 `0x40`（`FFS_ATTRIB_CHECKSUM`），State 都是 `0xF8`（EDK2 FFS 有效文件的擦除极性编码）。名称差异只在各自的 **UI section（0x15）**：`NvmExpressDxe_4`、`NvmExpressDxe_5`、`NvmExpressDxe_Small`（Small 与 Small_Compressed 相同）。
2. **`NvmExpressDxe_Small_Compressed.ffs`（3829 B）是 Tiano/EFI 5-bit Huffman 标准压缩容器**，不是 LZMA：
   - 顶层只有一个 `EFI_SECTION_COMPRESSION`（type `0x01`），section size `0x0EDD`（3805）。
   - `uncompressed_length = 0x1770`（6000）；1 字节压缩类型 `0x01`（`EFI_STANDARD_COMPRESSION`，Tiano）。
   - Tiano stream 头：`comp_size = 0x0ECC`（3788）、`orig_size = 0x1770`（6000），位于文件偏移 `0x21`，payload 3788 B 位于 `0x29..0xEF4`。
   - 用 `tools/dellimg/src/tiano.rs`（EDK2 `TianoCompress.c` 的 5-bit Huffman 实现）解压得到 6000 B，SHA-256 `c8cef6085e8191ee36a6ced95d940d4b361da8c1874f32efffe9d6ee83bb8875`，**与 `NvmExpressDxe_Small.ffs` 从偏移 `0x18` 到文件尾的 6000 B 逐字节相同**。
   - 解压后的内层布局就是 `PE32 section (0x1744) + UI section (0x2C)`，无任何额外对齐填充。
3. **`Small_Compressed` 与 `Small` 的 PE 完全相同**：两者 PE 的 SHA-256 都是 `e9e252caf3e9dce716fb239a152fcf09ce6d2ca6d1b648a017d03ff79853c130`；`Small_Compressed.ffs` 与 `Small.ffs` 的最终字节差异只来自 compression section 包装（以及由此变化的 FFS Size/Checksum 字段）。
4. **来源/版本判定（强证据，来自 Win-Raid 作者原帖 + 二进制指纹双重印证）**：
   - `NvmExpressDxe_4`：Ethaniel 于 2018-04-18 发布，**基于 UDK2018**，并移植了 Small 的优化（更友好的型号/序列号格式）；PE 20,768 B、FFS 20,832 B，46 个函数。
   - `NvmExpressDxe_5`：Ethaniel 于 2021-09-20 发布，**基于 edk2-stable202108**，“without removing any functionality”，PE 17,920 B、FFS 17,984 B，38 个函数；二进制确认包含 2019–2021 的修复（BZ 2118 队列滚动修复、外部 IO queue 创建拒绝、无条件回填 completion 等），但**未安装 `DriverSupportedEfiVersion` 协议**（与上游 202108 源码不一致，是定制源码/构建差异）。
   - `NvmExpressDxe_Small`：Ethaniel 于 2018-03-20 发布、2018-03-23/04-01 更新，**基于 UDK2017 + UDK2018 bug fixes**；删除 UDK2014 没有/AMI Aptio 4 不支持的功能、ComponentName、Unload、异步 I/O、PassThru 标准协议等，重构并改用“older compiler”缩小体积；PE 5952 B、FFS 6024 B、单节、无字符串、无 `.reloc`、无 `.data`，用私有协议 GUID `40CB850D-2033-4636-BA14-66790571757E` 在 controller handle 上携带内部私有数据。
5. **社区传言校正**：Win-Raid 指南当前页面把 `_5` 与 `Small` 都笼统说成 “based on UDK2018” 并不准确；作者自己的 `_5` 发布帖写明是 `edk2-stable202108`，二进制中的 202108 特征也印证了这一点。`Small` 不是“压缩过的 `_4`”，而是独立裁剪重构的 UDK2017 衍生版本；只有 `Small_Compressed` 才是 `Small` 的纯压缩容器。

---

## 1. 样本、哈希与提取关系

### 1.1 文件哈希表

| 文件 | 大小 (B) | SHA-256 |
|---|---:|---|
| `tools/nvmexpressdxe/NvmExpressDxe_4.ffs` | 20832 | `0d77aca7597795ab8c70a70770740df4d6bfcf95464983e4aef63acdd2f64072` |
| `tools/nvmexpressdxe/NvmExpressDxe_5.ffs` | 17984 | `33454439907bc0cd2e9a57fe716c41a3e492481ead63279d95f44fffc2a8bc8e` |
| `tools/nvmexpressdxe/NvmExpressDxe_Small.ffs` | 6024 | `acbd71d99a948f4b2c18580775d85343fa8e6ca4aa00c69ae855fffa52339230` |
| `tools/nvmexpressdxe/NvmExpressDxe_Small_Compressed.ffs` | 3829 | `9fedd605d77bf6d3aa46db8841c95f045d914dd11e4efc86e8eca6f17f92cdb0` |
| `target/nvme-re/pe/NvmExpressDxe_4.efi` | 20768 | `057d6bd7050523e64ce53abc70394afa88d48fb83e7c3dfe49def39215542e9a` |
| `target/nvme-re/pe/NvmExpressDxe_5.efi` | 17920 | `55eb838a1f15da509e7e8f2ea8a8853b3c41dcc527efbc2969e6fb99b8de2fdc` |
| `target/nvme-re/pe/NvmExpressDxe_Small.efi` | 5952 | `e9e252caf3e9dce716fb239a152fcf09ce6d2ca6d1b648a017d03ff79853c130` |
| `target/nvme-re/pe/NvmExpressDxe_Small_Compressed.efi` | 5952 | `e9e252caf3e9dce716fb239a152fcf09ce6d2ca6d1b648a017d03ff79853c130` |
| `target/nvme-re/pe/Small_Compressed.raw`（解压后的 6000 B 内层流） | 6000 | `c8cef6085e8191ee36a6ced95d940d4b361da8c1874f32efffe9d6ee83bb8875` |
| `target/nvme-re/compressed.tiano`（= Small_Compressed.ffs[0x21:] 的 3796 B） | 3796 | `cd5020a1bec74d92fc9eed4a502255c8e48ff41fb62e943f132c1a26fc8f440b` |

验证关系：

- 4 个 `.ffs` 中 PE32 section 的 `size - 4` 字节与 `target/nvme-re/pe/*.efi` 对应文件 **逐字节相等**（已用 Python 比较）。
- `NvmExpressDxe_Small.efi == NvmExpressDxe_Small_Compressed.efi`（逐字节相等）。
- `NvmExpressDxe_Small.ffs[0x18:0x1788] == decompress(compressed.tiano) == Small_Compressed.raw`（逐字节相等）。
- `NvmExpressDxe_Small_Compressed.ffs[0x21:] == target/nvme-re/compressed.tiano`（逐字节相等）。

### 1.2 文件系统时间戳（仅作旁证，不是二进制内时间）

`ls -l` 显示：

- `NvmExpressDxe_4.ffs`：2025-09-18（不是 2018 发布日，应是仓库/下载侧 mtime；内部 PE/FFS 时间戳为 0）
- `NvmExpressDxe_5.ffs`：2021-09-20（与 Win-Raid 发布的 09/20/2021 一致）
- `NvmExpressDxe_Small.ffs`、`NvmExpressDxe_Small_Compressed.ffs`：2018-04-01（与 Win-Raid 指南标注的 04/01/2018 一致）

---

## 2. 容器分析

### 2.1 四个 FFS 文件头解析

FFS 头按 PI `EFI_FFS_FILE_HEADER` 解析（24 B）：

```
Offset Size Field
0x00   16   Name (EFI_GUID)
0x10   1    IntegrityCheck.Checksum.Header
0x11   1    IntegrityCheck.Checksum.File
0x12   1    Type
0x13   1    Attributes
0x14   3    Size (little-endian, file size including header)
0x17   1    State
```

| 文件 | FFS GUID | Header/File Checksum | Type | Attr | Size | State | Sections (top-level) |
|---|---|---|---|---:|---|---:|---|
| `_4.ffs` | `5BE3BDF4-53CF-46A3-A6A9-73C34A6E5EE3` | `0x90` / `0xF2` | `0x07` DRIVER | `0x40` CHECKSUM | `0x5160` (20832) | `0xF8` | PE32 (`0x5124`) + UI (`0x24`) |
| `_5.ffs` | `5BE3BDF4-53CF-46A3-A6A9-73C34A6E5EE3` | `0xBB` / `0x9F` | `0x07` DRIVER | `0x40` CHECKSUM | `0x4640` (17984) | `0xF8` | PE32 (`0x4604`) + UI (`0x24`) |
| `Small.ffs` | `5BE3BDF4-53CF-46A3-A6A9-73C34A6E5EE3` | `0xA2` / `0xB2` | `0x07` DRIVER | `0x40` CHECKSUM | `0x1788` (6024) | `0xF8` | PE32 (`0x1744`) + UI (`0x2C`) |
| `Small_Compressed.ffs` | `5BE3BDF4-53CF-46A3-A6A9-73C34A6E5EE3` | `0x3E` / `0x13` | `0x07` DRIVER | `0x40` CHECKSUM | `0x0EF5` (3829) | `0xF8` | COMPRESSION (`0x0EDD`) → 内层 PE32 (`0x1744`) + UI (`0x2C`) |

原始前 24 字节（hex）：

```
_4:               f4bde35bcf53a346a6a973c34a6e5ee3 90f2 07 40 605100 f8
_5:               f4bde35bcf53a346a6a973c34a6e5ee3 bb9f 07 40 404600 f8
Small:            f4bde35bcf53a346a6a973c34a6e5ee3 a2b2 07 40 881700 f8
Small_Compressed: f4bde35bcf53a346a6a973c34a6e5ee3 3e13 07 40 f50e00 f8
```

File GUID 与上游 `MdeModulePkg/Bus/Pci/NvmExpressDxe/NvmExpressDxe.inf` 的 `FILE_GUID = 5BE3BDF4-53CF-46A3-A6A9-73C34A6E5EE3` 一致；作者在 UBU 讨论中也明确说过 FFS GUID 用的是标准 EDK2 GUID，而 Small 的内部协议 GUID 是他单独生成的（见第 5 节）。

### 2.2 UI section 与名称字符串

#### FFS UI section（0x15）

| 文件 | Section 偏移 | Section size | UI 字符串（UTF-16LE，含结尾 NUL） |
|---|---:|---:|---|
| `_4.ffs` | `0x513C` | `0x24` (36) | `NvmExpressDxe_4`（32 B payload：15 字符 + NUL） |
| `_5.ffs` | `0x461C` | `0x24` (36) | `NvmExpressDxe_5` |
| `Small.ffs` | `0x175C` | `0x2C` (44) | `NvmExpressDxe_Small`（40 B payload：19 字符 + NUL） |
| `Small_Compressed.ffs` | 解压后 `0x1744` | `0x2C` (44) | `NvmExpressDxe_Small` |

说明：这些是 **FFS 容器里的显示名**；`Small` 与 `Small_Compressed` 的 UI section 完全相同，均位于压缩后的内层流中；`Small_Compressed` 顶层只有 compression section，UI 名在解压后的内层可见。

#### PE 内 UTF-16 / ASCII 名称字符串

- `_4.efi`（`.data`）：
  - `0x5030`：UTF-16LE `NVM Express Driver`
  - `0x5058`：UTF-16LE `NVM Express Controller`
  - `0x5020`：ASCII `eng\0`；`0x5024`：ASCII `en\0\0`；`0x5028`：ASCII `eng;en\0\0`
- `_5.efi`（`.data`）：
  - `0x4520`：UTF-16LE `NVM Express Driver`
  - `0x4548`：UTF-16LE `NVM Express Controller`
  - `0x4510`：`eng\0`；`0x4514`：`en\0\0`；`0x4518`：`eng;en\0\0`
- `NvmExpressDxe_Small.efi`：**没有任何 ASCII/UTF-16 字符串**（ComponentName/调试信息全部移除；仅 FFS UI section 里有名字）。

### 2.3 `NvmExpressDxe_Small_Compressed.ffs` 逐字节解析

#### 顶层布局

| 文件偏移 | 长度 | 字节（hex） | 含义 |
|---:|---:|---|---|
| `0x0000` | 16 | `f4bde35bcf53a346a6a973c34a6e5ee3` | FFS Name GUID = `5BE3BDF4-53CF-46A3-A6A9-73C34A6E5EE3` |
| `0x0010` | 1 | `3e` | IntegrityCheck.Header |
| `0x0011` | 1 | `13` | IntegrityCheck.File |
| `0x0012` | 1 | `07` | Type = `EFI_FV_FILETYPE_DRIVER` |
| `0x0013` | 1 | `40` | Attributes = `FFS_ATTRIB_CHECKSUM` |
| `0x0014` | 3 | `f5 0e 00` | Size = `0x0EF5` = 3829 |
| `0x0017` | 1 | `f8` | State（raw 值，EDK2 有效文件常用值） |
| `0x0018` | 4 | `dd 0e 00 01` | 常见 section header：size = `0x0EDD` (3805)，type = `0x01` (`EFI_SECTION_COMPRESSION`) |
| `0x001C` | 4 | `70 17 00 00` | `uncompressed_length` = `0x1770` = 6000 |
| `0x0020` | 1 | `01` | compression type = `EFI_STANDARD_COMPRESSION`（Tiano；0x00=未压缩，0x01=standard，0x02=customized） |
| `0x0021` | 4 | `cc 0e 00 00` | Tiano stream header：`comp_size` = `0x0ECC` = 3788 |
| `0x0025` | 4 | `70 17 00 00` | Tiano stream header：`orig_size` = `0x1770` = 6000 |
| `0x0029` | 3788 | `0c 5f 7d ef 7e d2 34 a3 ...` | Tiano 5-bit Huffman 压缩位流，直到文件末尾 `0x0EF4` |

尺寸自洽：`4 (common hdr) + 4 (uncompressed length) + 1 (compression type) + 8 (Tiano comp/orig) + 3788 = 3805 = 0x0EDD`；`24 (FFS hdr) + 3805 = 3829 = 0x0EF5`。压缩 section 后面没有任何 padding，文件在 `0x0EF4` 结束。

`target/nvme-re/compressed.tiano` 正好是 `Small_Compressed.ffs[0x21:]`（3796 B = 8 B Tiano header + 3788 B payload）：

```
00000000: cc0e 0000 7017 0000 0c5f 7def 7ed2 34a3
00000010: c466 eeee c906 4933 4191 2735 5778 3559
00000020: 50b7 a71b 7934 6353 7199 927d 8398 1a10
00000030: 813a a09b ca11 0bcb 58e8 40e0 091d dde2 ...
```

#### 解压后的内层 section 流（6000 B）

| 解压偏移 | 长度 | 字节（hex） | 含义 |
|---:|---:|---|---|
| `0x0000` | 4 | `44 17 00 10` | PE32 section header：size = `0x1744` (5956)，type = `0x10` (`EFI_SECTION_PE32`) |
| `0x0004` | 5952 | `4d 5a 00 00 ...` | PE32+ 镜像（SHA-256 `e9e252ca...`） |
| `0x1744` | 4 | `2c 00 00 15` | UI section header：size = `0x2C` (44)，type = `0x15` (`EFI_SECTION_USER_INTERFACE`) |
| `0x1748` | 40 | UTF-16LE | `NvmExpressDxe_Small\0`（19 字符 + NUL） |
| `0x1770` | — | — | 流结束（总长 6000 = `0x1770`） |

无任何对齐 padding：`0x1744 + 0x2C = 0x1770`，正好等于 `uncompressed_length` 和 Tiano `orig_size`。

#### 解压验证（Tiano 而非 LZMA）

- `tools/dellimg/src/tiano.rs` 文件头注释明确写着 “Tiano (EFI 5-bit Huffman) compression and decompression … documented by EDK2 `BaseTools/Source/C/Common/TianoCompress.c`”；核心常量：
  - `WNDBIT = 19`，`WNDSIZ = 1 << 19`
  - `MAXMATCH = 256`，`BLKSIZ = 1 << 14`，`THRESHOLD = 3`
  - `NC = UINT8_MAX + MAXMATCH + 2 - THRESHOLD = 510`
  - `CBIT = 9`，`NP = WNDBIT + 1 = 20`，`PBIT = 5`
  - `NT = CODE_BIT + 3 = 19`，`TBIT = 5`，`MAXNP = 31`
  - `decompress()` 在 `tiano.rs` 约 1204 行，读取前 8 字节 `comp_size/orig_size` 后做 Huffman 解码。
- 直接执行仓库自带解压器：

  ```
  cd target\nvme-re
  .\tiano_dec.exe compressed.tiano out.bin
  -> decompressed 6000 bytes
  ```

  输出 `out.bin` 长度 6000，SHA-256 `c8cef6085e8191ee36a6ced95d940d4b361da8c1874f32efffe9d6ee83bb8875`，与 `Small_Compressed.raw` 及 `Small.ffs[0x18:]` 完全一致。
- 排除 LZMA 的证据：
  1. section type 是 `0x01`（compression section），compression type 是 `0x01`（`EFI_STANDARD_COMPRESSION`，即 Tiano），不是 `0x02` 的自定义压缩，也没有 UEFI LZMA 常用的 GUID-defined section（`EFI_SECTION_GUID_DEFINED = 0x02`，LZMA GUID `EE4E5898-3914-4259-9D6E-DC7BD79403CF`）。
  2. 8 字节头是 Tiano 的 `(comp_size, orig_size)` 小端对（`0x0ECC`, `0x1770`），且 Tiano 解码器直接成功还原 6000 B，说明位流完全符合 EDK2 Tiano 5-bit Huffman 格式。

### 2.4 四个 PE 的 PE 头/节表验证

所有 PE 均为最小 0x40 字节 DOS 头（`MZ`，`e_lfanew = 0x40`，无 DOS stub 字符串/Rich header/PDB 路径），PE32+：

| 字段 | `_4.efi` | `_5.efi` | `Small.efi` / `Small_Compressed.efi` |
|---|---|---|---|
| 文件大小 | 20768 | 17920 | 5952 |
| Machine | `0x8664` | `0x8664` | `0x8664` |
| COFF Characteristics | `0x2022` | `0x2022` | `0x2022` |
| TimeDateStamp | `0` | `0` | `0` |
| SizeOfOptionalHeader | `0xF0` | `0xF0` | `0xF0` |
| Magic | `0x20B` (PE32+) | `0x20B` | `0x20B` |
| Major/MinorLinkerVersion | 0 / 0 | 0 / 0 | 0 / 0 |
| SizeOfCode | `0x4CA0` | `0x41C0` | `0x15C0` |
| SizeOfInitializedData | `0x2C0` | `0x280` | `0` |
| AddressOfEntryPoint | `0x314` | `0x300` | `0xB54` |
| BaseOfCode | `0x1C0` | `0x1C0` | `0x180` |
| ImageBase | `0` | `0` | `0` |
| SectionAlignment / FileAlignment | `0x20` / `0x20` | `0x20` / `0x20` | `0x20` / `0x20` |
| SizeOfImage | `0x5120` (20768) | `0x4600` (17920) | `0x1740` (5952) |
| SizeOfHeaders | `0x1C0` | `0x1C0` | `0x180` |
| CheckSum | `0` | `0` | `0` |
| Subsystem | `0x0B` (EFI Boot Service Driver) | `0x0B` | `0x0B` |
| DllCharacteristics | `0` | `0` | `0` |
| NumberOfRvaAndSizes | `0x10` | `0x10` | `0x10` |
| Data directories | 仅 BaseReloc：RVA `0x50E0`, Size `0x34` | 仅 BaseReloc：RVA `0x45C0`, Size `0x2C` | 全部为 0（无 BaseReloc / Import / Debug 等） |

节表：

| 文件 | 节名 | VirtualSize | VA | SizeOfRawData | PointerToRawData | Characteristics | Raw SHA-256 |
|---|---|---:|---:|---:|---:|---|---|
| `_4` | `.text` | `0x4C96` | `0x1C0` | `0x4CA0` | `0x1C0` | `0x68000020` | `8cb41b588cf4371ab359a8f85928420fece8fba7043533b56f34371a89a51ea7` |
| `_4` | `.data` | `0x270` | `0x4E60` | `0x280` | `0x4E60` | `0xC8000040` | `a800232ca7c0ce7c5f85a28a53768a2f46be47d3a5b843759f05217492d81995` |
| `_4` | `.reloc` | `0x34` | `0x50E0` | `0x40` | `0x50E0` | `0x42000040` | `f3c8ea30e523aa769c0fc3fe3fc152fe9feeefff6bdcd729b39e3e968e045789` |
| `_5` | `.text` | `0x41B3` | `0x1C0` | `0x41C0` | `0x1C0` | `0x68000020` | `c25f41f63ac8e2a78dfd87d0fa7e5aa3c5401a13598e80a779e6ab7c8ef0b157` |
| `_5` | `.data` | `0x240` | `0x4380` | `0x240` | `0x4380` | `0xC8000040` | `f87d79baf9dd59d62272114cdfad5f26e69404515a4a21f3cf184b4f3f959a19` |
| `_5` | `.reloc` | `0x2C` | `0x45C0` | `0x40` | `0x45C0` | `0x42000040` | `069c5901548669be5351e467962d27a404b630a05ff6282f9e5d3d491691c` |
| `Small` | (空名 8×NUL) | `0x15B0` | `0x180` | `0x15C0` | `0x180` | `0xE8000020` | `08ba3833e3648268e7f8a1327abc833b0d81ecb2020dc908953c1613c3e95c0f` |

重定位统计：

- `_4.efi` BaseReloc（RVA `0x50E0`, size `0x34`）：2 个 block：
  - page `0x4000`，block size `0x28`，16 项，全部 `DIR64`；
  - page `0x5000`，block size `0x0C`，2 项：1 个 `DIR64` + 1 个 `ABSOLUTE`（padding）。
  - 合计 17 个 `DIR64` + 1 个 `ABSOLUTE`。
- `_5.efi` BaseReloc（RVA `0x45C0`, size `0x2C`）：1 个 block：
  - page `0x4000`，block size `0x2C`，18 项：17 个 `DIR64` + 1 个 `ABSOLUTE`。
- `Small` / `Small_Compressed`：无 BaseReloc section、无 DataDirectory、无 `.data`、无 `.reloc`；节名全 NUL，Characteristics `0xE8000020 = CNT_CODE (0x20) | MEM_EXECUTE (0x20000000) | MEM_READ (0x40000000) | MEM_WRITE (0x80000000) | MEM_NOT_PAGED (0x08000000)`。

---

## 3. 跨变体对照

### 3.1 函数规模、入口结构与主要函数映射

函数计数来自 IDA（`list_funcs` / `lookup_funcs`）并用二进制中的直接 `call`、RIP-relative `lea`、数据指针和函数间隙做了补全校核（见 3.1 备注）。

| 项目 | `_4` | `_5` | `Small` |
|---|---:|---:|---:|
| IDA/校核后函数数 | 46 | 38（IDA 初次列表 36，补出 `0x291C`、`0x3B30`） | 20 |
| 函数 span 总和 | `0x4C78` = 19576 | `0x41B3` = 16819 | `0x14F2` = 5362 |
| `.text` VirtualSize | `0x4C96` = 19606 | `0x41B3` = 16819 | `0x15B0` = 5552 |
| PE 大小 | 20768 | 17920 | 5952 |
| FFS 大小 | 20832 | 17984 | 6024 (compressed 3829) |
| Entry (`_ModuleEntryPoint`) | `0x314` | `0x300` | `0xB54` |
| Unload | `0x1C0`（0x153） | `0x1C0`（0x13D） | 无（已移除） |
| DriverBinding struct | `0x4F30`：`0xC9C`(Supported) / `0xDF8`(Start) / `0x1230`(Stop) / `0x10`(Version) / `0x4F50`(ImageHandle) / `0x4F58`(DriverBindingHandle) | `0x4440`：`0x714` / `0x870` / `0x1290` / `0x10` / `0x4460` / `0x4468` | `0x16F8`：`0x1E0`(Supported) / `0x33C`(Start) / `0x900`(Stop) / `0x10`(Version) / `0x1718`(ImageHandle) / `0x1720`(DriverBindingHandle)，入口运行时填充 |
| PassThru protocol | Private+`0x48`：Mode 指向 private+`0x38`（由 `.data 0x4F60` 模板拷贝 12B），`PassThru=0x3890`、`GetNextNamespace=0x4334`、`BuildDevicePath=0x4490`、`GetNamespace=0x4430` | Private+`0x48`：Mode 指向 private+`0x38`（`0xB3B` 写 Attributes=0xF、`0xB4F` IoAlign=8、`0xB56` NvmeVersion=0x10100），`PassThru=0x2F60`、`GetNextNamespace=0x3A34`、`BuildDevicePath=0x3B90`、`GetNamespace=0x3B30` | 无 PassThru 协议；控制器上用私有 GUID `40CB850D-...` 安装 136 B 内部私有结构 |
| ProcessAsyncTaskList | `0x930`（0x36C） | `0x394`（0x37F） | 无（异步 I/O 被移除） |
| NvmeControllerInit（按调用关系） | `0x1728`（0x73A），Start 在 `0xDF8` 中调用 | `0x1788`（0x74E），Start 在 `0x870` 中调用 | `0xD4C`（0x28D），Start 中调用 |
| 枚举 namespace / child 创建 | `0x3DC`（0x554）独立函数（`EnumerateNvmeDevNamespace` 类） | 被内联进 Start `0x870`（0xA1E，包含 `0x11C8` 分配与 child 协议 GUID 引用） | 内联进 Start `0x33C`（0x5C4） |
| 最大函数（尺寸） | `0x3890` PassThru 0xAA4；`0x1728` 0x73A；`0x3DC` 0x554；`0x1230` Stop 0x445；`0x28E4` 0x43C；`0xDF8` Start 0x438 | `0x2F60` PassThru 0xAD4；`0x870` Start 0xA1E；`0x1788` 0x74E；`0x2218` 0x6AA（BlockIo 公共 I/O）；`0x1290` Stop 0x445；`0x394` 0x37F | `0x33C` Start 0x5C4；`0x1258` 0x499（namespace/队列辅助）；`0xD4C` 0x28D；`0x900` Stop 0x252；`0x1048` 0x1B8（BlockIo 公共 I/O）；`0x1E0` Supported 0x159 |

入口行为对照：

- `_4` entry `0x314`：
  - `HandleProtocol(ImageHandle, LoadedImage GUID @0x4E60, &v5)`，写 `LoadedImage->Unload = sub_1C0`；
  - 保存全局 `qword_50B8 = SystemTable`、`qword_50C8 = ImageHandle`、`qword_50C0 = BootServices`；
  - 写 `qword_4F50 = qword_4F58 = ImageHandle`；
  - 调用 `InstallMultipleProtocolInterfaces(&qword_4F58, DriverBinding GUID @0x4EF0, DriverBinding @0x4F30, ComponentName GUID @0x4F10, ComponentName @0x4FC0, NULL)`（2 对，未安装 ComponentName2）；
  - 写 `dword_4F74 = 0x00020028`（`EFI_2_40_SYSTEM_TABLE_REVISION`），再调用 `InstallMultipleProtocolInterfaces(&v6 /*ImageHandle*/, DriverSupportedEfiVersion GUID @0x4E80, struct @0x4F70, NULL)`。
- `_5` entry `0x300`：
  - 同样 `HandleProtocol(LoadedImage @0x4380)` 并设置 `LoadedImage->Unload = sub_1C0`；
  - 保存全局 `qword_45A8 = SystemTable`、`qword_45B8 = ImageHandle`、`qword_45B0 = BootServices`；
  - 写 `qword_4460 = qword_4468 = ImageHandle`；
  - 只调用 `InstallMultipleProtocolInterfaces(&qword_4468, DriverBinding @0x4400/struct @0x4440, ComponentName @0x4420/struct @0x44B8, NULL)`，然后返回；**没有第二次 InstallMultipleProtocolInterfaces，也没有 0x20028**。
- `Small` entry `0xB54`（16 条指令，最后 tail-jmp）：
  - `rax = SystemTable->BootServices`（`[rdx+0x60]`）；
  - 通过 RIP-relative 存储生成运行时 `DriverBinding` 结构：`[0x16F8]=0x1E0`、`[0x1700]=0x33C`、`[0x1708]=0x900`、`[0x1710]=0x10`、`[0x1718]=ImageHandle`、`[0x1720]=ImageHandle`、`[0x1728]=BootServices`；
  - `jmp qword ptr [rax+0x148]`（`InstallMultipleProtocolInterfaces(&0x1720, DriverBinding GUID @0x1B0, &0x16F8, NULL)`）；
  - 不调用 `HandleProtocol(LoadedImage)`、不设置 Unload、不保存 SystemTable 指针。

> 备注：IDA 自动分析在 headless 会话中对 `_5` 曾漏掉 `0x291C`（0x18 B）和 `0x3B30`（0x5E B，实际是 GetNamespace），`_4` 早期列表也漏过 `0xC9C/0xDF8/0x36AC` 等；上表对 `_4` 用当前 46 个函数（各函数首尾恰好连续覆盖 `.text` 到 `0x4E56`），对 `_5` 用 36 + 2 补全（各函数首尾连续覆盖 `.text` 到 `0x4373`）。不同 IDA 会话可能报告 36–38 个 `_5` 函数，差别只来自自动分析是否识别到这两个由间接调用/表项引用的函数。

### 3.2 协议 GUID 集合与安装情况

GUID 常量地址均为 PE 内 RVA（`_4`/`_5` 位于 `.data`；`Small` 位于唯一节开头的 `0x180..0x1DF`）：

| GUID | 协议/常量名 | `_4` 地址 | `_5` 地址 | `Small` 地址 | 安装/使用情况 |
|---|---|---|---:|---:|---:|---|
| `5B1B31A1-9562-11D2-8E3F-00A0C969723B` | `gEfiLoadedImageProtocolGuid` | `0x4E60` | `0x4380` | 无 | `_4/_5` entry 用它取 LoadedImage 并挂 Unload；Small 移除 Unload 后不需要 |
| `D432A67F-14DC-484B-B3BB-3F0291849327` | `gEfiDiskInfoProtocolGuid` | `0x4E70` | `0x4390` | `0x180` | child namespace handle 上安装 |
| `5C198761-16A8-4E69-972C-89D67954F81D` | `gEfiDriverSupportedEfiVersionProtocolGuid` | `0x4E80` | **无** | 无 | 只有 `_4` 安装（struct `0x4F70`，FirmwareVersion=`0x00020028`）并在 Unload 卸载 |
| `6A7A5CFF-E8D9-4F70-BADA-75AB3025CE14` | `gEfiComponentName2ProtocolGuid` | `0x4E90` | `0x43A0` | 无 | 二进制里有 GUID 与 `"en"` 的 protocol struct（`_4 0x4FA8` / `_5 0x44A0`），但 **entry 未安装**；只在 Unload 里 `HandleProtocol` + `UninstallProtocolInterface` 清理时引用 |
| `A77B2472-E282-4E9F-A245-C2C0E27BBCC1` | `gEfiBlockIo2ProtocolGuid` | `0x4EA0` | `0x43B0` | 无 | child handle 上安装（`_4/_5`） |
| `52C78312-8EDC-4233-98F2-1A1AA5E388A5` | `gEfiNvmExpressPassThruProtocolGuid` | `0x4EB0` | `0x43C0` | **无** | controller handle 上安装（`_4/_5`）；Small 用私有 GUID 替代 |
| `09576E91-6D3F-11D2-8E39-00A0C969723B` | `gEfiDevicePathProtocolGuid` | `0x4EC0` | `0x43D0` | `0x190` | Open/Install（controller / child） |
| `4CF5B200-68B8-4CA5-9EEC-B23E3F50029A` | `gEfiPciIoProtocolGuid` | `0x4ED0` | `0x43E0` | `0x1A0` | Open/Close（controller） |
| `9DA34AE0-EAF9-4BBF-8EC3-FD60226C44BE` | `gEfiResetNotificationProtocolGuid` | `0x4EE0` | `0x43F0` | 无 | `_4/_5` Start 中 `LocateProtocol` 并注册回调；Small 无 |
| `18A031AB-B443-4D1A-A5C0-0C09261E9F71` | `gEfiDriverBindingProtocolGuid` | `0x4EF0` | `0x4400` | `0x1B0` | image handle 上安装 |
| `C88B0B6D-0DFC-49A7-9CB4-49074B4C3A78` | `gEfiStorageSecurityCommandProtocolGuid` | `0x4F00` | `0x4410` | 无 | `_4/_5` 按能力在 child handle 上安装；Small 无 |
| `107A772C-D5E1-11D4-9A46-0090273FC14D` | `gEfiComponentNameProtocolGuid` | `0x4F10` | `0x4420` | 无 | entry 安装（`_4` struct `0x4FC0` / `_5` struct `0x44B8`，SupportedLanguages=`"eng"`） |
| `964E5B21-6459-11D2-8E39-00A0C969723B` | `gEfiBlockIoProtocolGuid` | `0x4F20` | `0x4430` | `0x1C0` | child handle 上安装 |
| `3AB14680-5D3F-4A4D-BCDC-CC380018C7F7` | `gEfiDiskInfoNvmeInterfaceGuid`（DiskInfo Interface 字段） | `0x4F78`（DiskInfo 模板内联） | `0x4470`（模板内联） | Start 内以立即数写入 child 私有结构 | DiskInfo protocol 的 `Interface` 字段 |
| `40CB850D-2033-4636-BA14-66790571757E` | Ethaniel 私有协议 GUID（UBU 识别字节 `0D85CB4033203646BA1466790571757E`） | 无 | 无 | `0x1D0` | **仅 Small**：Start 通过 `InstallMultipleProtocolInterfaces(&controller, GUID@0x1D0, private136, NULL)` 安装到 controller handle，供内部使用/识别，不是标准 PassThru |

协议安装对照表：

| 协议 | `_4` | `_5` | `Small` |
|---|---|---|---|
| DriverBinding | 安装（entry） | 安装（entry） | 安装（entry） |
| ComponentName | 安装（entry） | 安装（entry） | 无 |
| ComponentName2 | 数据存在但未安装；仅 Unload 清理 | 数据存在但未安装；仅 Unload 清理 | 无 |
| LoadedImage -> Unload | 使用并设置 `sub_1C0` | 使用并设置 `sub_1C0` | 无（无 Unload） |
| DriverSupportedEfiVersion | 安装（entry，0x20028） | **无** | 无 |
| NvmExpressPassThru | controller handle 安装 | controller handle 安装 | 无（私有 GUID `40CB850D` 替代） |
| BlockIo | child 安装 | child 安装 | child 安装（Revision `0x00020001`） |
| BlockIo2 | child 安装 | child 安装 | 无 |
| DiskInfo | child 安装（模板 `0x4F78`） | child 安装（模板 `0x4470`） | child 安装（内联 interface + 4 函数） |
| StorageSecurityCommand | child 按能力安装 | child 按能力安装 | 无 |
| ResetNotification | Locate + 注册回调 | Locate + 注册回调 | 无 |

两版 `_4/_5` 的 `ComponentName2` 未安装与 EDK2 `EfiLibInstallDriverBindingComponentName2` 在 `FeaturePcdGet(PcdComponentName2Disable)` 为 TRUE 时的编译分支一致（UDK2018 `UefiDriverModel.c` 251–274 行、202108 对应 397–420 行）；代码把只安装 `DriverBinding + ComponentName` 的分支留在了 entry 中，而 Unload 仍按源码逻辑逐个 `HandleProtocol`/`UninstallProtocolInterface` 处理 ComponentName 与 ComponentName2。这说明两个完整版构建时很大可能启用了 `PcdComponentName2Disable=TRUE`（或采用了等价裁剪），但二进制只能确认“未安装且数据仍在”，无法反查构建 DSC。

#### PassThru protocol vtable / Mode 字段

两个完整版的 `EFI_NVM_EXPRESS_PASS_THRU_PROTOCOL` 布局相同（`Mode`，`PassThru`，`GetNextNamespace`，`BuildDevicePath`，`GetNamespace`），并且 `EFI_NVM_EXPRESS_PASS_THRU_MODE` 值完全相同：

- `_4` `.data 0x4F60` 模板 12 字节：`0f 00 00 00 08 00 00 00 00 01 01 00` → `Attributes = 0xF`（PHYSICAL|LOGICAL|NONBLOCKIO|CMD_SET_NVM）、`IoAlign = 8`、`NvmeVersion = 0x00010100`（1.1.0）。Start `0xDF8` 在 `0x1053` 处 `lea rdx, [rip+...] -> 0x4F60`，随后 `memcpy(private+56, 0x4F60, 12)`，并在 `0x1088..0x10B0` 写入 4 个函数指针。
- `_5` Start `0x870` 在 `0xB3B`/`0xB4F`/`0xB56` 以立即数写 `[private+0x38]=0xF`、`[private+0x3C]=8`、`[private+0x40]=0x10100`，并在 `0xAD6..0xB48` 写入相同 4 个函数指针。

磁盘信息模板：

- `_4` `gNvmExpressDiskInfoProtocolTemplate` 类结构位于 `0x4F78`：`Interface = 3AB14680-5D3F-4A4D-BCDC-CC380018C7F7`，函数指针依次 `0x3648`（Inquiry，0xB，返回 `EFI_NOT_FOUND`）、`0x3654`（Identify，0x4B，拷贝 4096 B NamespaceData/尺寸检查）、`0x3648`（SenseData，同 Inquiry stub）、`0x36A0`（WhichIde，0xB，返回 `EFI_UNSUPPORTED`）。
- `_5` 对应位于 `0x4470`：`0x2D18` / `0x2D24` / `0x2D18` / `0x2D70`，行为/大小对应（0xB / 0x4B / 0xB / 0xB）。
- `Small` 不使用全局模板，而在每个 namespace 私有结构 `v14+120` 内联写入同一 `3AB14680-...` GUID 和 `sub_C34` / `sub_C40` / `sub_C34` / `sub_C8C`（0xC34 返回 `EFI_NOT_FOUND`，0xC40 为 Identify 拷贝，0xC8C 返回 `EFI_UNSUPPORTED`），与 `_4/_5` 行为一致。

### 3.3 `_4` vs `_5` 的差异（二进制证据）

#### (a) 来源与规模

- 外部来源：`_4` 作者发布帖写明 **Based on UDK2018**（2018-04-18）；`_5` 作者发布帖写明 **based on edk2-stable202108**（2021-09-20）。两帖与二进制指纹一致。
- 规模：`_4` PE 20768 B / `.text` VirtualSize 0x4C96 / 46 个函数；`_5` PE 17920 B / `.text` VirtualSize 0x41B3 / 38 个函数。`_5` 小 2848 B（PE），尽管 Code 增加了多项检查，说明编译优化/代码拆分（以及上游 202108 删除未使用函数、减少内联等）共同起了作用；作者也写的是 “slightly smaller without removing any functionality”。
- 典型布局差异：`_4` 的 namespace 枚举是独立函数 `0x3DC`（0x554）；`_5` 将其内联进 Start `0x870`（0xA1E，含 `0x11C8` 分配和 child 协议 GUID 引用 `0x4390/0x43B0/0x4430/0x4410` 等）。`_4` 的 `0x3890`（PassThru，0xAA4）在 `_5` 为 `0x2F60`（0xAD4）。
- 启动/停止/初始化共同函数：Supported `0xC9C`/`0x714`；Start `0xDF8`/`0x870`；Stop `0x1230`/`0x1290`（两者都是 0x445）；ProcessAsyncTaskList `0x930`/`0x394`；ControllerInit `0x1728`/`0x1788`；DiskInfo/ComponentName/GetNextNamespace/BuildDevicePath/GetNamespace 结构相同、尺寸近似。

#### (b) 2019–2021 修复（`_5` 有，`_4` 无）

以下均与 `edk2-stable202108` 相对 `vUDK2018` 的源码 diff 一一对应：

1. **异步队列大小限制（BZ 2118，commit `760717419216`，2019-09-03）**
   - 源码：`NvmExpress.c` `ProcessAsyncTaskList()`：
     - UDK2018：`if (Private->CqHdbl[QueueId].Cqh > NVME_ASYNC_CCQ_SIZE)`（固定 255）。
     - 202108：`if (Private->CqHdbl[QueueId].Cqh > MIN (NVME_ASYNC_CCQ_SIZE, Private->Cap.Mqes))`。
   - 二进制证据：
     - `_4` `0x930`（ProcessAsyncTaskList）在 `0xC0F..0xC1E`：`add word ptr [r13], r8w` 后 `cmp eax, 0xff; jbe 0xc2f` —— 固定比较 255。
     - `_5` `0x394`（ProcessAsyncTaskList）在 `0x5AC` `mov r15d, 0xff`，在 `0x67F` `mov ecx, dword ptr [rbp+0x10c]`（Cap.Mqes 副本），`0x68D` `cmp ecx, r15d`，`0x690` `cmova ecx, r15d`（取 min），`0x694` `cmp eax, ecx`，`0x696` `jbe 0x6a7`。即 `_5` 按控制器实际 `Cap.Mqes` 做截断。
   - 影响：`Mqes < 255` 的 NVMe 控制器上，`_4` 可能把 CqHdbl 推到控制器可见队列之外（doorbell 越界/挂起），`_5` 修复。

2. **PassThru 侧异步队列大小计算（同一 BZ 2118 / 202108 `NvmExpressPassthru.c`）**
   - 源码：`QueueSize = MIN (NVME_ASYNC_CSQ_SIZE, Private->Cap.Mqes) + 1;`，用于 SQ full 检查和 `Sqt` 滚动。
   - 二进制证据：
     - `_4` PassThru `0x3890`：`0x396C` `mov edx, 0x3f`；`0x39F1` `mov edx, 0x40`；`0x3E48` `and ax, 0x3f`（固定 64 取模）。
     - `_5` PassThru `0x2F60`：`0x3047` `movzx eax, word ptr [rsi+0x10c]`，`0x304E` `mov ecx, 0x3f`，`0x3073` `cmp cx, ax`，`0x3076` `jb ...`，`0x3078` `movzx ecx, ax`，`0x307B` `add cx, r13w` —— 即 `QueueSize = min(63, Cap.Mqes) + 1`。对应 `_4` 无此 min/动态队列长度的代码。

3. **拒绝通过 PassThru 外部创建 I/O 队列 + `CreateIoQueue` 标志（202108 新增）**
   - 源码：
     - `NvmExpress.h` 新增 `BOOLEAN CreateIoQueue;`；
     - `NvmExpressHci.c` 在 `NvmeCreateIoCompletionQueue` / `NvmeCreateIoSubmissionQueue` 内置 `TRUE`，完成后置 `FALSE`；
     - `NvmExpressPassthru.c` 对 `Packet->QueueType == NVME_ADMIN_QUEUE` 且 opcode 为 `NVME_ADMIN_CRIOCQ_CMD (0x05)` / `NVME_ADMIN_CRIOSQ_CMD (0x01)` 的请求检查 `Private->CreateIoQueue`，为 FALSE 时返回 `EFI_UNSUPPORTED`。
   - 二进制证据：
     - `_5` PassThru `0x2F60` 在 `0x3126` `cmp byte ptr [rbx+0x24], r11b`（QueueType==0），`0x312C..0x3134` 取 opcode 减 1 后 `test al, 0xfb`（接受 1 或 5），`0x3136` `cmp byte ptr [rsi+0x102], r11b`（`Private->CreateIoQueue == 0`），`0x313D` `jne ...`，否则 `0x3143` `movabs rax, 0x8000000000000003`（`EFI_UNSUPPORTED`）并跳到退出。
     - `_5` HCI/ControllerInit `0x1788` 内对 `[rbx+0x102]` 的写入：`0x1CAB` 置 `r12d=1` → `0x1CB1` `mov byte ptr [rbx+0x102], r12b`；`0x1D9F` 清 `r13b`；`0x1DB6` 置 1 → `0x1DBC`；`0x1EBB` 清 0。对应两处 queue 创建循环（`cmp edi, 3; jb ...`，循环 1..2）。
     - `_4` PassThru `0x3890` 中没有任何 `0x8000000000000003` 返回点，也没有 `CreateIoQueue` 检查；`_4` 的对应旧代码只对 CRIOCQ/CRIOSQ 跳过 DMA mapping。

4. **PassThru completion 回填无条件执行（202108 源码）**
   - 源码：202108 把 `CopyMem(Packet->NvmeCompletion, Cq, sizeof(EFI_NVM_EXPRESS_COMPLETION))` 从 `else`（错误）分支移到 if/else 之后，成功和失败都回填。
   - 二进制证据：
     - `_4` PassThru `0x3890`：`0x41E7..0x4204` 检查 completion status 位（`0xE00` / `0x1FE`），错误分支 `0x4204..0x4225` 设置 `EFI_DEVICE_ERROR` 并 `call 0x45BC`（CopyMem）；成功路径 `0x41FF` 直接 `jmp 0x422a`，跳过 CopyMem。
     - `_5` PassThru `0x2F60`：`0x38EF..0x390B` 先判断 status 并得到 `rdi`，两条路径在 `0x3915` 汇合；`0x391E..0x3927` 无条件 `mov r8d,0x10; mov rdx,r14; call 0x3D30`（CopyMem）。

5. **其他 202108 源码 diff（源码/Binary 对照，属同类修复）**
   - PassThru 参数校验改为要求 `(TransferLength != 0 && TransferBuffer == NULL) || (TransferLength == 0 && TransferBuffer != NULL)` 时返回 `EFI_INVALID_PARAMETER`，并仅在两者都非零时调用 `PciIo->Map`；
   - `NvmeCreatePrpList` 返回 NULL 时设置 `Status = EFI_OUT_OF_RESOURCES`；
   - `NvmExpressHci.c` 在 controller disable/enable 超时处加入 `REPORT_STATUS_CODE(...)`；
   - `NvmExpress.c` 中错误路径 `UninstallMultipleProtocolInterfaces` 的第一个参数由 `&Device->DeviceHandle` 修正为 `Device->DeviceHandle`（2019-09-06 commit `9388c6b1c17a`）；
   - 这些差异与 `vUDK2018` → `edk2-stable202108` 的 diff 一致，是 `_5` 基于 202108 的补充证据；部分改动（如 ReportStatusCode）在 release 构建中可能被库实现简化，未逐条给出机器码地址。

#### (c) `_4` 有、`_5` 没有的 `DriverSupportedEfiVersion`

- `_4`：
  - `.data` `0x4E80` 存在 GUID 字节 `61 87 19 5c a8 16 69 4e 97 2c 89 d6 79 54 f8 1d` = `5C198761-16A8-4E69-972C-89D67954F81D`。
  - `.data` `0x4F70` 为 `EFI_DRIVER_SUPPORTED_EFI_VERSION_PROTOCOL` 结构：`Length = 8`；entry `0x3B7` 执行 `mov dword ptr [rip+0x4bb3], 0x20028`（`FirmwareVersion = 0x00020028 = EFI_2_40_SYSTEM_TABLE_REVISION`）；`0x3CD` 调用 `InstallMultipleProtocolInterfaces(&v6, &GUID@0x4E80, &struct@0x4F70, NULL)`。
  - Unload `sub_1C0` 的 `UninstallMultipleProtocolInterfaces`（`0x239`）同时传入 `(DriverBinding GUID @0x4EF0, &0x4F30)` 与 `(DriverSupportedEfiVersion GUID @0x4E80, &0x4F70)`。
- `_5`：
  - 整个 PE 中搜索不到字节序列 `61 87 19 5c`（`5C198761` 的 GUID 前 4 字节小端）也没有 `0x20028` 立即数；
  - `.data`（`0x4380..0x457F`）没有该 GUID/结构；
  - entry `0x300` 只安装 `DriverBinding + ComponentName`；Unload `sub_1C0` 的 `UninstallMultipleProtocolInterfaces` 只传 `DriverBinding` 一对（`&0x4400, &0x4440`），随后单独清理 ComponentName/ComponentName2。
- 注：上游 `edk2-stable202108` 的 `NvmExpress.c` 仍然无条件安装该协议（源码 1413–1422 行）；因此 `_5` 缺少它属于**相对上游源码的定制变更/裁剪**（作者或所用 fork 的构建差异），而 `_4` 与 UDK2018 上游一致。

#### (d) 共同点

- `_4/_5` 的 .data 字符串（`NVM Express Driver` / `NVM Express Controller`、`eng`/`en`/`eng;en`）内容相同，只是地址偏移不同（`_4` `0x5020..0x5087`；`_5` `0x4510..0x4577`）。
- 二者 `ComponentName` 函数（`_4 0x36AC` GetDriverName、`0x36E0` GetControllerName；`_5 0x2D7C`、`0x2DB0`）结构/大小相近（0x34/0x33 与 0x1B0/0x1B0）。
- 二者都带 `ResetNotification`、`BlockIo2`、`StorageSecurityCommand`、`DiskInfo`、`PassThru`、`DriverBinding`、`ComponentName`（不安装 ComponentName2）。
- 二者都不含任何调试字符串/PDB 路径/时间戳/校验和。

### 3.4 `Small` / `Small_Compressed` vs `_4/_5`

#### (a) 功能保留/删除

根据 Small Start `0x33C` 反编译、GUID 常量和函数列表：

**保留：**

- `DriverBinding`（入口 `0xB54` 只安装这一个协议）：Supported `0x1E0` 校验 DevicePath（EndOfDevicePath 0x7F/0xFF 或 Messaging/0x17/长度 0x10 的 NVMe node）及 PCI class code（读 PCI config offset 9 的 3 字节，要求子类/基类/ProgIF = 0x02/0x08/0x01，即 NVMe class 01/08/02）；Start `0x33C`；Stop `0x900`。
- `PciIo` + `DevicePath`（打开 controller 上的协议）。
- 私有控制器协议 `40CB850D-2033-4636-BA14-66790571757E`：Start 中分配 136 B（0x88）控制器私有结构并通过 `InstallMultipleProtocolInterfaces(&controller, GUID@0x1D0, private, NULL)` 安装；这是 Ethaniel 专门生成的内部 GUID（UBU 识别 byte pattern `0D85CB4033203646BA1466790571757E`）。
- child namespace handle 上安装：
  - `DevicePath`（GUID `0x190`）
  - `BlockIo`（GUID `0x1C0`；Revision `0x00020001`；Media 指针指向私有 `+24`；Reset `sub_FDC`、ReadBlocks `sub_1200`、WriteBlocks `sub_1220`、FlushBlocks `sub_1240`）
  - `DiskInfo`（GUID `0x180`，Interface GUID `3AB14680-5D3F-4A4D-BCDC-CC380018C7F7`，函数 `sub_C34` Inquiry / `sub_C40` Identify / `sub_C34` SenseData / `sub_C8C` WhichIde）
- BlockIo 行为：Read/Write 包装分别设置参数 2/1 并调用公共 I/O `sub_1048`；`FlushBlocks`（`0x1240`）只检查 `This != NULL` 后返回 `EFI_SUCCESS`（`This == NULL` 返回 `EFI_INVALID_PARAMETER`）——无缓存需要 flush。
- DiskInfo 行为：Inquiry/SenseData 返回 `EFI_NOT_FOUND`（`0x800000000000000E`）；WhichIde 返回 `EFI_UNSUPPORTED`（`0x8000000000000003`）；Identify 在输出缓冲 `>= 0x1000` 时从 `This` 偏移 `0x30` 拷贝 0x1000 B NamespaceData 并设置 size=0x1000，否则返回 `EFI_BUFFER_TOO_SMALL`（`0x8000000000000005`）。
- 控制器初始化/namespace 识别：`sub_D4C`（0x28D）与 `sub_1258`（0x499）辅助；Start 为每个活动 namespace 分配 4264 B（0x10A8）私有结构并创建 child handle。

**明确删除 / 不存在：**

- 无 `ComponentName` / `ComponentName2`：PE 内无任何 `"NVM Express Driver"` / `"NVM Express Controller"` / `"eng"` 字符串（全部字符串计数为 0）。
- 无 Unload：entry 不碰 LoadedImage，不设置 `LoadedImage->Unload`；无 Unload 函数；PE 中无 LoadedImage GUID。
- 无 `DriverSupportedEfiVersion`（`5C198761` 不存在）。
- 无标准 `EFI_NVM_EXPRESS_PASS_THRU_PROTOCOL`（`52C78312` 不存在）；私有 `40CB850D` 只携带内部数据，不暴露 PassThru 方法（无 GetNextNamespace/BuildDevicePath/GetNamespace 协议方法）。
- 无 `BlockIo2`（`A77B2472` 不存在）。
- 无 `StorageSecurityCommand`（`C88B0B6D` 不存在）。
- 无 `ResetNotification`（`9DA34AE0` 不存在；无 shutdown/reset 回调）。
- 无异步 I/O：无 `ProcessAsyncTaskList` 等价大函数，无 async request 链表/事件；作者 2022-04-06 在 Win-Raid 帖明确说 “removed asynchronous operation support from NvmExpressDxe_Small to make it smaller… requires only one queue pair”。
- 无调试输出（无字符串）。

#### (b) Small 的 20 个函数（IDA，按调用关系标注）

| 地址 | 大小 | 推断角色/证据 |
|---:|---:|---|
| `0x1E0` | `0x159` | `DriverBindingSupported`（DevicePath 类型 + PCI class 01/08/02 检查） |
| `0x33C` | `0x5C4` | `DriverBindingStart`（打开 PciIo/DevicePath、分配 136 B 私有、安装私有 GUID、枚举 namespace、建 child 的 BlockIo/DiskInfo/DevicePath） |
| `0x900` | `0x252` | `DriverBindingStop`（清理 child 与 controller 协议） |
| `0xB54` | `0x06C` | `_ModuleEntryPoint`（仅安装 DriverBinding） |
| `0xBC0` | `0x00E` | 小内存拷贝 helper（被 Identify 等调用） |
| `0xBD0` | `0x011` | 清零 helper |
| `0xBE4` | `0x041` | 分配 helper（Start 中用于 136/4264 B） |
| `0xC28` | `0x00B` | 释放 helper |
| `0xC34` | `0x00B` | DiskInfo.Inquiry / SenseData stub，返回 `EFI_NOT_FOUND` |
| `0xC40` | `0x04B` | DiskInfo.Identify（拷贝 0x1000 B NamespaceData） |
| `0xC8C` | `0x00B` | DiskInfo.WhichIde stub，返回 `EFI_UNSUPPORTED` |
| `0xC98` | `0x02C` | 辅助函数（队列/寄存器相关，Start/子函数调用） |
| `0xCC4` | `0x086` | 控制器辅助函数 |
| `0xD4C` | `0x28D` | 控制器初始化（Start 中调用，操作私有结构、PCI/NVMe 寄存器） |
| `0xFDC` | `0x06A` | `BlockIo.Reset` |
| `0x1048` | `0x1B8` | `BlockIo` Read/Write 公共实现（同步 NVMe 命令） |
| `0x1200` | `0x01D` | `BlockIo.ReadBlocks`（参数 2 包装，调用 `0x1048`） |
| `0x1220` | `0x01D` | `BlockIo.WriteBlocks`（参数 1 包装，调用 `0x1048`） |
| `0x1240` | `0x017` | `BlockIo.FlushBlocks`（This==NULL 返回 `EFI_INVALID_PARAMETER`，否则 `EFI_SUCCESS`） |
| `0x1258` | `0x499` | namespace 识别/命令辅助（Start 中按 namespace 调用，分配页表/提交 Identify 类命令） |

（函数角色依据 Start 反编译中写入的跳转表与 xrefs 推断；除上述确切语义外不依赖符号。）

#### (c) 如何做到 5.9 KB（5952 B PE / 6024 B FFS）

1. **功能裁剪**：相比 `_4/UDK2018`（PE 20768 B，46 函数），Small 去掉了 PassThru（`0xAA4` 量级）、异步任务处理（`0x36C` 量级）、Unload（`0x153`）、ComponentName（两个函数 + 语言/名称字符串）、BlockIo2、StorageSecurityCommand、ResetNotification（`0x1E0` 量级回调）以及 DriverSupportedEfiVersion；`_4` 中不少通用 helper 也随裁剪消失。合计直接省掉数千字节代码与 `.data` 字符串/表。
2. **单节链接 + 无 `.data` / `.reloc`**：
   - 只有一个未命名节（8 字节全 NUL 的节名），VA=`0x180`，VirtualSize=`0x15B0`，RawSize=`0x15C0`，RawPtr=`0x180`，Characteristics=`0xE8000020`（可读/写/执行 + NOT_PAGED）。常量、代码和零初始化的运行期数据全部合并进此节。
   - 节开头 `0x180..0x1DF` 是 6 个 16 字节 GUID 常量（DiskInfo、DevicePath、PciIo、DriverBinding、BlockIo、私有 `40CB850D`），紧随其后 `0x1E0` 开始代码。
   - 节尾部 `0x16F8..0x172F` 是零填充的可写运行期区：`DriverBinding` 结构（`0x16F8..0x1717`）、`ImageHandle`（`0x1718`）、handle 变量（`0x1720`）、`BootServices`（`0x1728`）。Entry `0xB54..0xBB9` 全部用 RIP-relative `lea`/store 在运行时填表，再 `jmp [rax+0x148]` 调 `InstallMultipleProtocolInterfaces`。
   - 因此所有绝对指针都在运行时产生，代码/常量访问全部 RIP-relative，PE 不需要 `.reloc`（DataDirectory 全 0，ImageBase=0，无 BaseReloc section）；加载到任意地址都成立。
   - 单节省掉 `.data`/`.reloc` 节表项和头部空间（SizeOfHeaders `0x180` vs `_4/_5` 的 `0x1C0`），也省掉重定位表。
3. **无任何字符串**：没有 ComponentName 的 UTF-16 名称、没有语言列表、没有调试/格式字符串；PE 中唯一“名字”在 FFS 的 UI section（容器层），改 UI 名不需要重编译 PE（Win-Raid 帖 #17/#18 亦确认这点）。
4. **作者重构与编译器**：Win-Raid 原帖列出的 changes（refactored for smaller code、removed functionality not present in UDK2014、removed component name、removed unload）以及后续 #19 “shrink it more by using an older compiler”；二进制中 MSVC 风格的小体积 helper 与单节布局与这一说法一致。确切编译器版本无法从 PE 元数据中恢复（见第 5 节）。

#### (d) `Small_Compressed` 与 `Small` 的容器差异

- 内层 6000 B 流完全相同（见 2.3）：同一个 PE（5952 B）+ 同一个 UI section（44 B）。
- `Small.ffs` 直接放置 PE32 + UI（6000 B payload，FFS 6024 B）；`Small_Compressed.ffs` 把这 6000 B 用 `EFI_SECTION_COMPRESSION`（type 0x01、`EFI_STANDARD_COMPRESSION`）包成 3805 B section，FFS 3829 B，节省 2195 B（36.4%）；Tiano 压缩率 3788/6000 ≈ 63.1%。
- 因此在 BIOS/工具侧，二者功能完全等价（前提是固件/工具支持标准 compression section 解压；AMI Aptio 4 的 FFS 解析支持该标准类型；这也是它用于更紧张空间的原因）。`NvmExpressDxe_Small_Compressed.efi` 只是从 FFS 提取/解压出的同一 PE。

---

## 4. 来源、版本与编译特征

### 4.1 Win-Raid 来源证据（按帖子日期）

1. **Small（2018-03-20 起）** — Win-Raid 主题 `[Small NvmExpressDxe driver]`（topic 32453, 2018-03-20）作者 Ethaniel 首帖原文要点：
   - Contents: `NvmExpressDxe_Small.ffs`: 6024 bytes；`NvmExpressDxe_Small_Compressed.ffs`: 3829 bytes；`NvmExpressDxe_Small.efi`: 5952 bytes（与本仓库文件大小完全吻合）。
   - Changes: “Based on UDK2017 NvmExpressDxe”; “Includes bug fixes from UDK2018”; “Removed functionality not present in UDK2014 (not supported by AMI Aptio 4 either)”; “Removed component name protocol support (useful for debugging only)”; “Removed driver unload support (not used outside of the EFI Shell)”; “Bug fixes and improvements preserved”; “Refactored for smaller code”。
   - #3/#4（2018-03-21）：Fernando 要求模块可见名称；Ethaniel 只更新 FFS（加 UI section `NvmExpressDxe_Small`），明确说改名字无需重编译 `.efi`。
   - #16（2018-03-22）：更新为更小二进制；#19（2018-03-23）：“I was able to shrink it more by using an older compiler.”
   - 2022-04-06 帖（topic 33205 post #53）：Small 为正常启动还移除了异步操作支持，因此只要求一个 queue pair；Small 保留启动 OS 所需的全部功能。
   - UBU 主题（topic 30825, 2018-04-01，posts #3896/#3898/#3900）：Ethaniel 说 Small 删除了所有字符串，使用一个专门为该驱动生成的私有协议 GUID 作为识别特征：`0D85CB4033203646BA1466790571757E`（即 `40CB850D-2033-4636-BA14-66790571757E`）；FFS 文件仍用标准 EDK2 `NvmExpressDxe` GUID。本仓库 Small 的 `0x1D0` 正好是该 GUID，且 PE 无字符串、单节/无 reloc。
2. **`_4`（2018-04-18）** — Win-Raid 指南主题 topic 30901 post #2967（2018-04-18，Ethaniel）：
   - 发布 `NvmExpressDxe_4`：“Based on UDK2018”; “Applied simple bug fixes and performance improvements from NvmExpressDxe_Small”; “More user friendly model name and serial number format”; “Has more features than NvmExpressDxe_3 but is smaller because of the above optimizations”。
   - 二进制证据：`_4` entry 安装 `DriverSupportedEfiVersion`（FirmwareVersion `0x00020028`，UDK2018 标准行为）；`ProcessAsyncTaskList` 仍是固定 255 判断；PassThru 仍为旧逻辑（无 `CreateIoQueue`、无动态 QueueSize、只在错误时 CopyMem）——全部符合 UDK2018 基线。
3. **`_5`（2021-09-20）** — Win-Raid 指南主题 topic 30901 post #6910（2021-09-20，Ethaniel）：
   - “I created a new version, NvmExpressDxe_5 based on the latest edk2-stable202108. It contains some bug fixes and I was able to make it slightly smaller without removing any functionality. NvmExpressDxe_5.ffs is 18 kB.”
   - 二进制证据：具备 2019-09 BZ 2118 修复（`MIN(Cap.Mqes, …)`）及 202108 PassThru 的 `CreateIoQueue`/外部队列拒绝/动态 QueueSize/无条件 completion copy；PE 17920 B、FFS 17984 B；文件 mtime 2021-09-20。
   - post #6912（2021-09-20）：Small 不受这些变更影响，仍然是 reduced functionality 版本，不计划更新 Small。
4. **指南当前文本的偏差** — topic 30901 首帖（现更新至 2022-12-04）说 “Both sorts of NVMe modules … based on … UDK2018”。对 `Small` 来说更准确的是 UDK2017 + UDK2018 fixes（作者 2018 首帖）；对 `_5` 来说作者 2021 帖明确是 `edk2-stable202108`。该句应视为过时的概括。
5. **社区传言对照**：
   - “_5 比 _4 新” → 真（2021-09-20 vs 2018-04-18；源基线 edk2-stable202108 vs UDK2018；含 2019/2021 修复）。
   - “_5 只是 _4 稍作压缩” → 不准确：代码有真实行为变更（队列大小、外部 IO queue 拒绝、completion 回填），同时缺少 `_4` 的 `DriverSupportedEfiVersion` 安装；FFS 本身未压缩（与 `_4` 一样是 3 节 PE32+UI 直接封装）。
   - “Small 是 _4/_5 的压缩版或缩小版” → 不准确：Small 是独立的 UDK2017 重构裁剪版（无 PassThru/异步/ComponentName/Unload/字符串，单节无重定位，私有 GUID）；只有 `Small_Compressed.ffs` 是 Small 的 Tiano 压缩容器。
   - “NvmExpressDxe_4 是 12G Rx20 用，_5 是 13G R630/R730 用” → 这是本仓库 `tools/nvmexpressdxe/README.md` 的使用建议（`--nvme 4` / `--nvme 5`），不是 EDK2 来源含义；Win-Raid 指南当前推荐 `_5` 给无原生 NVMe 支持的机器、Small 给 DXE 卷空间不足的机器。

### 4.2 二进制内时间/版本/工具链线索

- 所有 PE 的 `TimeDateStamp = 0`、`CheckSum = 0`、`Major/MinorLinkerVersion = 0/0`，无 `RSDS`/PDB 路径、无 Rich header、无 `Microsoft`/`VS20xx`/`GenFw`/`EDK` 可打印字符串；DOS 头只有最小 0x40 B（`MZ` + `e_lfanew=0x40`）。因此：
  - **无法从 PE 元数据直接恢复 MSVC 版本、构建日期或路径**；
  - 代码风格（x64 Windows ABI 参数/局部变量布局、`movabs`、函数 prologue）与 EDK2 `GenFw` 产出的 MSVC 风格 PE32+ 一致，且最小 DOS 头/0 时间戳是 EDK2 `GenFw` 输出的典型特征；但不能据此给出确切的 VS 版本号，也不应编造。
- 所有 FFS 无时间戳；只有文件系统 mtime（`_5` 2021-09-20、Small 2018-04-01 与 Win-Raid 日期一致；`_4` mtime 2025-09-18 应为后续下载/归档时间）。
- FFS 文件 GUID 与上游 `NvmExpressDxe.inf` 一致；`Small` 的私有 GUID `40CB850D-...` 不在 `tianocore/edk2` 上游代码/DEC 中（GitHub 代码搜索无结果），与 Ethaniel 自述“为 Small 专门生成”一致；UBU 用 `0D85CB4033203646BA1466790571757E` 识别 Small。
- `NvmExpressDxe_5` 缺少上游 `edk2-stable202108` 仍存在的 `DriverSupportedEfiVersion` 安装代码，说明其构建源不是完全未改动的上游 202108（可能是作者 Clover/自定义构建树中的裁剪或补丁）；作者称 “without removing any functionality”，该协议只是元数据声明，不参与启动路径。此点证据强度：**二进制事实强；修改动机/具体 fork 来源未知**。

### 4.3 EDK2 历史时间线（用于版本归属）

来自 `tianocore/edk2` git 历史（`gh api` 查询）与源码 diff：

- 2013-08-12 `eb290d025781`: 增加 `NvmExpressDxe`。
- 2014-01-10 `0a2326aff75d`: 修复 Unload 忘记卸载 `DriverSupportedEfiVersionProtocol`（该协议自 2013/2014 起就在 entry 安装）。
- 2015-05-04 `d6c559894150`: 暴露 `EFI_NVM_EXPRESS_PASS_THRU_PROTOCOL`。
- 2015-06-16 `754b489b46fa`: 增加 `StorageSecurityCommand` 支持。
- 2016-04-27 `758ea9465154`: 增加 `BlockIo2` 支持。
- 2017-08-04 `7111e46fdebc`: 增加 ResetNotification/shutdown 通知（UDK2018 已含）。
- 2019-02-11 `63d8431a49cb`: controller init 失败时 `REPORT_STATUS_CODE`。
- 2019-09-03 `760717419216`: **BZ 2118** 修复 async IO queue size（`MIN(Cap.Mqes, …)`）——`_5` 二进制已含，`_4` 无。
- 2019-09-06 `9388c6b1c17a`: 修复 `UninstallMultipleProtocolInterfaces()` 的 handle 参数。
- 2021-11-17 `87000d770823`（`DEBUG_*` 宏改名）与 2021-12-05 `1436aea4d570`（uncrustify）：均在 `edk2-stable202108` 之后，`_5` 不含。
- 2022-02/03 的 high-memory DMA 修正与 metadata size 检查、2024-07 的 Media Sanitize Protocol（会新增 `gMediaSanitizeProtocolGuid`）：`_5` 均无，进一步限定 `_5` 的源码时间点为 2021-09 之前（与 `edk2-stable202108` + 2021-09-20 发布吻合）。
- `_4` 的二进制包含 UDK2018 基线特征且不含 2019-09 修复/2021 特性；与 2018-04-18 发布一致。

---

## 5. 综合对照表

| Variant | 大小（FFS / PE） | 容器是否压缩 | PE 节数 | FFS UI 字符串 | 主要协议 GUID | 大致 EDK2 版本/特征 | 功能差异 | 适用场景 |
|---|---:|---|---:|---|---|---|---|---|
| `NvmExpressDxe_4.ffs` | 20832 / 20768 B | 否（PE32+UI 直接 section） | 3（`.text/.data/.reloc`） | `NvmExpressDxe_4` | LoadedImage, DiskInfo, **DriverSupportedEfiVersion**, ComponentName2(未安装), BlockIo2, NvmExpressPassThru, DevicePath, PciIo, ResetNotification, DriverBinding, StorageSecurityCommand, ComponentName, BlockIo；DiskInfo Interface `3AB14680` | **UDK2018 基线**（Ethaniel 2018-04-18）；含 Small 优化/型号序列号格式改进；46 函数；有 DriverSupportedEfiVersion(0x20028) | 完整功能；旧式异步队列固定 255/64 阈值；PassThru 允许外部 IO queue 创建；仅错误时回填 completion；无 2019–2021 修复 | 仓库 README：`--nvme 4`，12G（Rx20）EFIL 镜像；也作为 2018 年完整版/对照基线 |
| `NvmExpressDxe_5.ffs` | 17984 / 17920 B | 否（PE32+UI 直接 section） | 3（`.text/.data/.reloc`） | `NvmExpressDxe_5` | 与 `_4` 相同但**无 DriverSupportedEfiVersion**（LoadedImage, DiskInfo, ComponentName2(未安装), BlockIo2, NvmExpressPassThru, DevicePath, PciIo, ResetNotification, DriverBinding, StorageSecurityCommand, ComponentName, BlockIo；DiskInfo Interface `3AB14680`） | **edk2-stable202108 基线**（Ethaniel 2021-09-20）+ 2019–2021 修复；38 函数；PE 更小 | 含 BZ 2118 修复（`MIN(Cap.Mqes,255)` / `QueueSize=min(63,Mqes)+1`）；拒绝外部创建 IO queue（`CreateIoQueue` 标志）；成功/失败都回填 completion；更多参数校验；**缺 DriverSupportedEfiVersion（定制差异）**；无 2022+ 特性 | 仓库 README：`--nvme 5`，NVMe-over-backplane 的 13G（R630/R730/R730xd 默认）；Win-Raid 指南当前推荐的完整版（无原生 NVMe 支持机器） |
| `NvmExpressDxe_Small.ffs` | 6024 / 5952 B | 否（PE32+UI 直接 section） | 1（未命名节，RWX+NOT_PAGED，无 `.data/.reloc`） | `NvmExpressDxe_Small` | **仅** DriverBinding, DevicePath, PciIo, DiskInfo(`D432A67F`), BlockIo, 私有 `40CB850D-...`；DiskInfo Interface `3AB14680`；无 PassThru/BlockIo2/StorageSecurity/ResetNotification/ComponentName/DriverSupportedEfiVersion | **UDK2017 + UDK2018 bug fixes**（Ethaniel 2018-03/04）；20 函数；无字符串/无重定位/单节；老编译器裁剪 | 仅启动必需：同步 BlockIo（Reset/Read/Write/Flush）+ DiskInfo（Identify 可用，Inquiry/SenseData `EFI_NOT_FOUND`，WhichIde `EFI_UNSUPPORTED`）+ 私有 controller 数据；无异步、无 PassThru、无 ComponentName、无 Unload、无 ResetNotification | DXE Driver Volume 空间极度紧张的 AMI Aptio 4/UEFI 板；只需 UEFI 启动 NVMe OS 的场景 |
| `NvmExpressDxe_Small_Compressed.ffs` | 3829 / 5952 B（解压后同 Small） | **是**：compression type 0x01 Tiano（comp_size 0xECC，orig 0x1770），内层 PE+UI 与 Small 逐字节相同 | 1（PE 相同） | `NvmExpressDxe_Small`（内层 UI section） | 同 Small | 同 Small | 功能与 Small 完全等价；仅 FFS 容器为预压缩 section；比 Small.ffs 小 2195 B | 连 6024 B 都放不下、但支持标准压缩 section 的 BIOS；MMTool 需压缩插入的场景；最小体积方案 |

---

## 6. 关键证据索引 / 复现方法

### 6.1 关键偏移速查

- `Small_Compressed.ffs`：
  - FFS 头：`0x00..0x17`
  - compression section 头：`0x18..0x20`（`dd 0e 00 01 | 70 17 00 00 | 01`）
  - Tiano header + payload：`0x21..0xEF4`（`comp_size=0xECC` @`0x21`，`orig_size=0x1770` @`0x25`，bitstream @`0x29`）
  - 解压后：PE32 section @`0x0000`（size `0x1744`，type `0x10`），PE @`0x0004`（5952 B），UI section @`0x1744`（size `0x2C`，type `0x15`），UTF-16 `NvmExpressDxe_Small\0` @`0x1748`
- `Small.ffs`：PE32 section @`0x18`（size `0x1744`），PE @`0x1C`，UI @`0x175C`（size `0x2C`），字符串 @`0x1760`，文件尾 `0x1788`
- `_4.ffs`：PE32 @`0x18`（size `0x5124`），UI @`0x513C`（size `0x24`），文件尾 `0x5160`
- `_5.ffs`：PE32 @`0x18`（size `0x4604`），UI @`0x461C`（size `0x24`），文件尾 `0x4640`
- `_4`/`_5` 入口：`0x314` / `0x300`；DriverBinding struct：`0x4F30` / `0x4440`；PassThru：`0x3890` / `0x2F60`；ProcessAsyncTaskList：`0x930` / `0x394`
- `_4` 独有 `DriverSupportedEfiVersion`：GUID @`0x4E80`，struct @`0x4F70`，entry 写入 `0x20028` @`0x3B7`，安装调用 @`0x3CD`，Unload 卸载 @`0x239..0x24F`
- Small 私有 GUID：`0x1D0`（`40CB850D-2033-4636-BA14-66790571757E`）；运行时 DriverBinding 表：`0x16F8..0x1728`

### 6.2 复现命令/脚本要点

1. 哈希：`sha256sum tools/nvmexpressdxe/*.ffs target/nvme-re/pe/*.efi`（结果见 1.1）。
2. 解压验证：

   ```
   cd target/nvme-re
   ./tiano_dec.exe compressed.tiano out.bin      # -> decompressed 6000 bytes
   sha256sum out.bin pe/Small_Compressed.raw     # 两者应为 c8cef608...
   ```

   `compressed.tiano` 即 `Small_Compressed.ffs[0x21:]`，`out.bin` 应等于 `Small.ffs[0x18:]` 和 `Small_Compressed.raw`。
3. FFS/section 解析（Python）：

   - FFS header `struct.unpack_from('<HH', data, 0x10)` 不可直接套 GUID 结构；GUID 按混合端序格式化：`data[0:4]` 小端 `d1`、`data[4:6]` `d2`、`data[6:8]` `d3`、`data[8:10]`、`data[10:16]`。
   - PE32 section 从 `0x18` 开始：`size = d[0x18] | d[0x19]<<8 | d[0x1a]<<16`，`type = d[0x1b]`，payload `d[0x1c:0x18+size]`。
   - compression section：`uncomp = <I @0x1C`，`ctype = d[0x20]`，Tiano header `comp,orig = <II @0x21`，bitstream `d[0x29:0x29+comp]`。
4. PE 解析：`pefile` 或自写 `e_lfanew=0x40`、`struct.unpack_from`（字段值见第 2.4 节）。
5. 函数/指令证据：`capstone` 反汇编（脚本在临时目录，不落仓库）；IDA MCP 用于函数列表/反编译交叉核对。关键地址与指令见 3.3 节。

### 6.3 证据强度与局限

- **强证据**：容器逐字节解析、Tiano 解压结果与哈希、PE 头/节表/重定位、GUID 常量与安装调用、关键修复/差异的机器码地址、Win-Raid 作者发布帖（`_4` 2018-04-18、`_5` 2021-09-20、Small 2018-03-20/23/04-01）与文件大小/日期吻合。
- **中/弱证据**：确切编译器版本（PE 无任何版本元数据，只能确认 EDK2 GenFw + MSVC 风格 x64 代码，无法确认 VS 年份）；`_5` 缺失 `DriverSupportedEfiVersion` 的具体原因（只能确认二进制事实与上游 202108 不同）；部分 202108 源码级改动（如 `REPORT_STATUS_CODE`）未逐条在二进制中定位；Small 的个别内部 helper 角色依据调用关系推断。
- IDA headless 会话存在自动分析漏识别个别函数（`_5` 的 `0x291C`、`0x3B30`；`_4` 早期列表漏 `0xC9C/0xDF8/0x36AC`）以及会话可能因空闲/并发被回收；报告中的函数计数已用连续地址区间/引用校核，不直接依赖单次 IDA 列表。
- 本报告只分析了指定 4 个文件与其容器/PE 结构；`_4/_5/Small` 的逐函数完整语义由其他并行分析报告覆盖，本报告侧重跨变体差异与来源/编译特征。

---

## 7. 参考引用

1. Win-Raid/level1techs 主题 `Small NvmExpressDxe driver`（topic 32453, Ethaniel, 2018-03-20）：<https://winraid.level1techs.com/t/small-nvmexpressdxe-driver/32453>
2. Win-Raid/level1techs 主题 `[HowTo] Get full NVMe Support for all Systems with an AMI UEFI BIOS`（topic 30901）：
   - post #2967（2018-04-18，NvmExpressDxe_4 发布）：<https://winraid.level1techs.com/t/30901/2967>
   - post #6910（2021-09-20，NvmExpressDxe_5 发布）：<https://winraid.level1techs.com/t/30901/6910>
   - post #6912（Small 不受 _5 变更影响）：<https://winraid.level1techs.com/t/30901/6912>
3. Win-Raid/level1techs 主题 `How to get a Apple OEM SSD to boot in a normal PC`（topic 33205）post #53（2022-04-06，Ethaniel 说明 Small 移除异步操作/单 queue pair）：<https://winraid.level1techs.com/t/33205/53>
4. Win-Raid/level1techs `[ARCHIVE] Outdated UBU Tool...`（topic 30825）posts #3896/#3898/#3900/#3902（2018-04-01/02，Small 私有协议 GUID `0D85CB4033203646BA1466790571757E`）：<https://winraid.level1techs.com/t/30825/3898>
5. `tianocore/edk2` 上游源码/历史（`NvmExpressDxe`、`NvmExpressPassthru.h`、`MdePkg.dec`、`PiFirmwareFile.h`、`UefiLib/UefiDriverModel.c`）：
   - `NvmExpressDxe.inf` FILE_GUID `5BE3BDF4-53CF-46A3-A6A9-73C34A6E5EE3`；`gEfiNvmExpressPassThruProtocolGuid` `52C78312-8EDC-4233-98F2-1A1AA5E388A5`
   - EDK2 commits: `760717419216`（2019-09-03, BZ 2118）、`9388c6b1c17a`（2019-09-06）、`63d8431a49cb`（2019-02-11）、`7111e46fdebc`（2017-08-04）、`d6c559894150`（2015-05-04）、`754b489b46fa`（2015-06-16）、`758ea9465154`（2016-04-27）
6. 本仓库：`tools/dellimg/src/tiano.rs`（Tiano 5-bit Huffman 常量与 `decompress`，EDK2 `BaseTools/Source/C/Common/TianoCompress.c` 实现）、`tools/nvmexpressdxe/README.md`（变体用途说明）。
