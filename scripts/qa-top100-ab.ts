#!/usr/bin/env bun
// Top 100 websites A vs B QA comparison harness for Chuzz.
// Compares A (Chuzz+Ekojit) against B (Chuzz+V8 and/or native chuzz-system WKWebView).

import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";

interface RunSample {
  ok: boolean;
  ms: number;
  peakRssMb?: number;
  peakFootprintMb?: number;
  exitCode: number | null;
  jsErrors: number;
  title?: string;
  error?: string;
}

interface SiteResult {
  url: string;
  ekojit: RunSample;
  v8?: RunSample;
  webkit?: RunSample;
  ratioVsV8?: number;
  ratioVsWebkit?: number;
  titleMatchV8?: boolean;
}

function parseArgs(argv: string[]) {
  const opts = {
    corpus: resolve(dirname(new URL(import.meta.url).pathname), "corpus/top100.json"),
    limit: 100,
    concurrency: 4,
    timeoutMs: 15000,
    engineB: "both" as "v8" | "webkit" | "both",
    ekojitBin: resolve(dirname(new URL(import.meta.url).pathname), "../target/release/chuzz-gui"),
    v8Bin: process.env.CHUZZ_V8_BIN || resolve(dirname(new URL(import.meta.url).pathname), "../target/v8-compare/release/chuzz-gui"),
    webkitBin: resolve(dirname(new URL(import.meta.url).pathname), "../target/release/chuzz-system"),
    out: resolve(dirname(new URL(import.meta.url).pathname), "../patches/out/top100-ab.json"),
  };
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (arg === "--corpus" && argv[i + 1]) opts.corpus = resolve(argv[++i]);
    else if (arg === "--limit" && argv[i + 1]) opts.limit = Math.max(1, Number(argv[++i]));
    else if (arg === "--concurrency" && argv[i + 1]) opts.concurrency = Math.max(1, Number(argv[++i]));
    else if (arg === "--timeout-ms" && argv[i + 1]) opts.timeoutMs = Math.max(1000, Number(argv[++i]));
    else if (arg === "--engine-b" && argv[i + 1]) opts.engineB = argv[++i] as "v8" | "webkit" | "both";
    else if (arg === "--ekojit-bin" && argv[i + 1]) opts.ekojitBin = resolve(argv[++i]);
    else if (arg === "--v8-bin" && argv[i + 1]) opts.v8Bin = resolve(argv[++i]);
    else if (arg === "--webkit-bin" && argv[i + 1]) opts.webkitBin = resolve(argv[++i]);
    else if (arg === "--out" && argv[i + 1]) opts.out = resolve(argv[++i]);
  }
  return opts;
}

function parseTimeMetricMb(text: string, label: string): number | undefined {
  const m = text.match(new RegExp(`(\\d+)\\s+${label}`));
  if (!m) return undefined;
  return Number((Number(m[1]) / (1024 * 1024)).toFixed(1));
}

function stripTimeStats(text: string): string {
  const lines = text.split("\n");
  const i = lines.findIndex((l) => /^\s*[\d.]+\s+real\s+[\d.]+\s+user\s+[\d.]+\s+sys\s*$/.test(l));
  return i >= 0 ? lines.slice(0, i).join("\n") : text;
}

async function runCommand(cmd: string[], env: Record<string, string | undefined>, timeoutMs: number): Promise<RunSample> {
  const t0 = performance.now();
  const proc = Bun.spawn(["/usr/bin/time", "-l", ...cmd], {
    env: { ...process.env, ...env },
    stdout: "pipe",
    stderr: "pipe",
  });
  let timedOut = false;
  const timer = setTimeout(() => {
    timedOut = true;
    try { proc.kill("SIGKILL"); } catch {}
  }, timeoutMs);
  const exitCode = await proc.exited;
  clearTimeout(timer);
  const ms = Math.round(performance.now() - t0);
  if (timedOut) {
    return { ok: false, ms, exitCode: null, jsErrors: 0, error: `timeout after ${timeoutMs}ms` };
  }
  const [stdout, stderr] = await Promise.all([
    new Response(proc.stdout).text(),
    new Response(proc.stderr).text(),
  ]);
  const peakRssMb = parseTimeMetricMb(stderr, "maximum resident set size");
  const peakFootprintMb = parseTimeMetricMb(stderr, "peak memory footprint");
  const cleanStderr = stripTimeStats(stderr);
  const combined = stdout + "\n" + cleanStderr;
  const jsErrors = (combined.match(/(?:page script error|Uncaught|ReferenceError|TypeError|SyntaxError)/g) || []).length;
  const titleMatch = combined.match(/title[=:]\s*"?([^"\n]+)"?/i);
  const title = titleMatch ? titleMatch[1].trim() : undefined;
  if (exitCode !== 0) {
    const firstLine = cleanStderr.trim().split("\n").slice(-1)[0] || `exit ${exitCode}`;
    return { ok: false, ms, peakRssMb, peakFootprintMb, exitCode, jsErrors, title, error: firstLine.slice(0, 160) };
  }
  return { ok: true, ms, peakRssMb, peakFootprintMb, exitCode, jsErrors, title };
}

function percentile(values: number[], p: number): number {
  if (!values.length) return 0;
  const sorted = [...values].sort((a, b) => a - b);
  const idx = Math.min(sorted.length - 1, Math.floor((p / 100) * sorted.length));
  return sorted[idx];
}

function p50Field(samples: RunSample[], key: "peakRssMb" | "peakFootprintMb"): number {
  return percentile(
    samples.map((s) => s[key]).filter((v): v is number => v !== undefined),
    50,
  );
}

async function main() {
  const opts = parseArgs(process.argv.slice(2));
  if (!existsSync(opts.ekojitBin)) {
    console.error(`Missing Ekojit binary: ${opts.ekojitBin}`);
    process.exit(1);
  }
  const useV8 = (opts.engineB === "v8" || opts.engineB === "both") && opts.v8Bin && existsSync(opts.v8Bin);
  const useWebkit = (opts.engineB === "webkit" || opts.engineB === "both") && existsSync(opts.webkitBin);
  if (!useV8 && !useWebkit) {
    console.error(`No comparison B engine available (checked v8='${opts.v8Bin}', webkit='${opts.webkitBin}')`);
    process.exit(1);
  }

  const urls: string[] = JSON.parse(readFileSync(opts.corpus, "utf8")).slice(0, opts.limit);
  const results: SiteResult[] = new Array(urls.length);
  let cursor = 0;

  async function worker() {
    while (true) {
      const idx = cursor++;
      if (idx >= urls.length) return;
      const url = urls[idx];
      const siteTmp = mkdtempSync("/tmp/chuzz-ab-");
      chmodSync(siteTmp, 0o700);
      try {
        const capturePath = join(siteTmp, `site-${idx}.png`);
        const sandboxEnv = { CHUZZ_PROFILE: "1", TMPDIR: siteTmp, CHUZZ_CACHE_DIR: siteTmp };
        const ekojit = await runCommand([opts.ekojitBin, "--capture", capturePath, url], sandboxEnv, opts.timeoutMs);
        const entry: SiteResult = { url, ekojit };
        if (useV8) {
          entry.v8 = await runCommand([opts.v8Bin, "--capture", capturePath, url], { ...sandboxEnv, CHUZZ_PAGE_ENGINE: "v8" }, opts.timeoutMs);
          if (ekojit.ok && entry.v8.ok && ekojit.ms > 0) {
            entry.ratioVsV8 = Number((entry.v8.ms / ekojit.ms).toFixed(2));
          }
          if (ekojit.title && entry.v8.title) {
            entry.titleMatchV8 = ekojit.title === entry.v8.title;
          }
        }
        if (useWebkit) {
          entry.webkit = await runCommand([opts.webkitBin, "--bench", url], {}, opts.timeoutMs);
          if (ekojit.ok && entry.webkit.ok && ekojit.ms > 0) {
            entry.ratioVsWebkit = Number((entry.webkit.ms / ekojit.ms).toFixed(2));
          }
        }
        results[idx] = entry;
        const fmtMem = (s: RunSample) => {
          const m = s.peakFootprintMb ?? s.peakRssMb;
          return m !== undefined ? `${m}MB` : "?";
        };
        const bStr = [
          entry.v8 ? `v8=${entry.v8.ok ? `${entry.v8.ms}ms/${fmtMem(entry.v8)}` : "ERR"}` : "",
          entry.webkit ? `wk=${entry.webkit.ok ? `${entry.webkit.ms}ms/${fmtMem(entry.webkit)}` : "ERR"}` : "",
        ].filter(Boolean).join(" ");
        console.log(`[${idx + 1}/${urls.length}] ${url} | ekojit=${ekojit.ok ? `${ekojit.ms}ms/${fmtMem(ekojit)}` : "ERR"} ${bStr}`);
      } finally {
        rmSync(siteTmp, { recursive: true, force: true });
      }
    }
  }

  await Promise.all(Array.from({ length: opts.concurrency }, () => worker()));

  const ekojitOk = results.filter((r) => r.ekojit.ok);
  const summary = {
    total: results.length,
    ekojitPass: ekojitOk.length,
    ekojitP50Ms: percentile(ekojitOk.map((r) => r.ekojit.ms), 50),
    ekojitP90Ms: percentile(ekojitOk.map((r) => r.ekojit.ms), 90),
    ekojitP50RssMb: p50Field(ekojitOk.map((r) => r.ekojit), "peakRssMb"),
    ekojitP50FootprintMb: p50Field(ekojitOk.map((r) => r.ekojit), "peakFootprintMb"),
    ekojitJsErrors: results.reduce((sum, r) => sum + r.ekojit.jsErrors, 0),
    v8Pass: useV8 ? results.filter((r) => r.v8?.ok).length : undefined,
    v8P50Ms: useV8 ? percentile(results.filter((r) => r.v8?.ok).map((r) => r.v8!.ms), 50) : undefined,
    v8P50RssMb: useV8 ? p50Field(results.filter((r) => r.v8?.ok).map((r) => r.v8!), "peakRssMb") : undefined,
    v8P50FootprintMb: useV8 ? p50Field(results.filter((r) => r.v8?.ok).map((r) => r.v8!), "peakFootprintMb") : undefined,
    v8JsErrors: useV8 ? results.reduce((sum, r) => sum + (r.v8?.jsErrors ?? 0), 0) : undefined,
    webkitPass: useWebkit ? results.filter((r) => r.webkit?.ok).length : undefined,
    webkitP50Ms: useWebkit ? percentile(results.filter((r) => r.webkit?.ok).map((r) => r.webkit!.ms), 50) : undefined,
    webkitP50RssMb: useWebkit ? p50Field(results.filter((r) => r.webkit?.ok).map((r) => r.webkit!), "peakRssMb") : undefined,
    webkitP50FootprintMb: useWebkit ? p50Field(results.filter((r) => r.webkit?.ok).map((r) => r.webkit!), "peakFootprintMb") : undefined,
    fasterThanV8: useV8 ? results.filter((r) => r.ekojit.ok && r.v8?.ok && r.ekojit.ms <= r.v8.ms).length : undefined,
    fasterThanWebkit: useWebkit ? results.filter((r) => r.ekojit.ok && r.webkit?.ok && r.ekojit.ms <= r.webkit.ms).length : undefined,
  };

  mkdirSync(dirname(opts.out), { recursive: true });
  writeFileSync(opts.out, JSON.stringify({ summary, results }, null, 2) + "\n");
  console.log("\n=== Top 100 A vs B Summary ===");
  console.log(JSON.stringify(summary, null, 2));
  console.log(`Report written to ${opts.out}`);
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
