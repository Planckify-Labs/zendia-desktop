// Checks what extensions learn of the browser and change in it: the user's bookmarks, notifications, offscreen pages,
// cookie changes and idle time. Each check prints one line, `ZTEST <name> ok|FAIL <detail>`, which run.py reads from the
// browser's log. `ZTEST-WANT <what>` asks run.py to act as the user.

const report = (name, ok, detail = "") => console.log("ZTEST", name, ok ? "ok" : "FAIL", String(detail));
const want = (what) => console.log("ZTEST-WANT", what);

function assert(condition, what, value) {
  if (!condition) throw new Error(what + ": " + JSON.stringify(value));
}

async function check(name, body) {
  try {
    report(name, true, (await body()) ?? "");
  } catch (error) {
    report(name, false, error && error.message ? error.message : error);
  }
}

// The next event that `matches`; listens from the moment it is called.
function next(event, matches = () => true, timeoutMs = 15000) {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => {
      event.removeListener(listener);
      reject(new Error("the event never came"));
    }, timeoutMs);
    function listener(...args) {
      if (!matches(...args)) return;
      clearTimeout(timer);
      event.removeListener(listener);
      resolve(args);
    }
    event.addListener(listener);
  });
}

async function run() {
  const { origin } = await (await fetch(chrome.runtime.getURL("config.json"))).json();

  await check("the user's bookmarks", async () => {
    const [root] = await chrome.bookmarks.getTree();
    const bar = root.children.find((node) => node.id === "1");
    assert(bar.children[0].title === "Folder" && bar.children[1].title === "User's own", "the toolbar", bar);
    const [inner] = bar.children[0].children;
    assert(inner.url === "https://inner.test/" && inner.dateAdded === 1700000000000, "in the folder", inner);
  });

  await check("bookmarks.create", async () => {
    const event = next(chrome.bookmarks.onCreated);
    const made = await chrome.bookmarks.create({ parentId: "1", title: "Kept", url: "https://kept.test/" });
    const [id, node] = await event;
    assert(id === made.id && node.title === "Kept" && node.index === 2, "onCreated", [id, node]);
    const [found] = await chrome.bookmarks.get(made.id);
    assert(found.url === "https://kept.test/" && found.parentId === "1", "get", found);
  });

  await check("bookmarks move, update, removeTree", async () => {
    const folder = await chrome.bookmarks.create({ title: "Temporary" });
    assert(folder.parentId === "2", "other bookmarks", folder);
    const page = await chrome.bookmarks.create({ parentId: "1", index: 1, title: "Page", url: "https://page.test/" });
    const moved = next(chrome.bookmarks.onMoved);
    await chrome.bookmarks.move(page.id, { parentId: folder.id });
    const [, info] = await moved;
    assert(info.parentId === folder.id && info.oldParentId === "1", "onMoved", info);
    await chrome.bookmarks.update(page.id, { title: "Renamed" });
    assert((await chrome.bookmarks.getChildren(folder.id))[0].title === "Renamed", "update");
    const removed = next(chrome.bookmarks.onRemoved);
    await chrome.bookmarks.removeTree(folder.id);
    assert((await removed)[0] === folder.id, "onRemoved");
    assert((await chrome.bookmarks.search("page.test")).length === 0, "gone");
  });

  await check("cookies.onChanged for an extension's cookie", async () => {
    const set = next(chrome.cookies.onChanged, (c) => c.cookie.name === "mine" && !c.removed);
    await chrome.cookies.set({ url: origin, name: "mine", value: "1" });
    const [change] = await set;
    assert(change.cookie.value === "1" && change.cause === "explicit", "set", change);
    const gone = next(chrome.cookies.onChanged, (c) => c.cookie.name === "mine" && c.removed);
    await chrome.cookies.remove({ url: origin, name: "mine" });
    await gone;
  });

  await check("cookies.onChanged for a page's cookie", async () => {
    const set = next(chrome.cookies.onChanged, (c) => c.cookie.name === "from-page");
    await chrome.tabs.create({ url: origin + "/cookie" });
    const [change] = await set;
    assert(change.cookie.value === "yes", "the cookie", change);
  });

  await check("offscreen.createDocument", async () => {
    const options = { url: "offscreen.html", reasons: ["DOM_PARSER"], justification: "to parse" };
    await chrome.offscreen.createDocument(options);
    const answer = await chrome.runtime.sendMessage({ parse: "<p>a <b>bold</b> word" });
    assert(answer === "bold", "the page's answer", answer);
    const contexts = await chrome.runtime.getContexts({ contextTypes: ["OFFSCREEN_DOCUMENT"] });
    assert(contexts.length === 1, "getContexts", contexts);
    const second = await chrome.offscreen.createDocument(options).then(() => "made", (error) => error.message);
    assert(second !== "made", "a second page", second);
    await chrome.offscreen.closeDocument();
    assert(!(await chrome.offscreen.hasDocument()), "still open");
    const missing = await chrome.offscreen.createDocument({ ...options, url: "none.html" }).then(() => "made", () => "no");
    assert(missing === "no", "a page that is not there", missing);
  });

  const notification = { type: "basic", iconUrl: "icon.svg", title: "Update ready", message: "Version 2 is here." };
  await check("notifications", async () => {
    const id = await chrome.notifications.create("first", { ...notification, requireInteraction: true });
    assert(id === "first", "id", id);
    assert((await chrome.notifications.getAll()).first, "getAll");
    assert(await chrome.notifications.update("first", { message: "Version 3 is here." }), "update");
    const closed = next(chrome.notifications.onClosed);
    assert(await chrome.notifications.clear("first"), "clear");
    const [closedId, byUser] = await closed;
    assert(closedId === "first" && byUser === false, "onClosed", [closedId, byUser]);
  });

  await check("a notification's button", async () => {
    const buttons = [{ title: "Install" }, { title: "Later" }];
    const pressed = next(chrome.notifications.onButtonClicked, () => true, 20000);
    await chrome.notifications.create("buttons", { ...notification, buttons, requireInteraction: true });
    want("button");
    const [id, index] = await pressed;
    assert(id === "buttons" && index === 1, "onButtonClicked", [id, index]);
  });

  await check("the user's own bookmark edit", async () => {
    const created = next(chrome.bookmarks.onCreated, () => true, 20000);
    want("bookmark");
    const [, node] = await created;
    assert(node.url.startsWith(origin), "onCreated", node);
  });

  await check("idle.onStateChanged", async () => {
    chrome.idle.setDetectionInterval(15);
    want("activity");
    await next(chrome.idle.onStateChanged, (state) => state === "idle", 30000);
    assert((await chrome.idle.queryState(15)) === "idle", "queryState");
    const back = next(chrome.idle.onStateChanged, (state) => state === "active");
    want("activity");
    await back;
  });
  report("phase-done", true);
}

run();
