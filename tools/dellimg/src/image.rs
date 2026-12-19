//! The image model: where the BIOS image sits inside the input (official
//! package, payload `.hdr`, raw 16 MB `.bin`), the compressed DXE volumes,
//! the microcode / FIT edits, and the facts the CLI needs to report repeated
//! operations.

use std::fs;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

use crate::efildr::{scan_layout, EfiLdrImage};
use crate::fw::*;

pub struct HdrWrap {
    pub header: Vec<u8>,
    pub trailer: Vec<u8>,
}

pub struct Loaded {
    pub img: Vec<u8>,
    pub source: String,
    pub wrap: Option<HdrWrap>,
}

/// Read the BIOS image out of a Dell Update Package for Windows (`.exe`) or
/// Linux (`.BIN`), a payload `.hdr`, or a raw 4/8/16 MB `.bin` — detected by
/// content, never by file name.
pub fn load_input(path: &Path) -> Loaded {
    try_load_input(path).unwrap_or_else(|e| die(e))
}

pub fn try_load_input(path: &Path) -> Result<Loaded, String> {
    let data = fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let shown = path.display().to_string();
    if data.len() == IMAGE_SIZE {
        return Ok(Loaded { img: data, source: "raw 16 MB image".into(), wrap: None });
    }
    if data.len() == 0x80_0000 {
        return Ok(Loaded { img: data, source: "raw 8 MB image".into(), wrap: None });
    }
    if data.len() == 0x40_0000 {
        return Ok(Loaded { img: data, source: "raw 4 MB image".into(), wrap: None });
    }
    // A Dell Update Package for Windows is a PE carrying a zip overlay; the
    // zip reader locates the archive wherever it sits in the file.
    if let Ok(archive) = zip::ZipArchive::new(Cursor::new(&data)) {
        return from_package(archive, &shown);
    }
    // The Linux variant is a shell script with a tar.gz appended.
    if data.starts_with(b"#!") {
        if let Some(loaded) = from_linux_dup(&data, &shown) {
            return Ok(loaded);
        }
    }
    let (img, off, wrap) = parse_image_bytes(&data, &shown)?;
    Ok(Loaded { img, source: format!("{shown} ({} bytes), image at {off:#x}", data.len()), wrap })
}

/// Does `data` carry a BIOS image (raw image, package or `.hdr`) rather than
/// being a single driver file?
pub fn is_image_container(data: &[u8]) -> bool {
    data.len() == IMAGE_SIZE
        || data.len() == 0x80_0000
        || data.len() == 0x40_0000
        || data.starts_with(&HDR_MAGIC)
        || data.starts_with(b"#!")
        || zip::ZipArchive::new(Cursor::new(data)).is_ok()
}

/// Dell Update Package for Linux: a shell script whose last line before the
/// data is this marker, followed by a gzip-compressed tar with `payload/*.hdr`.
const LINUX_DUP_MARKER: &[u8] = b"\n#####Startofarchive#####";

fn from_linux_dup(data: &[u8], shown: &str) -> Option<Loaded> {
    let mut at = find_bytes(data, LINUX_DUP_MARKER)? + 1;
    while let Some(next) = find_bytes(&data[at..], LINUX_DUP_MARKER) {
        at += next + 1;
    }
    let start = at - 1 + LINUX_DUP_MARKER.len();
    let start = if data[start..].starts_with(b"\r\n") {
        start + 2
    } else if data[start..].starts_with(b"\n") {
        start + 1
    } else {
        return None;
    };
    let mut tar = Vec::new();
    flate2::read::MultiGzDecoder::new(&data[start..]).read_to_end(&mut tar).ok()?;
    // tar: 512-byte headers (name, octal size), 512-byte-aligned bodies. The
    // end-of-archive marker is an all-zero header block — the first entry of
    // the older packages (BIOS 1.x-2.4) has an empty name and must not end it.
    let mut off = 0;
    let mut best: Option<(bool, String, Vec<u8>)> = None;
    while off + 512 <= tar.len() {
        let h = &tar[off..off + 512];
        if h.iter().all(|&b| b == 0) {
            break;
        }
        let name_len = h[..100].iter().position(|&b| b == 0).unwrap_or(100);
        let name = String::from_utf8_lossy(&h[..name_len]).to_string();
        let size = std::str::from_utf8(&h[124..136])
            .ok()
            .map(|s| s.trim_matches(|c| c == '\0' || c == ' '))
            .and_then(|s| usize::from_str_radix(s, 8).ok())?;
        let body = off.checked_add(512)?;
        let Some(end) = body.checked_add(size).filter(|&e| e <= tar.len()) else { break };
        let lower = name.to_lowercase();
        if lower.ends_with(".hdr") {
            // payload/*.hdr preferred, then the largest
            let is_payload = lower.contains("payload");
            let better = match &best {
                None => true,
                Some((p, _, b)) => (is_payload && !*p) || (is_payload == *p && end - body > b.len()),
            };
            if better {
                best = Some((is_payload, name, tar[body..end].to_vec()));
            }
        }
        off = body + size.div_ceil(512) * 512;
    }
    let (_, name, hdr) = best?;
    let (img, off, wrap) = parse_image_bytes(&hdr, &format!("{shown}!{name}")).ok()?;
    Some(Loaded {
        img,
        source: format!("Dell Update Package for Linux -> {name} ({} bytes), image at {off:#x}", hdr.len()),
        wrap,
    })
}

fn from_package(mut archive: zip::ZipArchive<Cursor<&Vec<u8>>>, shown: &str) -> Result<Loaded, String> {
    // payload/*.hdr preferred, then the largest .hdr
    let mut cands: Vec<(bool, u64, String)> = Vec::new();
    for i in 0..archive.len() {
        let Ok(e) = archive.by_index(i) else { continue };
        let name = e.name().to_owned();
        let lower = name.to_lowercase();
        if lower.ends_with(".hdr") {
            cands.push((lower.contains("payload"), e.size(), name));
        }
    }
    cands.sort_by_key(|x| std::cmp::Reverse((x.0, x.1)));
    let Some((_, _, name)) = cands.into_iter().next() else {
        return Err(format!("{shown}: a zip archive without any payload .hdr - not a Dell BIOS package"));
    };
    let mut hdr = Vec::new();
    archive.by_name(&name).unwrap().read_to_end(&mut hdr).unwrap();
    let (img, off, wrap) = parse_image_bytes(&hdr, &format!("{shown}!{name}"))?;
    Ok(Loaded {
        img,
        source: format!("Dell Update Package -> {name} ({} bytes), image at {off:#x}", hdr.len()),
        wrap,
    })
}

/// Split a `$RBU` `.hdr` into its 0x54-byte header, the 4/8/16 MB image and the
/// trailer (0x108 bytes on 13G/12G, 8 bytes on 11G).
fn parse_hdr(buf: &[u8], what: &str) -> Result<(Vec<u8>, usize, Option<HdrWrap>), String> {
    if buf.len() < HDR_IMAGE_OFF {
        return Err(format!("{what}: truncated $RBU header"));
    }
    let mut chosen: Option<usize> = None; // end offset of the image
    for (size, trailer) in [(IMAGE_SIZE, 0x108usize), (0x80_0000, 0x108), (0x40_0000, 8)] {
        if buf.len() == HDR_IMAGE_OFF + size + trailer {
            chosen = Some(HDR_IMAGE_OFF + size);
            break;
        }
    }
    if chosen.is_none() {
        for size in [IMAGE_SIZE, 0x80_0000, 0x40_0000] {
            if buf.len() < HDR_IMAGE_OFF + size {
                continue;
            }
            let trailer = buf.len() - (HDR_IMAGE_OFF + size);
            if trailer > 0x1000 {
                continue;
            }
            let img = &buf[HDR_IMAGE_OFF..HDR_IMAGE_OFF + size];
            let plausible = scan_layout(img).is_some()
                || (size == IMAGE_SIZE && Image::open(img.to_vec()).is_ok())
                || (size == 0x40_0000 && trailer == 8);
            if plausible {
                chosen = Some(HDR_IMAGE_OFF + size);
                break;
            }
        }
    }
    let end = chosen.ok_or_else(|| {
        format!("{what}: unrecognized $RBU .hdr ({} bytes) - expected a 4, 8 or 16 MB BIOS image plus trailer", buf.len())
    })?;
    let img = buf[HDR_IMAGE_OFF..end].to_vec();
    let wrap = Some(HdrWrap {
        header: buf[..HDR_IMAGE_OFF].to_vec(),
        trailer: buf[end..].to_vec(),
    });
    Ok((img, HDR_IMAGE_OFF, wrap))
}

/// Locate a BIOS image inside a buffer: raw 4/8/16 MB, a `$RBU` `.hdr`, or a
/// header-less carrier whose `base + 0x310000` is a checksummed 13G FV.
fn parse_image_bytes(buf: &[u8], what: &str) -> Result<(Vec<u8>, usize, Option<HdrWrap>), String> {
    if buf.starts_with(&HDR_MAGIC) {
        return parse_hdr(buf, what);
    }
    if buf.len() == IMAGE_SIZE || buf.len() == 0x80_0000 || buf.len() == 0x40_0000 {
        return Ok((buf.to_vec(), 0, None));
    }
    let base = buf.len().checked_sub(IMAGE_SIZE).ok_or_else(|| {
        format!("{what}: {} bytes cannot hold a 4, 8 or 16 MB BIOS image (want a Dell package, .hdr or .bin)", buf.len())
    })?;
    let base = base.min(0x1_0000);
    let fv_ok = |b: usize| {
        let fv = &buf[b + OUTER_FV_OFF..];
        is_fv(fv) && fv_header_ok(fv)
    };
    if buf.starts_with(&HDR_MAGIC) && buf.len() >= HDR_IMAGE_OFF + IMAGE_SIZE && fv_ok(HDR_IMAGE_OFF) {
        return Ok((buf[HDR_IMAGE_OFF..HDR_IMAGE_OFF + IMAGE_SIZE].to_vec(), HDR_IMAGE_OFF, None));
    }
    let cands: Vec<usize> = (0..=base).filter(|&b| fv_ok(b)).collect();
    match cands.as_slice() {
        [] => Err(format!("{what}: no BIOS image found (no $RBU .hdr and no firmware volume at image offset 0x310000)")),
        [b] => Ok((buf[*b..*b + IMAGE_SIZE].to_vec(), *b, None)),
        many => Err(format!("{what}: ambiguous image start, candidates {many:?}")),
    }
}

/// A file found in the image: `fv` is the 1-based compressed-volume number,
/// 0 for a file stored directly in the outer FV.
#[derive(Clone, Debug)]
pub struct Found {
    pub fv: usize,
    pub off: usize,
    pub ffs: Vec<u8>,
}

impl Found {
    pub fn where_(&self) -> String {
        format!("{} @ {:#x}", vol_name(self.fv), self.off)
    }
}

/// Where an inserted file landed: `fv` as in [`Found`] (0 = the outer FV
/// itself), `at` the file's offset inside that volume, and `note` set when
/// the file did not go into the volume that was asked for.
#[derive(Debug)]
pub struct Placed {
    pub fv: usize,
    pub at: usize,
    pub note: Option<String>,
}

pub struct Image {
    pub img: Vec<u8>,
    pub outer_off: usize,
    outer: Vec<u8>,             // outer FV as currently assembled
    files: Vec<(usize, usize)>, // its files, outer-relative
    dropped: Vec<usize>,        // plain (non-container) files removed by a transform
    outer_dirty: bool,          // a plain outer file was removed or added
    pub containers: Vec<Container>,
}

/// Does the FV at `off` hold at least one compressed volume? Returns its length.
fn fv_with_containers(img: &[u8], off: usize) -> Option<usize> {
    let fv = img.get(off..)?;
    if !is_fv(fv) || !fv_header_ok(fv) {
        return None;
    }
    let len = fv_length(fv);
    if len < 0x48 || off + len > img.len() {
        return None;
    }
    let (files, _) = try_walk_fv(&img[off..off + len]).ok()?;
    files.iter().any(|(o, s)| is_lzma_container(&img[off + o..off + o + s])).then_some(len)
}

/// The FV holding the compressed DXE volumes: the canonical 13G location
/// when it is valid, otherwise the first FV anywhere in the image that has one.
fn locate_outer_fv(img: &[u8]) -> Option<(usize, usize)> {
    if let Some(len) = fv_with_containers(img, OUTER_FV_OFF) {
        return Some((OUTER_FV_OFF, len));
    }
    let mut off = 0;
    while off + 0x48 <= img.len() {
        if is_fv(&img[off..]) {
            if let Some(len) = fv_with_containers(img, off) {
                return Some((off, len));
            }
        }
        off += 16;
    }
    None
}

impl Image {
    pub fn open(img: Vec<u8>) -> Result<Image, String> {
        let (outer_off, outer_len) = locate_outer_fv(&img).ok_or("no firmware volume with compressed DXE volumes found")?;
        let outer = img[outer_off..outer_off + outer_len].to_vec();
        let (files, _) = try_walk_fv(&outer)?;
        let mut containers = Vec::new();
        for (off, sz) in &files {
            let f = &outer[*off..*off + *sz];
            if is_lzma_container(f) {
                containers.push(container_open(f, *off).map_err(|e| format!("compressed volume at {:#x}: {e}", outer_off + off))?);
            }
        }
        if containers.is_empty() {
            return Err("the firmware volume holds no compressed DXE volume".into());
        }
        Ok(Image { img, outer_off, outer, files, dropped: Vec::new(), outer_dirty: false, containers })
    }

    pub fn fv_count(&self) -> usize {
        self.containers.len()
    }

    /// Files of the outer FV, compressed volumes included.
    pub fn file_count(&self) -> usize {
        self.files.len()
    }

    /// Is there anything not yet written back into the image?
    pub fn is_dirty(&self) -> bool {
        self.outer_dirty || self.containers.iter().any(|c| c.dirty)
    }

    /// Compressed volume number `n` (1-based, by position in the outer FV).
    pub fn fv(&self, n: usize) -> Result<&Container, String> {
        let i = n.checked_sub(1).filter(|&i| i < self.containers.len()).ok_or_else(|| {
            format!("volume {n} exceeds the {} compressed volume(s) in this image", self.containers.len())
        })?;
        Ok(&self.containers[i])
    }

    fn fv_mut(&mut self, n: usize) -> Result<&mut Container, String> {
        let i = n.checked_sub(1).filter(|&i| i < self.containers.len()).ok_or_else(|| {
            format!("volume {n} exceeds the {} compressed volume(s) in this image", self.containers.len())
        })?;
        Ok(&mut self.containers[i])
    }

    /// Files stored directly (uncompressed) in the outer FV, as they stand
    /// after the transforms so far: (outer-relative offset, bytes).
    pub fn outer_plain_files(&self) -> Vec<(usize, Vec<u8>)> {
        let is_container = |off: usize| self.containers.iter().any(|c| c.off == off);
        self.files
            .iter()
            .filter(|(off, _)| !is_container(*off) && !self.dropped.contains(off))
            .map(|(off, sz)| (*off, self.outer[*off..*off + *sz].to_vec()))
            .collect()
    }

    /// Files anywhere in the image (compressed volumes, then the outer FV)
    /// whose FFS bytes satisfy `pred`.
    pub fn find_all(&self, pred: impl Fn(&[u8]) -> bool) -> Vec<Found> {
        let mut out = Vec::new();
        for (i, c) in self.containers.iter().enumerate() {
            out.extend(c.find(&pred).into_iter().map(|(off, ffs)| Found { fv: i + 1, off, ffs }));
        }
        out.extend(self.outer_plain_files().into_iter().filter(|(_, ffs)| pred(ffs)).map(|(off, ffs)| Found { fv: 0, off, ffs }));
        out
    }

    /// Delete every matching file from every volume; returns how many.
    pub fn remove_all(&mut self, pred: impl Fn(&[u8]) -> bool + Copy) -> usize {
        let mut n = 0;
        for c in self.containers.iter_mut() {
            n += c.remove_where(pred);
        }
        let hits: Vec<usize> = self.outer_plain_files().into_iter().filter(|(_, ffs)| pred(ffs)).map(|f| f.0).collect();
        n += hits.len();
        if !hits.is_empty() {
            self.dropped.extend(hits);
            self.outer_dirty = true;
        }
        n
    }

    /// The outer FV as currently assembled, file by file: the containers in
    /// their current state and the plain files not removed so far.
    fn outer_parts(&self) -> Vec<Vec<u8>> {
        let mut ci = 0;
        let mut parts = Vec::with_capacity(self.files.len());
        for (off, sz) in &self.files {
            if ci < self.containers.len() && *off == self.containers[ci].off {
                parts.push(self.containers[ci].file.clone());
                ci += 1;
            } else if !self.dropped.contains(off) {
                parts.push(self.outer[*off..*off + *sz].to_vec());
            }
        }
        parts
    }

    /// Write the outer FV back from its parts (8-aligned, FF-padded to its
    /// original length) and index the result again.
    fn outer_set(&mut self, parts: &[Vec<u8>]) -> Result<(), String> {
        let len = self.outer.len();
        let mut out = self.outer[..fv_start(&self.outer)].to_vec();
        for p in parts {
            out.extend_from_slice(p);
            out.resize(align(out.len(), 8), 0xFF);
        }
        if out.len() > len {
            return Err(format!("outer FV overflow: {:#x} > {len:#x} bytes", out.len()));
        }
        out.resize(len, 0xFF);
        let (files, _) = try_walk_fv(&out)?;
        self.outer = out;
        self.files = files;
        let mut ci = 0;
        for (off, sz) in &self.files {
            if ci < self.containers.len() && is_lzma_container(&self.outer[*off..*off + *sz]) {
                self.containers[ci].off = *off;
                ci += 1;
            }
        }
        if ci != self.containers.len() {
            return Err("the outer FV lost a compressed volume while being rebuilt".into());
        }
        self.dropped.clear();
        Ok(())
    }

    /// Bytes of free space at the end of the outer FV. Every stock 13G image
    /// leaves a few hundred KB there, all erased.
    pub fn outer_free(&self) -> usize {
        let used = fv_start(&self.outer) + self.outer_parts().iter().map(|p| align(p.len(), 8)).sum::<usize>();
        self.outer.len().saturating_sub(used)
    }

    /// Insert `ffs` into the outer FV itself (uncompressed), after the last
    /// DXE driver stored there — or after its last file when it has none.
    /// Returns the outer-FV-relative offset of the new file.
    pub fn insert_into_outer(&mut self, ffs: &[u8]) -> Result<usize, String> {
        let mut parts = self.outer_parts();
        let at = parts
            .iter()
            .rposition(|p| ffs_type(p) == FFS_TYPE_DRIVER)
            .or_else(|| parts.iter().rposition(|p| ffs_type(p) != FFS_TYPE_FFS_PAD))
            .map_or(0, |i| i + 1);
        let mut off = fv_start(&self.outer);
        for p in &parts[..at] {
            off += align(p.len(), 8);
        }
        parts.insert(at, ffs.to_vec());
        self.outer_set(&parts)?;
        self.outer_dirty = true;
        Ok(off)
    }

    /// Recompress the volumes changed by the transforms so far. Their
    /// compressed sizes settle here, so anything placed after them in the
    /// outer FV is reported at its final offset.
    fn recompress(&mut self) {
        for c in self.containers.iter_mut().filter(|c| c.dirty) {
            c.rebuild();
            c.dirty = false;
        }
    }

    /// `--brand`: same-length UTF-16 replacement over the raw image. The
    /// compressed volumes hold no plain-text "PowerEdge", so this reaches
    /// exactly the uncompressed DpiPlatformIdPei model table behind the
    /// microcode — the POST banner's data source; the PK certificate stores
    /// ASCII and is untouched.
    pub fn brand(&mut self, from: &str, to: &str) -> usize {
        assert_eq!(from.len(), to.len());
        let f: Vec<u8> = from.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let t: Vec<u8> = to.encode_utf16().flat_map(u16::to_le_bytes).collect();
        crate::fw::replace_all(&mut self.img, &f, &t)
    }

    /// Insert `ffs` into volume `n` — a compressed DXE volume (1-based) or 0
    /// for the outer FV itself. When that one has no room for the file, use
    /// the next one that has and say so: some BIOS versions ship a second
    /// volume with only a few hundred free bytes, and the M630 2.1.5 / 2.18.1
    /// have no compressed volume left once the NvmExpressDxe is in.
    pub fn insert_where_it_fits(&mut self, n: usize, ffs: &[u8]) -> Result<Placed, String> {
        let count = self.containers.len();
        if n > count {
            return Err(format!("volume {n} exceeds the {} compressed volume(s) in this image (0 = the outer FV)", count));
        }
        let need = align(ffs.len(), 8);
        let order: Vec<usize> = if n == 0 {
            (0..=count).collect()
        } else {
            (0..count).map(|k| (n - 1 + k) % count + 1).chain(std::iter::once(0)).collect()
        };
        let mut why: Vec<String> = Vec::new();
        for fv in order {
            let room = if fv == 0 { self.outer_free() } else { self.fv(fv)?.free() };
            if room < need {
                why.push(format!("{} has only {room:#x} bytes free", vol_name(fv)));
                continue;
            }
            let placed = if fv == 0 {
                self.recompress();
                self.insert_into_outer(ffs)
            } else {
                self.fv_mut(fv)?.insert_after_last_driver(ffs)
            };
            match placed {
                Ok(at) => {
                    let note = (!why.is_empty()).then(|| {
                        format!("{} - the file needs {need:#x}; it went into {} instead", why.join("; "), vol_name(fv))
                    });
                    return Ok(Placed { fv, at, note });
                }
                Err(e) => why.push(e),
            }
        }
        Err(format!("no volume has room for the {need:#x}-byte file: {}", why.join("; ")))
    }

    /// Recompress the changed volumes and write the outer FV back into the image.
    pub fn flush(&mut self) -> Result<(), String> {
        self.recompress();
        let parts = self.outer_parts();
        self.outer_set(&parts)?;
        let len = self.outer.len();
        self.img[self.outer_off..self.outer_off + len].copy_from_slice(&self.outer);
        self.outer_dirty = false;
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Layout selection: 13G outer-FV images vs 12G/11G EFIL compatibility images
// ---------------------------------------------------------------------------

pub enum AnyImage {
    Gen13(Image),
    EfiLdr(EfiLdrImage),
}

impl AnyImage {
    pub fn open(img: Vec<u8>) -> Result<AnyImage, String> {
        if scan_layout(&img).is_some() {
            return EfiLdrImage::open(img).map(AnyImage::EfiLdr);
        }
        if img.len() == IMAGE_SIZE {
            return Image::open(img).map(AnyImage::Gen13);
        }
        if img.len() == 0x80_0000 || img.len() == 0x40_0000 {
            return Err(format!(
                "{} bytes: no EFIL/UEFI compatibility layer found (legacy BIOS image, no DXE volume to modify)",
                img.len()
            ));
        }
        Err(format!(
            "{} bytes: not a 13G 16 MB image and no EFIL compatibility layer found",
            img.len()
        ))
    }

    pub fn is_efildr(&self) -> bool {
        matches!(self, AnyImage::EfiLdr(_))
    }

    pub fn img(&self) -> &Vec<u8> {
        match self {
            AnyImage::Gen13(im) => &im.img,
            AnyImage::EfiLdr(im) => &im.img,
        }
    }

    pub fn find_all(&self, pred: impl Fn(&[u8]) -> bool) -> Vec<Found> {
        match self {
            AnyImage::Gen13(im) => im.find_all(pred),
            AnyImage::EfiLdr(im) => im.find_all(pred),
        }
    }

    pub fn remove_all(&mut self, pred: impl Fn(&[u8]) -> bool + Copy) -> usize {
        match self {
            AnyImage::Gen13(im) => im.remove_all(pred),
            AnyImage::EfiLdr(im) => im.remove_all(pred),
        }
    }

    pub fn insert_where_it_fits(&mut self, n: usize, ffs: &[u8]) -> Result<Placed, String> {
        match self {
            AnyImage::Gen13(im) => im.insert_where_it_fits(n, ffs),
            AnyImage::EfiLdr(im) => im.insert_where_it_fits(n, ffs),
        }
    }

    pub fn is_dirty(&self) -> bool {
        match self {
            AnyImage::Gen13(im) => im.is_dirty(),
            AnyImage::EfiLdr(im) => im.is_dirty(),
        }
    }

    pub fn flush(&mut self) -> Result<(), String> {
        match self {
            AnyImage::Gen13(im) => im.flush(),
            AnyImage::EfiLdr(im) => im.flush(),
        }
    }
}

// ---------------------------------------------------------------------------
// NvmExpressDxe variants
// ---------------------------------------------------------------------------

/// The driver files selectable through `--nvme` (and the means to recognise
/// which of them an image already carries).
pub struct NvmeSet {
    pub variants: Vec<(&'static str, Vec<u8>)>,
}

impl NvmeSet {
    pub fn load(dir: PathBuf) -> Result<NvmeSet, String> {
        let mut variants = Vec::new();
        for (key, fname) in NVME_VARIANTS {
            let p = dir.join(fname);
            match fs::read(&p) {
                Ok(b) if b.len() >= 24 && b[..16] == NVME_GUID => variants.push((*key, b)),
                Ok(_) => return Err(format!("{} is not an NvmExpressDxe FFS file", p.display())),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(format!("cannot read {}: {e}", p.display())),
            }
        }
        if variants.is_empty() {
            return Err(format!("no NvmExpressDxe*.ffs files in {}", dir.display()));
        }
        Ok(NvmeSet { variants })
    }

    pub fn variant(&self, key: &str) -> Result<&[u8], String> {
        self.variants
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, b)| b.as_slice())
            .ok_or_else(|| format!("unknown --nvme variant {key:?} (want {})", self.variants.iter().map(|(k, _)| *k).collect::<Vec<_>>().join("|")))
    }

    /// Which variant an existing NvmExpressDxe file is, if any.
    pub fn identify(&self, ffs: &[u8]) -> Option<&'static str> {
        self.variants.iter().find(|(_, b)| b.as_slice() == ffs).map(|(k, _)| *k)
    }
}

// ---------------------------------------------------------------------------
// Microcode + FIT edit
// ---------------------------------------------------------------------------

pub enum FitOutcome {
    /// The Haswell-EP family patches found and erased (one record per patch,
    /// ascending flash order), with the FIT they were dropped from.
    Erased { patches: Vec<ErasedPatch>, fit_off: usize },
    /// Nothing to do: the image never carried the patches, or a previous run
    /// erased them.
    AlreadyAbsent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ErasedPatch {
    pub cpuid: u32,
    pub rev: u32,
    pub off: usize,
    pub size: usize,
    /// The FIT entry index (in the original table) that pointed here.
    pub entry: usize,
}

/// Erase every Haswell-EP family microcode patch (306F2 production plus the
/// 306F3/306F4 ES/QS steppings — the same CPUID gate the driver and
/// freecableguy/v3x4 accept) and drop their FIT entries. A matching patch
/// left in flash loads on that stepping and blocks the OC mailbox, so all
/// three have to go. Never touches anything when none are present (a
/// repeated `--fit-patch`).
pub fn fit_patch(img: &mut [u8]) -> Result<FitOutcome, String> {
    let patches: Vec<_> = list_microcodes(img)
        .into_iter()
        .filter(|m| crate::fw::HASWELL_EP_CPUIDS.contains(&m.cpuid))
        .collect();
    if patches.is_empty() {
        return Ok(FitOutcome::AlreadyAbsent);
    }
    let fit_off = find_fit(img).ok_or("Haswell-EP microcode present but no FIT table found")?;
    let n = img[fit_off + 8] as usize;
    let mut table = img[fit_off..fit_off + 16 * n].to_vec();
    // drop every FIT entry that targets a family patch; bottom-up so the
    // earlier indices survive the drains
    let mut removed: Vec<ErasedPatch> = Vec::new();
    for i in (1..n).rev() {
        let e = i * 16;
        let target = fit_target(rd64(&table, e));
        if let Some(p) = patches.iter().find(|p| p.off == target) {
            removed.push(ErasedPatch { cpuid: p.cpuid, rev: p.rev, off: p.off, size: p.size, entry: i });
            table.drain(e..e + 16);
        }
    }
    if removed.len() != patches.len() {
        return Err("Haswell-EP microcode present but some patches have no FIT entry pointing at them".into());
    }
    removed.reverse(); // report in original (ascending) entry order
    table[8] = (n - removed.len()) as u8;
    table[15] = 0; // header checksum byte (offset 15); balances the whole table
    let sum: u64 = table.iter().map(|b| *b as u64).sum();
    table[15] = (0u64.wrapping_sub(sum) & 0xFF) as u8;
    let tlen = table.len();
    img[fit_off..fit_off + tlen].copy_from_slice(&table);
    img[fit_off + tlen..fit_off + tlen + 16 * removed.len()].fill(0); // the vacated entry slots
    let check: u64 = img[fit_off..fit_off + 16 * n].iter().map(|b| *b as u64).sum();
    assert_eq!(check & 0xFF, 0, "FIT checksum");
    let mut out = Vec::new();
    for p in &patches {
        img[p.off..p.off + p.size].fill(0xFF);
        out.push(*removed.iter().find(|r| r.off == p.off).unwrap());
    }
    out.sort_by_key(|p| p.off);
    Ok(FitOutcome::Erased { patches: out, fit_off })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fw::test_data::*;
    use std::io::Write;

    const PE: [u8; 6] = [0x4D, 0x5A, 0x90, 0x00, 0x03, 0x00];

    fn guid(b: u8) -> [u8; 16] {
        let mut g = [0x22u8; 16];
        g[0] = b;
        g
    }

    fn driver(g: [u8; 16], name: &str) -> Vec<u8> {
        ffs_file(g, FFS_TYPE_DRIVER, name, &PE)
    }

    /// An image whose outer FV (at offset 0) holds two compressed volumes
    /// with `room1` / `room2` bytes of free space, then the `plain` files.
    fn image(room1: usize, room2: usize, plain: &[Vec<u8>]) -> (Vec<u8>, Image) {
        let a = driver(guid(1), "A");
        let vol1 = fv(0x48 + align(a.len(), 8) + room1, &[&a]);
        let vol2 = fv(0x48 + room2, &[]);
        let (c1, c2) = (container(&vol1), container(&vol2));
        let mut parts: Vec<&[u8]> = vec![&c1, &c2];
        parts.extend(plain.iter().map(Vec::as_slice));
        let mut img = fv(0x2000 + plain.len() * 0x100, &parts);
        img.resize(img.len() + 0x100, 0xFF); // something after the FV, as in a real image
        let im = Image::open(img.clone()).unwrap();
        (img, im)
    }

    fn gzip(data: &[u8]) -> Vec<u8> {
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        e.write_all(data).unwrap();
        e.finish().unwrap()
    }

    fn tar_of(entries: &[(String, Vec<u8>)]) -> Vec<u8> {
        let mut out = Vec::new();
        for (name, body) in entries {
            let mut h = vec![0u8; 512];
            h[..name.len()].copy_from_slice(name.as_bytes());
            h[124..136].copy_from_slice(format!("{:011o}\0", body.len()).as_bytes());
            h[156] = if body.is_empty() { b'5' } else { b'0' };
            let sum: u64 = h.iter().map(|&b| if b == 0 { 32 } else { b as u64 }).sum();
            h[148..150].copy_from_slice(&(sum as u16).to_be_bytes());
            out.extend(h);
            out.extend(body);
            out.resize(align(out.len(), 512), 0);
        }
        out.extend([0u8; 1024]);
        out
    }

    #[test]
    fn brand_patches_the_plain_text_model_table_only() {
        // like DpiPlatformIdPei: UTF-16 model strings stored raw, outside the
        // compressed volumes; the volumes and an ASCII certificate stay stock
        let a = driver(guid(1), "A");
        let vol1 = fv(0x48 + align(a.len(), 8) + 0x40, &[&a]);
        let (c1, c2) = (container(&vol1), container(&fv(0x48, &[])));
        let mut img = fv(0x2000, &[&c1, &c2]);
        img.resize(img.len() + 0x100, 0xFF);
        let pei: Vec<u8> = "PowerEdge R730\0\0PowerEdge R630"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        img.extend_from_slice(&pei);
        img.extend_from_slice(b"Dell UEFI PK PowerEdge"); // ASCII certificate
        let mut im = Image::open(img.clone()).unwrap();
        let n = im.brand("PowerEdge", "TurboEdge");
        assert_eq!(n, 2); // both UTF-16 model strings, never the ASCII one
        let plain: Vec<u8> = "TurboEdge R730\0\0TurboEdge R630"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert!(im.img.windows(plain.len()).any(|w| w == plain));
        assert!(im.img.windows(9).any(|w| w == b"PowerEdge")); // PK certificate untouched
        // a second run has nothing left to do
        let mut again = Image::open(im.img).unwrap();
        assert_eq!(again.brand("PowerEdge", "TurboEdge"), 0);
    }

    #[test]
    fn an_untouched_image_is_written_back_byte_for_byte() {
        let (img, mut im) = image(0x40, 0x80, &[driver(guid(3), "Plain")]);
        assert_eq!((im.fv_count(), im.file_count(), im.outer_plain_files().len()), (2, 3, 1));
        im.flush().unwrap();
        assert_eq!(im.img, img);
        assert!(!im.is_dirty());
    }

    #[test]
    fn files_go_where_they_fit_and_say_so() {
        let (_, mut im) = image(0x20, 0x48, &[driver(guid(3), "Plain")]);
        let (x, y) = (driver(guid(0xA1), "X"), driver(guid(0xA2), "Y"));
        assert_eq!(im.fv(1).unwrap().free(), 0x20);
        // FV1 has no room: the first file goes into FV2, and the note says why
        let p = im.insert_where_it_fits(1, &x).unwrap();
        assert_eq!((p.fv, p.note.is_some()), (2, true));
        // FV2 is full now: the outer FV takes the second one, after its last driver
        let p = im.insert_where_it_fits(2, &y).unwrap();
        assert_eq!((p.fv, p.note.is_some()), (0, true));
        assert_eq!(im.find_all(|f| f == &y[..])[0].off, p.at);
        let plain = driver(guid(3), "Plain");
        let plain_end = im.outer_plain_files()[0].0 + plain.len();
        assert_eq!(p.at, align(plain_end, 8));
        // the written image parses to the same picture, at the same offsets
        im.flush().unwrap();
        let mut again = Image::open(im.img.clone()).unwrap();
        assert_eq!(again.find_all(|f| f == &x[..])[0].fv, 2);
        let found = &again.find_all(|f| f == &y[..])[0];
        assert_eq!((found.fv, found.off), (0, p.at));
        again.flush().unwrap();
        assert_eq!(again.img, im.img);
        // more than any volume can hold is an error naming them all
        let z = ffs_file(guid(0xA3), FFS_TYPE_DRIVER, "Z", &vec![0u8; 0x3000]);
        let err = again.insert_where_it_fits(1, &z).unwrap_err();
        assert!(err.starts_with("no volume has room") && err.contains("FV1") && err.contains("FV2") && err.contains("the outer FV"), "{err}");
        assert_eq!(again.img, im.img);
        // an unknown volume number is refused before anything is touched
        assert!(again.insert_where_it_fits(3, &x).is_err());
        assert_eq!(again.img, im.img);
    }

    #[test]
    fn a_plain_outer_file_is_found_and_removed_like_any_other() {
        let (_, mut im) = image(0x40, 0x40, &[driver(NVME_GUID, "NvmExpressDxe"), driver(guid(3), "Plain")]);
        assert_eq!(im.find_all(|f| f[..16] == NVME_GUID)[0].fv, 0);
        assert_eq!(im.remove_all(|f| f[..16] == NVME_GUID), 1);
        assert!(im.is_dirty());
        assert!(im.find_all(|f| f[..16] == NVME_GUID).is_empty());
        im.flush().unwrap();
        let mut again = Image::open(im.img.clone()).unwrap();
        assert_eq!(again.outer_plain_files().len(), 1);
        assert_eq!(again.remove_all(|f| f[..16] == NVME_GUID), 0);
        assert!(!again.is_dirty());
    }

    /// A Dell `.hdr` around a 16 MB image whose outer FV sits at the 13G place.
    fn hdr_and_image() -> (Vec<u8>, Vec<u8>) {
        let mut img = vec![0xFFu8; IMAGE_SIZE];
        let c = container(&fv(0x100, &[&driver(guid(1), "A")]));
        let outer = fv(0x800, &[&c]);
        img[OUTER_FV_OFF..OUTER_FV_OFF + outer.len()].copy_from_slice(&outer);
        let mut hdr = vec![0u8; HDR_IMAGE_OFF];
        hdr[..4].copy_from_slice(&HDR_MAGIC);
        hdr.extend_from_slice(&img);
        hdr.extend_from_slice(&[0u8; 264]);
        (hdr, img)
    }

    #[test]
    fn linux_dup_packages_of_both_generations_are_read() {
        let (hdr, img) = hdr_and_image();
        let dup_of = |tar: &[u8]| -> Vec<u8> {
            let mut dup = b"#!/bin/sh\n_DUP_ARCHIVE_MARKER=\"#####Startofarchive#####\"\n#####Startofpackage#####\n".to_vec();
            dup.extend_from_slice(&[0xFF, 0xFE, 0x3C, 0x00]); // UTF-16 package.xml
            dup.extend_from_slice(b"\n#####Startofarchive#####\r\n");
            dup.extend(gzip(tar));
            dup
        };
        let payload = || ("payload/Test-021900C.hdr".to_owned(), hdr.clone());
        // the first tar entry has no name in the BIOS 1.x-2.4 packages
        let older = dup_of(&tar_of(&[(String::new(), Vec::new()), payload()]));
        let loaded = from_linux_dup(&older, "x.BIN").unwrap();
        assert_eq!(loaded.img, img);
        assert!(loaded.source.contains("payload/Test-021900C.hdr"), "{}", loaded.source);
        // a named first entry, as the 2.19.0 packages have it
        let newer = dup_of(&tar_of(&[("/".to_owned(), Vec::new()), payload()]));
        assert_eq!(from_linux_dup(&newer, "x.BIN").unwrap().img, img);
        // no payload/ entry: the largest .hdr is the image
        let stray = dup_of(&tar_of(&[("other.hdr".to_owned(), hdr[..1000].to_vec()), ("big/test.hdr".to_owned(), hdr.clone())]));
        assert_eq!(from_linux_dup(&stray, "x.BIN").unwrap().img, img);
        // nothing that holds an image
        let empty = dup_of(&tar_of(&[("readme.txt".to_owned(), b"hi".to_vec())]));
        assert!(from_linux_dup(&empty, "x.BIN").is_none());
    }

    #[test]
    fn fit_patch_erases_once_and_reports_the_repeat() {
        let mut img = vec![0xFFu8; IMAGE_SIZE];
        // a 306F2 microcode at 0xD00000 and a FIT at 0xF9A000: header, the
        // microcode entry, one other entry (a FIT has at least three)
        let (uc, fit) = (0xD0_0000usize, 0xF9_A000usize);
        img[uc..uc + 0x8000].fill(0);
        img[uc..uc + 4].copy_from_slice(&1u32.to_le_bytes());
        img[uc + 4..uc + 8].copy_from_slice(&0x49u32.to_le_bytes());
        img[uc + 12..uc + 16].copy_from_slice(&0x306F2u32.to_le_bytes());
        img[uc + 20..uc + 24].copy_from_slice(&1u32.to_le_bytes());
        img[uc + 32..uc + 36].copy_from_slice(&0x8000u32.to_le_bytes());
        img[fit..fit + 48].fill(0);
        img[fit..fit + 8].copy_from_slice(b"_FIT_   ");
        img[fit + 8] = 3;
        img[fit + 12..fit + 15].copy_from_slice(&[0x00, 0x01, 0x80]);
        img[fit + 16..fit + 24].copy_from_slice(&((FLASH_BASE as u64) + uc as u64).to_le_bytes());
        img[fit + 16 + 14] = FIT_TYPE_MICROCODE;
        img[fit + 32 + 14] = 0x2B; // a "TPM policy" entry: anything but microcode
        let sum: u64 = img[fit..fit + 48].iter().map(|&b| b as u64).sum();
        img[fit + 15] = (0u64.wrapping_sub(sum) & 0xFF) as u8;
        assert!(fit_checksum_ok(&img));
        assert_eq!(find_fit(&img), Some(fit));
        assert_eq!(fit_entries(&img), vec![(1, FIT_TYPE_MICROCODE, uc), (2, 0x2B, fit_target(0))]);
        assert_eq!(list_microcodes(&img).len(), 1);

        match fit_patch(&mut img).unwrap() {
            FitOutcome::Erased { patches, .. } => {
                assert_eq!(patches.len(), 1);
                assert_eq!((patches[0].cpuid, patches[0].rev, patches[0].off, patches[0].entry), (0x306F2, 0x49, uc, 1));
            }
            FitOutcome::AlreadyAbsent => panic!("expected the microcode to be erased"),
        }
        assert!(img[uc..uc + 0x8000].iter().all(|&b| b == 0xFF));
        assert!(list_microcodes(&img).is_empty());
        assert_eq!(fit_entries(&img), vec![(1, 0x2B, fit_target(0))]);
        assert!(fit_checksum_ok(&img));
        assert_eq!(&img[fit..fit + 8], b"_FIT_   ");
        assert_eq!(img[fit + 8], 2);
        assert!(img[fit + 32..fit + 48].iter().all(|&b| b == 0));
        // a repeated --fit-patch has nothing to do and changes nothing
        let before = img.clone();
        assert!(matches!(fit_patch(&mut img).unwrap(), FitOutcome::AlreadyAbsent));
        assert_eq!(img, before);
    }

    /// The whole family goes: a 306F2 and a 306F4 patch (the ES/QS stepping)
    /// with their own FIT entries — and a 406F1 Broadwell patch that must
    /// stay (v4 CPUs boot stock for emergency recovery).
    #[test]
    fn fit_patch_erases_the_whole_haswell_ep_family_but_touches_broadwell() {
        let mut img = vec![0xFFu8; IMAGE_SIZE];
        let (uc2, uc4, ub, fit) = (0xD0_0000usize, 0xD4_0000usize, 0xD8_0000usize, 0xF9_A000usize);
        for (off, cpuid) in [(uc2, 0x306F2u32), (uc4, 0x306F4), (ub, 0x406F1)] {
            img[off..off + 0x8000].fill(0);
            img[off..off + 4].copy_from_slice(&1u32.to_le_bytes());
            img[off + 4..off + 8].copy_from_slice(&0x49u32.to_le_bytes());
            img[off + 12..off + 16].copy_from_slice(&cpuid.to_le_bytes());
            img[off + 20..off + 24].copy_from_slice(&1u32.to_le_bytes());
            img[off + 32..off + 36].copy_from_slice(&0x8000u32.to_le_bytes());
        }
        img[fit..fit + 64].fill(0);
        img[fit..fit + 8].copy_from_slice(b"_FIT_   ");
        img[fit + 8] = 4;
        img[fit + 12..fit + 15].copy_from_slice(&[0x00, 0x01, 0x80]);
        for (i, off) in [uc2, uc4, ub].into_iter().enumerate() {
            let e = 16 * (i + 1);
            img[fit + e..fit + e + 8].copy_from_slice(&((FLASH_BASE as u64) + off as u64).to_le_bytes());
            img[fit + e + 14] = FIT_TYPE_MICROCODE;
        }
        let sum: u64 = img[fit..fit + 64].iter().map(|&b| b as u64).sum();
        img[fit + 15] = (0u64.wrapping_sub(sum) & 0xFF) as u8;

        match fit_patch(&mut img).unwrap() {
            FitOutcome::Erased { patches, .. } => {
                assert_eq!(patches.iter().map(|p| p.cpuid).collect::<Vec<_>>(), vec![0x306F2, 0x306F4]);
                assert_eq!(patches.iter().map(|p| p.entry).collect::<Vec<_>>(), vec![1, 2]);
            }
            FitOutcome::AlreadyAbsent => panic!("expected both family patches to be erased"),
        }
        assert!(img[uc2..uc2 + 0x8000].iter().all(|&b| b == 0xFF));
        assert!(img[uc4..uc4 + 0x8000].iter().all(|&b| b == 0xFF));
        // the Broadwell patch survives untouched
        assert!(img[ub..ub + 0x8000].iter().any(|&b| b == 0x49));
        // its FIT entry stays; both family entries are gone
        let entries = fit_entries(&img);
        assert_eq!(entries, vec![(1, FIT_TYPE_MICROCODE, ub)]);
        assert!(fit_checksum_ok(&img));
        let before = img.clone();
        assert!(matches!(fit_patch(&mut img).unwrap(), FitOutcome::AlreadyAbsent));
        assert_eq!(img, before);
    }
}

