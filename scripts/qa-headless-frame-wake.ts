// A control request can wake the renderer, so the page reports completion over HTTP.
const host = Bun.env.QA_HOST_BIN ?? `${import.meta.dir}/../target/release/chuzz-headless`;
const frames = Promise.withResolvers<void>();
const page = `<!doctype html><title>Frame scheduling</title><script>
  setTimeout(() => {
    let count = 0;
    let first;
    function frame() {
      if (count === 0) first = performance.now();
      if (++count === 3) fetch(performance.now() - first >= 24 ? "/finished" : "/burst");
      else requestAnimationFrame(frame);
    }
    requestAnimationFrame(frame);
  }, 30);
  setTimeout(() => {}, 30000);
</script>`;

const server = Bun.serve({
  hostname: "127.0.0.1",
  port: 0,
  fetch(request) {
    switch (new URL(request.url).pathname) {
      case "/":
        return new Response(page, { headers: { "content-type": "text/html" } });
      case "/burst":
        frames.reject(new Error("Three animation frames ran within one refresh interval"));
        return new Response(null, { status: 204 });
      case "/finished":
        frames.resolve();
        return new Response(null, { status: 204 });
      default:
        return new Response(null, { status: 404 });
    }
  },
});

try {
  const child = Bun.spawn([host, server.url.href], { stdout: "ignore", stderr: "inherit" });
  const deadline = setTimeout(() => frames.reject(new Error("Three frames did not run within 10 seconds")), 10000);
  try {
    await Promise.race([
      frames.promise,
      child.exited.then(code => { throw new Error(`Headless host exited with status ${code}`); }),
    ]);
    console.log("PASS three animation frames ran without a control request");
  } finally {
    clearTimeout(deadline);
    child.kill("SIGTERM");
    await child.exited;
  }
} finally {
  server.stop(true);
}
