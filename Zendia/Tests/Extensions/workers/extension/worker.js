// importScripts(), a fetch of one of the extension's files, and WebAssembly, which the extension's policy allows.
(async () => {
  try {
    importScripts("/part.js");
    if (self.part !== 7) throw new Error("importScripts() ran nothing");
    const manifest = await (await fetch("/manifest.json")).json();
    if (manifest.name !== "Zendia workers check") throw new Error("fetch() got something else");
    await WebAssembly.compile(new Uint8Array([0, 97, 115, 109, 1, 0, 0, 0]));
    postMessage("ok");
  } catch (error) {
    postMessage(String(error));
  }
})();
