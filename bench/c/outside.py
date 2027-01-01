"""Makes `src/c/outside.bin`: which headers of other systems and well-known libraries there are, and every
word they say. Only the words' hashes are kept, in a filter that may say "yes" for a word that is not
there and never "no" for one that is. So a name that it does not have is in none of these headers.

  python3 -I outside.py DIR SDK OUT     DIR: clones by name, SDK: that of macOS"""
import array, collections, math, os, re, sys

DIR, SDK, OUT = sys.argv[1:4]
# Where each one's own folder starts, as `#include <...>` counts it.
ROOTS = {
    "mingw-w64": ["mingw-w64-headers/include", "mingw-w64-headers/crt", "mingw-w64-headers/ddk/include/ddk"],
    "linux": ["include/uapi", "arch/x86/include/uapi", "arch/arm64/include/uapi"],
    "zstd": ["lib", "lib/legacy"], "lz4": ["lib"], "xz": ["src/liblzma/api"], "brotli": ["c/include"],
    "mbedtls": ["include", "tf-psa-crypto/include"], "freebsd-src": ["sys", "include"], "emscripten": ["system/include"],
    "libpng": [""], "libjpeg-turbo": ["", "src"], "glib": ["", "glib", "gobject", "gio"], "OpenGL-Registry": ["api"], "EGL-Registry": ["api"],
    "OpenCL-Headers": [""], "libusb": ["libusb"], "pcre2": ["src"], "systemd": ["src"], "FFmpeg": [""], "cpython": ["Include"], "lua": [""],
    "nghttp2": ["lib/includes"], "libwebp": ["src"], "gperftools": ["src"], "numactl": [""], "liburing": ["src/include"],
    "wolfssl": [""], "platform_frameworks_native": ["include", "opengl/include"], "platform_bionic": ["libc/include"],
    "platform_system_logging": ["liblog/include"], "abseil-cpp": [""], "glog": ["src"], "protobuf": ["src"], "Catch2": ["src"],
    "googletest": ["googletest/include", "googlemock/include"], "opencv": [f"modules/{m}/include" for m in
    "core imgproc imgcodecs videoio highgui video calib3d features2d objdetect dnn ml flann photo stitching".split()],
    "qtbase": [f"src/{m}{x}" for m in "corelib gui widgets network sql testlib".split() for x in
    ("", "/global", "/kernel", "/io", "/tools", "/text", "/thread", "/serialization", "/time", "/image", "/painting", "/widgets", "/dialogs", "/itemviews")],
    "librdkafka": ["src"], "postgres": ["src/interfaces/libpq", "src/include"], "cJSON": [""], "jansson": ["src"], "libarchive": ["libarchive"],
    "libsodium": ["src/libsodium/include"], "hiredis": [""], "zlib": [""], "alsa-lib": ["include"],
}
# As others put them in a folder of their own.
ALSO = {"libusb": "libusb-1.0/", "SDL": "SDL3/", "cJSON": "cjson/", "hiredis": "hiredis/", "librdkafka": "librdkafka/", "alsa-lib": "alsa/",
        "freetype": "freetype2/", "libpng": "libpng16/", "cpython": "python3/", "glib": "glib-2.0/"}
# These could be anyone's.
ANY = {"config.h", "version.h", "common.h", "types.h", "util.h", "utils.h", "error.h", "errors.h", "debug.h", "log.h", "buffer.h", "list.h", "hash.h",
       "queue.h", "object.h", "string.h", "parser.h", "lexer.h", "test.h", "internal.h", "platform.h", "compat.h", "array.h", "map.h",
       "memory.h", "thread.h", "threads.h", "token.h", "node.h", "async.h", "net.h", "read.h", "pool.h", "stream.h", "command.h", "const.h", "bits.h"}
# Of these only what others include by itself, not all they have for their own use.
OPEN = {"postgres": r"libpq|postgres_ext\.h", "jemalloc": r"jemalloc/", "libunwind": r"libunwind|unwind\.h", "FFmpeg": r"lib\w+/", "libusb": r"(libusb-1.0/)?libusb\.h",
        "hiredis": r"hiredis", "pcre2": r"pcre2", "libarchive": r"archive", "librdkafka": r"(librdkafka/)?rdkafka", "jansson": r"jansson", "numactl": r"numa",
        "cJSON": r"(cjson/)?cjson", "lua": r"l(ua|aux|ualib|uaconf)", "libjpeg-turbo": r"j|turbojpeg", "libpng": r"(libpng16/)?png", "systemd": r"systemd/",
        "cpython": r"(python3/)?(python|structmember|frameobject|datetime|structseq)\.h|cpython/", "gperftools": r"gperftools/"}
SKIP = re.compile(rb"//[^\n]*|/\*.*?\*/", re.S)
WORD = re.compile(rb"(?<![\w])[A-Za-z_]\w{2,}")

def fnv(b):
    h = 0xcbf29ce484222325
    for x in b:
        h = (h ^ x) * 0x100000001b3 & (1 << 64) - 1
    h ^= h >> 32
    h = h * 0x9E3779B97F4A7C15 & (1 << 64) - 1
    return h ^ h >> 29

heads, words = set(), set()
# `X##_free` makes `X509_free` of `X509`: what stands before and after what a macro is given.
ends = collections.Counter()
GLUE = re.compile(rb"\w+(?:\s*##\s*\w+)+")

def read(path):
    text = SKIP.sub(b" ", open(path, "rb").read())
    words.update(WORD.findall(text))
    for m in re.finditer(rb"^[ \t]*#[ \t]*define[ \t]+\w+\(([^)]*)\)((?:[^\n]*\\\r?\n)*[^\n]*)", text, re.M):
        given = {w.strip() for w in m[1].split(b",")}
        for g in GLUE.findall(m[2]):
            parts = [x.strip() for x in g.split(b"##")]
            first = parts[0] if parts[0] not in given else b""
            last = parts[-1] if parts[-1] not in given else b""
            if len(first) > 1 or len(last) > 1:
                ends[first, last] += 1

def take(root, lead=("",), open_=""):
    for at, dirs, files in os.walk(root):
        dirs[:] = [d for d in dirs if d not in (".git", "tests", "test", "examples")]
        for f in files:
            n = f.removesuffix(".in")
            if not n.endswith((".h", ".hpp", ".hh", ".inl", ".inc", ".def", ".tcc")) or os.path.islink(os.path.join(at, f)) and not os.path.exists(os.path.join(at, f)):
                continue
            path = os.path.relpath(os.path.join(at, n), root).lower()
            for l in lead:
                if re.match(open_, l + path) and l + path not in ANY:
                    heads.add(l + path)
            read(os.path.join(at, f))

for lib in sorted(os.listdir(DIR)):
    if not os.path.isdir(os.path.join(DIR, lib)):
        continue
    before = len(heads), len(words)
    lead = ("", ALSO[lib].lower()) if lib in ALSO else ("",)
    for r in ROOTS.get(lib, ["include"]):
        if os.path.isdir(os.path.join(DIR, lib, r)):
            take(os.path.join(DIR, lib, r), lead, OPEN.get(lib, ""))
    print(lib, len(heads) - before[0], len(words) - before[1])
# Of macOS: what is for C, and the frameworks that C and C++ programs use.
before = len(heads), len(words)
take(os.path.join(SDK, "usr/include"))
frames = os.path.join(SDK, "System/Library/Frameworks")
for f in "CoreFoundation CoreServices CoreGraphics CoreText CoreAudio AudioToolbox AudioUnit Carbon Cocoa AppKit Foundation IOKit Security SystemConfiguration \
OpenGL OpenCL Metal QuartzCore ApplicationServices Accelerate ImageIO CFNetwork DiskArbitration Network GameController ForceFeedback".split():
    for d in (f"{f}.framework/Headers", *(os.path.join(f"{f}.framework/Frameworks", x, "Headers") for x in (os.listdir(os.path.join(frames, f"{f}.framework/Frameworks")) if os.path.isdir(os.path.join(frames, f"{f}.framework/Frameworks")) else []))):
        name = d.split("/")[-2].removesuffix(".framework")
        root = os.path.join(frames, d)
        if os.path.isdir(root):
            for h in os.listdir(root):
                if h.endswith(".h"):
                    heads.add(f"{name}/{h}".lower())
                    read(os.path.join(root, h))
heads.update({"targetconditionals.h", "availabilitymacros.h", "availability.h"})
for at, _, files in os.walk(os.path.join(SDK, "usr/include/c++/v1")):
    for f in files:
        if "." not in f:
            read(os.path.join(at, f))
print("macOS", len(heads) - before[0], len(words) - before[1])

K = 5
size = int(len(words) * K / math.log(2) / 64) + 1
bits = [0] * size
for w in words:
    h = fnv(w)
    a, b = h & 0xffffffff, h >> 32 | 1
    for i in range(K):
        x = (a + i * b) % (size * 64)
        bits[x >> 6] |= 1 << (x & 63)
hs = array.array("I", sorted({fnv(h.encode()) & 0xffffffff for h in heads}))
made = b" ".join(sorted(a + b"*" + b for a, b in ends))
made += b" " * (-len(made) % 4)
with open(OUT, "wb") as f:
    f.write(len(hs).to_bytes(4, "little") + len(made).to_bytes(4, "little") + hs.tobytes() + made)
    array.array("Q", bits).tofile(f)
print(len(heads), "headers,", len(words), "words,", len(ends), "ways to make one,", os.path.getsize(OUT), "bytes")
