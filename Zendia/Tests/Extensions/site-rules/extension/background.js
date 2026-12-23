// What the extension learns of the pages, for run.py to read in the log: `ZTEST-SAW <kind> <url>`.
const saw = (kind, url) => console.log("ZTEST-SAW", kind, url);
chrome.webRequest.onBeforeRequest.addListener((d) => saw("request", d.url), { urls: ["http://*/*"] });
chrome.webNavigation.onCommitted.addListener((d) => saw("navigation", d.url));
chrome.tabs.onUpdated.addListener(async (id, change, tab) => {
  if (change.status !== "complete") return;
  saw("tab", tab.url ?? "hidden");
  for (const host of ["127.0.0.1", "127.0.0.2"])
    saw("cookies", `${host}=${(await chrome.cookies.getAll({ domain: host })).length}`);
});
console.log("ZTEST-READY", chrome.runtime.id);
