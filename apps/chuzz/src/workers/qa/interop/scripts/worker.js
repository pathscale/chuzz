import { factor } from "./helper.js";
const dynamic = await import("./helper.js");

onmessage = event => {
  if (event.data !== "arm" || self.onmessage !== onmessage) {
    throw new Error("initial handler or dispatch order");
  }
  queueMicrotask(() => { self.onmessage = reply; });
};

async function reply(event) {
  try {
    if (onmessage !== reply || globalThis.onmessage !== reply) {
      throw new Error("handler bindings diverged");
    }
    if (dynamic.factor !== factor) throw new Error("dynamic import");
    const response = await self.fetch("./payload.json");
    if (!response.ok) throw new Error("HTTP " + response.status);
    const payload = await response.json();
    setTimeout(() => postMessage(event.data * factor + payload.offset), 1);
  } catch (error) {
    postMessage(String(error));
  }
}
