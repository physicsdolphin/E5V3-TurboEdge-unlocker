//! Tiano (EFI 5-bit Huffman) compression and decompression.
//!
//! 11G EfiLdr streams (`DxeIpl.z` / `DxeMain.z` / `EfiMain.z`) store an 8-byte
//! `(compressed_size, original_size)` header followed by the LZ77 + adaptive
//! Huffman stream documented by EDK2 `BaseTools/Source/C/Common/TianoCompress.c`
//! and `Decompress.c`.
//!
//! The decoder below is a direct port of EDK2's `Decompress.c` (including the
//! fixed position mask in `MakeTable`, which the `efi-compress` crate got
//! wrong for codes longer than `table_bits + 1`). The encoder uses the same
//! Huffman block format with a two-pass LZ77 parser: a greedy pass chooses
//! block boundaries and estimates per-block symbol costs, then a forward DP
//! parse picks literals/matches against those costs.

const WNDBIT: usize = 19;
const WNDSIZ: usize = 1 << WNDBIT;
const MAXMATCH: usize = 256;
const BLKSIZ: usize = 1 << 14;
const THRESHOLD: usize = 3;
const UINT8_MAX: usize = 0xff;
const CODE_BIT: i32 = 16;
const NC: usize = UINT8_MAX + MAXMATCH + 2 - THRESHOLD; // 510
const CBIT: i32 = 9;
const NP: usize = WNDBIT + 1; // 20 (encoder alphabet)
const PBIT: i32 = 5;
const NT: usize = CODE_BIT as usize + 3; // 19
const TBIT: i32 = 5;
const MAXNP: usize = 31; // decoder alphabet (1 << MAXPBIT) - 1
const NPT: usize = if NT > MAXNP { NT } else { MAXNP }; // 31

const HASH_BITS: usize = 21;
const HASH_SIZE: usize = 1 << HASH_BITS;

const GREEDY_CHAIN: usize = 128;
const DP_CHAIN: usize = 256;

#[derive(Clone, Copy, Default)]
struct Token {
    /// 0..=255 literal byte, >=256 back-reference length code (`len + 253`).
    ch: u16,
    /// Encoded back-reference position (`pos - match_pos - 1`) & (WNDSIZ - 1).
    dist: u32,
}

impl Token {
    fn src_len(self) -> usize {
        if self.ch >= 256 {
            self.ch as usize - 253
        } else {
            1
        }
    }
}

fn bitlen(mut value: u32) -> u32 {
    let mut n = 0;
    while value != 0 {
        value >>= 1;
        n += 1;
    }
    n
}

// ---------------------------------------------------------------------------
// Huffman tree construction (EDK2 TianoCompress.c)
// ---------------------------------------------------------------------------

struct Huff {
    heap: Vec<i16>,
    left: Vec<u16>,
    right: Vec<u16>,
    len_cnt: [u16; 17],
    n: usize,
    heap_size: usize,
    sort_ptr: usize,
}

impl Huff {
    fn new() -> Huff {
        Huff {
            heap: vec![0; NC + 1],
            left: vec![0; 2 * NC - 1],
            right: vec![0; 2 * NC - 1],
            len_cnt: [0; 17],
            n: 0,
            heap_size: 0,
            sort_ptr: 0,
        }
    }

    fn down_heap(&mut self, mut index: usize, freq: &[u16]) {
        let index3 = self.heap[index];
        let mut index2 = 2 * index;
        while index2 <= self.heap_size {
            if index2 < self.heap_size
                && freq[self.heap[index2] as usize] > freq[self.heap[index2 + 1] as usize]
            {
                index2 += 1;
            }
            if freq[index3 as usize] <= freq[self.heap[index2] as usize] {
                break;
            }
            self.heap[index] = self.heap[index2];
            index = index2;
            index2 = 2 * index;
        }
        self.heap[index] = index3;
    }

    fn count_len(&mut self, index: usize, depth: usize) {
        if index < self.n {
            self.len_cnt[depth.min(16)] += 1;
        } else {
            let left = self.left[index] as usize;
            let right = self.right[index] as usize;
            self.count_len(left, depth + 1);
            self.count_len(right, depth + 1);
        }
    }

    fn make_len(&mut self, root: usize, len: &mut [u8], code: &mut [u16]) {
        self.len_cnt = [0; 17];
        self.count_len(root, 0);

        let mut cum: u32 = 0;
        for index in (1..=16).rev() {
            cum += (self.len_cnt[index] as u32) << (16 - index);
        }
        while cum != (1 << 16) {
            self.len_cnt[16] -= 1;
            for index in (1..=15).rev() {
                if self.len_cnt[index] != 0 {
                    self.len_cnt[index] -= 1;
                    self.len_cnt[index + 1] += 2;
                    break;
                }
            }
            cum -= 1;
        }

        let mut at = 0usize;
        for index in (1..=16).rev() {
            let mut count = self.len_cnt[index] as i32;
            while count > 0 {
                let sym = code[at] as usize;
                len[sym] = index as u8;
                at += 1;
                count -= 1;
            }
        }
    }

    fn make_code(&mut self, number: usize, len: &[u8], code: &mut [u16]) {
        let mut start = [0u16; 18];
        start[1] = 0;
        for index in 1..=16 {
            start[index + 1] = start[index].wrapping_add(self.len_cnt[index]) << 1;
        }
        for index in 0..number {
            let l = len[index] as usize;
            code[index] = start[l];
            start[l] = start[l].wrapping_add(1);
        }
    }

    fn make_tree(&mut self, n: usize, freq: &mut [u16], len: &mut [u8], code: &mut [u16]) -> usize {
        self.n = n;
        let mut avail = n;
        self.heap_size = 0;
        self.heap[1] = 0;
        for index in 0..n {
            len[index] = 0;
            if freq[index] != 0 {
                self.heap_size += 1;
                self.heap[self.heap_size] = index as i16;
            }
        }

        if self.heap_size < 2 {
            let root = self.heap[1] as usize;
            code[root] = 0;
            return root;
        }

        for index in (1..=self.heap_size / 2).rev() {
            self.down_heap(index, freq);
        }

        self.sort_ptr = 0;
        let mut root;
        loop {
            let index = self.heap[1] as usize;
            if index < n {
                code[self.sort_ptr] = index as u16;
                self.sort_ptr += 1;
            }
            self.heap[1] = self.heap[self.heap_size];
            self.heap_size -= 1;
            self.down_heap(1, freq);

            let index2 = self.heap[1] as usize;
            if index2 < n {
                code[self.sort_ptr] = index2 as u16;
                self.sort_ptr += 1;
            }

            root = avail;
            avail += 1;
            freq[root] = freq[index].wrapping_add(freq[index2]);
            self.heap[1] = root as i16;
            self.down_heap(1, freq);
            self.left[root] = index as u16;
            self.right[root] = index2 as u16;
            if self.heap_size <= 1 {
                break;
            }
        }

        self.make_len(root, len, code);
        self.make_code(n, len, code);
        root
    }
}

// ---------------------------------------------------------------------------
// Match finder (hash chains over the whole source)
// ---------------------------------------------------------------------------

struct MatchFinder<'a> {
    src: &'a [u8],
    head: Vec<i32>,
    prev: Vec<i32>,
}

impl<'a> MatchFinder<'a> {
    fn new(src: &'a [u8]) -> MatchFinder<'a> {
        MatchFinder {
            src,
            head: vec![-1; HASH_SIZE],
            prev: vec![-1; src.len()],
        }
    }

    fn hash3(&self, pos: usize) -> usize {
        let v = ((self.src[pos] as u32) << 16)
            | ((self.src[pos + 1] as u32) << 8)
            | (self.src[pos + 2] as u32);
        (v.wrapping_mul(2654435761u32) >> (32 - HASH_BITS as u32)) as usize
    }

    fn insert(&mut self, pos: usize) {
        if pos + 3 > self.src.len() {
            return;
        }
        let h = self.hash3(pos);
        self.prev[pos] = self.head[h];
        self.head[h] = pos as i32;
    }

    /// Longest match at `pos`, limited to `max_l_limit` bytes. Returns
    /// `(len, match_pos)` or `(0, 0)`.
    fn find_best(&self, pos: usize, chain_cap: usize, max_l_limit: usize) -> (usize, usize) {
        if pos + 3 > self.src.len() {
            return (0, 0);
        }
        let max_len = max_l_limit.min(self.src.len() - pos).min(MAXMATCH);
        if max_len < THRESHOLD {
            return (0, 0);
        }
        let h = self.hash3(pos);
        let mut cand = self.head[h];
        let mut best_len = 0usize;
        let mut best_pos = 0usize;
        let mut chain = 0usize;
        while cand >= 0 && chain < chain_cap {
            let c = cand as usize;
            if pos - c > WNDSIZ {
                break;
            }
            if max_len > best_len {
                let mut l = 0usize;
                while l < max_len && self.src[c + l] == self.src[pos + l] {
                    l += 1;
                }
                if l > best_len {
                    best_len = l;
                    best_pos = c;
                    if l == max_len {
                        break;
                    }
                }
            }
            cand = self.prev[c];
            chain += 1;
        }
        if best_len >= THRESHOLD {
            (best_len, best_pos)
        } else {
            (0, 0)
        }
    }

    /// Pareto frontier of matches at `pos`: `(max_len_covered, dist)` entries
    /// with strictly increasing length, in nearest-to-farthest distance order.
    fn frontier(&self, pos: usize, max_l: usize, chain_cap: usize, out: &mut Vec<(u16, u32)>) {
        out.clear();
        if pos + 3 > self.src.len() {
            return;
        }
        let max_len = max_l.min(self.src.len() - pos).min(MAXMATCH);
        if max_len < THRESHOLD {
            return;
        }
        let h = self.hash3(pos);
        let mut cand = self.head[h];
        let mut best_len = 0usize;
        let mut chain = 0usize;
        while cand >= 0 && chain < chain_cap {
            let c = cand as usize;
            if pos - c > WNDSIZ {
                break;
            }
            if max_len > best_len {
                let mut l = 0usize;
                while l < max_len && self.src[c + l] == self.src[pos + l] {
                    l += 1;
                }
                if l > best_len {
                    if l >= THRESHOLD {
                        let dist = ((pos - c - 1) & (WNDSIZ - 1)) as u32;
                        out.push((l as u16, dist));
                    }
                    best_len = l;
                    if l == max_len {
                        break;
                    }
                }
            }
            cand = self.prev[c];
            chain += 1;
        }
    }
}

// ---------------------------------------------------------------------------
// Encoder
// ---------------------------------------------------------------------------

struct TianoEncoder {
    dst: Vec<u8>,
    c_freq: Vec<u16>,
    p_freq: Vec<u16>,
    t_freq: Vec<u16>,
    c_len: Vec<u8>,
    c_code: Vec<u16>,
    pt_len: Vec<u8>,
    pt_code: Vec<u16>,
    sub_bit_buf: u32,
    bit_count: i32,
    comp_size: u32,
    orig_size: u32,
    huff: Huff,
}

struct Costs {
    c_bits: Vec<u16>,
    p_bits: Vec<u16>,
}

impl TianoEncoder {
    fn new(orig_size: usize) -> TianoEncoder {
        TianoEncoder {
            dst: vec![0; 8],
            c_freq: vec![0; 2 * NC - 1],
            p_freq: vec![0; 2 * NP - 1],
            t_freq: vec![0; 2 * NT - 1],
            c_len: vec![0; NC],
            c_code: vec![0; NC],
            pt_len: vec![0; NPT],
            pt_code: vec![0; NPT],
            sub_bit_buf: 0,
            bit_count: 8,
            comp_size: 0,
            orig_size: orig_size as u32,
            huff: Huff::new(),
        }
    }

    fn put_bits(&mut self, mut number: i32, value: u32) {
        while number >= self.bit_count {
            number -= self.bit_count;
            let temp = (self.sub_bit_buf | (value >> number)) as u8;
            self.dst.push(temp);
            self.comp_size += 1;
            self.sub_bit_buf = 0;
            self.bit_count = 8;
        }
        if number > 0 {
            self.bit_count -= number;
            self.sub_bit_buf |= value << self.bit_count;
        }
    }

    fn encode_c(&mut self, value: usize) {
        self.put_bits(self.c_len[value] as i32, self.c_code[value] as u32);
    }

    fn encode_p(&mut self, value: u32) {
        let mut index = 0u32;
        let mut node = value;
        while node != 0 {
            node >>= 1;
            index += 1;
        }
        self.put_bits(
            self.pt_len[index as usize] as i32,
            self.pt_code[index as usize] as u32,
        );
        if index > 1 {
            let mask = 0xFFFF_FFFFu32 >> (32 - index + 1);
            self.put_bits((index - 1) as i32, value & mask);
        }
    }

    fn count_t_freq(&mut self) {
        for v in &mut self.t_freq[..NT] {
            *v = 0;
        }
        let mut number = NC;
        while number > 0 && self.c_len[number - 1] == 0 {
            number -= 1;
        }
        let mut index = 0usize;
        while index < number {
            let index3 = self.c_len[index] as usize;
            index += 1;
            if index3 == 0 {
                let mut count = 1usize;
                while index < number && self.c_len[index] == 0 {
                    index += 1;
                    count += 1;
                }
                if count <= 2 {
                    self.t_freq[0] += count as u16;
                } else if count <= 18 {
                    self.t_freq[1] += 1;
                } else if count == 19 {
                    self.t_freq[0] += 1;
                    self.t_freq[1] += 1;
                } else {
                    self.t_freq[2] += 1;
                }
            } else {
                self.t_freq[index3 + 2] += 1;
            }
        }
    }

    fn write_pt_len(&mut self, mut number: usize, nbit: i32, special: i32) {
        while number > 0 && self.pt_len[number - 1] == 0 {
            number -= 1;
        }
        self.put_bits(nbit, number as u32);
        let mut index = 0usize;
        while index < number {
            let index3 = self.pt_len[index] as i32;
            index += 1;
            if index3 <= 6 {
                self.put_bits(3, index3 as u32);
            } else {
                self.put_bits(index3 - 3, (1u32 << (index3 - 3)) - 2);
            }
            if special >= 0 && index == special as usize {
                while index < 6 && self.pt_len[index] == 0 {
                    index += 1;
                }
                self.put_bits(2, ((index as i32) - 3) as u32 & 3);
            }
        }
    }

    fn write_c_len(&mut self) {
        let mut number = NC;
        while number > 0 && self.c_len[number - 1] == 0 {
            number -= 1;
        }
        self.put_bits(CBIT, number as u32);
        let mut index = 0usize;
        while index < number {
            let index3 = self.c_len[index] as usize;
            index += 1;
            if index3 == 0 {
                let mut count = 1usize;
                while index < number && self.c_len[index] == 0 {
                    index += 1;
                    count += 1;
                }
                if count <= 2 {
                    for _ in 0..count {
                        self.put_bits(self.pt_len[0] as i32, self.pt_code[0] as u32);
                    }
                } else if count <= 18 {
                    self.put_bits(self.pt_len[1] as i32, self.pt_code[1] as u32);
                    self.put_bits(4, (count - 3) as u32);
                } else if count == 19 {
                    self.put_bits(self.pt_len[0] as i32, self.pt_code[0] as u32);
                    self.put_bits(self.pt_len[1] as i32, self.pt_code[1] as u32);
                    self.put_bits(4, 15);
                } else {
                    self.put_bits(self.pt_len[2] as i32, self.pt_code[2] as u32);
                    self.put_bits(CBIT, (count - 20) as u32);
                }
            } else {
                let code = index3 + 2;
                self.put_bits(self.pt_len[code] as i32, self.pt_code[code] as u32);
            }
        }
    }

    fn write_block(&mut self, tokens: &[Token]) {
        debug_assert!(tokens.len() <= 0xffff);
        self.c_freq.fill(0);
        self.p_freq.fill(0);
        for t in tokens {
            self.c_freq[t.ch as usize] += 1;
            if t.ch >= 256 {
                let k = bitlen(t.dist) as usize;
                self.p_freq[k] += 1;
            }
        }

        let root = self
            .huff
            .make_tree(NC, &mut self.c_freq, &mut self.c_len, &mut self.c_code);
        let size = tokens.len();
        self.put_bits(16, size as u32);

        if root >= NC {
            self.count_t_freq();
            let root_t = self
                .huff
                .make_tree(NT, &mut self.t_freq, &mut self.pt_len, &mut self.pt_code);
            if root_t >= NT {
                self.write_pt_len(NT, TBIT, 3);
            } else {
                self.put_bits(TBIT, 0);
                self.put_bits(TBIT, root_t as u32);
            }
            self.write_c_len();
        } else {
            self.put_bits(TBIT, 0);
            self.put_bits(TBIT, 0);
            self.put_bits(CBIT, 0);
            self.put_bits(CBIT, root as u32);
        }

        let root_p = self
            .huff
            .make_tree(NP, &mut self.p_freq, &mut self.pt_len, &mut self.pt_code);
        if root_p >= NP {
            self.write_pt_len(NP, PBIT, -1);
        } else {
            self.put_bits(PBIT, 0);
            self.put_bits(PBIT, root_p as u32);
        }

        for t in tokens {
            self.encode_c(t.ch as usize);
            if t.ch >= 256 {
                self.encode_p(t.dist);
            }
        }
    }

    fn finish(mut self) -> Vec<u8> {
        self.put_bits(7, 0);
        self.dst.push(0);
        let plain = self.orig_size;
        let comp = self.comp_size + 1;
        self.dst[0..4].copy_from_slice(&comp.to_le_bytes());
        self.dst[4..8].copy_from_slice(&plain.to_le_bytes());
        self.dst
    }
}

fn greedy_parse(src: &[u8], chain_cap: usize) -> Vec<Token> {
    let n = src.len();
    let mut mf = MatchFinder::new(src);
    let mut tokens = Vec::with_capacity(n / 2 + 1);
    let mut pos = 0usize;
    while pos < n {
        let (len, match_pos) = mf.find_best(pos, chain_cap, n - pos);
        if len >= THRESHOLD {
            let dist = ((pos - match_pos - 1) & (WNDSIZ - 1)) as u32;
            let acceptable = !(len == THRESHOLD && dist > (1 << 11));
            if acceptable {
                let lazy = if pos + 1 < n && len < MAXMATCH {
                    let (next_len, _) = mf.find_best(pos + 1, chain_cap, n - pos - 1);
                    next_len > len
                } else {
                    false
                };
                if !lazy {
                    tokens.push(Token {
                        ch: (len + 253) as u16,
                        dist,
                    });
                    for p in pos..pos + len {
                        mf.insert(p);
                    }
                    pos += len;
                    continue;
                }
            }
        }
        tokens.push(Token {
            ch: src[pos] as u16,
            dist: 0,
        });
        mf.insert(pos);
        pos += 1;
    }
    tokens
}

struct Block {
    start: usize,
    end: usize,
    tokens: Vec<Token>,
}

/// Reproduce the C encoder's block partition (one flag byte per 8 tokens,
/// flush before a group when the 16 KiB token buffer is nearly full).
fn partition_blocks(tokens: &[Token]) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut i = 0usize;
    let mut src_pos = 0usize;
    let mut cur_start = 0usize;
    let mut buf_pos = 0usize;
    let mut cur: Vec<Token> = Vec::new();
    while i < tokens.len() {
        if i.is_multiple_of(8) && !cur.is_empty() && buf_pos >= BLKSIZ - 5 * 8 {
            blocks.push(Block {
                start: cur_start,
                end: src_pos,
                tokens: std::mem::take(&mut cur),
            });
            cur_start = src_pos;
            buf_pos = 0;
        }
        let group_end = (i + 8).min(tokens.len());
        buf_pos += 1;
        for &t in &tokens[i..group_end] {
            buf_pos += if t.ch >= 256 { 5 } else { 1 };
            src_pos += t.src_len();
            cur.push(t);
        }
        i = group_end;
    }
    if !cur.is_empty() {
        blocks.push(Block {
            start: cur_start,
            end: src_pos,
            tokens: cur,
        });
    }
    blocks
}

fn calc_costs(tokens: &[Token]) -> Costs {
    let mut huff = Huff::new();
    let mut c_freq = vec![0u16; 2 * NC - 1];
    let mut p_freq = vec![0u16; 2 * NP - 1];
    let mut c_len = vec![0u8; NC];
    let mut c_code = vec![0u16; NC];
    let mut pt_len = vec![0u8; NPT];
    let mut pt_code = vec![0u16; NPT];
    for t in tokens {
        c_freq[t.ch as usize] += 1;
        if t.ch >= 256 {
            p_freq[bitlen(t.dist) as usize] += 1;
        }
    }
    huff.make_tree(NC, &mut c_freq, &mut c_len, &mut c_code);
    huff.make_tree(NP, &mut p_freq, &mut pt_len, &mut pt_code);
    let c_bits = c_len
        .iter()
        .map(|&l| if l == 0 { 10 } else { (l as u16).max(1) })
        .collect();
    let p_bits = pt_len
        .iter()
        .map(|&l| if l == 0 { 5 } else { (l as u16).max(1) })
        .collect();
    Costs { c_bits, p_bits }
}

fn dp_parse(
    src: &[u8],
    start: usize,
    end: usize,
    costs: &Costs,
    mf: &mut MatchFinder,
    chain_cap: usize,
) -> Vec<Token> {
    let n = end - start;
    let mut dp = vec![u32::MAX; n + 1];
    let mut prev = vec![0u32; n + 1];
    let mut choice = vec![Token::default(); n + 1];
    dp[0] = 0;
    let mut frontier: Vec<(u16, u32)> = Vec::with_capacity(64);

    for off in 0..n {
        let pos = start + off;
        let max_l = (end - pos).min(MAXMATCH);
        if dp[off] != u32::MAX {
            let base = dp[off];
            let lit = base + costs.c_bits[src[pos] as usize] as u32;
            if lit < dp[off + 1] {
                dp[off + 1] = lit;
                prev[off + 1] = off as u32;
                choice[off + 1] = Token {
                    ch: src[pos] as u16,
                    dist: 0,
                };
            }
            if max_l >= THRESHOLD {
                mf.frontier(pos, max_l, chain_cap, &mut frontier);
                let mut lo = THRESHOLD;
                for &(upto, dist) in frontier.iter() {
                    let upto = upto as usize;
                    if upto < lo {
                        continue;
                    }
                    let k = bitlen(dist) as usize;
                    let pbits = costs.p_bits[k] as u32 + if k > 1 { (k - 1) as u32 } else { 0 };
                    for l in lo..=upto {
                        let sym = l + 253;
                        let c = base + costs.c_bits[sym] as u32 + pbits;
                        let target = off + l;
                        if c < dp[target] {
                            dp[target] = c;
                            prev[target] = off as u32;
                            choice[target] = Token {
                                ch: sym as u16,
                                dist,
                            };
                        }
                    }
                    lo = upto + 1;
                }
            }
        }
        mf.insert(pos);
    }

    let mut out = Vec::new();
    let mut cur = n;
    while cur > 0 {
        out.push(choice[cur]);
        cur = prev[cur] as usize;
    }
    out.reverse();
    out
}

pub fn compress(src: &[u8]) -> Vec<u8> {
    if src.is_empty() {
        let mut enc = TianoEncoder::new(0);
        enc.write_block(&[]);
        return enc.finish();
    }
    let greedy = greedy_parse(src, GREEDY_CHAIN);
    let blocks = partition_blocks(&greedy);
    let mut mf = MatchFinder::new(src);
    let mut out_blocks: Vec<Vec<Token>> = Vec::with_capacity(blocks.len());
    for b in &blocks {
        let costs = calc_costs(&b.tokens);
        let mut toks = dp_parse(src, b.start, b.end, &costs, &mut mf, DP_CHAIN);
        if toks.len() > 0xffff {
            // Extremely unlikely: keep block size within the 16-bit field.
            toks = b.tokens.clone();
        }
        out_blocks.push(toks);
    }
    let mut enc = TianoEncoder::new(src.len());
    for toks in &out_blocks {
        enc.write_block(toks);
    }
    enc.finish()
}

// ---------------------------------------------------------------------------
// Decoder (port of EDK2 BaseTools/Source/C/Common/Decompress.c)
// ---------------------------------------------------------------------------

fn make_table(
    left: &mut [u16; 2 * NC - 1],
    right: &mut [u16; 2 * NC - 1],
    bit_len: &[u8],
    num: usize,
    table_bits: usize,
    table: &mut [u16],
) -> bool {
    let mut count = [0u16; 17];
    let mut weight = [0u16; 17];
    let mut start = [0u16; 18];

    for &bl in &bit_len[..num] {
        if bl > 16 {
            return false;
        }
        count[bl as usize] += 1;
    }

    start[1] = 0;
    for i in 1..=16 {
        start[i + 1] = start[i].wrapping_add(count[i] << (16 - i));
    }
    if start[17] != 0 {
        return false;
    }

    let ju_bits = 16 - table_bits;
    for i in 1..=table_bits {
        start[i] >>= ju_bits;
        weight[i] = 1u16 << (table_bits - i);
    }
    for (i, w) in weight.iter_mut().enumerate().skip(table_bits + 1) {
        *w = 1u16 << (16 - i);
    }

    let mut idx = (start[table_bits + 1] >> ju_bits) as usize;
    if idx != 0 {
        let max_len = 1usize << table_bits;
        while idx < max_len {
            table[idx] = 0;
            idx += 1;
        }
    }

    let mut avail = num;
    let mask: u16 = 1u16 << (15 - table_bits);
    let max_table_length: u16 = 1u16 << table_bits;

    enum Loc {
        Table(usize),
        Left(usize),
        Right(usize),
    }
    fn read_loc(loc: &Loc, table: &[u16], left: &[u16], right: &[u16]) -> u16 {
        match loc {
            Loc::Table(i) => table[*i],
            Loc::Left(i) => left[*i],
            Loc::Right(i) => right[*i],
        }
    }
    fn write_loc(loc: &Loc, val: u16, table: &mut [u16], left: &mut [u16], right: &mut [u16]) {
        match loc {
            Loc::Table(i) => table[*i] = val,
            Loc::Left(i) => left[*i] = val,
            Loc::Right(i) => right[*i] = val,
        }
    }

    for (ch, &bits) in bit_len.iter().enumerate().take(num) {
        let len = bits as usize;
        if len == 0 || len >= 17 {
            continue;
        }
        let next_code = start[len].wrapping_add(weight[len]);
        if len <= table_bits {
            if start[len] >= next_code || next_code > max_table_length {
                return false;
            }
            for i in start[len]..next_code {
                table[i as usize] = ch as u16;
            }
        } else {
            let mut idx3 = start[len];
            let mut loc = Loc::Table((idx3 >> ju_bits) as usize);
            let mut depth = len - table_bits;
            while depth != 0 {
                let cur = read_loc(&loc, table, left, right);
                let node = if cur == 0 {
                    left[avail] = 0;
                    right[avail] = 0;
                    write_loc(&loc, avail as u16, table, left, right);
                    let n = avail;
                    avail += 1;
                    n
                } else {
                    cur as usize
                };
                loc = if idx3 & mask != 0 {
                    Loc::Right(node)
                } else {
                    Loc::Left(node)
                };
                idx3 <<= 1;
                depth -= 1;
            }
            write_loc(&loc, ch as u16, table, left, right);
        }
        start[len] = next_code;
    }
    true
}

fn decode_symbol(
    table: &[u16],
    index_bits: u16,
    threshold: u16,
    bit_buf: u32,
    left: &[u16],
    right: &[u16],
) -> u16 {
    let mut sym = table[(bit_buf >> (32 - index_bits)) as usize];
    if sym >= threshold {
        let mut mask = 1u32 << (32 - 1 - index_bits);
        while sym >= threshold {
            sym = if bit_buf & mask != 0 {
                right[sym as usize]
            } else {
                left[sym as usize]
            };
            mask >>= 1;
        }
    }
    sym
}

struct Decoder<'a> {
    src: &'a [u8],
    in_buf: usize,
    comp_size: u32,
    bit_buf: u32,
    sub_bit_buf: u32,
    bit_count: u16,
    orig_size: usize,
    dst: Vec<u8>,
    out_buf: usize,
    block_size: u16,
    bad: bool,
    pt_len: [u8; NPT],
    c_len: [u8; NC],
    pt_table: [u16; 256],
    c_table: [u16; 4096],
    left: [u16; 2 * NC - 1],
    right: [u16; 2 * NC - 1],
}

impl<'a> Decoder<'a> {
    fn new(src: &'a [u8], orig_size: usize) -> Decoder<'a> {
        Decoder {
            src,
            in_buf: 0,
            comp_size: src.len() as u32,
            bit_buf: 0,
            sub_bit_buf: 0,
            bit_count: 0,
            orig_size,
            dst: vec![0; orig_size],
            out_buf: 0,
            block_size: 0,
            bad: false,
            pt_len: [0; NPT],
            c_len: [0; NC],
            pt_table: [0; 256],
            c_table: [0; 4096],
            left: [0; 2 * NC - 1],
            right: [0; 2 * NC - 1],
        }
    }

    fn fill_buf(&mut self, mut n: u16) {
        self.bit_buf = ((self.bit_buf as u64) << n) as u32;
        while n > self.bit_count {
            n -= self.bit_count;
            self.bit_buf |= ((self.sub_bit_buf as u64) << n) as u32;
            if self.comp_size > 0 {
                self.comp_size -= 1;
                self.sub_bit_buf = self.src[self.in_buf] as u32;
                self.in_buf += 1;
                self.bit_count = 8;
            } else {
                self.sub_bit_buf = 0;
                self.bit_count = 8;
            }
        }
        self.bit_count -= n;
        self.bit_buf |= self.sub_bit_buf >> self.bit_count;
    }

    fn get_bits(&mut self, n: u16) -> u32 {
        if n == 0 {
            return 0;
        }
        let out = self.bit_buf >> (32 - n);
        self.fill_buf(n);
        out
    }

    fn read_pt_len(&mut self, nn: usize, nbit: u16, special: u16) -> bool {
        let number = self.get_bits(nbit) as usize;
        if number == 0 {
            let ch = self.get_bits(nbit) as u16;
            self.pt_table.fill(ch);
            self.pt_len[..nn].fill(0);
            return true;
        }
        let mut idx = 0usize;
        while idx < number && idx < NPT {
            let mut ch = (self.bit_buf >> (32 - 3)) as u16;
            if ch == 7 {
                let mut mask = 1u32 << (32 - 1 - 3);
                while self.bit_buf & mask != 0 {
                    mask >>= 1;
                    ch += 1;
                }
            }
            self.fill_buf(if ch < 7 { 3 } else { ch - 3 });
            self.pt_len[idx] = ch as u8;
            idx += 1;
            if idx as u16 == special {
                let mut cnt = self.get_bits(2) as i32 - 1;
                while cnt >= 0 && idx < NPT {
                    self.pt_len[idx] = 0;
                    idx += 1;
                    cnt -= 1;
                }
            }
        }
        while idx < nn && idx < NPT {
            self.pt_len[idx] = 0;
            idx += 1;
        }
        let lens = self.pt_len;
        make_table(
            &mut self.left,
            &mut self.right,
            &lens[..nn],
            nn,
            8,
            &mut self.pt_table,
        )
    }

    fn read_c_len(&mut self) {
        let number = self.get_bits(CBIT as u16) as usize;
        if number == 0 {
            let ch = self.get_bits(CBIT as u16) as u16;
            self.c_len.fill(0);
            self.c_table.fill(ch);
            return;
        }
        let mut idx = 0usize;
        while idx < number {
            if idx >= NC {
                self.bad = true;
                return;
            }
            let ch = decode_symbol(
                &self.pt_table,
                8,
                NT as u16,
                self.bit_buf,
                &self.left,
                &self.right,
            );
            self.fill_buf(self.pt_len[ch as usize] as u16);
            if ch <= 2 {
                let mut count: i32 = if ch == 0 {
                    1
                } else if ch == 1 {
                    self.get_bits(4) as i32 + 3
                } else {
                    self.get_bits(CBIT as u16) as i32 + 20
                };
                while count > 0 {
                    if idx >= NC {
                        self.bad = true;
                        return;
                    }
                    self.c_len[idx] = 0;
                    idx += 1;
                    count -= 1;
                }
            } else {
                self.c_len[idx] = (ch - 2) as u8;
                idx += 1;
            }
        }
        while idx < NC {
            self.c_len[idx] = 0;
            idx += 1;
        }
        let lens = self.c_len;
        if !make_table(
            &mut self.left,
            &mut self.right,
            &lens,
            NC,
            12,
            &mut self.c_table,
        ) {
            self.bad = true;
        }
    }

    fn decode_p(&mut self) -> u32 {
        let val = decode_symbol(
            &self.pt_table,
            8,
            MAXNP as u16,
            self.bit_buf,
            &self.left,
            &self.right,
        ) as u32;
        self.fill_buf(self.pt_len[val as usize] as u16);
        if val > 1 {
            if val > 19 {
                self.bad = true;
                return 0;
            }
            (1u32 << (val - 1)) + self.get_bits((val - 1) as u16)
        } else {
            val
        }
    }

    fn decode_c(&mut self) -> u16 {
        if self.block_size == 0 {
            self.block_size = self.get_bits(16) as u16;
            if self.block_size == 0 {
                self.bad = true;
                return 0;
            }
            if !self.read_pt_len(NT, TBIT as u16, 3) {
                self.bad = true;
                return 0;
            }
            self.read_c_len();
            if self.bad {
                return 0;
            }
            if !self.read_pt_len(MAXNP, PBIT as u16, u16::MAX) {
                self.bad = true;
                return 0;
            }
        }
        self.block_size -= 1;
        let sym = decode_symbol(
            &self.c_table,
            12,
            NC as u16,
            self.bit_buf,
            &self.left,
            &self.right,
        );
        self.fill_buf(self.c_len[sym as usize] as u16);
        sym
    }

    // the match-copy loop keeps an explicit source counter that wraps with the
    // output position; an iterator range would hide the wrap
    #[allow(clippy::explicit_counter_loop)]
    fn decode(mut self) -> Result<Vec<u8>, String> {
        self.fill_buf(32);
        while self.out_buf < self.orig_size {
            let ch = self.decode_c();
            if self.bad {
                return Err("Tiano: bad Huffman table".to_string());
            }
            if ch < 256 {
                self.dst[self.out_buf] = ch as u8;
                self.out_buf += 1;
            } else {
                let match_len = ch as usize - 253;
                let dist = self.decode_p() as usize;
                if self.bad {
                    return Err("Tiano: bad position code".to_string());
                }
                // data_idx walks wrapping source positions; an iterator range
                // would obscure the wrap, so the counter loop stays (allowed below)
                let mut data_idx = self.out_buf.wrapping_sub(dist).wrapping_sub(1);
                for _ in 0..match_len {
                    if self.out_buf >= self.orig_size {
                        break;
                    }
                    if data_idx >= self.orig_size {
                        return Err("Tiano: match position out of range".to_string());
                    }
                    let b = self.dst[data_idx];
                    self.dst[self.out_buf] = b;
                    self.out_buf += 1;
                    data_idx += 1;
                }
            }
        }
        Ok(self.dst)
    }
}

pub fn decompress(src: &[u8]) -> Result<Vec<u8>, String> {
    if src.len() < 8 {
        return Err("Tiano: input too short".to_string());
    }
    let comp_size = u32::from_le_bytes(src[0..4].try_into().unwrap()) as usize;
    let orig_size = u32::from_le_bytes(src[4..8].try_into().unwrap()) as usize;
    if src.len() < comp_size + 8 {
        return Err("Tiano: compressed size exceeds buffer".to_string());
    }
    if orig_size == 0 {
        return Ok(Vec::new());
    }
    if orig_size > 64 * 1024 * 1024 {
        return Err("Tiano: original size too large".to_string());
    }
    Decoder::new(&src[8..8 + comp_size], orig_size).decode()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_through_decoder() {
        for n in [100usize, 1000, 5000, 10000, 16000, 20000, 70000] {
            let data: Vec<u8> = (0..n).map(|i| ((i * 37 + (i / 97)) % 251) as u8).collect();
            let blob = compress(&data);
            let out = decompress(&blob).unwrap();
            assert_eq!(out, data, "n={n}");
        }
    }

    #[test]
    fn round_trips_long_runs() {
        let data = vec![0xffu8; 70000];
        let blob = compress(&data);
        let out = decompress(&blob).unwrap();
        assert_eq!(out, data);
    }

    #[test]
    fn round_trips_mixed_random() {
        let mut seed = 0x1234_5678u32;
        let mut data = Vec::new();
        for i in 0..50000usize {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            if i % 4 == 0 {
                data.push((seed >> 24) as u8);
            } else {
                data.push((i / 7) as u8);
            }
        }
        let blob = compress(&data);
        let out = decompress(&blob).unwrap();
        assert_eq!(out, data);
    }

    #[test]
    fn decodes_known_vectors() {
        let single_a = [
            0x08, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x04, 0x10,
            0x00, 0x00,
        ];
        assert_eq!(decompress(&single_a).unwrap(), b"A");
        let hello = [
            0x19, 0x00, 0x00, 0x00, 0x0d, 0x00, 0x00, 0x00, 0x00, 0x0d, 0x3a, 0x51, 0x8d, 0x1c,
            0xf8, 0x19, 0x4b, 0xdc, 0x07, 0x9b, 0x99, 0xd9, 0x3f, 0x0c, 0x10, 0x01, 0xac, 0x26,
            0x57, 0x4f, 0x15, 0x80, 0x00,
        ];
        assert_eq!(decompress(&hello).unwrap(), b"Hello, World!");
        let zeros32 = [
            0x0b, 0x00, 0x00, 0x00, 0x20, 0x00, 0x00, 0x00, 0x00, 0x02, 0x20, 0x04, 0x31, 0xd0,
            0xb6, 0x63, 0x40, 0x04, 0x00,
        ];
        assert_eq!(decompress(&zeros32).unwrap(), vec![b'A'; 32]);
    }

    #[test]
    fn file_round_trip() {
        let Ok(path) = std::env::var("TIANO_IN") else {
            return;
        };
        let data = std::fs::read(&path).unwrap();
        let t = std::time::Instant::now();
        let blob = compress(&data);
        eprintln!("{} -> {} ({:?})", data.len(), blob.len(), t.elapsed());
        if let Ok(out_path) = std::env::var("TIANO_OUT") {
            std::fs::write(out_path, &blob).unwrap();
        }
        let out = decompress(&blob).unwrap();
        assert_eq!(out, data);
    }

    #[test]
    fn file_decode() {
        let Ok(path) = std::env::var("TIANO_DEC") else {
            return;
        };
        let blob = std::fs::read(path).unwrap();
        let out = decompress(&blob).unwrap();
        eprintln!("decoded {}", out.len());
    }
}
