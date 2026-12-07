<?php
// Anvil: dump() and dd() as Symfony's, plus a copy to the app's dump log (ANVIL_DUMPS). Written by
// Anvil; replaced when Anvil starts. The path ends as Symfony's own file does, so Laravel's dump
// source lookup (ResolvesDumpSource) finds the caller as before.

function anvil_dump_copy(array $vars, array $trace, string $kind): void {
    try {
        $f = $_SERVER['ANVIL_DUMPS'] ?? '';
        if ($f === '') return;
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
        if (@filesize($f) > 1048576) @rename($f, "$f.1");
        $new = !file_exists($f);
        @file_put_contents($f, $row . "\n", FILE_APPEND | LOCK_EX);
        if ($new) @chmod($f, 0600);
    } catch (\Throwable) {
    }
}
function dump(mixed ...$vars): mixed {
    anvil_dump_copy($vars ?: [new \Symfony\Component\VarDumper\Caster\ScalarStub('🐛')], debug_backtrace(DEBUG_BACKTRACE_IGNORE_ARGS, 8), 'dump');
    static $labels; // var-dumper 6.0's VarDumper::dump() has no $label
    $labels ??= (new \ReflectionMethod(\Symfony\Component\VarDumper\VarDumper::class, 'dump'))->getNumberOfParameters() > 1;
    if (!$vars) { \Symfony\Component\VarDumper\VarDumper::dump(new \Symfony\Component\VarDumper\Caster\ScalarStub('🐛')); return null; }
    if (array_key_exists(0, $vars) && 1 === count($vars)) { \Symfony\Component\VarDumper\VarDumper::dump($vars[0]); $k = 0; }
    else { foreach ($vars as $k => $v) { $labels ? \Symfony\Component\VarDumper\VarDumper::dump($v, is_int($k) ? 1 + $k : $k) : \Symfony\Component\VarDumper\VarDumper::dump($v); } }
    return 1 < count($vars) ? $vars : $vars[$k];
}
function dd(mixed ...$vars): never {
    if (!in_array(\PHP_SAPI, ['cli', 'phpdbg', 'embed'], true) && !headers_sent()) header('HTTP/1.1 500 Internal Server Error');
    anvil_dump_copy($vars ?: [new \Symfony\Component\VarDumper\Caster\ScalarStub('🐛')], debug_backtrace(DEBUG_BACKTRACE_IGNORE_ARGS, 8), 'dd');
    static $labels;
    $labels ??= (new \ReflectionMethod(\Symfony\Component\VarDumper\VarDumper::class, 'dump'))->getNumberOfParameters() > 1;
    if (!$vars) { \Symfony\Component\VarDumper\VarDumper::dump(new \Symfony\Component\VarDumper\Caster\ScalarStub('🐛')); exit(1); }
    if (array_key_exists(0, $vars) && 1 === count($vars)) { \Symfony\Component\VarDumper\VarDumper::dump($vars[0]); }
    else { foreach ($vars as $k => $v) { $labels ? \Symfony\Component\VarDumper\VarDumper::dump($v, is_int($k) ? 1 + $k : $k) : \Symfony\Component\VarDumper\VarDumper::dump($v); } }
    exit(1);
}
