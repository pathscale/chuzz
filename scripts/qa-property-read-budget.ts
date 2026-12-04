// Run with QA_HOST_BIN=/path/to/chuzz-headless bun scripts/qa-property-read-budget.ts
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";

if (process.platform !== "darwin" || process.arch !== "arm64") {
  throw Error("This instruction reference requires Apple Silicon hardware counters");
}
const host = Bun.env.QA_HOST_BIN ?? join(import.meta.dir, "../target/release/chuzz-headless");
// Apple M4 Max standalone V8 reference: (364826434 - 352994739) / 60000.
const goal = 198;
const dir = await mkdtemp(join(tmpdir(), "chuzz-property-budget-"));
const counter = join(dir, "counter");

function instructions(pid: number) {
  const r = Bun.spawnSync([counter, String(pid)]);
  const count = Number(r.stdout.toString().trim());
  if (r.exitCode !== 0 || !Number.isSafeInteger(count) || count <= 0) {
    throw Error("Cannot read retired instructions for Chuzz");
  }
  return count;
}

async function run(n: number) {
  const checksum = n === 60000 ? 1979488 : 3960000;
  const done = Promise.withResolvers<number>();
  let start: number | undefined;
  let child: ReturnType<typeof Bun.spawn>;
  const script = `
    function identity(a,b) { return 1; }
    function read(obj,key) { return obj[key]; }
    const objects=[];
    for (let i=0;i<64;i++) objects.push({red:i,green:i+1,blue:i+2,alpha:i+3});
    const names=['red','green','blue','alpha'];
    let result=0;
    for (let i=0;i<${n};i++) result+=(read(objects[i%64],names[i%4]));
    fetch('/done?result='+result);`;
  const server = Bun.serve({
    hostname: "127.0.0.1", port: 0,
    fetch(req) {
      const url = new URL(req.url);
      if (url.pathname === "/case.js") {
        start = instructions(child.pid);
        return new Response(script, { headers: { "Content-Type": "application/javascript" } });
      }
      if (url.pathname === "/done") {
        if (start === undefined || url.searchParams.get("result") !== String(checksum)) {
          done.reject(Error("Missing start counter or incorrect guest checksum"));
        } else {
          done.resolve(instructions(child.pid) - start);
        }
        return new Response(null, {status: 204});
      }
      return new Response('<!doctype html><script src="/case.js"></script>', {
        headers: {"Content-Type": "text/html"},
      });
    },
  });
  try {
    child = Bun.spawn([host, server.url.href], {stdout: "ignore", stderr: "inherit"});
    const timer = setTimeout(() => done.reject(Error("Browser timed out")), 20000);
    try {
      return await Promise.race([done.promise, child.exited.then(code => {
        throw Error("Browser exited before benchmark completion: " + code);
      })]);
    } finally {
      clearTimeout(timer);
      child.kill();
      await child.exited;
    }
  } finally {
    server.stop(true);
  }
}

try {
  const compiled = Bun.spawnSync(["xcrun", "clang", "-O2",
    join(import.meta.dir, "qa-property-read-counter.c"), "-o", counter]);
  if (compiled.exitCode !== 0) throw Error(compiled.stderr.toString());
  const short: number[] = [], long: number[] = [];
  for (const n of [60000, 120000, 120000, 60000, 60000, 120000]) {
    (n === 60000 ? short : long).push(await run(n));
  }
  const median = (runs: number[]) => [...runs].sort((a, b) => a - b)[1];
  const actual = (median(long) - median(short)) / 60000;
  if (!Number.isFinite(actual) || actual <= 0) throw Error("Invalid instruction slope");
  console.log(JSON.stringify({short, long, instructionsPerIteration: actual, goal, pass: actual <= goal}));
  if (actual > goal) process.exitCode = 1;
} finally {
  await rm(dir, {recursive: true, force: true});
}
