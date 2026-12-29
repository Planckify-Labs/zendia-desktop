// Listens for external messages and ports from matching web pages (as Chrome MV3 Proton Pass does for account.proton.me).
chrome.runtime.onMessageExternal.addListener((message, sender, sendResponse) => {
  const senderOk =
    sender &&
    sender.id === undefined &&
    typeof sender.origin === "string" &&
    sender.origin.startsWith("http://127.0.0.1:") &&
    sender.tab &&
    typeof sender.tab.id === "number";

  if (message && message.type === "fork") {
    setTimeout(() => sendResponse({ type: "success", senderOk, payload: message.payload }), 10);
    return true;
  }
  if (message && message.type === "probe") {
    sendResponse({ authenticated: false, senderOk });
  }
});

chrome.runtime.onConnectExternal.addListener((port) => {
  const senderOk = port.sender && port.sender.id === undefined && typeof port.sender.origin === "string";
  port.onMessage.addListener((msg) => {
    port.postMessage({ echo: msg, name: port.name, senderOk });
  });
});
