// Tells the page where the extension's files are, which a hostile page could learn too.
document.documentElement.dataset.extension = chrome.runtime.getURL("");
