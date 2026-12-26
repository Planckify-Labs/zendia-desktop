// What extensions do first in a document: put something on its window, and look at what surrounds it. Every line needs a
// document that is in its window, and a window that is in its tab. What did not work is written on the root element, one
// attribute for each world, where popups.py's page reads it.
(() => {
    const world = globalThis.chrome?.runtime?.id ? "isolated" : "main";
    const failed = [];
    const check = (name, works) => {
        try {
            if (!works()) failed.push(name);
        } catch (error) {
            failed.push(`${name} (${error})`);
        }
    };
    check("define a property", () => {
        Object.defineProperty(window, "windowUser", { value: world, configurable: true });
        return window.windowUser === world && delete window.windowUser;
    });
    check("document", () => window.document === document && document.defaultView === window);
    check("body", () => document.body || document.readyState === "loading");
    check("top", () => window.top.length >= 0 && window.parent.length >= 0);
    check("opener", () => window.opener === null || window.opener.length >= 0);
    check("location", () => location.href.length > 0);
    check("storage", () => localStorage.length >= 0 && sessionStorage.length >= 0);
    check("cookies", () => typeof document.cookie === "string");
    check("size", () => innerWidth >= 0 && screen.width >= 0);
    check("media query", () => typeof matchMedia("(prefers-color-scheme: dark)").matches === "boolean");
    check("style", () => getComputedStyle(document.documentElement).display.length > 0);
    check("history", () => history.length >= 0);
    document.documentElement.setAttribute(`data-window-user-${world}`, failed.join(", ") || "ok");
})();
