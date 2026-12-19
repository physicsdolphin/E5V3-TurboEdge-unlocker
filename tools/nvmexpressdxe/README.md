# NvmExpressDxe variants

Prebuilt `NvmExpressDxe` FFS files sourced from the community — the driver
files circulating on Win-Raid and similar BIOS-modding forums; they are the
only binaries in this repository. Select one with `dellimg --nvme`.

| file | size (bytes) | use case |
|---|---:|---|
| `NvmExpressDxe_5.ffs` | 17984 | NVMe-over-backplane machines (13G: R630/R730/R730xd family default, `--nvme 5`) |
| `NvmExpressDxe_4.ffs` | 20832 | 12G (Rx20) EFIL images (`--nvme 4`) |
| `NvmExpressDxe_Small.ffs` | 6024 | cramped volumes: the smallest standalone build |
| `NvmExpressDxe_Small_Compressed.ffs` | 3829 | smallest overall (pre-compressed section) |

SHA-256:

```
0d77aca7597795ab8c70a70770740df4d6bfcf95464983e4aef63acdd2f64072  NvmExpressDxe_4.ffs
33454439907bc0cd2e9a57fe716c41a3e492481ead63279d95f44fffc2a8bc8e  NvmExpressDxe_5.ffs
acbd71d99a948f4b2c18580775d85343fa8e6ca4aa00c69ae855fffa52339230  NvmExpressDxe_Small.ffs
9fedd605d77bf6d3aa46db8841c95f045d914dd11e4efc86e8eca6f17f92cdb0  NvmExpressDxe_Small_Compressed.ffs
```

`dellimg` recognises the files by content and works with any directory layout
(`--nvme-dir <dir>` overrides the default of looking next to the tool).

## Reverse-engineering notes

Detailed Chinese analysis of each variant — UEFI driver model, NVMe controller
bring-up, queues/PRP, BlockIo/PassThru, variant differences and provenance:

- [NvmExpressDxe_4.md](NvmExpressDxe_4.md) — UDK2018-based full build (46 functions)
- [NvmExpressDxe_5.md](NvmExpressDxe_5.md) — edk2-stable202108-based full build (38 functions)
- [NvmExpressDxe_Small.md](NvmExpressDxe_Small.md) — minimal boot-only build (20 functions, 5,952 B PE)
- [Small_Compressed_and_diff.md](Small_Compressed_and_diff.md) — Tiano container analysis and cross-variant comparison
