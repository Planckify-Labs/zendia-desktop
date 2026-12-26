const pages = { urls: ["<all_urls>"], types: ["main_frame"] };
const answer = details => (details.url.includes("/held.html") ? new Promise(() => {}) : {});
chrome.webRequest.onHeadersReceived.addListener(answer, pages, ["blocking"]);
