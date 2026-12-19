//! Firmware-format primitives shared by every dellimg command: FV/FFS walking,
//! section parsing, LZMA-compressed volumes, microcode/FIT scans and the
//! TurboEdge parameter block inside a PE image.
//!
//! Everything here works on byte slices; [`Container`] is the only stateful
//! type (a compressed DXE volume that can be edited and recompressed).

use std::fs;
use std::ops::Range;
use std::path::Path;

pub const IMAGE_SIZE: usize = 0x100_0000; // 16 MB
/// Where the 13G images keep the FV holding the compressed DXE volumes.
pub const OUTER_FV_OFF: usize = 0x310_000;
/// Far jump the application processors start from; never touched by a transform.
pub const AP_STARTUP_OFF: usize = 0xFFC_000;
pub const AP_STARTUP_DATA: [u8; 16] =
    [0xEA, 0xD0, 0xFF, 0x00, 0xF0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x27, 0x2D];
/// How the 16 MB image is mapped in the FIT entry addresses (0xFFD78C60 = offset 0xD78C60).
pub const FLASH_BASE: u32 = 0xFF00_0000;
pub const MICROCODE_SCAN: Range<usize> = 0xC0_0000..0xF9_0000;
pub const FIT_SCAN_START: usize = 0xF0_0000;
/// Dell `.hdr` payload: a "$RBU" header (0x54 bytes on every 13G package),
/// then the BIOS image, then a trailer.
pub const HDR_MAGIC: [u8; 4] = *b"$RBU";
pub const HDR_IMAGE_OFF: usize = 0x54;

pub const LZMA_GUID: [u8; 16] = hex16("98584EEE143959429D6EDC7BD79403CF");
pub const NVME_GUID: [u8; 16] = hex16("F4BDE35BCF53A346A6A973C34A6E5EE3");
pub const MP_SERVICES_GUID: [u8; 16] = hex16("05A6DD3F6EA7464FAD2912F4531B3D08");
pub const TURBOEDGE_DXE_GUID: [u8; 16] = hex16("DA1F5A6BBE529E4FB0D37EC8A1F4D265");

// FFS file types
pub const FFS_TYPE_DRIVER: u8 = 0x07;
pub const FFS_TYPE_FFS_PAD: u8 = 0xF0;
// Section types
pub const SEC_TYPE_COMPRESSION: u8 = 0x01;
pub const SEC_TYPE_GUIDED: u8 = 0x02;
pub const SEC_TYPE_FV_IMAGE: u8 = 0x03;
pub const SEC_TYPE_PE32: u8 = 0x10;
pub const SEC_TYPE_PIC: u8 = 0x11;
pub const SEC_TYPE_DEPEX: u8 = 0x13;
pub const SEC_TYPE_UI: u8 = 0x15;

pub const FIT_TYPE_MICROCODE: u8 = 0x01;

pub const NVME_VARIANTS: &[(&str, &str)] = &[
    ("5", "NvmExpressDxe_5.ffs"),
    ("4", "NvmExpressDxe_4.ffs"),
    ("small", "NvmExpressDxe_Small.ffs"),
    ("min", "NvmExpressDxe_Small_Compressed.ffs"),
];

pub const fn hex16(s: &str) -> [u8; 16] {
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

pub fn guid_hex(g: &[u8]) -> String {
    g.iter().map(|b| format!("{b:02X}")).collect()
}

pub fn align(v: usize, n: usize) -> usize {
    (v + n - 1) & !(n - 1)
}

pub fn rd32(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}

pub fn rd64(b: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}

/// Store a 24-bit value (section / FFS sizes).
pub fn wr24(b: &mut [u8], v: usize) {
    b[..3].copy_from_slice(&(v as u32).to_le_bytes()[..3]);
}

pub fn sha256_hex(data: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

pub fn die(msg: impl std::fmt::Display) -> ! {
    eprintln!("dellimg: {msg}");
    std::process::exit(1)
}

pub fn read(path: &Path) -> Vec<u8> {
    fs::read(path).unwrap_or_else(|e| die(format!("cannot read {}: {e}", path.display())))
}

// ---------------------------------------------------------------------------
// FV / FFS
// ---------------------------------------------------------------------------

/// FFS / section size from its 3-byte little-endian header field at `o`.
pub fn size24(b: &[u8], o: usize) -> usize {
    b[o] as usize | (b[o + 1] as usize) << 8 | (b[o + 2] as usize) << 16
}

pub fn ffs_size(h: &[u8]) -> usize {
    size24(h, 20)
}

pub fn ffs_type(h: &[u8]) -> u8 {
    h[18]
}

pub fn is_fv(b: &[u8]) -> bool {
    b.len() >= 0x48 && &b[0x28..0x2C] == b"_FVH"
}

/// Offset of the first FFS file inside an FV.
pub fn fv_start(fv: &[u8]) -> usize {
    let hdrlen = u16::from_le_bytes([fv[0x30], fv[0x31]]) as usize;
    let ext = u16::from_le_bytes([fv[0x34], fv[0x35]]) as usize;
    let mut start = hdrlen;
    if ext != 0 {
        start = start.max(ext + rd32(fv, ext + 16) as usize);
    }
    align(start, 8)
}

pub fn fv_length(fv: &[u8]) -> usize {
    rd64(fv, 0x20) as usize
}

/// PI spec: the 16-bit words of the FV header (extended header included) sum
/// to zero, the word at 0x32 holding the balance.
pub fn fv_header_ok(fv: &[u8]) -> bool {
    let hdrlen = u16::from_le_bytes([fv[0x30], fv[0x31]]) as usize;
    if hdrlen < 0x38 || hdrlen > fv.len() || !hdrlen.is_multiple_of(2) {
        return false;
    }
    fv[..hdrlen].as_chunks::<2>().0.iter().map(|w| u16::from_le_bytes(*w) as u64).sum::<u64>() & 0xFFFF == 0
}

/// Walk the FFS files of a firmware volume: `(offset, size)`, FV-relative,
/// plus the offset where free space begins.
pub fn try_walk_fv(fv: &[u8]) -> Result<(Vec<(usize, usize)>, usize), String> {
    if !is_fv(fv) {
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

pub fn walk_fv(fv: &[u8]) -> Vec<(usize, usize)> {
    try_walk_fv(fv).map(|(f, _)| f).unwrap_or_default()
}

/// `(start of free space, bytes free)` at the end of an FV.
pub fn fv_free_space(fv: &[u8]) -> Result<(usize, usize), String> {
    let (_, end) = try_walk_fv(fv)?;
    if end > fv.len() {
        return Err(format!("FV end {end:#x} exceeds volume size {:#x}", fv.len()));
    }
    Ok((end, fv.len() - end))
}

/// Append a complete FFS file at the free-space start of a raw FV. This is the
/// placement the validated R720/R420 golden images use (all existing files
/// stay where they are).
pub fn fv_append_ffs(fv: &[u8], ffs: &[u8]) -> Result<(Vec<u8>, usize), String> {
    if !ffs_looks_complete(ffs) {
        return Err("not a complete FFS file (header/data checksum or size)".into());
    }
    let (files, at) = try_walk_fv(fv)?;
    let need = at + align(ffs.len(), 8);
    if need > fv.len() {
        return Err(format!("FV overflow: {need:#x} > {:#x} bytes", fv.len()));
    }
    let mut parts: Vec<&[u8]> = files.iter().map(|(off, sz)| &fv[*off..*off + *sz]).collect();
    parts.push(ffs);
    Ok((rebuild_vol(fv, &parts), at))
}

/// Remove every FFS file matching `pred`, compacting the remaining files and
/// filling the tail with 0xFF. Returns the rebuilt volume and removal count.
pub fn fv_remove_where(fv: &[u8], pred: impl Fn(&[u8]) -> bool) -> (Vec<u8>, usize) {
    let before = match try_walk_fv(fv) {
        Ok((f, _)) => f,
        Err(_) => return (fv.to_vec(), 0),
    };
    let keep: Vec<&[u8]> = before
        .iter()
        .filter(|(off, sz)| !pred(&fv[*off..*off + *sz]))
        .map(|(off, sz)| &fv[*off..*off + *sz])
        .collect();
    let removed = before.len() - keep.len();
    if removed == 0 {
        (fv.to_vec(), 0)
    } else {
        (rebuild_vol(fv, &keep), removed)
    }
}

/// EDK2 header checksum: the header minus the Checksum.File and State bytes sums to 0.
pub fn ffs_header_ok(h: &[u8]) -> bool {
    let sum: u64 = h.iter().enumerate().filter(|(i, _)| *i != 17 && *i != 23).map(|(_, b)| *b as u64).sum();
    sum & 0xFF == 0
}

/// Data checksum: 0xAA when FFS_ATTRIB_CHECKSUM is clear, else the two's complement of the body.
pub fn ffs_data_ok(file: &[u8]) -> bool {
    if file.len() < 24 {
        return false;
    }
    if file[19] & 0x40 == 0 {
        file[17] == 0xAA
    } else {
        let sum: u64 = file[24..].iter().map(|b| *b as u64).sum();
        file[17] as u64 == (0u64.wrapping_sub(sum) & 0xFF)
    }
}

pub fn fix_ffs_header_checksum(h: &mut [u8]) {
    h[16] = 0;
    let sum: u64 = h.iter().enumerate().filter(|(i, _)| *i != 17 && *i != 23).map(|(_, b)| *b as u64).sum();
    h[16] = (0u64.wrapping_sub(sum) & 0xFF) as u8;
}

/// Is `file` a complete, sane FFS file (for validating a `--ffs` input)?
pub fn ffs_looks_complete(file: &[u8]) -> bool {
    file.len() >= 24 && ffs_size(file) == file.len() && ffs_header_ok(&file[..24]) && ffs_data_ok(file)
}

/// One section of an FFS file: its `typ` and the byte range of its content
/// (after the 4-byte common header), file-relative.
pub struct Section {
    pub typ: u8,
    pub off: usize,
    pub len: usize,
}

/// Top-level sections of an FFS file.
pub fn sections(ffs: &[u8]) -> Vec<Section> {
    if ffs.len() < 24 || ffs_size(ffs) > ffs.len() {
        return Vec::new();
    }
    let end = ffs_size(ffs);
    // FFS_ATTRIB_DATA_ALIGNMENT: the section stream starts on that boundary
    // counted from the beginning of the file header.
    let attr_align = [1usize, 16, 128, 512, 1024, 2048, 4096, 8192][((ffs[19] >> 3) & 7) as usize];
    let mut off = align(24, attr_align);
    let mut out = Vec::new();
    while off + 4 <= end {
        let sz = size24(ffs, off);
        if sz < 4 || off + sz > end {
            break;
        }
        out.push(Section { typ: ffs[off + 3], off: off + 4, len: sz - 4 });
        off = align(off + sz, 4);
    }
    out
}

/// Decompressed content of a compression section (standard "none" or GUIDed
/// LZMA). `None` for anything else.
fn expanded_section(host: &[u8], s: &Section) -> Option<Vec<u8>> {
    let body = &host[s.off..s.off + s.len];
    match s.typ {
        SEC_TYPE_COMPRESSION if body.len() >= 8 => {
            // 4-byte uncompressed size, 1-byte type (0 = none), then sections
            if body[4] == 0 { Some(body[5..].to_vec()) } else { None }
        }
        SEC_TYPE_GUIDED if body.len() >= 20 => {
            let dataoff = u16::from_le_bytes([body[16], body[17]]) as usize;
            if body[..16] == LZMA_GUID { lzma_decompress(&body[dataoff.min(body.len())..]).ok() } else { None }
        }
        _ => None,
    }
}

/// A module (one FFS file) with its sections expanded — PE image, UI name
/// and DEPEX, also when they sit inside a compressed section.
#[derive(Clone, Debug)]
pub struct Module {
    /// Offset of the FFS file inside its volume.
    pub off: usize,
    pub guid: [u8; 16],
    pub name: String,
    pub ffs: Vec<u8>,
    pub pe: Option<Vec<u8>>,
    pub depex: Option<Vec<u8>>,
}

fn utf16z(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).take_while(|&u| u != 0).collect();
    String::from_utf16_lossy(&units)
}

pub fn module_of_ffs(off: usize, ffs: Vec<u8>) -> Module {
    let mut m = Module {
        off,
        guid: ffs[..16].try_into().unwrap(),
        name: String::new(),
        pe: None,
        depex: None,
        ffs: ffs.clone(),
    };
    let mut streams: Vec<Vec<u8>> = vec![ffs];
    while let Some(host) = streams.pop() {
        for s in sections(&host) {
            match s.typ {
                SEC_TYPE_PE32 | SEC_TYPE_PIC if m.pe.is_none() => m.pe = Some(host[s.off..s.off + s.len].to_vec()),
                SEC_TYPE_UI => m.name = utf16z(&host[s.off..s.off + s.len]),
                SEC_TYPE_DEPEX if m.depex.is_none() => m.depex = Some(host[s.off..s.off + s.len].to_vec()),
                SEC_TYPE_COMPRESSION | SEC_TYPE_GUIDED => {
                    if let Some(inner) = expanded_section(&host, &s) {
                        streams.push(inner);
                    }
                }
                _ => {}
            }
        }
    }
    m
}

/// How reports name a volume: the compressed DXE volumes are numbered from
/// 1, 0 is the outer FV that holds them (and, in some models, plain drivers).
pub fn vol_name(fv: usize) -> String {
    if fv == 0 { "the outer FV".to_string() } else { format!("FV{fv}") }
}

/// Modules of one FFS file: the file itself and, when it carries an
/// uncompressed nested FV (FV-image section), that FV's modules.
pub fn modules_of_ffs(off: usize, ffs: &[u8], depth: usize) -> Vec<Module> {
    let mut out = Vec::new();
    if depth < 4 {
        for s in sections(ffs) {
            if s.typ == SEC_TYPE_FV_IMAGE {
                out.extend(modules_of_fv(&ffs[s.off..s.off + s.len], depth + 1));
            }
        }
    }
    out.push(module_of_ffs(off, ffs.to_vec()));
    out
}

/// Modules of an FV in file order, descending into uncompressed nested FVs
/// (FV-image sections).
pub fn modules_of_fv(vol: &[u8], depth: usize) -> Vec<Module> {
    let mut out = Vec::new();
    for (off, sz) in walk_fv(vol) {
        if ffs_type(&vol[off..]) == FFS_TYPE_FFS_PAD {
            continue;
        }
        out.extend(modules_of_ffs(off, &vol[off..off + sz], depth));
    }
    out
}

// ---------------------------------------------------------------------------
// LZMA (EDK2-compatible ALONE streams)
// ---------------------------------------------------------------------------

pub fn lzma_decompress(data: &[u8]) -> Result<Vec<u8>, String> {
    let mut r = std::io::Cursor::new(data);
    let mut w = Vec::new();
    lzma_rs::lzma_decompress(&mut r, &mut w).map_err(|e| format!("LZMA decompress: {e}"))?;
    Ok(w)
}

/// 13-byte ALONE header (props, dictionary size, real unpacked size) + a raw
/// LZMA stream without end marker: the same shape as the stock Dell volumes.
pub fn lzma_compress(data: &[u8]) -> Vec<u8> {
    lzma_compress_with(data, 64, 48)
}

/// Same as [`lzma_compress`] but with an explicit fast-byte/match-cycle
/// setting. 13G keeps the validated 64/48 preset; the 12G EfiLdr streams use
/// 273/152, matching 7-Zip `-mx=9` with `fb=273` (mc = 16 + fb/2) and the
/// validated R720/R420 golden builds byte-for-byte.
pub fn lzma_compress_with(data: &[u8], fb: u32, mc: u32) -> Vec<u8> {
    let props = lzma_sdk_rs::LzmaProps { lc: 3, lp: 0, pb: 2, dict_size: 1 << 24, fb, mc };
    let mut out = Vec::with_capacity(13 + data.len() / 4);
    out.extend_from_slice(&lzma_sdk_rs::decoder_props(&props));
    out.extend_from_slice(&(data.len() as u64).to_le_bytes());
    out.extend_from_slice(&lzma_sdk_rs::encode(data, &props));
    out
}

// ---------------------------------------------------------------------------
// GUIDed-LZMA FV containers
// ---------------------------------------------------------------------------

pub fn is_lzma_container(file: &[u8]) -> bool {
    file.len() >= 0x40 && file[0x18 + 3] == SEC_TYPE_GUIDED && file[0x18 + 4..0x18 + 20] == LZMA_GUID
}

fn lzma_stream_of(file: &[u8]) -> Result<Vec<u8>, String> {
    let sec_size = size24(file, 0x18);
    let dataoff = u16::from_le_bytes([file[0x18 + 20], file[0x18 + 21]]) as usize;
    if dataoff != 0x18 {
        return Err(format!("unexpected GUIDed section DataOffset {dataoff:#x}"));
    }
    if 0x18 + sec_size > file.len() || sec_size <= dataoff {
        return Err(format!("GUIDed section overruns its file ({sec_size:#x})"));
    }
    Ok(file[0x18 + dataoff..0x18 + sec_size].to_vec())
}

/// In-place same-length replacement: overwrite every occurrence of `from`
/// with `to`, return how many.
fn replace_all(buf: &mut [u8], from: &[u8], to: &[u8]) -> usize {
    assert_eq!(from.len(), to.len(), "in-place replacement must keep the length");
    let mut n = 0;
    let mut i = 0;
    while i + from.len() <= buf.len() {
        if &buf[i..i + from.len()] == from {
            buf[i..i + to.len()].copy_from_slice(to);
            i += to.len();
            n += 1;
        } else {
            i += 1;
        }
    }
    n
}

/// Refresh the FFS data-checksum byte after the body changed (only
/// meaningful with FFS_ATTRIB_CHECKSUM set; the 0xAA marker stays otherwise).
fn fix_ffs_data_checksum(ffs: &mut [u8]) {
    if ffs.len() >= 24 && ffs[19] & 0x40 != 0 {
        let sum: u64 = ffs[24..].iter().map(|&b| b as u64).sum();
        ffs[17] = (0u64.wrapping_sub(sum) & 0xFF) as u8;
    }
}

/// A compressed DXE volume as it sits in the outer FV: one FFS file whose
/// GUIDed section holds an LZMA stream of `(16-byte header + inner FV)`.
pub struct Container {
    pub off: usize,          // outer-FV-relative offset of the container FFS file
    pub file: Vec<u8>,       // current file bytes (rebuilt on modification)
    pub stream_hdr: Vec<u8>, // 0x10 bytes prepended to the inner FV
    pub vol: Vec<u8>,        // inner FV bytes
    pub dirty: bool,         // vol changed; recompressed once at the end
}

pub fn container_open(file: &[u8], off: usize) -> Result<Container, String> {
    let stream = lzma_stream_of(file)?;
    if stream.len() < 13 {
        return Err("LZMA stream shorter than its header".into());
    }
    let inner = lzma_decompress(&stream)?;
    if inner.len() <= 0x10 || !is_fv(&inner[0x10..]) {
        return Err("decompressed stream does not start with an FV".into());
    }
    Ok(Container { off, file: file.to_vec(), stream_hdr: inner[..0x10].to_vec(), vol: inner[0x10..].to_vec(), dirty: false })
}

impl Container {
    pub fn files(&self) -> Vec<(usize, usize)> {
        walk_fv(&self.vol)
    }

    pub fn modules(&self) -> Vec<Module> {
        modules_of_fv(&self.vol, 0)
    }

    /// Bytes of free space at the end of the inner FV.
    pub fn free(&self) -> usize {
        match try_walk_fv(&self.vol) {
            Ok((_, end)) => self.vol.len() - end,
            Err(_) => 0,
        }
    }

    /// FFS files matching `pred`: (offset, bytes).
    pub fn find(&self, pred: impl Fn(&[u8]) -> bool) -> Vec<(usize, Vec<u8>)> {
        self.files()
            .into_iter()
            .filter(|(off, sz)| pred(&self.vol[*off..*off + *sz]))
            .map(|(off, sz)| (off, self.vol[off..off + sz].to_vec()))
            .collect()
    }

    /// Delete every file matching `pred`; returns how many.
    pub fn remove_where(&mut self, pred: impl Fn(&[u8]) -> bool) -> usize {
        let (vol, removed) = fv_remove_where(&self.vol, pred);
        if removed > 0 {
            self.vol = vol;
            self.dirty = true;
        }
        removed
    }

    /// In-place same-length replacement of `from` with `to` — in both the
    /// ASCII and the UTF-16LE encodings — inside the top-level files whose UI
    /// name or GUID hex matches one of `names`. Returns (file name, count)
    /// for the files that changed and keeps FFS data checksums valid.
    pub fn replace_in_modules(&mut self, from: &str, to: &str, names: &[&str]) -> Vec<(String, usize)> {
        assert_eq!(from.len(), to.len());
        let utf16 = |s: &str| s.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<u8>>();
        let (fa, ta, fu, tu) = (from.as_bytes(), to.as_bytes(), utf16(from), utf16(to));
        let hit = |m: &Module| names.iter().any(|n| m.name.eq_ignore_ascii_case(n) || guid_hex(&m.guid).eq_ignore_ascii_case(n));
        // top-level files only: a nested FV's offsets are relative to itself
        let targets: Vec<Module> = walk_fv(&self.vol)
            .into_iter()
            .filter(|(off, _sz)| ffs_type(&self.vol[*off..]) != FFS_TYPE_FFS_PAD)
            .map(|(off, sz)| module_of_ffs(off, self.vol[off..off + sz].to_vec()))
            .filter(&hit)
            .collect();
        let mut out = Vec::new();
        for m in targets {
            let end = m.off + m.ffs.len();
            let n = replace_all(&mut self.vol[m.off..end], fa, ta) + replace_all(&mut self.vol[m.off..end], &fu, &tu);
            if n > 0 {
                fix_ffs_data_checksum(&mut self.vol[m.off..end]);
                self.dirty = true;
                let label = if m.name.is_empty() { guid_hex(&m.guid) } else { m.name.clone() };
                out.push((label, n));
            }
        }
        out
    }

    /// Insert `ffs` right after the last DXE-driver (type 0x07) file — or, in
    /// a volume without drivers, after the last non-pad file; into an empty
    /// volume, as its first file.
    /// Returns the inner-FV offset the new file lands at.
    pub fn insert_after_last_driver(&mut self, ffs: &[u8]) -> Result<usize, String> {
        let files = self.files();
        let typ = |off: usize| ffs_type(&self.vol[off..]);
        let anchor = files
            .iter()
            .rposition(|(off, _)| typ(*off) == FFS_TYPE_DRIVER)
            .or_else(|| files.iter().rposition(|(off, _)| typ(*off) != FFS_TYPE_FFS_PAD));
        let mut parts: Vec<Vec<u8>> = Vec::new();
        let mut insert_at = fv_start(&self.vol);
        for (i, (off, sz)) in files.iter().enumerate() {
            parts.push(self.vol[*off..*off + *sz].to_vec());
            if Some(i) == anchor {
                let mut probe = self.vol[..fv_start(&self.vol)].to_vec();
                for p in &parts {
                    probe.extend_from_slice(p);
                    probe.resize(align(probe.len(), 8), 0xFF);
                }
                insert_at = probe.len();
                parts.push(ffs.to_vec());
            }
        }
        if anchor.is_none() {
            parts.push(ffs.to_vec());
        }
        let needed = fv_start(&self.vol) + parts.iter().map(|p| align(p.len(), 8)).sum::<usize>();
        if needed > self.vol.len() {
            return Err(format!("inner FV overflow: {needed:#x} > {:#x} bytes", self.vol.len()));
        }
        let refs: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
        self.vol = rebuild_vol(&self.vol, &refs);
        self.dirty = true;
        Ok(insert_at)
    }

    /// Recompress and rebuild the container file from the current volume.
    /// Called once per container after all transforms (compression dominates
    /// the run time: ~3-6 s per volume).
    pub fn rebuild(&mut self) {
        let mut inner = self.stream_hdr.clone();
        inner.extend_from_slice(&self.vol);
        let stream = lzma_compress(&inner);
        assert_eq!(lzma_decompress(&stream).expect("round-trip"), inner, "LZMA round-trip failed");
        let guid_tail = self.file[0x18 + 4..0x18 + 24].to_vec();
        let sec_size = 4 + guid_tail.len() + stream.len();
        let mut out = Vec::with_capacity(24 + sec_size);
        let mut hdr = [0u8; 24];
        hdr.copy_from_slice(&self.file[..24]);
        wr24(&mut hdr[20..23], 24 + sec_size);
        fix_ffs_header_checksum(&mut hdr);
        out.extend_from_slice(&hdr);
        out.extend_from_slice(&(sec_size as u32).to_le_bytes()[..3]);
        out.push(SEC_TYPE_GUIDED);
        out.extend_from_slice(&guid_tail);
        out.extend_from_slice(&stream);
        self.file = out;
    }
}

/// Rebuild an FV from a file list (8-aligned, FF-padded to the original size).
pub fn rebuild_vol(vol: &[u8], new_files: &[&[u8]]) -> Vec<u8> {
    let mut out = vol[..fv_start(vol)].to_vec();
    for f in new_files {
        out.extend_from_slice(f);
        out.resize(align(out.len(), 8), 0xFF);
    }
    assert!(out.len() <= vol.len(), "inner FV overflow: {:#x} > {:#x}", out.len(), vol.len());
    out.resize(vol.len(), 0xFF);
    out
}

// ---------------------------------------------------------------------------
// Microcode + FIT (generic scans, no per-model offsets)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
pub struct Microcode {
    pub off: usize,
    pub cpuid: u32,
    pub rev: u32,
    pub size: usize,
}

pub fn microcode_at(img: &[u8], off: usize) -> Option<Microcode> {
    if off + 48 > img.len() || rd32(img, off) != 1 || rd32(img, off + 20) != 1 {
        return None;
    }
    let size = rd32(img, off + 32) as usize;
    if !(0x400..=0x4_0000).contains(&size) || off + size > img.len() {
        return None;
    }
    Some(Microcode { off, cpuid: rd32(img, off + 12), rev: rd32(img, off + 4), size })
}

pub fn list_microcodes(img: &[u8]) -> Vec<Microcode> {
    MICROCODE_SCAN.clone().step_by(16).filter_map(|off| microcode_at(img, off)).collect()
}

/// FIT entry addresses are image offsets biased by the flash mapping.
pub fn fit_target(addr: u64) -> usize {
    (addr as u32).wrapping_sub(FLASH_BASE) as usize
}

/// Where the FIT starts. The header carries the entry count (header
/// included, at least 2) and a fixed version / type pair; the stock 13G images
/// have 6-8 entries, and erasing the 306F2 microcode leaves at least 5.
pub fn find_fit(img: &[u8]) -> Option<usize> {
    (FIT_SCAN_START..img.len().saturating_sub(112)).step_by(16).find(|&off| {
        &img[off..off + 8] == b"_FIT_   "
            && (2..=64).contains(&img[off + 8])
            && img[off + 12..off + 15] == [0x00, 0x01, 0x80] // version 0x0100, header type 0x80
    })
}

/// FIT entries as `(index, type, target image offset)`; empty when no FIT.
pub fn fit_entries(img: &[u8]) -> Vec<(usize, u8, usize)> {
    let Some(fit_off) = find_fit(img) else { return Vec::new() };
    let n = img[fit_off + 8] as usize;
    (1..n)
        .map(|i| {
            let e = fit_off + i * 16;
            (i, img[e + 14], fit_target(rd64(img, e)))
        })
        .collect()
}

pub fn fit_checksum_ok(img: &[u8]) -> bool {
    let Some(fit_off) = find_fit(img) else { return false };
    let n = img[fit_off + 8] as usize;
    img[fit_off..fit_off + 16 * n].iter().fold(0u64, |s, x| s + *x as u64) & 0xFF == 0
}

// ---------------------------------------------------------------------------
// TurboEdge parameter block (TECF) inside a PE image
// ---------------------------------------------------------------------------

pub use turboedge_core::params::ParamBlock;

fn find4(h: &[u8], n: &[u8; 4]) -> Option<usize> {
    if h.len() < 4 {
        return None;
    }
    (0..=h.len() - 4).find(|&i| &h[i..i + 4] == n)
}

/// Every valid TECF block in a PE image: (offset in `pe`, block).
pub fn tecf_blocks(pe: &[u8]) -> Vec<(usize, ParamBlock)> {
    let mut out = Vec::new();
    let mut at = find4(pe, b"TECF");
    while let Some(i) = at {
        if let Ok(b) = ParamBlock::decode(&pe[i..]) {
            out.push((i, b));
        }
        at = find4(&pe[i + 1..], b"TECF").map(|n| n + i + 1);
    }
    out
}

/// A TurboEdge driver: our FFS GUID, or any module carrying a valid TECF block.
pub fn is_turboedge(ffs: &[u8]) -> bool {
    if ffs.len() < 24 || ffs_size(ffs) != ffs.len() {
        return false;
    }
    if ffs[..16] == TURBOEDGE_DXE_GUID {
        return true;
    }
    let m = module_of_ffs(0, ffs.to_vec());
    m.pe.is_some_and(|pe| !tecf_blocks(&pe).is_empty())
}

/// First occurrence of `n` in `h`.
pub fn find_bytes(h: &[u8], n: &[u8]) -> Option<usize> {
    if n.is_empty() || h.len() < n.len() {
        return None;
    }
    (0..=h.len() - n.len()).find(|&i| &h[i..i + n.len()] == n)
}

/// (`wrmsr` count, `rdmsr` count) of a PE image.
pub fn msr_ops(pe: &[u8]) -> (usize, usize) {
    let count = |pat: &[u8]| {
        let mut n = 0;
        let mut at = find_bytes(pe, pat);
        while let Some(i) = at {
            n += 1;
            at = find_bytes(&pe[i + 1..], pat).map(|k| k + i + 1);
        }
        n
    };
    (count(&[0x0F, 0x30]), count(&[0x0F, 0x32]))
}

/// Watched MSR indices that appear as `mov ecx, imm32` immediates in a PE
/// image (EDK2 passes the MSR index to the `AsmWriteMsr64` helper in ecx). A
/// fingerprint only: small immediates are also ordinary constants. Empty
/// unless the image has a `wrmsr` or `rdmsr` instruction.
pub fn msr_refs(pe: &[u8], watched: &[u32]) -> Vec<u32> {
    let (wr, rd) = msr_ops(pe);
    if wr == 0 && rd == 0 {
        return Vec::new();
    }
    watched
        .iter()
        .copied()
        .filter(|&msr| {
            let pat = [0xB9, msr as u8, (msr >> 8) as u8, (msr >> 16) as u8, (msr >> 24) as u8];
            find_bytes(pe, &pat).is_some()
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Tests: the primitives on hand-built volumes (no firmware fixture needed)
// ---------------------------------------------------------------------------

/// Builders for the structures the tool edits, laid out as the stock Dell
/// images lay them out.
#[cfg(test)]
pub(crate) mod test_data {
    use super::*;

    /// An FFS driver file: DEPEX (MP Services), PE32, UI name — header and
    /// data checksums valid.
    pub fn ffs_file(guid: [u8; 16], typ: u8, name: &str, pe: &[u8]) -> Vec<u8> {
        let ui: Vec<u8> = name.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
        let depex: Vec<u8> = std::iter::once(0x02).chain(MP_SERVICES_GUID).chain(std::iter::once(0x08)).collect();
        // sections are 4-byte aligned inside the file
        let mut body = Vec::new();
        for (typ, content) in [(SEC_TYPE_DEPEX, &depex[..]), (SEC_TYPE_PE32, pe), (SEC_TYPE_UI, &ui[..])] {
            let mut s = vec![0, 0, 0, typ];
            wr24(&mut s, 4 + content.len());
            s.extend_from_slice(content);
            body.extend(s);
            body.resize(align(body.len(), 4), 0);
        }
        let mut f = vec![0u8; 24];
        f[..16].copy_from_slice(&guid);
        wr24(&mut f[20..23], 24 + body.len());
        f[17] = 0xAA;
        f[18] = typ;
        f[23] = 0xF8;
        fix_ffs_header_checksum(&mut f[..24]);
        f.extend(body);
        f
    }

    /// A firmware volume of `len` bytes (0x48-byte header, one block-map
    /// entry) holding `files`; the rest is erased.
    pub fn fv(len: usize, files: &[&[u8]]) -> Vec<u8> {
        assert!(len >= 0x48);
        let mut v = vec![0xFF; len];
        v[..0x48].fill(0);
        v[16..32].copy_from_slice(&hex16("8C8CE5788A3D4F1C9935896185C32DD3"));
        v[32..40].copy_from_slice(&(len as u64).to_le_bytes());
        v[40..44].copy_from_slice(b"_FVH");
        v[44..48].copy_from_slice(&0x0004_FEFFu32.to_le_bytes());
        v[48..50].copy_from_slice(&0x48u16.to_le_bytes());
        v[54] = 0;
        v[55] = 2;
        v[0x38..0x3C].copy_from_slice(&1u32.to_le_bytes());
        v[0x3C..0x40].copy_from_slice(&(len as u32).to_le_bytes());
        let sum: u16 = (0..0x48).step_by(2).map(|i| u16::from_le_bytes([v[i], v[i + 1]])).fold(0u16, u16::wrapping_add);
        v[50..52].copy_from_slice(&sum.wrapping_neg().to_le_bytes());
        let mut off = 0x48;
        for f in files {
            v[off..off + f.len()].copy_from_slice(f);
            off = align(off + f.len(), 8);
        }
        assert!(off <= len, "test volume too small for its files");
        v
    }

    /// `vol` as the outer FV stores it: an FFS file whose GUIDed section
    /// holds the LZMA stream of (16-byte header + volume).
    pub fn container(vol: &[u8]) -> Vec<u8> {
        let mut inner = vec![0x5Au8; 16];
        inner.extend_from_slice(vol);
        let stream = lzma_compress(&inner);
        let sec = 4 + 16 + 2 + 2 + stream.len();
        let mut f = vec![0u8; 24];
        f[..16].copy_from_slice(&[0x33u8; 16]);
        wr24(&mut f[20..23], 24 + sec);
        f[17] = 0xAA;
        f[18] = 0x0B;
        f[23] = 0xF8;
        fix_ffs_header_checksum(&mut f[..24]);
        f.extend_from_slice(&(sec as u32).to_le_bytes()[..3]);
        f.push(SEC_TYPE_GUIDED);
        f.extend(LZMA_GUID);
        f.extend(0x18u16.to_le_bytes());
        f.extend(1u16.to_le_bytes());
        f.extend(stream);
        f
    }
}

#[cfg(test)]
mod tests {
    use super::test_data::*;
    use super::*;
    use turboedge_core::{Config, CpuConfig};

    const PE: [u8; 6] = [0x4D, 0x5A, 0x90, 0x00, 0x03, 0x00];

    fn guid(b: u8) -> [u8; 16] {
        let mut g = [0x11u8; 16];
        g[0] = b;
        g
    }

    /// The 48 TECF bytes of a configuration (repr(C), no padding).
    fn tecf_bytes(core_mv: i32) -> Vec<u8> {
        let cpu = CpuConfig { core_mv, cache_mv: 0, sa_mv: 0, vccin_mv: Some(1800), svid_disable: true, uncore: None, core_ratio: None, ring_ratio: None, bins: None };
        let cfg = Config { cpu1: cpu, cpu2: cpu, turbo_unlock: true, oc_lock: true, turbo_unlock2: true, oc_lock2: true, beep: None };
        let b = ParamBlock::encode(&cfg);
        unsafe { core::ptr::read(&b as *const ParamBlock as *const [u8; turboedge_core::params::PARAM_SIZE]).to_vec() }
    }

    #[test]
    fn ffs_file_is_complete_and_its_sections_are_in_order() {
        let f = ffs_file(guid(1), FFS_TYPE_DRIVER, "DriverOne", &PE);
        assert!(ffs_looks_complete(&f));
        let types: Vec<u8> = sections(&f).into_iter().map(|s| s.typ).collect();
        assert_eq!(types, [SEC_TYPE_DEPEX, SEC_TYPE_PE32, SEC_TYPE_UI]);
        let m = module_of_ffs(0, f.clone());
        assert_eq!(m.name, "DriverOne");
        assert_eq!(m.pe.as_deref(), Some(&PE[..]));
        let depex = m.depex.unwrap();
        assert_eq!((depex[0], *depex.last().unwrap()), (0x02, 0x08));
        assert_eq!(&depex[1..17], &MP_SERVICES_GUID);

        // a flipped header byte is caught; a flipped body byte is not, because
        // the data checksum is the fixed 0xAA when FFS_ATTRIB_CHECKSUM is clear
        let mut g = f.clone();
        g[2] ^= 0x01;
        assert!(!ffs_header_ok(&g[..24]));
        let mut h = f.clone();
        *h.last_mut().unwrap() ^= 0xFF;
        assert!(ffs_looks_complete(&h));

        // with the attribute set, the body is covered too
        let mut c = f;
        c[19] |= 0x40;
        fix_ffs_header_checksum(&mut c[..24]);
        let sum: u64 = c[24..].iter().map(|&b| b as u64).sum();
        c[17] = (0u64.wrapping_sub(sum) & 0xFF) as u8;
        assert!(ffs_looks_complete(&c));
        *c.last_mut().unwrap() ^= 0xFF;
        assert!(!ffs_data_ok(&c));
    }

    #[test]
    fn fv_walk_lists_files_and_stops_at_erased_space() {
        let a = ffs_file(guid(1), FFS_TYPE_DRIVER, "A", &PE);
        let b = ffs_file(guid(2), FFS_TYPE_DRIVER, "B", &PE);
        let v = fv(0x400, &[&a, &b]);
        assert!(is_fv(&v) && fv_header_ok(&v) && fv_start(&v) == 0x48);
        let (files, end) = try_walk_fv(&v).unwrap();
        assert_eq!(files, vec![(0x48, a.len()), (align(0x48 + a.len(), 8), b.len())]);
        assert_eq!(end, align(align(0x48 + a.len(), 8) + b.len(), 8));
        assert!(v[end..].iter().all(|&x| x == 0xFF));
        assert_eq!(modules_of_fv(&v, 0).into_iter().map(|m| m.name).collect::<Vec<_>>(), ["A", "B"]);
        let mut broken = v;
        broken[50] ^= 0xFF;
        assert!(!fv_header_ok(&broken));
    }

    #[test]
    fn turboedge_is_recognised_by_guid_or_by_its_parameter_block() {
        let mut pe = PE.to_vec();
        pe.extend(std::iter::repeat_n(0x90, 40));
        pe.extend(tecf_bytes(-25));
        assert_eq!(tecf_blocks(&pe).len(), 1);
        assert_eq!(tecf_blocks(&pe)[0].1.to_config().cpu1.core_mv, -25);
        // our GUID, whatever the body
        assert!(is_turboedge(&ffs_file(TURBOEDGE_DXE_GUID, FFS_TYPE_DRIVER, "X", &PE)));
        // another GUID, but a valid parameter block
        assert!(is_turboedge(&ffs_file(guid(7), FFS_TYPE_DRIVER, "Y", &pe)));
        // neither
        assert!(!is_turboedge(&ffs_file(guid(8), FFS_TYPE_DRIVER, "Z", &PE)));
        // a corrupted block is not one (flip the checksum byte)
        let mut bad = pe.clone();
        let at = bad.len() - turboedge_core::params::PARAM_SIZE + 14;
        bad[at] ^= 0x01;
        assert!(tecf_blocks(&bad).is_empty());
        // the msr helpers need the instructions, not just the immediates
        assert!(msr_refs(&[0xB9, 0xAD, 0x01, 0x00, 0x00], &WATCHED).is_empty()); // no wrmsr/rdmsr
    }

    const WATCHED: [u32; 2] = [0x1AD, 0x8B];

    #[test]
    fn brand_replaces_only_whitelisted_modules_in_both_encodings() {
        let mut body = Vec::new();
        body.extend("PowerEdge R730".encode_utf16().flat_map(u16::to_le_bytes));
        body.extend_from_slice(b"MDL_PowerEdge");
        let hii = ffs_file(guid(1), FFS_TYPE_DRIVER, "DellHiiSetup", &body);
        let smb = ffs_file(guid(2), FFS_TYPE_DRIVER, "DellSmbiosTableBuildDxe", &body);
        let vol = fv(0x400 + align(hii.len(), 8) + align(smb.len(), 8), &[&hii, &smb]);
        let mut c = container_open(&test_data::container(&vol), 0).unwrap();
        let hits = c.replace_in_modules("PowerEdge", "TurboEdge", &["DellHiiSetup"]);
        assert_eq!(hits, vec![("DellHiiSetup".to_string(), 2)]);
        let count = |vol: &[u8], word: &str| {
            (0..vol.len())
                .filter(|&i| vol[i..].starts_with(word.as_bytes()))
                .count()
                + (0..vol.len())
                    .filter(|&i| vol[i..].starts_with(&word.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<u8>>()))
                    .count()
        };
        assert_eq!(count(&c.vol, "TurboEdge"), 2); // UTF-16 + ASCII in the HII module
        assert_eq!(count(&c.vol, "PowerEdge"), 2); // both still in the SMBIOS module
        // a second run has nothing left to do
        assert!(c.replace_in_modules("PowerEdge", "TurboEdge", &["DellHiiSetup"]).is_empty());
    }

    #[test]
    fn brand_fixes_the_ffs_data_checksum() {
        let mut f = ffs_file(guid(3), FFS_TYPE_DRIVER, "DellHiiSetup", b"PowerEdge");
        f[19] |= 0x40; // FFS_ATTRIB_CHECKSUM: the body is covered from now on
        f[17] = 0x00; // and stale
        let vol = fv(0x400 + align(f.len(), 8), &[&f]);
        let mut c = container_open(&test_data::container(&vol), 0).unwrap();
        c.replace_in_modules("PowerEdge", "TurboEdge", &["DellHiiSetup"]);
        let (off, sz) = c.files()[0];
        let file = &c.vol[off..off + sz];
        let sum: u64 = file[24..].iter().map(|&b| b as u64).sum();
        assert_eq!(file[17], (0u64.wrapping_sub(sum) & 0xFF) as u8);
        assert!(file[24..].windows(9).any(|w| w == b"TurboEdge"));
    }

    #[test]
    fn brand_matches_a_module_by_its_guid_hex_when_it_has_no_ui_name() {
        // the boot title module carries its GUID as its name in flash
        let g = hex16("45024B26CB90B14A9A80C23328617A37");
        let f = ffs_file(g, FFS_TYPE_DRIVER, "", b"PowerEdge");
        let vol = fv(0x400 + align(f.len(), 8), &[&f]);
        let mut c = container_open(&test_data::container(&vol), 0).unwrap();
        let hits = c.replace_in_modules("PowerEdge", "TurboEdge", &[&guid_hex(&g)]);
        assert_eq!(hits, vec![(guid_hex(&g), 1)]);
    }

    #[test]
    fn container_round_trips_and_inserts_after_the_last_driver() {
        let a = ffs_file(guid(1), FFS_TYPE_DRIVER, "A", &PE);
        let b = ffs_file(NVME_GUID, FFS_TYPE_DRIVER, "B", &PE);
        let end = |files: &[(usize, usize)]| files.last().map_or(0x48, |&(o, s)| align(o + s, 8));
        let vol = fv(0x200, &[&a, &b]);
        let mut c = container_open(&container(&vol), 0x40).unwrap();
        assert_eq!(c.vol, vol);
        assert_eq!(c.free(), 0x200 - end(&c.files()));
        assert_eq!(c.modules().into_iter().map(|m| m.name).collect::<Vec<_>>(), ["A", "B"]);

        let x = ffs_file(TURBOEDGE_DXE_GUID, FFS_TYPE_DRIVER, "X", &PE);
        let at = c.insert_after_last_driver(&x).unwrap();
        assert_eq!(at, end(&c.files()[..2]));
        assert_eq!(c.files().len(), 3);
        assert!(c.dirty);
        let (placed, free) = (at, c.free());
        c.rebuild();
        let again = container_open(&c.file, 0).unwrap();
        assert_eq!(again.vol, c.vol);
        assert_eq!((again.free(), again.find(|f| f[..16] == TURBOEDGE_DXE_GUID)[0].0), (free, placed));

        // what does not fit is an error, and leaves the volume as it was
        let big = ffs_file(guid(9), FFS_TYPE_DRIVER, "Big", &vec![0u8; 0x100]);
        assert!(c.insert_after_last_driver(&big).is_err());
        assert_eq!(c.files().len(), 3);
        assert_eq!(c.remove_where(|f| f[..16] == NVME_GUID), 1);
        assert!(c.find(|f| f[..16] == NVME_GUID).is_empty());
        assert_eq!(c.remove_where(|f| f[..16] == NVME_GUID), 0);
    }
}
