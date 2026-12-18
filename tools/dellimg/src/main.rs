//! dellimg — Dell PowerEdge 13G BIOS image pipeline in one cross-platform binary.
//!
//!   dellimg <exe-or-image> --out base.bin        extract the raw 16 MB image
//!   dellimg <exe-or-image> --out out.bin [TRANSFORMS...]
//!   dellimg pack <in.efi> <out.ffs>
//!   dellimg verify <image.bin>...
//!
//! Transforms:
//!   --nvme 5|4|small|min   insert an NvmExpressDxe variant from
//!                          tools/nvmexpressdxe/, replacing any existing
//!                          NvmExpressDxe (deleted wherever it lives)
//!   --nvme-fv <N>          which compressed DXE volume receives it (default 1),
//!                          placed right after the last DXE driver in that FV
//!   --ffs <path>           insert a driver FFS (e.g. dist/turboedge-dxe.ffs)
//!                          right after the last DXE driver of --ffs-fv
//!   --ffs-fv <N>           target volume for --ffs (default 2: the validated
//!                          R630/R730 layout puts the unlock driver at the end
//!                          of FV2)
//!   --fit-patch            erase the 306F2 microcode + repair the FIT
//!                          (implied when --ffs is given)
//!   --nvme-dir <dir>       where the NvmExpressDxe variants live (default:
//!                          tools/nvmexpressdxe/ next to the executable or cwd)
//!   --extract              accepted for readability; extraction is the default
//!
//! Compression is pure Rust (lzma-sdk-rs, a bit-exact port of the 7-Zip LZMA
//! SDK encoder) with the settings of the hardware-validated pipeline (16 MiB
//! dictionary, lc3/lp0/pb2, 64 fast bytes, BT4). The emitted stream has the
//! stock EDK2 shape: 13-byte header carrying the real unpacked size and no
//! end-of-stream marker. Decompression uses lzma-rs, an independent
//! implementation, which doubles as the round-trip check for everything this
//! tool writes.

use std::env;
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

const IMAGE_SIZE: usize = 0x100_0000; // 16 MB
const OUTER_FV_OFF: usize = 0x310000;
const OUTER_FV_SIZE: usize = 0x470000;
const AP_STARTUP_OFF: usize = 0xFFC000;
const AP_STARTUP_DATA: [u8; 16] =
    [0xEA, 0xD0, 0xFF, 0x00, 0xF0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x27, 0x2D];
/// How the 16 MB image is mapped in the FIT entry addresses (0xFFD78C60 = offset 0xD78C60).
const FLASH_BASE: u32 = 0xFF00_0000;
const MICROCODE_SCAN: std::ops::Range<usize> = 0xC0_0000..0xF9_0000;
const FIT_SCAN_START: usize = 0xF0_0000;

const LZMA_GUID: [u8; 16] = hex16("98584EEE143959429D6EDC7BD79403CF");
const NVME_GUID: [u8; 16] = hex16("F4BDE35BCF53A346A6A973C34A6E5EE3");
const MP_SERVICES_GUID: [u8; 16] = hex16("05A6DD3F6EA7464FAD2912F4531B3D08");
const TURBOEDGE_DXE_GUID: [u8; 16] = hex16("DA1F5A6BBE529E4FB0D37EC8A1F4D265");

const FFS_TYPE_DRIVER: u8 = 0x07;
const SEC_TYPE_GUIDED_LZMA: u8 = 0x02;
const FIT_TYPE_MICROCODE: u8 = 0x01;

const NVME_VARIANTS: &[(&str, &str)] = &[
    ("5", "NvmExpressDxe_5.ffs"),
    ("4", "NvmExpressDxe_4.ffs"),
    ("small", "NvmExpressDxe_Small.ffs"),
    ("min", "NvmExpressDxe_Small_Compressed.ffs"),
];

const fn hex16(s: &str) -> [u8; 16] {
    let b = s.as_bytes();
    let mut out = [0u8; 16];
    let mut i = 0;
    while i < 16 {
        let hi = (b[i * 2] as char).to_digit(16).unwrap() as u8;
        let lo = (b[i * 2 + 1] as char).to_digit(16).unwrap() as u8;
        out[i] = (hi << 4) | lo;
        i += 1;
    }
    out
}

fn align(v: usize, n: usize) -> usize {
    (v + n - 1) & !(n - 1)
}

fn rd32(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}

fn rd64(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}

fn sha256_hex(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

// ---------------------------------------------------------------------------
// FV / FFS helpers
// ---------------------------------------------------------------------------

fn ffs_size(h: &[u8]) -> usize {
    h[20] as usize | (h[21] as usize) << 8 | (h[22] as usize) << 16
}

fn fv_start(fv: &[u8]) -> usize {
    let hdrlen = u16::from_le_bytes([fv[0x30], fv[0x31]]) as usize;
    let ext = u16::from_le_bytes([fv[0x34], fv[0x35]]) as usize;
    let mut start = hdrlen;
    if ext != 0 {
        start = start.max(ext + rd32(fv, ext + 16) as usize);
    }
    align(start, 8)
}

/// Walk the FFS files of a firmware volume: (offset, size), FV-relative,
/// plus the offset where free space begins.
fn try_walk_fv(fv: &[u8]) -> Result<(Vec<(usize, usize)>, usize), String> {
    if fv.len() < 0x48 || &fv[0x28..0x2C] != b"_FVH" {
        return Err("no _FVH signature".into());
    }
    let start = fv_start(fv);
    if start + 24 > fv.len() {
        return Err(format!("FV header length {start:#x} exceeds the volume"));
    }
    let mut files = Vec::new();
    let mut off = start;
    while off + 24 <= fv.len() {
        if fv[off..off + 16] == [0xFF; 16] {
            break;
        }
        let sz = ffs_size(&fv[off..off + 24]);
        if sz < 24 || off + sz > fv.len() {
            return Err(format!("corrupt FFS at {off:#x} (declared size {sz:#x})"));
        }
        files.push((off, sz));
        off = align(off + sz, 8);
    }
    Ok((files, off))
}

fn walk_fv(fv: &[u8]) -> Vec<(usize, usize)> {
    try_walk_fv(fv).unwrap_or_else(|e| panic!("{e}")).0
}

/// EDK2 header checksum: the header minus the Checksum.File and State bytes sums to 0.
fn ffs_header_ok(h: &[u8]) -> bool {
    let sum: u64 = h.iter().enumerate().filter(|(i, _)| *i != 17 && *i != 23).map(|(_, b)| *b as u64).sum();
    sum & 0xFF == 0
}

/// Data checksum: 0xAA when FFS_ATTRIB_CHECKSUM is clear, else the two's complement of the body.
fn ffs_data_ok(file: &[u8]) -> bool {
    if file[19] & 0x40 == 0 {
        file[17] == 0xAA
    } else {
        let sum: u64 = file[24..].iter().map(|b| *b as u64).sum();
        file[17] as u64 == (0u64.wrapping_sub(sum) & 0xFF)
    }
}

fn fix_ffs_header_checksum(h: &mut [u8]) {
    h[16] = 0;
    let sum: u64 = h.iter().enumerate().filter(|(i, _)| *i != 17 && *i != 23).map(|(_, b)| *b as u64).sum();
    h[16] = (0u64.wrapping_sub(sum) & 0xFF) as u8;
}

// ---------------------------------------------------------------------------
// LZMA (EDK2-compatible ALONE streams)
// ---------------------------------------------------------------------------

fn lzma_decompress(data: &[u8]) -> Result<Vec<u8>, String> {
    let mut r = std::io::Cursor::new(data);
    let mut w = Vec::new();
    lzma_rs::lzma_decompress(&mut r, &mut w).map_err(|e| format!("LZMA decompress: {e}"))?;
    Ok(w)
}

/// 13-byte ALONE header (props, dictionary size, real unpacked size) + a raw
/// LZMA stream without end marker: the same shape as the stock Dell volumes.
fn lzma_compress(data: &[u8]) -> Vec<u8> {
    // Exact equivalents of the validated `lzma.exe e -d24 -fb64 -lc3 -lp0 -pb2 -a1`
    let props = lzma_sdk_rs::LzmaProps { lc: 3, lp: 0, pb: 2, dict_size: 1 << 24, fb: 64, mc: 48 };
    let mut out = Vec::with_capacity(13 + data.len() / 4);
    out.extend_from_slice(&lzma_sdk_rs::decoder_props(&props));
    out.extend_from_slice(&(data.len() as u64).to_le_bytes());
    out.extend_from_slice(&lzma_sdk_rs::encode(data, &props));
    out
}

// ---------------------------------------------------------------------------
// GUIDed-LZMA FV containers
// ---------------------------------------------------------------------------

struct Container {
    off: usize,          // outer-FV-relative offset of the container FFS file
    file: Vec<u8>,       // current file bytes (rebuilt on modification)
    stream_hdr: Vec<u8>, // 0x10 bytes prepended to the inner FV
    vol: Vec<u8>,        // inner FV bytes
    dirty: bool,         // vol changed; recompress once at the end
}

fn is_lzma_container(file: &[u8]) -> bool {
    file.len() >= 0x40 && file[0x18 + 3] == SEC_TYPE_GUIDED_LZMA && file[0x18 + 4..0x18 + 20] == LZMA_GUID
}

fn lzma_stream_of(file: &[u8]) -> Result<Vec<u8>, String> {
    let sec_size = file[0x18] as usize | (file[0x19] as usize) << 8 | (file[0x1A] as usize) << 16;
    let dataoff = u16::from_le_bytes([file[0x18 + 20], file[0x18 + 21]]) as usize;
    if dataoff != 0x18 {
        return Err(format!("unexpected GUIDed section DataOffset {dataoff:#x}"));
    }
    if 0x18 + sec_size > file.len() || sec_size <= dataoff {
        return Err(format!("GUIDed section overruns its file ({sec_size:#x})"));
    }
    Ok(file[0x18 + dataoff..0x18 + sec_size].to_vec())
}

/// (stream header, inner FV) of a compressed-volume container file.
fn open_container(file: &[u8]) -> Result<(Vec<u8>, Vec<u8>), String> {
    let inner = lzma_decompress(&lzma_stream_of(file)?)?;
    if inner.len() <= 0x10 || &inner[0x10 + 0x28..0x10 + 0x2C] != b"_FVH" {
        return Err("decompressed stream does not start with an FV".into());
    }
    Ok((inner[..0x10].to_vec(), inner[0x10..].to_vec()))
}

fn parse_containers(outer_fv: &[u8]) -> Vec<Container> {
    walk_fv(outer_fv)
        .into_iter()
        .filter(|(off, sz)| is_lzma_container(&outer_fv[*off..*off + *sz]))
        .map(|(off, sz)| {
            let file = outer_fv[off..off + sz].to_vec();
            let (stream_hdr, vol) = open_container(&file).unwrap_or_else(|e| panic!("container at {off:#x}: {e}"));
            Container { off, file, stream_hdr, vol, dirty: false }
        })
        .collect()
}

impl Container {
    /// Recompress and rebuild the container file from the current volume.
    /// Called once per container after all transforms (compression dominates
    /// the run time: ~3-6 s per volume).
    fn rebuild(&mut self) {
        let mut inner = self.stream_hdr.clone();
        inner.extend_from_slice(&self.vol);
        let stream = lzma_compress(&inner);
        assert_eq!(lzma_decompress(&stream).expect("round-trip"), inner, "LZMA round-trip failed");
        let guid_tail = self.file[0x18 + 4..0x18 + 24].to_vec();
        let sec_size = 4 + guid_tail.len() + stream.len();
        let mut out = Vec::with_capacity(24 + sec_size);
        let mut hdr = [0u8; 24];
        hdr.copy_from_slice(&self.file[..24]);
        hdr[20..23].copy_from_slice(&((24 + sec_size) as u32).to_le_bytes()[..3]);
        fix_ffs_header_checksum(&mut hdr);
        out.extend_from_slice(&hdr);
        out.extend_from_slice(&(sec_size as u32).to_le_bytes()[..3]);
        out.push(SEC_TYPE_GUIDED_LZMA);
        out.extend_from_slice(&guid_tail);
        out.extend_from_slice(&stream);
        self.file = out;
    }
}

/// Rebuild the inner FV from a file list (8-aligned, FF-padded to the original size).
fn rebuild_vol(vol: &[u8], new_files: &[&[u8]]) -> Vec<u8> {
    let mut out = vol[..fv_start(vol)].to_vec();
    for f in new_files {
        out.extend_from_slice(f);
        out.resize(align(out.len(), 8), 0xFF);
    }
    assert!(out.len() <= vol.len(), "inner FV overflow: {:#x} > {:#x}", out.len(), vol.len());
    out.resize(vol.len(), 0xFF);
    out
}

/// Remove every NvmExpressDxe FFS from the container's FV; returns how many.
fn nvme_purge(c: &mut Container) -> usize {
    let keep: Vec<Vec<u8>> = walk_fv(&c.vol)
        .into_iter()
        .filter(|(off, sz)| c.vol[*off..*off + *sz][..16] != NVME_GUID)
        .map(|(off, sz)| c.vol[off..off + sz].to_vec())
        .collect();
    let removed = walk_fv(&c.vol).len() - keep.len();
    if removed > 0 {
        let refs: Vec<&[u8]> = keep.iter().map(Vec::as_slice).collect();
        c.vol = rebuild_vol(&c.vol, &refs);
        c.dirty = true;
    }
    removed
}

/// Insert `ffs` right after the last DXE-driver (type 0x07) file.
/// Returns the inner-FV offset the new file lands at.
fn insert_after_last_driver(c: &mut Container, ffs: &[u8]) -> usize {
    let files = walk_fv(&c.vol);
    let anchor = files
        .iter()
        .rposition(|(off, _)| c.vol[*off + 18] == FFS_TYPE_DRIVER)
        .expect("no DXE driver found in this FV (insertion anchor)");
    let mut parts: Vec<Vec<u8>> = Vec::new();
    let mut insert_at = 0;
    for (i, (off, sz)) in files.iter().enumerate() {
        parts.push(c.vol[*off..*off + *sz].to_vec());
        if i == anchor {
            let mut probe = c.vol[..fv_start(&c.vol)].to_vec();
            for p in &parts {
                probe.extend_from_slice(p);
                probe.resize(align(probe.len(), 8), 0xFF);
            }
            insert_at = probe.len();
            parts.push(ffs.to_vec());
        }
    }
    let refs: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
    c.vol = rebuild_vol(&c.vol, &refs);
    c.dirty = true;
    insert_at
}

fn rebuild_outer_fv(outer_fv: &[u8], new_files: &[Vec<u8>]) -> Vec<u8> {
    let mut out = outer_fv[..fv_start(outer_fv)].to_vec();
    for f in new_files {
        out.extend_from_slice(f);
        out.resize(align(out.len(), 8), 0xFF);
    }
    assert!(
        out.len() <= OUTER_FV_SIZE,
        "outer FV overflow: {:#x} > {:#x}",
        out.len(),
        OUTER_FV_SIZE
    );
    out.resize(OUTER_FV_SIZE, 0xFF);
    out
}

// ---------------------------------------------------------------------------
// Microcode + FIT (generic scans, no per-model offsets)
// ---------------------------------------------------------------------------

struct Microcode {
    off: usize,
    cpuid: u32,
    rev: u32,
    size: usize,
}

fn microcode_at(img: &[u8], off: usize) -> Option<Microcode> {
    if off + 48 > img.len() || rd32(img, off) != 1 || rd32(img, off + 20) != 1 {
        return None;
    }
    let size = rd32(img, off + 32) as usize;
    if !(0x400..=0x4_0000).contains(&size) || off + size > img.len() {
        return None;
    }
    Some(Microcode { off, cpuid: rd32(img, off + 12), rev: rd32(img, off + 4), size })
}

fn list_microcodes(img: &[u8]) -> Vec<Microcode> {
    MICROCODE_SCAN
        .clone()
        .step_by(16)
        .filter_map(|off| microcode_at(img, off))
        .collect()
}

/// FIT entry addresses are image offsets biased by the flash mapping.
fn fit_target(addr: u64) -> usize {
    (addr as u32).wrapping_sub(FLASH_BASE) as usize
}

fn find_fit(img: &[u8]) -> Option<usize> {
    (FIT_SCAN_START..img.len() - 112).step_by(16).find(|&off| {
        &img[off..off + 8] == b"_FIT_   "
            && (3..=64).contains(&img[off + 8])
            && img[off + 12..off + 15] == [0x00, 0x01, 0x80] // version 0x0100, header type 0x80
    })
}

fn fit_patch(img: &mut [u8]) -> Result<String, String> {
    let Some(uc) = list_microcodes(img).into_iter().find(|m| m.cpuid == 0x306F2) else {
        return Ok("306F2 microcode already absent - nothing erased, FIT untouched".into());
    };
    let fit_off = find_fit(img).ok_or("306F2 microcode present but no FIT table found")?;
    let n = img[fit_off + 8] as usize;
    let mut table = img[fit_off..fit_off + 16 * n].to_vec();
    let mut removed = None;
    for i in 1..n {
        let e = i * 16;
        if fit_target(rd64(&table, e)) == uc.off {
            table.drain(e..e + 16);
            removed = Some(i);
            break;
        }
    }
    let removed = removed.ok_or("306F2 microcode present but no FIT entry points at it")?;
    table[8] = (n - 1) as u8;
    table[15] = 0; // header checksum byte (offset 15); balances the whole table
    let sum: u64 = table.iter().map(|b| *b as u64).sum();
    table[15] = (0u64.wrapping_sub(sum) & 0xFF) as u8;
    let tlen = table.len();
    img[fit_off..fit_off + tlen].copy_from_slice(&table);
    img[fit_off + tlen..fit_off + tlen + 16].fill(0); // the vacated entry slot
    let check: u64 = img[fit_off..fit_off + 16 * n].iter().map(|b| *b as u64).sum();
    assert_eq!(check & 0xFF, 0, "FIT checksum");
    img[uc.off..uc.off + uc.size].fill(0xFF);
    Ok(format!(
        "erased 306F2 (rev {:#x}) at {:#x} ({:#x} bytes), FIT entry {removed} removed at {:#x}",
        uc.rev, uc.off, uc.size, fit_off
    ))
}

// ---------------------------------------------------------------------------
// Input loading (official package or raw image)
// ---------------------------------------------------------------------------

fn load_input(path: &Path) -> Vec<u8> {
    let mut f = fs::File::open(path).unwrap_or_else(|e| {
        eprintln!("dellimg: cannot open {}: {e}", path.display());
        std::process::exit(1);
    });
    let mut magic = [0u8; 2];
    let _ = f.read_exact(&mut magic);
    let size = f.metadata().map(|m| m.len()).unwrap_or(0);
    let _ = f.seek(SeekFrom::Start(0));
    if &magic != b"PK" && size == IMAGE_SIZE as u64 {
        let mut img = Vec::new();
        f.read_to_end(&mut img).expect("read image");
        return img;
    }
    // The official package is a PE with a ZIP overlay holding payload/<model>-<ver>.hdr
    let mut archive = zip::ZipArchive::new(f).unwrap_or_else(|e| {
        eprintln!("dellimg: {} is neither a 16 MB image nor a Dell package (zip): {e}", path.display());
        std::process::exit(1);
    });
    // Candidates: payload/*.hdr preferred over any other .hdr, then the largest.
    let mut cands: Vec<(bool, u64, String)> = Vec::new(); // (under payload/, size, name)
    for i in 0..archive.len() {
        let e = archive.by_index(i).unwrap();
        let name = e.name().to_owned();
        let lower = name.to_lowercase();
        if lower.ends_with(".hdr") {
            cands.push((lower.contains("payload"), e.size(), name));
        }
    }
    cands.sort_by(|x, y| (y.0, y.1).cmp(&(x.0, x.1)));
    let Some((_, _, name)) = cands.into_iter().next() else {
        eprintln!("dellimg: no payload .hdr inside {}", path.display());
        std::process::exit(1);
    };
    let mut data = Vec::new();
    archive.by_name(&name).unwrap().read_to_end(&mut data).unwrap();
    println!("payload: {name} ({} bytes)", data.len());
    const HDR_DATA_OFF: usize = 0x54;
    assert!(data.len() >= HDR_DATA_OFF + IMAGE_SIZE, "payload .hdr too small");
    data[HDR_DATA_OFF..HDR_DATA_OFF + IMAGE_SIZE].to_vec()
}

fn sanity(img: &[u8]) {
    assert_eq!(img.len(), IMAGE_SIZE, "not a 16 MB image");
    assert_eq!(&img[OUTER_FV_OFF + 0x28..OUTER_FV_OFF + 0x2C], b"_FVH", "no outer FV at 0x310000");
    assert_eq!(img[AP_STARTUP_OFF..AP_STARTUP_OFF + 16], AP_STARTUP_DATA, "Startup-AP data at 0xFFC000 is not intact");
}

// ---------------------------------------------------------------------------
// pack: PE driver -> FFS container (DEPEX: MP Services only)
// ---------------------------------------------------------------------------

fn make_section(typ: u8, content: &[u8]) -> Vec<u8> {
    let sz = 4 + content.len();
    let mut s = Vec::with_capacity(sz);
    s.extend_from_slice(&(sz as u32).to_le_bytes()[..3]);
    s.push(typ);
    s.extend_from_slice(content);
    s
}

fn utf16z(s: &str) -> Vec<u8> {
    s.encode_utf16().chain(std::iter::once(0)).flat_map(u16::to_le_bytes).collect()
}

fn cmd_pack(pe_path: &Path, out_path: &Path) {
    let pe = fs::read(pe_path).unwrap_or_else(|e| {
        eprintln!("dellimg: cannot read {}: {e}", pe_path.display());
        std::process::exit(1);
    });
    assert_eq!(&pe[..2], b"MZ", "not a PE image");

    let mut body = make_section(0x13, &[vec![0x02], MP_SERVICES_GUID.to_vec(), vec![0x08]].concat());
    for (typ, content) in [
        (0x10u8, pe),                                   // PE32
        (0x15, utf16z("TurboEdgeDxe")),                 // UI
        (0x14, [vec![0u8, 0], utf16z("0.1")].concat()), // VERSION
    ] {
        body.resize(align(body.len(), 4), 0);
        body.extend_from_slice(&make_section(typ, &content));
    }

    let total = 24 + body.len();
    let mut hdr = [0u8; 24];
    hdr[..16].copy_from_slice(&TURBOEDGE_DXE_GUID);
    hdr[17] = 0xAA; // fixed data checksum (Attributes bit 6 clear)
    hdr[18] = FFS_TYPE_DRIVER;
    hdr[20..23].copy_from_slice(&(total as u32).to_le_bytes()[..3]);
    hdr[23] = 0xF8; // file state (erase polarity 1)
    fix_ffs_header_checksum(&mut hdr);
    let mut ffs = Vec::with_capacity(total);
    ffs.extend_from_slice(&hdr);
    ffs.extend_from_slice(&body);
    if let Some(p) = out_path.parent() {
        if !p.as_os_str().is_empty() {
            fs::create_dir_all(p).ok();
        }
    }
    fs::write(out_path, &ffs).unwrap_or_else(|e| {
        eprintln!("dellimg: cannot write {}: {e}", out_path.display());
        std::process::exit(1);
    });
    println!("packed {} ({} bytes), sha256 {}", out_path.display(), ffs.len(), sha256_hex(&ffs));
}

// ---------------------------------------------------------------------------
// verify: re-parse an image from disk and report structure + patch state
// ---------------------------------------------------------------------------

fn verify_one(path: &Path) -> bool {
    println!("{}", "=".repeat(78));
    let Ok(b) = fs::read(path) else {
        println!("cannot read {}", path.display());
        println!("RESULT: FAIL [unreadable]");
        return false;
    };
    println!("{} ({} bytes)", path.display(), b.len());
    if b.len() != IMAGE_SIZE {
        println!("RESULT: FAIL [not a 16 MB image]");
        return false;
    }
    let mut bad: Vec<String> = Vec::new();
    if b[AP_STARTUP_OFF..AP_STARTUP_OFF + 16] != AP_STARTUP_DATA {
        bad.push("Startup-AP data at 0xFFC000 is not intact".into());
    }

    let outer = &b[OUTER_FV_OFF..OUTER_FV_OFF + OUTER_FV_SIZE];
    let files = match try_walk_fv(outer) {
        Ok((files, _)) => files,
        Err(e) => {
            println!("{e}");
            println!("RESULT: FAIL [outer FV]");
            return false;
        }
    };
    println!("outer FV @0x{OUTER_FV_OFF:x}: {} files", files.len());

    let mut turbo_at: Option<(usize, usize)> = None;
    let mut nvme_at: Vec<(usize, usize)> = Vec::new();
    let mut fv_count = 0;
    for (off, sz) in &files {
        let f = &outer[*off..*off + *sz];
        if !ffs_header_ok(&f[..24]) || !ffs_data_ok(f) {
            bad.push(format!("outer FFS at {:#x} fails its checksum(s)", OUTER_FV_OFF + off));
        }
        if !is_lzma_container(f) {
            continue;
        }
        fv_count += 1;
        let vol = match open_container(f) {
            Ok((_, vol)) => vol,
            Err(e) => {
                println!("  FV{fv_count} (file @{off:#x}): {e}");
                bad.push(format!("FV{fv_count} cannot be decompressed/parsed: {e}"));
                continue;
            }
        };
        let (inner, end) = match try_walk_fv(&vol) {
            Ok(v) => v,
            Err(e) => {
                println!("  FV{fv_count}: {e}");
                bad.push(format!("FV{fv_count}: {e}"));
                continue;
            }
        };
        let mut broken = 0;
        for (ioff, isz) in &inner {
            let g = &vol[*ioff..*ioff + *isz];
            if !ffs_header_ok(&g[..24]) || !ffs_data_ok(g) {
                broken += 1;
                bad.push(format!("FV{fv_count} FFS at {ioff:#x} fails its checksum(s)"));
            }
            let guid = &g[..16];
            if *guid == TURBOEDGE_DXE_GUID {
                turbo_at = Some((fv_count, *ioff));
            } else if *guid == NVME_GUID {
                nvme_at.push((fv_count, *ioff));
            }
        }
        println!(
            "  FV{fv_count}: {} bytes, {} files, {broken} broken, free {:#x}",
            vol.len(),
            inner.len(),
            vol.len() - end
        );
        for (fv, at) in &nvme_at {
            if *fv == fv_count {
                println!("    NvmExpressDxe @ {at:#x}");
            }
        }
        if let Some((fv, at)) = turbo_at {
            if fv == fv_count {
                println!("    TurboEdge FFS  @ {at:#x}");
            }
        }
    }

    let microcodes = list_microcodes(&b);
    for m in &microcodes {
        println!("microcode @ {:#x}: CPUID {:#010X} rev {:#x} ({} bytes)", m.off, m.cpuid, m.rev, m.size);
    }
    let uc_present = microcodes.iter().find(|m| m.cpuid == 0x306F2);

    let mut fit_state = String::from("not found");
    if let Some(fit_off) = find_fit(&b) {
        let n = b[fit_off + 8] as usize;
        let checksum_ok = b[fit_off..fit_off + 16 * n].iter().fold(0u64, |s, x| s + *x as u64) & 0xFF == 0;
        let mut dangling = 0;
        let mut uc_entries = 0;
        for i in 1..n {
            let e = fit_off + i * 16;
            if b[e + 14] == FIT_TYPE_MICROCODE {
                uc_entries += 1;
                if microcode_at(&b, fit_target(rd64(&b, e))).is_none() {
                    dangling += 1;
                }
            }
        }
        println!("FIT @ {fit_off:#x}: {n} entries, {uc_entries} microcode entries ({dangling} dangling), checksum {}", if checksum_ok { "ok" } else { "BAD" });
        fit_state = format!("{} entries", n);
        if !checksum_ok {
            bad.push("FIT checksum".into());
        }
        if dangling > 0 {
            bad.push(format!("{dangling} dangling FIT microcode entries"));
        }
    } else {
        bad.push("FIT table not found".into());
    }

    let turbo_state = match turbo_at {
        Some((fv, at)) => format!("present in FV{fv} at {at:#x}"),
        None => "not found".to_string(),
    };
    println!(
        "patch state: TurboEdge FFS {turbo_state}; 306F2 microcode {}; FIT {fit_state}",
        if uc_present.is_some() { "PRESENT" } else { "absent" }
    );
    println!("sha256 {}", sha256_hex(&b));
    if bad.is_empty() {
        println!("RESULT: PASS");
        true
    } else {
        println!("RESULT: FAIL [{}]", bad.join("; "));
        false
    }
}

// ---------------------------------------------------------------------------
// CLI
// ---------------------------------------------------------------------------

const USAGE: &str = "dellimg - Dell PowerEdge 13G BIOS image pipeline

usage:
  dellimg <package.exe|image.bin> --out <out.bin> [transforms...]
  dellimg pack <in.efi> <out.ffs>
  dellimg verify <image.bin>...

transforms:
  --nvme 5|4|small|min   insert an NvmExpressDxe variant (replaces any existing one)
  --nvme-fv <N>          target DXE volume for --nvme (default 1)
  --ffs <path>           insert a driver FFS after the last DXE driver
  --ffs-fv <N>           target DXE volume for --ffs (default 2)
  --fit-patch            erase the 306F2 microcode + repair the FIT (implied by --ffs)
  --nvme-dir <dir>       NvmExpressDxe variant directory
  --extract              no-op: extraction is the default when no transform is given
  --help                 this text";

fn usage() -> ! {
    eprint!("{USAGE}\n");
    std::process::exit(2);
}

struct Args {
    input: PathBuf,
    out: PathBuf,
    nvme: Option<String>,
    nvme_fv: usize,
    ffs: Option<PathBuf>,
    ffs_fv: usize,
    fit_patch: bool,
    nvme_dir: Option<PathBuf>,
}

fn val<'a>(av: &'a [String], i: &mut usize, flag: &str) -> &'a str {
    *i += 1;
    av.get(*i).map(String::as_str).unwrap_or_else(|| {
        eprintln!("dellimg: missing value for {flag}");
        usage();
    })
}

fn parse_fv(av: &[String], i: &mut usize, flag: &str) -> usize {
    let v = val(av, i, flag);
    match v.parse::<usize>() {
        Ok(n) if n >= 1 => n,
        _ => {
            eprintln!("dellimg: {flag} expects a volume number >= 1, got {v:?}");
            usage();
        }
    }
}

fn parse_image_args(av: &[String]) -> Args {
    let mut a = Args {
        input: PathBuf::new(),
        out: PathBuf::new(),
        nvme: None,
        nvme_fv: 1,
        ffs: None,
        ffs_fv: 2,
        fit_patch: false,
        nvme_dir: None,
    };
    let (mut have_input, mut have_out) = (false, false);
    let mut i = 0;
    while i < av.len() {
        match av[i].as_str() {
            "--out" => {
                a.out = PathBuf::from(val(av, &mut i, "--out"));
                have_out = true;
            }
            "--nvme" => a.nvme = Some(val(av, &mut i, "--nvme").to_owned()),
            "--nvme-fv" => a.nvme_fv = parse_fv(av, &mut i, "--nvme-fv"),
            "--ffs" => a.ffs = Some(PathBuf::from(val(av, &mut i, "--ffs"))),
            "--ffs-fv" => a.ffs_fv = parse_fv(av, &mut i, "--ffs-fv"),
            "--fit-patch" | "--fit_patch" => a.fit_patch = true,
            "--nvme-dir" => a.nvme_dir = Some(PathBuf::from(val(av, &mut i, "--nvme-dir"))),
            "--extract" => {}
            s if !s.starts_with("--") && !have_input => {
                a.input = PathBuf::from(s);
                have_input = true;
            }
            s => {
                eprintln!("dellimg: unexpected or duplicate argument {s:?}");
                usage();
            }
        }
        i += 1;
    }
    if !have_input {
        eprintln!("dellimg: an input package or image is required");
        usage();
    }
    if !have_out {
        eprintln!("dellimg: --out is required");
        usage();
    }
    a
}

fn find_nvme_dir(explicit: &Option<PathBuf>) -> PathBuf {
    if let Some(d) = explicit {
        return d.clone();
    }
    let mut cands: Vec<PathBuf> = Vec::new();
    if let Ok(cwd) = env::current_dir() {
        cands.push(cwd.join("tools/nvmexpressdxe"));
        cands.push(cwd.join("nvmexpressdxe"));
    }
    if let Ok(exe) = env::current_exe() {
        // tools/dellimg/target/release/dellimg.exe -> tools/nvmexpressdxe
        for base in exe.ancestors().skip(1).take(5) {
            cands.push(base.join("nvmexpressdxe"));
            cands.push(base.join("tools/nvmexpressdxe"));
        }
    }
    cands.into_iter().find(|p| p.is_dir()).unwrap_or_else(|| PathBuf::from("tools/nvmexpressdxe"))
}

fn cmd_image(a: &Args) {
    let mut img = load_input(&a.input);
    sanity(&img);

    if a.nvme.is_none() && a.ffs.is_none() && !a.fit_patch {
        println!("no transforms requested - plain extract");
    } else {
        let outer_fv = img[OUTER_FV_OFF..OUTER_FV_OFF + OUTER_FV_SIZE].to_vec();
        let files = walk_fv(&outer_fv);
        let mut containers = parse_containers(&outer_fv);
        let n_fv = containers.len();
        println!("outer FV: {} files, {n_fv} compressed DXE volumes", files.len());

        if let Some(variant) = &a.nvme {
            let Some((_, fname)) = NVME_VARIANTS.iter().find(|(k, _)| k == variant) else {
                eprintln!("dellimg: unknown --nvme variant {variant:?} (want 5|4|small|min)");
                usage();
            };
            let path = find_nvme_dir(&a.nvme_dir).join(fname);
            let nvme_ffs = fs::read(&path).unwrap_or_else(|e| {
                eprintln!("dellimg: cannot read {}: {e}", path.display());
                std::process::exit(1);
            });
            let removed: usize = containers.iter_mut().map(nvme_purge).sum();
            println!("--nvme: removed {removed} existing NvmExpressDxe FFS");
            assert!(a.nvme_fv <= n_fv, "--nvme-fv {} exceeds the {} compressed volume(s) in this image", a.nvme_fv, n_fv);
            let at = insert_after_last_driver(&mut containers[a.nvme_fv - 1], &nvme_ffs);
            println!("--nvme {variant}: {fname} inserted into FV{} at inner offset {at:#x}", a.nvme_fv);
        }

        if let Some(ffs_path) = &a.ffs {
            let ffs_bytes = fs::read(ffs_path).unwrap_or_else(|e| {
                eprintln!("dellimg: cannot read {}: {e}", ffs_path.display());
                std::process::exit(1);
            });
            assert!(a.ffs_fv <= n_fv, "--ffs-fv {} exceeds the {} compressed volume(s) in this image", a.ffs_fv, n_fv);
            let at = insert_after_last_driver(&mut containers[a.ffs_fv - 1], &ffs_bytes);
            println!("--ffs: {} inserted into FV{} at inner offset {at:#x}", ffs_path.display(), a.ffs_fv);
        }

        for c in containers.iter_mut().filter(|c| c.dirty) {
            c.rebuild();
        }

        // Reassemble the outer FV with the modified containers in place.
        let mut new_files: Vec<Vec<u8>> = Vec::new();
        let mut ci = 0;
        for (off, sz) in &files {
            if ci < containers.len() && *off == containers[ci].off {
                new_files.push(containers[ci].file.clone());
                ci += 1;
            } else {
                new_files.push(outer_fv[*off..*off + *sz].to_vec());
            }
        }
        let new_outer = rebuild_outer_fv(&outer_fv, &new_files);
        img[OUTER_FV_OFF..OUTER_FV_OFF + OUTER_FV_SIZE].copy_from_slice(&new_outer);

        if a.ffs.is_some() || a.fit_patch {
            match fit_patch(&mut img) {
                Ok(msg) => println!("--fit-patch: {msg}"),
                Err(e) => {
                    eprintln!("dellimg: --fit-patch: {e}");
                    std::process::exit(1);
                }
            }
        }
    }

    sanity(&img);
    if let Some(p) = a.out.parent() {
        if !p.as_os_str().is_empty() {
            fs::create_dir_all(p).ok();
        }
    }
    fs::write(&a.out, &img).unwrap_or_else(|e| {
        eprintln!("dellimg: cannot write {}: {e}", a.out.display());
        std::process::exit(1);
    });
    println!("wrote {} ({} bytes)\nsha256 {}", a.out.display(), img.len(), sha256_hex(&img));
}

fn main() {
    let av: Vec<String> = env::args().skip(1).collect();
    match av.first().map(String::as_str) {
        None => usage(),
        Some("pack") if av.len() == 3 => cmd_pack(Path::new(&av[1]), Path::new(&av[2])),
        Some("verify") if av.len() >= 2 => {
            let ok = av[1..].iter().map(|p| verify_one(Path::new(p))).fold(true, |a, b| a & b);
            if !ok {
                std::process::exit(1);
            }
        }
        Some("help") | Some("--help") | Some("-h") => println!("{USAGE}"),
        Some("pack") | Some("verify") => usage(),
        _ => cmd_image(&parse_image_args(&av)),
    }
}
