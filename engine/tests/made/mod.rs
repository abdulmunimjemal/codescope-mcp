//! Class files, jars and a JDK's `lib/modules`, written by hand: tests need no Java.

/// `(flags, name, description, signature)` of a field or function; no signature: `""`.
pub type Part<'a> = (u16, &'a str, &'a str, &'a str);

pub const PUBLIC: u16 = 1;
pub const STATIC: u16 = 8;
pub const INTERFACE: u16 = 0x200;
pub const ABSTRACT: u16 = 0x400;

#[derive(Default, Clone, Copy)]
pub struct Class<'a> {
    pub flags: u16,
    pub name: &'a str,
    pub up: &'a str,
    pub bases: &'a [&'a str],
    pub signature: &'a str,
    pub fields: &'a [Part<'a>],
    pub methods: &'a [Part<'a>],
    /// `(flags, class, simple name)` of what is inside it, or of itself if it is inside another.
    pub inner: &'a [(u16, &'a str, &'a str)],
}

#[derive(Default)]
struct Pool(Vec<u8>, u16);

impl Pool {
    fn put(&mut self, b: &[u8]) -> u16 {
        self.0.extend(b);
        self.1 += 1;
        self.1
    }

    fn text(&mut self, s: &str) -> u16 {
        self.put(&[&[1], &(s.len() as u16).to_be_bytes()[..], s.as_bytes()].concat())
    }

    fn class(&mut self, s: &str) -> u16 {
        let t = self.text(s).to_be_bytes();
        self.put(&[7, t[0], t[1]])
    }
}

impl Class<'_> {
    pub fn bytes(&self) -> Vec<u8> {
        let mut p = Pool::default();
        let mut b: Vec<u8> = vec![];
        let two = |b: &mut Vec<u8>, n: u16| b.extend(n.to_be_bytes());
        // A long number takes two places in the list of constants.
        p.put(&[5, 0, 0, 0, 0, 0, 0, 0, 1]);
        p.1 += 1;
        two(&mut b, self.flags);
        two(&mut b, p.class(self.name));
        two(&mut b, if self.up.is_empty() { 0 } else { p.class(self.up) });
        two(&mut b, self.bases.len() as u16);
        self.bases.iter().for_each(|c| two(&mut b, p.class(c)));
        let signature = |b: &mut Vec<u8>, p: &mut Pool, s: &str| {
            two(b, p.text("Signature"));
            b.extend([0, 0, 0, 2]);
            two(b, p.text(s));
        };
        for parts in [self.fields, self.methods] {
            two(&mut b, parts.len() as u16);
            for (flags, name, says, generic) in parts {
                two(&mut b, *flags);
                two(&mut b, p.text(name));
                two(&mut b, p.text(says));
                two(&mut b, !generic.is_empty() as u16);
                if !generic.is_empty() {
                    signature(&mut b, &mut p, generic);
                }
            }
        }
        two(&mut b, !self.signature.is_empty() as u16 + !self.inner.is_empty() as u16);
        if !self.signature.is_empty() {
            signature(&mut b, &mut p, self.signature);
        }
        if !self.inner.is_empty() {
            two(&mut b, p.text("InnerClasses"));
            b.extend((2 + 8 * self.inner.len() as u32).to_be_bytes());
            two(&mut b, self.inner.len() as u16);
            for (flags, class, name) in self.inner {
                two(&mut b, p.class(class));
                two(&mut b, p.class(class.rsplit_once('$').unwrap().0));
                two(&mut b, p.text(name));
                two(&mut b, *flags);
            }
        }
        [&[0xca, 0xfe, 0xba, 0xbe, 0, 0, 0, 52], &(p.1 + 1).to_be_bytes()[..], &p.0, &b].concat()
    }
}

/// A zip file. Every other entry is packed.
pub fn zip(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    let (mut out, mut list) = (vec![], vec![]);
    for (i, (path, b)) in files.iter().enumerate() {
        let packed = if i % 2 == 0 { miniz_oxide::deflate::compress_to_vec(b, 6) } else { b.clone() };
        let at = out.len() as u32;
        let how = if i % 2 == 0 { 8u16 } else { 0 };
        let mut head = vec![20, 0, 0, 0];
        head.extend(how.to_le_bytes());
        head.extend([0; 8]);
        head.extend((packed.len() as u32).to_le_bytes());
        head.extend((b.len() as u32).to_le_bytes());
        head.extend((path.len() as u16).to_le_bytes());
        head.extend([0, 0]);
        out.extend(b"PK\x03\x04");
        out.extend(&head);
        out.extend(path.as_bytes());
        out.extend(packed);
        list.extend(b"PK\x01\x02\x14\x00");
        list.extend(&head);
        list.extend([0; 10]);
        list.extend(at.to_le_bytes());
        list.extend(path.as_bytes());
    }
    let at = out.len() as u32;
    out.extend(&list);
    out.extend(b"PK\x05\x06\0\0\0\0");
    out.extend([(files.len() as u16).to_le_bytes(); 2].concat());
    out.extend((list.len() as u32).to_le_bytes());
    out.extend(at.to_le_bytes());
    out.extend([0, 0]);
    out
}

pub fn jar(classes: &[Class]) -> Vec<u8> {
    zip(&classes.iter().map(|c| (format!("{}.class", c.name), c.bytes())).collect::<Vec<_>>())
}

/// `lib/modules` with everything in module `java.base`.
pub fn image(classes: &[Class]) -> Vec<u8> {
    let mut strings = vec![0u8];
    let mut say = |s: &str| {
        let at = strings.len() as u32;
        strings.extend(s.as_bytes());
        strings.push(0);
        at
    };
    let base = say("java.base");
    // Whole name, its parts, what is in it.
    let mut all: Vec<(String, [u32; 4], Vec<u8>)> = vec![];
    for c in classes {
        let (package, name) = c.name.rsplit_once('/').unwrap();
        all.push((format!("/java.base/{}.class", c.name), [base, say(package), say(name), say("class")], c.bytes()));
        let package = package.replace('/', ".");
        let whole = format!("/packages/{package}");
        if all.iter().all(|a| a.0 != whole) {
            all.push((whole, [say("packages"), 0, say(&package), 0], [0u32.to_le_bytes(), base.to_le_bytes()].concat()));
        }
    }
    let len = all.len() as u32;
    let slot = |s: &str, seed: u32| (s.bytes().fold(seed, |h, b| h.wrapping_mul(0x0100_0193) ^ b as u32) & 0x7fff_ffff) % len;
    let mut groups: Vec<Vec<usize>> = vec![vec![]; len as usize];
    all.iter().enumerate().for_each(|(i, a)| groups[slot(&a.0, 0x0100_0193) as usize].push(i));
    let mut order: Vec<usize> = (0..groups.len()).collect();
    order.sort_by_key(|g| std::cmp::Reverse(groups[*g].len()));
    let mut turn = vec![0i32; len as usize];
    let mut at: Vec<Option<usize>> = vec![None; len as usize];
    for g in order {
        match groups[g][..] {
            [] => {}
            [one] => {
                let free = at.iter().position(|a| a.is_none()).unwrap();
                at[free] = Some(one);
                turn[g] = -1 - free as i32;
            }
            _ => {
                let fits = |seed: &u32| {
                    let mut to: Vec<u32> = groups[g].iter().map(|i| slot(&all[*i].0, *seed)).collect();
                    to.sort_unstable();
                    to.windows(2).all(|w| w[0] != w[1]) && to.iter().all(|t| at[*t as usize].is_none())
                };
                let seed = (1..10_000_000).find(fits).unwrap();
                groups[g].iter().for_each(|i| at[slot(&all[*i].0, seed) as usize] = Some(*i));
                turn[g] = seed as i32;
            }
        }
    }
    let (mut places, mut offsets, mut contents) = (vec![0u8], vec![], vec![]);
    for i in at {
        let (_, parts, body) = &all[i.unwrap()];
        offsets.push(places.len() as u32);
        let numbers = parts.iter().copied().chain([contents.len() as u32, 0, body.len() as u32]);
        for (kind, n) in numbers.enumerate() {
            places.push((kind as u8 + 1) << 3 | 3);
            places.extend(n.to_be_bytes());
        }
        places.push(0);
        contents.extend(body);
    }
    let head = [0xcafe_dada, 1 << 16, 0, len, len, places.len() as u32, strings.len() as u32];
    let table = turn.iter().map(|t| *t as u32).chain(offsets);
    let mut out: Vec<u8> = head.into_iter().chain(table).flat_map(u32::to_le_bytes).collect();
    [&mut places, &mut strings, &mut contents].into_iter().for_each(|b| out.append(b));
    out
}
