# Writes src/php/std.txt: what PHP and its extensions offer.
# usage: python3 -I php-stubs.py <php-src> <phpstorm-stubs/PhpStormStubsMap.php> > src/php/std.txt
# PHP's own functions and classes come with their parameters, from the stubs in php-src. Of
# what other extensions bring only the names are taken, from the list in phpstorm-stubs.
import pathlib, re, sys

src, names = pathlib.Path(sys.argv[1]), open(sys.argv[2], encoding="utf8").read()
SKIP = ("zend_test", "skeleton", "dl_test")
WORDS = re.compile(r"""'(?:\\.|[^'\\])*'|"(?:\\.|[^"\\])*"|/\*.*?\*/|//[^\n]*|\#(?!\[)[^\n]*""", re.S)


INTERVAL = "public int $y,$m,$d,$h,$i,$s;public float $f;public int $invert;public int|false $days;public bool $from_string;public ?string $date_string;"


def without_attributes(t):
    out, i = [], 0
    while (j := t.find("#[", i)) >= 0:
        out.append(t[i:j])
        deep, i = 0, j + 1
        while True:
            deep += (t[i] == "[") - (t[i] == "]")
            i += 1
            if not deep:
                break
    return "".join(out) + t[i:]


known = set()
for f in sorted(src.rglob("*.stub.php")):
    if any(s in f.parts for s in SKIP):
        continue
    t = WORDS.sub(lambda m: m[0] if m[0][0] in "'\"" else " ", f.read_text(encoding="utf8"))
    t = without_attributes(t).replace("= UNKNOWN", "=0").replace("<?php", "")
    t = re.sub(r"\s+", " ", t).strip()
    t = re.sub(r" ?([{};,=|()]) ?", r"\1", t)
    # Its properties are made in C, and only a remark in the source tells of them.
    t = t.replace("class DateInterval{", "class DateInterval{" + INTERVAL)
    if not t:
        continue
    print("<?php " + t)
    space = ""
    for m in re.finditer(r"\bnamespace ?([\w\\]*)[{;]|\b(?:(?:class|interface|trait|enum) |function &?|const (?:[\w|\\?]+ )?(?=\w+=))(\w+)", t):
        if m[1] is not None:
            space = m[1] + "\\" if m[1] else ""
        else:
            known.add((space + m[2]).lower())


def listed(what):
    part = names.split(f"const {what} = array (", 1)[1].split("\n);", 1)[0]
    found = [n.replace("\\\\", "\\") for n in re.findall(r"^  '([^']+)' =>", part, re.M)]
    return [n for n in found if n.lower() not in known]


# A class of which only the name is known is based on one nobody knows.
spaces = {}
for what, say in (("CLASSES", "class {} extends \\_\\_ {{}}"), ("FUNCTIONS", "function {}(...$a){{}}"), ("CONSTANTS", "const {}=0;")):
    for n in listed(what):
        up, _, own = n.rpartition("\\")
        if re.fullmatch(r"\w+", own) and own.lower() not in ("null", "true", "false"):
            spaces.setdefault(up, []).append(say.format(own))
print("<?php " + "".join(f"namespace {s}{{{''.join(all)}}}" for s, all in sorted(spaces.items())))
