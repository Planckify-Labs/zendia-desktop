// The first page asks the background to navigate it by id, as AdGuard's first-run page asks for its thank-you page.
if (location.search === "?first" && !location.hash) {
  chrome.runtime.sendMessage("navigate-me");
}
