//! Headers of other systems and of well-known libraries, which are rarely on the machine: `outside.bin`,
//! made by `bench/c/outside.py`. It can tell that a name is in none of them, which is what counts:
//! a name that only `windows.h` could have is no mistake, and one that not even it has is.

use std::sync::LazyLock;

static RAW: &[u8] = include_bytes!("outside.bin");
const WORDS: u64 = 5;

struct Table {
    heads: Vec<u32>,
    /// What a macro puts before and after a word it is given.
    made: Vec<(&'static str, &'static str)>,
    words: &'static [u8],
}

static TABLE: LazyLock<Table> = LazyLock::new(|| {
    let number = |b: &[u8]| u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
    let (n, m) = (number(RAW) as usize * 4, number(&RAW[4..]) as usize);
    let (heads, rest) = RAW[8..].split_at(n);
    let (made, words) = rest.split_at(m);
    let made = std::str::from_utf8(made).unwrap_or("").split_whitespace().filter_map(|w| w.split_once('*')).collect();
    Table { heads: heads.chunks_exact(4).map(number).collect(), made, words }
});

fn hash(s: &str) -> u64 {
    let h = s.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3));
    let h = (h ^ h >> 32).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    h ^ h >> 29
}

/// Is it one whose names are all in the list?
pub fn is_known(path: &str) -> bool {
    // All of boost is in a space of its own, but for its macros.
    // `<QString>` of Qt says no more than `qstring.h`.
    let last = path.rsplit('/').next().unwrap_or(path);
    let qt = last.starts_with('Q') && !last.contains('.') && last[1..].starts_with(|c: char| c.is_ascii_uppercase() || c == 't');
    path.starts_with("boost/") || qt || TABLE.heads.binary_search(&(hash(&path.to_ascii_lowercase()) as u32)).is_ok()
}

/// Does one of them say `word`, or have a macro that makes it? At times yes for one that none does,
/// never no for one that is there.
pub fn may_have(word: &str) -> bool {
    let middle = |(a, b): &(&str, &str)| word.strip_prefix(a).and_then(|w| w.strip_suffix(b)).is_some_and(|w| w.len() > 1 && says(w));
    word.starts_with("BOOST_") || word == "boost" || says(word) || TABLE.made.iter().any(middle)
}

/// A file for one system, by its path: what that one's headers have need not be what they have elsewhere.
pub fn is_for_one(path: &str) -> bool {
    const ALL: &str = " windows win32 win64 win msvc mingw cygwin openbsd netbsd freebsd dragonfly bsd sunos solaris illumos aix hpux haiku qnx \
vxworks fuchsia zircon emscripten wasi wasm darwin macos osx ios apple android linux hurd os2 os390 zos ibmi amigaos beos ";
    path.to_ascii_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).any(|w| !w.is_empty() && ALL.contains(&format!(" {w} ")))
}

fn says(word: &str) -> bool {
    let h = hash(word);
    let (a, b) = (h & 0xffff_ffff, h >> 32 | 1);
    let bits = TABLE.words;
    word.len() < 3
        || !word.is_ascii()
        || (0..WORDS).all(|i| {
            let x = (a + i * b) % (bits.len() as u64 * 8);
            bits[x as usize / 8] >> (x % 8) & 1 == 1
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_windows_and_openssl() {
        assert!(is_known("windows.h") && is_known("Windows.h") && is_known("openssl/ssl.h") && is_known("CoreFoundation/CoreFoundation.h"));
        assert!(!is_known("config.h") && !is_known("my/own.h"));
        for w in [
            "CreateFileW",
            "WSAStartup",
            "SSL_CTX_new",
            "CFRelease",
            "epoll_event",
            "curl_easy_init",
            "INVALID_HANDLE_VALUE",
            "X509_free",
            "sk_GENERAL_NAME_num",
        ] {
            assert!(may_have(w), "{w}");
        }
        for w in ["set_socket_opt_implementation", "write_u_escapes_now", "GMOCK_DECLARE_stringy", "my_own_thing_here"] {
            assert!(!may_have(w), "{w}");
        }
    }
}
