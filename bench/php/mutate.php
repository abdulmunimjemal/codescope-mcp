<?php
// How good is `codescope check` at finding what an edit breaks in PHP?
// Makes one deliberate edit at a time in a scratch copy of a project and compares the
// reported lines with the new errors PHPStan finds. PHPStan only reads: it is started in an
// empty folder with its own settings, so nothing of the project is run.
//
//   php mutate.php GIT_PROJECT CODESCOPE PHPSTAN_PHAR SCRATCH_DIR COUNT SEED [only this kind]

[, $root, $bin, $stan, $scratch, $count, $seed] = $argv;
$only = $argv[7] ?? '';
$root = rtrim(realpath($root), '/');
mt_srand((int) $seed * 7919);
@mkdir("$scratch/empty", 0777, true);

const OURS = '/^((static)?[mM]ethod|function|class|interface|trait|enum|classConstant|constant|(static)?[pP]roperty|attribute|new|parameter|return|catch|phpDoc|generics)\.(notFound|private|protected|nonStatic|abstract|resultUnused|privateMethod|privateProperty|nonObject)$|^arguments\.count$|^argument\.(missing|unknown|duplicate|unresolvableType)$|^variable\.undefined$|^closure\.use|^(new|method|property|classConstant|staticMethod|staticProperty)\.\w*(private|protected|Private|Protected|abstract|Abstract|visib)\w*$|^instanceof|^method\.(nonAbstract|childParameterType|parentMethodFinalByPhpDoc|missingOverride|override)$|^parameter\.(notOptional|missing)$/';

function word(string $t): bool { return (bool) preg_match('/^\w+$/', $t); }

/** The places of one file that an edit can start from. */
function places(string $file, string $text): array {
    try { $all = PhpToken::tokenize($text); } catch (Throwable) { return []; }
    $t = array_values(array_filter($all, fn ($x) => !$x->isIgnorable()));
    $n = count($t);
    $match = [];
    $open = [];
    foreach ($t as $i => $x) {
        if ($x->text === '(' || $x->text === '[' || $x->text === '{' || $x->is([T_CURLY_OPEN, T_DOLLAR_OPEN_CURLY_BRACES, T_ATTRIBUTE])) $open[] = $i;
        elseif (in_array($x->text, [')', ']', '}'], true) && $open) { $o = array_pop($open); $match[$o] = $i; $match[$i] = $o; }
    }
    $out = [];
    $classes = []; // [open brace, close brace, kind]
    $add = function (string $kind, int $a, int $b, string $name, array $more = []) use (&$out, $file) { $out[] = compact('kind', 'file', 'a', 'b', 'name') + $more; };
    $end = fn (int $i) => $t[$i]->pos + strlen($t[$i]->text);
    $is = fn (int $i, string $s) => $i >= 0 && $i < $n && $t[$i]->text === $s;
    for ($i = 0; $i < $n; $i++) {
        $x = $t[$i];
        while ($classes && $i > end($classes)[1]) array_pop($classes);
        $in = $classes ? end($classes) : null;
        if ($x->is([T_CLASS, T_INTERFACE, T_TRAIT, T_ENUM]) && !$is($i - 1, '::')) {
            $j = $i;
            while ($j < $n && $t[$j]->text !== '{') { if ($t[$j]->text === '(') $j = $match[$j] ?? $j; $j++; }
            if (isset($match[$j])) $classes[] = [$j, $match[$j], $x->id];
            if ($i + 1 < $n && $t[$i + 1]->is(T_STRING)) $add('class', $t[$i + 1]->pos, $end($i + 1), $t[$i + 1]->text, ['open' => $t[$j]->pos + 1, 'sort' => $x->id]);
            continue;
        }
        if ($x->is(T_FUNCTION)) {
            $j = $i + 1;
            if ($j < $n && $t[$j]->text === '&') $j++;
            if ($j < $n && word($t[$j]->text) && $is($j + 1, '(') && isset($match[$j + 1])) {
                $close = $match[$j + 1];
                $s = $i;
                $mods = [];
                while ($s > 0 && $t[$s - 1]->is([T_PUBLIC, T_PROTECTED, T_PRIVATE, T_STATIC, T_ABSTRACT, T_FINAL])) { $s--; $mods[] = strtolower($t[$s]->text); }
                $k = $close;
                while ($k < $n && $t[$k]->text !== '{' && $t[$k]->text !== ';') $k++;
                $stop = $t[$k]->text === '{' ? ($match[$k] ?? $k) : $k;
                $last = null;
                for ($p = $j + 2, $from = $p; $p <= $close; $p++) {
                    if (($t[$p]->text === ',' || $p === $close) && $p > $from) { $last = [$from, $p]; $from = $p + 1; }
                    if ($p < $close && isset($match[$p]) && $match[$p] > $p) $p = $match[$p];
                }
                $add($in && $i > $in[0] ? 'method' : 'function', $t[$j]->pos, $end($j), $t[$j]->text, [
                    'from' => $t[$s]->pos, 'to' => $end($stop), 'mods' => $mods, 'open' => $t[$j + 1]->pos + 1, 'close' => $t[$close]->pos,
                    'empty' => $close === $j + 2, 'last' => $last ? [$last[0] > $j + 2 ? $t[$last[0] - 1]->pos : $t[$last[0]]->pos, $t[$close]->pos] : null,
                    'body' => $t[$k]->text === '{' ? $end($k) : null, 'end' => $stop, 'rest' => $last && array_filter(range($last[0], $last[1]), fn ($q) => $t[$q]->text === '...'),
                    'optional' => $last && array_filter(range($last[0], $last[1]), fn ($q) => $t[$q]->text === '='), 'sort' => $in[2] ?? 0,
                ]);
                if ($in && $i > $in[0] && $t[$k]->text === '{') {
                    // Variables read in the body, none of which was given in a strange way.
                    $body = substr($text, $t[$k]->pos, $end($stop) - $t[$k]->pos);
                    if (!preg_match('/\$\$|extract\(|compact\(|include|require/', $body))
                        for ($q = $k + 1; $q < $stop; $q++)
                            if ($t[$q]->is(T_VARIABLE) && $t[$q]->text !== '$this' && ($is($q + 1, '->') || $is($q + 1, ';') && $t[$q - 1]->is(T_RETURN)))
                                $add('variable', $t[$q]->pos, $end($q), $t[$q]->text);
                }
            }
            continue;
        }
        if ($x->is(T_CONST) && $in) {
            $j = $i;
            while ($j < $n && !in_array($t[$j]->text, ['=', ';'], true)) $j++;
            if (word($t[$j - 1]->text)) $add('const', $t[$j - 1]->pos, $end($j - 1), $t[$j - 1]->text);
        }
        if ($x->is(T_CASE) && $in && $in[2] === T_ENUM && $i + 2 < $n && word($t[$i + 1]->text) && ($is($i + 2, '=') || $is($i + 2, ';')) ) $add('const', $t[$i + 1]->pos, $end($i + 1), $t[$i + 1]->text);
        if ($x->is(T_VARIABLE) && $in && ($is($i + 1, ';') || $is($i + 1, '=') || $is($i + 1, '{'))) {
            $j = $i - 1;
            while ($j > $in[0] && !in_array($t[$j]->text, [';', '{', '}', '(', ')', ',', '=', ']'], true)) $j--;
            if ($j + 1 < $i && $t[$j + 1]->is([T_PUBLIC, T_PROTECTED, T_PRIVATE, T_READONLY, T_VAR])) $add('property', $x->pos + 1, $end($i), substr($x->text, 1));
        }
        if ($x->is(T_USE) && !$classes) {
            $j = $i;
            while ($j < $n && $t[$j]->text !== ';') $j++;
            $said = substr($text, $x->pos, $end($j) - $x->pos);
            if (!str_contains($said, ',') && !str_contains($said, '(')) $add('import', $x->pos, $end($j), $said);
        }
        // Uses.
        $name = $x->is([T_STRING, T_NAME_QUALIFIED, T_NAME_FULLY_QUALIFIED]);
        if ($name && $i > 0) {
            $by = $t[$i - 1];
            $call = $is($i + 1, '(') && isset($match[$i + 1]);
            $args = null;
            if ($call) {
                $close = $match[$i + 1];
                $commas = [];
                for ($p = $i + 2; $p < $close; $p++) { if ($t[$p]->text === ',') $commas[] = $t[$p]->pos; if (isset($match[$p]) && $match[$p] > $p) $p = $match[$p]; }
                $args = ['open' => $t[$i + 1]->pos + 1, 'close' => $t[$close]->pos, 'none' => $close === $i + 2, 'cut' => $commas ? end($commas) : $t[$i + 1]->pos + 1];
            }
            $kind = match (true) {
                $by->is([T_OBJECT_OPERATOR, T_NULLSAFE_OBJECT_OPERATOR]) => $call ? 'call' : 'read',
                $by->is(T_DOUBLE_COLON) => $call ? 'call' : ($x->text === 'class' ? '' : 'constant'),
                $by->is(T_NEW) => 'new',
                $call && !$by->is([T_FUNCTION, T_ATTRIBUTE]) && !$is($i - 1, '&') => 'plain',
                default => '',
            };
            if ($kind !== '') $add($kind, $x->pos, $end($i), $x->text, ['args' => $args]);
        }
    }
    return $out;
}

$files = [];
exec('git -C ' . escapeshellarg($root) . ' ls-files -z -- "*.php"', $raw);
foreach (explode("\0", implode("\n", $raw)) as $f) {
    if ($f !== '' && !preg_match('~(^|/)vendor/|\.phpstorm\.meta~', $f) && is_file("$root/$f")) $files[$f] = file_get_contents("$root/$f");
}
$words = [];
foreach ($files as $t) foreach (array_count_values(str_word_count($t, 1, '_0123456789')) as $w => $c) $words[strtolower($w)] = ($words[strtolower($w)] ?? 0) + $c;

/** kind => edits: [kind, name, file, from, to, new text] */
$kinds = [];
$put = function (string $kind, array $p, int $a, int $b, string $new) use (&$kinds) { $kinds[$kind][] = [$kind, $p['name'], $p['file'], $a, $b, $new]; };
foreach ($files as $f => $t) {
    if (preg_match('~(^|/)(\w*tests?|specs?|examples?|docs?|stubs?|fixtures?|benchmarks?|_files|build|utils|tools|bin|lazy)/|Test\.php$|(^|/)\.~i', $f)) continue;
    foreach (places($f, $t) as $p) {
        $n = $p['name'];
        $used = ($words[strtolower($n)] ?? 0) > 1;
        $typo = strlen($n) > 3 ? substr($n, 0, -2) . $n[-1] . $n[-2] : $n . 'x';
        if ($typo === $n) $typo = $n . 'x';
        switch ($p['kind']) {
            case 'class': if ($used) $put('rename a class', $p, $p['a'], $p['b'], $n . 'Renamed'); $put('+ add a method', $p, $p['open'], $p['open'], "\n    public function codescopeAdded(int \$n): int\n    {\n        return \$n + 1;\n    }\n");
                if ($p['sort'] === T_INTERFACE) { array_pop($kinds['+ add a method']); $put('add a method to an interface', $p, $p['open'], $p['open'], "\n    public function codescopeAdded(int \$n): int;\n"); }
                break;
            case 'function': case 'method':
                if (str_starts_with($n, '__') && $n !== '__construct') break;
                $what = $p['kind'];
                if ($used && $n !== '__construct') { $put("rename a $what", $p, $p['a'], $p['b'], $n . 'Renamed'); $put("remove a $what", $p, $p['from'], $p['to'], ''); }
                if (($used || $n === '__construct') && !$p['rest'] && !$p['optional']) $put('add a required parameter', $p, $p['close'], $p['close'], ($p['empty'] ? '' : (preg_match('/,\s*$/', substr($t, 0, $p['close'])) ? '' : ', ')) . '$codescopeAdded');
                if ($used && $p['last'] && !$p['rest']) $put('remove the last parameter', $p, $p['last'][0], $p['last'][1], '');
                if ($used && in_array('public', $p['mods'], true) && $p['sort'] === T_CLASS) { $at = strpos($t, 'public', $p['from']); $put('make it private', $p, $at, $at + 6, 'private'); }
                if ($p['body'] !== null) { $put('+ add a statement', $p, $p['body'], $p['body'], "\n        \$codescopeNote = [1, 2, 3];\n"); $put('+ add a comment', $p, $p['from'], $p['from'], "// A note.\n    "); }
                if (!$p['rest']) $put('+ add an optional parameter', $p, $p['close'], $p['close'], ($p['empty'] ? '' : (preg_match('/,\s*$/', substr($t, 0, $p['close'])) ? '' : ', ')) . '$codescopeAdded = null');
                break;
            case 'const': if ($used) $put('rename a constant', $p, $p['a'], $p['b'], $n . '_RENAMED'); break;
            case 'property': if ($used) $put('rename a property', $p, $p['a'], $p['b'], $n . 'Renamed'); break;
            case 'import': $put('remove an import', $p, $p['a'], $p['b'], ''); break;
            case 'variable': $put('mistype a variable', $p, $p['a'], $p['b'], $n . 'x'); break;
            case 'call': $put('mistype a method', $p, $p['a'], $p['b'], $typo); $put('+ other case', $p, $p['a'], $p['b'], ucfirst($n) === $n ? lcfirst($n) : ucfirst($n));
                if ($p['args'] && !$p['args']['none']) $put('drop an argument', $p, $p['args']['cut'], $p['args']['close'], ''); break;
            case 'read': $put('mistype a property', $p, $p['a'], $p['b'], $typo); break;
            case 'constant': $put('mistype a constant', $p, $p['a'], $p['b'], $typo); break;
            case 'new': $put('mistype a class', $p, $p['a'], $p['b'], $typo); if ($p['args'] && !$p['args']['none']) $put('drop an argument', $p, $p['args']['cut'], $p['args']['close'], ''); break;
            case 'plain': $put('mistype a function', $p, $p['a'], $p['b'], $typo); if ($p['args'] && !$p['args']['none']) $put('drop an argument', $p, $p['args']['cut'], $p['args']['close'], ''); break;
        }
    }
}
if ($only !== '') $kinds = array_intersect_key($kinds, [$only => 1]);
ksort($kinds);

$conf = "$scratch/stan-" . basename($root);
@mkdir($conf, 0777, true);
$neon = "parameters:\n  level: 2\n  tmpDir: $conf/tmp\n  parallel:\n    maximumNumberOfProcesses: 3\n  paths:\n    - $root\n  excludePaths:\n    analyse:\n      - $root/vendor/*\n      - '*/.phpstorm.meta.php'\n";
foreach (explode(' ', getenv('EXCLUDE') ?: '') as $x) if ($x !== '') $neon .= "      - '$x'\n";
if (is_dir("$root/vendor")) $neon .= "  scanDirectories:\n    - $root/vendor\n";
file_put_contents("$conf/c.neon", $neon);

/** What PHPStan objects to: path:line => [[identifier, message]] */
function errors(): array {
    global $root, $stan, $conf, $scratch;
    $cmd = [PHP_BINARY, '-d', 'memory_limit=3G', $stan, 'analyse', '-c', "$conf/c.neon", '--error-format=json', '--no-progress'];
    $p = proc_open($cmd, [1 => ['pipe', 'w'], 2 => ['file', "$conf/err", 'w']], $pipes, "$scratch/empty");
    $d = json_decode(stream_get_contents($pipes[1]), true);
    proc_close($p);
    if (!is_array($d)) { fwrite(STDERR, "PHPStan said nothing: " . substr((string) file_get_contents("$conf/err"), 0, 400) . "\n"); exit(1); }
    $out = [];
    foreach ($d['files'] as $f => $v) foreach ($v['messages'] as $m) {
        $f = preg_replace('~ \(in context.*~', '', $f);
        $out[substr($f, strlen($root) + 1) . ':' . $m['line']][] = [$m['identifier'] ?? '', $m['message']];
    }
    return $out;
}

function ask(): array {
    global $bin, $root, $conf;
    $t = hrtime(true);
    $p = proc_open([$bin, 'check', '--json', '--root', $root], [1 => ['pipe', 'w'], 2 => ['file', "$conf/err", 'w']], $pipes);
    $s = stream_get_contents($pipes[1]);
    proc_close($p);
    return [json_decode($s, true) ?? [], (hrtime(true) - $t) / 1e6];
}

$started = time();
$was = errors();
$pick = [];
$names = array_keys($kinds);
for ($i = 0; $i < (int) $count && $names; $i++) { $pool = $kinds[$names[$i % count($names)]]; $pick[] = $pool[mt_rand(0, count($pool) - 1)]; }
$score = [];
$detail = [];
$took = [];
$skipped = 0;
foreach ($pick as [$kind, $name, $file, $a, $b, $new]) {
    $old = $files[$file];
    $after = substr($old, 0, $a) . $new . substr($old, $b);
    $line = substr_count($old, "\n", 0, $a) + 1;
    $gone = substr_count($old, "\n", $a, $b - $a);
    $added = substr_count($new, "\n") - $gone;
    file_put_contents("$root/$file", $after);
    try { [$said, $ms] = ask(); $is = errors(); } finally { file_put_contents("$root/$file", $old); }
    $took[] = $ms;
    $all = [];
    foreach ($is as $k => $v) {
        [$f, $l] = [substr($k, 0, strrpos($k, ':')), (int) substr($k, strrpos($k, ':') + 1)];
        $before = array_column(($f === $file && $l > $line ? $was["$f:" . ($l - $added)] ?? [] : []) ?: ($was[$k] ?? []), 1);
        $fresh = array_values(array_filter($v, fn ($m) => !in_array($m[1], $before, true)));
        if ($fresh) { $all[$k] = $fresh[0]; foreach ($fresh as $m) if (preg_match(OURS, $m[0])) { $all[$k] = $m; break; } }
    }
    $want = array_keys(array_filter($all, fn ($m) => preg_match(OURS, $m[0])));
    $got = $how = [];
    foreach (array_merge($said['problems'] ?? [], array_map(fn ($x) => $x + ['problem' => 'syntax'], $said['syntax_errors'] ?? [])) as $x) {
        // Uses that follow from a broken import count too: PHPStan speaks of them, and not of the import.
        if (!isset($x['line'])) continue;
        // PHPStan finds a class wherever it is, and says nothing of this.
        if ($x['problem'] === 'composer will not find it') { $skipped++; continue; }
        $got[] = $k = "$x[file]:$x[line]";
        $how[$k] = $x['problem'];
    }
    $got = array_values(array_unique($got));
    $soft = array_merge($got, array_map(fn ($x) => "$x[file]:$x[line]", $said['unsure'] ?? []));
    // PHPStan says nothing of an import that leads nowhere, nor of what it was told to ignore.
    $lines = fn (string $k) => explode("\n", ($f = substr($k, 0, strrpos($k, ':'))) === $file ? $after : ($files[$f] ?? ''))[(int) substr($k, strrpos($k, ':') + 1) - 1] ?? '';
    foreach ($got as $i => $k) if (!isset($all[$k]) && preg_match('/^\s*use\s|^\s*[\w\\\\]+( as \w+)?,\s*$/', $lines($k))) { unset($got[$i]); $skipped++; }
    // PHPStan tells of a comment at what the comment is on.
    foreach ($got as $i => $k) if (!isset($all[$k]) && preg_match('~^\s*(/\*\*|\*)~', $lines($k))) {
        [$f, $l] = [substr($k, 0, strrpos($k, ':')), (int) substr($k, strrpos($k, ':') + 1)];
        while (preg_match('~^\s*(/\*\*|\*|#\[|$)~', $lines("$f:$l")) && $l < 100000 && $lines("$f:" . ($l + 1)) !== '') $l++;
        for ($near = $l; $near < $l + 8; $near++) if (isset($all["$f:$near"])) { $got[$i] = "$f:$near"; break; }
    }
    // And of a class at the attributes above it.
    foreach ($got as $i => $k) if (!isset($all[$k]) && ($how[$k] ?? '') === 'lacks') {
        [$f, $l] = [substr($k, 0, strrpos($k, ':')), (int) substr($k, strrpos($k, ':') + 1)];
        for ($up = $l - 1; $up > max(0, $l - 12) && !preg_match('/[;{}]\s*$|\*\/\s*$/', $lines("$f:$up")); $up--)
            if (isset($all["$f:$up"]) && str_starts_with(ltrim($lines("$f:$up")), '#[')) { $got[$i] = "$f:$up"; break; }
    }
    $got = array_values(array_unique($got));
    $n = &$score[$kind];
    $n ??= array_fill(0, 10, 0);
    $hit = count(array_intersect($want, $got));
    $right = count(array_filter($got, fn ($k) => isset($all[$k])));
    foreach ([1, 0, 0, count($want), $hit, count(array_intersect($want, $soft)), count($got), $right] as $i => $v) $n[$i] += $v;
    if ($want) { $n[1]++; if ($hit) $n[2]++; } elseif (!$all) { $n[8]++; if ($got) $n[9]++; }
    unset($n);
    $what = "$kind $file:$line $name: ";
    $brief = fn (string $k) => "$k {$all[$k][0]} " . strtr($all[$k][1], "\n", ' ');
    if ($want && !$hit) $detail[] = 'UNNOTICED ' . $what . $brief($want[0]) . (array_intersect($want, $soft) ? ' (unsure)' : '');
    elseif ($want) foreach (array_slice(array_diff($want, $soft), 0, 3) as $k) $detail[] = 'MISS  ' . $what . $brief($k);
    foreach ($got as $k) if (!isset($all[$k])) $detail[] = "FALSE $what$k $how[$k] | " . trim(substr($lines($k), 0, 110));
}
sort($took);
printf("%s  %d edits, %.0f ms per check, %d lines it says nothing of (imports, places) not judged, %d s\n", basename($root), count($pick), $took[intdiv(count($took), 2)] ?? 0, $skipped, time() - $started);
$pc = fn (int $a, int $b) => $b ? sprintf('%5.1f', 100 * $a / $b) : '    -';
$show = fn (string $k, array $v) => printf("%-30s edits %3d  noticed %s of %d  lines %4d found %s (+unsure %s)  reported %4d right %s  harmless %d, false alarms %d\n", $k, $v[0], $pc($v[2], $v[1]), $v[1], $v[3], $pc($v[4], $v[3]), $pc($v[5], $v[3]), $v[6], $pc($v[7], $v[6]), $v[8], $v[9]);
foreach ($score as $k => $v) $show($k, $v);
$sum = array_fill(0, 10, 0);
foreach ($score as $v) foreach ($v as $i => $x) $sum[$i] += $x;
$show('ALL', $sum);
echo 'JSON ' . json_encode(array_combine(['edits', 'broke', 'noticed', 'want', 'hit', 'told', 'said', 'right', 'quiet', 'cried'], $sum)) . "\n";
echo implode("\n", $detail), "\n";
