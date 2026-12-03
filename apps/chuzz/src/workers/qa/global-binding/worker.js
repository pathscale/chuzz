importScripts("./helper.js");
self.onmessage = event => {
  try {
    postMessage([self.multiplier, multiplier, typeof multiplier, event.data * multiplier].join(","));
  } catch (error) {
    postMessage(error.name + ": " + error.message);
  }
};
