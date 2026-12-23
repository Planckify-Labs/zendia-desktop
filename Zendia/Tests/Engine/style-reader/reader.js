// Extensions that restyle pages read every rule the moment a style sheet appears or changes. The engine runs this
// between its own steps, so a step that left a sheet half changed, or borrowed, takes the page down here.
const edited = new WeakSet();

function readRules(rules) {
    for (const rule of rules) {
        rule.cssText;
        if (rule.styleSheet) readSheet(rule.styleSheet);
        if (rule.cssRules) readRules(rule.cssRules);
    }
}

function readSheet(sheet) {
    let rules;
    try {
        rules = sheet.cssRules;
    } catch {
        return; // The sheet of another site.
    }
    readRules(rules);
    // One edit per sheet that leaves it as it was.
    if (edited.has(sheet)) return;
    edited.add(sheet);
    try {
        sheet.deleteRule(sheet.insertRule("@media not all { style-reader {} }", rules.length));
    } catch {
        // A sheet that is still being replaced.
    }
}

function readAll() {
    for (const sheet of [...document.styleSheets, ...document.adoptedStyleSheets]) readSheet(sheet);
}

new MutationObserver(records => {
    for (const { addedNodes } of records) {
        for (const node of addedNodes) if (node.sheet) readSheet(node.sheet);
    }
    readAll();
}).observe(document, { childList: true, subtree: true, characterData: true });

// Fonts settle promises and fire events while sheets come and go.
function followFonts() {
    document.fonts.ready.then(readAll);
}
document.fonts.addEventListener("loading", () => (readAll(), followFonts()));
document.fonts.addEventListener("loadingdone", readAll);
followFonts();

// What the canary page waits for.
document.addEventListener("style-reader-ping", () => document.dispatchEvent(new Event("style-reader-pong")));
