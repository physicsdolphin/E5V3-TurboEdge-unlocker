//! Dell 13G NVRAM attribute stores — the flash home of `ServiceTag`.
//!
//! Two 0x20000-byte append-only stores live in the 16 MB SPI image:
//! `BIOS_NVRAM` @0x870000 (all setup variables) and `BIOS_NVRAM_BACKUP`
//! @0x890000 (the critical subset mirrored by `DellNvramAttributeSmm`:
//! ServiceTag, AssetTag, passwords, AesNi, SlpMarkerState, ...). The layout
//! below matches `DellNvramAttributeSmm` and every local 13G readout:
//!
//!   store header (32 bytes):
//!     +0  16-byte signature GUID 1d1722f34dcd924ba867727a98ef128b
//!     +16 u8  version = 1
//!     +17 u32 first record offset = 0x20
//!     +21 u16 0xFFFF
//!     +23     "ATTR"
//!     +27 u8  1
//!     +28 u32 store capacity (0x20000)
//!
//!   records, packed from the header end with no alignment:
//!     +0  u8  type = 3 (variable record)
//!     +1  u32 record size (15 + ASCIIZ name + data_len)
//!     +5  u16 state: bit 0 = live (0xFFFF live, 0xFFFE superseded)
//!     +7  u16 vendor id (1 = the Dell NVRAM attribute variable GUID)
//!     +9  u32 attributes (ServiceTag = 8)
//!     +13 u16 data length
//!     +15     ASCIIZ name, then data[data_len]
//!
//! Updating a variable clears bit 0 of the old record's state word and
//! appends a new live record at the erased tail; readers consider only live
//! records. `ServiceTag` is a 7-character UTF-16LE string padded to 16 bytes.

use crate::fw::{hex16, rd32};

const STORE_GUID: [u8; 16] = hex16("1D1722F34DCD924BA867727A98EF128B");
const STORE_VERSION: u8 = 1;
const HEADER_SIZE: usize = 0x20;
const ATTR_MAGIC: &[u8; 4] = b"ATTR";
const MAX_STORE_SIZE: usize = 0x10_0000;
const RECORD_TYPE_VAR: u8 = 3;
const RECORD_HEADER_SIZE: usize = 15;
const STATE_ACTIVE_BIT: u16 = 1;
const STATE_ACTIVE: u16 = 0xFFFF;
const SERVICE_TAG: &str = "ServiceTag";
const SERVICE_TAG_LEN: usize = 7;
/// 7 UTF-16 units + terminating NUL.
const SERVICE_TAG_DATA: usize = (SERVICE_TAG_LEN + 1) * 2;

/// One variable record in a Dell NVRAM attribute store.
#[derive(Clone, Debug)]
pub struct Record {
    /// Absolute offset of the record in the image.
    pub off: usize,
    pub size: usize,
    /// State word at +5; bit 0 set = live record.
    pub flags: u16,
    /// Vendor id at +7 (1 for Dell NVRAM attributes).
    pub vendor: u16,
    /// Variable attributes at +9 (ServiceTag = 8).
    pub attrs: u32,
    pub data_len: usize,
    pub name: String,
    pub data: Vec<u8>,
}

impl Record {
    pub fn active(&self) -> bool {
        self.flags & STATE_ACTIVE_BIT != 0
    }
}

/// A parsed Dell NVRAM attribute store.
#[derive(Clone, Debug)]
pub struct Store {
    pub base: usize,
    pub capacity: usize,
    /// Capacity-relative offset of the first erased byte after the last
    /// record (the append point).
    pub used: usize,
    pub records: Vec<Record>,
}

impl Store {
    /// The single live record called `name` (a valid store has at most one).
    pub fn active(&self, name: &str) -> Result<Option<&Record>, String> {
        let mut hits = self.records.iter().filter(|r| r.active() && r.name == name);
        let first = hits.next();
        if hits.next().is_some() {
            return Err(format!("store @{:#x}: more than one active {name:?} record", self.base));
        }
        Ok(first)
    }

    /// The live `ServiceTag` string and its record offset, if present.
    pub fn service_tag(&self) -> Result<Option<(String, usize)>, String> {
        match self.active(SERVICE_TAG)? {
            None => Ok(None),
            Some(r) => Ok(Some((decode_utf16z(&r.data)?, r.off))),
        }
    }
}

/// What `set_service_tag` did to one store.
#[derive(Clone, Debug)]
pub struct StoreTagChange {
    pub base: usize,
    pub old_tag: Option<String>,
    /// Offset of the record whose state word was cleared (if there was one).
    pub old_record: Option<usize>,
    /// Offset of the live record holding the tag afterwards.
    pub new_record: usize,
    pub new_size: usize,
    pub changed: bool,
}

/// Result of `set_service_tag`.
#[derive(Clone, Debug)]
pub struct TagEdit {
    /// The canonical (upper-case) tag written.
    pub tag: String,
    pub stores: Vec<StoreTagChange>,
    /// Store bases whose inactive records were compacted away first.
    pub compacted: Vec<usize>,
}

/// Service tag as the firmware expects it: exactly 7 ASCII letters/digits,
/// upper-cased (`HiiServiceTag` folds a-z before storing).
pub fn normalize_service_tag(tag: &str) -> Result<String, String> {
    if tag.len() != SERVICE_TAG_LEN {
        return Err(format!("invalid service tag {tag:?}: Dell service tags are exactly {SERVICE_TAG_LEN} characters"));
    }
    let up = tag.to_ascii_uppercase();
    if !up.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit()) {
        return Err(format!("invalid service tag {tag:?}: only letters and digits are allowed"));
    }
    Ok(up)
}

/// Decode a NUL-terminated UTF-16LE value (padding after the NUL is ignored).
pub fn decode_utf16z(data: &[u8]) -> Result<String, String> {
    if data.len() % 2 != 0 {
        return Err(format!("odd UTF-16 data length {}", data.len()));
    }
    let units: Vec<u16> = data.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    let n = units.iter().position(|&u| u == 0).unwrap_or(units.len());
    String::from_utf16(&units[..n]).map_err(|e| format!("invalid UTF-16 string: {e}"))
}

fn header_capacity(img: &[u8], base: usize) -> Option<usize> {
    let end = base.checked_add(HEADER_SIZE)?;
    let h = img.get(base..end)?;
    if h[..16] != STORE_GUID || h[16] != STORE_VERSION || rd32(h, 17) as usize != HEADER_SIZE {
        return None;
    }
    if &h[23..27] != ATTR_MAGIC {
        return None;
    }
    let capacity = rd32(h, 28) as usize;
    if capacity < HEADER_SIZE || capacity > MAX_STORE_SIZE || base.checked_add(capacity)? > img.len() {
        return None;
    }
    Some(capacity)
}

fn parse_store(img: &[u8], base: usize, capacity: usize) -> Result<Store, String> {
    let mut records = Vec::new();
    let mut off = HEADER_SIZE;
    loop {
        if off >= capacity {
            return Err(format!("store @{base:#x}: no erased tail (records fill the whole {capacity:#x}-byte store)"));
        }
        let at = base + off;
        if img[at] == 0xFF {
            break;
        }
        if img[at] != RECORD_TYPE_VAR {
            return Err(format!("store @{base:#x}: record at {at:#x}: unknown type {:#04x}", img[at]));
        }
        if off + RECORD_HEADER_SIZE > capacity {
            return Err(format!("store @{base:#x}: truncated record header at {at:#x}"));
        }
        let size = rd32(img, at + 1) as usize;
        if size < RECORD_HEADER_SIZE || off + size > capacity {
            return Err(format!("store @{base:#x}: record at {at:#x}: bad size {size:#x}"));
        }
        let flags = u16::from_le_bytes([img[at + 5], img[at + 6]]);
        let vendor = u16::from_le_bytes([img[at + 7], img[at + 8]]);
        let attrs = rd32(img, at + 9);
        let data_len = u16::from_le_bytes([img[at + 13], img[at + 14]]) as usize;
        let name_start = at + RECORD_HEADER_SIZE;
        let name_len = img[name_start..at + size]
            .iter()
            .position(|&b| b == 0)
            .ok_or_else(|| format!("store @{base:#x}: record at {at:#x}: unterminated name"))?;
        let name = std::str::from_utf8(&img[name_start..name_start + name_len])
            .map_err(|_| format!("store @{base:#x}: record at {at:#x}: non-ASCII name"))?
            .to_string();
        let data_start = name_start + name_len + 1;
        if data_start + data_len != at + size {
            return Err(format!(
                "store @{base:#x}: record at {at:#x}: size {size:#x} != header+name+data_len {:#x}",
                (data_start + data_len) - at
            ));
        }
        let data = img[data_start..data_start + data_len].to_vec();
        records.push(Record { off: at, size, flags, vendor, attrs, data_len, name, data });
        off += size;
    }
    Ok(Store { base, capacity, used: off, records })
}

/// Find and parse every Dell NVRAM attribute store in an image. Occurrences
/// of the signature GUID that are not a plausible store header (the constant
/// inside a firmware module, for example) are ignored; a store whose header
/// is valid but whose record chain is damaged is an error.
pub fn find_stores(img: &[u8]) -> Result<Vec<Store>, String> {
    let mut stores = Vec::new();
    let mut at = 0usize;
    while at + STORE_GUID.len() <= img.len() {
        let Some(rel) = img[at..].windows(STORE_GUID.len()).position(|w| w == STORE_GUID) else {
            break;
        };
        let base = at + rel;
        at = base + 1;
        if let Some(capacity) = header_capacity(img, base) {
            stores.push(parse_store(img, base, capacity)?);
        }
    }
    Ok(stores)
}

fn build_service_tag_record(tag: &str, vendor: u16, attrs: u32, data_len: usize) -> Result<Vec<u8>, String> {
    if data_len < SERVICE_TAG_DATA || data_len % 2 != 0 {
        return Err(format!(
            "existing ServiceTag record has an unusable data length {data_len} (need an even size >= {SERVICE_TAG_DATA})"
        ));
    }
    let mut data = vec![0u8; data_len];
    for (i, unit) in tag.encode_utf16().enumerate() {
        data[2 * i..2 * i + 2].copy_from_slice(&unit.to_le_bytes());
    }
    let name = format!("{SERVICE_TAG}\0");
    let total = RECORD_HEADER_SIZE + name.len() + data.len();
    let mut rec = Vec::with_capacity(total);
    rec.push(RECORD_TYPE_VAR);
    rec.extend_from_slice(&(total as u32).to_le_bytes());
    rec.extend_from_slice(&STATE_ACTIVE.to_le_bytes());
    rec.extend_from_slice(&vendor.to_le_bytes());
    rec.extend_from_slice(&attrs.to_le_bytes());
    rec.extend_from_slice(&(data.len() as u16).to_le_bytes());
    rec.extend_from_slice(name.as_bytes());
    rec.extend_from_slice(&data);
    Ok(rec)
}

/// Replace the live `ServiceTag` in every store of the image the way the
/// firmware does: clear bit 0 of the old live record's state word and append
/// a new live record at the erased tail. When a store has no room left the
/// inactive records are compacted first. Other variables and every other byte
/// of the image are preserved. Re-parses the stores afterwards as a check.
pub fn set_service_tag(img: &mut [u8], tag: &str) -> Result<TagEdit, String> {
    let tag = normalize_service_tag(tag)?;
    let stores = find_stores(img)?;
    if stores.is_empty() {
        return Err("no Dell NVRAM attribute store found in this image (only 13G 16 MB images carry them)".into());
    }
    // Header fields for a ServiceTag record when a store has no live one to
    // copy them from: an existing ServiceTag record anywhere, else the
    // stock Dell layout (vendor 1, attributes 8, 16-byte data).
    let fallback = stores
        .iter()
        .flat_map(|s| s.records.iter())
        .find(|r| r.name == SERVICE_TAG)
        .map(|r| (r.vendor, r.attrs, r.data_len))
        .unwrap_or((1, 0x8, SERVICE_TAG_DATA));

    let mut changes = Vec::new();
    let mut compacted = Vec::new();
    for store in &stores {
        let live = store.active(SERVICE_TAG)?;
        let old_tag = match live {
            Some(r) => Some(decode_utf16z(&r.data)?),
            None => None,
        };
        let old_record = live.map(|r| r.off);
        if let (Some(r), Some(old)) = (live, old_tag.as_deref()) {
            if old == tag {
                changes.push(StoreTagChange {
                    base: store.base,
                    old_tag,
                    old_record,
                    new_record: r.off,
                    new_size: r.size,
                    changed: false,
                });
                continue;
            }
        }
        let (vendor, attrs, data_len) = match live {
            Some(r) => (r.vendor, r.attrs, r.data_len),
            None => fallback,
        };
        let rec = build_service_tag_record(&tag, vendor, attrs, data_len)?;
        let fits = store.used + rec.len() <= store.capacity;
        let (new_record, did_compact) = if fits {
            if let Some(r) = live {
                let flags = r.flags & !STATE_ACTIVE_BIT;
                img[r.off + 5..r.off + 7].copy_from_slice(&flags.to_le_bytes());
            }
            let at = store.base + store.used;
            img[at..at + rec.len()].copy_from_slice(&rec);
            (at, false)
        } else {
            // Rebuild the body with the live records (minus the one being
            // replaced) followed by the new record, and erase everything else.
            let mut body = vec![0xFFu8; store.capacity - HEADER_SIZE];
            let mut cur = 0usize;
            for r in &store.records {
                if !r.active() || Some(r.off) == old_record {
                    continue;
                }
                body[cur..cur + r.size].copy_from_slice(&img[r.off..r.off + r.size]);
                cur += r.size;
            }
            if cur + rec.len() > body.len() {
                return Err(format!(
                    "store @{:#x}: no room for a {}-byte ServiceTag record even after compaction ({} bytes free)",
                    store.base,
                    rec.len(),
                    body.len() - cur
                ));
            }
            let at = store.base + HEADER_SIZE + cur;
            body[cur..cur + rec.len()].copy_from_slice(&rec);
            img[store.base + HEADER_SIZE..store.base + store.capacity].copy_from_slice(&body);
            (at, true)
        };
        if did_compact {
            compacted.push(store.base);
        }
        changes.push(StoreTagChange {
            base: store.base,
            old_tag,
            old_record,
            new_record,
            new_size: rec.len(),
            changed: true,
        });
    }

    // Prove the edit by re-parsing: same number of stores, every one live
    // ServiceTag now reads back as the requested tag.
    let after = find_stores(img)?;
    if after.len() != stores.len() {
        return Err(format!("post-check failed: {} stores before, {} after", stores.len(), after.len()));
    }
    for st in &after {
        match st.service_tag()? {
            Some((t, _)) if t == tag => {}
            Some((t, _)) => return Err(format!("post-check failed: store @{:#x} reads back {t:?} instead of {tag:?}", st.base)),
            None => return Err(format!("post-check failed: store @{:#x} has no live ServiceTag after the edit", st.base)),
        }
    }
    Ok(TagEdit { tag, stores: changes, compacted })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(capacity: usize) -> Vec<u8> {
        let mut h = vec![0u8; HEADER_SIZE];
        h[..16].copy_from_slice(&STORE_GUID);
        h[16] = STORE_VERSION;
        h[17..21].copy_from_slice(&(HEADER_SIZE as u32).to_le_bytes());
        h[21..23].copy_from_slice(&0xFFFFu16.to_le_bytes());
        h[23..27].copy_from_slice(ATTR_MAGIC);
        h[27] = 1;
        h[28..32].copy_from_slice(&(capacity as u32).to_le_bytes());
        h
    }

    fn record(name: &str, flags: u16, attrs: u32, data: &[u8]) -> Vec<u8> {
        let mut r = Vec::new();
        let total = RECORD_HEADER_SIZE + name.len() + 1 + data.len();
        r.push(RECORD_TYPE_VAR);
        r.extend_from_slice(&(total as u32).to_le_bytes());
        r.extend_from_slice(&flags.to_le_bytes());
        r.extend_from_slice(&1u16.to_le_bytes());
        r.extend_from_slice(&attrs.to_le_bytes());
        r.extend_from_slice(&(data.len() as u16).to_le_bytes());
        r.extend_from_slice(name.as_bytes());
        r.push(0);
        r.extend_from_slice(data);
        r
    }

    fn tag_data(tag: &str) -> Vec<u8> {
        let mut d = vec![0u8; SERVICE_TAG_DATA];
        for (i, unit) in tag.encode_utf16().enumerate() {
            d[2 * i..2 * i + 2].copy_from_slice(&unit.to_le_bytes());
        }
        d
    }

    fn store_image(capacity: usize, records: &[Vec<u8>]) -> Vec<u8> {
        let mut img = vec![0xFFu8; capacity];
        img[..HEADER_SIZE].copy_from_slice(&header(capacity));
        let mut off = HEADER_SIZE;
        for r in records {
            img[off..off + r.len()].copy_from_slice(r);
            off += r.len();
        }
        img
    }

    fn two_store_image(capacity: usize) -> Vec<u8> {
        let main = store_image(
            capacity,
            &[
                record("AesNi", STATE_ACTIVE, 0, &[0x45, 0x00, 0x6e, 0x00]),
                record("ServiceTag", 0xFFFE, 8, &tag_data("GFSRW72")),
                record("ServiceTag", STATE_ACTIVE, 8, &tag_data("BH9HSM2")),
                record("AssetTag", STATE_ACTIVE, 8, &[0u8; 4]),
            ],
        );
        let backup = store_image(
            capacity,
            &[
                record("ServiceTag", 0xFFFE, 8, &tag_data("GFSRW72")),
                record("ServiceTag", STATE_ACTIVE, 8, &tag_data("BH9HSM2")),
            ],
        );
        let mut img = Vec::new();
        img.extend_from_slice(&main);
        img.extend_from_slice(&vec![0xFFu8; 0x40]);
        img.extend_from_slice(&backup);
        img
    }

    #[test]
    fn parses_live_and_superseded_records() {
        let img = two_store_image(0x400);
        let stores = find_stores(&img).unwrap();
        assert_eq!(stores.len(), 2);
        assert_eq!(stores[0].base, 0);
        assert_eq!(stores[1].base, 0x400 + 0x40);
        assert_eq!(stores[0].records.len(), 4);
        let live_off = 0x20 + stores[0].records[0].size + stores[0].records[1].size;
        assert_eq!(stores[0].active("ServiceTag").unwrap().unwrap().off, live_off);
        assert_eq!(stores[0].service_tag().unwrap().unwrap().0, "BH9HSM2");
        assert_eq!(stores[1].service_tag().unwrap().unwrap().0, "BH9HSM2");
    }

    #[test]
    fn set_tag_marks_old_record_inactive_and_appends_live_record() {
        let mut img = two_store_image(0x400);
        let before = img.clone();
        let edit = set_service_tag(&mut img, "abc1234").unwrap();
        assert_eq!(edit.tag, "ABC1234");
        assert!(edit.stores.iter().all(|c| c.changed));
        assert_eq!(edit.stores.len(), 2);
        let stores = find_stores(&img).unwrap();
        for st in &stores {
            let (tag, rec_off) = st.service_tag().unwrap().unwrap();
            assert_eq!(tag, "ABC1234");
            let live = st.active("ServiceTag").unwrap().unwrap();
            assert_eq!(live.off, rec_off);
            assert_eq!(live.flags, STATE_ACTIVE);
            assert_eq!(live.attrs, 8);
            assert_eq!(live.data_len, 16);
            let old = st.records.iter().find(|r| r.off != live.off && r.name == "ServiceTag" && r.flags == 0xFFFE);
            assert!(old.is_some());
        }
        // The output differs from the input only at the state word of each
        // old live record and at the newly appended record.
        let diff: Vec<usize> = (0..img.len()).filter(|&i| img[i] != before[i]).collect();
        assert!(diff.iter().all(|&i| {
            edit.stores.iter().any(|c| {
                (c.new_record <= i && i < c.new_record + c.new_size)
                    || (c.old_record.is_some_and(|o| o + 5 <= i && i < o + 7))
            })
        }));
        assert!(diff.iter().any(|&i| edit.stores.iter().any(|c| c.old_record.is_some_and(|o| o + 5 == i))));
    }

    #[test]
    fn set_tag_is_idempotent() {
        let mut img = two_store_image(0x400);
        set_service_tag(&mut img, "ABC1234").unwrap();
        let once = img.clone();
        let edit = set_service_tag(&mut img, "ABC1234").unwrap();
        assert!(edit.stores.iter().all(|c| !c.changed));
        assert_eq!(img, once);
    }

    #[test]
    fn compacts_when_the_store_has_no_room_left() {
        // Capacity fits the header + 3 small records; the 4th record must
        // trigger compaction.
        let recs = [
            record("AesNi", STATE_ACTIVE, 0, &[0x01]),
            record("ServiceTag", 0xFFFE, 8, &tag_data("GFSRW72")),
            record("ServiceTag", STATE_ACTIVE, 8, &tag_data("BH9HSM2")),
            record("AssetTag", STATE_ACTIVE, 8, &[0x00, 0x00]),
        ];
        let cap = HEADER_SIZE + recs[0].len() + recs[1].len() + recs[2].len() + recs[3].len() + 2;
        let mut img = store_image(cap, &recs);
        let edit = set_service_tag(&mut img, "NEWTAG7").unwrap();
        assert_eq!(edit.compacted, vec![0]);
        let stores = find_stores(&img).unwrap();
        assert_eq!(stores[0].service_tag().unwrap().unwrap().0, "NEWTAG7");
        // Active records preserved (AesNi, AssetTag) and inactive history dropped.
        assert!(stores[0].records.iter().any(|r| r.name == "AesNi" && r.active()));
        assert!(stores[0].records.iter().any(|r| r.name == "AssetTag" && r.active()));
        assert_eq!(stores[0].records.iter().filter(|r| r.name == "ServiceTag" && r.active()).count(), 1);
        assert_eq!(stores[0].records.iter().filter(|r| r.name == "ServiceTag" && !r.active()).count(), 0);
    }

    #[test]
    fn rejects_bad_tags_and_non_store_guid_hits() {
        assert!(normalize_service_tag("ABC123").is_err());
        assert!(normalize_service_tag("ABC12345").is_err());
        assert!(normalize_service_tag("ABC-234").is_err());
        assert_eq!(normalize_service_tag("ab12cd3").unwrap(), "AB12CD3");
        // A bare GUID constant without a store header (like the one inside the
        // firmware module) must not be reported as a store.
        let fake = STORE_GUID.to_vec();
        assert!(find_stores(&fake).unwrap().is_empty());
        let mut img = two_store_image(0x400);
        assert!(set_service_tag(&mut img, "NOPE").is_err());
    }
}
