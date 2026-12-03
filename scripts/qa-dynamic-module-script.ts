// Live ps-qa witness for reactive module entry/dependency loading and retirement.
const host = Bun.env.QA_HOST_BIN ?? `${import.meta.dir}/../target/release/chuzz-headless`;
const qa = Bun.env.PS_QA_BIN ?? `${process.env.HOME}/.cargo/bin/ps-qa`;
type Mode = "success" | "entry-error" | "leaf-error" | "navigate";

async function within<T>(promise: Promise<T>, ms: number, message: string): Promise<T> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    return await Promise.race([promise, new Promise<never>((_, reject) => {
      timer = setTimeout(() => reject(new Error(message)), ms);
    })]);
  } finally {
    clearTimeout(timer);
  }
}

async function run(mode: Mode) {
  const entry = Promise.withResolvers<void>(), leaf = Promise.withResolvers<void>();
  const done = Promise.withResolvers<void>();
  const entryGate = Promise.withResolvers<void>(), leafGate = Promise.withResolvers<void>();
  let entryCount = 0, leafCount = 0;
  const js = (text: string) => new Response(text, {
    headers: { "content-type": "application/javascript" },
  });
  const html = (text: string) => new Response(text, { headers: { "content-type": "text/html" } });
  const server = Bun.serve({
    hostname: "127.0.0.1", port: 0, idleTimeout: 30,
    async fetch(request) {
      switch (new URL(request.url).pathname) {
        case "/entry.mjs":
          entryCount++;
          entry.resolve();
          await entryGate.promise;
          if (mode === "entry-error") return new Response("missing", { status: 404 });
          return js("import {left} from './left.mjs'; import {right} from './right.mjs'; window.events.push('entry:'+(left+right)+':'+(document.currentScript===null));");
        case "/left.mjs":
          return js("import {value} from './leaf.mjs'; window.events.push('left'); export const left=value+1;");
        case "/right.mjs":
          return js("import {value} from './leaf.mjs'; window.events.push('right'); export const right=value+2;");
        case "/leaf.mjs":
          leafCount++;
          leaf.resolve();
          await leafGate.promise;
          if (mode === "leaf-error") return new Response("missing", { status: 404 });
          return js("window.events.push('leaf'); export const value=4;");
        case "/done":
          done.resolve();
          return new Response("ok");
        default:
          return html(`<!doctype html><html><body><button id="go">Go</button><script>
window.events = [];
document.querySelector("#go").onclick = () => {
  window.events.push("start");
  const script = document.createElement("script");
  script.type = "module";
  script.src = "/entry.mjs";
  script.onload = () => {
    window.events.push("load");
    Promise.resolve().then(() => window.events.push("microtask"));
  };
  script.onerror = () => window.events.push("error");
  document.body.appendChild(script);
  const tail = document.createElement("script");
  tail.textContent = "window.events.push('tail');fetch('/done')";
  document.body.appendChild(tail);
  setTimeout(() => window.events.push("timer"), 50);
};
</script></body></html>`);
      }
    },
  });
  const successor = Bun.serve({
    hostname: "127.0.0.1", port: 0,
    fetch() { return html("<!doctype html><title>successor</title><p>successor</p>"); },
  });
  const child = Bun.spawn([host, server.url.href], { stdout: "pipe", stderr: "inherit" });
  const watchdog = setTimeout(() => {
    entryGate.resolve();
    leafGate.resolve();
    child.kill("SIGTERM");
  }, 20000);
  try {
    const reader = child.stdout.getReader();
    let text = "", descriptor = "";
    try {
      while (!descriptor) {
        const item = await reader.read();
        if (item.done) throw new Error("headless host exited before its control descriptor");
        text += new TextDecoder().decode(item.value);
        descriptor = text.match(/\/[^\r\n]*control\/[^\r\n]+\.json/)?.[0] ?? "";
      }
    } finally {
      reader.releaseLock();
    }
    async function evaluate(script: string) {
      const process = Bun.spawn([qa, "--descriptor", descriptor, "--request-timeout-ms", "5000",
        "eval", script], { stdout: "pipe", stderr: "pipe" });
      const [out, err, status] = await Promise.all([
        new Response(process.stdout).text(), new Response(process.stderr).text(), process.exited,
      ]);
      if (status !== 0) throw new Error(err || out);
      return JSON.parse(out.trim());
    }
    await evaluate("document.querySelector('#go').click(); true");
    await within(entry.promise, 5000, "entry request not started");
    await Bun.sleep(250);
    const first = await evaluate("window.events");
    if (first.join(",") !== "start,timer") throw new Error("module entry blocks page turns");
    entryGate.resolve();

    if (mode !== "entry-error") {
      await within(leaf.promise, 5000, "leaf request not started");
      const second = await evaluate("window.events");
      if (second.join(",") !== "start,timer") throw new Error("dependency blocks page turns");
      if (mode === "navigate") {
        await evaluate("location.assign(" + JSON.stringify(successor.url.href) + "); true");
        let navigated = false;
        for (let i = 0; i < 30; i++) {
          await Bun.sleep(100);
          try {
            if (await evaluate("document.title") === "successor") { navigated = true; break; }
          } catch {
            // The old document may retire between control requests.
          }
        }
        if (!navigated) throw new Error("successor not ready");
        leafGate.resolve();
        const retiredCompleted = await Promise.race([
          done.promise.then(() => true), Bun.sleep(700).then(() => false),
        ]);
        if (retiredCompleted) throw new Error("retired module evaluated");
        return;
      }
      leafGate.resolve();
    }
    // Completion must wake the page owner before any further control request.
    await within(done.promise, 5000, "network completion did not wake document");
    const final = await evaluate("window.events");
    const expected = mode === "entry-error" ? "start,timer,error,tail"
      : mode === "leaf-error" ? "start,timer,load,microtask,tail"
      : "start,timer,leaf,left,right,entry:11:true,load,microtask,tail";
    if (entryCount !== 1 || leafCount !== (mode === "entry-error" ? 0 : 1)
        || final.join(",") !== expected) {
      throw new Error("module graph event order mismatch: " + JSON.stringify(final));
    }
  } finally {
    clearTimeout(watchdog);
    entryGate.resolve();
    leafGate.resolve();
    child.kill("SIGTERM");
    await child.exited;
    server.stop(true);
    successor.stop(true);
  }
}

for (const mode of ["success", "entry-error", "leaf-error", "navigate"] as const) {
  await run(mode);
  console.log("PASS dynamic module script: " + mode);
}
