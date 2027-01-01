//! What the headers of C, POSIX and the usual systems declare: `libc.txt`, collected from
//! those of macOS, musl and Android. A name is listed with every header that brings it.

use crate::facts::{Name, name};
use rustc_hash::{FxHashMap, FxHashSet};
use std::sync::LazyLock;

struct Table {
    headers: FxHashMap<&'static str, u16>,
    names: FxHashMap<Name, u32>,
    groups: Vec<Box<[u16]>>,
}

static TABLE: LazyLock<Table> = LazyLock::new(|| {
    let mut t = Table { headers: FxHashMap::default(), names: FxHashMap::default(), groups: vec![] };
    let mut lines = include_str!("libc.txt").lines();
    let heads = lines.next().unwrap_or("").split(' ').skip(1);
    t.headers.extend(heads.enumerate().map(|(i, h)| (h, i as u16)));
    for l in lines {
        let mut words = l.split(' ');
        let group = words.next().unwrap_or("").split(',').filter_map(|n| n.parse().ok()).collect();
        t.groups.push(group);
        t.names.extend(words.map(|w| (name(w), t.groups.len() as u32 - 1)));
    }
    t
});

/// Headers of the C++ library.
const CPP: &str = " algorithm any array atomic barrier bit bitset cassert cctype cerrno cfenv cfloat charconv chrono cinttypes \
climits clocale cmath codecvt compare complex concepts condition_variable coroutine csetjmp csignal cstdarg cstddef cstdint \
cstdio cstdlib cstring ctgmath ctime cuchar cwchar cwctype deque exception execution expected filesystem format forward_list \
fstream functional future generator initializer_list iomanip ios iosfwd iostream istream iterator latch limits list locale map \
mdspan memory memory_resource mutex new numbers numeric optional ostream print queue random ranges ratio regex scoped_allocator \
semaphore set shared_mutex source_location span spanstream sstream stack stacktrace stdexcept stdfloat stop_token streambuf \
string string_view strstream syncstream system_error thread tuple type_traits typeindex typeinfo unordered_map unordered_set \
utility valarray variant vector version cxxabi.h ";

/// Known to some C library, though not to those the list was made from.
const MORE: &str = " fcloseall strdupa strndupa mempcpy wmempcpy rawmemchr canonicalize_file_name program_invocation_name \
program_invocation_short_name get_current_dir_name secure_getenv getauxval error error_at_line on_exit cfmakeraw register_printf_function \
fgets_unlocked fputs_unlocked fread_unlocked fwrite_unlocked feof_unlocked ferror_unlocked cookie_io_functions_t fopencookie funopen \
strlcpy strlcat strtonum reallocarray recallocarray freezero pledge unveil setproctitle arc4random arc4random_buf arc4random_uniform \
getprogname setprogname getentropy explicit_bzero timingsafe_bcmp timingsafe_memcmp gettid tgkill environ closefrom getdtablesize \
qsort_r qsort_s memset_s alloca min max stricmp strnicmp _stricmp _strnicmp snprintf vsnprintf strsep stpcpy stpncpy \
WINVER ssize_t off64_t lseek64 fseeko64 ftello64 stat64 fstat64 lstat64 open64 uint u_int u_char ulong ushort caddr_t ";

/// `stdio.h` -> its number, for those whose names are listed.
pub fn header(path: &str) -> Option<u16> {
    TABLE.headers.get(path.strip_suffix(".h")?).copied()
}

pub fn is_known(path: &str) -> bool {
    header(path).is_some() || is_cpp(path) || is_of_compiler(path)
}

/// Instructions of a processor as functions: what they declare can be told by its look.
pub fn is_of_compiler(path: &str) -> bool {
    const HEADS: &str = " intrin.h x86intrin.h x86gprintrin.h ia32intrin.h arm_neon.h arm_sve.h arm_sme.h arm_acle.h arm_fp16.h arm64_neon.h arm64intr.h armintr.h \
wasm_simd128.h altivec.h riscv_vector.h riscv_bitmanip.h riscv_crypto.h cet.h cpuid.h s390intrin.h vecintrin.h intrinsics.h msa.h lsxintrin.h lasxintrin.h ";
    !path.is_empty() && HEADS.contains(&format!(" {path} ")) || path.ends_with("mmintrin.h")
}

/// `vld1q_u8`, `uint8x16_t`, `vec_xl`: from one of those.
fn is_instruction(word: &str) -> bool {
    let wide = |w: &str| ["8", "16", "32", "64"].iter().any(|n| w.ends_with(n));
    let short = word.starts_with('_') && word.contains(|c: char| c.is_ascii_digit()) || word.starts_with("_mm");
    let lanes = |w: &str| {
        w.strip_suffix("_t").and_then(|w| w.split_once('x')).is_some_and(|(a, b)| wide(a) && b.starts_with(|c: char| c.is_ascii_digit()))
    };
    short
        || ["vec_", "wasm_", "v128", "cpuid", "HWCAP_", "HWCAP2_"].iter().any(|p| word.starts_with(p))
        || word.starts_with(['v', 's']) && word.contains('_') && (wide(word) || word.ends_with("_t"))
        || lanes(word)
}

/// Headers of test libraries: what they bring are macros, and names in spaces of their own.
pub fn is_for_tests(path: &str) -> bool {
    ["catch2/", "gtest/", "gmock/", "doctest/", "benchmark/benchmark.h", "boost/test/"].iter().any(|p| path.starts_with(p))
        || ["catch.hpp", "doctest.h", "catch_amalgamated.hpp"].contains(&path)
}

pub fn is_cpp(path: &str) -> bool {
    !path.is_empty() && CPP.contains(&format!(" {path} "))
}

/// Does the C++ library have `n` in `std`? `std.txt` is what that of macOS has, up to C++26.
pub fn is_std(n: Name) -> bool {
    const MORE: &str = "generator spanstream stacktrace stacktrace_entry flat_map flat_set flat_multimap flat_multiset move_only_function \
copyable_function function_ref inplace_vector hive submdspan print println start_lifetime_as float16_t float32_t float64_t text_encoding \
simd indirect polymorphic execution latch barrier osyncstream format_to out_ptr inout_ptr tr1 experimental";
    static ALL: LazyLock<FxHashSet<Name>> =
        LazyLock::new(|| include_str!("std.txt").split_whitespace().chain(MORE.split_whitespace()).map(name).collect());
    ALL.contains(&n)
}

/// Of a name of `std`, the headers that may bring it in any of the three libraries there are, by their
/// bits, and the one that says it does: `std_headers.txt`, made by `bench/c/std_headers.py`.
pub fn std_from(n: Name) -> Option<(u128, &'static str)> {
    STD_HEADERS.1.get(&n).copied()
}

/// The bit of a header of the C++ library. One that is not in the list may bring anything.
pub fn std_bit(path: &str) -> u128 {
    STD_HEADERS.0.get(path).copied().unwrap_or(u128::MAX)
}

type StdHeaders = (FxHashMap<&'static str, u128>, FxHashMap<Name, (u128, &'static str)>);

static STD_HEADERS: LazyLock<StdHeaders> = LazyLock::new(|| {
    let mut lines = include_str!("std_headers.txt").lines();
    let heads = lines.next().unwrap_or("").split(' ').enumerate().map(|(i, h)| (h, 1 << i)).collect();
    let mut names = FxHashMap::default();
    for l in lines {
        let mut w = l.split(' ');
        let bits = u128::from_str_radix(w.next().unwrap_or(""), 16).unwrap_or(u128::MAX);
        let head = w.next().unwrap_or("");
        names.extend(w.map(|n| (name(n), (bits, head))));
    }
    (heads, names)
});

/// Headers of C that are more in C++: some library puts what they have into `std` too.
pub fn is_both(h: u16) -> bool {
    ["stdlib.h", "math.h", "complex.h", "fenv.h", "tgmath.h", "stdatomic.h"].iter().any(|p| header(p) == Some(h))
}

/// The headers that bring `n`, if one of them does.
pub fn sources(n: Name) -> Option<&'static [u16]> {
    TABLE.names.get(&n).map(|g| &TABLE.groups[*g as usize][..])
}

/// `__foo` and `_Foo` are for compilers and systems alone.
fn is_kept(word: &str) -> bool {
    word.strip_prefix('_').is_some_and(|w| w.starts_with(|c: char| c == '_' || c.is_ascii_uppercase()))
}

/// May a system's own header declare `word`?
pub fn may_have(word: &str) -> bool {
    let known = |w: &str| sources(name(w)).is_some() || MORE.contains(&format!(" {w} "));
    // `_popen`: the same, on Windows.
    is_kept(word) || is_instruction(word) || word.ends_with("_np") || known(word) || word.strip_prefix('_').is_some_and(known)
}

/// The header a person would take for it.
pub fn usual(n: Name) -> Option<&'static str> {
    let first = *sources(n)?.first()?;
    TABLE.headers.iter().find(|h| *h.1 == first).map(|h| *h.0)
}
