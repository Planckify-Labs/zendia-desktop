// uBlock Origin for Firefox opens its dashboard with browser.tabs.create(details, callback), which Firefox accepts: the
// call returns nothing and the callback gets the tab. Refusing the callback left its dashboard button dead.
const report = (ok, detail) => console.log("ZTEST", "browser.tabs.create with a callback", ok ? "ok" : "FAIL", String(detail));
try {
  const returned = browser.tabs.create({ url: browser.runtime.getURL("page.html") }, (tab) => {
    const error = browser.runtime.lastError;
    if (error) report(false, error.message);
    else if (returned !== undefined) report(false, "it returned " + returned);
    else report(Boolean(tab) && Number.isInteger(tab.id), JSON.stringify(tab && tab.id));
  });
} catch (error) {
  report(false, error.message);
}
