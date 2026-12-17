// Checks the tab primitives every extension leans on, as a real one uses them. Each check prints one line,
// `ZTEST <name> ok|FAIL <detail>`, which Zendia/Tests/Extensions/tab-primitives/run.py reads from the browser's log.
// Found with AdGuard (2026-12-18): it awaits tabs.create for its first-run page, and a rejected tabs.create left
// it on "Loading extension..." forever.

const report = (name, ok, detail = "") => console.log("ZTEST", name, ok ? "ok" : "FAIL", String(detail));
const page = (query) => chrome.runtime.getURL("page.html" + query);
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
// Zendia names a tab without a view (restored and not yet shown) from 2^40 up.
const UNLOADED_IDS = 2 ** 40;

async function check(name, body) {
  try {
    const detail = await body();
    report(name, true, detail ?? "");
  } catch (error) {
    report(name, false, error && error.message ? error.message : error);
  }
}

async function until(what, predicate, timeoutMs = 20000) {
  const end = Date.now() + timeoutMs;
  for (;;) {
    const tabs = await chrome.tabs.query({});
    const found = tabs.find(predicate);
    if (found) return found;
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}: ` + JSON.stringify(tabs.map((t) => [t.id, t.url, t.status])));
    await sleep(250);
  }
}

async function run() {
  // Tabs a previous run left, restored without views: the second launch checks they can be navigated.
  const atStart = await chrome.tabs.query({});
  console.log("ZTEST-INFO tabs at start", JSON.stringify(atStart.map((t) => [t.id, t.url, t.status])));
  const restored = atStart.filter((t) => t.id >= UNLOADED_IDS && (t.url || "").startsWith(page("")));

  let created;
  await check("tabs.create", async () => {
    created = await chrome.tabs.create({ url: page("?first") });
    if (!Number.isInteger(created.id)) throw new Error("no tab id: " + JSON.stringify(created));
    return created.id;
  });
  await check("tabs.duplicate", async () => {
    const duplicate = await chrome.tabs.duplicate(created.id);
    if (!Number.isInteger(duplicate.id) || duplicate.id === created.id) throw new Error("bad duplicate: " + JSON.stringify(duplicate));
    return duplicate.id;
  });
  await check("windows.create", async () => {
    const window = await chrome.windows.create({ url: page("?window") });
    if (!Number.isInteger(window.id)) throw new Error("no window id: " + JSON.stringify(window));
    await until("the window's page", (t) => t.url === page("?window"));
    return window.id;
  });

  if (restored.length > 0) {
    await check("tabs.update on an unloaded tab", async () => {
      const target = restored[0];
      const updated = await chrome.tabs.update(target.id, { url: page("?woken") });
      if (!Number.isInteger(updated.id)) throw new Error("no tab: " + JSON.stringify(updated));
      const loaded = await until("the woken tab to load", (t) => t.url === page("?woken") && t.status === "complete");
      return `${target.id} -> ${loaded.id}`;
    });
    await check("tabs.reload on an unloaded tab", async () => {
      const others = (await chrome.tabs.query({})).filter((t) => t.id >= UNLOADED_IDS && (t.url || "").startsWith(page("")));
      if (others.length === 0) return "skipped: one restored tab";
      const url = others[0].url;
      const live = async () => (await chrome.tabs.query({})).filter((t) => t.id < UNLOADED_IDS && t.url === url && t.status === "complete").length;
      const before = await live();
      await chrome.tabs.reload(others[0].id);
      for (const end = Date.now() + 20000; (await live()) <= before; await sleep(250)) {
        if (Date.now() > end) throw new Error("the reloaded tab did not load " + url);
      }
      return others[0].id;
    });
  }
  report("phase-done", true, restored.length > 0 ? "with restored tabs" : "fresh");
}

chrome.runtime.onMessage.addListener((message, sender, respond) => {
  if (message !== "navigate-me") return false;
  (async () => {
    await check("tabs.update by id from a query", async () => {
      const [found] = await chrome.tabs.query({ url: page("?first") });
      if (!found) throw new Error("tabs.query did not find the page");
      const updated = await chrome.tabs.update(found.id, { url: page("?first#updated") });
      await until("the update to land", (t) => t.url === page("?first#updated"));
      return updated.id;
    });
    respond(true);
  })();
  return true;
});

run();
