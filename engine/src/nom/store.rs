//! Where compiled classes are kept: jars, and the `lib/modules` file of a JDK. Only
//! the list of what is in them is read at first; a class is unpacked when asked for.
//! Nothing here is trusted: whatever does not add up is not there.

use memmap2::Mmap;
use miniz_oxide::inflate::decompress_to_vec_with_limit;
use rustc_hash::FxHashMap;
use std::borrow::Cow;
use std::path::Path;

/// More than any class a compiler writes.
const MAX_CLASS: usize = 32 << 20;

fn u2(b: &[u8], at: usize) -> Option<usize> {
    Some(u16::from_le_bytes(b.get(at..at.checked_add(2)?)?.try_into().ok()?) as usize)
}

fn u4(b: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_le_bytes(b.get(at..at.checked_add(4)?)?.try_into().ok()?) as usize)
}

fn u8_(b: &[u8], at: usize) -> Option<usize> {
    usize::try_from(u64::from_le_bytes(b.get(at..at.checked_add(8)?)?.try_into().ok()?)).ok()
}

fn slice(b: &[u8], at: usize, len: usize) -> Option<&[u8]> {
    b.get(at..at.checked_add(len)?)
}

fn map(p: &Path) -> Option<Mmap> {
    let f = std::fs::File::open(p).ok()?;
    // SAFETY: the file is only read, and every access is checked against its length. Tools
    // that update a jar write a new one and put it in the old one's place.
    unsafe { Mmap::map(&f) }.ok()
}

/// What a class goes by in the lists here: `java/util/Map$Entry`.
pub fn hash(class: &str) -> u64 {
    crate::facts::name(class)
}

/// A zip file of classes.
pub struct Jar {
    data: Mmap,
    /// Class -> where its entry in the list of contents is.
    pub classes: Vec<(u64, u32)>,
    /// Those of them that are not inside another.
    pub tops: Vec<u64>,
}

impl Jar {
    pub fn open(p: &Path) -> Option<Jar> {
        let data = map(p)?;
        let (classes, tops) = list(&data)?;
        Some(Jar { data, classes, tops })
    }

    pub fn read(&self, entry: u32) -> Option<Cow<'_, [u8]>> {
        let (b, e) = (&self.data[..], entry as usize);
        let (how, packed, size, at) = (u2(b, e + 10)?, u4(b, e + 20)?, u4(b, e + 24)?, u4(b, e + 42)?);
        let start = at.checked_add(30)?.checked_add(u2(b, at.checked_add(26)?)?)?.checked_add(u2(b, at.checked_add(28)?)?)?;
        let body = slice(b, start, packed).filter(|_| b[at..].starts_with(b"PK\x03\x04"))?;
        match how {
            0 => Some(body.into()),
            8 if size <= MAX_CLASS => Some(decompress_to_vec_with_limit(body, size).ok()?.into()),
            _ => None,
        }
    }
}

type Listed = (Vec<(u64, u32)>, Vec<u64>);

/// The list of contents at the end of a zip file.
fn list(b: &[u8]) -> Option<Listed> {
    // Only a comment of at most 64 KB can come after it.
    let from = b.len().saturating_sub(65_557);
    let end = from + b.get(from..)?.windows(4).rposition(|w| w == b"PK\x05\x06")?;
    let (mut size, mut at) = (u4(b, end + 12)?, u4(b, end + 16)?);
    if at == 0xffff_ffff || size == 0xffff_ffff {
        let there = u8_(b, end.checked_sub(20)?.checked_add(8)?)?;
        (size, at) = (u8_(b, there.checked_add(40)?)?, u8_(b, there.checked_add(48)?)?);
    }
    let stop = at.checked_add(size)?.min(b.len());
    let (mut classes, mut tops) = (vec![], vec![]);
    while at < stop && b.get(at..)?.starts_with(b"PK\x01\x02") {
        let (name, extra, note) = (u2(b, at + 28)?, u2(b, at + 30)?, u2(b, at + 32)?);
        let path = slice(b, at + 46, name)?;
        if let Some(class) = path.strip_suffix(b".class")
            && !class.starts_with(b"META-INF/")
            && let Ok(class) = std::str::from_utf8(class)
        {
            let h = hash(class);
            classes.push((h, u32::try_from(at).ok()?));
            if !class.contains('$') {
                tops.push(h);
            }
        }
        at += 46 + name + extra + note;
    }
    Some((classes, tops))
}

/// The classes of Java itself.
pub enum Jdk {
    Image(Image),
    /// Java 8: `rt.jar` and those beside it.
    Jars(Vec<Jar>, FxHashMap<u64, (u32, u32)>),
}

impl Jdk {
    pub fn open(home: &Path) -> Option<Jdk> {
        if let Some(i) = Image::open(&home.join("lib/modules")) {
            return Some(Jdk::Image(i));
        }
        let lib = [home.join("jre/lib"), home.join("lib")].into_iter().find(|l| l.join("rt.jar").is_file())?;
        let jars: Vec<Jar> = ["rt.jar", "jce.jar", "jsse.jar"].iter().filter_map(|j| Jar::open(&lib.join(j))).collect();
        let all = jars.iter().enumerate().flat_map(|(i, j)| j.classes.iter().map(move |c| (c.0, (i as u32, c.1)))).collect();
        Some(Jdk::Jars(jars, all))
    }

    pub fn has(&self, class: &str) -> bool {
        match self {
            Jdk::Image(i) => i.place(class).is_some(),
            Jdk::Jars(_, all) => all.contains_key(&hash(class)),
        }
    }

    pub fn read(&self, class: &str) -> Option<Cow<'_, [u8]>> {
        match self {
            Jdk::Image(i) => i.read(class),
            Jdk::Jars(jars, all) => {
                let (j, e) = *all.get(&hash(class))?;
                jars.get(j as usize)?.read(e)
            }
        }
    }
}

/// `lib/modules`: a table that says at once where something is, given its whole name.
pub struct Image {
    data: Mmap,
    /// How many places the table has.
    len: usize,
    places: usize,
    strings: usize,
    contents: usize,
}

const HEAD: usize = 28;
const PRIME: u32 = 0x0100_0193;

/// What is said of one thing in an [`Image`]: numbers by kind.
#[derive(Default, Clone, Copy)]
struct Place([u64; 8]);

const MODULE: usize = 1;
const PARENT: usize = 2;
const BASE: usize = 3;
const ENDING: usize = 4;
const OFFSET: usize = 5;
const PACKED: usize = 6;
const SIZE: usize = 7;

impl Image {
    fn open(p: &Path) -> Option<Image> {
        let data = map(p)?;
        if u4(&data, 0)? != 0xcafe_dada {
            return None;
        }
        let (len, places, strings) = (u4(&data, 16)?, u4(&data, 20)?, u4(&data, 24)?);
        let at = HEAD.checked_add(len.checked_mul(8)?)?;
        let i = Image { len, places: at, strings: at.checked_add(places)?, contents: at.checked_add(places)?.checked_add(strings)?, data };
        (i.contents <= i.data.len() && len > 0 && i.read("java/lang/Object").is_some()).then_some(i)
    }

    fn text(&self, at: u64) -> &[u8] {
        let all = &self.data[self.strings..self.contents];
        let s = usize::try_from(at).ok().and_then(|a| all.get(a..)).unwrap_or(b"");
        &s[..s.iter().position(|c| *c == 0).unwrap_or(0)]
    }

    /// Where `/module/parent/base.ending` is.
    fn find(&self, path: &[&str]) -> Option<Place> {
        let hash = |seed: u32| path.iter().flat_map(|p| p.bytes()).fold(seed, |h, b| h.wrapping_mul(PRIME) ^ b as u32) & 0x7fff_ffff;
        let first = u4(&self.data, HEAD + hash(PRIME) as usize % self.len * 4)? as u32 as i32;
        let at = match first {
            0 => return None,
            n if n > 0 => hash(n as u32) as usize % self.len,
            n => (-1 - n) as usize,
        };
        let at = self.places.checked_add(u4(&self.data, HEAD.checked_add(self.len.checked_add(at)?.checked_mul(4)?)?)?)?;
        let mut said = self.data.get(at..self.strings)?.iter();
        let mut p = Place::default();
        loop {
            let b = *said.next()?;
            let kind = (b >> 3) as usize;
            if kind == 0 {
                break;
            }
            let mut n = 0u64;
            for _ in 0..(b & 7) + 1 {
                n = n << 8 | *said.next()? as u64;
            }
            *p.0.get_mut(kind)? = n;
        }
        // Anything has a place in the table, also what is not there.
        let [module, parent, base, ending] = [MODULE, PARENT, BASE, ENDING].map(|k| self.text(p.0[k]));
        let and = |s: &[u8], mark: &'static [u8]| if s.is_empty() { b"" } else { mark };
        let whole = [b"/", module, b"/", parent, and(parent, b"/"), base, and(ending, b"."), ending];
        whole.iter().flat_map(|p| p.iter()).eq(path.iter().flat_map(|p| p.as_bytes())).then_some(p)
    }

    fn body(&self, p: &Place) -> Option<Cow<'_, [u8]>> {
        let at = self.contents.checked_add(usize::try_from(p.0[OFFSET]).ok()?)?;
        let (packed, size) = (usize::try_from(p.0[PACKED]).ok()?, usize::try_from(p.0[SIZE]).ok()?);
        if packed == 0 {
            return Some(slice(&self.data, at, size)?.into());
        }
        // `jlink --compress`: a head for each way it was packed, the last one first.
        let b = slice(&self.data, at, packed)?;
        let how = self.text(u4(b, 20)? as u64);
        let (inner, size) = (slice(b, 29, u8_(b, 4)?)?, u8_(b, 12)?);
        if u4(b, 0)? != 0xcafe_fafa || how != b"zip" || size > MAX_CLASS {
            return None;
        }
        Some(miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(inner, size).ok()?.into())
    }

    /// The place of a class, in whichever module has its package.
    fn place(&self, class: &str) -> Option<Place> {
        let (package, _) = class.rsplit_once('/')?;
        let package = package.replace('/', ".");
        let said = self.body(&self.find(&["/packages/", &package])?)?;
        said.chunks_exact(8).take(64).find_map(|m| {
            let module = std::str::from_utf8(self.text(u4(m, 4)? as u64)).ok()?;
            self.find(&["/", module, "/", class, ".class"])
        })
    }

    fn read(&self, class: &str) -> Option<Cow<'_, [u8]>> {
        self.body(&self.place(class)?)
    }
}
