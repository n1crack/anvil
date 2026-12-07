<?php
// Anvil: dump() and dd() as the app's own var-dumper has them, plus a copy to the app's dump log
// (ANVIL_DUMPS). Written by Anvil; replaced when Anvil starts. The path ends as Symfony's own
// file does, so Laravel's dump source lookup (ResolvesDumpSource) finds the caller as before.

function anvil_dump_copy(array $vars, array $trace, string $kind): void {
    try {
        $f = $_SERVER['ANVIL_DUMPS'] ?? '';
        if ($f === '') return;
        $vars = $vars ?: [new \Symfony\Component\VarDumper\Caster\ScalarStub('🐛')];
        $at = $trace[0];
        foreach ($trace as $fr) { // the first frame outside vendor/ (a Collection's ->dump() is in vendor)
            if (isset($fr['file']) && !str_contains($fr['file'], '/vendor/')) { $at = $fr; break; }
        }
        $file = $at['file'] ?? ''; $line = $at['line'] ?? 0;
        if (str_contains($file, '/storage/framework/views/') && preg_match('#/\*\*PATH (.+?) ENDPATH\*\*/#', (string) @file_get_contents($file, false, null, max(0, @filesize($file) - 512)), $m)) {
            $file = $m[1]; $line = 0; // a Blade view: its source file (the compiled line doesn't map)
        }
        $cloner = new \Symfony\Component\VarDumper\Cloner\VarCloner();
        $cloner->setMaxItems(400); $cloner->setMaxString(4096);
        $dumper = new \Symfony\Component\VarDumper\Dumper\CliDumper();
        $dumper->setColors(false);
        $text = [];
        foreach ($vars as $k => $v) {
            $text[] = (is_int($k) && count($vars) === 1 ? '' : (is_int($k) ? 1 + $k : $k) . ' ') . rtrim($dumper->dump($cloner->cloneVar($v), true));
        }
        $t = implode("\n", $text);
        $row = json_encode(['t' => microtime(true), 'kind' => $kind, 'file' => $file, 'line' => $line,
            'method' => $_SERVER['REQUEST_METHOD'] ?? null, 'url' => $_SERVER['REQUEST_URI'] ?? null,
            'text' => strlen($t) > 65536 ? substr($t, 0, 65536) . "\n…" : $t], JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE | JSON_INVALID_UTF8_SUBSTITUTE);
        if ($row === false) return;
        clearstatcache(true, $f); // a loop of dumps in one request sees the log grow
        // ponytail: two requests rolling at once can both rename, the second's .1 replacing the first's; a lock file if that matters
        if (@filesize($f) > 1048576) @rename($f, "$f.1");
        if (!file_exists($f) && @touch($f)) @chmod($f, 0600); // the owner's alone before its first line
        @file_put_contents($f, $row . "\n", FILE_APPEND | LOCK_EX);
    } catch (\Throwable) {
    }
}
// As var-dumper 6.3 on: 🐛 for no value, a label on each of several (older versions take no label
// and show the value alone, as their own functions do). Shown first, then copied, so var-dumper's
// classes load in the order they would without Anvil. No helper calls VarDumper::dump(): Laravel
// and Symfony take the frame after the one in this file as the dump's source.
function dump(mixed ...$vars): mixed {
    // var-dumper before 6.3 (no ScalarStub) has dump($var, ...$moreVars): no first argument is an error.
    $old = !class_exists(\Symfony\Component\VarDumper\Caster\ScalarStub::class);
    if ($old && !array_key_exists(0, $vars)) {
        $at = debug_backtrace(DEBUG_BACKTRACE_IGNORE_ARGS, 1)[0];
        throw new \ArgumentCountError('Too few arguments to function dump(), 0 passed' . (isset($at['file']) ? " in {$at['file']} on line {$at['line']}" : '') . ' and exactly 1 expected');
    }
    if (!$vars) { \Symfony\Component\VarDumper\VarDumper::dump(new \Symfony\Component\VarDumper\Caster\ScalarStub('🐛')); }
    elseif (array_key_exists(0, $vars) && 1 === count($vars)) { \Symfony\Component\VarDumper\VarDumper::dump($vars[0]); }
    else { foreach ($vars as $k => $v) { \Symfony\Component\VarDumper\VarDumper::dump($v, is_int($k) ? 1 + $k : $k); } }
    anvil_dump_copy($vars, debug_backtrace(DEBUG_BACKTRACE_IGNORE_ARGS, 8), 'dump');
    if (!$vars) return null;
    if ($old) $vars = array_filter($vars, 'is_int', ARRAY_FILTER_USE_KEY); // it returned its positional arguments
    return 1 < count($vars) ? $vars : reset($vars);
}
function dd(mixed ...$vars): never {
    if (!in_array(\PHP_SAPI, ['cli', 'phpdbg', 'embed'], true) && !headers_sent()) header('HTTP/1.1 500 Internal Server Error');
    // Without arguments var-dumper's own dd() shows 🐛 from 7.1 and nothing before, as its file says.
    if ($vars || preg_match('/function dd\(.*ScalarStub\(/s', (string) @file_get_contents(dirname((new \ReflectionClass(\Symfony\Component\VarDumper\VarDumper::class))->getFileName()) . '/Resources/functions/dump.php'))) {
        if (!$vars) { \Symfony\Component\VarDumper\VarDumper::dump(new \Symfony\Component\VarDumper\Caster\ScalarStub('🐛')); }
        elseif (array_key_exists(0, $vars) && 1 === count($vars)) { \Symfony\Component\VarDumper\VarDumper::dump($vars[0]); }
        else { foreach ($vars as $k => $v) { \Symfony\Component\VarDumper\VarDumper::dump($v, is_int($k) ? 1 + $k : $k); } }
        anvil_dump_copy($vars, debug_backtrace(DEBUG_BACKTRACE_IGNORE_ARGS, 8), 'dd');
    }
    exit(1);
}
