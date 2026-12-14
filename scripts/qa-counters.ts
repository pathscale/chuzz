import { dlopen } from "bun:ffi";
import { join } from "node:path";

export function loadCounters(dir: string) {
  if (process.platform !== "darwin") throw Error("Process counters require macOS");
  const build = Bun.spawnSync(["cargo", "build", "--release", "--manifest-path",
    join(import.meta.dir, "qa-counters/Cargo.toml"), "--target-dir", dir]);
  if (build.exitCode !== 0) throw Error(build.stderr.toString());
  return dlopen(join(dir, "release/libqa_counters.dylib"), {
    instructions: {args: ["i32"], returns: "u64"},
    snapshot_with_cpu: {args: ["i32", "ptr", "i32"], returns: "i32"},
  });
}
