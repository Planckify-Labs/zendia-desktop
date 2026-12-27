// Checks that an extension's page can run workers from the extension's own files, as Proton Pass does for everything it
// decrypts. Each check prints one line, `ZTEST <name> ok|FAIL <detail>`, which ../run.py reads from the browser's log.

const report = (name, ok, detail = "") => console.log("ZTEST", name, ok ? "ok" : "FAIL", String(detail));

function answerOf(worker) {
  return new Promise((resolve, reject) => {
    worker.onmessage = (event) => resolve(event.data);
    worker.onerror = () => reject(new Error("the worker's script did not load"));
    setTimeout(() => reject(new Error("no answer from the worker")), 10000);
  });
}

async function check(name, start) {
  try {
    const answer = await answerOf(start());
    report(name, answer === "ok", answer);
  } catch (error) {
    report(name, false, error.message);
  }
}

(async () => {
  await check("a classic worker", () => new Worker("/worker.js"));
  await check("a module worker", () => new Worker("/worker.mjs", { type: "module" }));
  await check("a missing worker fails", () => {
    const worker = new Worker("/none.js");
    const relay = {};
    worker.onerror = () => relay.onmessage({ data: "ok" });
    worker.onmessage = () => relay.onmessage({ data: "it ran" });
    return relay;
  });
})();
