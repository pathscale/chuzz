// bun scripts/qa-shader-graph.ts [--compare [--renderer [--empty]]]
// QA_HOST_BIN selects Chuzz. CHROME_BIN selects installed Chrome for the A/B.
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

const compare = Bun.argv.includes("--compare");
const rendererOnly = Bun.argv.includes("--renderer");
const empty = Bun.argv.includes("--empty");
if ((rendererOnly && !compare) || (empty && !rendererOnly)) {
  throw Error("Use --compare --renderer for renderer measurements and add --empty for the control");
}
const page = join(import.meta.dir, "fixtures/shader-graph");
if (!compare) {
  const qa = Bun.env.PS_QA_BIN ?? "ps-qa";
  const host = Bun.env.QA_HOST_BIN ?? join(import.meta.dir, "../target/release/chuzz-headless");
  const scratch = await mkdtemp(join(process.platform === "darwin" ? "/tmp" : tmpdir(), "shader-qa-"));
  let code;
  try {
    const verdict = Bun.spawnSync([qa, "qa-hosted", "--app", join(import.meta.dir, "..", "ps-qa.ron"), "--host", host,
    "--page", join(page, "index.html"), "--checks", join(page, "checks")],
    { cwd: join(import.meta.dir, ".."), stdout: "inherit", stderr: "inherit", env: {...Bun.env, CHUZZ_CONTROL_DIR:scratch, CHUZZ_CACHE_DIR:scratch, CHUZZ_PROFILE_DIR:scratch} });
    code = verdict.exitCode ?? 1;
  } finally { await rm(scratch,{recursive:true,force:true}); }
  process.exit(code);
}
const temp = await mkdtemp(join(tmpdir(), "shader-graph-qa-"));
const fixture = await Bun.file(join(page, "traversal.js")).text();
try {
  async function loadCounter() {
    const {dlopen, ptr} = await import("bun:ffi");
    const lib = join(temp, "counter.dylib");
    const build = Bun.spawnSync(["xcrun", "clang", "-O2", "-dynamiclib",
      join(import.meta.dir, "qa-browser-tree-counter.c"), "-o", lib]);
    if (build.exitCode) throw Error(build.stderr.toString());
    const counter = dlopen(lib, {snapshot_with_cpu:{args:["i32","ptr","i32"],returns:"i32"}});
    return (pid: number, rows: BigUint64Array) => counter.symbols.snapshot_with_cpu(pid, ptr(rows), 512);
  }
  const snapshot = await loadCounter();
  async function run(engine: string) {
    const rows = new BigUint64Array(512 * 4);
    const counts = new Map<number, number>();
    const cpu = new Map<number, number>();
    let peak = 0;
    let browser: ReturnType<typeof Bun.spawn>;
    const selected = new Set<number>();
    function selectRenderers() {
      if (engine === "chuzz") {
        selected.add(browser.pid);
        return;
      }
      const size = snapshot(browser.pid, rows);
      for (let i = 0; i < size; i++) {
        const pid = Number(rows[4*i]);
        const command = Bun.spawnSync(["ps", "-p", String(pid), "-o", "command="]);
        if (command.exitCode === 0 && /(?:^|\s)--type=renderer(?:\s|$)/.test(command.stdout.toString())) selected.add(pid);
      }
      if (!selected.size) throw Error("Chrome renderer unavailable");
    }
    function sample() {
      const size = snapshot(browser.pid, rows);
      if (size <= 0) throw Error("Process counters unavailable");
      let footprint = 0;
      for (let i = 0; i < size; i++) {
        if (rendererOnly && !selected.has(Number(rows[4*i]))) continue;
        counts.set(Number(rows[4*i]), Number(rows[4*i+1]));
        cpu.set(Number(rows[4*i]), Number(rows[4*i+3]));
        footprint += Number(rows[4*i+2]);
      }
      peak = Math.max(peak, footprint);
      return { cpuNs: [...cpu.values()].reduce((a,b)=>a+b,0), instructions: [...counts.values()].reduce((a,b)=>a+b,0), footprint };
    }
    const done = Promise.withResolvers<{count:number, ms:number, instructions:number, peakBytes:number, cpuMs:number}>();
    let startCpuNs = 0;
    let start = 0, timer: ReturnType<typeof setInterval>;
    const server = Bun.serve({hostname:"127.0.0.1",port:0,async fetch(req) {
      const path = new URL(req.url).pathname;
      if (rendererOnly && path === "/prepare") {
        try { selectRenderers(); } catch (error) { done.reject(error); }
        return new Response("ready");
      }
      if (path === "/start") {
        const baseline = sample();
        startCpuNs = baseline.cpuNs;
        start = baseline.instructions;
        peak = baseline.footprint;
        timer = setInterval(sample, 5);
        return new Response("go");
      }
      if (path === "/done") {
        const end = sample();
        try {
          const result = await req.json();
          if (result.count !== (empty ? 0 : 1500) || result.error || !(empty ? result.ms >= 0 : result.ms > 0)) throw Error(JSON.stringify(result));
          done.resolve({count:result.count, ms:result.ms, instructions:end.instructions-start, peakBytes:peak, cpuMs:(end.cpuNs-startCpuNs)/1e6});
        } catch (error) { done.reject(error); }
        return new Response("ok");
      }
      return new Response('<script>'+fixture+`
        ${rendererOnly ? 'fetch("/prepare").then(()=>fetch("/start"))' : 'fetch("/start")'}.then(()=>{let result;try{const begin=performance.now();const count=${empty ? "0" : "runTraversal()"};
        result={count,ms:performance.now()-begin}}catch(e){result={error:String(e)}}
        return fetch("/done",{method:"POST",body:JSON.stringify(result)})});
      </script>`,{headers:{"Content-Type":"text/html"}});
    }});
    const chrome = engine === "chrome";
    const profile = await mkdtemp(join(temp,"profile-"));
    const host = chrome ? Bun.env.CHROME_BIN ?? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"
      : Bun.env.QA_HOST_BIN ?? join(import.meta.dir,"../target/release/chuzz-headless");
    try {
      browser = Bun.spawn([host,...(chrome ? ["--headless=new","--no-first-run","--no-default-browser-check",
        "--disable-background-networking","--disable-component-update","--user-data-dir="+profile] : []),
        server.url.href],{stdout:"ignore",stderr:"inherit"});
      const timeout = setTimeout(()=>done.reject(Error("Shader traversal timed out")),30000);
      try {
        return await Promise.race([done.promise,browser.exited.then(code=>{throw Error("Early exit "+code)})]);
      } finally { clearTimeout(timeout);clearInterval(timer!);browser.kill();await browser.exited; }
    } finally { server.stop(true); }
  }
    const samples = {chrome: [] as Awaited<ReturnType<typeof run>>[], chuzz: [] as Awaited<ReturnType<typeof run>>[]};
    for (const engine of ["chrome","chuzz","chuzz","chrome","chrome","chuzz"] as const) {
      const result = await run(engine);
      samples[engine].push(result);
      console.log(JSON.stringify({engine,...(rendererOnly ? {scope:"renderer",empty} : {}),...result}));
    }
    for (const metric of ["instructions","ms","peakBytes","cpuMs"] as const) {
      const median = (engine:"chrome"|"chuzz")=>samples[engine].map(r=>r[metric]).sort((a,b)=>a-b)[1];
      const actual=median("chuzz"),goal=median("chrome");
      console.log(JSON.stringify({metric,actual,goal,pass:actual<=goal}));
      if (!empty && actual>goal) process.exitCode=1;
    }
} finally {await rm(temp,{recursive:true,force:true,maxRetries:5,retryDelay:100});}
