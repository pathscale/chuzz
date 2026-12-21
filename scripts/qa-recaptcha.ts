// Offline reCAPTCHA Enterprise QA: the real saved release runs in chuzz-headless
// under its real host names, and ps-qa clicks the checkbox through hit-testing.
//
// Google's files are not in this repository. CHUZZ_RECAPTCHA_DIR names a saved
// release (recaptcha__en.js, anchor/anchor.html, anchor/styles.css); without it
// the run is skipped. See crates/chuzz-qa-fixture/src/recaptcha.rs.
import { mkdtemp, mkdir, rm } from "node:fs/promises";
import { dirname, join, resolve } from "node:path";

const repository = resolve(import.meta.dir, "..");
const release = process.env.CHUZZ_RECAPTCHA_DIR;
const host = process.env.QA_HOST_BIN || join(repository, "target/release/chuzz-headless");
const fixtureBin = process.env.CHUZZ_QA_FIXTURE_BIN || join(repository, "target/release/chuzz-qa-fixture");
const qa = process.env.PS_QA_BIN || join(dirname(repository), "ps-observability/target/release/ps-qa");
const platform = join(repository, "apps/chuzz/src/platform/qa");
// Not the visible-app suite's ports, so both can run at once.
const front = 49133;
const upstream = 49134;
const hosts = ["www.google.com", "www.gstatic.com", "fonts.gstatic.com"];

if (!release) {
  console.log("SKIP: set CHUZZ_RECAPTCHA_DIR to a saved reCAPTCHA release to run this suite");
  process.exit(0);
}

async function announced(child: Bun.Subprocess<"ignore", "pipe", "inherit">, marker: string) {
  const reader = child.stdout.getReader();
  const decoder = new TextDecoder();
  let seen = "";
  const deadline = Date.now() + 10000;
  while (Date.now() < deadline) {
    const { value, done } = await reader.read();
    if (done) { break; }
    seen += decoder.decode(value);
    if (seen.includes(marker)) { reader.releaseLock(); return; }
  }
  throw new Error(`no "${marker}" announcement; output so far:\n${seen}`);
}

const work = await mkdtemp("/tmp/chuzz-recaptcha-");
const children: Bun.Subprocess[] = [];
try {
  const tls = join(work, "tls");
  await mkdir(tls, { mode: 0o700 });
  const fixture = Bun.spawn([fixtureBin, "--port", String(upstream), "--recaptcha-dir", release],
    { stdin: "ignore", stdout: "pipe", stderr: "inherit" });
  children.push(fixture);
  await announced(fixture, "QA fixture:");
  const proxy = Bun.spawn(["bun", join(repository, "scripts/qa-h2-front.ts"), "--dir", tls,
    "--listen", String(front), "--upstream", String(upstream)],
    { stdin: "ignore", stdout: "pipe", stderr: "inherit" });
  children.push(proxy);
  await announced(proxy, "h2 front");

  const profile = join(work, "profile");
  await mkdir(profile, { recursive: true });
  const run = Bun.spawn([qa, "--app", join(platform, "ps-qa.ron"), "qa-hosted", "--host", host,
    "--page", "https://www.google.com/sorry/index?q=rust", "--checks", join(platform, "checks/recaptcha.ron"),
    "--startup-timeout", "60"], {
    stdin: "ignore", stdout: "inherit", stderr: "inherit",
    env: {
      ...process.env, PS_QA_HEADLESS: "true", CHUZZ_HEADLESS_MODE: "qa",
      CHUZZ_PROFILE_DIR: profile, CHUZZ_CONTROL_DIR: join(profile, "control"),
      SSL_CERT_FILE: join(tls, "ca.pem"),
      CHUZZ_CONNECT_TO: hosts.map(name => `${name}:443:127.0.0.1:${front}`).join(","),
      // A debug host compiles the 882 KB bundle on a deep stack.
      RUST_MIN_STACK: "67108864",
    },
  });
  children.push(run);
  const timer = setTimeout(() => run.kill(), 240000);
  const code = await run.exited;
  clearTimeout(timer);
  if (code !== 0) { throw new Error(`reCAPTCHA QA failed (exit ${code})`); }
  console.log("PASS: recaptcha");
} finally {
  for (const child of children) {
    if (child.exitCode === null) { child.kill(); await child.exited; }
  }
  await rm(work, { recursive: true, force: true });
}
