//! Dell 12G (Rx20, 8 MiB) and 11G (Rx10, 4 MiB) EFI compatibility-layer
//! (`EFIL` container) support.
//!
//! Both generations embed an `EFIL` header followed by a descriptor table of
//! 0x40-byte entries. Entry 0 is the raw EfiLdr PE; the remaining entries
//! point at compressed streams (12G: LZMA-alone, 11G: Tiano) whose decoded
//! payloads are the DxeIpl/DxeCore PEs and the DXE volume (DXEMain FV).
//!
//! The golden R720/R420 modification keeps the EFIL layout fixed:
//! - insert the FFS at the free-space start of the DXEMain FV (after all files),
//! - recompress the modified FV into the *existing* descriptor slot,
//! - require the new stream to fit in the old slot, fill the remainder 0xFF,
//! - patch only the descriptor size field; EFIL total size, Efildr64 module
//!   sizes and the boot block stay byte-identical.

use crate::fw::*;
use crate::image::{Found, Placed};
use crate::tiano;

pub const EFIL_SIG: &[u8; 8] = b"EFIL\0\0\0\0";
const DESC_SIZE: usize = 0x40;
const DESC_FIRST: usize = 0x10;
const BOOT_BLOCK_LEN: usize = 0x20000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Codec {
    Raw,
    Lzma,
    Tiano,
}

impl Codec {
    pub fn name(self) -> &'static str {
        match self {
            Codec::Raw => "raw",
            Codec::Lzma => "lzma",
            Codec::Tiano => "tiano",
        }
    }
}

#[derive(Clone, Debug)]
pub struct EfiDesc {
    pub index: usize,
    pub desc_off: usize,
    pub src_offset: usize,
    pub stored_size: usize,
    pub path: String,
}

#[derive(Clone, Debug)]
pub struct ModuleHeader {
    pub off: usize,
    pub file_size: u32,
    pub mem_size: u32,
    pub codec_hint: u8,
}

#[derive(Clone, Debug)]
pub struct EfiLdrLayout {
    pub base: usize,
    pub total: usize,
    pub descs: Vec<EfiDesc>,
    pub module: Option<ModuleHeader>,
}

/// Find and validate an `EFIL` header in an image. Returns `None` when the
/// image has no EFIL compatibility layer.
pub fn scan_layout(img: &[u8]) -> Option<EfiLdrLayout> {
    let mut from = 0usize;
    while from + 0x100 <= img.len() {
        let rel = find_bytes(&img[from..], EFIL_SIG)?;
        let base = from + rel;
        if let Some(layout) = parse_layout(img, base) {
            return Some(layout);
        }
        from = base + 1;
    }
    None
}

fn parse_layout(img: &[u8], base: usize) -> Option<EfiLdrLayout> {
    if base + DESC_FIRST > img.len() {
        return None;
    }
    let total = rd32(img, base + 8) as usize;
    let count = rd32(img, base + 12) as usize;
    if total < DESC_FIRST + 2 * DESC_SIZE || total > img.len().saturating_sub(base) {
        return None;
    }
    if !(2..=32).contains(&count) {
        return None;
    }
    let desc_end = DESC_FIRST + count * DESC_SIZE;
    if desc_end > total || base + desc_end > img.len() {
        return None;
    }
    let mut descs = Vec::with_capacity(count);
    for i in 0..count {
        let off = base + DESC_FIRST + i * DESC_SIZE;
        let src_offset = rd32(img, off + 4) as usize;
        let stored_size = rd32(img, off + 8) as usize;
        if stored_size == 0 || src_offset < DESC_FIRST || src_offset.checked_add(stored_size)? > total {
            return None;
        }
        let raw = &img[off + 12..off + DESC_SIZE];
        let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
        let path = String::from_utf8_lossy(&raw[..end]).trim_end_matches('\0').to_string();
        descs.push(EfiDesc { index: i, desc_off: off, src_offset, stored_size, path });
    }
    // Entry 0 is the raw EfiLdr PE in all known Dell images.
    let e0 = &descs[0];
    if &img[base + e0.src_offset..base + e0.src_offset + 2] != b"MZ" {
        return None;
    }
    let module = parse_module_header(img, base);
    Some(EfiLdrLayout { base, total, descs, module })
}

fn parse_module_header(img: &[u8], base: usize) -> Option<ModuleHeader> {
    if base < 0x1b {
        return None;
    }
    let h = base - 0x1b;
    if img[h + 2..h + 4] != [0x1b, 0x00] || &img[h + 14..h + 22] != b"Efildr64" {
        return None;
    }
    let file_size = rd32(img, h + 4);
    let mem_size = rd32(img, h + 8);
    Some(ModuleHeader {
        off: h,
        file_size,
        mem_size,
        codec_hint: img[h + 12],
    })
}

#[derive(Debug)]
pub struct EfiEntry {
    pub desc: EfiDesc,
    pub codec: Codec,
    pub decoded: Vec<u8>,
    pub is_fv: bool,
    pub is_pe: bool,
}

#[derive(Debug)]
pub struct EfiVol {
    pub entry_index: usize,
    pub fv: Vec<u8>,
    pub dirty: bool,
}

pub struct EfiLdrImage {
    pub img: Vec<u8>,
    pub layout: EfiLdrLayout,
    pub entries: Vec<EfiEntry>,
    pub vols: Vec<EfiVol>,
    orig: Vec<u8>,
    orig_slots: Vec<(usize, usize, usize)>, // (desc_off, window_start, old_size)
    boot_off: usize,
}

impl EfiLdrImage {
    pub fn open(img: Vec<u8>) -> Result<EfiLdrImage, String> {
        let layout = scan_layout(&img).ok_or("no EFIL compatibility layer found")?;
        let base = layout.base;
        let mut entries = Vec::with_capacity(layout.descs.len());
        for desc in &layout.descs {
            let stored = &img[base + desc.src_offset..base + desc.src_offset + desc.stored_size];
            let (codec, decoded) = decode_stream(stored, desc)?;
            for e in desc.path.as_bytes() {
                if *e != 0 && (*e < 0x20 || *e > 0x7e) {
                    // paths are build-machine strings; non-printable is suspicious but not fatal
                }
            }
            let is_fv = is_fv(&decoded) && fv_header_ok(&decoded);
            let is_pe = decoded.len() >= 2 && &decoded[..2] == b"MZ";
            entries.push(EfiEntry { desc: desc.clone(), codec, decoded, is_fv, is_pe });
        }
        let mut vols = Vec::new();
        for (i, e) in entries.iter().enumerate() {
            if e.is_fv {
                let len = fv_length(&e.decoded);
                if len > e.decoded.len() {
                    return Err(format!("EFIL entry {i}: FV length {len:#x} exceeds decoded payload {:#x}", e.decoded.len()));
                }
                let mut fv = e.decoded.clone();
                fv.truncate(len);
                vols.push(EfiVol { entry_index: i, fv, dirty: false });
            }
        }
        let orig_slots = entries
            .iter()
            .map(|e| {
                (
                    e.desc.desc_off,
                    base + e.desc.src_offset,
                    e.desc.stored_size,
                )
            })
            .collect();
        let boot_off = img.len().saturating_sub(BOOT_BLOCK_LEN);
        Ok(EfiLdrImage {
            img: img.clone(),
            layout,
            entries,
            vols,
            orig: img,
            orig_slots,
            boot_off,
        })
    }

    pub fn base(&self) -> usize {
        self.layout.base
    }

    pub fn total(&self) -> usize {
        self.layout.total
    }

    pub fn boot_off(&self) -> usize {
        self.boot_off
    }

    pub fn boot_block_ok(&self) -> bool {
        let boot = &self.img[self.boot_off..];
        let non_erased = boot.iter().any(|&b| b != 0xff && b != 0x00);
        let no_overlap = self.layout.base + self.layout.total <= self.boot_off;
        non_erased && no_overlap
    }

    pub fn fv_count(&self) -> usize {
        self.vols.len()
    }

    pub fn is_dirty(&self) -> bool {
        self.vols.iter().any(|v| v.dirty)
    }

    pub fn find_all(&self, pred: impl Fn(&[u8]) -> bool) -> Vec<Found> {
        let mut out = Vec::new();
        for (i, v) in self.vols.iter().enumerate() {
            if let Ok((files, _)) = try_walk_fv(&v.fv) {
                for (off, sz) in files {
                    let f = &v.fv[off..off + sz];
                    if pred(f) {
                        out.push(Found { fv: i + 1, off, ffs: f.to_vec() });
                    }
                }
            }
        }
        out
    }

    pub fn remove_all(&mut self, pred: impl Fn(&[u8]) -> bool + Copy) -> usize {
        let mut n = 0;
        for v in &mut self.vols {
            let (fv, removed) = fv_remove_where(&v.fv, pred);
            if removed > 0 {
                v.fv = fv;
                v.dirty = true;
                n += removed;
            }
        }
        n
    }

    pub fn insert_where_it_fits(&mut self, n: usize, ffs: &[u8]) -> Result<Placed, String> {
        if !ffs_looks_complete(ffs) {
            return Err("not a complete FFS file (header/data checksum or size)".into());
        }
        let count = self.vols.len();
        if count == 0 {
            return Err("the EFIL image contains no embedded DXE volume".into());
        }
        if n == 0 {
            return Err("volume 0 (the outer FV) does not exist in an EFIL compatibility-layer image; use --nvme-fv 1..N".into());
        }
        if n > count {
            return Err(format!("volume {n} exceeds the {count} DXE volume(s) embedded in EFIL"));
        }
        let need = align(ffs.len(), 8);
        let order: Vec<usize> = (0..count).map(|k| (n - 1 + k) % count).collect();
        let mut why: Vec<String> = Vec::new();
        for vi in order {
            let (_, free) = fv_free_space(&self.vols[vi].fv)?;
            if free < need {
                why.push(format!("EFI volume {} has only {free:#x} bytes free", vi + 1));
                continue;
            }
            let (newfv, at) = fv_append_ffs(&self.vols[vi].fv, ffs)?;
            self.vols[vi].fv = newfv;
            self.vols[vi].dirty = true;
            let note = (vi + 1 != n).then(|| {
                format!(
                    "{} - the file needs {need:#x}; it went into EFI volume {} instead",
                    why.join("; "),
                    vi + 1
                )
            });
            return Ok(Placed { fv: vi + 1, at, note });
        }
        Err(format!("no EFI DXE volume has room for the {need:#x}-byte file: {}", why.join("; ")))
    }

    /// Recompress every dirty embedded FV into its original descriptor slot.
    /// The new stream must fit in the old slot; only the descriptor size field
    /// and bytes inside that slot may change.
    pub fn flush(&mut self) -> Result<(), String> {
        let base = self.layout.base;
        let mut modified_entries: Vec<usize> = Vec::new();
        for vi in 0..self.vols.len() {
            if !self.vols[vi].dirty {
                continue;
            }
            let eidx = self.vols[vi].entry_index;
            let codec = self.entries[eidx].codec;
            let old_size = self.entries[eidx].desc.stored_size;
            let src_offset = self.entries[eidx].desc.src_offset;
            let desc_off = self.entries[eidx].desc.desc_off;
            let fv = &self.vols[vi].fv;
            let stream = match codec {
                Codec::Lzma => lzma_compress_with(fv, 273, 152),
                Codec::Tiano => tiano::compress(fv),
                Codec::Raw => return Err(format!("EFIL entry {eidx} is uncompressed; cannot rebuild it")),
            };
            if stream.len() > old_size {
                return Err(format!(
                    "recompressed DXE volume {} is {:#x} bytes, exceeding its {old_size:#x}-byte EFIL slot by {:#x}",
                    vi + 1,
                    stream.len(),
                    stream.len() - old_size
                ));
            }
            let round = match codec {
                Codec::Lzma => lzma_decompress(&stream)?,
                Codec::Tiano => tiano::decompress(&stream)?,
                Codec::Raw => unreachable!(),
            };
            if round != *fv {
                return Err(format!("round-trip decode of DXE volume {} does not match the rebuilt FV", vi + 1));
            }
            let win_start = base + src_offset;
            let win_end = win_start + old_size;
            if win_end > self.img.len() || base + self.layout.total > self.img.len() {
                return Err("EFIL window exceeds the image".into());
            }
            self.img[win_start..win_start + stream.len()].copy_from_slice(&stream);
            self.img[win_start + stream.len()..win_end].fill(0xFF);
            self.img[desc_off + 8..desc_off + 12].copy_from_slice(&(stream.len() as u32).to_le_bytes());
            self.entries[eidx].desc.stored_size = stream.len();
            self.entries[eidx].decoded = fv.clone();
            modified_entries.push(eidx);
        }

        if !modified_entries.is_empty() {
            // Invariant: everything outside the modified descriptor slots and
            // their original stream windows must be byte-identical to the input.
            let allowed = |pos: usize| -> bool {
                modified_entries.iter().any(|&eidx| {
                    let (desc_off, win_start, old_size) = self.orig_slots[eidx];
                    (pos >= desc_off + 8 && pos < desc_off + 12)
                        || (pos >= win_start && pos < win_start + old_size)
                })
            };
            for i in 0..self.img.len() {
                if self.img[i] != self.orig[i] && !allowed(i) {
                    return Err(format!(
                        "internal error: EFIL modification touched byte {i:#x} outside the descriptor slot/window"
                    ));
                }
            }
            if self.img[self.boot_off..] != self.orig[self.boot_off..] {
                return Err("internal error: EFIL modification changed the boot block".into());
            }
            for v in &mut self.vols {
                v.dirty = false;
            }
        }
        Ok(())
    }
}

fn decode_stream(stored: &[u8], desc: &EfiDesc) -> Result<(Codec, Vec<u8>), String> {
    // Tiano: first u32 is the payload size excluding the 8-byte header.
    if stored.len() >= 8 && (rd32(stored, 0) as usize).checked_add(8) == Some(stored.len()) {
        let want = rd32(stored, 4) as usize;
        if let Ok(dec) = tiano::decompress(stored) {
            if dec.len() == want {
                return Ok((Codec::Tiano, dec));
            }
        }
    }
    // LZMA-alone: properties, 32-bit dictionary size, 64-bit unpacked size.
    if stored.len() >= 13 {
        let props = stored[0];
        let dict = rd32(stored, 1);
        let unpacked = rd64(stored, 5) as usize;
        if props <= 224 && (1 << 12..=1 << 26).contains(&dict) && unpacked <= 64 * 1024 * 1024 {
            if let Ok(dec) = lzma_decompress(stored) {
                if dec.len() == unpacked {
                    return Ok((Codec::Lzma, dec));
                }
            }
        }
    }
    // Raw uncompressed payload (EfiLdr PE entry, or an uncompressed FV).
    if stored.len() >= 2
        && (&stored[..2] == b"MZ" || (stored.len() >= 0x48 && is_fv(stored) && fv_header_ok(stored)))
    {
        return Ok((Codec::Raw, stored.to_vec()));
    }
    Err(format!(
        "EFIL entry {}: cannot decode {} bytes at EFIL+{:#x} (path {:?})",
        desc.index, desc.stored_size, desc.src_offset, desc.path
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_env_image() {
        let Ok(path) = std::env::var("EFIL_PROBE") else {
            return;
        };
        let data = std::fs::read(&path).unwrap();
        let img = if data.starts_with(&HDR_MAGIC) {
            data[HDR_IMAGE_OFF..].to_vec()
        } else {
            data
        };
        let e = EfiLdrImage::open(img).unwrap();
        eprintln!(
            "EFIL @{:#x} total {:#x} module {:?}",
            e.base(),
            e.total(),
            e.layout.module
        );
        for entry in &e.entries {
            eprintln!(
                "  entry {} {} {:#x} {:#x} fv={} pe={} path={}",
                entry.desc.index,
                entry.codec.name(),
                entry.desc.src_offset,
                entry.desc.stored_size,
                entry.is_fv,
                entry.is_pe,
                entry.desc.path
            );
        }
        for (i, v) in e.vols.iter().enumerate() {
            let (files, end) = try_walk_fv(&v.fv).unwrap();
            eprintln!(
                "  vol {} fvlen {:#x} files {} free {:#x}",
                i + 1,
                v.fv.len(),
                files.len(),
                v.fv.len() - end
            );
        }
        eprintln!("boot off {:#x} ok {}", e.boot_off(), e.boot_block_ok());
    }
}
