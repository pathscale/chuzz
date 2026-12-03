// Live ps-qa witness: a pending HTTP classic script must not block page timers.
const host = Bun.env.QA_HOST_BIN ?? `${import.meta.dir}/../target/release/chuzz-headless`;
const qa = Bun.env.PS_QA_BIN ?? `${process.env.HOME}/.cargo/bin/ps-qa`;
const delay = 1600;
const server = Bun.serve({
  hostname: "127.0.0.1",
  port: 0,
  async fetch(request) {
    switch (new URL(request.url).pathname) {
      case "/slow.js":
        await Bun.sleep(delay);
        return new Response("window.events.push('script'); window.runs++;", {
          headers: { "content-type": "application/javascript" },
        });
      case "/missing.js":
        return new Response("missing", { status: 404 });
      default:
        return new Response(`<!doctype html><html><body><button id="go">Go</button>
<script>
window.events = [];
window.runs = 0;
document.querySelector("#go").onclick = () => {
  window.events.push("start");
  const script = document.createElement("script");
  script.src = "/slow.js";
  script.onload = () => {
    window.events.push("load");
    const missing = document.createElement("script");
    missing.src = "/missing.js";
    missing.onerror = () => window.events.push("error");
    document.body.appendChild(missing);
  };
  script.onerror = () => window.events.push("unexpected-error");
  document.body.appendChild(script);
  setTimeout(() => window.events.push("timer"), 100);
};
</script></body></html>`, { headers: { "content-type": "text/html" } });
    }
  },
});
const child = Bun.spawn([host, server.url.href], { stdout: "pipe", stderr: "inherit" });
const deadline = setTimeout(() => child.kill("SIGTERM"), 30000);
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

  const start = performance.now();
  await evaluate("document.querySelector('#go').click(); true");
  await Bun.sleep(300);
  const inspect = "({events:window.events,runs:window.runs})";
  const first = await evaluate(inspect);
  if (first.events.join(",") !== "start,timer" || first.runs !== 0) {
    throw new Error("pending script blocked the timer: " + JSON.stringify(first));
  }

  let final = first;
  while (performance.now() - start < delay + 10000 && !final.events.includes("error")) {
    await Bun.sleep(200);
    final = await evaluate(inspect);
  }
  if (final.events.join(",") !== "start,timer,script,load,error" || final.runs !== 1) {
    throw new Error("script completion did not preserve event order: " + JSON.stringify(final));
  }
  console.log("PASS dynamic classic script: timer, exactly one evaluation, load, error");
} finally {
  clearTimeout(deadline);
  child.kill("SIGTERM");
  await child.exited;
  server.stop(true);
}
