/**
 * Rewrite the generated layout bundle's boundary import to the Solid 2 arm.
 */
import { readFileSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";

const entry = resolve(import.meta.dirname, "..", "local-ui", "bundle", "index.ts");
const SOLID_2 = "solid-layouts/solid-2/application-boundary";
const SOLID_1 = "solid-layouts/application-boundary";

const source = readFileSync(entry, "utf8");
if (source.includes(SOLID_2)) {
  writeFileSync(entry, source.replaceAll(SOLID_2, SOLID_1));
}
