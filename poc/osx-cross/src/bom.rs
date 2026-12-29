//! Writes the `Bom` (bill of materials) of a component package: what Installer records in its receipt and what
//! `lsbom`/`pkgutil --files` list. Apple never documented the format; the layout is known from bomutils and apple-bom.
//! apple-bom can only write a single path block, so a package with many files needs this writer.
use std::io::Read;

const PATHS_PER_BLOCK: usize = 256;
/// What fits in a tree with one level of 4096-byte index blocks above the leaves. More would need another level.
pub const MAX_PATHS: usize = 510 * PATHS_PER_BLOCK;

pub enum Kind {
    Dir,
    File { size: u32, cksum: u32 },
    Link { target: String },
}

/// One path. `parent` is the index of the parent entry; the root (".") comes first and is its own parent.
pub struct Entry {
    pub parent: usize,
    pub name: String,
    pub mode: u16,
    pub mtime: u32,
    pub kind: Kind,
}

/// The POSIX `cksum` CRC, which is what a BOM stores per file.
pub struct Cksum {
    crc: u32,
    pub len: u64,
}

impl Cksum {
    pub fn new() -> Self {
        Cksum { crc: 0, len: 0 }
    }

    fn step(&mut self, b: u8) {
        const TABLE: [u32; 256] = {
            let mut t = [0u32; 256];
            let mut i = 0;
            while i < 256 {
                let mut c = (i as u32) << 24;
                let mut k = 0;
                while k < 8 {
                    c = if c & 0x8000_0000 != 0 {
                        (c << 1) ^ 0x04c1_1db7
                    } else {
                        c << 1
                    };
                    k += 1;
                }
                t[i] = c;
                i += 1;
            }
            t
        };
        self.crc = (self.crc << 8) ^ TABLE[((self.crc >> 24) as u8 ^ b) as usize];
    }

    pub fn update(&mut self, data: &[u8]) {
        data.iter().for_each(|b| self.step(*b));
        self.len += data.len() as u64;
    }

    pub fn finish(mut self) -> u32 {
        let mut n = self.len;
        while n > 0 {
            self.step(n as u8);
            n >>= 8;
        }
        !self.crc
    }

    pub fn of(mut r: impl Read) -> std::io::Result<(u32, u64)> {
        let (mut c, mut buf) = (Cksum::new(), vec![0; 1 << 16]);
        loop {
            match r.read(&mut buf)? {
                0 => break,
                n => c.update(&buf[..n]),
            }
        }
        let len = c.len;
        Ok((c.finish(), len))
    }
}

#[derive(Default)]
struct Blocks(Vec<Vec<u8>>);

impl Blocks {
    /// Block ids are 1-based: block 0 is always the null block.
    fn add(&mut self, data: Vec<u8>) -> u32 {
        self.0.push(data);
        self.0.len() as u32
    }

    fn tree(&mut self, child: u32, block_size: u32, count: u32) -> u32 {
        let mut b = b"tree".to_vec();
        [1, child, block_size, count].iter().for_each(|v| b.extend(v.to_be_bytes()));
        b.push(0);
        self.add(b)
    }
}

/// A B-tree node, padded to the block size its tree declares.
fn paths_block(leaf: bool, forward: u32, backward: u32, pairs: &[(u32, u32)], block_size: usize) -> Vec<u8> {
    let mut b = Vec::with_capacity(block_size);
    b.extend((leaf as u16).to_be_bytes());
    b.extend((pairs.len() as u16).to_be_bytes());
    b.extend(forward.to_be_bytes());
    b.extend(backward.to_be_bytes());
    pairs.iter().for_each(|(x, y)| {
        b.extend(x.to_be_bytes());
        b.extend(y.to_be_bytes());
    });
    b.resize(block_size, 0);
    b
}

pub fn write(entries: &[Entry]) -> Vec<u8> {
    let mut blocks = Blocks::default();
    let count = entries.len() as u32;

    let mut info = Vec::new();
    [1u32, count + 1, 0].iter().for_each(|v| info.extend(v.to_be_bytes()));
    let bom_info = blocks.add(info);

    // The tree is keyed by (parent id, name).
    let mut order: Vec<usize> = (0..entries.len()).collect();
    order.sort_by_key(|&i| {
        (
            if i == 0 {
                0
            } else {
                entries[i].parent + 1
            },
            entries[i].name.as_bytes(),
        )
    });

    let mut pairs = Vec::with_capacity(entries.len());
    for i in order {
        let e = &entries[i];
        let (kind, size, sum, link) = match &e.kind {
            Kind::Dir => (2u8, 0, 0, None),
            Kind::File { size, cksum } => (1, *size, *cksum, None),
            Kind::Link { target } => (3, target.len() as u32, Cksum::of(target.as_bytes()).unwrap().0, Some(target)),
        };
        let mut b = vec![kind, 1];
        b.extend(3u16.to_be_bytes()); // architecture: "any"
        b.extend(e.mode.to_be_bytes());
        [0u32, crate::pkg::GID, e.mtime, size].iter().for_each(|v| b.extend(v.to_be_bytes()));
        b.push(1);
        b.extend(sum.to_be_bytes());
        b.extend(link.map_or(0, |l| l.len() as u32 + 1).to_be_bytes());
        if let Some(l) = link {
            b.extend(l.as_bytes());
            b.push(0);
        }
        let record = blocks.add(b);
        let id = i as u32 + 1;
        let pointer = blocks.add([id.to_be_bytes(), record.to_be_bytes()].concat());
        let parent = if i == 0 {
            0
        } else {
            e.parent as u32 + 1
        };
        let mut f = parent.to_be_bytes().to_vec();
        f.extend(e.name.as_bytes());
        f.push(0);
        pairs.push((pointer, blocks.add(f)));
    }

    let leaves = pairs.chunks(PATHS_PER_BLOCK).collect::<Vec<_>>();
    let root = if leaves.len() == 1 {
        blocks.add(paths_block(true, 0, 0, leaves[0], 4096))
    } else {
        let first = blocks.0.len() as u32 + 1;
        let last = first + leaves.len() as u32 - 1;
        let mut children = Vec::new();
        for (n, leaf) in leaves.iter().enumerate() {
            let id = first + n as u32;
            blocks.add(paths_block(
                true,
                if id == last { 0 } else { id + 1 },
                if n == 0 { 0 } else { id - 1 },
                leaf,
                4096,
            ));
            children.push((id, leaf.last().unwrap().1));
        }
        assert!(entries.len() <= MAX_PATHS);
        blocks.add(paths_block(false, 0, 0, &children, 4096))
    };
    let paths = blocks.tree(root, 4096, count);
    let empty = blocks.add(paths_block(true, 0, 0, &[], 4096));
    let hl_index = blocks.tree(empty, 4096, 0);
    let empty = blocks.add(paths_block(true, 0, 0, &[], 128));
    let v_tree = blocks.tree(empty, 128, 0);
    let mut v = Vec::new();
    [1, v_tree, 0].iter().for_each(|x: &u32| v.extend(x.to_be_bytes()));
    v.push(0);
    let v_index = blocks.add(v);
    let empty = blocks.add(paths_block(true, 0, 0, &[], 4096));
    let size64 = blocks.tree(empty, 4096, 0);

    let vars = [
        ("BomInfo", bom_info),
        ("Paths", paths),
        ("HLIndex", hl_index),
        ("VIndex", v_index),
        ("Size64", size64),
    ];
    let mut var_data = (vars.len() as u32).to_be_bytes().to_vec();
    for (name, id) in vars {
        var_data.extend(id.to_be_bytes());
        var_data.push(name.len() as u8);
        var_data.extend(name.as_bytes());
    }

    // header (512 bytes) | blocks | vars | block index | free list
    let mut out = vec![0u8; 512];
    let mut index = (blocks.0.len() as u32 + 1).to_be_bytes().to_vec();
    index.extend([0; 8]);
    for b in &blocks.0 {
        index.extend((out.len() as u32).to_be_bytes());
        index.extend((b.len() as u32).to_be_bytes());
        out.extend(b);
    }
    index.extend(2u32.to_be_bytes());
    index.extend([0; 16]);
    let vars_at = out.len() as u32;
    out.extend(&var_data);
    let index_at = out.len() as u32;
    out.extend(&index);
    out[..8].copy_from_slice(b"BOMStore");
    let header = [1, blocks.0.len() as u32, index_at, index.len() as u32, vars_at, var_data.len() as u32];
    header
        .iter()
        .enumerate()
        .for_each(|(i, v)| out[8 + i * 4..12 + i * 4].copy_from_slice(&v.to_be_bytes()));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cksum_matches_posix() {
        // printf 123456789 | cksum
        assert_eq!(Cksum::of(&b"123456789"[..]).unwrap(), (930766865, 9));
        assert_eq!(Cksum::of(&b""[..]).unwrap().0, 4294967295);
    }

    #[test]
    fn apple_bom_reads_back_every_path_of_a_multi_block_tree() {
        let dir = |parent, name: &str| Entry {
            parent,
            name: name.into(),
            mode: 0o40755,
            mtime: 1,
            kind: Kind::Dir,
        };
        let mut entries = vec![dir(0, "."), dir(0, "A.app")];
        for i in 0..2000 {
            entries.push(Entry {
                parent: 1,
                name: format!("f{i}"),
                mode: 0o100644,
                mtime: 2,
                kind: Kind::File { size: i, cksum: 7 },
            });
        }
        entries.push(Entry {
            parent: 1,
            name: "ln".into(),
            mode: 0o120755,
            mtime: 2,
            kind: Kind::Link { target: "f1".into() },
        });
        let data = write(&entries);
        let paths = apple_bom::ParsedBom::parse(&data).unwrap().paths().unwrap();
        assert_eq!(paths.len(), entries.len());
        assert!(paths.iter().any(|p| p.path() == "./A.app/f1999" && p.size() == 1999));
    }
}
