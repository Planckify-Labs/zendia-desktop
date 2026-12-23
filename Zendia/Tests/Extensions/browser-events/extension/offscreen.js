// Has a DOM, which the background has not, and answers through messages as a real offscreen page does.
chrome.runtime.onMessage.addListener((message, sender, reply) => {
  if (message.parse) reply(new DOMParser().parseFromString(message.parse, "text/html").querySelector("b").textContent);
});
