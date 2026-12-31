/*
 * Copyright (c) 2026-present, the Zendia developers.
 *
 * SPDX-License-Identifier: BSD-2-Clause
 */

// The Automation World's runtime. It runs in an isolated world of the page, so the page's scripts can neither see nor
// replace it. The browser core asks it to find, read and act on the page, one JSON request at a time
// (`__zendiaAutomation`), and gets one JSON answer back. It draws nothing: the browser draws labels and the visual
// mode cursor over the page from what it answers.
//
// Its behaviour follows the old Zendia's vim mode: which elements are controls, where `j` scrolls, how jump targets
// are matched and ordered, how visual mode's motions and text objects move the selection, and how fields are chosen.
(function zendiaAutomationInstall() {
  "use strict";

  if (typeof globalThis.__zendiaAutomation === "function") {
    return;
  }

  const RUNTIME_SOURCE = "(" + zendiaAutomationInstall.toString() + ")();";

  // ---------------------------------------------------------------------------------------------------------------
  // Link grabber: the page's links, images and media, or those in the selection.

  const MEDIA_EXT = /\.(mp4|mkv|webm|mov|avi|m4v|mp3|m4a|flac|ogg|opus|wav|aac|m3u8|mpd)(\?|#|$)/i;
  const IMAGE_EXT = /\.(jpe?g|png|gif|webp|avif|bmp|tiff?|svg|heic)(\?|#|$)/i;

  function collectLinks(scope) {
    const out = [];
    const seen = new Set();
    const add = (href, text, kind) => {
      if (!href || out.length >= 5000) return;
      let abs;
      try { abs = new URL(href, document.baseURI).href; } catch (_) { return; }
      if (!/^(https?|ftps?):|^magnet:/i.test(abs)) return;
      abs = abs.split("#")[0];
      if (seen.has(abs)) return;
      seen.add(abs);
      out.push({ href: abs, text: String(text || "").trim().slice(0, 200), kind: kind });
    };
    const kindOf = (href) => (MEDIA_EXT.test(href) ? "media" : IMAGE_EXT.test(href) ? "image" : "link");
    const selection = scope === "selection" ? window.getSelection() : null;
    const inSelection = (node) => {
      if (!selection || selection.rangeCount === 0) return true;
      for (let i = 0; i < selection.rangeCount; i++) {
        try { if (selection.getRangeAt(i).intersectsNode(node)) return true; } catch (_) {}
      }
      return false;
    };
    if (scope === "page" || scope === "selection") {
      for (const a of document.querySelectorAll("a[href], area[href]")) {
        if (inSelection(a)) add(a.getAttribute("href"), a.textContent || a.getAttribute("title"), kindOf(a.href || ""));
      }
      if (selection) {
        const text = String(selection);
        for (const m of text.matchAll(/(https?|ftps?):\/\/[^\s<>"']+|magnet:\?[^\s<>"']+/gi)) add(m[0], "", kindOf(m[0]));
      }
    }
    if (scope === "images") {
      for (const img of document.querySelectorAll("img")) {
        add(img.currentSrc || img.getAttribute("src"), img.getAttribute("alt"), "image");
      }
      for (const a of document.querySelectorAll("a[href]")) {
        if (IMAGE_EXT.test(a.href || "")) add(a.getAttribute("href"), a.textContent, "image");
      }
    }
    if (scope === "media") {
      for (const m of document.querySelectorAll("video, audio, video source, audio source")) {
        add(m.currentSrc || m.getAttribute("src"), m.getAttribute("title"), "media");
      }
      // What the page's players fetched: HLS and DASH playlists and media files with no link or element of their
      // own (Resource Timing lists every address the page loaded; only those are read, nothing is fetched).
      try {
        const title = String(document.title || "");
        for (const e of performance.getEntriesByType("resource")) {
          const name = String(e.name || "");
          if (/\.(m3u8|mpd)(\?|#|$)/i.test(name)) add(name, title, "media");
          else if (MEDIA_EXT.test(name) && (e.initiatorType === "video" || e.initiatorType === "audio" || e.initiatorType === "xmlhttprequest" || e.initiatorType === "fetch" || e.initiatorType === "other")) add(name, title, "media");
        }
      } catch (_) {}
      for (const a of document.querySelectorAll("a[href]")) {
        if (MEDIA_EXT.test(a.href || "")) add(a.getAttribute("href"), a.textContent, "media");
      }
    }
    return { kind: "links", title: String(document.title || ""), url: String(location.href), links: out };
  }

  // ---------------------------------------------------------------------------------------------------------------
  // The DOM, across open shadow roots
  // ---------------------------------------------------------------------------------------------------------------

  // The words of the link to `url`, in one line: of the link under the pointer, else of the first on screen.
  function linkText(url) {
    const links = [];
    const roots = [document];
    while (roots.length) {
      const root = roots.pop();
      for (const element of root.querySelectorAll("*")) {
        const shadow = shadowRootOf(element);
        if (shadow) roots.push(shadow);
        if ((element.localName === "a" || element.localName === "area") && element.href === url) links.push(element);
      }
    }
    const wordsOf = link => {
      const image = link.querySelector("img[alt]");
      const words = [link.innerText, link.getAttribute("aria-label"), image && image.alt, link.getAttribute("title")];
      const found = words.map(each => String(each || "").replace(/\s+/g, " ").trim()).find(each => each);
      return (found || "").slice(0, 200);
    };
    const onScreen = link => {
      const box = link.getBoundingClientRect();
      return box.bottom > 0 && box.right > 0 && box.top < window.innerHeight && box.left < window.innerWidth;
    };
    const said = links.filter(wordsOf);
    const link = said.find(each => each.matches(":hover")) || said.find(onScreen) || said[0];
    return link ? wordsOf(link) : "";
  }

  const NOT_TEXT_TAGS = new Set([
    "script",
    "style",
    "noscript",
    "textarea",
    "select",
    "datalist",
    "option",
    "input",
    "template",
    "head",
    "defs",
    "symbol",
    "clippath",
    "mask",
    "pattern",
    "filter",
    "lineargradient",
    "radialgradient",
    "metadata",
    "title",
    "desc",
  ]);
  const NON_TEXT_INPUTS = new Set([
    "button",
    "checkbox",
    "color",
    "file",
    "hidden",
    "image",
    "radio",
    "range",
    "reset",
    "submit",
  ]);

  function isNotTextElement(node) {
    if (!node || node.nodeType !== 1) return false;
    return NOT_TEXT_TAGS.has((node.localName || node.tagName || "").toLowerCase());
  }

  const SHADOW_HOST_TAGS = new Set([
    "article",
    "aside",
    "blockquote",
    "body",
    "div",
    "footer",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "main",
    "nav",
    "p",
    "section",
    "span",
  ]);
  const closedShadowCache = new WeakMap();

  function shadowRootOf(node) {
    if (!node || node.nodeType !== 1) return null;
    const open = node.shadowRoot;
    if (open) return open;
    const cached = closedShadowCache.get(node);
    if (cached) return cached;
    const tag = (node.localName || node.tagName || "").toLowerCase();
    if (!tag.includes("-") && !SHADOW_HOST_TAGS.has(tag)) return null;
    if (typeof globalThis.__zendiaShadowRoot === "function") {
      try {
        const root = globalThis.__zendiaShadowRoot(node);
        if (root) {
          closedShadowCache.set(node, root);
          return root;
        }
      } catch (_) {}
    }
    return null;
  }

  function postEvent(payload) {
    if (typeof globalThis.__zendiaPost === "function") {
      try {
        globalThis.__zendiaPost(JSON.stringify(payload));
      } catch (_) {}
    }
  }

  function composedParent(node) {
    if (!node) return null;
    if (node.parentElement) return node.parentElement;
    const root = node.getRootNode ? node.getRootNode() : null;
    return root && root.host ? root.host : null;
  }

  function composedContains(ancestor, element) {
    for (let each = element; each; each = composedParent(each)) {
      if (each === ancestor) return true;
    }
    return false;
  }

  function deepActiveElement() {
    let element = document.activeElement;
    let shadow = shadowRootOf(element);
    while (shadow && shadow.activeElement) {
      element = shadow.activeElement;
      shadow = shadowRootOf(element);
    }
    return element;
  }

  function* deepElements(root) {
    if (!root || !root.querySelectorAll) return;
    for (const element of root.querySelectorAll("*")) {
      yield element;
      const shadow = shadowRootOf(element);
      if (shadow) yield* deepElements(shadow);
    }
  }

  // Text nodes in document order within a single DOM root (without crossing into child shadow roots).
  function* rootTextNodes(root) {
    if (!root) return;
    const stack = [root];
    while (stack.length) {
      const node = stack.pop();
      if (node.nodeType === 3) {
        yield node;
        continue;
      }
      if (node.nodeType === 1 && isNotTextElement(node)) continue;
      const children = node.childNodes;
      for (let i = children.length - 1; i >= 0; i--) stack.push(children[i]);
    }
  }

  // Text nodes in document order, those of a shadow root before its host's own children, skipping non-text subtrees.
  function* deepTextNodes(root) {
    if (!root) return;
    const stack = [root];
    while (stack.length) {
      const node = stack.pop();
      if (node.nodeType === 3) {
        yield node;
        continue;
      }
      if (node.nodeType === 1 && isNotTextElement(node)) continue;
      const children = [];
      const shadow = shadowRootOf(node);
      if (shadow) children.push(...shadow.childNodes);
      children.push(...node.childNodes);
      for (let i = children.length - 1; i >= 0; i--) stack.push(children[i]);
    }
  }

  function deepElementFromPoint(x, y) {
    let element = document.elementFromPoint(x, y);
    let shadow = shadowRootOf(element);
    while (shadow && typeof shadow.elementFromPoint === "function") {
      const inner = shadow.elementFromPoint(x, y);
      if (!inner || inner === element) break;
      element = inner;
      shadow = shadowRootOf(element);
    }
    return element;
  }

  // Elements in document order, a shadow root's before its host's own children, outer before inner.
  function sortComposed(elements) {
    const paths = new Map(
      elements.map(element => {
        const path = [];
        for (let each = element; each; each = composedParent(each)) path.push(each);
        return [element, path.reverse()];
      })
    );
    return [...elements].sort((a, b) => {
      const first = paths.get(a);
      const second = paths.get(b);
      let depth = 0;
      while (depth < first.length && depth < second.length && first[depth] === second[depth]) depth++;
      if (depth === first.length || depth === second.length) return first.length - second.length;
      const x = first[depth];
      const y = second[depth];
      const inShadow = element => !!(element.getRootNode && element.getRootNode().host);
      if (inShadow(x) !== inShadow(y)) return inShadow(x) ? -1 : 1;
      return x.compareDocumentPosition(y) & 4 ? -1 : 1;
    });
  }

  // Whether typing into an element edits it, which puts the page in insert mode.
  function isEditable(element) {
    if (!element || element.nodeType !== 1) return false;
    if (element.isContentEditable || document.designMode === "on") return true;
    switch (element.localName) {
      case "textarea":
        return !element.readOnly && !element.disabled;
      case "select":
        return !element.disabled;
      case "input":
        return !NON_TEXT_INPUTS.has((element.type || "text").toLowerCase()) && !element.readOnly && !element.disabled;
    }
    return false;
  }

  // Whether a control is rendered, matching the fork's `element.checkVisibility()` with no options (`JMP-02`):
  // `opacity: 0` controls (styled checkboxes, radios, file inputs) remain eligible when paired with `shownPoint`.
  function isRendered(element) {
    if (!element || !element.isConnected) return false;
    if (typeof element.checkVisibility === "function") {
      try {
        return element.checkVisibility();
      } catch (_) {}
    }
    for (let each = element; each && each.nodeType === 1; each = composedParent(each)) {
      const style = getComputedStyle(each);
      if (!style || style.display === "none" || style.contentVisibility === "hidden") return false;
    }
    return element.getClientRects().length > 0;
  }

  const ZERO_CLIP_PATH = /^inset\(\s*(?:50%|100%)|^circle\(\s*0(?![.\d])|^polygon\(\s*0(?:\s|px|%)+\s*0(?:\s|px|%)+\s*,\s*0(?:\s|px|%)+\s*0(?:\s|px|%)+\s*(?:,\s*0(?:\s|px|%)+\s*0(?:\s|px|%)+\s*)*\)/i;

  function isTextAncestorBoxRendered(element, ancCache) {
    if (!element || element.nodeType !== 1) return true;
    if (!element.isConnected) return false;
    if (ancCache && ancCache.has(element)) return ancCache.get(element);
    const style = getComputedStyle(element);
    let ok =
      !!style &&
      style.display !== "none" &&
      style.contentVisibility !== "hidden" &&
      !(parseFloat(style.opacity) < 0.05) &&
      !ZERO_CLIP_PATH.test(style.clipPath || "");
    if (ok) {
      const parent = composedParent(element);
      if (parent && parent.nodeType === 1) ok = isTextAncestorBoxRendered(parent, ancCache);
    }
    if (ancCache) ancCache.set(element, ok);
    return ok;
  }

  // Whether an element's text is visibly rendered on the page (excluding `visibility: hidden`/`collapse`, `opacity: 0`
  // dropdowns/tooltips, `display: none`, `content-visibility: hidden`, and `font-size: 0`, while supporting `display: contents`).
  function isTextRendered(element, cache, ancCache) {
    if (!element || element.nodeType !== 1 || !element.isConnected || isNotTextElement(element)) return false;
    if (cache && cache.has(element)) return cache.get(element);
    const style = getComputedStyle(element);
    let ok =
      !!style &&
      style.visibility !== "hidden" &&
      style.visibility !== "collapse" &&
      (style.display === "contents" || parseFloat(style.fontSize) !== 0) &&
      isTextAncestorBoxRendered(element, ancCache);
    if (ok && style.display !== "contents" && typeof element.checkVisibility === "function") {
      try {
        ok = element.checkVisibility({ opacityProperty: true, visibilityProperty: true });
      } catch (_) {}
    }
    if (cache) cache.set(element, ok);
    return ok;
  }

  // Child frame discovery, coordinate mapping, and isolated-world evaluation (`FRM-01`).
  const frameIds = new WeakMap();
  let nextFrameId = 0;

  function frameId(frame) {
    let id = frameIds.get(frame);
    if (!id) {
      id = "f" + nextFrameId++;
      frameIds.set(frame, id);
    }
    return id;
  }

  function docInfo() {
    if (typeof globalThis.__zendiaDocInfo === "function") {
      try {
        const raw = globalThis.__zendiaDocInfo();
        if (typeof raw === "string") return JSON.parse(raw);
      } catch (_) {}
    }
    return {
      frameId: window.top === window ? 0 : 1,
      top: window.top === window,
      url: String(document.documentURI || location.href || ""),
    };
  }

  function frameInfoOf(frame) {
    if (typeof globalThis.__zendiaFrameInfo === "function" && frame && frame.nodeType === 1) {
      try {
        const raw = globalThis.__zendiaFrameInfo(frame);
        if (typeof raw === "string") return JSON.parse(raw);
      } catch (_) {}
    }
    return null;
  }

  const FRAME_ACTIVATION_OPS = new Set(["visual_yank", "copy_selection", "cut_selection"]);

  // A frame of another process has a second to answer, or the given milliseconds.
  async function evalInFrame(frame, requestObj, timeout) {
    if (typeof globalThis.__zendiaEvalFrame !== "function" || !frame || frame.nodeType !== 1) return null;
    const payload = JSON.stringify(JSON.stringify(requestObj));
    const activate = !!(requestObj && FRAME_ACTIVATION_OPS.has(requestObj.op));
    try {
      let raw = await globalThis.__zendiaEvalFrame(
        frame,
        "typeof __zendiaAutomation === 'function' ? __zendiaAutomation(" + payload + ") : '__NEED_RUNTIME__'",
        timeout,
        activate
      );
      if (raw === "__NEED_RUNTIME__") {
        raw = await globalThis.__zendiaEvalFrame(
          frame,
          RUNTIME_SOURCE + "\n__zendiaAutomation(" + payload + ")",
          timeout,
          activate
        );
      }
      return typeof raw === "string" ? JSON.parse(raw) : null;
    } catch (_) {
      return null;
    }
  }

  function frameVisible(frame) {
    if (!frame || !frame.isConnected) return false;
    if (typeof frame.checkVisibility === "function") {
      try {
        if (!frame.checkVisibility({ visibilityProperty: true })) return false;
      } catch (_) {
        try {
          if (!frame.checkVisibility()) return false;
        } catch (_) {}
      }
    } else {
      const st = getComputedStyle(frame);
      if (!st || st.display === "none" || st.visibility === "hidden" || st.visibility === "collapse") return false;
    }
    return getComputedStyle(frame).pointerEvents !== "none";
  }

  function allFrames() {
    const root = document.body || document.documentElement;
    if (!root) return [];
    const found = [];
    for (const el of deepElements(root)) {
      if (el.localName === "iframe" || el.localName === "frame") found.push(el);
    }
    return sortComposed(found);
  }

  function visibleFrames() {
    return allFrames().filter(frame => frameVisible(frame) && isInWindow(frame.getBoundingClientRect()));
  }

  const initializedFrames = new WeakMap();

  async function initChildFrames(forceAll) {
    const frames = allFrames().filter(frame => {
      if (forceAll) return true;
      const src = frameSrcOf(frame);
      const prev = initializedFrames.get(frame);
      return prev === undefined || (src && prev !== src);
    });
    if (!frames.length) return;
    await Promise.all(
      frames.map(async frame => {
        const src = frameSrcOf(frame);
        const res = await evalInFrame(frame, { op: "init" });
        if (res && res.kind === "ok") initializedFrames.set(frame, src || "");
      })
    );
  }

  // Where the document of a frame is drawn, inside the frame's border and padding.
  // NB: `clientLeft` is no help: the engine says 0 of an inline frame, which most are, whatever its border.
  function frameBox(frame) {
    const box = frame.getBoundingClientRect();
    const style = getComputedStyle(frame);
    const edge = side => (parseFloat(style[`border${side}Width`]) || 0) + (parseFloat(style[`padding${side}`]) || 0);
    const scale = (drawn, laid) => {
      const value = laid ? drawn / laid : 1;
      return Number.isFinite(value) && value > 0 ? value : 1;
    };
    const scaleX = scale(box.width, frame.offsetWidth);
    const scaleY = scale(box.height, frame.offsetHeight);
    const left = box.left + edge("Left") * scaleX;
    const top = box.top + edge("Top") * scaleY;
    const width = Math.max(0, box.width - (edge("Left") + edge("Right")) * scaleX);
    const height = Math.max(0, box.height - (edge("Top") + edge("Bottom")) * scaleY);
    return { left, top, width, height, right: left + width, bottom: top + height, scaleX, scaleY };
  }

  function fromFrame(box, rect) {
    const rx = rect.left !== undefined ? rect.left : rect.x;
    const ry = rect.top !== undefined ? rect.top : rect.y;
    const left = box.left + rx * box.scaleX;
    const top = box.top + ry * box.scaleY;
    const width = rect.width * box.scaleX;
    const height = rect.height * box.scaleY;
    return { left, top, width, height, right: left + width, bottom: top + height, x: left, y: top };
  }

  function frameShowsAt(frame, x, y) {
    if (x < 0 || y < 0 || x >= innerWidth || y >= innerHeight) return true;
    const hit = deepElementFromPoint(x, y);
    return !hit || hit === frame || composedContains(frame, hit);
  }

  function uncoveredInFrame(frame, box, mappedRect) {
    const cx = mappedRect.left + mappedRect.width / 2;
    const cy = mappedRect.top + mappedRect.height / 2;
    return cx >= box.left && cx <= box.right && cy >= box.top && cy <= box.bottom && frameShowsAt(frame, cx, cy);
  }

  function plainRect(rect) {
    return { x: rect.left, y: rect.top, width: rect.width, height: rect.height };
  }

  function onScreen(rect) {
    return (
      rect.width > 0 &&
      rect.height > 0 &&
      rect.bottom > 0 &&
      rect.right > 0 &&
      rect.top < innerHeight &&
      rect.left < innerWidth
    );
  }

  function center() {
    return { x: innerWidth / 2, y: innerHeight / 2 };
  }

  function distance(rect, from) {
    return Math.hypot(rect.left + rect.width / 2 - from.x, rect.top + rect.height / 2 - from.y);
  }

  // ---------------------------------------------------------------------------------------------------------------
  // Controls & CAPTCHA recognition (`ZendiaControls.sys.mjs`, `ZendiaCaptcha.sys.mjs`, `ZendiaPointerContent.sys.mjs`, `CAP-01`..`CAP-09`)
  // ---------------------------------------------------------------------------------------------------------------

  const CONTROLS = [
    "checkbox",
    "radio",
    "menulist",
    "richlistitem",
    "tab",
    "toolbarbutton",
    "a[href]",
    "button",
    "input:not([type=hidden])",
    "select",
    "textarea",
    "summary",
    "[role=button]",
    "[role=link]",
    "[role=checkbox]",
    "[role=switch]",
    "[role=tab]",
    "[role=menuitem]",
    "[role=radio]",
    "[role=option]",
    "[role=combobox]",
    "[role=textbox]",
    "[role=slider]",
    "[contenteditable]:not([contenteditable=false])",
    "[tabindex]:not([tabindex='-1'])",
    "[onclick]",
  ].join(",");
  const FIELDS = "input, textarea, select, [contenteditable='true'], [contenteditable='']";
  const DRAG_CURSORS = new Set([
    "grab",
    "grabbing",
    "move",
    "all-scroll",
    "ew-resize",
    "e-resize",
    "w-resize",
    "col-resize",
  ]);
  const HANDS = new Set(["pointer", ...DRAG_CURSORS]);
  const DRAG_NAME = /slider|handle|knob|thumb|drag|puzzle|jigsaw|press-?(?:and-?)?hold/i;
  const HOLD_WORDS = /\bpress\s*(?:&|and)\s*hold\b|\b(?:click|tap) and hold\b|\bhold (?:the|this) button\b/i;
  const HOLD_TEXT_MAX = 80;
  const SLIDER_NAME = /slid|knob|thumb/i;
  const MIN_SIZE = 4;
  const FRAGMENTS_MAX = 4;
  // Where in a box to look for the control: the middle first, then around it.
  const SPOTS = [
    [0.5, 0.5],
    [0.25, 0.5],
    [0.75, 0.5],
    [0.5, 0.25],
    [0.5, 0.75],
  ];

  const CAPTCHAS = [
    {
      name: "reCAPTCHA",
      frame: /google\.com\/recaptcha\/|recaptcha\.net\//,
      challenge: /\/bframe/,
      kind: "image",
      widgetKind: "checkbox",
      score: /[?&]render=(?!(?:explicit|onload)\b)/,
    },
    {
      name: "hCaptcha",
      frame: /hcaptcha\.com\//,
      challenge: /frame=challenge/,
      kind: "image",
      widgetKind: "checkbox",
    },
    {
      name: "Cloudflare Turnstile",
      frame: /challenges\.cloudflare\.com\/|\/cdn-cgi\/challenge-platform\//,
      challenge: null,
      kind: "managed",
    },
    { name: "Arkose", frame: /arkoselabs\.com\/|funcaptcha\.com\/|octocaptcha\.com\//, challenge: /./, kind: "game" },
    { name: "GeeTest", frame: /geetest\.com\/|geevisit\.com\/|geetest\.cn\//, challenge: /./, kind: "slider" },
    {
      name: "HUMAN",
      frame: /px-cdn\.net\/|px-cloud\.net\/|perimeterx\.(?:net|com)\/|human\.com\/captcha/,
      challenge: /./,
      kind: "behavioral",
    },
    { name: "DataDome", frame: /captcha-delivery\.com\//, challenge: /./, kind: "slider" },
    {
      name: "Yandex SmartCaptcha",
      frame: /smartcaptcha\.yandexcloud\.net\/|smartcaptcha\.cloud\.yandex\.\w+\/(?:checkbox|advanced|backend)\b|captcha\.yandex\./,
      challenge: /advanced/,
      kind: "puzzle",
      widgetKind: "checkbox",
    },
    { name: "Tencent Captcha", frame: /captcha\.qcloud\.com\/|turing\.captcha\.gtimg\.com\//, challenge: /./, kind: "slider" },
    { name: "NetEase Yidun", frame: /(?:c|captcha)\.dun\.163\.com\//, challenge: /./, kind: "slider" },
    { name: "MTCaptcha", frame: /mtcaptcha\.com\//, challenge: null, kind: "text" },
    {
      name: "Friendly Captcha",
      frame: /\bfrcapi\.com\/|\b(?:eu-)?api\.friendlycaptcha\.(?:com|eu)\//,
      challenge: null,
      kind: "proof-of-work",
    },
    { name: "AWS WAF", frame: /awswaf\.com\//, challenge: /./, kind: "puzzle" },
    { name: "Lemin", frame: /leminnow\.com\//, challenge: /./, kind: "puzzle" },
    { name: "KeyCAPTCHA", frame: /keycaptcha\.com\//, challenge: /./, kind: "puzzle" },
    {
      name: "Alibaba Cloud Captcha",
      frame: /(?:g\.alicdn\.com\/sd\/ncpc\/|alicdn\.com\/(?:AWSC|captcha-frontend)\/|captcha-open\.aliyuncs\.com\/)/,
      challenge: /./,
      kind: "slider",
    },
    {
      name: "ByteDance Captcha",
      frame: /(?:bytedance\.com\/captcha|byteoversea\.com\/captcha|verify\.snssdk\.com\/|captcha\.tiktokv\.com\/|verify\.byteintl\.com\/)/,
      challenge: /./,
      kind: "slider",
    },
    { name: "Capy Puzzle", frame: /capy\.me\/puzzle\//, challenge: /./, kind: "puzzle" },
    {
      name: "Vercel Security Checkpoint",
      frame: /\/\.well-known\/vercel\/security\//,
      challenge: null,
      kind: "managed",
    },
  ];

  const WIDGETS = [
    ".g-recaptcha",
    ".grecaptcha-badge",
    ".h-captcha",
    ".cf-turnstile",
    ".frc-captcha",
    "#lemin-cropped-captcha",
    ".lemin-captcha-popup",
    "altcha-widget",
    ".altcha",
    "cap-widget",
    "#anubis_challenge",
    ".mtcaptcha",
    "#mtcaptcha",
    ".mcaptcha__widget-container",
    "[class*='geetest_']",
    ".gt_holder",
    ".gt_popup",
    "[class*='yidun']",
    "[id*='tcaptcha']",
    ".nc-container",
    "#aliyunCaptcha-window-popup",
    ".captcha_verify_container",
    ".capy-captcha",
    "form[action*='validateCaptcha']",
    "#px-captcha",
    "#cf-challenge-running",
    "#challenge-stage",
    "#challenge-form",
    "#vercel-challenge",
    "#amzn-captcha-verify-button",
    ".amzn-captcha-modal",
    "awswaf-captcha",
  ].join(",");

  const NOT_OPENED = [
    ".frc-captcha",
    "altcha-widget",
    ".altcha",
    "cap-widget",
    "#anubis_challenge",
    ".mcaptcha__widget-container",
    ".cf-turnstile",
    "#cf-challenge-running",
    "#challenge-stage",
    "#challenge-form",
    "#vercel-challenge",
    ".mtcaptcha",
    "#mtcaptcha",
    ".g-recaptcha",
    ".grecaptcha-badge",
    ".h-captcha",
  ].join(",");

  const SCRIPTS = [
    {
      name: "reCAPTCHA",
      script: /recaptcha\/[^?]*\.js\?[^#]*\brender=(?!(?:explicit|onload)\b)/,
      kind: "score",
    },
    {
      name: "reCAPTCHA",
      script: /google\.com\/recaptcha\/|recaptcha\.net\/|gstatic\.com\/recaptcha\//,
      kind: "checkbox",
    },
    {
      name: "hCaptcha",
      script: /(?:js\.)?hcaptcha\.com\/1\/api\.js/,
      kind: "checkbox",
    },
    {
      name: "Cloudflare Turnstile",
      script: /challenges\.cloudflare\.com\/turnstile\//,
      kind: "managed",
    },
    {
      name: "Arkose",
      script: /arkoselabs\.com\/|funcaptcha\.com\//,
      kind: "game",
    },
    {
      name: "GeeTest",
      script: /geetest\.(?:com|cn)\/|geevisit\.com\/|\/gt4[\w.-]*\.js(?:[?#]|$)/,
      kind: "slider",
    },
    {
      name: "DataDome",
      script: /js\.datadome\.co\/tags\.js/,
      kind: "behavioral",
    },
    {
      name: "HUMAN",
      script: /px-cdn\.net\/|px-cloud\.net\//,
      kind: "behavioral",
    },
    { name: "AWS WAF", script: /awswaf\.com\//, kind: "puzzle" },
    {
      name: "Friendly Captcha",
      script: /@friendlycaptcha\/sdk|friendly-challenge|\bfrcapi\.com\/|\b(?:eu-)?api\.friendlycaptcha\.(?:com|eu)\//,
      kind: "proof-of-work",
    },
    { name: "Lemin", script: /leminnow\.com\//, kind: "puzzle" },
    { name: "ALTCHA", script: /\/altcha[@/.]/, kind: "proof-of-work" },
    { name: "MTCaptcha", script: /mtcaptcha\.com\//, kind: "text" },
    {
      name: "Yandex SmartCaptcha",
      script: /smartcaptcha\.yandexcloud\.net\/|smartcaptcha\.cloud\.yandex\.\w+\/captcha\.js|captcha\.yandex\./,
      kind: "puzzle",
    },
    { name: "Kasada", script: /\/ips\.js(?:[?#]|$)/, kind: "sensor" },
    { name: "Cap.js", script: /@cap\.js\/widget|\/cap(?:\.min)?\.js(?:[?#]|$)/, kind: "proof-of-work" },
    {
      name: "Alibaba Cloud Captcha",
      script: /(?:g\.alicdn\.com\/sd\/ncpc\/|alicdn\.com\/AWSC\/|o\.alicdn\.com\/captcha-frontend\/)/,
      kind: "slider",
    },
    {
      name: "ByteDance Captcha",
      script: /(?:verify\.snssdk\.com\/|bytedance\.com\/captcha|byteoversea\.com\/captcha)/,
      kind: "slider",
    },
    { name: "Capy Puzzle", script: /capy\.me\/puzzle\//, kind: "puzzle" },
    { name: "Vercel Security Checkpoint", script: /\/\.well-known\/vercel\/security\//, kind: "managed" },
  ];

  const TOKEN_FIELDS = [
    "g-recaptcha-response",
    "h-captcha-response",
    "cf-turnstile-response",
    "frc-captcha-solution",
    "frc-captcha-response",
    "mtcaptcha-verifiedtoken",
    "aws-waf-token",
    "fc-token",
    "altcha",
    "cap-token",
    "geetest_challenge",
    "geetest_validate",
    "geetest_seccode",
    "lemin_answer",
    "capy_challengekey",
    "capy_answer",
  ];
  const TOKEN_PLACEHOLDER = /^\.([A-Z][A-Z_]*)$/;
  const PLACEHOLDER_FAILED = /(?:^|_)(?:EXPIRED|ERROR|TIMEOUT|RESET|DESTROYED|FAILED)$/;
  const PLACEHOLDER_RUNNING = /^(?:FETCHING|UNFINISHED|SOLVING|REQUESTING|VERIFYING|ACTIVATED)$/;
  const NOT_A_TOKEN = /^(?:null|undefined|false|0)$/i;
  const HONEYPOT_NAMES =
    /^(?:hp|honeypot|honey|sweet|website|homepage|url|link|email2|e-?mail2|fax|company|leave_?blank|do_?not_?fill|keep_?empty|comment_?hp)$/i;
  const STATES = ["open", "unchecked", "failed", "shown", "checking", "solved", "none"];

  const OWN_CAPTCHA_NAMES =
    /captcha|security[\s_-]?code|verification[\s_-]?code|verify[\s_-]?code|anti[\s_-]?bot|human[\s_-]?check|enter (?:the )?(?:characters|code|text|letters|numbers) (?:you see|shown|above|below|in the (?:image|picture))/i;
  const CAPTCHA_SETTING = /key|secret|provider|token/i;
  const NOT_OWN_CAPTCHA = /logo|icon|badge|recaptcha-response|captcha-response/i;
  const SERVICE_SITES =
    /^https?:\/\/www\.(?:hcaptcha|arkoselabs|geetest|mtcaptcha|friendlycaptcha|leminnow|keycaptcha)\.(?:com|cn|eu)\//;

  const CHALLENGE_PROMPTS = [
    [
      "image",
      /^(?:please )?(?:select|click|tap|pick|find)(?: on)?(?: all| each| every| any| \d+| (?:one|two|three|four|five))?(?: of)?(?: the)? (?:images?|squares?|pictures?|tiles?|photos?|boxes|items?)\b/i,
    ],
    [
      "text",
      /^(?:please )?(?:type|enter)(?: in)?(?: the)? (?:characters?|letters?|text|code|words?|numbers?)\b.*\b(?:see|shown|image|picture|above|below)\b/i,
    ],
    [
      "slider",
      /^(?:please )?(?:slide|drag)\b.*\b(?:into place|gap|to (?:complete|fit|verify|(?:their|its|the) (?:matching|target|correct|proper|right)|match|place|slot|pair|position|outline|shadow)|right|onto|matching pair)\b/i,
    ],
    ["rotate", /^(?:please )?(?:rotate|turn) the (?:image|picture|object)\b/i],
    [
      "click",
      /^(?:please )?(?:click|tap|select|pick)(?: on)?(?: the)?(?: (?:icons?|characters?|symbols?|letters?|objects?|images?|items?|shapes?|animals?|one))? (?:(?:in|with) (?:the |this )?(?:following |given )?order\b|that (?:breaks?|matches?|does not|doesn't|differs?|is (?:different|unique|odd|missing))\b)/i,
    ],
    ["math", /^(?:what is|solve|calculate|how much is) \d+ ?[-+x×*÷/] ?\d+/i],
    ["behavioral", /^press (?:&|and) hold\b/i],
    [
      "checkbox",
      /^(?:i['’]?m|i am) (?:not a robot|a human|human)\.?$|^verify (?:that )?you(?:['’]re| are)(?: a)? human\.?$|^(?:are you a )?robot or human\??$|^click (?:here )?to verify\.?$/i,
    ],
  ];
  const PROMPT_WORDS = [
    "select",
    "click",
    "tap",
    "pick",
    "find",
    "type",
    "enter",
    "slide",
    "drag",
    "rotate",
    "turn",
    "robot",
    "human",
    "press",
    "what is",
    "solve",
    "calculate",
    "how much",
  ];
  const PROMPT_MAX = 120;

  const SOUND_FILE = /^[^?#]*\.(?:mp3|wav|ogg|oga|m4a)(?:[?#]|$)/i;
  const SOUND_READ_MS = 4000;
  const SOUND_MAX_BYTES = 1024 * 1024;

  const PURPOSES = ["answer", "play", "visual", "audio", "reload", "verify"];
  const NOT_A_PURPOSE = /download|help|privacy|terms|report|feedback|logo/i;
  const PURPOSE_RULES = [
    ["play", /\bplay\b|\breplay\b|listen again|play-?button/i],
    ["visual", /\bvisual\b|image-?button|get an? (?:image|picture)|(?:image|picture) challenge instead/i],
    ["audio", /\baudio\b|\blisten\b|headphone|\bsound\b|\bvoice\b|\bspeak\b|\bchallenge[- ]type\b/i],
    [
      "reload",
      /reload|refresh|new challenge|another challenge|try another|try again|start over|restart|^reset\b|new (?:image|picture|puzzle|question)s?\b|change the (?:captcha|code|image|picture)\b/i,
    ],
    [
      "verify",
      /\bverify\b|\bsubmit\b|^next\b|\bskip\b|^check\b|\bconfirm\b|^done\b|^continue\b|^ok\b|verify-?button|button-?submit/i,
    ],
  ];
  const ANSWER_TYPES = new Set(["", "text", "search", "tel", "number", "email", "url"]);
  const SOLVED_CLASS = /(?:^|[_-])(?:success|verified|solved|passed)(?:_[0-9a-f]{4,12})?$/i;
  const SOLVED_MARKS = `:is(${WIDGETS}):is([class*=success], [class*=verified], [class*=solved], [class*=passed], [data-state=verified])`;

  function serviceOfUrl(url) {
    const s = String(url || "");
    return SERVICE_SITES.test(s) ? null : CAPTCHAS.find(c => c.frame.test(s)) || null;
  }

  function loaderOfUrl(url) {
    const s = String(url || "");
    return SERVICE_SITES.test(s) ? null : SCRIPTS.find(c => c.script.test(s)) || null;
  }

  function nameOfUrl(url) {
    const svc = serviceOfUrl(url);
    return svc ? svc.name : null;
  }

  function isChallengeUrl(url) {
    const svc = serviceOfUrl(url);
    return !!(svc && svc.challenge && svc.challenge.test(String(url || "")));
  }

  function nameOfScriptUrl(url) {
    const loader = loaderOfUrl(url);
    return loader ? loader.name : null;
  }

  function kindOfScriptUrl(url) {
    const loader = loaderOfUrl(url);
    return loader ? loader.kind : null;
  }

  function kindOfUrl(url) {
    const s = String(url || "");
    const captcha = serviceOfUrl(s);
    if (!captcha) return kindOfScriptUrl(s);
    if (captcha.score && captcha.score.test(s)) return "score";
    if (!captcha.challenge) return captcha.kind;
    return captcha.challenge.test(s) ? captcha.kind : captcha.widgetKind || captcha.kind;
  }

  function strongerState(a, b) {
    const rank = state => {
      const index = STATES.indexOf(state);
      return index < 0 ? STATES.length : index;
    };
    return rank(b) < rank(a) ? b : a;
  }

  function tokenStateOf(value) {
    const token = String(value == null ? "" : value).trim();
    if (!token || NOT_A_TOKEN.test(token)) return null;
    const match = TOKEN_PLACEHOLDER.exec(token);
    const placeholder = match ? match[1] : null;
    if (!placeholder) return "solved";
    if (PLACEHOLDER_FAILED.test(placeholder)) return "failed";
    return PLACEHOLDER_RUNNING.test(placeholder) ? "checking" : null;
  }

  function isHoneypotField(name, visible) {
    return !visible && HONEYPOT_NAMES.test(String(name || ""));
  }

  function frameSrcOf(frame) {
    if (!frame) return "";
    const attr = frame.src || frame.getAttribute("src") || "";
    if (attr && !/^about:blank(?:$|[?#])/i.test(attr)) return attr;
    const info = frameInfoOf(frame);
    if (info && info.url) return info.url;
    return attr;
  }

  function promptKind(text) {
    const s = String(text || "").replace(/\s+/g, " ").trim();
    if (!s || s.length > PROMPT_MAX) return null;
    const hit = CHALLENGE_PROMPTS.find(entry => entry[1].test(s));
    return hit ? hit[0] : null;
  }

  function isTokenField(name) {
    const field = String(name || "").toLowerCase();
    return TOKEN_FIELDS.some(
      token => field === token || field.startsWith(token + "-") || field.startsWith(token + "[")
    );
  }

  function marksSolved(classes, state) {
    if (state === "verified") return true;
    for (const name of classes || []) {
      if (SOLVED_CLASS.test(name)) return true;
    }
    return false;
  }

  function namesOwnCaptcha(names) {
    const text = String(names || "").slice(0, 1000);
    return OWN_CAPTCHA_NAMES.test(text) && !NOT_OWN_CAPTCHA.test(text);
  }

  function purposeOfControl(control) {
    const tag = String(control.tag || "").toLowerCase();
    const type = String(control.type || "").toLowerCase();
    if (control.editable && tag !== "select" && (tag !== "input" || ANSWER_TYPES.has(type))) {
      return "answer";
    }
    if (tag === "input" && (type === "checkbox" || type === "radio")) {
      return null;
    }
    const label = String(control.label || "").replace(/\s+/g, " ").trim().slice(0, 200);
    const name = String(control.name || "").replace(/[_\s]+/g, " ").slice(0, 200);
    if (NOT_A_PURPOSE.test(label) || NOT_A_PURPOSE.test(name)) {
      return null;
    }
    for (const text of [label, name]) {
      for (const [purpose, rule] of PURPOSE_RULES) {
        if (!text || !rule.test(text)) continue;
        // "Listen to audio" plays the sound where the button is made to play.
        return purpose === "audio" && /(?:^| )play$/i.test(name) ? "play" : purpose;
      }
    }
    return null;
  }

  // A checkbox at the start of its wide widget sits there as a slider's knob does.
  const NEVER_A_KNOB = "[role=checkbox], [role=radio], [role=switch], input[type=checkbox], input[type=radio]";

  function rawTrackOf(element) {
    if (element.matches(NEVER_A_KNOB)) return null;
    const knob = element.getBoundingClientRect();
    if (knob.height < 20 || knob.width < 20) return null;
    let track = composedParent(element);
    for (let level = 0; track && level < 3; level++) {
      const box = track.getBoundingClientRect ? track.getBoundingClientRect() : null;
      if (
        box &&
        box.width >= knob.width * 2.5 &&
        box.width <= 640 &&
        box.height >= knob.height * 0.45 &&
        box.height <= Math.max(knob.height * 1.8, 72) &&
        (Math.abs(knob.left - box.left) < 16 || Math.abs(knob.right - box.right) < 16) &&
        ![...track.querySelectorAll(CONTROLS)].some(
          other => other !== element && !element.contains(other) && !other.contains(element)
        )
      ) {
        return box;
      }
      track = composedParent(track);
    }
    return null;
  }

  function sitsInATrack(element) {
    return !!rawTrackOf(element);
  }

  function isDraggable(element) {
    return (
      DRAG_CURSORS.has(getComputedStyle(element).cursor) ||
      element.matches("[role=slider], [draggable=true]") ||
      DRAG_NAME.test((element.getAttribute("class") || "") + " " + (element.id || "")) ||
      HOLD_WORDS.test((element.getAttribute("aria-label") || "") + " " + (element.textContent || "").slice(0, HOLD_TEXT_MAX)) ||
      sitsInATrack(element)
    );
  }

  function isSlider(element) {
    return (
      element.matches("[role=slider], input[type=range]") ||
      SLIDER_NAME.test((element.getAttribute("class") || "") + " " + (element.id || "")) ||
      sitsInATrack(element)
    );
  }

  function trackOf(element) {
    const direct = rawTrackOf(element);
    if (direct) {
      return { x: direct.left, y: direct.top, left: direct.left, top: direct.top, width: direct.width, height: direct.height };
    }
    const knob = element.getBoundingClientRect();
    let parent = composedParent(element);
    let fallback = null;
    for (let level = 0; parent && level < 4; level++) {
      const box = parent.getBoundingClientRect ? parent.getBoundingClientRect() : null;
      if (box) {
        if (!fallback) fallback = box;
        if (box.width >= Math.max(knob.width * 2.5, 140) && box.width <= 640 && box.height <= Math.max(knob.height * 2.5, 90)) {
          return { x: box.left, y: box.top, left: box.left, top: box.top, width: box.width, height: box.height };
        }
      }
      parent = composedParent(parent);
    }
    if (!fallback) return null;
    return { x: fallback.left, y: fallback.top, left: fallback.left, top: fallback.top, width: fallback.width, height: fallback.height };
  }

  function isInWindow(rect) {
    return (
      rect.width >= MIN_SIZE &&
      rect.height >= MIN_SIZE &&
      rect.bottom > 0 &&
      rect.right > 0 &&
      rect.top < innerHeight &&
      rect.left < innerWidth
    );
  }

  function isOnTopAt(element, x, y) {
    const hit = deepElementFromPoint(x, y);
    if (!hit) return false;
    if (composedContains(element, hit) || composedContains(hit, element)) return true;
    const label = hit.closest ? hit.closest("label") : null;
    return !!label && label.control === element;
  }

  // A point in the window where the control is on top, or null when something covers all of it. A link that wraps
  // is looked for in each of its line boxes too.
  function shownPoint(element, rect) {
    const boxes = [rect];
    const fragments = element.getClientRects();
    if (fragments.length > 1) boxes.push(...[...fragments].slice(0, FRAGMENTS_MAX));
    for (const box of boxes) {
      const left = Math.max(box.left, 0);
      const top = Math.max(box.top, 0);
      const right = Math.min(box.right, innerWidth);
      const bottom = Math.min(box.bottom, innerHeight);
      if (right - left < 1 || bottom - top < 1) continue;
      for (const [across, down] of SPOTS) {
        const x = left + (right - left) * across;
        const y = top + (bottom - top) * down;
        if (isOnTopAt(element, x, y)) return { x, y };
      }
    }
    return null;
  }

  function isField(element) {
    return element.matches(FIELDS) && isEditable(element);
  }

  // The controls on screen, in document order. A hand cursor marks a control that has no markup to say so; a hand
  // inside a control or another hand is not another one.
  function findControls() {
    const cursors = new Map();
    const cursorOf = element => {
      let cursor = cursors.get(element);
      if (cursor === undefined) {
        cursor = getComputedStyle(element).cursor;
        cursors.set(element, cursor);
      }
      return cursor;
    };
    const root = document.body || document.documentElement;
    const shown = [];
    for (const element of deepElements(root)) {
      const rect = element.getBoundingClientRect();
      if (!isInWindow(rect)) continue;
      const isControl = element.matches(CONTROLS);
      let isHand = false;
      if (!isControl) {
        const cursor = cursorOf(element);
        const parent = composedParent(element);
        isHand = HANDS.has(cursor) && !!parent && cursorOf(parent) !== cursor;
      }
      if ((isControl || isHand) && !element.disabled && isRendered(element) && shownPoint(element, rect)) {
        shown.push({ element, isHand });
      }
    }
    const hands = new Set(shown.filter(item => item.isHand).map(item => item.element));
    const found = new Set();
    for (const element of sortComposed(shown.map(item => item.element))) {
      let inside = false;
      if (hands.has(element)) {
        for (let each = composedParent(element); each && !inside; each = composedParent(each)) {
          inside = found.has(each);
        }
      }
      if (!inside) found.add(element);
    }
    return [...found];
  }

  function textOf(element) {
    const image = element.querySelector ? element.querySelector("img[alt]") : null;
    const text =
      element.getAttribute("aria-label") ||
      element.innerText ||
      element.value ||
      element.getAttribute("title") ||
      element.getAttribute("alt") ||
      element.getAttribute("placeholder") ||
      (image && image.getAttribute("alt")) ||
      "";
    return String(text).replace(/\s+/g, " ").trim().slice(0, 200);
  }

  function pointOf(element) {
    const rect = element.getBoundingClientRect();
    return shownPoint(element, rect) || { x: rect.left + rect.width / 2, y: rect.top + rect.height / 2 };
  }

  // ---------------------------------------------------------------------------------------------------------------
  // Jump targets
  // ---------------------------------------------------------------------------------------------------------------

  // A pattern with an uppercase letter is matched as typed; any other ignores case.
  function findMatches(text, pattern) {
    if (!pattern) return [];
    const fold = pattern === pattern.toLowerCase();
    const haystack = fold ? text.toLowerCase() : text;
    const matches = [];
    for (let index = haystack.indexOf(pattern); index !== -1; index = haystack.indexOf(pattern, index + 1)) {
      matches.push({ index, next: haystack[index + pattern.length] || "" });
    }
    return matches;
  }

  // What the last scan offered, by the ids the browser picks them with.
  let pickable = new Map();
  // A control keeps its id while it lives, so its label stays with it as a pattern grows.
  const controlIds = new WeakMap();
  let nextControlId = 0;

  function controlId(element) {
    let id = controlIds.get(element);
    if (!id) {
      id = "c" + nextControlId++;
      controlIds.set(element, id);
    }
    return id;
  }

  function target(id, rect, kind, extra) {
    return Object.assign(
      {
        id,
        x: rect.left,
        y: rect.top,
        width: rect.width,
        height: rect.height,
        kind,
        text: "",
        nexts: [],
        distance: 0,
      },
      extra
    );
  }

  // ---------------------------------------------------------------------------------------------------------------
  // Full CAPTCHA detection layer (`ZendiaCaptchaWatchChild.sys.mjs`), drawn challenges, areas & controls (`CAP-01`..`CAP-09`)
  // ---------------------------------------------------------------------------------------------------------------

  const PICTURE_MIN = { width: 100, height: 60 };
  const OWN_CAPTCHA_LEVELS = 4;
  const OWN_CAPTCHA_WIDEN = 4;
  const OWN_PICTURE_MIN = { width: 40, height: 24 };
  const OTHER_FIELDS =
    "input:not([type=hidden], [type=submit], [type=button], [type=reset], [type=image]), textarea, select";
  const DRAWN_MAX = 400;
  const DRAWN_CACHE_MS = 400;
  let drawnChallengesCache = { at: 0, boxes: [] };

  const WATCH_MIN_SIDE = 20;
  const WATCH_MARK_SIDE = 4;
  const WATCH_PICTURE_SIDE = 36;
  const WATCH_OPEN_SIDE = 260;
  const WATCH_FADED = 0.95;
  const WATCH_PART_ROOM = 4;
  const WATCH_ICON_SIDE = 64;
  const WATCH_TASK_SIDE = 100;
  const WATCH_SMALL_WIDTH = 200;
  const WATCH_SMALL_HEIGHT = 50;
  const WATCH_ACTED_PICTURE_SIDE = 90;
  const WATCH_BOX_MAX_WIDTH = 520;
  const WATCH_BOX_MAX_HEIGHT = 720;
  const WATCH_PROMPT_LEVELS = 6;
  const WATCH_WIDGET_LEVELS = 4;
  const WATCH_WIDGET_GROWTH = 4;
  const WATCH_MOSTLY_VIEW = 0.9;
  const WATCH_LINE_MAX = 80;
  const WATCH_LINE_LEVELS = 2;
  const WATCH_MAX_PROMPT_TEXTS = 200;
  const WATCH_MAX_OWN = 5;
  const WATCH_MAX_INLINE_SCRIPTS = 100;
  const WATCH_MAX_INLINE_TEXT = 50000;
  const WATCH_MAX_INLINE_URLS = 50;
  const WATCH_MAX_EXTENT_ELEMENTS = 2000;
  const WATCH_CONTROLS =
    "img, canvas, svg, video, button, input:not([type=hidden]), select, [role=button], [role=checkbox], [role=slider], [draggable=true], [tabindex]";
  const WATCH_ANSWER_FIELDS =
    "input:not([type]), input[type=text], input[type=tel], input[type=number], input[type=search], textarea";
  const WATCH_NOT_PROMPT = "a[href], h1, h2, option, [hidden], [aria-hidden=true]";
  const WATCH_VISIBILITY = { opacityProperty: true, visibilityProperty: true };

  function checkVisibleStrict(element) {
    if (!element || !element.isConnected) return false;
    if (typeof element.checkVisibility === "function") {
      try {
        return element.checkVisibility(WATCH_VISIBILITY);
      } catch (_) {}
    }
    const st = getComputedStyle(element);
    return !!st && st.display !== "none" && st.visibility !== "hidden" && parseFloat(st.opacity || "1") > 0;
  }

  function isCaptchaFrame() {
    return window.parent !== window && nameOfUrl(document.documentURI || location.href || "") !== null;
  }

  let activeWatchScanMemo = null;

  function watchFramesOf() {
    if (activeWatchScanMemo && activeWatchScanMemo.frames) {
      return activeWatchScanMemo.frames;
    }
    const frames = new Set(document.querySelectorAll("iframe, frame"));
    for (const frame of allFrames()) frames.add(frame);
    const list = [...frames];
    if (activeWatchScanMemo) activeWatchScanMemo.frames = list;
    return list;
  }

  function watchIsShown(element) {
    if (!checkVisibleStrict(element)) return false;
    const rect = element.getBoundingClientRect();
    return (
      rect.width >= WATCH_MIN_SIDE &&
      rect.height >= WATCH_MIN_SIDE &&
      rect.right + scrollX > 0 &&
      rect.bottom + scrollY > 0
    );
  }

  function watchVisibleRect(element, rect, opts) {
    const box = rect || element.getBoundingClientRect();
    const viewport = !opts || opts.viewport !== false;
    let left = viewport ? Math.max(box.left, 0) : box.left;
    let top = viewport ? Math.max(box.top, 0) : box.top;
    let right = viewport ? Math.min(box.right, innerWidth) : box.right;
    let bottom = viewport ? Math.min(box.bottom, innerHeight) : box.bottom;
    let node = element;
    while (node && right > left && bottom > top) {
      const position = getComputedStyle(node) ? getComputedStyle(node).position : "";
      if (position === "fixed") break;
      const parent = position === "absolute" ? node.offsetParent : node.parentElement;
      if (!parent || parent === document.body || parent === document.documentElement) break;
      const style = getComputedStyle(parent);
      if (style) {
        const pbox = parent.getBoundingClientRect();
        const innerLeft = pbox.left + (parent.clientLeft || 0);
        const innerTop = pbox.top + (parent.clientTop || 0);
        if (style.overflowX !== "visible") {
          left = Math.max(left, innerLeft);
          right = Math.min(right, innerLeft + parent.clientWidth);
        }
        if (style.overflowY !== "visible") {
          top = Math.max(top, innerTop);
          bottom = Math.min(bottom, innerTop + parent.clientHeight);
        }
      }
      node = parent;
    }
    return right > left && bottom > top ? { left, top, width: right - left, height: bottom - top } : null;
  }

  // Whether a success mark is there to see. GeeTest keeps one in its widget from the start, in a box without any width.
  function markIsSeen(element) {
    if (!isRendered(element)) return false;
    const seen = watchVisibleRect(element, null, { viewport: false });
    return !!seen && seen.width >= WATCH_MARK_SIDE && seen.height >= WATCH_MARK_SIDE;
  }

  function extentOf(element) {
    let { left, top, right, bottom } = element.getBoundingClientRect();
    const descendants = element.querySelectorAll("*");
    if (descendants.length <= WATCH_MAX_EXTENT_ELEMENTS) {
      for (const child of descendants) {
        const rect = child.getBoundingClientRect();
        if (
          rect.width < 1 ||
          rect.height < 1 ||
          rect.width > WATCH_BOX_MAX_WIDTH ||
          rect.height > WATCH_BOX_MAX_HEIGHT ||
          (rect.left >= left && rect.top >= top && rect.right <= right && rect.bottom <= bottom) ||
          !checkVisibleStrict(child)
        ) {
          continue;
        }
        const seen = watchVisibleRect(child, rect, { viewport: false });
        if (!seen) continue;
        left = Math.min(left, seen.left);
        top = Math.min(top, seen.top);
        right = Math.max(right, seen.left + seen.width);
        bottom = Math.max(bottom, seen.top + seen.height);
      }
    }
    return { left, top, right, bottom, width: right - left, height: bottom - top };
  }

  function boxAround(element, levels, growth) {
    const maxGrowth = growth === undefined ? Infinity : growth;
    const own = element.getBoundingClientRect();
    const most = own.width * own.height * maxGrowth;
    let box = element;
    let node = element.parentElement;
    for (let level = 0; node && level < levels; level++) {
      if (node === document.body || node === document.documentElement || node.localName === "form") break;
      const rect = node.getBoundingClientRect();
      const holds =
        rect.left <= own.left + 1 &&
        rect.top <= own.top + 1 &&
        rect.right >= own.right - 1 &&
        rect.bottom >= own.bottom - 1;
      if (!holds || rect.width > WATCH_BOX_MAX_WIDTH || rect.height > WATCH_BOX_MAX_HEIGHT || rect.width * rect.height > most) {
        break;
      }
      box = node;
      node = node.parentElement;
    }
    return box;
  }

  const PROMPT_SKIP_TAGS = new Set(["script", "style", "noscript", "template", "textarea", "title"]);
  const PROMPT_WORD_RE =
    /\b(?:select|click|tap|pick|type|enter|slide|drag|rotate|turn|robot|human|press|what is|solve|calculate|how much)\b/i;

  function widgetsOf(all) {
    if (activeWatchScanMemo) {
      if (!activeWatchScanMemo.widgetsAll) {
        try {
          activeWatchScanMemo.widgetsAll = [...document.querySelectorAll(WIDGETS)];
        } catch (_) {
          activeWatchScanMemo.widgetsAll = [];
        }
      }
      if (all) return activeWatchScanMemo.widgetsAll;
      if (!activeWatchScanMemo.widgetsTop) {
        activeWatchScanMemo.widgetsTop = activeWatchScanMemo.widgetsAll.filter(
          element => !(element.parentElement && element.parentElement.closest(WIDGETS))
        );
      }
      return activeWatchScanMemo.widgetsTop;
    }
    try {
      const found = [...document.querySelectorAll(WIDGETS)];
      return all ? found : found.filter(element => !(element.parentElement && element.parentElement.closest(WIDGETS)));
    } catch (_) {
      return [];
    }
  }

  const PROMPT_SKIP_SELECTOR = "script,style,noscript,template,textarea,title";

  function promptTextNodes() {
    if (!document.body) return [];
    if (typeof document.createTreeWalker === "function") {
      try {
        const texts = [];
        // SHOW_TEXT (4) without a JS NodeFilter avoids wrapping every element in the DOM and eliminates per-node
        // C++->JS filter callbacks; skipped ancestor tags are checked only on the rare text nodes matching PROMPT_WORD_RE.
        const walker = document.createTreeWalker(document.body, 4);
        let cur;
        while (texts.length < WATCH_MAX_PROMPT_TEXTS && (cur = walker.nextNode())) {
          const raw = cur.data;
          if (!raw || raw.length <= 3 || raw.length >= PROMPT_MAX * 3 || !PROMPT_WORD_RE.test(raw)) continue;
          if (raw.trim().length <= 3) continue;
          const parent = cur.parentElement;
          if (!parent) continue;
          const parentTag = (parent.localName || parent.tagName || "").toLowerCase();
          if (PROMPT_SKIP_TAGS.has(parentTag) || parent.closest(PROMPT_SKIP_SELECTOR)) continue;
          texts.push(cur);
        }
        return texts;
      } catch (_) {}
    }
    const fallback = [];
    for (const node of deepTextNodes(document.body)) {
      if (fallback.length >= WATCH_MAX_PROMPT_TEXTS) break;
      const raw = node.data || "";
      if (raw.length <= 3 || raw.length >= PROMPT_MAX * 3 || !PROMPT_WORD_RE.test(raw) || raw.trim().length <= 3) continue;
      fallback.push(node);
    }
    return fallback;
  }

  function cleanText(text) {
    return String(text || "").replace(/\s+/g, " ").trim();
  }

  // A picture named as a CAPTCHA's that is answered on itself, with no field to type in: clicked in its places, or turned
  // by the buttons next to it. What checks the answer has to be there too, or it is only a picture of a CAPTCHA.
  function pictureToActOn(picture, names) {
    const rect = picture.getBoundingClientRect();
    if (Math.min(rect.width, rect.height) < WATCH_ACTED_PICTURE_SIDE || picture.closest("button, a[href]")) return null;
    let box = picture.parentElement;
    for (let level = 0; box && box !== document.body && level < WATCH_PROMPT_LEVELS; level++, box = box.parentElement) {
      const whole = box.getBoundingClientRect();
      if (whole.width > WATCH_BOX_MAX_WIDTH || whole.height > WATCH_BOX_MAX_HEIGHT) return null;
      const buttons = [...box.querySelectorAll("button, [role=button], input[type=submit], input[type=button]")];
      if (!buttons.some(button => purposeOfElement(button) === "verify")) continue;
      if (/rotat/i.test(names) || buttons.some(button => /\b(?:rotate|turn)\b/i.test(textOf(button)))) {
        return { box, kind: "rotate", prompt: "a picture to turn" };
      }
      return { box, kind: "click", prompt: "a picture to click in" };
    }
    return null;
  }

  function ownChallenges() {
    if (!document.body || isCaptchaFrame()) return [];
    if (activeWatchScanMemo && activeWatchScanMemo.own) {
      return activeWatchScanMemo.own;
    }
    const found = [];
    for (const text of promptTextNodes()) {
      let element = text.parentElement;
      if (!element) continue;
      const kind = promptKind(text.data) || promptKind(element.textContent);
      if (!kind || element.closest(WATCH_NOT_PROMPT) || element.closest(WIDGETS)) continue;
      if (activeWatchScanMemo) activeWatchScanMemo.hasDormantOwn = true;
      if (!checkVisibleStrict(element)) continue;
      const matched = element;
      for (
        let level = 0;
        level < WATCH_LINE_LEVELS &&
        element.parentElement &&
        element.parentElement !== document.body &&
        cleanText(element.parentElement.textContent).length <= WATCH_LINE_MAX;
        level++
      ) {
        element = element.parentElement;
      }
      if (element.closest(WIDGETS)) continue;
      if (activeWatchScanMemo) activeWatchScanMemo.hasDormantOwn = true;
      const box = boxAround(element, WATCH_PROMPT_LEVELS);
      if (!watchIsShown(box) || !box.querySelector(WATCH_CONTROLS)) continue;
      const line = cleanText(element.innerText);
      const own = cleanText(matched.innerText || text.data);
      found.push({ box, kind, prompt: line.includes(own) ? line : own });
    }
    const hasInputs = document.getElementsByTagName("input").length > 0;
    const hasTextareas = document.getElementsByTagName("textarea").length > 0;
    const hasImgs = document.getElementsByTagName("img").length > 0;
    const hasCanvases = document.getElementsByTagName("canvas").length > 0;
    if (hasInputs || hasTextareas || hasImgs || hasCanvases) {
      for (const element of document.querySelectorAll(
        "input[placeholder], input[aria-label], textarea[placeholder], img[alt], canvas[aria-label]"
      )) {
        const label = element.getAttribute("placeholder") || element.getAttribute("aria-label") || element.getAttribute("alt");
        const kind = promptKind(label);
        if (!kind || kind === "checkbox" || element.closest(WIDGETS)) continue;
        if (activeWatchScanMemo) activeWatchScanMemo.hasDormantOwn = true;
        if (!checkVisibleStrict(element)) continue;
        const box = boxAround(element, WATCH_PROMPT_LEVELS);
        if (watchIsShown(box) && (kind !== "text" || box.querySelector("img, canvas, svg"))) {
          found.push({ box, kind, prompt: cleanText(label) });
        }
      }
    }
    if (hasImgs || hasCanvases) {
      for (const picture of document.querySelectorAll("img, canvas")) {
      // An address that holds the picture itself says nothing, and is too long to read past.
      const names =
        (picture.getAttribute("src") || "").replace(/^data:.*/is, "") +
        " " +
        (picture.getAttribute("alt") || "") +
        " " +
        (picture.getAttribute("id") || "") +
        " " +
        (picture.getAttribute("class") || "") +
        " " +
        (picture.getAttribute("name") || "") +
        " " +
        (picture.getAttribute("title") || "") +
        " " +
        (picture.getAttribute("aria-label") || "");
      if (!namesOwnCaptcha(names) || picture.closest(WIDGETS)) continue;
      if (activeWatchScanMemo) activeWatchScanMemo.hasDormantOwn = true;
      if (!watchIsShown(picture)) continue;
      let box = picture.parentElement;
      for (let level = 0; box && level < OWN_CAPTCHA_LEVELS && !box.querySelector(WATCH_ANSWER_FIELDS); level++) {
        box = box.parentElement;
      }
      if (!box || !box.querySelector(WATCH_ANSWER_FIELDS)) {
        const acted = pictureToActOn(picture, names);
        if (acted) found.push(acted);
        continue;
      }
      // The rows of a form are as wide as the form, so what counts is how far the picture and its field reach.
      const fields = [...box.querySelectorAll(WATCH_ANSWER_FIELDS)].filter(field => checkVisibleStrict(field));
      const field = fields.find(each => namesOwnCaptcha(`${each.name} ${each.id}`)) || fields[0];
      const seen = [picture, field || picture].map(each => each.getBoundingClientRect());
      const reach = Math.max(...seen.map(rect => rect.right)) - Math.min(...seen.map(rect => rect.left));
      if (reach <= WATCH_BOX_MAX_WIDTH && box.getBoundingClientRect().height <= WATCH_BOX_MAX_HEIGHT) {
        const label = field ? cleanText([...(field.labels || [])].map(each => each.innerText).join(" ")) : "";
        found.push({ box, kind: "text", prompt: label || "picture and answer field" });
      }
      }
    }
    if (hasInputs || hasTextareas) {
    for (const field of document.querySelectorAll(WATCH_ANSWER_FIELDS)) {
      const names = ["name", "id", "placeholder", "aria-label"].map(name => field.getAttribute(name) || "").join(" ");
      if (!namesOwnCaptcha(names) || CAPTCHA_SETTING.test(names) || isSearchField(field)) continue;
      if (isTokenField(field.name) || field.closest(WIDGETS)) continue;
      if (activeWatchScanMemo) activeWatchScanMemo.hasDormantOwn = true;
      if (!checkVisibleStrict(field) || found.some(({ box }) => box.contains(field))) continue;
      const label = cleanText([...(field.labels || [])].map(each => each.innerText).join(" "));
      const box = boxAround(field, WATCH_PROMPT_LEVELS);
      if (!watchIsShown(box)) continue;
      const prompt = label || cleanText(box.innerText) || cleanText(field.getAttribute("placeholder")) || "a question";
      found.push({ box, kind: promptKind(prompt) || "word", prompt });
    }
    }
    const rank = item => (item.kind === "checkbox" ? 1 : 0);
    const kept = [];
    for (const item of found) {
      const other = kept.find(o => o.box === item.box || o.box.contains(item.box) || item.box.contains(o.box));
      if (!other) {
        kept.push(Object.assign({}, item));
        continue;
      }
      if (item.box.contains(other.box)) other.box = item.box;
      if (rank(item) < rank(other)) {
        other.kind = item.kind;
        other.prompt = item.prompt;
      }
    }
    const result = kept
      .filter(item => !kept.some(other => other !== item && other.box.contains(item.box)))
      .slice(0, WATCH_MAX_OWN);
    if (activeWatchScanMemo) activeWatchScanMemo.own = result;
    return result;
  }

  const inlineScriptUrlsCache = new WeakMap();
  const INLINE_URLS_RE = /https?:\/\/[^\s"'`<>()\\]+/g;

  function scriptUrls() {
    const urls = new Set();
    for (const script of document.scripts || []) {
      if (script.src) urls.add(script.src);
    }
    for (const link of document.querySelectorAll("link[rel=modulepreload][href], link[rel=preload][as=script][href]")) {
      if (link.href) urls.add(link.href);
    }
    let read = 0;
    for (const script of document.querySelectorAll("script:not([src])")) {
      if (/json|template|html/i.test(script.type || "")) continue;
      if (++read > WATCH_MAX_INLINE_SCRIPTS) break;
      let found = inlineScriptUrlsCache.get(script);
      if (!found) {
        found = [...String(script.text || "").slice(0, WATCH_MAX_INLINE_TEXT).matchAll(INLINE_URLS_RE)]
          .slice(0, WATCH_MAX_INLINE_URLS)
          .map(match => match[0]);
        inlineScriptUrlsCache.set(script, found);
      }
      for (const url of found) urls.add(url);
    }
    return [...urls];
  }

  function scanPage() {
    const detections = [];
    for (const frame of watchFramesOf()) {
      const src = frameSrcOf(frame);
      const name = src && nameOfUrl(src);
      if (name) {
        detections.push({
          signal: "frame",
          name,
          kind: kindOfUrl(src),
          challenge: isChallengeUrl(src),
          hidden: !watchIsShown(frame),
          detail: src.slice(0, 200),
        });
      }
    }
    for (const url of scriptUrls()) {
      const name = nameOfScriptUrl(url);
      if (name) {
        detections.push({
          signal: "script",
          name,
          kind: kindOfScriptUrl(url),
          challenge: false,
          hidden: false,
          detail: url.slice(0, 200),
        });
      }
    }
    const widgets = widgetsOf(false).filter(element => watchIsShown(element)).length;
    if (widgets) {
      detections.push({ signal: "widget", detail: String(widgets) });
    }
    for (const { kind, prompt } of ownChallenges()) {
      detections.push({ signal: "own", kind, detail: prompt.slice(0, 200) });
    }
    for (const field of document.querySelectorAll("input[name], textarea[name]")) {
      const name = String(field.name || "").slice(0, 64);
      if (isTokenField(name)) {
        detections.push({ signal: "token", detail: name });
        continue;
      }
      const visible = field.type !== "hidden" && isRendered(field);
      if (isHoneypotField(name, visible)) {
        detections.push({ signal: "honeypot", kind: "honeypot", detail: name });
      }
    }
    return detections;
  }

  const backgroundProbes = new WeakMap();
  const BACKGROUND_URLS = /url\(\s*(["']?)([^"')]+)\1\s*\)/g;
  const LOADER_NAMES = /(?:^|[-_\s])(?:loading|loader|spinner|spin|skeleton)(?:$|[-_\s])/i;
  const OVERLAY_NAMES = /(?:^|[-_\s])ai[-_]?detect(?:$|[-_\s])/i;
  const CHECKBOX_NAMES = /(?:^|[-_])(?:check(?:box)?|cb|tick)(?:$|[-_])/i;
  const CHECKED_NAMES = /(?:^|[-_])(?:checked|is-checked|done|success|verified|passed|solved)(?:$|[-_])/i;
  const WATCH_CLICKABLE = "button, [role=button], [role=checkbox], label, [tabindex], [onclick]";
  const MANAGED_PASSED =
    /^(?:success!?|verified|you are verified|验证成功|验证通过|已验证|проверка пройдена|подтверждено|認証成功|確認済み|verificado|vérifié|verifiziert|인증 완료|확인됨)$/i;
  const MANAGED_FAILED =
    /^(?:verification (?:failed|expired)|failed|expired|error|验证失败|验证已过期|已过期|ошибка|проверка не пройдена|истекло|認証に失敗|期限切れ|verificación fallida|échec|fehlgeschlagen|falha|인증 실패|만료됨)\b/i;
  const SELF_READ_KINDS = new Set(["checkbox", "managed", "proof-of-work", "score", "invisible"]);
  const STATUS_TEXT_MAX = 80;
  const EXPIRED_WORDS =
    /^(?:\S+\s+){0,5}?(?:expired|timed\s+out|time-?out|已过期|超时|истек|期限切れ|caducado|expiré|abgelaufen|만료)\b/i;
  const RETRY_WORDS =
    /\b(?:retry|try again|refresh|reload|start again|verify again|check again|reset|new challenge)\b|重试|刷新|再试|повтор|обновить|再試行|やり直/i;
  const FAILED_WORDS =
    /^(?:\S+\s+){0,3}?(?:failed|failure|error|验证失败|失败|ошибка|не пройдена|失敗|fallida|échec|fehlgeschlagen|falha|실패)\b/i;
  const EXPIRED_NAMES = /(?:^|[-_])(?:expired?|expiry|timeout|timed-?out)(?:$|[-_])/i;
  const FAILED_NAMES = /(?:^|[-_])(?:fail|failed|failure|error)(?:$|[-_])/i;
  const PASSED_NAMES = /(?:^|[-_])(?:success|verified|passed|solved)(?:$|[-_])/i;
  const EXPIRED_STATES = new Set(["expired", "timeout"]);
  const FAILED_STATES = new Set(["error", "failed", "failure"]);
  const STATUS_RANK = { expired: 0, failed: 1, passed: 2 };
  const LOADING_NAMES = /(?:^|[-_])(?:loading|checking|busy)$/i;
  const LOADING_MAX_MS = 10000;
  let loadingSinceAt = null;
  let lastChallengeTarget = null;

  function elementNamesOf(element) {
    return `${element.id || ""} ${(element.getAttribute && element.getAttribute("class")) || ""}`;
  }

  function isLoader(element) {
    return LOADER_NAMES.test(elementNamesOf(element)) && checkVisibleStrict(element);
  }

  const BACKGROUND_PROBE_TIMEOUT_MS = 3500;

  function backgroundsLoaded(root) {
    let probes = backgroundProbes.get(document);
    if (!probes) {
      probes = new Map();
      backgroundProbes.set(document, probes);
    }
    const elements = [root, ...root.querySelectorAll("*")];
    if (elements.length > WATCH_MAX_EXTENT_ELEMENTS) return true;
    const now = Date.now();
    for (const element of elements) {
      const painted = getComputedStyle(element) ? getComputedStyle(element).backgroundImage : "";
      if (!painted || !painted.includes("url(")) continue;
      const { width, height } = element.getBoundingClientRect();
      if (width < WATCH_MIN_SIDE || height < WATCH_MIN_SIDE) continue;
      if (!checkVisibleStrict(element)) continue;
      for (const match of painted.matchAll(BACKGROUND_URLS)) {
        const url = match[2];
        let probe = probes.get(url);
        if (!probe) {
          const image = new Image();
          probe = { ready: false, at: now };
          const done = () => {
            probe.ready = true;
          };
          image.onload = done;
          image.onerror = done;
          image.src = url;
          if (image.complete) {
            probe.ready = true;
          } else if (typeof image.decode === "function") {
            image.decode().then(done, done);
          }
          probes.set(url, probe);
        }
        if (!probe.ready && now - probe.at >= BACKGROUND_PROBE_TIMEOUT_MS) {
          probe.ready = true;
        }
        if (!probe.ready) return false;
      }
    }
    return true;
  }

  function picturesLoaded(element) {
    const images = [
      ...(element.localName === "img" ? [element] : []),
      ...element.querySelectorAll("img"),
    ].filter(image => checkVisibleStrict(image));
    return images.every(image => image.complete && image.naturalWidth > 0) && backgroundsLoaded(element);
  }

  function watchLoading(root) {
    const elements = [root, ...root.querySelectorAll("*")];
    if (elements.length > WATCH_MAX_EXTENT_ELEMENTS) return false;
    for (const element of elements) {
      if (element === root) continue;
      const { width, height } = element.getBoundingClientRect();
      if (width < WATCH_MIN_SIDE || height < WATCH_MIN_SIDE) continue;
      if (isLoader(element)) return true;
    }
    return false;
  }

  function watchArriving(element) {
    const ends = animation =>
      animation.playState === "running" &&
      animation.effect &&
      Number.isFinite(animation.effect.getComputedTiming().endTime);
    try {
      if (typeof element.getAnimations === "function" && element.getAnimations({ subtree: true }).some(ends)) {
        return true;
      }
      let opacity = 1;
      for (let node = element; node; node = node.parentElement) {
        if (node !== element && typeof node.getAnimations === "function" && node.getAnimations().some(ends)) {
          return true;
        }
        const st = getComputedStyle(node);
        opacity *= Number(st && st.opacity != null ? st.opacity : 1);
      }
      if (opacity < WATCH_FADED) return true;
    } catch (_) {}
    return false;
  }

  function isBackgroundPictureBox(element, rect, bg) {
    if (!bg || !bg.includes("url(")) return false;
    if (element.childElementCount <= 1) return true;
    return (
      element.childElementCount <= 6 &&
      rect.width <= WATCH_BOX_MAX_WIDTH &&
      rect.height <= WATCH_BOX_MAX_HEIGHT &&
      !element.querySelector("button, input, textarea, select, a[href], h1, h2, h3, p") &&
      cleanText(element.textContent).length <= 40
    );
  }

  function picturesShown(element) {
    let count = 0;
    for (const picture of [element, ...element.querySelectorAll("*")]) {
      const tag = picture.localName;
      const mediaTag = tag === "img" || tag === "canvas" || tag === "video" || tag === "image";
      const rect = picture.getBoundingClientRect();
      const { width, height } = rect;
      const bg = mediaTag ? "" : getComputedStyle(picture) ? getComputedStyle(picture).backgroundImage || "" : "";
      const painted = !mediaTag && isBackgroundPictureBox(picture, rect, bg);
      if (!mediaTag && !painted) continue;
      const wideTextPic = (tag === "img" || tag === "canvas") && width >= 60 && height >= OWN_PICTURE_MIN.height;
      if ((!wideTextPic && (width < WATCH_PICTURE_SIDE || height < WATCH_PICTURE_SIDE)) || !checkVisibleStrict(picture)) {
        continue;
      }
      if (tag !== "img" || (picture.complete && picture.naturalWidth > 0)) count++;
    }
    return count;
  }

  function watchClickable(element) {
    if (!checkVisibleStrict(element)) return false;
    const { width, height } = element.getBoundingClientRect();
    return width >= 8 && height >= 8;
  }

  function checkboxOf(root) {
    const real = [...root.querySelectorAll("[role=checkbox], input[type=checkbox]")].find(watchClickable);
    if (real) return real;
    for (const element of root.querySelectorAll("[aria-label], [title]")) {
      const label = element.getAttribute("aria-label") || element.getAttribute("title");
      if (watchClickable(element) && promptKind(label) === "checkbox") return element;
    }
    const named = [root, ...root.querySelectorAll("[class], [id]")].filter(
      element =>
        (CHECKBOX_NAMES.test(element.id || "") || [...(element.classList || [])].some(name => CHECKBOX_NAMES.test(name))) &&
        watchClickable(element)
    );
    const deepest = named.find(element => !named.some(other => other !== element && element.contains(other)));
    if (deepest) return deepest;
    const says = element =>
      element.childElementCount <= 2 && watchClickable(element) && promptKind(element.innerText) === "checkbox";
    for (let element of root.querySelectorAll("*")) {
      if (says(element)) {
        // The innermost that says so: a click on a box around a button is none on the button.
        for (let inner = element; inner; inner = [...element.children].find(says)) element = inner;
        const targetEl = element.closest(WATCH_CLICKABLE);
        return targetEl && root.contains(targetEl) ? targetEl : element;
      }
    }
    return null;
  }

  function isCheckedBox(control) {
    if (control.getAttribute("aria-checked") === "true" || control.checked === true) return true;
    return [control, control.parentElement].some(
      element => element && [...(element.classList || [])].some(name => CHECKED_NAMES.test(name))
    );
  }

  // Whether a ticked box also says that the check passed. A tick alone may still be opening the challenge.
  function saysPassed(control) {
    return [control, control.parentElement].some(
      element => element && [...(element.classList || [])].some(name => PASSED_NAMES.test(name))
    );
  }

  function retryControlOf(root) {
    for (const element of deepElements(root)) {
      if (!watchClickable(element)) continue;
      if (
        !element.matches("button, [role=button], a[href], input[type=button], input[type=submit], [tabindex]")
      ) {
        continue;
      }
      if (purposeOfElement(element) === "reload") return element;
      const label = [
        element.getAttribute("aria-label"),
        element.getAttribute("title"),
        element.innerText || element.textContent,
        element.id,
        element.getAttribute("class"),
      ]
        .filter(Boolean)
        .join(" ")
        .slice(0, 200);
      if (RETRY_WORDS.test(label)) return element;
    }
    return null;
  }

  function managedCheckbox(peek, name) {
    let control = null;
    let passed = false;
    let expired = false;
    let failed = false;
    for (const element of deepElements(document)) {
      if (element.localName === "input" && element.type === "checkbox" && !control) {
        const holder = element.closest("label") || element;
        if (watchClickable(holder)) control = holder;
      } else if (element.childElementCount === 0 && checkVisibleStrict(element)) {
        const words = cleanText(element.textContent);
        if (MANAGED_PASSED.test(words)) {
          passed = true;
          break;
        }
        if (EXPIRED_WORDS.test(words)) expired = true;
        else if (MANAGED_FAILED.test(words)) failed = true;
      }
    }
    if (passed) return { passed: true };
    if (expired) {
      const retry = control || retryControlOf(document);
      if (retry) {
        if (peek) return { checkbox: true, done: true, expired: true };
        retry.click();
        return { opened: true, name };
      }
      return { done: true, expired: true };
    }
    if (failed) return { done: true };
    if (!control) return null;
    if (peek) return { checkbox: true };
    control.click();
    return { opened: true, name };
  }

  // The checkbox of a service's frame. An element with the name can be what the checkbox is in (Yandex SmartCaptcha).
  function checkboxOfFrame() {
    const real = "[role='checkbox'], input[type='checkbox']";
    const named = document.querySelector("#recaptcha-anchor") || document.querySelector("#checkbox");
    return (named && !named.matches(real) && named.querySelector(real)) || named || document.querySelector(real);
  }

  function frameCheckbox(peek) {
    if (window.parent === window) return null;
    const url = document.documentURI || location.href || "";
    const name = nameOfUrl(url);
    const kind = kindOfUrl(url);
    if (!name) return null;
    if (isChallengeUrl(url)) {
      if (statusOf(document, false) === "expired") {
        const retry = retryControlOf(document);
        if (retry) {
          if (peek) return { checkbox: true, done: true, expired: true };
          retry.click();
          return { opened: true, name };
        }
        return { done: true, expired: true };
      }
      return null;
    }
    if (kind !== "checkbox" && kind !== "managed") return null;
    if (kind === "managed") return managedCheckbox(peek, name);
    const control = checkboxOfFrame();
    if (!control) return null;
    if (isCheckedBox(control) || statusOf(document, false) === "passed") return { passed: true };
    const expired = statusOf(document, false) === "expired";
    if (peek) return expired ? { checkbox: true, expired: true } : { checkbox: true };
    control.click();
    return { opened: true, name };
  }

  function openWidget() {
    const view = innerWidth * innerHeight;
    return (
      widgetsOf(true).find(widget => {
        const { width, height } = widget.getBoundingClientRect();
        return (
          width >= WATCH_OPEN_SIDE &&
          height >= WATCH_OPEN_SIDE &&
          width * height < view * WATCH_MOSTLY_VIEW &&
          watchIsShown(widget)
        );
      }) || null
    );
  }

  function holdsFrame(element, frames) {
    return frames.some(frame => {
      for (let node = frame; node; node = node.parentNode || node.host) {
        if (node === element) return true;
      }
      return false;
    });
  }

  function pageCheckbox(peek) {
    if (isCaptchaFrame()) return null;
    const own = ownChallenges();
    const shownWidgets = widgetsOf(false).filter(
      widget => watchIsShown(widget) && !widget.querySelector("iframe, frame")
    );
    // Expired in-page widgets (including proof-of-work widgets like Friendly Captcha / Altcha / Cap.js normally
    // in `NOT_OPENED`, plus GeeTest / custom widgets) may show a clickable Retry button or unchecked checkbox.
    for (const widget of shownWidgets) {
      if (statusOf(widget, false) !== "expired") continue;
      const control =
        (widget.matches("button, [role=button], input[type=button]") ? widget : null) ||
        checkboxOf(widget) ||
        retryControlOf(widget);
      if (!control) continue;
      if (peek) return { checkbox: true, expired: true };
      control.scrollIntoView({ block: "center", inline: "nearest", behavior: "instant" });
      control.click();
      return { opened: true, name: "widget" };
    }
    const widgets = shownWidgets.filter(widget => !widget.matches(NOT_OPENED));
    if (own.some(({ kind }) => kind !== "checkbox")) return null;
    if (openWidget()) return null;
    const roots = [
      ...own.map(({ box }) => ({ root: box, name: "page" })),
      ...widgets.map(widget => ({ root: widget, name: "widget" })),
    ];
    for (const { root, name } of roots) {
      const control = root.matches("button, [role=button], input[type=button]") ? root : checkboxOf(root);
      if (!control) continue;
      if (isCheckedBox(control)) return { passed: true, ticked: !saysPassed(control) };
      if (peek) return { checkbox: true };
      control.scrollIntoView({ block: "center", inline: "nearest", behavior: "instant" });
      control.click();
      return { opened: true, name };
    }
    return null;
  }

  function ownText(element) {
    let text = "";
    for (const node of element.childNodes || []) {
      if (node.nodeType === 3) text += " " + node.data;
    }
    return cleanText(text);
  }

  function* selfAndDeep(root) {
    if (root.nodeType === 1) {
      yield root;
      const shadow = shadowRootOf(root);
      if (shadow) yield* deepElements(shadow);
    }
    yield* deepElements(root);
  }

  function statusOfElement(element, passes) {
    const state = element.dataset && element.dataset.state ? element.dataset.state.toLowerCase() : "";
    if (state && EXPIRED_STATES.has(state)) return "expired";
    if (state && FAILED_STATES.has(state)) return "failed";
    const words = ownText(element);
    if (words && words.length <= STATUS_TEXT_MAX) {
      if (EXPIRED_WORDS.test(words)) return "expired";
      if (FAILED_WORDS.test(words)) return "failed";
      if (passes && MANAGED_PASSED.test(words)) return "passed";
    }
    const names = [element.id, ...(element.classList || [])].filter(Boolean);
    if (!names.length) return null;
    const rules = [
      ["expired", EXPIRED_NAMES],
      ["failed", FAILED_NAMES],
      ...(passes ? [["passed", PASSED_NAMES]] : []),
    ];
    const hit = rules.find(([, rule]) => names.some(name => rule.test(name)));
    const named = hit ? hit[0] : null;
    return named && cleanText(element.textContent) ? named : null;
  }

  function statusOf(root, passes) {
    let found = null;
    for (const element of selfAndDeep(root)) {
      const status = statusOfElement(element, !!passes);
      if (status && (!found || STATUS_RANK[status] < STATUS_RANK[found]) && checkVisibleStrict(element)) {
        found = status;
        if (found === "expired") break;
      }
    }
    return found;
  }

  function loadingFor() {
    const control = checkboxOfFrame();
    const spinning =
      !!control &&
      (control.getAttribute("aria-busy") === "true" ||
        [...(control.classList || [])].some(name => LOADING_NAMES.test(name)));
    if (!spinning) {
      loadingSinceAt = null;
      return null;
    }
    if (loadingSinceAt === null) loadingSinceAt = Date.now();
    return Date.now() - loadingSinceAt;
  }

  function frameState() {
    const url = document.documentURI || location.href || "";
    const name = nameOfUrl(url);
    if (isChallengeUrl(url)) {
      const challengeStatus = statusOf(document, false);
      if (challengeStatus === "expired") {
        return { state: "failed", name, how: `${name} says the challenge expired` };
      }
      return { state: "none" };
    }
    const kind = kindOfUrl(url);
    const answer = frameCheckbox(true);
    if (kind === "checkbox" && answer && answer.passed) {
      return { state: "solved", name, how: `${name}'s checkbox is ticked` };
    }
    const status = kind === "checkbox" || kind === "managed" ? statusOf(document, kind === "managed") : null;
    if (status === "expired") return { state: "failed", name, how: `${name} says the check expired` };
    if (status === "failed") return { state: "failed", name, how: `${name} says the check failed` };
    if ((answer && answer.passed) || status === "passed") {
      return { state: "solved", name, how: `${name} says the check passed` };
    }
    const spun = answer && answer.checkbox ? loadingFor() : null;
    if (spun != null && spun < LOADING_MAX_MS) {
      return { state: "checking", name, how: `${name} is checking the click` };
    }
    if (spun != null) {
      return {
        state: "unchecked",
        name,
        how: `${name}'s checkbox is stuck checking the click: click it again or reload`,
      };
    }
    if (answer && answer.done) {
      return {
        state: "failed",
        name,
        how: answer.expired ? `${name} says the check expired` : `${name} says the check failed or expired`,
      };
    }
    if (answer && answer.checkbox) {
      return { state: "unchecked", name, how: `${name}'s checkbox is not ticked` };
    }
    if (kind === "managed" && innerWidth >= WATCH_MIN_SIDE && innerHeight >= WATCH_MIN_SIDE) {
      return { state: "checking", name, how: `${name} is checking on its own` };
    }
    return { state: "none" };
  }

  function pageState() {
    let best = { state: "none" };
    const take = reading => {
      if (reading.state !== best.state && strongerState(best.state, reading.state) === reading.state) {
        best = reading;
      }
    };
    const frames = watchFramesOf();
    for (const frame of frames) {
      const src = frameSrcOf(frame);
      const name = src && nameOfUrl(src);
      if (!name || !watchIsShown(frame)) continue;
      if (isChallengeUrl(src)) {
        take({ state: "open", name, how: `${name}'s challenge is open` });
      } else if (!SELF_READ_KINDS.has(kindOfUrl(src))) {
        take({ state: "shown", name, how: `${name} is shown` });
      }
    }
    const own = ownChallenges();
    for (const { kind, prompt } of own) {
      if (kind !== "checkbox") {
        take({
          state: "open",
          name: "page",
          how: `the page's challenge "${prompt.slice(0, 80)}" is shown`,
        });
      }
    }
    const popup = openWidget();
    if (popup && !holdsFrame(popup, frames)) {
      take({ state: "open", name: "widget", how: "a challenge's popup is open" });
    }
    let widgetExpired = false;
    for (const widget of widgetsOf(false)) {
      if (!watchIsShown(widget) || holdsFrame(widget, frames)) continue;
      const status = statusOf(widget, false);
      if (status === "expired") {
        widgetExpired = true;
        best = { state: "failed", name: "widget", how: "its widget says the check expired" };
        break;
      }
      if (status === "failed") {
        take({ state: "failed", name: "widget", how: "its widget says the check failed" });
      }
    }
    if (!widgetExpired) {
      for (const { box } of own) {
        if (box && statusOf(box, false) === "expired") {
          widgetExpired = true;
          best = { state: "failed", name: "page", how: "the page's challenge says the check expired" };
          break;
        }
      }
    }
    const checkbox = pageCheckbox(true);
    if (checkbox && checkbox.checkbox && !widgetExpired) {
      take({ state: "unchecked", name: "page", how: "its checkbox is not ticked" });
    } else if (checkbox && checkbox.passed) {
      take({ state: "solved", name: "page", how: "its checkbox is ticked" });
    }
    for (const field of document.querySelectorAll("input[name], textarea[name]")) {
      if (!isTokenField(field.name)) continue;
      const fieldName = String(field.name || "").slice(0, 64);
      const filled = tokenStateOf(field.value);
      if (filled === "solved") {
        take({ state: "solved", how: `its answer field ${fieldName} is filled` });
      } else if (filled === "failed") {
        const isExpiredToken = /EXPIRED/i.test(String(field.value || ""));
        take({
          state: "failed",
          how: isExpiredToken
            ? `its answer field ${fieldName} expired`
            : `its answer field ${fieldName} says the check failed`,
        });
      } else if (filled === "checking") {
        take({ state: "checking", how: `its answer field ${fieldName} says the check is running` });
      }
    }
    const marked = [];
    try {
      for (const widget of document.querySelectorAll(SOLVED_MARKS)) {
        const state = widget.dataset ? widget.dataset.state || "" : "";
        if (marksSolved(widget.classList, state) && markIsSeen(widget)) {
          marked.push(widget);
          take({ state: "solved", how: "its widget shows the success mark" });
        }
      }
    } catch (_) {}
    if (best.state === "none") {
      const shown = widgetsOf(false).some(
        widget =>
          watchIsShown(widget) &&
          !holdsFrame(widget, frames) &&
          !marked.some(mark => widget.contains(mark) || mark.contains(widget))
      );
      if (shown || own.length) {
        take({ state: "shown", name: "page", how: "a challenge is shown" });
      }
    }
    return best;
  }

  // Where a challenge keeps its sound: a CAPTCHA's own frame, or what the page draws of one.
  function soundRoots() {
    if (isCaptchaFrame()) return [document];
    return [...widgetsOf(false), ...ownChallenges().map(({ box }) => box)];
  }

  // The address of the sound that says the challenge, for who cannot see its picture, or null. Services put it in an audio
  // element (reCAPTCHA once its audio challenge is chosen, MTCaptcha from the start), older ones link to the file.
  function soundIn(roots) {
    for (const root of roots) {
      let link = null;
      for (const element of deepElements(root)) {
        if (element.localName === "audio") {
          const source = element.getAttribute("src") ? element : element.querySelector("source[src]");
          if (source) return source.getAttribute("src").startsWith("data:") ? source.getAttribute("src") : source.src;
        } else if (!link && element.localName === "a" && SOUND_FILE.test(element.getAttribute("href") || "")) {
          link = element.href;
        }
      }
      if (link) return link;
    }
    return isCaptchaFrame() ? soundPlayedBy(document) : null;
  }

  // A sound can be played by an audio element that is in no document (Yandex SmartCaptcha). While the challenge has a
  // button to play it, the last sound its frame has made is the one.
  function soundPlayedBy(root) {
    const sounds = typeof globalThis.__zendiaSounds === "function" ? JSON.parse(globalThis.__zendiaSounds()) : [];
    if (!sounds.length) return null;
    const plays = [...root.querySelectorAll("button, [role=button]")].some(
      button => purposeOfElement(button) === "play" && isRendered(button)
    );
    return plays ? sounds[sounds.length - 1] : null;
  }

  // Tells one sound from another. An address can hold all of the sound, so only some of it is looked at.
  function soundKey(address) {
    let hash = address.length;
    const step = Math.max(1, Math.floor(address.length / 256));
    for (let at = 0; at < address.length; at += step) hash = (Math.imul(hash, 31) + address.charCodeAt(at)) | 0;
    return (hash >>> 0).toString(16);
  }

  // The sound itself, read where it is allowed to be: in the frame that plays it.
  async function readSound(address) {
    let bytes;
    let type;
    if (/^https?:/.test(address) && new URL(address).origin !== location.origin && typeof globalThis.__zendiaReadSound === "function") {
      // The sound of another site can be played, but not be read by script (Yandex SmartCaptcha), so the engine reads it.
      const read = JSON.parse((await globalThis.__zendiaReadSound(address)) || "null");
      if (!read) return null;
      bytes = Uint8Array.from(atob(read.data), letter => letter.charCodeAt(0));
      type = read.type;
    } else {
      const response = await fetch(address, { credentials: "include", signal: AbortSignal.timeout(SOUND_READ_MS) });
      if (!response.ok) return null;
      bytes = new Uint8Array(await response.arrayBuffer());
      type = response.headers.get("content-type");
    }
    if (!bytes.length || bytes.length > SOUND_MAX_BYTES) return null;
    const starts = text => [...text].every((letter, at) => bytes[at] === letter.charCodeAt(0));
    let mime = null;
    if (starts("ID3") || (bytes[0] === 0xff && (bytes[1] & 0xe0) === 0xe0)) mime = "audio/mpeg";
    else if (starts("RIFF")) mime = "audio/wav";
    else if (starts("OggS")) mime = "audio/ogg";
    else if (starts("fLaC")) mime = "audio/flac";
    else {
      const told = (type || "").split(";")[0].trim().toLowerCase();
      if (!/^audio\/[\w.+-]+$/.test(told)) return null;
      mime = told;
    }
    let text = "";
    for (let at = 0; at < bytes.length; at += 0x8000) text += String.fromCharCode(...bytes.subarray(at, at + 0x8000));
    return { mime, data: btoa(text) };
  }

  async function captchaSound() {
    const address = soundIn(soundRoots());
    if (address) {
      try {
        const sound = await readSound(address);
        if (sound) return Object.assign(sound, { key: soundKey(address) });
      } catch (_) {}
    }
    const inFrames = await Promise.all(
      allFrames().map(async frame => {
        const res = await evalInFrame(frame, { op: "captcha_sound" }, SOUND_READ_MS + 500);
        return res && res.kind === "agent_result" ? res.data : null;
      })
    );
    return inFrames.find(Boolean) || null;
  }

  function captchaState() {
    try {
      if (!document.documentElement) return { state: "none" };
      const state = isCaptchaFrame() ? frameState() : pageState();
      const sound = soundIn(soundRoots());
      return sound ? Object.assign({}, state, { audio: soundKey(sound) }) : state;
    } catch (_) {
      return { state: "none" };
    }
  }

  function openChallenge(peek) {
    return frameCheckbox(!!peek) || pageCheckbox(!!peek);
  }

  // Whether the last look for a challenge found one that is scrolled out of sight.
  let challengeUnseen = false;

  function challengeRectEntry(stay) {
    challengeUnseen = false;
    if (!document.documentElement) return null;
    const frames = watchFramesOf().filter(frame => nameOfUrl(frameSrcOf(frame)));
    const own = ownChallenges();
    const view = innerWidth * innerHeight;
    const allWidgets = widgetsOf(true);
    const openWidgets = allWidgets.filter(element => {
      if (!watchIsShown(element) || holdsFrame(element, frames)) return false;
      const { width, height } = element.getBoundingClientRect();
      return width >= WATCH_OPEN_SIDE && height >= WATCH_OPEN_SIDE && width * height < view * WATCH_MOSTLY_VIEW;
    });
    const openWidgetSet = new Set(openWidgets);
    const otherWidgets = allWidgets.filter(element => !openWidgetSet.has(element));
    const kinds = [
      frames.filter(frame => isChallengeUrl(frameSrcOf(frame))),
      openWidgets,
      frames.filter(frame => !isChallengeUrl(frameSrcOf(frame))),
      otherWidgets,
      own.filter(({ kind }) => kind !== "checkbox").map(({ box }) => box),
      own.filter(({ kind }) => kind === "checkbox").map(({ box }) => box),
    ];
    for (let kind = 0; kind < kinds.length; kind++) {
      const shown = kinds[kind]
        .filter(element => watchIsShown(element))
        .map(element => {
          const { width, height } = element.getBoundingClientRect();
          return { element, area: width * height };
        })
        .sort((a, b) => b.area - a.area);
      const ordered = [
        ...shown.filter(({ area }) => area < view * WATCH_MOSTLY_VIEW),
        ...shown.filter(({ area }) => area >= view * WATCH_MOSTLY_VIEW),
      ];
      for (const { element } of ordered) {
        let targetEl = element;
        if (kind === 1 || kind === 3) {
          const { width, height } = element.getBoundingClientRect();
          targetEl =
            width < WATCH_SMALL_WIDTH || height < WATCH_SMALL_HEIGHT
              ? boxAround(element, WATCH_WIDGET_LEVELS)
              : boxAround(element, WATCH_WIDGET_LEVELS, WATCH_WIDGET_GROWTH);
        }
        const isFrame = kind === 0 || kind === 2;
        lastChallengeTarget = targetEl;
        const reach = () => (isFrame ? targetEl.getBoundingClientRect() : extentOf(targetEl));
        let full = reach();
        if (!stay) {
          targetEl.scrollIntoView({
            block: full.height > innerHeight ? "start" : "center",
            inline: "nearest",
            behavior: "instant",
          });
          full = reach();
          if (full.top < 0 || full.bottom > innerHeight) {
            scrollBy({ top: full.top - Math.max(0, (innerHeight - full.height) / 2), behavior: "instant" });
            full = reach();
          }
        }
        const rect = watchVisibleRect(targetEl, full);
        if (!rect || rect.width < WATCH_MIN_SIDE || rect.height < WATCH_MIN_SIDE) {
          challengeUnseen = true;
          continue;
        }
        const fInfo = isFrame ? frameInfoOf(element) : null;
        return {
          frameEl: isFrame ? element : null,
          info: Object.assign({}, rect, {
            fullWidth: full.width,
            fullHeight: full.height,
            viewWidth: innerWidth,
            viewHeight: innerHeight,
            scrollX,
            scrollY,
            challenge: kind === 0 || kind === 1 || kind === 4,
            frame: isFrame,
            own: kind >= 4,
            inside: isCaptchaFrame(),
            drawn: isFrame || (picturesLoaded(targetEl) && !watchArriving(targetEl) && !watchLoading(targetEl)),
            arriving: watchArriving(targetEl),
            pictures: isFrame ? null : picturesShown(targetEl),
            frameId: fInfo ? fInfo.id : null,
          }),
        };
      }
    }
    return null;
  }

  function challengeRect(stay) {
    const entry = challengeRectEntry(stay);
    return entry ? entry.info : null;
  }

  function challengeDrawn(any, forceRoot) {
    const url = document.documentURI || location.href || "";
    if (!forceRoot && (!(any ? nameOfUrl(url) : isChallengeUrl(url)) || window.parent === window)) return null;
    const body = document.body;
    if (document.readyState !== "complete" || !body || watchArriving(document.documentElement) || watchLoading(body)) {
      return { drawn: false };
    }
    const images = [...(document.images || [])].filter(image => checkVisibleStrict(image));
    if (!backgroundsLoaded(body)) return { drawn: false };
    if (findPictures("canvas", document).some(isBlankCanvas)) return { drawn: false };
    if (images.length) {
      return { drawn: images.every(image => image.complete && image.naturalWidth > 0) };
    }
    const content =
      body.querySelector("canvas, button, [role='button'], input, table") ||
      (body.textContent || "").trim() ||
      [body, ...body.querySelectorAll("*")].some(element => shadowRootOf(element));
    return { drawn: !!content };
  }

  const INSTRUCTION_WORDS =
    /\b(?:select|click|tap|pick|choose|drag|slide|move|type|enter|rotate|turn|fit|match|identify|find|solve|complete|press|hold|draw|connect|count|listen)\b/i;
  const NOT_INSTRUCTION =
    /^(?:powered by|privacy|terms|help|feedback|report|reload|refresh|verify|skip|next|submit|confirm|ok|done|apply|select language|english)\b|©/i;
  const INSTRUCTION_MAX = 300;
  const INSTRUCTION_SHARE = 0.45;

  function challengePicturesOf(root) {
    const pictures = [];
    const bigEnough = (tag, r) =>
      (r.width >= WATCH_PICTURE_SIDE && r.height >= WATCH_PICTURE_SIDE) ||
      ((tag === "img" || tag === "canvas") && r.width >= 60 && r.height >= OWN_PICTURE_MIN.height);
    for (const element of [root, ...root.querySelectorAll("*")]) {
      if (pictures.length > WATCH_MAX_EXTENT_ELEMENTS) break;
      const tag = element.localName;
      const rect = element.getBoundingClientRect();
      if (!bigEnough(tag, rect)) continue;
      const bg = getComputedStyle(element) ? getComputedStyle(element).backgroundImage || "" : "";
      const picture =
        tag === "img" ||
        tag === "canvas" ||
        tag === "video" ||
        tag === "svg" ||
        isBackgroundPictureBox(element, rect, bg);
      const icon =
        rect.width < WATCH_ICON_SIDE &&
        rect.height < WATCH_ICON_SIDE &&
        element.closest("button, [role=button], a[href]");
      if (
        !picture ||
        icon ||
        isLoader(element) ||
        OVERLAY_NAMES.test(elementNamesOf(element)) ||
        !checkVisibleStrict(element)
      ) {
        continue;
      }
      const seen = watchVisibleRect(element, rect, { viewport: false });
      if (seen && bigEnough(tag, seen)) {
        pictures.push({ element, rect: seen });
      }
    }
    return pictures;
  }

  function challengeInstructionText(element) {
    const lines = String(element.innerText ?? element.textContent ?? "")
      .split(/\n+/)
      .map(line => cleanText(line))
      .filter(line => /[\p{L}\p{N}]/u.test(line));
    let text = "";
    for (const line of lines) {
      if (!text) {
        text = line;
      } else if (/^[A-Z\u00C0-\u00DE]/.test(line) && !/[.!?:]$/.test(text)) {
        text += `. ${line}`;
      } else {
        text += ` ${line}`;
      }
    }
    return text.slice(0, INSTRUCTION_MAX);
  }

  function challengeInstructionOf(root, pictures) {
    const texts = [];
    for (const element of root.querySelectorAll("*")) {
      if (element.closest("button, a, select, option, script, style, noscript") || !checkVisibleStrict(element)) {
        continue;
      }
      const own = cleanText(
        [...(element.childNodes || [])]
          .filter(node => node.nodeType === 3)
          .map(node => node.data)
          .join(" ")
      );
      if (own.length >= 3 && !NOT_INSTRUCTION.test(own)) {
        texts.push({ element, own });
      }
    }
    const kindOf = ({ element, own }) => promptKind(own) || promptKind(element.textContent);
    let found =
      texts.find(text => kindOf(text) && kindOf(text) !== "checkbox") ||
      texts.find(({ own }) => INSTRUCTION_WORDS.test(own));
    if (!found) {
      for (const field of root.querySelectorAll("input[placeholder], textarea[placeholder], input[aria-label]")) {
        const label = field.getAttribute("placeholder") || field.getAttribute("aria-label") || "";
        if (INSTRUCTION_WORDS.test(label) && checkVisibleStrict(field)) {
          return { element: null, text: cleanText(label).slice(0, INSTRUCTION_MAX) };
        }
      }
    }
    if (!found) {
      found = texts.find(({ element }) => !promptKind(element.textContent));
    }
    if (!found) return null;
    const rootHeight = extentOf(root).height || innerHeight;
    const held = element => pictures.filter(picture => element.contains(picture)).length;
    const biggest =
      pictures.length > 1
        ? pictures
            .map(picture => {
              const { width, height } = picture.getBoundingClientRect();
              return { picture, size: width * height };
            })
            .sort((a, b) => b.size - a.size)[0]?.picture || null
        : null;
    let block = found.element;
    for (let node = block.parentElement; node && node !== root && root.contains(node); node = node.parentElement) {
      const { height } = node.getBoundingClientRect();
      if (
        cleanText(node.textContent).length > INSTRUCTION_MAX ||
        height > rootHeight * INSTRUCTION_SHARE ||
        held(node) > 2 ||
        (biggest && node.contains(biggest)) ||
        node.querySelector("[role=slider], input:not([type=hidden]), textarea")
      ) {
        break;
      }
      block = node;
    }
    return { element: block, text: challengeInstructionText(block) };
  }

  function challengeTaskAreaOf(root, instruction) {
    const whole = extentOf(root);
    let best = null;
    for (const element of root.querySelectorAll("*")) {
      if (
        element.contains(instruction) ||
        instruction.contains(element) ||
        element.closest("button, a, form > input")
      ) {
        continue;
      }
      const rect = element.getBoundingClientRect();
      const size = rect.width * rect.height;
      if (
        rect.width < WATCH_TASK_SIDE ||
        rect.height < WATCH_TASK_SIDE ||
        size > whole.width * whole.height * WATCH_MOSTLY_VIEW ||
        size <= (best ? best.size : 0) ||
        !checkVisibleStrict(element)
      ) {
        continue;
      }
      best = { element, rect, size };
    }
    return best && { element: best.element, rect: best.rect };
  }

  function challengeBoardOf(root, elements, instruction) {
    const box = members => {
      if (members.length < 2) return null;
      let common = members[0].parentElement;
      while (common && !members.every(element => common.contains(element))) {
        common = common.parentElement;
      }
      if (
        !common ||
        !(common === root || root.contains(common)) ||
        (instruction && common.contains(instruction)) ||
        !checkVisibleStrict(common)
      ) {
        return null;
      }
      const whole = common.getBoundingClientRect();
      if (whole.width > WATCH_BOX_MAX_WIDTH || whole.height > WATCH_BOX_MAX_HEIGHT) return null;
      const rect = watchVisibleRect(common, whole, { viewport: false });
      return rect && { element: common, rect };
    };
    const found = box(elements);
    if (found) return found;
    const sizes = elements.map(element => {
      const { width, height } = element.getBoundingClientRect();
      return { element, size: width * height };
    });
    const near = (a, b) => Math.abs(a - b) <= Math.max(a, b) / 4;
    let alike = [];
    for (const { size } of sizes) {
      const group = sizes.filter(other => near(other.size, size));
      if (group.length > alike.length) alike = group;
    }
    return alike.length < elements.length ? box(alike.map(({ element }) => element)) : null;
  }

  function challengeOnBoard(root, area, instruction) {
    const board = challengeBoardOf(
      root,
      area.map(({ element }) => element),
      instruction
    );
    if (board) {
      area.splice(0, area.length, board);
    }
  }

  function challengeParts(forceRoot) {
    let root = null;
    if (lastChallengeTarget && lastChallengeTarget.isConnected) {
      root = lastChallengeTarget;
    } else if (forceRoot || isCaptchaFrame()) {
      root = document.body;
    }
    if (!root) return null;
    const pictures = challengePicturesOf(root);
    const instruction = challengeInstructionOf(
      root,
      pictures.map(({ element }) => element)
    );
    const inInstruction = element => !!(instruction && instruction.element && instruction.element.contains(element));
    const wrapsInstruction = element => !!(instruction && instruction.element && element.contains(instruction.element));
    const area = pictures.filter(({ element }) => !inInstruction(element));
    if (!area.length && instruction && instruction.element) {
      const fallback = challengeTaskAreaOf(root, instruction.element);
      if (fallback) area.push(fallback);
    }
    if (!area.length) return null;
    challengeOnBoard(root, area, instruction ? instruction.element : null);
    const picturesOnly = new Set(area.map(({ element }) => element));
    for (const control of root.querySelectorAll(
      "[role=slider], [class*=slider], [class*=slide], [class*=track], [class*=handle], [class*=knob], [class*=thumb], [class*=geetest_btn], [class*=rotate]"
    )) {
      const rect = control.getBoundingClientRect();
      if (
        !inInstruction(control) &&
        !wrapsInstruction(control) &&
        rect.width >= WATCH_MIN_SIDE &&
        rect.height >= WATCH_MIN_SIDE &&
        rect.width <= WATCH_BOX_MAX_WIDTH &&
        checkVisibleStrict(control)
      ) {
        area.push({ element: control, rect });
      }
    }
    for (const btn of root.querySelectorAll("button, [role=button]")) {
      const lbl = `${btn.getAttribute("aria-label") || ""} ${btn.getAttribute("title") || ""} ${btn.textContent || ""}`;
      if (!/\b(?:rotate|turn)\b/i.test(lbl)) continue;
      const rect = btn.getBoundingClientRect();
      if (
        !inInstruction(btn) &&
        !wrapsInstruction(btn) &&
        rect.width >= WATCH_MIN_SIDE &&
        rect.height >= WATCH_MIN_SIDE &&
        rect.width <= WATCH_BOX_MAX_WIDTH &&
        rect.height <= 120 &&
        checkVisibleStrict(btn)
      ) {
        area.push({ element: btn, rect });
      }
    }
    const view = { left: 0, top: 0, right: innerWidth, bottom: innerHeight };
    let bounds = view;
    if (root !== document.body) {
      const drawn = extentOf(root);
      bounds = {
        left: Math.max(view.left, drawn.left),
        top: Math.max(view.top, drawn.top),
        right: Math.min(view.right, drawn.right),
        bottom: Math.min(view.bottom, drawn.bottom),
      };
    }
    const union = rects => {
      const left = Math.max(bounds.left, Math.min(...rects.map(r => r.left)));
      const top = Math.max(bounds.top, Math.min(...rects.map(r => r.top)));
      const right = Math.min(bounds.right, Math.max(...rects.map(r => r.left + r.width)));
      const bottom = Math.min(bounds.bottom, Math.max(...rects.map(r => r.top + r.height)));
      return right > left && bottom > top ? { left, top, width: right - left, height: bottom - top } : null;
    };
    let areaRect = union(area.map(({ rect }) => rect));
    if (!areaRect) return null;
    const told = instruction && instruction.element ? instruction.element.getBoundingClientRect() : null;
    if (
      told &&
      told.right > areaRect.left &&
      told.left < areaRect.left + areaRect.width &&
      told.bottom > areaRect.top &&
      told.top < areaRect.top + areaRect.height
    ) {
      const right = areaRect.left + areaRect.width;
      const bottom = areaRect.top + areaRect.height;
      const cuts = [
        Object.assign({}, areaRect, { height: Math.max(0, told.top - areaRect.top) }),
        Object.assign({}, areaRect, {
          top: Math.min(bottom, told.bottom),
          height: Math.max(0, bottom - Math.min(bottom, told.bottom)),
        }),
        Object.assign({}, areaRect, { width: Math.max(0, told.left - areaRect.left) }),
        Object.assign({}, areaRect, {
          left: Math.min(right, told.right),
          width: Math.max(0, right - Math.min(right, told.right)),
        }),
      ];
      const picturesIn = cut =>
        area.reduce((sum, { element, rect }) => {
          if (!picturesOnly.has(element)) return sum;
          const wide = Math.min(cut.left + cut.width, rect.left + rect.width) - Math.max(cut.left, rect.left);
          const tall = Math.min(cut.top + cut.height, rect.top + rect.height) - Math.max(cut.top, rect.top);
          return sum + Math.max(0, wide) * Math.max(0, tall);
        }, 0);
      const kept = cuts
        .filter(({ width, height }) => width >= WATCH_MIN_SIDE && height >= WATCH_MIN_SIDE)
        .sort((a, b) => picturesIn(b) - picturesIn(a))[0];
      if (kept && picturesIn(kept) > 0) {
        areaRect = kept;
      }
    }
    const pad = (rect, keepOut) => {
      let room =
        rect &&
        union([
          {
            left: rect.left - WATCH_PART_ROOM,
            top: rect.top - WATCH_PART_ROOM,
            width: rect.width + 2 * WATCH_PART_ROOM,
            height: rect.height + 2 * WATCH_PART_ROOM,
          },
        ]);
      if (room && keepOut) {
        let left = room.left;
        let top = room.top;
        let right = left + room.width;
        let bottom = top + room.height;
        const overlaps = () => keepOut.right > left && keepOut.left < right && keepOut.bottom > top && keepOut.top < bottom;
        if (overlaps() && keepOut.bottom <= rect.top + 1) top = Math.max(top, keepOut.bottom);
        if (overlaps() && keepOut.top >= rect.top + rect.height - 1) bottom = Math.min(bottom, keepOut.top);
        if (overlaps() && keepOut.right <= rect.left + 1) left = Math.max(left, keepOut.right);
        if (overlaps() && keepOut.left >= rect.left + rect.width - 1) right = Math.min(right, keepOut.left);
        room = { left, top, width: right - left, height: bottom - top };
      }
      return room;
    };
    let said = null;
    if (instruction && instruction.text) {
      const element = instruction.element;
      said = {
        text: instruction.text,
        rect: element ? pad(union([element.getBoundingClientRect()]), null) : null,
        pictures: element ? pictures.filter(picture => element.contains(picture.element)).length : 0,
      };
    }
    return {
      area: pad(areaRect, told),
      loading: watchLoading(root),
      // Anchor `still` on the post-board `area` rects (rather than raw individual rotating `<svg>` icons)
      // so animated/rotating SVG choice grids (e.g. GeeTest SVG) settle immediately.
      still: area
        .map(({ rect }) => [rect.left, rect.top, rect.width, rect.height].map(Math.round).join())
        .join("|"),
      instruction: said,
      viewWidth: innerWidth,
      viewHeight: innerHeight,
      scrollX,
      scrollY,
    };
  }

  function mapRectFromFrameClamped(box, rect) {
    if (!box || !rect) return null;
    const rx = rect.left !== undefined ? rect.left : rect.x;
    const ry = rect.top !== undefined ? rect.top : rect.y;
    const mappedLeft = box.left + rx * box.scaleX;
    const mappedTop = box.top + ry * box.scaleY;
    const mappedRight = mappedLeft + rect.width * box.scaleX;
    const mappedBottom = mappedTop + rect.height * box.scaleY;
    const left = Math.max(0, box.left, mappedLeft);
    const top = Math.max(0, box.top, mappedTop);
    const right = Math.min(innerWidth, box.right, mappedRight);
    const bottom = Math.min(innerHeight, box.bottom, mappedBottom);
    if (!(right > left && bottom > top)) return null;
    return { left, top, width: right - left, height: bottom - top };
  }

  function mapPartsFromFrame(box, parts) {
    if (!box || !parts || !parts.area) return null;
    const mappedArea = mapRectFromFrameClamped(box, parts.area);
    if (!mappedArea) return null;
    let mappedInstruction = null;
    if (parts.instruction && parts.instruction.text) {
      mappedInstruction = {
        text: parts.instruction.text,
        pictures: parts.instruction.pictures || 0,
        rect: parts.instruction.rect ? mapRectFromFrameClamped(box, parts.instruction.rect) : null,
      };
    }
    return {
      area: mappedArea,
      loading: !!parts.loading,
      still: parts.still || "",
      instruction: mappedInstruction,
    };
  }

  // Which frames the checkbox was already clicked in, for the shot being made ready now (`round`): the spinner after a
  // click is not clicked again, nor is what the frame shows after it.
  let openedRound = null;
  let openedHere = false;
  let openedFrames = new WeakSet();

  async function captchaOpen(round, skip) {
    if (openedRound !== round) {
      openedRound = round;
      openedHere = false;
      openedFrames = new WeakSet();
    }
    const answer = skip || openedHere ? null : openChallenge(false);
    const here = !!(answer && answer.opened);
    openedHere = openedHere || here;
    const opened = here ? [answer.name] : [];
    await Promise.all(
      allFrames().map(async frame => {
        const res = await evalInFrame(frame, { op: "captcha_open", round, skip: openedFrames.has(frame) });
        const data = res && res.kind === "agent_result" ? res.data : null;
        if (!data) return;
        if (data.here) openedFrames.add(frame);
        opened.push(...data.opened);
      })
    );
    return { here, opened };
  }

  async function captchaLiveState() {
    let best = captchaState();
    // Only a look: the click is captchaOpen's.
    const peek = openChallenge(true);
    let passed = !!(peek && peek.passed) || best.state === "solved";
    let failed = !!(peek && peek.done) || best.state === "failed";
    let expired = !!(peek && peek.expired) || /expired/i.test(best.how || "");
    let checkbox = !!(peek && peek.checkbox);
    let ticked = !!(peek && peek.ticked);
    let solvedReading =
      best.state === "solved"
        ? { state: "solved", name: best.name || null, how: best.how || null }
        : null;
    const inCaptchaFrame = isCaptchaFrame();
    const visibleFrames = inCaptchaFrame
      ? allFrames()
      : allFrames().filter(frame => watchIsShown(frame));
    const childResults = await Promise.all(
      visibleFrames.map(async frame => {
        const res = await evalInFrame(frame, { op: "captcha_live_state" });
        return res && res.kind === "agent_result" ? res.data : null;
      })
    );
    for (const sub of childResults) {
      if (!sub) continue;
      if (sub.state === "solved" || sub.passed) {
        if (!solvedReading) {
          solvedReading = {
            state: "solved",
            name: sub.name || best.name || null,
            how: sub.how || (sub.name ? `${sub.name}'s checkbox is ticked` : "its checkbox is ticked"),
          };
        }
      }
      if (sub.expired && best.state === "open") {
        // An open challenge iframe reporting expiration overrides generic "challenge is open".
        best = {
          state: "failed",
          name: sub.name || best.name || null,
          how: sub.how || `${sub.name || best.name || "The page"} says the challenge expired`,
        };
      } else if (sub.state && sub.state !== best.state && strongerState(best.state, sub.state) === sub.state) {
        best = { state: sub.state, name: sub.name || null, how: sub.how || null };
      }
      passed = passed || !!sub.passed || best.state === "solved";
      failed = failed || !!sub.failed || best.state === "failed";
      expired = expired || !!sub.expired || /expired/i.test(sub.how || "");
      checkbox = checkbox || !!sub.checkbox;
      ticked = ticked || !!sub.ticked;
    }
    // If the page's token field or a visible checkbox already confirmed the CAPTCHA passed and no active challenge
    // popup or failure/expiry is shown, a stale or secondary `unchecked` / `shown` frame must not clobber `solved`.
    if (solvedReading && !failed && !expired && best.state !== "open" && best.state !== "solved") {
      best = solvedReading;
      passed = true;
      checkbox = false;
    }
    return {
      state: best.state || "none",
      name: best.name || null,
      how: best.how || null,
      passed,
      failed,
      expired,
      checkbox,
      ticked,
    };
  }

  function captchaFrameInner(wantParts) {
    const d = challengeDrawn(true, true);
    return {
      drawn: !!(d && d.drawn),
      pictures: document.body ? picturesShown(document.body) : 0,
      parts: wantParts ? challengeParts(true) : null,
    };
  }

  // The frame that a challenge was last found inside of, by its own document: what is left to look at once a click there
  // has replaced the challenge with one that no frame can name.
  let lastAnsweringFrame = null;

  function lastAnsweringRect(answers) {
    const frame = lastAnsweringFrame;
    if (!frame || !frame.isConnected) return null;
    const answer = answers.find(item => item && item.frame === frame);
    const box = frameBox(frame);
    const whole = { left: 0, top: 0, width: box.width / box.scaleX, height: box.height / box.scaleY };
    return mapRectFromFrameClamped(box, (answer && answer.lastFrame) || whole);
  }

  async function captchaInspect(stay, wantParts) {
    const candidates = [];
    const answeredBy = new Map();
    const localEntry = challengeRectEntry(!!stay);
    if (localEntry) {
      const info = localEntry.info;
      if (localEntry.frameEl) {
        const sub = await evalInFrame(localEntry.frameEl, {
          op: "captcha_frame_inner",
          want_parts: !!wantParts,
        });
        const inner = sub && sub.kind === "agent_result" ? sub.data : null;
        const box = frameBox(localEntry.frameEl);
        candidates.push({
          left: info.left,
          top: info.top,
          width: info.width,
          height: info.height,
          fullWidth: info.fullWidth,
          fullHeight: info.fullHeight,
          challenge: !!info.challenge,
          frame: true,
          own: false,
          inside: !!info.inside,
          drawn: !info.arriving && !!(inner && inner.drawn),
          arriving: !!info.arriving,
          pictures: inner && typeof inner.pictures === "number" ? inner.pictures : 0,
          frameKey: info.frameId || "local-frame",
          parts: inner && inner.parts ? mapPartsFromFrame(box, inner.parts) : null,
        });
      } else {
        const rawParts = wantParts ? challengeParts() : null;
        candidates.push({
          left: info.left,
          top: info.top,
          width: info.width,
          height: info.height,
          fullWidth: info.fullWidth,
          fullHeight: info.fullHeight,
          challenge: !!info.challenge,
          frame: false,
          own: !!info.own,
          inside: !!info.inside,
          drawn: !!info.drawn,
          arriving: !!info.arriving,
          pictures: typeof info.pictures === "number" ? info.pictures : 0,
          frameKey: "local",
          parts:
            rawParts && rawParts.area
              ? {
                  area: rawParts.area,
                  loading: !!rawParts.loading,
                  still: rawParts.still || "",
                  instruction: rawParts.instruction || null,
                }
              : null,
        });
      }
    }

    const otherFrames = allFrames().filter(
      frame => frame !== (localEntry && localEntry.frameEl) && !nameOfUrl(frameSrcOf(frame))
    );
    const ask = async (frame, stays) => {
      const res = await evalInFrame(frame, { op: "captcha_inspect", stay: stays, want_parts: !!wantParts });
      const data = res && res.kind === "agent_result" ? res.data : null;
      return (
        data && { frame, candidate: data.found ? data.candidate : null, lastFrame: data.lastFrame, unseen: !!data.unseen }
      );
    };
    // Only what has a challenge out of sight scrolls to answer: each that did would move the page under those before it.
    const childAnswers = await Promise.all(
      otherFrames.map(async frame => {
        const answer = await ask(frame, true);
        return !stay && answer && !answer.candidate && answer.unseen ? ask(frame, false) : answer;
      })
    );
    let unseen = !localEntry && challengeUnseen;
    const candidateOf = item => {
      const box = frameBox(item.frame);
      const mapped = mapRectFromFrameClamped(box, item.candidate);
      const inSight = !!mapped && mapped.width >= WATCH_MIN_SIDE && mapped.height >= WATCH_MIN_SIDE;
      if (!inSight && stay) {
        unseen = true;
        return null;
      }
      const c = item.candidate;
      return {
        inSight,
        left: inSight ? mapped.left : 0,
        top: inSight ? mapped.top : 0,
        width: inSight ? mapped.width : 0,
        height: inSight ? mapped.height : 0,
        fullWidth: (c.fullWidth || c.width) * box.scaleX,
        fullHeight: (c.fullHeight || c.height) * box.scaleY,
        challenge: !!c.challenge,
        frame: !!c.frame,
        own: !!c.own,
        inside: !!c.inside,
        drawn: !watchArriving(item.frame) && !!c.drawn,
        arriving: watchArriving(item.frame) || !!c.arriving,
        pictures: typeof c.pictures === "number" ? c.pictures : 0,
        frameKey: c.frameKey || "child",
        parts: c.parts ? mapPartsFromFrame(box, c.parts) : null,
      };
    };
    for (const item of childAnswers) {
      if (!item) continue;
      if (item.unseen) unseen = true;
      const candidate = item.candidate ? candidateOf(item) : null;
      if (!candidate) continue;
      candidates.push(candidate);
      answeredBy.set(candidate, item.frame);
    }

    const rankOf = c => {
      let place = 2;
      if (c.challenge) place = 0;
      else if (c.frame) place = 1;
      else if (c.own) place = 3;
      return (c.inside ? 4 : 0) + place;
    };
    const sizeOf = c => (c.fullWidth || c.width) * (c.fullHeight || c.height);
    candidates.sort((a, b) => rankOf(a) - rankOf(b) || sizeOf(b) - sizeOf(a));
    let winner = candidates[0] || null;
    // The page scrolls to the one that is looked at, and says where that is now.
    while (!stay && winner && answeredBy.has(winner)) {
      const frame = answeredBy.get(winner);
      try {
        frame.scrollIntoView({ block: "center", inline: "nearest", behavior: "instant" });
      } catch (_) {}
      const answer = await ask(frame, false);
      const candidate = answer && answer.candidate ? candidateOf(answer) : null;
      if (candidate && candidate.inSight) {
        winner = candidate;
        answeredBy.set(candidate, frame);
        break;
      }
      candidates.shift();
      winner = candidates[0] || null;
    }
    const answering = answeredBy.get(winner) || null;
    // The top page remembers the frame through answers of its own. In any other, those make the frame itself the one.
    if (answering || (winner && window.parent !== window)) lastAnsweringFrame = answering;
    return {
      found: !!winner,
      viewWidth: innerWidth,
      viewHeight: innerHeight,
      devicePixelRatio: window.devicePixelRatio,
      candidate: winner,
      unseen: !winner && unseen,
      inSubFrame: !!answering,
      lastFrame: lastAnsweringRect(childAnswers),
    };
  }

  // Tells its followers that the page has changed.
  //
  // NB: An observer of the whole page makes a record of each change and has us look at it, which cost busy pages a fifth
  //     of their speed. So one observer serves all followers, and it is on only while the page rests. Its first record
  //     turns it off, and from then on a timer has the followers look at the page until it rests again.
  const PAGE_FIRST_LOOK_MS = 300;
  const PAGE_NEXT_LOOK_MS = 500;
  const PAGE_RESTS_AFTER_LOOKS = 3;
  const pageFollowers = new Set();
  let pageObserver = null;
  let pageLookTimer = 0;
  let pageLookHandle = 0;
  let pageLooksAtRest = 0;
  let pageElementCount = 0;

  // `look(added)`: `added` is whether elements or text came or went, as opposed to something having been shown.
  function followPage(look) {
    pageFollowers.add(look);
    if (!pageObserver && typeof MutationObserver === "function") {
      pageObserver = new MutationObserver(records => {
        pageObserver.disconnect();
        pageLooksAtRest = 0;
        lookAtPageIn(PAGE_FIRST_LOOK_MS, records.some(record => record.type === "childList"));
      });
      observePage();
    }
  }

  function unfollowPage(look) {
    pageFollowers.delete(look);
    if (pageFollowers.size || !pageObserver) return;
    pageObserver.disconnect();
    pageObserver = null;
    if (pageLookTimer) {
      clearTimeout(pageLookTimer);
      pageLookTimer = 0;
    }
    if (pageLookHandle) {
      if (typeof cancelIdleCallback === "function") cancelIdleCallback(pageLookHandle);
      pageLookHandle = 0;
    }
  }

  function observePage() {
    pageElementCount = document.getElementsByTagName("*").length;
    pageObserver.observe(document, {
      childList: true,
      subtree: true,
      attributes: true,
      attributeFilter: WATCH_SHOWN_BY,
    });
  }

  // Between the page's frames, so that a look never holds up scrolling, typing or an animation.
  function lookAtPageIn(delay, added) {
    if (pageLookTimer) {
      clearTimeout(pageLookTimer);
      pageLookTimer = 0;
    }
    if (pageLookHandle) {
      if (typeof cancelIdleCallback === "function") cancelIdleCallback(pageLookHandle);
      pageLookHandle = 0;
    }
    pageLookTimer = setTimeout(() => {
      pageLookTimer = 0;
      if (typeof requestIdleCallback === "function") {
        pageLookHandle = requestIdleCallback(
          () => {
            pageLookHandle = 0;
            lookAtPage(added);
          },
          { timeout: PAGE_NEXT_LOOK_MS }
        );
      } else {
        lookAtPage(added);
      }
    }, delay);
  }

  function lookAtPage(added) {
    const count = document.getElementsByTagName("*").length;
    if (count !== pageElementCount) added = true;
    pageLooksAtRest = count === pageElementCount ? pageLooksAtRest + 1 : 0;
    pageElementCount = count;
    // Before the followers look, so that nothing changes unseen between the two.
    if (pageLooksAtRest >= PAGE_RESTS_AFTER_LOOKS) {
      observePage();
      // The count misses elements that took the place of as many others, so the last look is always a thorough one.
      added = true;
    } else {
      lookAtPageIn(PAGE_NEXT_LOOK_MS, false);
    }
    for (const look of pageFollowers) {
      try {
        look(added);
      } catch (_) {}
    }
  }

  // Live CAPTCHA watch lifecycle (`ZendiaCaptchaWatchChild`, lines 2176-2397)
  const WATCH_RESHOW_DELAY_MS = 1000;
  // A scan reads all text of the page. Where that is slow, it may take this share of the time, up to this pause.
  const WATCH_SCAN_SHARE = 0.02;
  const WATCH_SCAN_MAX_PAUSE_MS = 5000;
  const WATCH_LATE_LOOKS_MS = [1500, 4000];
  const WATCH_STATE_POLL_MS = 1500;
  const WATCH_SHOWN_BY = ["style", "class", "hidden", "open", "aria-hidden", "aria-checked", "data-state"];
  const WATCH_NOTHING = JSON.stringify([[], { state: "none" }]);

  const WATCH_FRAME_OR_LOADER_TAGS = new Set(["iframe", "frame", "script"]);

  let watchStarted = false;
  let watchReshowTimer = 0;
  let watchScanAfter = 0;
  let watchLoadersSeen = new WeakSet();
  let watchLateTimers = [];
  let watchStateTimer = 0;
  let watchSent = WATCH_NOTHING;
  let watchLastState = "";
  let watchHasDormantCaptcha = false;

  function watchFollowState(found) {
    if (!found) {
      if (watchStateTimer) {
        clearInterval(watchStateTimer);
        watchStateTimer = 0;
      }
      return;
    }
    if (watchStateTimer) return;
    watchStateTimer = setInterval(() => {
      if (JSON.stringify(captchaState()) !== watchLastState) {
        watchScan(false);
      }
    }, WATCH_STATE_POLL_MS);
  }

  function watchScan(force, prefetchedWidgets) {
    if (!document) return;
    const memo = {
      frames: null,
      widgetsAll: prefetchedWidgets || null,
      widgetsTop: null,
      own: null,
      hasDormantOwn: false,
    };
    activeWatchScanMemo = memo;
    const begin = performance.now();
    let detections;
    let state;
    try {
      detections = scanPage();
      state = captchaState();
    } finally {
      activeWatchScanMemo = null;
    }
    const end = performance.now();
    watchScanAfter =
      end + Math.min(Math.max((end - begin) / WATCH_SCAN_SHARE, WATCH_RESHOW_DELAY_MS), WATCH_SCAN_MAX_PAUSE_MS);
    const found = detections.length > 0 || state.state !== "none" || !!state.audio;
    const hasWidgets = !!(memo.widgetsAll && memo.widgetsAll.length > 0);
    watchHasDormantCaptcha = found || isCaptchaFrame() || hasWidgets || memo.hasDormantOwn;
    const sent = JSON.stringify([detections, state]);
    if (force ? found : sent !== watchSent) {
      const info = docInfo();
      postEvent({
        kind: "captcha_watch_report",
        frame_id: info.frameId,
        top: !!info.top,
        url: info.url || String(document.documentURI || location.href || ""),
        detections,
        state,
      });
    }
    watchSent = sent;
    watchLastState = JSON.stringify(state);
    watchFollowState(found || isCaptchaFrame());
  }

  function watchStop() {
    unfollowPage(watchLook);
    watchStarted = false;
    clearTimeout(watchReshowTimer);
    watchReshowTimer = 0;
    for (const timer of watchLateTimers) clearTimeout(timer);
    watchLateTimers = [];
    clearInterval(watchStateTimer);
    watchStateTimer = 0;
  }

  // Whether the page has frames, scripts, captcha widgets or token fields that were not there the last time.
  // Returns the queried WIDGETS list when new loaders were found so watchScan() reuses it without re-querying.
  function watchNewLoaders() {
    let found = false;
    const note = element => {
      if (watchLoadersSeen.has(element)) return;
      watchLoadersSeen.add(element);
      found = true;
    };
    for (const name of WATCH_FRAME_OR_LOADER_TAGS) {
      for (const element of document.getElementsByTagName(name)) note(element);
    }
    const widgets = [...document.querySelectorAll(WIDGETS)];
    for (const element of widgets) note(element);
    for (const field of document.querySelectorAll("input[name], textarea[name]")) {
      if (isTokenField(field.name)) note(field);
    }
    return found ? widgets : null;
  }

  function watchLook(added) {
    const newWidgets = watchNewLoaders();
    if (newWidgets) {
      initChildFrames(false);
      watchScan(false, newWidgets);
      return;
    }
    if ((!added && !watchHasDormantCaptcha) || watchReshowTimer) return;
    watchReshowTimer = setTimeout(
      () => {
        watchReshowTimer = 0;
        requestIdleCallback(() => watchStarted && watchScan(false), { timeout: PAGE_NEXT_LOOK_MS });
      },
      Math.max(0, watchScanAfter - performance.now())
    );
  }

  function watchStart(forceScan) {
    if (forceScan) watchScan(true);
    if (watchStarted || typeof MutationObserver !== "function" || !document.documentElement) return;
    watchStarted = true;
    watchNewLoaders();
    followPage(watchLook);
    watchLateTimers = WATCH_LATE_LOOKS_MS.map(delay =>
      setTimeout(() => {
        initChildFrames(false);
        watchScan(false);
      }, delay)
    );
  }

  window.addEventListener("pageshow", () => {
    watchStart(true);
    initChildFrames(false);
  });
  // A page's window.print() runs the printing steps, which fire beforeprint: Zendia's print dialog answers it. The
  // print dialog's own copy of a page never asks.
  window.addEventListener("beforeprint", event => {
    // NB: pdf.js dispatches a beforeprint of its own (untrusted) from its Print button, which never reaches the
    //     native print here: Zendia's dialog prints the PDF from it too.
    if (document.querySelector('meta[name="zendia-print"]')) return;
    if (!event.isTrusted && !isPdfViewer()) return;
    postEvent({ kind: "print_requested" });
  });
  window.addEventListener("pagehide", () => {
    watchStop();
    watchSent = WATCH_NOTHING;
    watchLastState = "";
    watchHasDormantCaptcha = false;
    const info = docInfo();
    postEvent({ kind: "captcha_watch_gone", frame_id: info.frameId });
  });

  function drawnChallenges() {
    const now = Date.now();
    const domCount = document.getElementsByTagName("*").length;
    if (
      drawnChallengesCache.at &&
      now - drawnChallengesCache.at < DRAWN_CACHE_MS &&
      drawnChallengesCache.count === domCount &&
      drawnChallengesCache.boxes.every(box => box && box.isConnected)
    ) {
      return drawnChallengesCache.boxes;
    }
    let boxes = [];
    try {
      boxes = ownChallenges().map(item => item.box);
    } catch (_) {}
    drawnChallengesCache = { at: now, count: domCount, boxes };
    return boxes;
  }

  function widenOwnBox(box) {
    const base = box.getBoundingClientRect();
    let best = box;
    for (
      let each = box.parentElement, level = 0;
      each && each !== document.body && each !== document.documentElement && level < OWN_CAPTCHA_WIDEN;
      each = each.parentElement, level++
    ) {
      const rect = each.getBoundingClientRect();
      if (
        rect.height > base.height * 2 + 120 ||
        rect.width * rect.height > Math.max(base.width * base.height * 12, 160000) ||
        [...each.querySelectorAll(OTHER_FIELDS)].some(field => !box.contains(field))
      ) {
        break;
      }
      best = each;
      if (each.localName === "form") break;
    }
    return best;
  }

  function ownCaptchas() {
    const named = [];
    try {
      for (const element of document.querySelectorAll("img, canvas, input:not([type=hidden]), textarea")) {
        const attrs = ["src", "alt", "id", "class", "name", "placeholder", "aria-label", "title"]
          .map(n => (element.getAttribute(n) || "").replace(/^data:.*/is, ""))
          .join(" ");
        if (!namesOwnCaptcha(attrs)) continue;
        const rect = element.getBoundingClientRect();
        const field = element.localName === "input" || element.localName === "textarea";
        if (field && isSearchField(element)) continue;
        const least = field ? { width: 20, height: 10 } : OWN_PICTURE_MIN;
        if (
          rect.width >= least.width &&
          rect.height >= least.height &&
          rect.bottom > 0 &&
          rect.top < innerHeight &&
          isRendered(element) &&
          !element.closest(WIDGETS) &&
          (field || !element.closest("a[href]"))
        ) {
          named.push(element);
        }
      }
    } catch (_) {}
    const pics = named.filter(e => e.localName !== "input" && e.localName !== "textarea");
    const flds = named.filter(e => !pics.includes(e));
    const boxes = new Set();
    for (const field of flds) {
      let box = field.parentElement;
      for (let level = 0; box && level < OWN_CAPTCHA_LEVELS && !pics.some(p => box.contains(p)); level++) {
        box = box.parentElement;
      }
      boxes.add(box && pics.some(p => box.contains(p)) ? box : field.parentElement || field);
    }
    for (const pic of pics) {
      if (![...boxes].some(b => b.contains(pic))) boxes.add(pic.parentElement || pic);
    }
    const widened = new Set([...boxes].filter(Boolean).map(widenOwnBox));
    for (const box of drawnChallenges()) widened.add(box);
    const list = [...widened];
    return list.filter(box => !list.some(other => other !== box && other.contains(box)));
  }

  // The question of a challenge: its field has a label of its own, and one here would cover the words.
  function isQuestionOfField(element) {
    return element.localName === "label" && !!element.control && isField(element.control) && isRendered(element.control);
  }

  // What only holds the answers of a challenge, and takes the keyboard for them (the tiles of hCaptcha): each has a label.
  function holdsAnswers(element) {
    return (
      element.matches("[role=group], [role=radiogroup], [role=listbox], [role=list], [role=grid]") &&
      [...element.querySelectorAll(CONTROLS)].some(control => isRendered(control))
    );
  }

  // The search of a site about CAPTCHAs names them as an answer field does.
  function isSearchField(field) {
    return (
      field.type === "search" ||
      !!field.closest("[role=search], [role=searchbox]") ||
      ["name", "id", "placeholder", "aria-label", "title"].some(name => /^search\b/i.test(field.getAttribute(name) || ""))
    );
  }

  function inPageCaptcha(element, own) {
    for (let each = element; each; each = composedParent(each)) {
      if (each.matches && each.matches(WIDGETS)) return true;
    }
    return own.some(box => composedContains(box, element));
  }

  function purposeOfElement(element) {
    return purposeOfControl({
      tag: element.localName,
      type: element.getAttribute("type") || "",
      editable: isEditable(element),
      label: textOf(element) + " " + (element.getAttribute("title") || ""),
      name: [element.id, element.getAttribute("class"), element.getAttribute("data-testid")].filter(Boolean).join(" "),
    });
  }

  function isPictureRect(rect) {
    return rect.width >= 150 && rect.height >= 100;
  }

  function visibleElementRect(element) {
    const rect = element.getBoundingClientRect();
    let left = rect.left;
    let top = rect.top;
    let right = rect.right;
    let bottom = rect.bottom;
    for (let each = composedParent(element), level = 0; each && level < 12; each = composedParent(each), level++) {
      const st = getComputedStyle(each);
      if (!st || (st.overflowX === "visible" && st.overflowY === "visible")) continue;
      const box = each.getBoundingClientRect();
      if (st.overflowX !== "visible") {
        left = Math.max(left, box.left);
        right = Math.min(right, box.right);
      }
      if (st.overflowY !== "visible") {
        top = Math.max(top, box.top);
        bottom = Math.min(bottom, box.bottom);
      }
    }
    if (right <= left || bottom <= top) return rect;
    return { left, top, width: right - left, height: bottom - top, right, bottom };
  }

  // What a challenge draws in a canvas is nothing that a page can point at, so it is told by its pixels: which part of the
  // canvas has a picture (hCaptcha's lies under the question too, with nothing drawn there), where the pieces are that
  // can be moved (each with a dark "+ Move" pill above its card), and whether a canvas/image draws a separated M x N
  // choice grid (e.g. hCaptcha 3x3 canvas or GeeTest 3x3 SVG/canvas).
  const PILL = { minWidth: 28, maxWidth: 190, minHeight: 10, maxHeight: 42, darkest: 100, near: 25, light: 150 };
  // A piece is drawn on a pale panel that starts behind the middle of its pill. In pixels, but for the last two: how much
  // lighter the panel has to be than what is around it, and how large a piece is if no panel is found, in pill heights.
  const PANEL = { least: 48, most: 260, above: 8, below: 2, step: 7, guess: 3.2 };
  const PIECES_MAX = 24;
  const pieceMemory = new WeakMap();

  // Stacked sibling `<canvas>` layers sharing the same bounding box (e.g. KonvaJS / hCaptcha multi-layer challenges).
  function stackedCanvasesOf(canvas) {
    const parent = composedParent(canvas);
    if (!parent) return [canvas];
    const base = canvas.getBoundingClientRect();
    const layers = [];
    for (const child of parent.children || []) {
      if (child.localName !== "canvas" || !child.width || !child.height || !isRendered(child)) continue;
      const r = child.getBoundingClientRect();
      if (
        Math.abs(r.left - base.left) <= 6 &&
        Math.abs(r.top - base.top) <= 6 &&
        Math.abs(r.width - base.width) <= 8 &&
        Math.abs(r.height - base.height) <= 8
      ) {
        layers.push(child);
      }
    }
    return layers.length > 1 ? layers : [canvas];
  }

  function canvasPixels(element) {
    const rect = element.getBoundingClientRect();
    const width = Math.round(rect.width);
    const height = Math.round(rect.height);
    if (width < 1 || height < 1 || width * height > 4000000) return null;
    if (element.localName === "canvas" && (!element.width || !element.height)) return null;
    if (element.localName === "img" && (!element.complete || !element.naturalWidth || !element.naturalHeight)) return null;
    try {
      const copy = document.createElement("canvas");
      copy.width = width;
      copy.height = height;
      const context = copy.getContext("2d", { willReadFrequently: true });
      if (element.localName === "canvas") {
        for (const layer of stackedCanvasesOf(element)) {
          context.drawImage(layer, 0, 0, width, height);
        }
      } else {
        context.drawImage(element, 0, 0, width, height);
      }
      return { rect, width, height, data: context.getImageData(0, 0, width, height).data };
    } catch (_) {
      // A picture from elsewhere keeps its pixels to itself.
      return null;
    }
  }

  function drawnPartOf(pixels) {
    const { rect, width, height, data } = pixels;
    let left = width;
    let top = -1;
    let right = -1;
    let bottom = -1;
    for (let y = 0; y < height; y += 2) {
      for (let x = 0; x < width; x += 2) {
        if (data[(y * width + x) * 4 + 3] < 16) continue;
        if (top < 0) top = y;
        bottom = Math.min(height, y + 2);
        left = Math.min(left, x);
        right = Math.max(right, Math.min(width, x + 2));
      }
    }
    if (top < 0) return rect;
    return {
      left: rect.left + left,
      top: rect.top + top,
      right: rect.left + right,
      bottom: rect.top + bottom,
      width: right - left,
      height: bottom - top,
    };
  }

  // Whether a canvas still waits for its picture: it has nothing but one colour, and so has what is inside its edges.
  function isBlankCanvas(canvas) {
    const pixels = canvasPixels(canvas);
    if (!pixels) return false;
    const { width, height, data } = pixels;
    let first = -1;
    for (let y = 2; y < height; y += 4) {
      for (let x = 2; x < width; x += 4) {
        const at = (y * width + x) * 4;
        if (data[at + 3] < 16) continue;
        if (first < 0) first = at;
        else if ([0, 1, 2].some(part => Math.abs(data[at + part] - data[first + part]) > 12)) return false;
      }
    }
    return true;
  }

  // The "+ Move" pills in a canvas: horizontal dark cap/base bars with light text sandwiched inside.
  // Detecting horizontal dark cap bars instead of 4-neighbor flood-fill prevents leaking into touching dark
  // cartoon outlines (below the pill) or dark tray slits between stacked cards, and handles top-clipped pills.
  function pillsIn(pixels) {
    const { width, height, data } = pixels;
    const isDark = (x, y) => {
      const o = (y * width + x) * 4;
      return data[o + 3] > 200 && Math.max(data[o], data[o + 1], data[o + 2]) < PILL.darkest;
    };
    const caps = [];
    for (let y = 0; y < height; y++) {
      let x = 0;
      while (x < width) {
        if (!isDark(x, y)) {
          x++;
          continue;
        }
        const s = x;
        while (x < width && isDark(x, y)) x++;
        const e = x - 1;
        const sw = e - s + 1;
        if (sw >= PILL.minWidth && sw <= PILL.maxWidth) {
          const midO = (y * width + ((s + e) >> 1)) * 4;
          const mr = data[midO];
          const mg = data[midO + 1];
          const mb = data[midO + 2];
          let uniform = 0;
          for (let xx = s + 2; xx <= e - 2; xx++) {
            const o = (y * width + xx) * 4;
            if (Math.abs(data[o] - mr) <= 22 && Math.abs(data[o + 1] - mg) <= 22 && Math.abs(data[o + 2] - mb) <= 22) {
              uniform++;
            }
          }
          if (uniform >= Math.max(1, (sw - 4) * 0.85)) {
            caps.push({ y, s, e, r: mr, g: mg, b: mb });
          }
        }
      }
    }
    const bars = [];
    const used = new Uint8Array(caps.length);
    for (let i = 0; i < caps.length; i++) {
      if (used[i]) continue;
      used[i] = 1;
      const base = caps[i];
      let top = base.y;
      let bottom = base.y;
      let left = base.s;
      let right = base.e;
      let w0 = right - left + 1;
      let c0 = (left + right) * 0.5;
      for (let j = i + 1; j < caps.length; j++) {
        if (used[j]) continue;
        const next = caps[j];
        if (next.y > bottom + 1) {
          if (next.y > bottom + 2) break;
          continue;
        }
        if (next.y === bottom) continue;
        const wj = next.e - next.s + 1;
        const cj = (next.s + next.e) * 0.5;
        if (
          Math.abs(cj - c0) <= 6 &&
          wj >= 0.7 * w0 &&
          wj <= 1.45 * w0 &&
          Math.abs(next.r - base.r) <= PILL.near &&
          Math.abs(next.g - base.g) <= PILL.near &&
          Math.abs(next.b - base.b) <= PILL.near
        ) {
          used[j] = 1;
          bottom = next.y;
          if (next.s < left) left = next.s;
          if (next.e > right) right = next.e;
          if (wj > w0) {
            w0 = wj;
            c0 = cj;
          }
        }
      }
      bars.push({ top, bottom, left, right, r: base.r, g: base.g, b: base.b });
    }

    const candidates = [];
    const barUsed = new Uint8Array(bars.length);
    for (let i = 0; i < bars.length; i++) {
      if (barUsed[i]) continue;
      const b1 = bars[i];
      const w1 = b1.right - b1.left + 1;
      const c1 = (b1.left + b1.right) * 0.5;
      let paired = -1;
      for (let j = i + 1; j < bars.length; j++) {
        if (barUsed[j]) continue;
        const b2 = bars[j];
        const totalH = b2.bottom - b1.top + 1;
        if (totalH > PILL.maxHeight) break;
        const gap = b2.top - b1.bottom - 1;
        if (gap < 2) continue;
        const w2 = b2.right - b2.left + 1;
        const c2 = (b2.left + b2.right) * 0.5;
        if (
          Math.abs(c2 - c1) <= 6 &&
          w2 >= 0.75 * w1 &&
          w2 <= 1.35 * w1 &&
          Math.abs(b2.r - b1.r) <= PILL.near &&
          Math.abs(b2.g - b1.g) <= PILL.near &&
          Math.abs(b2.b - b1.b) <= PILL.near
        ) {
          paired = j;
          break;
        }
      }
      if (paired >= 0) {
        barUsed[i] = 1;
        barUsed[paired] = 1;
        const b2 = bars[paired];
        candidates.push({
          left: Math.min(b1.left, b2.left),
          top: b1.top,
          right: Math.max(b1.right, b2.right),
          bottom: b2.bottom,
          r: b1.r,
          g: b1.g,
          b: b1.b,
        });
      } else if (b1.bottom - b1.top + 1 >= 2 && w1 >= 34) {
        // Bottom base bar of a top-clipped pill (e.g. stacked card overlapping top of "+ Move" pill).
        candidates.push({
          left: b1.left,
          top: Math.max(0, b1.top - 8),
          right: b1.right,
          bottom: b1.bottom,
          r: b1.r,
          g: b1.g,
          b: b1.b,
        });
      }
    }

    const pills = [];
    for (const cand of candidates) {
      if (pills.length >= PIECES_MAX) break;
      const pw = cand.right - cand.left + 1;
      const ph = cand.bottom - cand.top + 1;
      if (pw < 30 || pw > PILL.maxWidth || ph < PILL.minHeight || ph > PILL.maxHeight || pw < ph * 1.5) continue;
      let darkCnt = 0;
      let lightCnt = 0;
      for (let yy = cand.top; yy <= cand.bottom; yy++) {
        for (let xx = cand.left; xx <= cand.right; xx++) {
          const o = (yy * width + xx) * 4;
          if (data[o + 3] <= 200) continue;
          const r = data[o];
          const g = data[o + 1];
          const b = data[o + 2];
          if (
            Math.max(r, g, b) < PILL.darkest + 5 &&
            Math.abs(r - cand.r) <= 30 &&
            Math.abs(g - cand.g) <= 30 &&
            Math.abs(b - cand.b) <= 30
          ) {
            darkCnt++;
          } else if (Math.min(r, g, b) > PILL.light) {
            lightCnt++;
          }
        }
      }
      const total = pw * ph;
      if (darkCnt < total * 0.42 || lightCnt < total * 0.04 || lightCnt > total * 0.45) continue;
      const chkY = Math.max(cand.top, cand.bottom - 2);
      const outL = cand.left >= 3 && !isDark(cand.left - 3, chkY);
      const outR = cand.right + 3 < width && !isDark(cand.right + 3, chkY);
      if (!outL || !outR) continue;
      if (pills.some(p => Math.abs(p.left - cand.left) < 10 && Math.abs(p.top - cand.top) < 10)) continue;
      pills.push({ left: cand.left, top: cand.top, width: pw, height: ph });
    }
    return pills;
  }

  // The piece under a pill: held by its middle, it goes where the cursor goes. `maxBottom` prevents vertically
  // stacked cards from scanning past the next card's pill.
  function pieceUnder(pixels, pill, maxBottom) {
    const { width, height, data } = pixels;
    const lightness = (x, y) => {
      const at = (y * width + x) * 4;
      return data[at] + data[at + 1] + data[at + 2];
    };
    const middle = pill.left + pill.width / 2;
    const top = Math.round(pill.top + pill.height / 2);
    const under = pill.top + pill.height + 2;
    const ceiling = maxBottom ? Math.min(height - 2, Math.round(maxBottom)) : height - 2;
    // The edge at which the panel is most plainly lighter than what is outside it, on both its sides at once.
    let side = 0;
    let best = PANEL.step;
    const rows = Math.min(ceiling, top + PANEL.least) - under;
    for (let half = PANEL.least / 2; half <= PANEL.most / 2 && rows > 0; half++) {
      const left = Math.round(middle - half);
      const right = Math.round(middle + half);
      if (left < 2 || right > width - 3) break;
      const steps = [0, 0];
      for (let y = under; y < under + rows; y++) {
        steps[0] += lightness(left + 1, y) - lightness(left - 2, y);
        steps[1] += lightness(right - 2, y) - lightness(right + 1, y);
      }
      const step = Math.min(...steps) / 3 / rows;
      if (step > best) {
        best = step;
        side = half;
      }
    }
    const guess = pill.height * PANEL.guess;
    const half = side || guess / 2 + PANEL.above;
    let bottom = 0;
    best = PANEL.step;
    const from = Math.max(0, Math.round(middle - half * 0.9));
    const to = Math.min(width - 1, Math.round(middle + half * 0.9));
    const scanEnd = Math.min(ceiling, top + PANEL.most);
    for (let y = top + PANEL.least; side && y < scanEnd; y++) {
      let step = 0;
      for (let x = from; x <= to; x++) step += lightness(x, y - 2) - lightness(x, y + 1);
      step /= 3 * (to - from + 1);
      if (step > best) {
        best = step;
        bottom = y;
      }
    }
    const maxTall = maxBottom ? Math.max(PANEL.least * 0.8, maxBottom - top - PANEL.above - PANEL.below) : Infinity;
    const tall = Math.min(bottom ? bottom - top - PANEL.above - PANEL.below : maxBottom ? maxTall : guess, maxTall);
    return {
      left: middle - half + PANEL.above / 2,
      top: top + PANEL.above,
      width: half * 2 - PANEL.above,
      height: tall,
    };
  }

  // The part of a picture to act on, in sight.
  function pictureRectOf(element, pixels) {
    const shown = visibleElementRect(element);
    const read = element.localName === "canvas" ? pixels || canvasPixels(element) : null;
    if (!read) return shown;
    const drawn = drawnPartOf(read);
    const left = Math.max(shown.left, drawn.left);
    const top = Math.max(shown.top, drawn.top);
    const right = Math.min(shown.right, drawn.right);
    const bottom = Math.min(shown.bottom, drawn.bottom);
    if (right - left < PICTURE_MIN.width || bottom - top < PICTURE_MIN.height) return shown;
    return { left, top, right, bottom, width: right - left, height: bottom - top };
  }

  // The pieces drawn in a canvas.
  function drawnPiecesOf(canvas) {
    const pixels = canvasPixels(canvas);
    if (!pixels) return [];
    const { rect } = pixels;
    const pills = pillsIn(pixels);
    const boxes = pills.map(pill => {
      const cx = pill.left + pill.width / 2;
      let nextBelow = 0;
      for (const other of pills) {
        if (other === pill) continue;
        const ocx = other.left + other.width / 2;
        if (Math.abs(ocx - cx) < Math.max(pill.width, 60) && other.top > pill.top + pill.height) {
          const cap = other.top + other.height / 2;
          if (!nextBelow || cap < nextBelow) nextBelow = cap;
        }
      }
      const box = pieceUnder(pixels, pill, nextBelow || 0);
      return Object.assign(box, { left: rect.left + box.left, top: rect.top + box.top });
    });
    const before = pieceMemory.get(canvas) || [];
    // One that has not moved keeps its name, and so its label; what is left over goes to the one that did.
    const middleOf = box => box.left + box.width / 2 - rect.left;
    const names = boxes.map(box => {
      const at = before.findIndex(
        old => old && Math.abs(old.middle - middleOf(box)) < 8 && Math.abs(old.top - box.top + rect.top) < 8
      );
      if (at < 0) return -1;
      before[at] = null;
      return at;
    });
    const taken = new Set(names);
    let spare = 0;
    for (let index = 0; index < names.length; index++) {
      if (names[index] >= 0) continue;
      while (taken.has(spare)) spare++;
      names[index] = spare;
      taken.add(spare);
    }
    const memory = [];
    boxes.forEach((box, index) => (memory[names[index]] = { middle: middleOf(box), top: box.top - rect.top }));
    pieceMemory.set(canvas, memory);
    return boxes.map((box, index) => ({
      id: `${controlId(canvas)}:piece${names[index]}`,
      rect: Object.assign(box, { right: box.left + box.width, bottom: box.top + box.height }),
    }));
  }

  // Expands a large CAPTCHA container (e.g. GeeTest SVG 3x3 grid whose wrapper has `cursor: pointer`, or a bare
  // `<svg>` grid) into its M x N individual clickable tile elements so each tile receives a direct 1-letter label.
  function expandGridTiles(container) {
    if (!container || container.localName === "canvas" || container.localName === "img") return null;
    const cRect = container.getBoundingClientRect();
    if (!isPictureRect(cRect)) return null;

    const visibleKids = node =>
      [...(node.children || [])].filter(ch => {
        if (!ch || !isRendered(ch)) return false;
        const tag = ch.localName;
        if (tag === "defs" || tag === "style" || tag === "title" || tag === "desc" || tag === "script") return false;
        const r = ch.getBoundingClientRect();
        return r.width >= 32 && r.height >= 32;
      });

    const candidateSets = [];
    const direct = visibleKids(container);
    if (direct.length >= 4 && direct.length <= 25) candidateSets.push(direct);
    if (direct.length === 1) {
      const lvl2 = visibleKids(direct[0]);
      if (lvl2.length >= 4 && lvl2.length <= 25) candidateSets.push(lvl2);
      else if (lvl2.length === 1) {
        const lvl3 = visibleKids(lvl2[0]);
        if (lvl3.length >= 4 && lvl3.length <= 25) candidateSets.push(lvl3);
      }
    }
    // Rows of cells (e.g. `<table><tbody><tr><td>...` or flex rows holding 3 cells each).
    if (direct.length >= 2 && direct.length <= 5) {
      const cells = [];
      for (const row of direct) {
        const rk = visibleKids(row);
        if (rk.length >= 2 && rk.length <= 5) cells.push(...rk);
      }
      if (cells.length >= 4 && cells.length <= 25) candidateSets.push(cells);
    }
    const tds = [...container.querySelectorAll("td")].filter(td => {
      if (!isRendered(td)) return false;
      const r = td.getBoundingClientRect();
      return r.width >= 32 && r.height >= 32;
    });
    if (tds.length >= 4 && tds.length <= 25) candidateSets.push(tds);

    const clusterCenters = vals => {
      const sorted = [...vals].sort((a, b) => a - b);
      const groups = [];
      for (const v of sorted) {
        if (!groups.length || v - groups[groups.length - 1] > 18) groups.push(v);
      }
      return groups;
    };

    for (const set of candidateSets) {
      if (set.some(el => purposeOfElement(el) !== null || el.querySelector?.("input, textarea, select"))) continue;
      const entries = set.map(el => {
        const r = el.getBoundingClientRect();
        // Layout size stays constant even when an SVG/div tile is continuously rotating.
        const lw = el.offsetWidth >= 32 ? el.offsetWidth : r.width;
        const lh = el.offsetHeight >= 32 ? el.offsetHeight : r.height;
        return { el, r, lw, lh, cx: r.left + r.width / 2, cy: r.top + r.height / 2 };
      });
      const ws = entries.map(e => e.lw).sort((a, b) => a - b);
      const hs = entries.map(e => e.lh).sort((a, b) => a - b);
      const medW = ws[ws.length >> 1];
      const medH = hs[hs.length >> 1];
      if (medW < 36 || medH < 36) continue;
      if (entries.some(e => Math.abs(e.lw - medW) > medW * 0.35 || Math.abs(e.lh - medH) > medH * 0.35)) continue;
      // Non-overlapping tiles.
      let overlaps = false;
      for (let i = 0; i < entries.length && !overlaps; i++) {
        for (let j = i + 1; j < entries.length; j++) {
          const a = entries[i].r;
          const b = entries[j].r;
          const ow = Math.min(a.right, b.right) - Math.max(a.left, b.left);
          const oh = Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top);
          if (ow > 0 && oh > 0 && ow * oh > medW * medH * 0.25) {
            overlaps = true;
            break;
          }
        }
      }
      if (overlaps) continue;
      const cols = clusterCenters(entries.map(e => e.cx));
      const rows = clusterCenters(entries.map(e => e.cy));
      if (cols.length < 2 || rows.length < 2 || cols.length > 5 || rows.length > 5) continue;
      if (entries.length < cols.length * rows.length * 0.75) continue;
      const sumArea = entries.reduce((acc, e) => acc + e.lw * e.lh, 0);
      if (sumArea < cRect.width * cRect.height * 0.45) continue;
      return entries.map(({ el, r }) => ({ el, rect: r }));
    }
    return null;
  }

  // Detects a regular M x N choice grid drawn on a single `<canvas>` or same-origin `<img>` separated by
  // uniform-color horizontal & vertical gutters (e.g. hCaptcha 3x3 "Find all items..." canvas or GeeTest 3x3).
  function canvasGridCellsOf(element) {
    const pixels = canvasPixels(element);
    if (!pixels) return [];
    const { rect, width, height, data } = pixels;
    if (width < 140 || height < 100) return [];

    const lineStats = (isRow, idx) => {
      const inner = isRow ? width : height;
      const step = Math.max(1, Math.floor(inner / 40));
      const rs = [];
      const gs = [];
      const bs = [];
      for (let j = 2; j < inner - 2; j += step) {
        const o = ((isRow ? idx : j) * width + (isRow ? j : idx)) * 4;
        if (data[o + 3] < 16) continue;
        rs.push(data[o]);
        gs.push(data[o + 1]);
        bs.push(data[o + 2]);
      }
      if (rs.length < 8) return null;
      const sR = [...rs].sort((a, b) => a - b);
      const sG = [...gs].sort((a, b) => a - b);
      const sB = [...bs].sort((a, b) => a - b);
      const mid = rs.length >> 1;
      return { rs, gs, bs, med: [sR[mid], sG[mid], sB[mid]] };
    };

    const checkMode = (refColor, tol) => {
      const findSegs = isRow => {
        const outer = isRow ? height : width;
        const isGutter = new Uint8Array(outer);
        const lineCols = new Array(outer);
        for (let i = 0; i < outer; i++) {
          const st = lineStats(isRow, i);
          if (!st) continue;
          const [gr, gg, gb] = refColor || st.med;
          let close = 0;
          for (let k = 0; k < st.rs.length; k++) {
            if (Math.abs(st.rs[k] - gr) <= tol && Math.abs(st.gs[k] - gg) <= tol && Math.abs(st.bs[k] - gb) <= tol) {
              close++;
            }
          }
          if (close >= st.rs.length * 0.9) isGutter[i] = 1;
          lineCols[i] = st.med;
        }
        const runs = [];
        let i = 0;
        while (i < outer) {
          if (!isGutter[i]) {
            i++;
            continue;
          }
          const s = i;
          while (i < outer && isGutter[i]) i++;
          runs.push([s, i - 1]);
        }
        const segs = [];
        let cur = 0;
        for (const [gs, ge] of runs) {
          if (gs - cur >= 28) segs.push([cur, gs - 1]);
          cur = ge + 1;
        }
        if (outer - cur >= 28) segs.push([cur, outer - 1]);
        if (segs.length < 2 || segs.length > 5) return null;
        const sizes = segs.map(([a, b]) => b - a + 1);
        const med = [...sizes].sort((a, b) => a - b)[sizes.length >> 1];
        if (med < 36 || sizes.some(s => Math.abs(s - med) > med * 0.18)) return null;
        const gcols = [];
        for (let k = 0; k < segs.length - 1; k++) {
          const gap = segs[k + 1][0] - segs[k][1] - 1;
          if (gap < 2 || gap > 26) return null;
          const col = lineCols[(segs[k][1] + segs[k + 1][0]) >> 1];
          if (!col) return null;
          gcols.push(col);
        }
        const [gr, gg, gb] = gcols[0];
        if (gcols.some(c => Math.abs(c[0] - gr) > 22 || Math.abs(c[1] - gg) > 22 || Math.abs(c[2] - gb) > 22)) {
          return null;
        }
        return { segs, color: [gr, gg, gb] };
      };

      const rows = findSegs(true);
      const cols = findSegs(false);
      if (!rows || !cols) return null;
      const [gr, gg, gb] = rows.color;
      if (
        Math.abs(gr - cols.color[0]) > 24 ||
        Math.abs(gg - cols.color[1]) > 24 ||
        Math.abs(gb - cols.color[2]) > 24
      ) {
        return null;
      }
      const cells = [];
      for (let ri = 0; ri < rows.segs.length; ri++) {
        const [rs, re] = rows.segs[ri];
        for (let ci = 0; ci < cols.segs.length; ci++) {
          const [cs, ce] = cols.segs[ci];
          const cw = ce - cs + 1;
          const ch = re - rs + 1;
          let nonG = 0;
          let tot = 0;
          const yStep = Math.max(1, Math.floor(ch / 10));
          const xStep = Math.max(1, Math.floor(cw / 10));
          for (let y = rs + 4; y <= re - 4; y += yStep) {
            for (let x = cs + 4; x <= ce - 4; x += xStep) {
              const o = (y * width + x) * 4;
              tot++;
              if (Math.abs(data[o] - gr) > 12 || Math.abs(data[o + 1] - gg) > 12 || Math.abs(data[o + 2] - gb) > 12) {
                nonG++;
              }
            }
          }
          if (!tot || nonG < tot * 0.15) return null;
          const left = rect.left + cs;
          const top = rect.top + rs;
          cells.push({
            id: `${controlId(element)}:cell${ri}_${ci}`,
            relX: (cs + cw / 2) / width,
            relY: (rs + ch / 2) / height,
            rect: { left, top, right: left + cw, bottom: top + ch, width: cw, height: ch },
          });
        }
      }
      return cells;
    };

    const mode1 = checkMode(null, 16);
    if (mode1) return mode1;
    let bestRatio = 0;
    let bestCol = null;
    for (const isRow of [true, false]) {
      const outer = isRow ? height : width;
      for (let i = Math.floor(outer / 8); i < outer - Math.floor(outer / 8); i++) {
        const st = lineStats(isRow, i);
        if (!st) continue;
        const [mr, mg, mb] = st.med;
        let close = 0;
        for (let k = 0; k < st.rs.length; k++) {
          if (Math.abs(st.rs[k] - mr) <= 10 && Math.abs(st.gs[k] - mg) <= 10 && Math.abs(st.bs[k] - mb) <= 10) {
            close++;
          }
        }
        const ratio = close / st.rs.length;
        if (ratio > bestRatio) {
          bestRatio = ratio;
          bestCol = st.med;
        }
      }
    }
    if (bestCol && bestRatio >= 0.9) {
      const mode2 = checkMode(bestCol, 12);
      if (mode2) return mode2;
    }
    return [];
  }

  function isUncoveredCenter(element, rect) {
    const cx = Math.min(Math.max(rect.left + rect.width / 2, 0), Math.max(innerWidth - 1, 0));
    const cy = Math.min(Math.max(rect.top + rect.height / 2, 0), Math.max(innerHeight - 1, 0));
    const hit = deepElementFromPoint(cx, cy);
    return !hit || hit === element || composedContains(element, hit) || composedContains(hit, element);
  }

  function findBackgroundPictures(root) {
    const scope = root || document;
    const found = [];
    try {
      const elements = scope === document ? deepElements(document.body || document.documentElement) : deepElements(scope);
      let checked = 0;
      for (const element of elements) {
        if (++checked > DRAWN_MAX) break;
        if (element.localName === "img" || element.localName === "canvas" || element.childElementCount > 2) continue;
        const rect = element.getBoundingClientRect();
        if (
          rect.width < PICTURE_MIN.width ||
          rect.height < PICTURE_MIN.height ||
          rect.bottom <= 0 ||
          rect.right <= 0 ||
          rect.top >= innerHeight ||
          rect.left >= innerWidth ||
          !isRendered(element)
        ) {
          continue;
        }
        const bg = getComputedStyle(element).backgroundImage || "";
        if (bg.startsWith("url(") && isUncoveredCenter(element, rect)) {
          found.push(element);
        }
      }
    } catch (_) {}
    return found;
  }

  function findPictures(selector, root) {
    const scope = root || document;
    const found = [];
    try {
      for (const element of scope.querySelectorAll(selector)) {
        const rect = element.getBoundingClientRect();
        if (
          rect.width >= PICTURE_MIN.width &&
          rect.height >= PICTURE_MIN.height &&
          rect.bottom > 0 &&
          rect.right > 0 &&
          rect.top < innerHeight &&
          rect.left < innerWidth &&
          isRendered(element) &&
          isUncoveredCenter(element, rect)
        ) {
          found.push(element);
        }
      }
    } catch (_) {}
    return found;
  }

  function drawnRect(element) {
    const box = element.getBoundingClientRect();
    let left = box.left;
    let top = box.top;
    let right = box.right;
    let bottom = box.bottom;
    const clips = new Map([[composedParent(element), null]]);
    const clipOf = node => {
      if (!node) return null;
      if (clips.has(node)) return clips.get(node);
      const above = clipOf(composedParent(node));
      let clip = above;
      const st = getComputedStyle(node);
      const clipsX = st && st.overflowX !== "visible";
      const clipsY = st && st.overflowY !== "visible";
      if (clipsX || clipsY) {
        const own = node.getBoundingClientRect();
        clip = {
          left: clipsX ? own.left : -Infinity,
          top: clipsY ? own.top : -Infinity,
          right: clipsX ? own.right : Infinity,
          bottom: clipsY ? own.bottom : Infinity,
        };
        if (above) {
          clip = {
            left: Math.max(clip.left, above.left),
            top: Math.max(clip.top, above.top),
            right: Math.min(clip.right, above.right),
            bottom: Math.min(clip.bottom, above.bottom),
          };
        }
      }
      clips.set(node, clip);
      return clip;
    };
    let looked = 0;
    const roots = [element, shadowRootOf(element)].filter(Boolean);
    for (const root of roots) {
      for (const each of deepElements(root)) {
        if (++looked > DRAWN_MAX) break;
        const rect = each.getBoundingClientRect();
        if (rect.width < 4 || rect.height < 4 || !checkVisibleStrict(each)) continue;
        const clip = clipOf(composedParent(each)) || {
          left: -Infinity,
          top: -Infinity,
          right: Infinity,
          bottom: Infinity,
        };
        const shownLeft = Math.max(rect.left, clip.left);
        const shownTop = Math.max(rect.top, clip.top);
        const shownRight = Math.min(rect.right, clip.right);
        const shownBottom = Math.min(rect.bottom, clip.bottom);
        if (shownRight - shownLeft < 4 || shownBottom - shownTop < 4) continue;
        left = Math.min(left, shownLeft);
        top = Math.min(top, shownTop);
        right = Math.max(right, shownRight);
        bottom = Math.max(bottom, shownBottom);
      }
    }
    left = Math.max(left, 0);
    top = Math.max(top, 0);
    right = Math.min(right, innerWidth);
    bottom = Math.min(bottom, innerHeight);
    if (right <= left || bottom <= top) {
      return { left: box.left, top: box.top, width: box.width, height: box.height, right: box.right, bottom: box.bottom };
    }
    return { left, top, width: right - left, height: bottom - top, right, bottom };
  }

  function outermostRects(rects) {
    return rects.filter(
      rect =>
        !rects.some(
          other =>
            other !== rect &&
            other.left <= rect.left &&
            other.top <= rect.top &&
            other.right >= rect.right &&
            other.bottom >= rect.bottom &&
            (other.width > rect.width || other.height > rect.height)
        )
    );
  }

  async function captchaAreas() {
    const found = [];
    const frameResults = await Promise.all(
      visibleFrames().map(async frame => {
        const box = frameBox(frame);
        if (nameOfUrl(frameSrcOf(frame)) !== null) {
          return [box];
        }
        const sub = await evalInFrame(frame, { op: "captcha_areas" });
        if (!sub || !Array.isArray(sub.areas)) return [];
        const nested = [];
        for (const area of sub.areas) {
          const mapped = fromFrame(box, area);
          if (mapped.right > box.left && mapped.left < box.right && mapped.bottom > box.top && mapped.top < box.bottom) {
            nested.push(mapped);
          }
        }
        return nested;
      })
    );
    for (const list of frameResults) found.push(...list);
    try {
      const all = [...document.querySelectorAll(WIDGETS), ...ownCaptchas()];
      const outer = all.filter(el => !all.some(other => other !== el && other.contains(el)));
      for (const element of outer) {
        const rect = drawnRect(element);
        if (isRendered(element) && rect.width >= 20 && rect.height >= 20 && rect.bottom > 0 && rect.top < innerHeight) {
          found.push(rect);
        }
      }
    } catch (_) {}
    return outermostRects(found).map(r => ({ x: r.left, y: r.top, width: r.width, height: r.height }));
  }

  async function captchaTokens() {
    let count = 0;
    try {
      for (const field of document.querySelectorAll("input[name], textarea[name]")) {
        if (isTokenField(field.name) && tokenStateOf(field.value) === "solved") count++;
      }
      for (const widget of document.querySelectorAll(SOLVED_MARKS)) {
        const state = widget.dataset ? widget.dataset.state || "" : "";
        if (marksSolved(widget.classList, state) && markIsSeen(widget)) count++;
      }
    } catch (_) {}
    const subCounts = await Promise.all(
      visibleFrames().map(async frame => {
        const sub = await evalInFrame(frame, { op: "captcha_tokens" });
        return sub && typeof sub.tokens === "number" ? sub.tokens : 0;
      })
    );
    for (const n of subCounts) count += n;
    return count;
  }

  // Raw frame control collection (`ZendiaJumpContent.collectControls`), including bare `<canvas>` pictures for parent frames.
  async function collectControlsRaw() {
    const own = ownCaptchas();
    const offered = new Map();
    const controls = findControls();
    const items = [];
    const expandedGrids = new Set();
    for (const element of controls) {
      const inCap = inPageCaptcha(element, own);
      const isCap = inCap || isCaptchaFrame();
      if (isCap && (isQuestionOfField(element) || holdsAnswers(element))) continue;
      const field = isField(element);
      const rawBox = element.getBoundingClientRect();
      if (isCap && !field && isPictureRect(rawBox)) {
        const tiles = expandGridTiles(element);
        if (tiles) {
          expandedGrids.add(element);
          for (const { el, rect } of tiles) {
            const tid = controlId(el);
            offered.set(tid, { control: el });
            items.push({
              id: tid,
              text: textOf(el),
              x: rect.left,
              y: rect.top,
              width: rect.width,
              height: rect.height,
              field: false,
              href: null,
              captcha: inCap,
              challenge: false,
              drag: false,
              slider: false,
              track: null,
              canvas: false,
              tile: true,
              purpose: null,
            });
          }
          continue;
        }
        const gridPic =
          element.localName === "canvas" || element.localName === "img"
            ? element
            : element.querySelector?.("canvas, img");
        if (gridPic) {
          const gr = gridPic.getBoundingClientRect();
          const fills = gr.width * gr.height >= rawBox.width * rawBox.height * 0.7;
          const hasPieces = gridPic.localName === "canvas" && drawnPiecesOf(gridPic).length > 0;
          if (fills && !hasPieces) {
            const cells = canvasGridCellsOf(gridPic);
            if (cells.length) {
              expandedGrids.add(element);
              expandedGrids.add(gridPic);
              for (const cell of cells) {
                offered.set(cell.id, { canvasCell: gridPic, relX: cell.relX, relY: cell.relY });
                items.push({
                  id: cell.id,
                  text: "",
                  x: cell.rect.left,
                  y: cell.rect.top,
                  width: cell.rect.width,
                  height: cell.rect.height,
                  field: false,
                  href: null,
                  captcha: inCap,
                  challenge: false,
                  drag: false,
                  slider: false,
                  track: null,
                  canvas: false,
                  tile: true,
                  purpose: null,
                });
              }
              continue;
            }
          }
        }
      }
      const id = controlId(element);
      offered.set(id, { control: element });
      let box = rawBox;
      if (isPictureRect(box)) box = isCap ? pictureRectOf(element) : visibleElementRect(element);
      const slider = isSlider(element);
      const tr = slider ? trackOf(element) : null;
      items.push({
        id,
        text: textOf(element),
        x: box.left,
        y: box.top,
        width: box.width,
        height: box.height,
        field,
        href: element.localName === "a" && element.href ? element.href : null,
        captcha: inCap,
        challenge: false,
        drag: element.localName !== "canvas" && isDraggable(element),
        slider,
        track: tr ? { x: tr.x, y: tr.y, width: tr.width, height: tr.height } : null,
        canvas: false,
        purpose: purposeOfElement(element),
      });
    }
    const known = new Set(items.map(i => i.id));
    const pictureCandidates = [
      ...findPictures("canvas", document),
      ...(isCaptchaFrame() ? findPictures("img, svg", document) : []),
      ...(isCaptchaFrame() ? findBackgroundPictures(document) : []),
    ];
    for (const pic of pictureCandidates) {
      if (expandedGrids.has(pic)) continue;
      const isAsked = isCaptchaFrame() || inPageCaptcha(pic, own);
      let hasPieces = false;
      if (pic.localName === "canvas" && isAsked) {
        const pieces = drawnPiecesOf(pic);
        hasPieces = pieces.length > 0;
        for (const { id, rect } of pieces) {
          offered.set(id, { pictureOnly: pic });
          items.push({
            id,
            text: "",
            x: rect.left,
            y: rect.top,
            width: rect.width,
            height: rect.height,
            field: false,
            href: null,
            captcha: true,
            challenge: false,
            drag: true,
            slider: false,
            track: null,
            canvas: false,
            piece: true,
            purpose: null,
          });
        }
      }
      const id = controlId(pic);
      if (known.has(id) || controls.some(each => each.contains(pic))) continue;
      if (isAsked && !hasPieces) {
        const tiles = expandGridTiles(pic);
        if (tiles) {
          known.add(id);
          for (const { el, rect } of tiles) {
            const tid = controlId(el);
            offered.set(tid, { control: el });
            items.push({
              id: tid,
              text: textOf(el),
              x: rect.left,
              y: rect.top,
              width: rect.width,
              height: rect.height,
              field: false,
              href: null,
              captcha: true,
              challenge: false,
              drag: false,
              slider: false,
              track: null,
              canvas: false,
              tile: true,
              purpose: null,
            });
          }
          continue;
        }
        if (pic.localName === "canvas" || pic.localName === "img") {
          const cells = canvasGridCellsOf(pic);
          if (cells.length) {
            known.add(id);
            for (const cell of cells) {
              offered.set(cell.id, { canvasCell: pic, relX: cell.relX, relY: cell.relY });
              items.push({
                id: cell.id,
                text: "",
                x: cell.rect.left,
                y: cell.rect.top,
                width: cell.rect.width,
                height: cell.rect.height,
                field: false,
                href: null,
                captcha: true,
                challenge: false,
                drag: false,
                slider: false,
                track: null,
                canvas: false,
                tile: true,
                purpose: null,
              });
            }
            continue;
          }
        }
      }
      if (pic.localName === "svg") continue;
      known.add(id);
      offered.set(id, { pictureOnly: pic });
      const box = isAsked ? pictureRectOf(pic) : visibleElementRect(pic);
      items.push({
        id,
        text: "",
        x: box.left,
        y: box.top,
        width: box.width,
        height: box.height,
        field: false,
        href: null,
        captcha: isAsked,
        challenge: false,
        drag: false,
        slider: false,
        track: null,
        canvas: true,
        purpose: null,
      });
    }
    const frameBatches = await Promise.all(
      visibleFrames().map(async frame => {
        const box = frameBox(frame);
        const fSrc = frameSrcOf(frame);
        const sub = await evalInFrame(frame, { op: "collect_controls" });
        return { frame, box, fSrc, sub };
      })
    );
    for (const { frame, box, fSrc, sub } of frameBatches) {
      if (!sub || !Array.isArray(sub.items)) continue;
      const prefix = frameId(frame) + "/";
      for (const item of sub.items) {
        const mapped = fromFrame(box, item);
        if (!uncoveredInFrame(frame, box, mapped)) continue;
        const id = prefix + item.id;
        offered.set(id, { frame, childId: item.id });
        const mappedTrack = item.track ? fromFrame(box, item.track) : null;
        items.push({
          id,
          text: String(item.text || "").slice(0, 200),
          x: mapped.left,
          y: mapped.top,
          width: mapped.width,
          height: mapped.height,
          field: !!item.field,
          href: item.href || null,
          challenge: isChallengeUrl(fSrc) || item.challenge === true,
          captcha: nameOfUrl(fSrc) !== null || item.captcha === true,
          drag: item.drag === true,
          slider: item.slider === true,
          track: mappedTrack ? { x: mappedTrack.x, y: mappedTrack.y, width: mappedTrack.width, height: mappedTrack.height } : null,
          canvas: item.canvas === true,
          piece: item.piece === true,
          tile: item.tile === true,
          purpose: PURPOSES.includes(item.purpose) ? item.purpose : null,
        });
      }
    }
    pickable = offered;
    return items;
  }

  // The controls of the page and its frames (`FRM-01`, `CAP-01`..`CAP-07`), with `scope` `"all" | "challenge" | "captcha"`
  // and `fields` `"include" | "exclude" | "only"`.
  async function controlTargets(fields, pattern, scope, topOnly) {
    const modeScope = scope || "all";
    const from = center();
    const own = ownCaptchas();
    const targets = [];
    const offered = new Map();
    const localControls = findControls();
    const expandedGrids = new Set();
    for (const element of localControls) {
      const inCap = inPageCaptcha(element, own);
      const field = isField(element);
      if (modeScope !== "all" && !inCap) continue;
      if (inCap && (isQuestionOfField(element) || holdsAnswers(element))) continue;
      if (fields !== "include" && field !== (fields === "only")) continue;
      const rawRect = element.getBoundingClientRect();
      if (inCap && !field && !pattern && isPictureRect(rawRect)) {
        const tiles = expandGridTiles(element);
        if (tiles) {
          expandedGrids.add(element);
          for (const { el, rect } of tiles) {
            const tid = controlId(el);
            offered.set(tid, { control: el });
            targets.push(
              target(tid, rect, "control", {
                nexts: [],
                distance: distance(rect, from),
                href: null,
                challenge: true,
                drag: false,
                slider: false,
                track: null,
                picture: false,
                purpose: null,
              })
            );
          }
          continue;
        }
        const gridPic =
          element.localName === "canvas" || element.localName === "img"
            ? element
            : element.querySelector?.("canvas, img");
        if (gridPic) {
          const gr = gridPic.getBoundingClientRect();
          const fills = gr.width * gr.height >= rawRect.width * rawRect.height * 0.7;
          const hasPieces = gridPic.localName === "canvas" && drawnPiecesOf(gridPic).length > 0;
          if (fills && !hasPieces) {
            const cells = canvasGridCellsOf(gridPic);
            if (cells.length) {
              expandedGrids.add(element);
              expandedGrids.add(gridPic);
              for (const cell of cells) {
                offered.set(cell.id, { canvasCell: gridPic, relX: cell.relX, relY: cell.relY });
                targets.push(
                  target(cell.id, cell.rect, "control", {
                    nexts: [],
                    distance: distance(cell.rect, from),
                    href: null,
                    challenge: true,
                    drag: false,
                    slider: false,
                    track: null,
                    picture: false,
                    purpose: null,
                  })
                );
              }
              continue;
            }
          }
        }
      }
      const text = pattern ? textOf(element) : "";
      const found = pattern ? findMatches(text, pattern) : [];
      if (pattern && !found.length) continue;
      let rect = rawRect;
      if (inCap && isPictureRect(rect)) rect = pictureRectOf(element);
      const id = controlId(element);
      offered.set(id, { control: element });
      const slider = inCap && isSlider(element);
      const tr = slider ? trackOf(element) : null;
      targets.push(
        target(id, rect, field ? "field" : "control", {
          nexts: found.map(match => match.next),
          distance: distance(rect, from),
          href: element.localName === "a" && element.href ? element.href : null,
          challenge: inCap,
          drag: inCap && element.localName !== "canvas" && isDraggable(element),
          slider,
          track: tr ? { x: tr.x, y: tr.y, width: tr.width, height: tr.height } : null,
          picture: inCap && isPictureRect(rect),
          purpose: inCap ? purposeOfElement(element) : null,
        })
      );
    }
    if (modeScope !== "all" && fields !== "only" && !pattern) {
      const seen = new Set([...localControls, ...expandedGrids]);
      const pieced = new Set();
      const roots = [...own];
      try {
        roots.push(...document.querySelectorAll(WIDGETS));
      } catch (_) {}
      for (const root of roots) {
        for (const pic of [...findPictures("img, canvas, svg", root), ...findBackgroundPictures(root)]) {
          let hasPieces = false;
          if (pic.localName === "canvas" && !pieced.has(pic)) {
            pieced.add(pic);
            const pieces = drawnPiecesOf(pic);
            hasPieces = pieces.length > 0;
            for (const { id, rect } of pieces) {
              offered.set(id, { pictureOnly: pic });
              targets.push(
                target(id, rect, "control", {
                  distance: distance(rect, from),
                  challenge: true,
                  drag: true,
                  slider: false,
                  track: null,
                  picture: false,
                  purpose: null,
                })
              );
            }
          }
          if (seen.has(pic) || localControls.some(each => each.contains(pic))) continue;
          seen.add(pic);
          if (!hasPieces) {
            const tiles = expandGridTiles(pic);
            if (tiles) {
              for (const { el, rect } of tiles) {
                const tid = controlId(el);
                offered.set(tid, { control: el });
                targets.push(
                  target(tid, rect, "control", {
                    distance: distance(rect, from),
                    challenge: true,
                    drag: false,
                    slider: false,
                    track: null,
                    picture: false,
                    purpose: null,
                  })
                );
              }
              continue;
            }
            if (pic.localName === "canvas" || pic.localName === "img") {
              const cells = canvasGridCellsOf(pic);
              if (cells.length) {
                for (const cell of cells) {
                  offered.set(cell.id, { canvasCell: pic, relX: cell.relX, relY: cell.relY });
                  targets.push(
                    target(cell.id, cell.rect, "control", {
                      distance: distance(cell.rect, from),
                      challenge: true,
                      drag: false,
                      slider: false,
                      track: null,
                      picture: false,
                      purpose: null,
                    })
                  );
                }
                continue;
              }
            }
          }
          if (pic.localName === "svg") continue;
          const rect = pictureRectOf(pic);
          const id = controlId(pic);
          offered.set(id, { pictureOnly: pic });
          targets.push(
            target(id, rect, "control", {
              distance: distance(rect, from),
              challenge: true,
              drag: false,
              slider: false,
              track: null,
              picture: true,
              purpose: null,
            })
          );
        }
      }
    }
    const frameBatches = topOnly
      ? []
      : await Promise.all(
          visibleFrames().map(async frame => {
            const box = frameBox(frame);
            const fSrc = frameSrcOf(frame);
            const sub = await evalInFrame(frame, { op: "collect_controls" });
            return { frame, box, fSrc, sub };
          })
        );
    for (const { frame, box, fSrc, sub } of frameBatches) {
      if (!sub || !Array.isArray(sub.items)) continue;
      const prefix = frameId(frame) + "/";
      for (const item of sub.items) {
        if (fields !== "include" && !!item.field !== (fields === "only")) continue;
        const itemChallenge = isChallengeUrl(fSrc) || item.challenge === true;
        const itemCaptcha = nameOfUrl(fSrc) !== null || item.captcha === true;
        if (modeScope === "all") {
          if (item.canvas || item.piece) continue;
        } else if (modeScope === "challenge") {
          if (!itemChallenge) continue;
        } else if (!itemCaptcha) {
          continue;
        }
        const found = pattern ? findMatches(item.text || "", pattern) : [];
        if (pattern && !found.length) continue;
        const mapped = fromFrame(box, item);
        if (!uncoveredInFrame(frame, box, mapped)) continue;
        const id = prefix + item.id;
        offered.set(id, { frame, childId: item.id });
        const inCap = itemChallenge || itemCaptcha;
        const slider = !!item.slider && inCap;
        const mappedTrack = slider && item.track ? fromFrame(box, item.track) : null;
        targets.push(
          target(id, mapped, item.field ? "field" : "control", {
            nexts: found.map(match => match.next),
            distance: distance(mapped, from),
            href: item.href || null,
            challenge: modeScope === "captcha" || itemChallenge,
            drag: !!item.drag && inCap,
            slider,
            track: mappedTrack ? { x: mappedTrack.x, y: mappedTrack.y, width: mappedTrack.width, height: mappedTrack.height } : null,
            picture: inCap && !item.piece && !item.tile && (!!item.canvas || isPictureRect(mapped)),
            purpose: inCap && PURPOSES.includes(item.purpose) ? item.purpose : null,
          })
        );
      }
    }
    pickable = offered;
    return targets;
  }

  const MAX_SEGMENTS = 3000;
  const MAX_MATCHES = 500;

  function caretPoint() {
    const selection = getSelection();
    if (!selection || !selection.focusNode) return null;
    try {
      const range = document.createRange();
      range.setStart(selection.focusNode, selection.focusOffset);
      const rect = range.getBoundingClientRect();
      return rect.height ? { x: rect.left, y: rect.top } : null;
    } catch (_) {
      return null;
    }
  }

  // The places a pattern occurs in the text on screen (`S`), frames included (`FRM-01`), nearest the cursor first.
  async function textTargets(pattern) {
    const from = caretPoint() || center();
    const visible = new Map();
    const ancVisible = new Map();
    const clips = new Map();
    const segments = [];
    for (const node of deepTextNodes(document.body || document.documentElement)) {
      if (segments.length >= MAX_SEGMENTS) break;
      const parent = composedParent(node);
      if (!node.data.trim() || !parent || !isTextRendered(parent, visible, ancVisible)) continue;
      const box = parent.getBoundingClientRect();
      const contents = getComputedStyle(parent).display === "contents";
      if (contents || (box.bottom > 0 && box.top < innerHeight && box.right > 0 && box.left < innerWidth)) {
        segments.push(node);
      }
    }
    const targets = [];
    const offered = new Map();
    outer: for (let s = 0; s < segments.length; s++) {
      const node = segments[s];
      for (const match of findMatches(node.data, pattern)) {
        const range = document.createRange();
        range.setStart(node, match.index);
        range.setEnd(node, match.index + pattern.length);
        const rect = firstRangeRect(range);
        if (rect && onScreen(rect) && wordShows(range, rect, clips)) {
          const id = s + ":" + match.index;
          offered.set(id, { caret: { node, offset: match.index } });
          targets.push(target(id, rect, "match", { nexts: [match.next], distance: distance(rect, from) }));
        }
        if (targets.length >= MAX_MATCHES) break outer;
      }
    }
    if (targets.length < MAX_MATCHES) {
      const frameBatches = await Promise.all(
        visibleFrames().map(async frame => ({
          frame,
          box: frameBox(frame),
          sub: await evalInFrame(frame, { op: "jump_scan", jump: "text", pattern }),
        }))
      );
      for (const { frame, box, sub } of frameBatches) {
        if (targets.length >= MAX_MATCHES) break;
        if (!sub || !Array.isArray(sub.targets)) continue;
        const prefix = frameId(frame) + "/";
        for (const item of sub.targets) {
          const mapped = fromFrame(box, item);
          if (!onScreen(mapped) || !uncoveredInFrame(frame, box, mapped)) continue;
          const id = prefix + item.id;
          offered.set(id, { frame, childId: item.id, isVisual: true });
          targets.push(
            target(id, mapped, "match", {
              nexts: Array.isArray(item.nexts) ? item.nexts : [],
              distance: distance(mapped, from),
            })
          );
          if (targets.length >= MAX_MATCHES) break;
        }
      }
    }
    pickable = offered;
    return targets;
  }

  let WORD;
  try {
    WORD = new RegExp("[\\p{L}\\p{N}_]+", "gu");
  } catch (_) {
    WORD = /[A-Za-z0-9_À-￿]+/g;
  }
  // The most labels at once: two letters of the alphabet make 576.
  const MAX_WORD_TARGETS = 560;
  const PAINTED_ELEMENTS = new Set(["img", "video", "canvas", "iframe", "svg", "embed", "object", "picture"]);
  const INTERACTIVE_ANCESTORS =
    "a[href], button, label, summary, [role=button], [role=link], [role=tab], [role=menuitem], [role=option], [role=radio], [role=checkbox], [role=switch]";

  function firstRangeRect(range) {
    if (!range) return null;
    const clientRects = range.getClientRects();
    for (let i = 0; i < clientRects.length; i++) {
      if (clientRects[i].width > 0 && clientRects[i].height > 0) return clientRects[i];
    }
    const rect = range.getBoundingClientRect();
    return rect.width > 0 && rect.height > 0 ? rect : null;
  }

  // Intersection of overflow-clipping boxes from `element` upwards (leaving inline / `display: contents` elements
  // unclipped by their own bounding rect so multi-link words and wrapped inline spans are preserved, `VIS-04`).
  function clippedRect(element, cache) {
    if (cache.has(element)) return cache.get(element);
    let left = -Infinity;
    let top = -Infinity;
    let right = Infinity;
    let bottom = Infinity;
    for (
      let each = element, level = 0;
      each && each !== document.body && each !== document.documentElement && level < 16;
      each = composedParent(each), level++
    ) {
      if (each.nodeType !== 1) continue;
      const style = getComputedStyle(each);
      if (!style || style.display === "inline" || style.display === "contents") continue;
      if (style.overflowX === "visible" && style.overflowY === "visible") continue;
      const box = each.getBoundingClientRect();
      if (style.overflowX !== "visible") {
        left = Math.max(left, box.left);
        right = Math.min(right, box.right);
      }
      if (style.overflowY !== "visible") {
        top = Math.max(top, box.top);
        bottom = Math.min(bottom, box.bottom);
      }
    }
    const clipped = { left, top, right, bottom };
    cache.set(element, clipped);
    return clipped;
  }

  function paintsOver(element) {
    if (PAINTED_ELEMENTS.has(element.localName)) return true;
    const style = getComputedStyle(element);
    if (!style) return false;
    if (style.backgroundImage && style.backgroundImage !== "none") return true;
    const color = style.backgroundColor || "";
    if (!color || color === "transparent") return false;
    const parts = /\(([^)]*)\)/.exec(color);
    const values = parts ? parts[1].split(/[\s,/]+/).filter(Boolean) : [];
    if (values.length < 4) return true;
    const alpha = values[3].endsWith("%") ? parseFloat(values[3]) / 100 : parseFloat(values[3]);
    return alpha >= 0.5;
  }

  function coveredBy(hit, startEl, endEl) {
    for (
      let each = hit;
      each && !composedContains(each, startEl) && (!endEl || !composedContains(each, endEl));
      each = composedParent(each)
    ) {
      if (each.nodeType === 1 && paintsOver(each)) return true;
    }
    return false;
  }

  // Whether a word range is genuinely visible on screen: unclipped by `overflow: hidden`/`scroll` ancestors and not
  // painted over by an opaque foreground card, modal, or header, while preserving buttons and adjacent links (`VIS-04`).
  function wordShows(range, rect, clips) {
    const startEl = range.startContainer.nodeType === 1 ? range.startContainer : composedParent(range.startContainer);
    if (!startEl || startEl.nodeType !== 1) return false;
    const endEl = range.endContainer.nodeType === 1 ? range.endContainer : composedParent(range.endContainer);
    const clip = clippedRect(startEl, clips);
    const visLeft = Math.max(rect.left, clip.left, 0);
    const visTop = Math.max(rect.top, clip.top, 0);
    const visRight = Math.min(rect.right, clip.right, innerWidth);
    const visBottom = Math.min(rect.bottom, clip.bottom, innerHeight);
    if (visRight - visLeft < 2 || visBottom - visTop < 4) return false;
    const x = Math.min(Math.max(visLeft + Math.min((visRight - visLeft) * 0.5, 8), 0), Math.max(innerWidth - 1, 0));
    const y = Math.min(Math.max((visTop + visBottom) * 0.5, 0), Math.max(innerHeight - 1, 0));
    const hit = deepElementFromPoint(x, y);
    if (!hit) return true;
    if (
      hit === startEl ||
      composedContains(startEl, hit) ||
      composedContains(hit, startEl) ||
      (endEl && (hit === endEl || composedContains(endEl, hit) || composedContains(hit, endEl)))
    ) {
      return true;
    }
    const control = startEl.closest ? startEl.closest(INTERACTIVE_ANCESTORS) : null;
    if (control && composedContains(control, hit)) return true;
    return !coveredBy(hit, startEl, endEl);
  }

  function paragraphRect(rects) {
    if (!rects.length) return null;
    let { left, top, right, bottom } = rects[0];
    for (let i = 1; i < rects.length; i++) {
      const rect = rects[i];
      if (rect.top > bottom + Math.max(rect.height, 8)) break;
      left = Math.min(left, rect.left);
      top = Math.min(top, rect.top);
      right = Math.max(right, rect.right);
      bottom = Math.max(bottom, rect.bottom);
    }
    return { left, top, width: right - left, height: bottom - top, right, bottom };
  }

  // Every visible paragraph and word on screen (`VIS-04`, `FRM-01`).
  async function wordTargets() {
    const page = cachedPageText(null);
    // A line whose element is off screen is passed over before its text is measured: a page's text runs to
    // thousands of lines and only a screenful shows.
    const elementRects = new Map();
    const elementShows = node => {
      const element = node && (node.nodeType === 1 ? node : composedParent(node));
      if (!element || typeof element.getBoundingClientRect !== "function") return true;
      let rect = elementRects.get(element);
      if (!rect) {
        rect = element.getBoundingClientRect();
        elementRects.set(element, rect);
      }
      // An element that draws no box of its own (`display: contents`) says nothing: its text is measured.
      if (rect.width === 0 && rect.height === 0) return true;
      return rect.bottom > 0 && rect.right > 0 && rect.top < innerHeight && rect.left < innerWidth;
    };
    const from = caretPoint() || center();
    const rangeOf = (start, end) => {
      const first = page.pointAt(start, "start");
      const last = page.pointAt(end, "end");
      if (!first || !last) return null;
      const range = document.createRange();
      range.setStart(first.node, first.offset);
      range.setEnd(last.node, last.offset);
      return range;
    };
    const clips = new Map();
    const paragraphs = [];
    const words = [];
    const offered = new Map();
    let lineStart = 0;
    for (const line of page.text.split("\n")) {
      const start = lineStart;
      lineStart += line.length + 1;
      if (!line.trim()) continue;
      const firstPoint = page.pointAt(start, "start");
      if (firstPoint && !elementShows(firstPoint.node)) continue;
      const lineRange = rangeOf(start, start + line.length);
      const lineRect = lineRange ? lineRange.getBoundingClientRect() : null;
      if (!lineRect || !onScreen(lineRect)) continue;
      const shown = [];
      WORD.lastIndex = 0;
      for (const match of line.matchAll(WORD)) {
        const range = rangeOf(start + match.index, start + match.index + match[0].length);
        const rect = firstRangeRect(range);
        if (!rect || !onScreen(rect) || !wordShows(range, rect, clips)) continue;
        const clientRects = range.getClientRects();
        if (clientRects.length) {
          for (let i = 0; i < clientRects.length; i++) {
            const cr = clientRects[i];
            if (cr.width > 0 && cr.height > 0 && onScreen(cr)) shown.push(cr);
          }
        } else {
          shown.push(rect);
        }
        const wid = "w" + (start + match.index);
        offered.set(wid, { caret: { node: range.startContainer, offset: range.startOffset } });
        words.push(target(wid, rect, "word", { distance: distance(rect, from) }));
      }
      const pRect = paragraphRect(shown);
      if (!pRect) continue;
      const pid = "p" + start;
      offered.set(pid, { paragraph: lineRange });
      paragraphs.push(target(pid, pRect, "paragraph", { distance: distance(pRect, from) }));
    }
    const frameBatches = await Promise.all(
      visibleFrames().map(async frame => ({
        frame,
        box: frameBox(frame),
        sub: await evalInFrame(frame, { op: "jump_scan", jump: "words", pattern: "" }),
      }))
    );
    for (const { frame, box, sub } of frameBatches) {
      if (!sub || !Array.isArray(sub.targets)) continue;
      const prefix = frameId(frame) + "/";
      for (const item of sub.targets) {
        const mapped = fromFrame(box, item);
        if (!onScreen(mapped) || !uncoveredInFrame(frame, box, mapped)) continue;
        const id = prefix + item.id;
        offered.set(id, { frame, childId: item.id, isVisual: true });
        const t = target(id, mapped, item.kind, { distance: distance(mapped, from) });
        if (item.kind === "paragraph") paragraphs.push(t);
        else words.push(t);
      }
    }
    pickable = offered;
    words.sort((a, b) => a.distance - b.distance);
    return [...paragraphs, ...words].slice(0, MAX_WORD_TARGETS);
  }

  // ---------------------------------------------------------------------------------------------------------------
  // The page's text as one string, a line per block
  // ---------------------------------------------------------------------------------------------------------------

  const MAX_TEXT_LENGTH = 2000000;

  // Visual mode reads the page's text on every key, and its word labels on every move: the text is read again only
  // when the page's text has changed, when visual mode starts, or after a while (for what a mutation observer doesn't
  // see: style that hides text, text inside shadow roots). Reading a large page's text walks every element of it,
  // half a second on a page of 25,000 elements.
  const PAGE_TEXT_TTL_MS = 20000;
  let pageTextGeneration = 0;
  let pageTextObserver = null;
  let pageTextCached = null;

  function cachedPageText(rootNode) {
    if (!pageTextObserver && typeof MutationObserver === "function") {
      pageTextObserver = new MutationObserver(() => {
        pageTextGeneration++;
      });
      pageTextObserver.observe(document, { subtree: true, childList: true, characterData: true });
    }
    const key = rootNode || document;
    const now = performance.now();
    const hit = pageTextCached;
    if (hit && hit.key === key && hit.generation === pageTextGeneration && now - hit.at < PAGE_TEXT_TTL_MS) {
      return hit.page;
    }
    const page = new PageText(rootNode);
    pageTextCached = { key, page, generation: pageTextGeneration, at: now };
    return page;
  }

  class PageText {
    constructor(rootNode) {
      this.nodes = [];
      this.bases = [];
      this.index = new Map();
      const blocks = new Map();
      const blockOf = element => {
        if (!blocks.has(element)) {
          const display = getComputedStyle(element).display;
          const inline = display.startsWith("inline") || display === "contents";
          const parent = composedParent(element);
          blocks.set(element, inline && parent ? blockOf(parent) : element);
        }
        return blocks.get(element);
      };
      const visible = new Map();
      const ancVisible = new Map();
      let previousBlock = null;
      const parts = [];
      let length = 0;
      const walkRoot = rootNode
        ? rootNode === document
          ? document.body || document.documentElement
          : rootNode
        : document.body || document.documentElement;
      const iter = rootNode ? rootTextNodes(walkRoot) : deepTextNodes(walkRoot);
      for (const node of iter) {
        const parent = composedParent(node);
        if (!node.data || !parent || !isTextRendered(parent, visible, ancVisible) || !node.data.trim()) continue;
        const block = blockOf(parent);
        if (previousBlock && block !== previousBlock) {
          parts.push("\n");
          length++;
        }
        previousBlock = block;
        this.index.set(node, this.nodes.length);
        this.nodes.push(node);
        this.bases.push(length);
        // Source whitespace shows as a space; the length stays, so offsets stay the nodes' own.
        parts.push(node.data.replace(/[\n\r\t]/g, " "));
        length += node.data.length;
        if (length > MAX_TEXT_LENGTH) break;
      }
      this.text = parts.join("");
    }

    // The first node index for which `test` holds, given it holds for every node after it.
    firstIndex(test) {
      let low = 0;
      let high = this.nodes.length;
      while (low < high) {
        const middle = (low + high) >> 1;
        if (test(this.nodes[middle], middle)) high = middle;
        else low = middle + 1;
      }
      return low;
    }

    offsetOf(node, offset) {
      const index = this.index.get(node);
      if (index !== undefined) return this.bases[index] + Math.min(offset, node.data.length);
      const point = document.createRange();
      point.setStart(node, offset);
      point.collapse(true);
      const next = this.firstIndex(text => {
        try {
          return point.comparePoint(text, 0) >= 0;
        } catch (_) {
          return false;
        }
      });
      return next === this.nodes.length ? this.text.length : this.bases[next];
    }

    // A position between two blocks belongs to the block after it for a start, the one before it for an end.
    pointAt(offset, side) {
      if (!this.nodes.length) return null;
      let index = this.firstIndex((_, i) => this.bases[i] > offset) - 1;
      index = Math.max(index, 0);
      const node = this.nodes[index];
      const inside = offset - this.bases[index];
      if (inside <= node.data.length) {
        if (side === "end" && inside === 0 && index > 0) {
          const prev = this.nodes[index - 1];
          if (this.bases[index - 1] + prev.data.length === offset) {
            return { node: prev, offset: prev.data.length };
          }
        }
        if (side === "start" && inside === node.data.length && this.nodes[index + 1]) {
          return { node: this.nodes[index + 1], offset: 0 };
        }
        return { node, offset: Math.max(inside, 0) };
      }
      return side === "start" && this.nodes[index + 1]
        ? { node: this.nodes[index + 1], offset: 0 }
        : { node, offset: node.data.length };
    }

    elementRange(element) {
      let first = -1;
      let last = -1;
      for (let i = 0; i < this.nodes.length; i++) {
        if (composedContains(element, this.nodes[i])) {
          if (first === -1) first = i;
          last = i;
        } else if (first !== -1) {
          break;
        }
      }
      if (first === -1) return null;
      return { start: this.bases[first], end: this.bases[last] + this.nodes[last].data.length };
    }
  }

  // ---------------------------------------------------------------------------------------------------------------
  // Text objects: `a` or `i` with brackets, quotes, words, sentences, paragraphs and separators
  // ---------------------------------------------------------------------------------------------------------------

  const SEARCH_LINES = 50;
  const BRACKETS = {
    "(": ["(", ")"],
    ")": ["(", ")"],
    b: ["(", ")"],
    "[": ["[", "]"],
    "]": ["[", "]"],
    "{": ["{", "}"],
    "}": ["{", "}"],
    B: ["{", "}"],
    "<": ["<", ">"],
    ">": ["<", ">"],
  };
  // Quotes close with themselves, or with their curly twin.
  const QUOTES = {
    '"': ['"', "“", "”"],
    "'": ["'", "‘", "’"],
    "`": ["`", "`", "`"],
  };
  const SEPARATORS = "_.,;:+-=~|/\\&$#";
  const OBJECT_KEYS = new Set([
    ...Object.keys(BRACKETS),
    ...Object.keys(QUOTES),
    "q",
    "w",
    "W",
    "e",
    "d",
    "s",
    "p",
    "t",
    "g",
    ...SEPARATORS,
  ]);

  function unicodeRegex(source, fallback) {
    try {
      return new RegExp(source, "gu");
    } catch (_) {
      return fallback;
    }
  }
  const OBJECT_WORD = unicodeRegex("[\\p{L}\\p{N}_]+", /[A-Za-z0-9_À-￿]+/g);
  const NON_BLANK = /\S+/g;
  const SUBWORD = unicodeRegex("[\\p{Lu}]?[\\p{Ll}]+|[\\p{Lu}]+(?![\\p{Ll}])|\\p{N}+", /[A-Z]?[a-z]+|[A-Z]+(?![a-z])|\d+/g);
  const DIGITS = /\d+/g;
  const SENTENCE = /[^.!?]*[^\s.!?][.!?]*\s*/g;
  const LETTER = unicodeRegex("\\p{L}", /[A-Za-zÀ-￿]/g);

  function isLetter(char) {
    LETTER.lastIndex = 0;
    return !!char && LETTER.test(char);
  }

  function lineStarts(text) {
    const starts = [0];
    for (let i = text.indexOf("\n"); i !== -1; i = text.indexOf("\n", i + 1)) starts.push(i + 1);
    return starts;
  }

  function lines(text) {
    const starts = lineStarts(text);
    return starts.map((start, i) => ({
      start,
      text: text.slice(start, (starts[i + 1] === undefined ? text.length + 1 : starts[i + 1]) - 1),
    }));
  }

  function spansPerLine(text, pattern, toRange) {
    const found = [];
    for (const line of lines(text)) {
      pattern.lastIndex = 0;
      for (const match of line.text.matchAll(pattern)) found.push(toRange(match, line.start));
    }
    return found;
  }

  const span = (match, start) => ({ start: start + match.index, end: start + match.index + match[0].length });

  function bracketPairs(text, open, close) {
    const pairs = [];
    const stack = [];
    for (let i = 0; i < text.length; i++) {
      if (text[i] === open) stack.push(i);
      else if (text[i] === close && stack.length) pairs.push({ open: stack.pop(), close: i });
    }
    return pairs;
  }

  function quotePairs(text, kind) {
    const [straight, opening, closing] = QUOTES[kind];
    const pairs = [];
    for (const line of lines(text)) {
      let open = null;
      for (let i = 0; i < line.text.length; i++) {
        const char = line.text[i];
        if (char === straight) {
          // The apostrophe of "don't" is no quote.
          if (kind === "'" && isLetter(line.text[i - 1]) && isLetter(line.text[i + 1])) continue;
          if (open === null) {
            open = i;
          } else {
            pairs.push({ open: line.start + open, close: line.start + i });
            open = null;
          }
        } else if (char === opening) {
          open = i;
        } else if (char === closing && open !== null) {
          pairs.push({ open: line.start + open, close: line.start + i });
          open = null;
        }
      }
    }
    return pairs;
  }

  // `a` takes the blanks after a word, or the ones before it at the end of a line.
  function withTrailing(text, ranges, inner) {
    if (inner) return ranges;
    return ranges.map(range => {
      let end = range.end;
      while (text[end] === " ") end++;
      if (end > range.end) return { start: range.start, end };
      let start = range.start;
      while (text[start - 1] === " ") start--;
      return { start, end: range.end };
    });
  }

  function candidates(text, key, kind) {
    const inner = kind === "i";
    const pairRanges = pairs =>
      pairs
        .map(({ open, close }) => (inner ? { start: open + 1, end: close } : { start: open, end: close + 1 }))
        .filter(range => range.end > range.start);
    if (key === "b") {
      return pairRanges([
        ...bracketPairs(text, "(", ")"),
        ...bracketPairs(text, "[", "]"),
        ...bracketPairs(text, "{", "}"),
      ]);
    }
    if (BRACKETS[key]) return pairRanges(bracketPairs(text, BRACKETS[key][0], BRACKETS[key][1]));
    if (QUOTES[key]) return pairRanges(quotePairs(text, key));
    if (key === "q") return Object.keys(QUOTES).flatMap(each => pairRanges(quotePairs(text, each)));
    if (SEPARATORS.includes(key)) {
      // Between two of the character on a line; `a` takes the right one too.
      return lines(text).flatMap(line => {
        const found = [];
        let previous = -1;
        for (let i = 0; i < line.text.length; i++) {
          if (line.text[i] !== key) continue;
          if (previous !== -1) found.push({ start: line.start + previous + 1, end: line.start + i + (inner ? 0 : 1) });
          previous = i;
        }
        return found.filter(range => range.end > range.start);
      });
    }
    switch (key) {
      case "w":
        return withTrailing(text, spansPerLine(text, OBJECT_WORD, span), inner);
      case "W":
        return withTrailing(text, spansPerLine(text, NON_BLANK, span), inner);
      case "e":
        // A part of a name, with the `_` or `-` that joins it to the next.
        return spansPerLine(text, SUBWORD, span).map(range =>
          inner || !"_-".includes(text[range.end] || "x") ? range : { start: range.start, end: range.end + 1 }
        );
      case "d":
        return spansPerLine(text, DIGITS, span);
      case "s":
        return spansPerLine(text, SENTENCE, (match, start) => ({
          start: start + match.index,
          end: start + match.index + (inner ? match[0].trimEnd().length : match[0].length),
        }));
      case "p":
        return lines(text)
          .map(line => ({ start: line.start, end: line.start + line.text.length }))
          .filter(range => range.end > range.start);
      case "g":
        return [
          inner ? { start: text.length - text.trimStart().length, end: text.trimEnd().length } : { start: 0, end: text.length },
        ].filter(range => range.end > range.start);
    }
    return [];
  }

  // For a caret, the smallest candidate that covers it, else the next one; for a selection, the smallest that holds
  // it and is bigger. `next` (`an`/`in`) walks forward to the next object; `last` (`al`/`il`) walks backward.
  function chooseRange(ranges, selection, scope) {
    const size = range => range.end - range.start;
    if (scope === "next") {
      const collapsed = selection.start === selection.end;
      const after = ranges
        .filter(range => (collapsed ? range.start > selection.start : range.start >= selection.end))
        .sort((a, b) => a.start - b.start || size(a) - size(b));
      return after[0] || null;
    }
    if (scope === "last") {
      const before = ranges
        .filter(range => range.end <= selection.start && (range.start !== selection.start || range.end !== selection.end))
        .sort((a, b) => b.end - a.end || size(a) - size(b));
      if (before.length) return before[0];
      const earlier = ranges
        .filter(range => range.start < selection.start)
        .sort((a, b) => b.start - a.start || size(a) - size(b));
      return earlier[0] || null;
    }
    const collapsed = selection.start === selection.end;
    const containing = ranges
      .filter(range =>
        collapsed
          ? range.start <= selection.start && selection.start < range.end
          : range.start <= selection.start && selection.end <= range.end && size(range) > selection.end - selection.start
      )
      .sort((a, b) => size(a) - size(b));
    if (containing.length) return containing[0];
    if (!collapsed) return null;
    const next = ranges
      .filter(range => range.start >= selection.start)
      .sort((a, b) => a.start - b.start || size(a) - size(b));
    return next[0] || null;
  }

  function findTextObject(text, kind, key, selection, times, scope) {
    if (!OBJECT_KEYS.has(key) || (kind !== "a" && kind !== "i")) return null;
    // Only the lines near the selection: an unmatched bracket would otherwise pair with one a page away.
    const starts = lineStarts(text);
    const lineOf = offset => {
      let line = 0;
      while (line + 1 < starts.length && starts[line + 1] <= offset) line++;
      return line;
    };
    const first = Math.max(0, lineOf(selection.start) - SEARCH_LINES);
    const last = Math.min(starts.length - 1, lineOf(selection.end) + SEARCH_LINES);
    const from = key === "g" ? 0 : starts[first];
    const to = key === "g" || starts[last + 1] === undefined ? text.length : starts[last + 1];
    const slice = text.slice(from, to);
    let current = { start: selection.start - from, end: selection.end - from };
    let result = null;
    const all = candidates(slice, key, kind);
    for (let i = 0; i < times; i++) {
      const range = chooseRange(all, current, scope || "cover_or_next");
      if (!range) break;
      result = range;
      current = range;
    }
    return result && { start: result.start + from, end: result.end + from };
  }

  // Where a paragraph motion goes: the end of the paragraph it is in (or the start going back), and from there the
  // next one's.
  function paragraphEdge(text, offset, forward) {
    const start = offset > 0 ? text.lastIndexOf("\n", offset - 1) + 1 : 0;
    let end = text.indexOf("\n", offset);
    if (end === -1) end = text.length;
    if (forward) {
      if (offset < end) return { offset: end, side: "end" };
      const next = text.indexOf("\n", end + 1);
      return end >= text.length
        ? { offset: text.length, side: "end" }
        : { offset: next === -1 ? text.length : next, side: "end" };
    }
    if (offset > start) return { offset: start, side: "start" };
    return start === 0 ? { offset: 0, side: "start" } : { offset: text.lastIndexOf("\n", start - 2) + 1, side: "start" };
  }

  // ---------------------------------------------------------------------------------------------------------------
  // Scrolling the right element & explicit scroll-area focus (`zs`, `zz`, `zl`, `[z`, `]z`)
  // ---------------------------------------------------------------------------------------------------------------

  const SCROLLABLE_OVERFLOW = new Set(["auto", "scroll", "overlay"]);
  const MIN_SCROLL_ROOM = 8;
  const MIN_SCROLLER_WIDTH = 40;
  const MIN_SCROLLER_HEIGHT = 28;
  const MIN_SCROLLER_MAIN_AXIS = 48;
  let largestScroller = null;

  let pinnedElement = null;
  let pinnedFrame = null;
  let lastPinnedElement = null;
  let lastPinnedFrame = null;
  let lastReportedPinnedRect = null;
  let pinnedListenersAttached = false;
  let scrollerMap = new Map();
  let scrollerIds = new WeakMap();
  let nextScrollerId = 1;

  function deref(ref) {
    return ref && typeof ref.deref === "function" ? ref.deref() : ref;
  }

  function makeWeak(el) {
    return el ? (typeof WeakRef === "function" ? new WeakRef(el) : el) : null;
  }

  function scrollerIdOf(element) {
    let id = scrollerIds.get(element);
    if (!id) {
      id = "sc" + nextScrollerId++;
      scrollerIds.set(element, id);
    }
    return id;
  }

  function canScroll(element, vertical) {
    const room = vertical ? element.scrollHeight - element.clientHeight : element.scrollWidth - element.clientWidth;
    if (room <= 1) return false;
    if (element === document.scrollingElement) return true;
    const style = getComputedStyle(element);
    return SCROLLABLE_OVERFLOW.has(vertical ? style.overflowY : style.overflowX);
  }

  function scrollerAxis(element, allowRoot) {
    if (!element || element.nodeType !== 1 || !element.isConnected) return null;
    const isRoot = element === document.scrollingElement || element === document.documentElement || element === document.body;
    if (isRoot && !allowRoot) return null;
    const style = getComputedStyle(element);
    if (!style) return null;
    const yRoom = element.scrollHeight - (element === document.scrollingElement ? innerHeight : element.clientHeight);
    const xRoom = element.scrollWidth - (element === document.scrollingElement ? innerWidth : element.clientWidth);
    const canY = yRoom >= MIN_SCROLL_ROOM && (element === document.scrollingElement || SCROLLABLE_OVERFLOW.has(style.overflowY));
    const canX = xRoom >= MIN_SCROLL_ROOM && (element === document.scrollingElement || SCROLLABLE_OVERFLOW.has(style.overflowX));
    if (canY && canX) return "xy";
    if (canY) return "y";
    if (canX) return "x";
    return null;
  }

  function isScrollerVisible(element) {
    if (!element || !element.isConnected) return false;
    if (element === document.scrollingElement) return true;
    if (!isRendered(element)) return false;
    const style = getComputedStyle(element);
    if (!style) return false;
    if (style.visibility === "hidden" || style.visibility === "collapse") return false;
    if (parseFloat(style.opacity) < 0.05) return false;
    return true;
  }

  function visibleScrollerRect(element, clips) {
    if (!element || !element.isConnected) return null;
    if (element === document.scrollingElement) {
      if (innerWidth < MIN_SCROLLER_WIDTH || innerHeight < MIN_SCROLLER_HEIGHT) return null;
      return { left: 0, top: 0, right: innerWidth, bottom: innerHeight, x: 0, y: 0, width: innerWidth, height: innerHeight };
    }
    const raw = element.getBoundingClientRect();
    if (!raw || raw.width <= 0 || raw.height <= 0) return null;
    const clip = clips ? clippedRect(element, clips) : clippedRect(element, new Map());
    const left = Math.max(0, raw.left, clip.left);
    const top = Math.max(0, raw.top, clip.top);
    const right = Math.min(innerWidth, raw.right, clip.right);
    const bottom = Math.min(innerHeight, raw.bottom, clip.bottom);
    const width = right - left;
    const height = bottom - top;
    if (width <= 1 || height <= 1) return null;
    return { left, top, right, bottom, x: left, y: top, width, height };
  }

  function scrollerUncovered(element, rect) {
    if (element === document.scrollingElement) return true;
    const probes = [
      [0.5, 0.5],
      [0.25, 0.25],
      [0.75, 0.25],
      [0.25, 0.75],
      [0.75, 0.75],
    ];
    for (const [fx, fy] of probes) {
      const px = Math.min(innerWidth - 1, Math.max(0, rect.left + rect.width * fx));
      const py = Math.min(innerHeight - 1, Math.max(0, rect.top + rect.height * fy));
      const hit = deepElementFromPoint(px, py);
      if (!hit || hit === element || composedContains(element, hit) || !coveredBy(hit, element)) {
        return true;
      }
    }
    return false;
  }

  function describeScroller(element, rect) {
    if (!element) return "region";
    if (element === document.scrollingElement) return window.top === window ? "page" : "embedded frame";
    const clean = text =>
      String(text || "")
        .replace(/\s+/g, " ")
        .trim()
        .slice(0, 28);
    const ariaLabel = clean(element.getAttribute && element.getAttribute("aria-label"));
    if (ariaLabel) return ariaLabel;
    const labelledBy = element.getAttribute && element.getAttribute("aria-labelledby");
    if (labelledBy) {
      const ids = labelledBy.trim().split(/\s+/);
      const parts = [];
      for (const id of ids) {
        const ref = document.getElementById(id);
        if (ref && ref.textContent) parts.push(ref.textContent);
      }
      const joined = clean(parts.join(" "));
      if (joined) return joined;
    }
    const role = ((element.getAttribute && element.getAttribute("role")) || "").toLowerCase();
    const tag = (element.localName || "").toLowerCase();
    if (
      tag === "dialog" ||
      role === "dialog" ||
      role === "alertdialog" ||
      (element.getAttribute && element.getAttribute("aria-modal") === "true")
    ) {
      return "dialog";
    }
    if (tag === "aside" || role === "complementary") return "sidebar";
    if (tag === "nav" || role === "navigation") return "navigation";
    if (tag === "main" || role === "main") return "main content";
    if (tag === "pre" || tag === "code") return "code block";
    if (tag === "table" || role === "table" || role === "grid" || role === "treegrid") return "table";
    if (tag === "textarea") return "text area";
    if (role === "listbox" || role === "menu" || role === "tree") return "list";
    if (rect) {
      if (rect.height >= innerHeight * 0.45 && rect.width <= innerWidth * 0.42) {
        if (rect.left <= 48) return "left panel";
        if (rect.right >= innerWidth - 48) return "right panel";
      }
      if (rect.width >= innerWidth * 0.5 && rect.height <= innerHeight * 0.42 && rect.bottom >= innerHeight - 48) {
        return "bottom panel";
      }
    }
    return "region";
  }

  function axisCovers(innerAxis, outerAxis) {
    if (innerAxis === outerAxis || innerAxis === "xy") return true;
    return false;
  }

  function rectsNearlySame(a, b) {
    return (
      Math.abs(a.left - b.left) <= 8 &&
      Math.abs(a.top - b.top) <= 8 &&
      Math.abs(a.right - b.right) <= 8 &&
      Math.abs(a.bottom - b.bottom) <= 8
    );
  }

  function rectsDiffer(a, b) {
    if (!a || !b) return a !== b;
    return (
      Math.abs(a.x - b.x) >= 1 ||
      Math.abs(a.y - b.y) >= 1 ||
      Math.abs(a.width - b.width) >= 1 ||
      Math.abs(a.height - b.height) >= 1
    );
  }

  function activePinnedElement() {
    const el = deref(pinnedElement);
    if (!el || !el.isConnected) return null;
    return el;
  }

  function hasPinnedScroller() {
    return !!(activePinnedElement() || (pinnedFrame && pinnedFrame.isConnected));
  }

  function onOutsidePinnedPointerOrWheel(event) {
    if (!hasPinnedScroller()) {
      syncPinnedListeners();
      return;
    }
    const path = typeof event.composedPath === "function" ? event.composedPath() : [event.target];
    const el = activePinnedElement();
    if (el) {
      for (const node of path) {
        if (node === el || (node && node.nodeType === 1 && composedContains(el, node))) return;
      }
      clearPinnedScroller("auto_clear", true);
      return;
    }
    if (pinnedFrame && pinnedFrame.isConnected) {
      for (const node of path) {
        if (node === pinnedFrame) return;
      }
      clearPinnedScroller("auto_clear", true);
    }
  }

  function syncPinnedListeners() {
    if (window.top !== window) return;
    const need = hasPinnedScroller();
    if (need === pinnedListenersAttached) return;
    pinnedListenersAttached = need;
    for (const type of ["pointerdown", "wheel"]) {
      if (need) window.addEventListener(type, onOutsidePinnedPointerOrWheel, { capture: true, passive: true });
      else window.removeEventListener(type, onOutsidePinnedPointerOrWheel, { capture: true });
    }
  }

  function clearPinnedScroller(reason, emitEvent) {
    const prevEl = activePinnedElement();
    const prevFrame = pinnedFrame && pinnedFrame.isConnected ? pinnedFrame : null;
    if (prevEl) {
      lastPinnedElement = makeWeak(prevEl);
      lastPinnedFrame = null;
    } else if (prevFrame) {
      lastPinnedFrame = prevFrame;
      lastPinnedElement = null;
    }
    pinnedElement = null;
    pinnedFrame = null;
    lastReportedPinnedRect = null;
    syncPinnedListeners();
    if (prevFrame) {
      evalInFrame(prevFrame, { op: "frame_clear_pinned" });
    }
    const payload = {
      kind: "scroll_focus",
      active: false,
      rect: null,
      axis: null,
      label: null,
      reason: reason || "reset",
    };
    if (emitEvent && window.top === window) postEvent(payload);
    return payload;
  }

  function pinLocalScroller(element, reason) {
    if (pinnedFrame && pinnedFrame.isConnected) {
      evalInFrame(pinnedFrame, { op: "frame_clear_pinned" });
    }
    pinnedFrame = null;
    pinnedElement = makeWeak(element);
    lastPinnedElement = makeWeak(element);
    lastPinnedFrame = null;
    const allowRoot = window.top !== window;
    const rect = visibleScrollerRect(element, null);
    const axis = scrollerAxis(element, allowRoot) || (canScroll(element, true) ? "y" : "x");
    const label = describeScroller(element, rect);
    const plain = rect ? plainRect(rect) : null;
    lastReportedPinnedRect = plain;
    syncPinnedListeners();
    return {
      kind: "scroll_focus",
      active: true,
      rect: plain,
      axis,
      label,
      reason: reason || "lock",
    };
  }

  function localScrollerEntries(includeRoot) {
    const clips = new Map();
    const raw = [];
    const allowRoot = !!includeRoot;
    const currentPinned = activePinnedElement();

    if (allowRoot && document.scrollingElement) {
      const rootEl = document.scrollingElement;
      const axis = scrollerAxis(rootEl, true);
      const rect = axis ? visibleScrollerRect(rootEl, clips) : null;
      if (axis && rect) {
        const id = scrollerIdOf(rootEl);
        scrollerMap.set(id, rootEl);
        raw.push({
          id,
          frame: null,
          element: rootEl,
          childId: null,
          rect,
          axis,
          label: describeScroller(rootEl, rect),
          active: currentPinned === rootEl,
        });
      }
    }

    if (document.body) {
      for (const element of deepElements(document.body)) {
        if (element.localName === "input") continue;
        const axis = scrollerAxis(element, false);
        if (!axis) continue;
        if (!isScrollerVisible(element)) continue;
        const rect = visibleScrollerRect(element, clips);
        if (!rect) continue;
        if (rect.width < MIN_SCROLLER_WIDTH || rect.height < MIN_SCROLLER_HEIGHT) continue;
        if (axis !== "x" && rect.height < MIN_SCROLLER_MAIN_AXIS) continue;
        if (axis === "x" && rect.width < MIN_SCROLLER_MAIN_AXIS) continue;
        if (!scrollerUncovered(element, rect)) continue;
        const id = scrollerIdOf(element);
        scrollerMap.set(id, element);
        raw.push({
          id,
          frame: null,
          element,
          childId: null,
          rect,
          axis,
          label: describeScroller(element, rect),
          active: currentPinned === element,
        });
      }
    }

    // Drop redundant outer wrappers whose clipped box matches an inner scroller covering the same axis.
    return raw.filter((candidate, idx) => {
      if (candidate.element === document.scrollingElement) return true;
      for (let j = 0; j < raw.length; j++) {
        if (j === idx) continue;
        const other = raw[j];
        if (
          other.element &&
          composedContains(candidate.element, other.element) &&
          rectsNearlySame(candidate.rect, other.rect) &&
          axisCovers(other.axis, candidate.axis)
        ) {
          return false;
        }
      }
      return true;
    });
  }

  async function allScrollerEntries() {
    scrollerMap = new Map();
    const entries = localScrollerEntries(window.top !== window);
    const frameBatches = await Promise.all(
      visibleFrames().map(async frame => ({
        frame,
        box: frameBox(frame),
        sub: await evalInFrame(frame, { op: "frame_scrollers" }),
      }))
    );
    for (const { frame, box, sub } of frameBatches) {
      if (!sub || !Array.isArray(sub.scrollers)) continue;
      const prefix = frameId(frame) + "/";
      const frameTitle =
        ((frame.getAttribute && (frame.getAttribute("aria-label") || frame.getAttribute("title"))) || "").trim().slice(0, 28);
      for (const item of sub.scrollers) {
        const mapped = fromFrame(box, item.rect);
        const left = Math.max(0, mapped.left);
        const top = Math.max(0, mapped.top);
        const right = Math.min(innerWidth, mapped.right);
        const bottom = Math.min(innerHeight, mapped.bottom);
        const width = right - left;
        const height = bottom - top;
        if (width < MIN_SCROLLER_WIDTH || height < MIN_SCROLLER_HEIGHT) continue;
        const clamped = { left, top, right, bottom, x: left, y: top, width, height };
        if (!uncoveredInFrame(frame, box, clamped)) continue;
        const label =
          item.label === "embedded frame" && frameTitle ? frameTitle : item.label || frameTitle || "embedded frame";
        entries.push({
          id: prefix + item.id,
          frame,
          element: null,
          childId: item.id,
          rect: clamped,
          axis: item.axis || "y",
          label,
          active: pinnedFrame === frame && !!item.active,
        });
      }
    }
    return entries.sort((a, b) =>
      Math.abs(a.rect.top - b.rect.top) > ROW_TOLERANCE ? a.rect.top - b.rect.top : a.rect.left - b.rect.left
    );
  }

  async function focusScrollerEntry(entry, reason) {
    if (!entry) return { kind: "scroll_focus", active: false, reason: "none" };
    if (!entry.frame) {
      if (!entry.element || !entry.element.isConnected) return { kind: "scroll_focus", active: false, reason: "none" };
      return pinLocalScroller(entry.element, reason || "lock");
    }
    if (!entry.frame.isConnected) return { kind: "scroll_focus", active: false, reason: "none" };
    if (pinnedFrame && pinnedFrame !== entry.frame && pinnedFrame.isConnected) {
      evalInFrame(pinnedFrame, { op: "frame_clear_pinned" });
    }
    pinnedElement = null;
    pinnedFrame = entry.frame;
    lastPinnedElement = null;
    lastPinnedFrame = entry.frame;
    const sub = await evalInFrame(entry.frame, { op: "frame_focus_scroller", id: entry.childId });
    const box = frameBox(entry.frame);
    const mapped = sub && sub.rect ? fromFrame(box, sub.rect) : entry.rect;
    const plain = {
      x: Math.max(0, mapped.left),
      y: Math.max(0, mapped.top),
      width: Math.max(0, Math.min(innerWidth, mapped.right) - Math.max(0, mapped.left)),
      height: Math.max(0, Math.min(innerHeight, mapped.bottom) - Math.max(0, mapped.top)),
    };
    lastReportedPinnedRect = plain;
    syncPinnedListeners();
    return {
      kind: "scroll_focus",
      active: true,
      rect: plain,
      axis: (sub && sub.axis) || entry.axis || "y",
      label: entry.label || (sub && sub.label) || "embedded frame",
      reason: reason || "lock",
    };
  }

  async function scrollerTargets() {
    const entries = await allScrollerEntries();
    const offered = new Map();
    const from = center();
    const targets = [];
    for (const entry of entries) {
      if (entry.frame) {
        offered.set(entry.id, { frame: entry.frame, childId: entry.childId, isScroller: true, label: entry.label });
      } else {
        offered.set(entry.id, { scroller: entry.element });
      }
      targets.push(
        target(entry.id, entry.rect, "scroller", {
          distance: distance(entry.rect, from),
          axis: entry.axis,
          active: entry.active,
        })
      );
    }
    pickable = offered;
    return targets;
  }

  // `zs`: mirrors `i` (`inputChoose`) — a count locks straight to the count-th area, 1 area toggles straight to it,
  // and several areas are labeled at once.
  async function scrollChoose(count) {
    const entries = await allScrollerEntries();
    if (count !== null && count !== undefined) {
      if (!entries.length) return { kind: "scroll_focus", active: false, reason: "none" };
      const chosen = entries[Math.min(Math.max(count, 1), entries.length) - 1];
      return focusScrollerEntry(chosen, "lock");
    }
    if (entries.length === 0) {
      if (hasPinnedScroller()) return clearPinnedScroller("reset", false);
      return { kind: "scroll_focus", active: false, reason: "none" };
    }
    if (entries.length === 1) {
      if (entries[0].active) return clearPinnedScroller("reset", false);
      return focusScrollerEntry(entries[0], "lock");
    }
    const offered = new Map();
    const from = center();
    const targets = [];
    for (const entry of entries) {
      if (entry.frame) {
        offered.set(entry.id, { frame: entry.frame, childId: entry.childId, isScroller: true, label: entry.label });
      } else {
        offered.set(entry.id, { scroller: entry.element });
      }
      targets.push(
        target(entry.id, entry.rect, "scroller", {
          distance: distance(entry.rect, from),
          axis: entry.axis,
          active: entry.active,
        })
      );
    }
    pickable = offered;
    return {
      kind: "targets",
      jump: "scrollers",
      pattern: "",
      targets,
      viewport: [innerWidth, innerHeight],
    };
  }

  // `zl`: jump back to the last focused scroll area (mirrors `gi`).
  async function scrollLast(count) {
    if (lastPinnedFrame && lastPinnedFrame.isConnected) {
      const sub = await evalInFrame(lastPinnedFrame, { op: "frame_focus_last_scroller" });
      if (sub && sub.active && sub.rect) {
        const box = frameBox(lastPinnedFrame);
        const mapped = fromFrame(box, sub.rect);
        const plain = {
          x: Math.max(0, mapped.left),
          y: Math.max(0, mapped.top),
          width: Math.max(0, Math.min(innerWidth, mapped.right) - Math.max(0, mapped.left)),
          height: Math.max(0, Math.min(innerHeight, mapped.bottom) - Math.max(0, mapped.top)),
        };
        if (plain.width >= MIN_SCROLLER_WIDTH && plain.height >= MIN_SCROLLER_HEIGHT) {
          pinnedElement = null;
          pinnedFrame = lastPinnedFrame;
          lastReportedPinnedRect = plain;
          syncPinnedListeners();
          return {
            kind: "scroll_focus",
            active: true,
            rect: plain,
            axis: sub.axis || "y",
            label: sub.label || "embedded frame",
            reason: "lock",
          };
        }
      }
    }
    const last = deref(lastPinnedElement);
    if (last && last.isConnected && isScrollerVisible(last) && scrollerAxis(last, window.top !== window)) {
      const rect = visibleScrollerRect(last, null);
      if (rect && rect.width >= MIN_SCROLLER_WIDTH && rect.height >= MIN_SCROLLER_HEIGHT) {
        return pinLocalScroller(last, "lock");
      }
    }
    const entries = await allScrollerEntries();
    if (!entries.length) return { kind: "scroll_focus", active: false, reason: "none" };
    return focusScrollerEntry(entries[Math.min(Math.max(count || 1, 1), entries.length) - 1], "lock");
  }

  // `]z` / `[z`: cycle visible scroll areas in reading order (mirrors `]i` / `[i`).
  async function scrollStep(offset) {
    const entries = await allScrollerEntries();
    if (!entries.length) return { kind: "scroll_focus", active: false, reason: "none" };
    const current = entries.findIndex(entry => entry.active);
    const index = current === -1 ? (offset > 0 ? offset - 1 : offset) : current + offset;
    const chosen = entries[((index % entries.length) + entries.length) % entries.length];
    return focusScrollerEntry(chosen, "lock");
  }

  function scrollReset() {
    if (!hasPinnedScroller()) {
      return { kind: "scroll_focus", active: false, rect: null, axis: null, label: null, reason: "already_page" };
    }
    return clearPinnedScroller("reset", false);
  }

  async function syncPinnedScrollFocus() {
    if (window.top !== window || !hasPinnedScroller()) return;
    const el = activePinnedElement();
    if (el) {
      if (!isScrollerVisible(el) || !scrollerAxis(el, false)) {
        clearPinnedScroller("auto_clear", true);
        return;
      }
      const rect = visibleScrollerRect(el, null);
      if (!rect) {
        clearPinnedScroller("auto_clear", true);
        return;
      }
      const plain = plainRect(rect);
      if (rectsDiffer(plain, lastReportedPinnedRect)) {
        lastReportedPinnedRect = plain;
        postEvent({
          kind: "scroll_focus",
          active: true,
          rect: plain,
          axis: scrollerAxis(el, false) || "y",
          label: describeScroller(el, rect),
          reason: "sync",
        });
      }
      return;
    }
    if (pinnedFrame && pinnedFrame.isConnected) {
      if (!frameVisible(pinnedFrame)) {
        clearPinnedScroller("auto_clear", true);
        return;
      }
      const sub = await evalInFrame(pinnedFrame, { op: "frame_pinned_rect" });
      if (!sub || !sub.active || !sub.rect) {
        clearPinnedScroller("auto_clear", true);
        return;
      }
      const box = frameBox(pinnedFrame);
      const mapped = fromFrame(box, sub.rect);
      const left = Math.max(0, mapped.left);
      const top = Math.max(0, mapped.top);
      const right = Math.min(innerWidth, mapped.right);
      const bottom = Math.min(innerHeight, mapped.bottom);
      if (right - left <= 1 || bottom - top <= 1) {
        clearPinnedScroller("auto_clear", true);
        return;
      }
      const plain = { x: left, y: top, width: right - left, height: bottom - top };
      if (rectsDiffer(plain, lastReportedPinnedRect)) {
        lastReportedPinnedRect = plain;
        postEvent({
          kind: "scroll_focus",
          active: true,
          rect: plain,
          axis: sub.axis || "y",
          label: sub.label || "embedded frame",
          reason: "sync",
        });
      }
    }
  }

  // The element a page scrolls in when its document does not, like a web app's main pane. Found once per document.
  function largestScrollable(vertical) {
    const cached = largestScroller && largestScroller.deref ? largestScroller.deref() : largestScroller;
    if (cached && cached.isConnected && canScroll(cached, vertical)) return cached;
    let best = null;
    let bestArea = 0;
    if (document.body) {
      for (const element of deepElements(document.body)) {
        const area = element.clientWidth * element.clientHeight;
        if (area > bestArea && canScroll(element, vertical)) {
          best = element;
          bestArea = area;
        }
      }
    }
    if (best) largestScroller = typeof WeakRef === "function" ? new WeakRef(best) : best;
    return best;
  }

  // If a top-most modal dialog covers the center of the viewport, prefer scrolling inside it over the background page.
  function activeModalScrollTarget(vertical) {
    if (innerWidth <= 0 || innerHeight <= 0) return null;
    const hit = deepElementFromPoint(innerWidth / 2, innerHeight / 2);
    if (!hit) return null;
    let modal = null;
    for (let each = hit; each && each !== document.body; each = composedParent(each)) {
      if (each.nodeType !== 1) continue;
      const role = ((each.getAttribute && each.getAttribute("role")) || "").toLowerCase();
      if (
        (each.localName === "dialog" && each.open) ||
        (each.getAttribute && each.getAttribute("aria-modal") === "true") ||
        role === "dialog" ||
        role === "alertdialog"
      ) {
        modal = each;
        break;
      }
    }
    if (!modal) return null;
    for (let each = hit; each; each = composedParent(each)) {
      if (each.nodeType === 1 && canScroll(each, vertical)) return each;
      if (each === modal) break;
    }
    return null;
  }

  // What the focused element scrolls in, else an open modal, else the document, else the largest scroller of the page.
  function scrollTarget(vertical) {
    let element = deepActiveElement();
    while (element && element !== document.body) {
      if (element.nodeType === 1 && canScroll(element, vertical)) return element;
      element = composedParent(element);
    }
    const modalScroller = activeModalScrollTarget(vertical);
    if (modalScroller) return modalScroller;
    const root = document.scrollingElement;
    if (root && canScroll(root, vertical)) return root;
    return largestScrollable(vertical) || root;
  }

  function viewportSize(target, vertical) {
    if (target === document.scrollingElement) return vertical ? innerHeight : innerWidth;
    return vertical ? target.clientHeight : target.clientWidth;
  }

  const scrollGlides = new WeakMap();
  const GLIDE_RATE = 18;

  function cancelScrollGlide(target) {
    const state = scrollGlides.get(target);
    if (!state) return;
    if (state.rafId) cancelAnimationFrame(state.rafId);
    scrollGlides.delete(target);
  }

  function readScrollPos(target) {
    if (target === document.scrollingElement) {
      return {
        x: window.scrollX,
        y: window.scrollY,
        maxX: Math.max(0, target.scrollWidth - innerWidth),
        maxY: Math.max(0, target.scrollHeight - innerHeight),
      };
    }
    return {
      x: target.scrollLeft,
      y: target.scrollTop,
      maxX: Math.max(0, target.scrollWidth - target.clientWidth),
      maxY: Math.max(0, target.scrollHeight - target.clientHeight),
    };
  }

  function writeScrollInstant(target, x, y) {
    const scroller = target === document.scrollingElement ? window : target;
    if (typeof scroller.scrollTo === "function") {
      scroller.scrollTo({ left: x, top: y, behavior: "instant" });
    } else {
      target.scrollLeft = x;
      target.scrollTop = y;
    }
  }

  // Smooth exponential glide for locked sub-scrollers and automation-routed incremental scrolls: preserves
  // velocity and accumulates distance across held/spammed keys (whereas repeated programmatic `scrollBy({
  // behavior: "smooth" })` cancels and restarts from zero velocity on each repeat), while stopping cleanly
  // on external wheel/scrollbar input or reduced motion.
  function glideScrollTarget(target, dx, dy, absTop, instant) {
    const pos = readScrollPos(target);
    const style = getComputedStyle(target);
    const isRtl = ((style && style.direction) || "").toLowerCase() === "rtl";
    const minX = isRtl ? -pos.maxX : 0;
    let state = scrollGlides.get(target);
    if (state && (Math.abs(pos.x - state.lastSetX) > 6 || Math.abs(pos.y - state.lastSetY) > 6)) {
      cancelScrollGlide(target);
      state = null;
    }
    const baseX = state ? state.targetX : pos.x;
    const baseY = state ? state.targetY : pos.y;
    const nextTargetX = Math.max(minX, Math.min(pos.maxX, baseX + dx));
    const nextTargetY =
      absTop !== null && absTop !== undefined
        ? Math.max(0, Math.min(pos.maxY, absTop))
        : Math.max(0, Math.min(pos.maxY, baseY + dy));

    const reducedMotion =
      instant ||
      (typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches);
    if (reducedMotion || (Math.abs(nextTargetX - pos.x) < 0.5 && Math.abs(nextTargetY - pos.y) < 0.5)) {
      cancelScrollGlide(target);
      writeScrollInstant(target, nextTargetX, nextTargetY);
      return;
    }

    if (state) {
      state.targetX = nextTargetX;
      state.targetY = nextTargetY;
      return;
    }

    state = {
      posX: pos.x,
      posY: pos.y,
      targetX: nextTargetX,
      targetY: nextTargetY,
      lastTime: performance.now(),
      lastSetX: pos.x,
      lastSetY: pos.y,
      rafId: 0,
    };
    scrollGlides.set(target, state);

    const step = now => {
      const active = scrollGlides.get(target);
      if (active !== state) return;
      if (!target.isConnected) {
        scrollGlides.delete(target);
        return;
      }
      const cur = readScrollPos(target);
      if (Math.abs(cur.x - state.lastSetX) > 6 || Math.abs(cur.y - state.lastSetY) > 6) {
        scrollGlides.delete(target);
        return;
      }
      const dt = Math.min(0.05, Math.max(0.004, (now - state.lastTime) / 1000));
      state.lastTime = now;
      const alpha = 1 - Math.exp(-dt * GLIDE_RATE);
      const remX = state.targetX - state.posX;
      const remY = state.targetY - state.posY;
      const doneX = Math.abs(remX) < 0.75;
      const doneY = Math.abs(remY) < 0.75;
      state.posX = doneX ? state.targetX : state.posX + remX * alpha;
      state.posY = doneY ? state.targetY : state.posY + remY * alpha;
      writeScrollInstant(target, state.posX, state.posY);
      const after = readScrollPos(target);
      state.lastSetX = after.x;
      state.lastSetY = after.y;
      const stuckX = !doneX && Math.abs(state.posX - cur.x) >= 2 && Math.abs(after.x - cur.x) < 0.05;
      const stuckY = !doneY && Math.abs(state.posY - cur.y) >= 2 && Math.abs(after.y - cur.y) < 0.05;
      if (stuckX) {
        state.posX = after.x;
        state.targetX = after.x;
      }
      if (stuckY) {
        state.posY = after.y;
        state.targetY = after.y;
      }
      if ((doneX || stuckX) && (doneY || stuckY)) {
        scrollGlides.delete(target);
        return;
      }
      state.rafId = requestAnimationFrame(step);
    };
    state.rafId = requestAnimationFrame(step);
  }

  function applyScrollToTarget(target, request) {
    const step = 60;
    const count = Math.max(1, request.count || 1);
    const instant = request.smooth === false;
    const motion = request.motion;
    if (motion === "top" || motion === "bottom") {
      if (target === document.scrollingElement) {
        // Call `window.scrollTo` for the root scroller so `gg`/`G` runs smoothly on the compositor thread.
        cancelScrollGlide(target);
        window.scrollTo({
          top: motion === "bottom" ? target.scrollHeight : 0,
          behavior: instant ? "instant" : "smooth",
        });
      } else {
        glideScrollTarget(target, 0, 0, motion === "bottom" ? target.scrollHeight : 0, instant);
      }
      return;
    }
    const vertical = motion !== "left" && motion !== "right";
    const page = fraction => viewportSize(target, true) * fraction * count;
    const amounts = {
      down: step * count,
      up: -step * count,
      right: step * count,
      left: -step * count,
      half_page_down: page(0.5),
      half_page_up: -page(0.5),
      page_down: page(0.9),
      page_up: -page(0.9),
    };
    const amount = amounts[motion] || 0;
    glideScrollTarget(target, vertical ? 0 : amount, vertical ? amount : 0, null, instant);
  }

  async function scroll(request) {
    const motion = request.motion;
    const vertical = motion !== "left" && motion !== "right";

    // Explicit scroll-area focus (`zs`/`zl`/`[z`/`]z`) takes priority on any axis it can scroll.
    const pinnedEl = activePinnedElement();
    if (pinnedEl) {
      const rect = isScrollerVisible(pinnedEl) ? visibleScrollerRect(pinnedEl, null) : null;
      if (!rect) {
        clearPinnedScroller("auto_clear", true);
      } else if (canScroll(pinnedEl, vertical)) {
        applyScrollToTarget(pinnedEl, request);
        const plain = plainRect(rect);
        lastReportedPinnedRect = plain;
        return {
          kind: "scroll_focus",
          active: true,
          rect: plain,
          axis: scrollerAxis(pinnedEl, window.top !== window) || (vertical ? "y" : "x"),
          label: describeScroller(pinnedEl, rect),
          reason: "scroll",
        };
      }
      // Axis mismatch (e.g. pressing `<C-d>` while a horizontal-only code block is pinned): fall through to default scroll.
    } else if (pinnedFrame) {
      if (!pinnedFrame.isConnected || !frameVisible(pinnedFrame)) {
        clearPinnedScroller("auto_clear", true);
      } else {
        const sub = await evalInFrame(pinnedFrame, Object.assign({ op: "frame_scroll_pinned" }, request));
        if (sub && sub.active === false) {
          clearPinnedScroller("auto_clear", true);
        } else if (sub && sub.handled) {
          const box = frameBox(pinnedFrame);
          const mapped = sub.rect ? fromFrame(box, sub.rect) : box;
          const plain = {
            x: Math.max(0, mapped.left),
            y: Math.max(0, mapped.top),
            width: Math.max(0, Math.min(innerWidth, mapped.right) - Math.max(0, mapped.left)),
            height: Math.max(0, Math.min(innerHeight, mapped.bottom) - Math.max(0, mapped.top)),
          };
          lastReportedPinnedRect = plain;
          return {
            kind: "scroll_focus",
            active: true,
            rect: plain,
            axis: sub.axis || (vertical ? "y" : "x"),
            label: sub.label || "embedded frame",
            reason: "scroll",
          };
        }
      }
    }

    const activeEl = deepActiveElement();
    if (activeEl && (activeEl.localName === "iframe" || activeEl.localName === "frame")) {
      const sub = await evalInFrame(activeEl, Object.assign({ op: "scroll_if_able" }, request));
      if (sub && sub.scrolled) return { kind: "ok" };
    }
    const target = scrollTarget(motion === "top" || motion === "bottom" ? true : vertical);
    if (!target) return { kind: "ok" };
    applyScrollToTarget(target, request);
    return { kind: "ok" };
  }

  async function scrollIfAble(request) {
    const motion = request.motion;
    const vertical = motion !== "left" && motion !== "right";
    const target = scrollTarget(vertical);
    if (!target || !canScroll(target, vertical)) return { kind: "scroll_result", scrolled: false };
    const before = vertical ? target.scrollTop : target.scrollLeft;
    await scroll(Object.assign({}, request, { smooth: false }));
    const after = vertical ? target.scrollTop : target.scrollLeft;
    return { kind: "scroll_result", scrolled: Math.abs(after - before) > 0.5 };
  }

  // ---------------------------------------------------------------------------------------------------------------
  // Visual mode
  // ---------------------------------------------------------------------------------------------------------------

  let activeVisualFrame = null;
  let visualPreferredX = null;

  function pageForSelection(selection) {
    const anchor = (selection && (selection.anchorNode || selection.focusNode)) || null;
    const root = anchor && typeof anchor.getRootNode === "function" ? anchor.getRootNode() : null;
    const page = cachedPageText(root);
    return page.nodes.length ? page : cachedPageText(null);
  }

  function extendSelectionTo(selection, node, offset) {
    if (typeof selection.setBaseAndExtent === "function" && selection.anchorNode) {
      selection.setBaseAndExtent(selection.anchorNode, selection.anchorOffset, node, offset);
    } else {
      selection.extend(node, offset);
    }
  }

  function focusRect() {
    const selection = getSelection();
    if (!selection || !selection.focusNode) return null;
    try {
      const range = document.createRange();
      range.setStart(selection.focusNode, selection.focusOffset);
      range.collapse(true);
      const rect =
        range.getClientRects()[0] ||
        (selection.focusNode.nodeType === 1 ? selection.focusNode.getBoundingClientRect() : null);
      return rect && rect.height ? rect : null;
    } catch (_) {
      return null;
    }
  }

  function caret() {
    const rect = focusRect();
    return rect ? { x: rect.left, y: rect.top, width: 2, height: rect.height } : null;
  }

  // Scroll every scrollable ancestor from `startElement` up through shadow roots and the document (`VIS-01`).
  function revealRectInAncestors(startElement, readRect) {
    const margin = 8;
    for (
      let anc = startElement;
      anc && anc !== document.body && anc !== document.documentElement;
      anc = composedParent(anc)
    ) {
      if (anc.nodeType !== 1) continue;
      const style = getComputedStyle(anc);
      if (SCROLLABLE_OVERFLOW.has(style.overflowY) && anc.scrollHeight > anc.clientHeight + 1) {
        const rect = readRect();
        if (rect) {
          const boxTop = anc.getBoundingClientRect().top + anc.clientTop;
          const boxBottom = boxTop + anc.clientHeight;
          if (rect.top < boxTop) anc.scrollBy({ top: rect.top - boxTop - margin, behavior: "instant" });
          else if (rect.bottom > boxBottom) anc.scrollBy({ top: rect.bottom - boxBottom + margin, behavior: "instant" });
        }
      }
      if (SCROLLABLE_OVERFLOW.has(style.overflowX) && anc.scrollWidth > anc.clientWidth + 1) {
        const rect = readRect();
        if (rect) {
          const boxLeft = anc.getBoundingClientRect().left + anc.clientLeft;
          const boxRight = boxLeft + anc.clientWidth;
          if (rect.left < boxLeft) anc.scrollBy({ left: rect.left - boxLeft - margin, behavior: "instant" });
          else if (rect.right > boxRight) anc.scrollBy({ left: rect.right - boxRight + margin, behavior: "instant" });
        }
      }
    }
    const rect = readRect();
    if (!rect) return;
    let dy = 0;
    if (rect.top < 0) dy = rect.top - margin;
    else if (rect.bottom > innerHeight) dy = rect.bottom - innerHeight + margin;
    let dx = 0;
    if (rect.left < 0) dx = rect.left - margin;
    else if (rect.right > innerWidth) dx = rect.right - innerWidth + margin;
    if (dy) {
      const root = document.scrollingElement;
      const target = root && canScroll(root, true) ? root : largestScrollable(true) || root;
      if (target) target.scrollBy({ top: dy, behavior: "instant" });
    }
    if (dx) {
      const root = document.scrollingElement;
      const target = root && canScroll(root, false) ? root : largestScrollable(false) || root;
      if (target) target.scrollBy({ left: dx, behavior: "instant" });
    }
  }

  function reveal() {
    const selection = getSelection();
    if (!selection || !selection.focusNode) return;
    const startEl = selection.focusNode.nodeType === 1 ? selection.focusNode : composedParent(selection.focusNode);
    revealRectInAncestors(startEl, focusRect);
  }

  function mapFrameVisualState(frame, sub, scrollFrameIntoView) {
    if (!sub || sub.kind !== "visual_state") return sub || visualState(false);
    if (scrollFrameIntoView && sub.caret) {
      revealRectInAncestors(frame, () => {
        const b = frameBox(frame);
        const m = fromFrame(b, sub.caret);
        return { top: m.top, bottom: m.bottom, left: m.left, right: m.right };
      });
    }
    const box = frameBox(frame);
    let mappedCaret = null;
    if (sub.caret) {
      const c = fromFrame(box, sub.caret);
      mappedCaret = { x: c.x, y: c.y, width: 2, height: c.height };
    }
    const mappedFlash = Array.isArray(sub.flash)
      ? sub.flash.map(r => {
          const m = fromFrame(box, r);
          return { x: m.x, y: m.y, width: m.width, height: m.height };
        })
      : [];
    if (!sub.active && activeVisualFrame === frame) activeVisualFrame = null;
    return Object.assign({}, sub, { caret: mappedCaret, flash: mappedFlash });
  }

  function visualState(active, extra) {
    return Object.assign(
      { kind: "visual_state", active, yanked: null, copied_by_page: false, caret: active ? caret() : null },
      extra
    );
  }

  function firstVisibleText() {
    const visible = new Map();
    const ancVisible = new Map();
    const clips = new Map();
    for (const node of deepTextNodes(document.body || document.documentElement)) {
      const parent = composedParent(node);
      if (!node.data.trim() || !parent || !isTextRendered(parent, visible, ancVisible)) continue;
      const offset = node.data.search(/\S/);
      const range = document.createRange();
      range.setStart(node, offset);
      range.setEnd(node, offset + 1);
      const rect = firstRangeRect(range);
      if (rect && onScreen(rect) && wordShows(range, rect, clips)) return { node, offset };
    }
    return null;
  }

  function focusOnScreen() {
    const rect = focusRect();
    return !!rect && rect.bottom > 0 && rect.top < innerHeight && rect.right > 0 && rect.left < innerWidth;
  }

  // `v`: the cursor stays where the selection is when it is on screen, else it starts at the first text on screen.
  // A collapsed cursor asks for labels on every word and paragraph, to say where to land.
  async function visualEnter() {
    if (activeVisualFrame && activeVisualFrame.isConnected && frameVisible(activeVisualFrame)) {
      const sub = await evalInFrame(activeVisualFrame, { op: "visual_enter" });
      if (sub && sub.active) return mapFrameVisualState(activeVisualFrame, sub, false);
      activeVisualFrame = null;
    }
    const selection = getSelection();
    // Text selected in the frame the user is in stays selected, as it does in the page itself.
    const active = deepActiveElement();
    if (active && (active.localName === "iframe" || active.localName === "frame") && (!selection || selection.isCollapsed)) {
      const res = await evalInFrame(active, { op: "has_copy_selection" });
      const sub = res && res.has ? await evalInFrame(active, { op: "visual_enter" }) : null;
      if (sub && sub.active && !sub.land) {
        activeVisualFrame = active;
        return mapFrameVisualState(active, sub, false);
      }
    }
    if (selection && (!selection.rangeCount || !focusOnScreen())) {
      const start = firstVisibleText();
      if (start) {
        selection.collapse(start.node, start.offset);
      } else {
        for (const frame of visibleFrames()) {
          const sub = await evalInFrame(frame, { op: "visual_enter" });
          if (sub && sub.active) {
            activeVisualFrame = frame;
            return mapFrameVisualState(frame, sub, false);
          }
        }
        return visualState(false);
      }
    } else if (!selection) {
      return visualState(false);
    }
    visualPreferredX = null;
    return visualState(true, { land: selection.isCollapsed });
  }

  // The cursor stays where the selection ended.
  async function visualExit() {
    visualPreferredX = null;
    if (activeVisualFrame && activeVisualFrame.isConnected) {
      const frame = activeVisualFrame;
      activeVisualFrame = null;
      await evalInFrame(frame, { op: "visual_exit" });
    }
    const selection = getSelection();
    if (selection && selection.focusNode) selection.collapse(selection.focusNode, selection.focusOffset);
    return visualState(false);
  }

  async function visualSwapEnds() {
    visualPreferredX = null;
    if (activeVisualFrame && activeVisualFrame.isConnected) {
      return mapFrameVisualState(
        activeVisualFrame,
        await evalInFrame(activeVisualFrame, { op: "visual_swap_ends" }),
        true
      );
    }
    const selection = getSelection();
    if (selection && selection.anchorNode && selection.focusNode) {
      const { anchorNode, anchorOffset, focusNode, focusOffset } = selection;
      selection.setBaseAndExtent(focusNode, focusOffset, anchorNode, anchorOffset);
      reveal();
    }
    return visualState(true);
  }

  const VISUAL_WORD_CHAR = unicodeRegex("[\\p{L}\\p{N}_]", /[A-Za-z0-9_À-\u00ff]/);

  function visualCharClass(ch) {
    if (!ch || /\s/.test(ch)) return 0;
    VISUAL_WORD_CHAR.lastIndex = 0;
    return VISUAL_WORD_CHAR.test(ch) ? 1 : 2;
  }

  function nextCharEnd(text, offset) {
    if (offset >= text.length) return text.length;
    const cp = text.codePointAt(offset);
    return Math.min(text.length, offset + (cp > 0xffff ? 2 : 1));
  }

  function visualCharRect(page, offset, probeRange) {
    if (offset < 0 || offset >= page.text.length || page.text[offset] === "\n") return null;
    const index = page.firstIndex((_, i) => page.bases[i] > offset) - 1;
    if (index < 0) return null;
    const node = page.nodes[index];
    let local = offset - page.bases[index];
    if (local < 0 || local >= node.data.length) return null;
    let code = node.data.charCodeAt(local);
    if (code >= 0xdc00 && code <= 0xdfff && local > 0) {
      local--;
      code = node.data.charCodeAt(local);
    }
    const step = code >= 0xd800 && code <= 0xdbff && local + 1 < node.data.length ? 2 : 1;
    try {
      probeRange.setStart(node, local);
      probeRange.setEnd(node, Math.min(local + step, node.data.length));
      return firstRangeRect(probeRange);
    } catch (_) {
      return null;
    }
  }

  function isSameVisualLine(a, b) {
    if (!a || !b) return false;
    const overlap = Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top);
    const minH = Math.min(a.height, b.height);
    if (minH > 0 && overlap >= minH * 0.35) return true;
    const midA = (a.top + a.bottom) * 0.5;
    const midB = (b.top + b.bottom) * 0.5;
    return Math.abs(midA - midB) <= Math.max(minH * 0.45, 4);
  }

  function sampleVisualOffset(page, offset, dir, limit, probeRange) {
    const text = page.text;
    const len = text.length;
    if (!len) return null;
    let pos = Math.max(0, Math.min(offset, len - 1));
    const end = Math.max(0, Math.min(limit, len - 1));
    while (dir > 0 ? pos <= end : pos >= end) {
      if (text[pos] === "\n") {
        pos += dir;
        continue;
      }
      const rect = visualCharRect(page, pos, probeRange);
      if (rect) return { offset: pos, rect };
      if (text[pos] !== " ") {
        const idx = page.firstIndex((_, i) => page.bases[i] > pos) - 1;
        if (idx >= 0) {
          pos = dir > 0 ? page.bases[idx] + page.nodes[idx].data.length : page.bases[idx] - 1;
          continue;
        }
      }
      pos += dir;
    }
    return null;
  }

  function findLineBreak(page, anchorOffset, lineRect, dir, probeRange) {
    const len = page.text.length;
    if (!len) return null;
    const bound = dir > 0 ? len - 1 : 0;
    let same = anchorOffset;
    let diff = null;
    let step = 1;
    let pos = anchorOffset;
    while (true) {
      if (dir > 0 ? pos >= bound : pos <= bound) return null;
      const candidate = dir > 0 ? Math.min(pos + step, bound) : Math.max(pos - step, bound);
      const vis = sampleVisualOffset(page, candidate, dir, bound, probeRange);
      if (!vis) return null;
      if (!isSameVisualLine(lineRect, vis.rect)) {
        diff = vis.offset;
        break;
      }
      same = vis.offset;
      pos = vis.offset;
      step = Math.min(step * 2, 128);
    }
    let lo = same;
    let hi = diff;
    while (Math.abs(hi - lo) > 1) {
      const mid = (lo + hi) >> 1;
      if (mid === lo || mid === hi) break;
      const vis = sampleVisualOffset(page, mid, dir, hi, probeRange);
      if (!vis || vis.offset === hi) {
        const visBack = sampleVisualOffset(page, mid, -dir, lo, probeRange);
        if (!visBack || visBack.offset === lo) break;
        if (isSameVisualLine(lineRect, visBack.rect)) lo = visBack.offset;
        else hi = visBack.offset;
        continue;
      }
      if (isSameVisualLine(lineRect, vis.rect)) lo = vis.offset;
      else hi = vis.offset;
    }
    return { sameEnd: lo, nextStart: hi };
  }

  function lineEndCaretOffset(page, lineStart, lineEnd, probeRange) {
    const text = page.text;
    let end = nextCharEnd(text, lineEnd);
    if (text[lineEnd] === " " && lineEnd > lineStart && end < text.length && text[end] !== "\n") {
      const endRect = visualCharRect(page, lineEnd, probeRange);
      const afterRect = visualCharRect(page, end, probeRange);
      if (endRect && afterRect && !isSameVisualLine(endRect, afterRect)) {
        end = lineEnd;
      }
    }
    return end;
  }

  function closestOffsetOnLine(page, lineStart, lineEnd, preferredX, probeRange) {
    const text = page.text;
    const startRect = visualCharRect(page, lineStart, probeRange);
    const endRect = visualCharRect(page, lineEnd, probeRange);
    if (!startRect || !endRect) return { offset: lineStart, side: "start" };
    const ltr = startRect.left <= endRect.left;
    if (ltr) {
      if (preferredX <= startRect.left) return { offset: lineStart, side: "start" };
      if (preferredX >= endRect.right) {
        return { offset: lineEndCaretOffset(page, lineStart, lineEnd, probeRange), side: "end" };
      }
      let lo = lineStart;
      let hi = lineEnd;
      while (hi - lo > 6) {
        const mid = (lo + hi) >> 1;
        const vis = sampleVisualOffset(page, mid, +1, hi, probeRange);
        if (!vis || vis.offset >= hi) break;
        if (vis.rect.left <= preferredX) lo = vis.offset;
        else hi = vis.offset;
      }
      let best = { offset: lo, side: "start", dist: Infinity };
      for (let i = lo; i <= hi; ) {
        const r = visualCharRect(page, i, probeRange);
        const nextI = nextCharEnd(text, i);
        if (r) {
          const dLeft = Math.abs(r.left - preferredX);
          if (dLeft < best.dist) best = { offset: i, side: "start", dist: dLeft };
          const rightOff = i === lineEnd ? lineEndCaretOffset(page, lineStart, lineEnd, probeRange) : nextI;
          const dRight = Math.abs(r.right - preferredX);
          if (dRight < best.dist) best = { offset: rightOff, side: "end", dist: dRight };
        }
        i = nextI;
      }
      return { offset: best.offset, side: best.side };
    }
    let best = { offset: lineStart, side: "start", dist: Math.abs(startRect.right - preferredX) };
    for (let i = lineStart, scanned = 0; i <= lineEnd && scanned < 256; scanned++) {
      const r = visualCharRect(page, i, probeRange);
      const nextI = nextCharEnd(text, i);
      if (r) {
        const dRight = Math.abs(r.right - preferredX);
        if (dRight < best.dist) best = { offset: i, side: "start", dist: dRight };
        const dLeft = Math.abs(r.left - preferredX);
        if (dLeft < best.dist) best = { offset: nextI, side: "end", dist: dLeft };
      }
      i = nextI;
    }
    return { offset: best.offset, side: best.side };
  }

  function resolveCurrentVisualPos(page, curOffset, probeRange) {
    const len = page.text.length;
    if (!len) return null;
    const caretRect = focusRect();
    if (caretRect) {
      const rAt = visualCharRect(page, curOffset, probeRange);
      if (rAt && isSameVisualLine(caretRect, rAt)) {
        return { offset: curOffset, rect: rAt, caretX: caretRect.left };
      }
      const rPrev = curOffset > 0 ? visualCharRect(page, curOffset - 1, probeRange) : null;
      if (rPrev && isSameVisualLine(caretRect, rPrev)) {
        return { offset: curOffset - 1, rect: rPrev, caretX: caretRect.left };
      }
    }
    const vis =
      sampleVisualOffset(page, Math.min(curOffset, len - 1), +1, len - 1, probeRange) ||
      sampleVisualOffset(page, Math.max(curOffset - 1, 0), -1, 0, probeRange);
    if (!vis) return null;
    return { offset: vis.offset, rect: vis.rect, caretX: caretRect ? caretRect.left : vis.rect.left };
  }

  function stepLogicalLine(text, offset, forward, times) {
    const starts = lineStarts(text);
    let line = 0;
    while (line + 1 < starts.length && starts[line + 1] <= offset) line++;
    const col = offset - starts[line];
    const targetLine = Math.max(0, Math.min(starts.length - 1, line + (forward ? times : -times)));
    const targetStart = starts[targetLine];
    const targetEnd = starts[targetLine + 1] === undefined ? text.length : starts[targetLine + 1] - 1;
    return { offset: Math.min(targetStart + col, targetEnd), side: forward ? "end" : "start" };
  }

  function moveVisualLine(page, curOffset, forward, times, probeRange) {
    const cur = resolveCurrentVisualPos(page, curOffset, probeRange);
    if (!cur) return stepLogicalLine(page.text, curOffset, forward, times);
    if (visualPreferredX === null) visualPreferredX = cur.caretX;
    let lineOffset = cur.offset;
    let lineRect = cur.rect;
    const dir = forward ? +1 : -1;
    const len = page.text.length;
    for (let i = 0; i < times; i++) {
      const step1 = findLineBreak(page, lineOffset, lineRect, dir, probeRange);
      if (!step1) {
        if (forward) return { offset: len, side: "end" };
        const firstVis = sampleVisualOffset(page, 0, +1, len - 1, probeRange);
        return { offset: firstVis ? firstVis.offset : 0, side: "start" };
      }
      const nextEdge = step1.nextStart;
      const targetRect = visualCharRect(page, nextEdge, probeRange);
      if (!targetRect) return { offset: nextEdge, side: forward ? "start" : "end" };
      const step2 = findLineBreak(page, nextEdge, targetRect, dir, probeRange);
      let targetStart;
      let targetEnd;
      if (forward) {
        targetStart = nextEdge;
        if (step2) {
          targetEnd = step2.sameEnd;
        } else {
          const lastVis = sampleVisualOffset(page, len - 1, -1, targetStart, probeRange);
          targetEnd = lastVis ? lastVis.offset : targetStart;
        }
      } else {
        targetEnd = nextEdge;
        if (step2) {
          targetStart = step2.sameEnd;
        } else {
          const firstVis = sampleVisualOffset(page, 0, +1, targetEnd, probeRange);
          targetStart = firstVis ? firstVis.offset : targetEnd;
        }
      }
      if (i === times - 1) {
        return closestOffsetOnLine(page, targetStart, targetEnd, visualPreferredX, probeRange);
      }
      lineOffset = forward ? targetEnd : targetStart;
      lineRect = targetRect;
    }
    return { offset: curOffset, side: forward ? "end" : "start" };
  }

  function visualLineEdge(page, curOffset, toEnd, probeRange) {
    const text = page.text;
    const len = text.length;
    const cur = resolveCurrentVisualPos(page, curOffset, probeRange);
    if (!cur) {
      if (toEnd) {
        const nl = text.indexOf("\n", curOffset);
        return { offset: nl === -1 ? len : nl, side: "end" };
      }
      return { offset: curOffset > 0 ? text.lastIndexOf("\n", curOffset - 1) + 1 : 0, side: "start" };
    }
    const dir = toEnd ? +1 : -1;
    const brk = findLineBreak(page, cur.offset, cur.rect, dir, probeRange);
    if (toEnd) {
      const endChar = brk ? brk.sameEnd : (sampleVisualOffset(page, len - 1, -1, cur.offset, probeRange) || cur).offset;
      const startBrk = findLineBreak(page, cur.offset, cur.rect, -1, probeRange);
      const startChar = startBrk ? startBrk.sameEnd : 0;
      return { offset: lineEndCaretOffset(page, startChar, endChar, probeRange), side: "end" };
    }
    const startChar = brk ? brk.sameEnd : (sampleVisualOffset(page, 0, +1, cur.offset, probeRange) || cur).offset;
    return { offset: startChar, side: "start" };
  }

  function stepVisualChar(page, offset, forward, probeRange) {
    const text = page.text;
    const len = text.length;
    if (forward) {
      if (offset >= len) return { offset: len, side: "end" };
      let pos = offset;
      if (text[pos] === "\n") {
        pos++;
        while (pos < len && text[pos] === " " && !visualCharRect(page, pos, probeRange)) pos++;
      }
      if (pos >= len) return { offset: len, side: "end" };
      pos = nextCharEnd(text, pos);
      while (pos < len && text[pos] === " " && !visualCharRect(page, pos, probeRange)) pos++;
      return { offset: pos, side: "end" };
    }
    if (offset <= 0) return { offset: 0, side: "start" };
    let pos = offset;
    while (pos > 0 && text[pos - 1] === " " && !visualCharRect(page, pos - 1, probeRange)) pos--;
    if (pos > 0 && text[pos - 1] === "\n") {
      pos--;
      while (pos > 0 && text[pos - 1] === " " && !visualCharRect(page, pos - 1, probeRange)) pos--;
    }
    if (pos <= 0) return { offset: 0, side: "start" };
    pos--;
    if (
      pos > 0 &&
      text.charCodeAt(pos) >= 0xdc00 &&
      text.charCodeAt(pos) <= 0xdfff &&
      text.charCodeAt(pos - 1) >= 0xd800 &&
      text.charCodeAt(pos - 1) <= 0xdbff
    ) {
      pos--;
    }
    return { offset: pos, side: "start" };
  }

  function stepVisualWord(text, offset, forward) {
    const len = text.length;
    let pos = offset;
    if (forward) {
      if (pos < len) {
        const cls = visualCharClass(text[pos]);
        if (cls !== 0) {
          while (pos < len && visualCharClass(text[pos]) === cls) pos++;
        }
        while (pos < len && visualCharClass(text[pos]) === 0) pos++;
      }
      return { offset: pos, side: pos < len ? "start" : "end" };
    }
    while (pos > 0 && visualCharClass(text[pos - 1]) === 0) pos--;
    if (pos > 0) {
      const cls = visualCharClass(text[pos - 1]);
      while (pos > 0 && visualCharClass(text[pos - 1]) === cls) pos--;
    }
    return { offset: pos, side: "start" };
  }

  async function visualMove(motion, count) {
    if (activeVisualFrame && activeVisualFrame.isConnected) {
      return mapFrameVisualState(
        activeVisualFrame,
        await evalInFrame(activeVisualFrame, { op: "visual_move", motion, count }),
        true
      );
    }
    const selection = getSelection();
    if (!selection || !selection.focusNode) return visualState(true);
    const times = Math.max(1, count || 1);
    if (motion !== "down" && motion !== "up") visualPreferredX = null;

    // Move over the entire page's rendered text within the selection's DOM root so non-editable pages support
    // full-page `h`/`j`/`k`/`l`/`w`/`b`/`0`/`$`/`{`/`}`/`gg`/`G` without stopping at a single text node or line.
    const page = pageForSelection(selection);
    if (!page.nodes.length) return visualState(true);
    const probeRange = document.createRange();
    let place = { offset: page.offsetOf(selection.focusNode, selection.focusOffset), side: "end" };

    switch (motion) {
      case "left":
      case "right":
        for (let i = 0; i < times; i++) place = stepVisualChar(page, place.offset, motion === "right", probeRange);
        break;
      case "down":
      case "up":
        place = moveVisualLine(page, place.offset, motion === "down", times, probeRange);
        break;
      case "word_forward":
      case "word_backward":
        for (let i = 0; i < times; i++) place = stepVisualWord(page.text, place.offset, motion === "word_forward");
        break;
      case "line_start":
        place = visualLineEdge(page, place.offset, false, probeRange);
        break;
      case "line_end":
        place = visualLineEdge(page, place.offset, true, probeRange);
        break;
      case "paragraph_forward":
      case "paragraph_backward":
        for (let i = 0; i < times; i++) place = paragraphEdge(page.text, place.offset, motion === "paragraph_forward");
        break;
      case "top": {
        const firstVis = sampleVisualOffset(page, 0, +1, page.text.length - 1, probeRange);
        place = { offset: firstVis ? firstVis.offset : 0, side: "start" };
        break;
      }
      case "bottom":
        place = { offset: page.text.length, side: "end" };
        break;
      default:
        return visualState(true);
    }

    const point = page.pointAt(place.offset, place.side);
    if (point) {
      extendSelectionTo(selection, point.node, point.offset);
      if (motion === "top" || motion === "bottom") {
        await scroll({ motion, count: 1, smooth: false });
        reveal();
      } else {
        reveal();
      }
    }
    return visualState(true);
  }

  function selectedRange(page, selection) {
    const anchor = page.offsetOf(selection.anchorNode, selection.anchorOffset);
    const focus = page.offsetOf(selection.focusNode, selection.focusOffset);
    return { start: Math.min(anchor, focus), end: Math.max(anchor, focus) };
  }

  // The elements around the selection, as text objects: `t`, where `at` and `it` are the same.
  function elementRanges(page, selection) {
    let element = selection.focusNode;
    if (element && element.nodeType !== 1) element = element.parentElement;
    const ranges = [];
    for (; element; element = element.parentElement) {
      const range = page.elementRange(element);
      const last = ranges[ranges.length - 1];
      if (range && (!last || last.start !== range.start || last.end !== range.end)) ranges.push(range);
    }
    return ranges;
  }

  function allElementRanges(page) {
    const root = document.body || document.documentElement;
    if (!root) return [];
    const seen = new Set();
    const ranges = [];
    let count = 0;
    for (const element of deepElements(root)) {
      if (++count > 500) break;
      if (isNotTextElement(element)) continue;
      const range = page.elementRange(element);
      if (!range || range.end <= range.start) continue;
      const sig = range.start + ":" + range.end;
      if (seen.has(sig)) continue;
      seen.add(sig);
      ranges.push(range);
    }
    return ranges;
  }

  function parseTextObjectSpec(keys) {
    const raw = String(keys || "");
    let kind = "";
    let scope = "cover_or_next";
    let rest = "";
    if (raw.startsWith("g[")) {
      kind = "left";
      rest = raw.slice(2);
    } else if (raw.startsWith("g]")) {
      kind = "right";
      rest = raw.slice(2);
    } else if ((raw.startsWith("an") || raw.startsWith("in")) && raw.length > 2) {
      kind = raw[0];
      scope = "next";
      rest = raw.slice(2);
    } else if ((raw.startsWith("al") || raw.startsWith("il")) && raw.length > 2) {
      kind = raw[0];
      scope = "last";
      rest = raw.slice(2);
    } else {
      kind = raw[0] || "";
      rest = raw.slice(1);
    }
    const key = { "<lt>": "<", "<Bar>": "|", "<Bslash>": "\\" }[rest] || rest;
    return { kind, scope, key };
  }

  async function visualObject(keys, count) {
    if (activeVisualFrame && activeVisualFrame.isConnected) {
      return mapFrameVisualState(
        activeVisualFrame,
        await evalInFrame(activeVisualFrame, { op: "visual_text_object", keys, count }),
        true
      );
    }
    const selection = getSelection();
    if (!selection || !selection.rangeCount) return visualState(true);
    visualPreferredX = null;
    const { kind, scope, key } = parseTextObjectSpec(keys);
    const searchKind = kind === "left" || kind === "right" ? "a" : kind;
    const times = Math.max(1, count || 1);
    const page = pageForSelection(selection);
    let current = selectedRange(page, selection);
    let range = null;
    if (key === "t") {
      const ranges = scope === "cover_or_next" ? elementRanges(page, selection) : allElementRanges(page);
      for (let i = 0; i < times; i++) {
        const grown = chooseRange(ranges, current, scope);
        if (!grown) {
          range = null;
          break;
        }
        range = grown;
        current = grown;
      }
    } else {
      range = findTextObject(page.text, searchKind, key, current, times, scope);
    }
    if (range) {
      if (kind === "left" || kind === "right") {
        const edge = kind === "left" ? page.pointAt(range.start, "start") : page.pointAt(range.end, "end");
        if (edge) {
          extendSelectionTo(selection, edge.node, edge.offset);
          reveal();
        }
      } else {
        const start = page.pointAt(range.start, "start");
        const end = page.pointAt(range.end, "end");
        if (start && end) {
          selection.setBaseAndExtent(start.node, start.offset, end.node, end.offset);
          reveal();
        }
      }
    }
    return visualState(true);
  }

  function performPageCopy() {
    if (typeof globalThis.__zendiaCopy === "function") {
      try {
        return !!globalThis.__zendiaCopy();
      } catch (_) {}
    }
    try {
      return !!document.execCommand("copy");
    } catch (_) {
      return false;
    }
  }

  function performPageCut() {
    if (typeof globalThis.__zendiaCut === "function") {
      try {
        return !!globalThis.__zendiaCut();
      } catch (_) {}
    }
    try {
      return !!document.execCommand("cut");
    } catch (_) {
      return false;
    }
  }

  function hasTopCopySelection() {
    const active = deepActiveElement();
    if (active && isTextField(active) && active.selectionStart !== active.selectionEnd) return true;
    const sel = getSelection();
    return !!(sel && sel.rangeCount && !sel.isCollapsed);
  }

  function hasTopCutSelection() {
    const active = deepActiveElement();
    if (active && isTextField(active) && active.selectionStart !== active.selectionEnd) return true;
    if (active && active.isContentEditable) {
      const sel = getSelection();
      if (sel && sel.rangeCount && !sel.isCollapsed) return true;
    }
    return false;
  }

  async function findFrameWithOp(probeOp, skipFrame = null) {
    const frames = visibleFrames().filter(frame => frame !== skipFrame);
    if (!frames.length) return null;
    const results = await Promise.all(frames.map(frame => evalInFrame(frame, { op: probeOp })));
    for (let i = 0; i < frames.length; i++) {
      if (results[i] && results[i].has) return frames[i];
    }
    return null;
  }

  // A field with the cursor in it gets the copy or cut even with nothing selected, as in any browser: its page may have
  // a `copy` handler of its own, and a selection left behind in another frame is not what the user means.
  async function hasFocusedField(frame) {
    const res = await evalInFrame(frame, { op: "has_editable_focus" });
    return !!(res && res.editing);
  }

  async function hasCopySelection() {
    if (hasTopCopySelection()) return { kind: "has_selection", has: true };
    return { kind: "has_selection", has: !!(await findFrameWithOp("has_copy_selection")) };
  }

  async function hasCutSelection() {
    if (hasTopCutSelection()) return { kind: "has_selection", has: true };
    return { kind: "has_selection", has: !!(await findFrameWithOp("has_cut_selection")) };
  }

  async function copySelection() {
    const active = deepActiveElement();
    const activeFrame = active && (active.localName === "iframe" || active.localName === "frame") ? active : null;
    let activeFrameTimedOut = false;
    if (activeFrame) {
      const res = await evalInFrame(activeFrame, { op: "has_copy_selection" });
      if (res && res.has) {
        await evalInFrame(activeFrame, { op: "copy_selection" });
        return { kind: "ok" };
      }
      activeFrameTimedOut = !res;
      if (res && (await hasFocusedField(activeFrame))) {
        await evalInFrame(activeFrame, { op: "copy_selection" });
        return { kind: "ok" };
      }
    }
    if (hasTopCopySelection() || isEditable(active)) {
      performPageCopy();
      return { kind: "ok" };
    }
    const frame = await findFrameWithOp("has_copy_selection", activeFrame);
    if (frame) {
      await evalInFrame(frame, { op: "copy_selection" });
      return { kind: "ok" };
    }
    const editFrame = await focusedEditableFrame(activeFrameTimedOut ? activeFrame : null);
    if (editFrame) {
      await evalInFrame(editFrame, { op: "copy_selection" });
      return { kind: "ok" };
    }
    performPageCopy();
    return { kind: "ok" };
  }

  async function cutSelection() {
    const active = deepActiveElement();
    const activeFrame = active && (active.localName === "iframe" || active.localName === "frame") ? active : null;
    let activeFrameTimedOut = false;
    if (activeFrame) {
      const res = await evalInFrame(activeFrame, { op: "has_cut_selection" });
      if (res && res.has) {
        await evalInFrame(activeFrame, { op: "cut_selection" });
        return { kind: "ok" };
      }
      activeFrameTimedOut = !res;
      if (res && (await hasFocusedField(activeFrame))) {
        await evalInFrame(activeFrame, { op: "cut_selection" });
        return { kind: "ok" };
      }
    }
    if (hasTopCutSelection() || isEditable(active)) {
      performPageCut();
      return { kind: "ok" };
    }
    const frame = await findFrameWithOp("has_cut_selection", activeFrame);
    if (frame) {
      await evalInFrame(frame, { op: "cut_selection" });
      return { kind: "ok" };
    }
    const editFrame = await focusedEditableFrame(activeFrameTimedOut ? activeFrame : null);
    if (editFrame) {
      await evalInFrame(editFrame, { op: "cut_selection" });
      return { kind: "ok" };
    }
    performPageCut();
    return { kind: "ok" };
  }

  // `y`: copy as the page's own copy does (`text/html` + `text/plain`, `VIS-02`), flash, and collapse at the start.
  async function visualYank() {
    visualPreferredX = null;
    if (activeVisualFrame && activeVisualFrame.isConnected) {
      const frame = activeVisualFrame;
      activeVisualFrame = null;
      return mapFrameVisualState(frame, await evalInFrame(frame, { op: "visual_yank" }), false);
    }
    const active = deepActiveElement();
    if (active && active.localName === "input" && (active.type || "").toLowerCase() === "password") {
      return { kind: "visual_state", active: false, yanked: null, copied_by_page: false, caret: null, flash: [] };
    }
    const selection = getSelection();
    let yanked = null;
    let copied_by_page = false;
    let flash = [];
    if (selection && selection.rangeCount && !selection.isCollapsed) {
      yanked = selection.toString();
      const ranges = [];
      for (let i = 0; i < selection.rangeCount; i++) ranges.push(selection.getRangeAt(i).cloneRange());
      for (const range of ranges) for (const rect of range.getClientRects()) flash.push(plainRect(rect));
      copied_by_page = performPageCopy();
      selection.collapse(ranges[0].startContainer, ranges[0].startOffset);
    }
    return { kind: "visual_state", active: false, yanked, copied_by_page, caret: null, flash };
  }

  async function visualCaret() {
    if (activeVisualFrame && activeVisualFrame.isConnected) {
      return mapFrameVisualState(activeVisualFrame, await evalInFrame(activeVisualFrame, { op: "caret" }), false);
    }
    return visualState(true);
  }

  // A label pick on text: the selection grows to it in visual mode; otherwise visual mode starts there.
  function moveCaret(node, offset, extend) {
    visualPreferredX = null;
    const selection = getSelection();
    if (extend && selection.rangeCount) extendSelectionTo(selection, node, offset);
    else selection.collapse(node, offset);
    reveal();
    return visualState(true);
  }

  // ---------------------------------------------------------------------------------------------------------------
  // Fields
  // ---------------------------------------------------------------------------------------------------------------

  const ROW_TOLERANCE = 4;
  let lastField = null;
  let lastFieldFrame = null;
  let lastPut = null;
  let reportedEditing = null;
  let focusSyncScheduled = false;

  async function anyChildFrameEditing() {
    for (const frame of allFrames()) {
      const res = await evalInFrame(frame, { op: "has_editable_focus" });
      if (res && res.editing) return true;
    }
    return false;
  }

  async function focusedEditableFrame(skipFrame = null) {
    const active = deepActiveElement();
    if (active && active !== skipFrame && (active.localName === "iframe" || active.localName === "frame")) {
      const res = await evalInFrame(active, { op: "has_editable_focus" });
      if (res && res.editing) return active;
    }
    const frames = allFrames().filter(frame => frame !== active && frame !== skipFrame);
    if (!frames.length) return null;
    const results = await Promise.all(frames.map(frame => evalInFrame(frame, { op: "has_editable_focus" })));
    for (let i = 0; i < frames.length; i++) {
      if (results[i] && results[i].editing) return frames[i];
    }
    return null;
  }

  async function rememberFocusedEditable() {
    const active = deepActiveElement();
    const editing = isEditable(active);
    if (editing && active) {
      lastField = typeof WeakRef === "function" ? new WeakRef(active) : active;
      lastFieldFrame = null;
    }
    if (editing !== reportedEditing) {
      const wasEditing = reportedEditing === true;
      reportedEditing = editing;
      if (editing) {
        postEvent({ kind: "editable_focus", editing: true });
      } else if ((wasEditing || window.top === window) && !(await anyChildFrameEditing())) {
        postEvent({ kind: "editable_focus", editing: false });
      }
    }
  }

  function scheduleFocusSync() {
    if (focusSyncScheduled) return;
    focusSyncScheduled = true;
    Promise.resolve().then(() => {
      focusSyncScheduled = false;
      rememberFocusedEditable();
    });
  }

  // Seed lastField if a field was already focused before the runtime loaded into this document.
  {
    const initialActive = deepActiveElement();
    if (isEditable(initialActive) && initialActive) {
      lastField = typeof WeakRef === "function" ? new WeakRef(initialActive) : initialActive;
    }
  }

  document.addEventListener(
    "focusin",
    event => {
      const element = event.composedPath ? event.composedPath()[0] : event.target;
      if (isEditable(element)) {
        lastField = typeof WeakRef === "function" ? new WeakRef(element) : element;
        lastFieldFrame = null;
      }
      scheduleFocusSync();
    },
    true
  );
  document.addEventListener("focusout", scheduleFocusSync, true);
  document.addEventListener(
    "load",
    event => {
      const t = event.target;
      if (t && t.nodeType === 1 && (t.localName === "iframe" || t.localName === "frame")) {
        evalInFrame(t, { op: "init" });
      }
    },
    true
  );

  // ---------------------------------------------------------------------------------------------------------------
  // Glance, as the old Zendia's `ZenGlanceChild.sys.mjs` had it: the box of the element a mouse button goes down on
  // is reported for the Glance animation, a link clicked with the Glance key opens in Glance instead, and an <Esc>
  // asks the browser to close the Glance. Only the top document listens, as Zen's actor did.
  // ---------------------------------------------------------------------------------------------------------------

  // The modifier ("ctrl", "alt", "shift" or "meta") that opens a link in Glance; null while Glance is off.
  let glanceTrigger = null;
  // A small threshold to allow for minor mouse jitter during a normal click. Anything beyond this is likely an
  // intentional drag (like selecting text).
  const GLANCE_CLICK_DRAG_THRESHOLD_PX = 4;
  let glanceMouseDown = null;

  // The link a click event is on, and its absolute address (`BrowserUtils.hrefAndLinkNodeForClickEvent`).
  function glanceLinkForEvent(event) {
    const path = event.composedPath ? event.composedPath() : [];
    const nodes = path.length ? path : [event.target];
    for (const node of nodes) {
      if (!node || node.nodeType !== 1) continue;
      const name = (node.localName || "").toLowerCase();
      const isHtmlLink =
        (name === "a" || name === "area") && node.namespaceURI === "http://www.w3.org/1999/xhtml"
          ? !!node.getAttribute("href")
          : name === "link" && node.namespaceURI === "http://www.w3.org/1999/xhtml";
      if (isHtmlLink) {
        return { node, href: typeof node.href === "string" ? node.href : "" };
      }
      // An XLink, such as an SVG <a>.
      const xlink = node.getAttributeNS && node.getAttributeNS("http://www.w3.org/1999/xlink", "href");
      if (xlink || (name === "a" && node.namespaceURI === "http://www.w3.org/2000/svg" && node.getAttribute("href"))) {
        const raw = xlink || node.getAttribute("href");
        try {
          return { node, href: new URL(raw, node.baseURI || document.baseURI).href };
        } catch (_) {
          return { node, href: "" };
        }
      }
    }
    return { node: null, href: "" };
  }

  function glanceSendClickData(node, originalTarget) {
    if (!node) node = originalTarget;
    if (!node || typeof node.getBoundingClientRect !== "function") return;
    // Get the largest element we can get: the link, or the original target when it is larger.
    let rect = node.getBoundingClientRect();
    if (originalTarget && typeof originalTarget.getBoundingClientRect === "function") {
      const targetRect = originalTarget.getBoundingClientRect();
      if (targetRect.width * targetRect.height > rect.width * rect.height) rect = targetRect;
    }
    const width = window.innerWidth || document.documentElement.clientWidth || 1;
    const height = window.innerHeight || document.documentElement.clientHeight || 1;
    postEvent({
      kind: "glance_link_box",
      x: rect.left / width,
      y: rect.top / height,
      width: rect.width / width,
      height: rect.height / height,
    });
  }

  // Whether this page may load `href` (`checkLoadURIStrWithPrincipal` for a web page's principal).
  function glanceMayLoad(href) {
    let url;
    try {
      url = new URL(href, document.baseURI);
    } catch (_) {
      return false;
    }
    switch (url.protocol) {
      case "http:":
      case "https:":
        return true;
      case "file:":
        return location.protocol === "file:";
      case "blob:":
        return url.origin === location.origin;
      default:
        return false;
    }
  }

  // Download capture keys: a link clicked with exactly these keys is downloaded by Zendia's engine (force) or by the
  // browser (skip) instead of being followed.
  let downloadForceKeys = null;
  let downloadSkipKeys = null;
  function downloadKeysName(event) {
    if (event.metaKey) return null;
    if (event.ctrlKey && event.altKey && !event.shiftKey) return "ctrl_alt";
    if (event.altKey && event.shiftKey && !event.ctrlKey) return "alt_shift";
    if (event.altKey && !event.shiftKey && !event.ctrlKey) return "alt";
    return null;
  }
  if (window.top === window) {
    window.addEventListener(
      "click",
      event => {
        if (event.button !== 0 || event.defaultPrevented) return;
        const keys = downloadKeysName(event);
        if (!keys || (keys !== downloadForceKeys && keys !== downloadSkipKeys)) return;
        const { node, href } = glanceLinkForEvent(event);
        if (!node || !href || /^\s*javascript:/i.test(href)) return;
        event.preventDefault();
        event.stopPropagation();
        postEvent({ kind: "download_link_click", url: href, force: keys === downloadForceKeys });
      },
      true
    );
  }

  if (window.top === window) {
    window.addEventListener(
      "mousedown",
      event => {
        glanceMouseDown = { x: event.clientX, y: event.clientY };
      },
      { capture: true, passive: true }
    );
    window.addEventListener(
      "contextmenu",
      event => {
        const { node } = glanceLinkForEvent(event);
        const orig = event.composedPath ? event.composedPath()[0] : event.target;
        glanceSendClickData(node, orig);
      },
      { capture: true, passive: true }
    );
    window.addEventListener(
      "click",
      event => {
        // If the user drags to select text inside a link, Glance does not open.
        if (glanceMouseDown) {
          const deltaX = Math.abs(event.clientX - glanceMouseDown.x);
          const deltaY = Math.abs(event.clientY - glanceMouseDown.y);
          glanceMouseDown = null;
          if (deltaX > GLANCE_CLICK_DRAG_THRESHOLD_PX || deltaY > GLANCE_CLICK_DRAG_THRESHOLD_PX) return;
        }
        const { node, href } = glanceLinkForEvent(event);
        const orig = event.composedPath ? event.composedPath()[0] : event.target;
        // Only an odd number of modifiers, so one alone (`#ensureOnlyKeyModifiers`).
        const oddModifiers = event.ctrlKey ^ event.altKey ^ event.shiftKey ^ event.metaKey;
        if (
          event.button === 0 &&
          node &&
          !event.defaultPrevented &&
          oddModifiers &&
          glanceTrigger &&
          { ctrl: event.ctrlKey, alt: event.altKey, shift: event.shiftKey, meta: event.metaKey }[glanceTrigger] &&
          href &&
          !/^\s*javascript:/i.test(href) &&
          glanceMayLoad(href)
        ) {
          glanceSendClickData(node, orig);
          event.preventDefault();
          event.stopPropagation();
          postEvent({ kind: "glance_open", url: href });
          return;
        }
        // Record link/interactive element box after click dispatch for Pinned/Essential tab `target="_blank"` /
        // `window.open` Glances without forcing synchronous layout + IPC during `mousedown`.
        if (
          node ||
          (orig &&
            orig.closest &&
            orig.closest("button, [role=button], [role=link], input[type=button], input[type=submit]"))
        ) {
          setTimeout(() => {
            if ((node && node.isConnected) || (orig && orig.isConnected)) {
              glanceSendClickData(node, orig);
            }
          }, 0);
        }
      },
      true
    );
    window.addEventListener(
      "keydown",
      event => {
        if (event.defaultPrevented || event.key !== "Escape") return;
        postEvent({ kind: "glance_escape", has_focused: document.activeElement !== document.body });
      },
      true
    );
  }

  // Throttle scroll, resize, and optional popup DOM mutation reports to one per animation frame (`JMP-04`, `SL-02`, `EXT-01`).
  let enableMutationWatch = () => {};
  {
    let moveRaf = 0;
    let moveScrolled = false;
    let mutationObserver = null;
    const scheduleMove = scrolled => {
      if (scrolled) moveScrolled = true;
      if (moveRaf) return;
      moveRaf = requestAnimationFrame(() => {
        const didScroll = moveScrolled;
        moveRaf = 0;
        moveScrolled = false;
        postEvent({ kind: "page_moved", scrolled: didScroll });
        syncPinnedScrollFocus();
      });
    };
    window.addEventListener("scroll", () => scheduleMove(true), { capture: true, passive: true });
    window.addEventListener("resize", () => scheduleMove(false), { passive: true });
    enableMutationWatch = () => {
      if (mutationObserver || typeof MutationObserver !== "function" || !document.documentElement) return;
      mutationObserver = new MutationObserver(() => scheduleMove(false));
      mutationObserver.observe(document.documentElement, {
        subtree: true,
        childList: true,
        attributes: true,
        characterData: true,
      });
    };

    const onCopyOrCut = event => {
      const active = deepActiveElement();
      if (active && active.localName === "input" && (active.type || "").toLowerCase() === "password") {
        return;
      }
      let text = "";
      if (event.clipboardData && typeof event.clipboardData.getData === "function") {
        try {
          text = event.clipboardData.getData("text/plain") || "";
        } catch (_) {}
      }
      if (!text && active && (active.localName === "input" || active.localName === "textarea")) {
        try {
          if (typeof active.selectionStart === "number" && typeof active.selectionEnd === "number") {
            text = (active.value || "").slice(active.selectionStart, active.selectionEnd);
          }
        } catch (_) {}
      }
      if (!text) {
        const sel = getSelection();
        if (sel) text = sel.toString();
      }
      if (text && text.trim() && text.length <= 100000) {
        postEvent({ kind: "page_yank", text, host: location.hostname || "" });
      }
    };
    document.addEventListener("copy", onCopyOrCut, true);
    document.addEventListener("cut", onCopyOrCut, true);
  }

  function lastInput() {
    const element = lastField && lastField.deref ? lastField.deref() : lastField;
    return element && element.isConnected ? element : null;
  }

  function isShownField(element) {
    if (!isField(element) || !isRendered(element)) return false;
    const rect = element.getBoundingClientRect();
    return rect.width > 0 && rect.height > 0;
  }

  // Local fields in reading order.
  function fields() {
    return [...deepElements(document)]
      .filter(isShownField)
      .map(element => ({ element, rect: element.getBoundingClientRect() }))
      .sort((a, b) => (Math.abs(a.rect.top - b.rect.top) > ROW_TOLERANCE ? a.rect.top - b.rect.top : a.rect.left - b.rect.left))
      .map(item => item.element);
  }

  // All fields across this document and child frames in reading order (`FRM-01`).
  async function allFieldEntries() {
    const entries = fields().map((element, index) => ({
      frame: null,
      element,
      childIndex: index,
      rect: plainRect(element.getBoundingClientRect()),
      active: element === deepActiveElement(),
    }));
    const frameBatches = await Promise.all(
      allFrames()
        .filter(frame => frameVisible(frame))
        .map(async frame => ({
          frame,
          box: frameBox(frame),
          sub: await evalInFrame(frame, { op: "frame_fields" }),
        }))
    );
    for (const { frame, box, sub } of frameBatches) {
      if (!sub || !Array.isArray(sub.fields)) continue;
      for (const f of sub.fields) {
        const mapped = fromFrame(box, f.rect);
        entries.push({
          frame,
          element: null,
          childIndex: f.index,
          rect: { x: mapped.x, y: mapped.y, width: mapped.width, height: mapped.height },
          active: !!f.active,
        });
      }
    }
    return entries.sort((a, b) =>
      Math.abs(a.rect.y - b.rect.y) > ROW_TOLERANCE ? a.rect.y - b.rect.y : a.rect.x - b.rect.x
    );
  }

  function rectInViewport(rect) {
    return rect.y + rect.height > 0 && rect.x + rect.width > 0 && rect.y < innerHeight && rect.x < innerWidth;
  }

  // Continue typing after what is there, as `A` would in vim.
  function focusField(element) {
    element.focus();
    try {
      const end = element.value === undefined ? undefined : element.value.length;
      if (end !== undefined) element.setSelectionRange(end, end);
    } catch (_) {}
    return { kind: "activated", mode: "i", url: null, message: null };
  }

  async function focusFieldEntry(entry) {
    if (!entry.frame) {
      lastFieldFrame = null;
      return focusField(entry.element);
    }
    lastFieldFrame = entry.frame;
    try {
      entry.frame.focus();
    } catch (_) {}
    return (
      (await evalInFrame(entry.frame, { op: "frame_focus_field", index: entry.childIndex })) || {
        kind: "activated",
        mode: "i",
        url: null,
        message: null,
      }
    );
  }

  async function inputFirst(count) {
    const visible = (await allFieldEntries()).filter(entry => rectInViewport(entry.rect));
    // No field to type in: the keys go to the page, as with `I`.
    if (!visible.length) return { kind: "explicit_insert" };
    return focusFieldEntry(visible[Math.min(Math.max(count || 1, 1), visible.length) - 1]);
  }

  // `i`: a count says which field and one field needs no choosing; several are labeled.
  async function inputChoose(count) {
    if (count === null || count === undefined) {
      const choices = await controlTargets("only", "");
      if (choices.length > 1) return { kind: "targets", jump: "inputs", pattern: "", targets: choices };
      if (choices.length === 1) return pick(choices[0].id, false, false);
    }
    return inputFirst(count);
  }

  async function inputLast(count) {
    if (lastFieldFrame && lastFieldFrame.isConnected) {
      const sub = await evalInFrame(lastFieldFrame, { op: "frame_focus_last" });
      if (sub && sub.kind === "activated") return sub;
    }
    const last = lastInput();
    if (last && isEditable(last) && isRendered(last)) return focusField(last);
    const list = await allFieldEntries();
    if (list.length) return focusFieldEntry(list[Math.min(Math.max(count || 1, 1), list.length) - 1]);
    return { kind: "ok" };
  }

  async function inputStep(offset) {
    const list = await allFieldEntries();
    if (!list.length) return { kind: "ok" };
    const current = list.findIndex(entry => entry.active);
    let index;
    if (current === -1) {
      const shown = list.findIndex(entry => rectInViewport(entry.rect));
      const start = shown === -1 ? 0 : shown;
      index = offset > 0 ? start + offset - 1 : start + offset;
    } else {
      index = current + offset;
    }
    return focusFieldEntry(list[((index % list.length) + list.length) % list.length]);
  }

  // `<Esc>` in insert mode: the field or interactive canvas gives up the focus, in child frames too (`FRM-01`).
  async function blurField() {
    const editFrame = await focusedEditableFrame();
    if (editFrame) {
      await evalInFrame(editFrame, { op: "blur_field" });
    }
    const active = deepActiveElement();
    if (active && active !== editFrame && (active.localName === "iframe" || active.localName === "frame")) {
      await evalInFrame(active, { op: "blur_field" });
    }
    if (active && (isEditable(active) || active.localName === "canvas")) active.blur();
    return { kind: "ok" };
  }

  // `<C-u>`: delete back to the start of the current line without deleting a preceding newline.
  async function editDeleteToLineStart() {
    const editFrame = await focusedEditableFrame();
    if (editFrame) return (await evalInFrame(editFrame, { op: "edit_delete_to_line_start" })) || { kind: "ok" };
    const field = deepActiveElement();
    if (!isEditable(field) || field.localName === "select") return { kind: "ok" };
    if (isTextField(field)) {
      try {
        if (typeof field.selectionStart === "number" && typeof field.selectionEnd === "number") {
          const start = field.selectionStart;
          const end = field.selectionEnd;
          if (start !== end) {
            document.execCommand("delete", false, null);
            return { kind: "ok" };
          }
          const value = field.value || "";
          const lineStart = start > 0 ? value.lastIndexOf("\n", start - 1) + 1 : 0;
          if (lineStart < start) {
            field.setSelectionRange(lineStart, start);
            document.execCommand("delete", false, null);
          }
          return { kind: "ok" };
        }
      } catch (_) {}
      if (field.value) {
        if (typeof field.select === "function") field.select();
        document.execCommand("delete", false, null);
      }
      return { kind: "ok" };
    }
    const sel = getSelection();
    if (sel && sel.rangeCount) {
      if (sel.isCollapsed && typeof sel.modify === "function") {
        sel.modify("extend", "backward", "lineboundary");
      }
      if (!sel.isCollapsed) {
        document.execCommand("delete", false, null);
      }
    }
    return { kind: "ok" };
  }

  async function editDeleteToLineEnd() {
    const editFrame = await focusedEditableFrame();
    if (editFrame) return (await evalInFrame(editFrame, { op: "edit_delete_to_line_end" })) || { kind: "ok" };
    const field = deepActiveElement();
    if (!isEditable(field) || field.localName === "select") return { kind: "ok" };
    if (isTextField(field)) {
      try {
        if (typeof field.selectionStart === "number" && typeof field.selectionEnd === "number") {
          const start = field.selectionStart;
          const end = field.selectionEnd;
          if (start !== end) {
            document.execCommand("delete", false, null);
            return { kind: "ok" };
          }
          const value = field.value || "";
          const nl = value.indexOf("\n", start);
          const lineEnd = nl === -1 ? value.length : nl;
          if (start < lineEnd) {
            field.setSelectionRange(start, lineEnd);
            document.execCommand("delete", false, null);
          }
          return { kind: "ok" };
        }
      } catch (_) {}
      return { kind: "ok" };
    }
    const sel = getSelection();
    if (sel && sel.rangeCount) {
      if (sel.isCollapsed && typeof sel.modify === "function") {
        sel.modify("extend", "forward", "lineboundary");
      }
      if (!sel.isCollapsed) {
        document.execCommand("delete", false, null);
      }
    }
    return { kind: "ok" };
  }

  async function editDeleteCharForward() {
    const editFrame = await focusedEditableFrame();
    if (editFrame) return (await evalInFrame(editFrame, { op: "edit_delete_char_forward" })) || { kind: "ok" };
    const field = deepActiveElement();
    if (!isEditable(field) || field.localName === "select") return { kind: "ok" };
    document.execCommand("forwardDelete", false, null);
    return { kind: "ok" };
  }

  function isTextField(element) {
    return !!element && (element.localName === "input" || element.localName === "textarea");
  }

  // Put a yank where the caret is, or over the put the caret still sits at the end of. The editor's own insert keeps
  // undo and fires input events, so the page sees typing.
  async function yankPut(text, index, replace) {
    const editFrame = await focusedEditableFrame();
    if (editFrame) {
      const sub = await evalInFrame(editFrame, { op: "yank_put", text, index, replace });
      if (sub && sub.kind === "put") {
        const box = frameBox(editFrame);
        const flash = Array.isArray(sub.flash)
          ? sub.flash.map(r => {
              const m = fromFrame(box, r);
              return { x: m.x, y: m.y, width: m.width, height: m.height };
            })
          : [];
        return { kind: "put", ok: !!sub.ok, text: sub.text, flash };
      }
    }
    const field = deepActiveElement();
    if (!isEditable(field) || field.localName === "select") return { kind: "put", ok: false, text };
    const last = replace ? cyclingPut() : null;
    if (last && isTextField(field)) field.setSelectionRange(last.end - last.length, last.end);
    document.execCommand("insertText", false, text);
    lastPut = isTextField(field) ? { field, end: field.selectionEnd, length: text.length, index } : null;
    const rect = field.getBoundingClientRect();
    return { kind: "put", ok: true, text, flash: [plainRect(rect)] };
  }

  function cyclingPut() {
    const field = deepActiveElement();
    return lastPut && lastPut.field === field && field.selectionStart === lastPut.end && field.selectionEnd === lastPut.end
      ? lastPut
      : null;
  }

  // Which yank `<A-p>` (older, step 1) or `<A-n>` (newer, step -1) puts: the next one from the put the caret sits
  // after, or the newest.
  async function yankCycle(step) {
    const editFrame = await focusedEditableFrame();
    if (editFrame) return (await evalInFrame(editFrame, { op: "yank_cycle", step })) || { kind: "ok" };
    const field = deepActiveElement();
    if (!isEditable(field) || field.localName === "select") return { kind: "ok" };
    const last = cyclingPut();
    return { kind: "cycle", index: last ? Math.max(last.index + step, 0) : 0 };
  }

  // ---------------------------------------------------------------------------------------------------------------
  // Picking a target
  // ---------------------------------------------------------------------------------------------------------------

  // A field takes the focus in insert mode; any other control is pressed by the browser where it is on top (`ctrl`
  // holds Ctrl on capital hints so page handlers run, `JMP-03`); text moves the cursor (`FRM-01`).
  async function pick(id, newTab, extend) {
    const entry = pickable.get(id);
    if (!entry) return { kind: "ok" };
    if (entry.scroller) {
      if (!entry.scroller.isConnected) return { kind: "scroll_focus", active: false, reason: "none" };
      return pinLocalScroller(entry.scroller, "lock");
    }
    if (entry.frame) {
      if (!entry.frame.isConnected) return { kind: "ok" };
      if (entry.isScroller) {
        return focusScrollerEntry(
          { frame: entry.frame, childId: entry.childId, label: entry.label, rect: frameBox(entry.frame), axis: "y" },
          "lock"
        );
      }
      if (entry.isVisual) {
        const sameFrame = activeVisualFrame === entry.frame;
        if (!sameFrame) {
          const sel = getSelection();
          if (sel) sel.removeAllRanges();
        }
        activeVisualFrame = entry.frame;
        const sub = await evalInFrame(entry.frame, {
          op: "jump_pick",
          id: entry.childId,
          new_tab: !!newTab,
          extend: !!(extend && sameFrame),
        });
        return mapFrameVisualState(entry.frame, sub, true);
      }
      const box = frameBox(entry.frame);
      const sub = await evalInFrame(entry.frame, {
        op: "jump_pick",
        id: entry.childId,
        new_tab: !!newTab,
        extend: !!extend,
      });
      if (!sub) return { kind: "ok" };
      if (sub.kind === "press") {
        if (activePinnedElement() || (pinnedFrame && pinnedFrame !== entry.frame)) {
          clearPinnedScroller("auto_clear", true);
        }
        return {
          kind: "press",
          x: box.left + sub.x * box.scaleX,
          y: box.top + sub.y * box.scaleY,
          ctrl: !!sub.ctrl,
        };
      }
      if (sub.kind === "activated" && sub.mode === "i") {
        lastFieldFrame = entry.frame;
        try {
          entry.frame.focus();
        } catch (_) {}
      }
      return sub;
    }
    if (entry.canvasCell) {
      const element = entry.canvasCell;
      if (!element.isConnected) return { kind: "ok" };
      const pinnedEl = activePinnedElement();
      if (pinnedEl && !composedContains(pinnedEl, element)) {
        clearPinnedScroller("auto_clear", true);
      } else if (pinnedFrame) {
        clearPinnedScroller("auto_clear", true);
      }
      const rect = element.getBoundingClientRect();
      return {
        kind: "press",
        x: rect.left + rect.width * entry.relX,
        y: rect.top + rect.height * entry.relY,
        ctrl: !!newTab,
      };
    }
    if (entry.control) {
      const element = entry.control;
      if (!element.isConnected) return { kind: "ok" };
      // Clicking a control outside the pinned scroll region naturally releases the scroll pin.
      const pinnedEl = activePinnedElement();
      if (pinnedEl && !composedContains(pinnedEl, element)) {
        clearPinnedScroller("auto_clear", true);
      } else if (pinnedFrame) {
        clearPinnedScroller("auto_clear", true);
      }
      if (isEditable(element)) {
        lastFieldFrame = null;
        return focusField(element);
      }
      const point = pointOf(element);
      return { kind: "press", x: point.x, y: point.y, ctrl: !!newTab };
    }
    activeVisualFrame = null;
    if (entry.paragraph) {
      visualPreferredX = null;
      const range = entry.paragraph;
      getSelection().setBaseAndExtent(range.startContainer, range.startOffset, range.endContainer, range.endOffset);
      reveal();
      return visualState(true);
    }
    if (entry.caret) return moveCaret(entry.caret.node, entry.caret.offset, extend);
    return { kind: "ok" };
  }

  // ---------------------------------------------------------------------------------------------------------------
  // CAPTCHA actions, fill, touch drag & top-window refocus (`CAP-05`..`CAP-07`)
  // ---------------------------------------------------------------------------------------------------------------

  function refocusTop() {
    try {
      const focused = document.activeElement;
      if (focused && (focused.localName === "iframe" || focused.localName === "frame")) {
        focused.blur();
      }
      window.focus();
    } catch (_) {}
    return { kind: "ok" };
  }

  async function captchaAction(action) {
    const purposes = action === "audio" ? ["audio", "visual"] : [action];
    const targets = await controlTargets("include", "", "captcha");
    let chosen = null;
    for (const p of purposes) {
      chosen = targets.find(each => each.purpose === p);
      if (chosen) break;
    }
    if (!chosen) return { kind: "ok" };
    const result = await pick(chosen.id, false, false);
    if (result && result.kind === "press") {
      refocusTop();
    }
    return result;
  }

  function isTypeableField(element) {
    if (!element) return false;
    if (element.localName === "textarea" || element.isContentEditable) return true;
    return (
      element.localName === "input" &&
      !/^(checkbox|radio|button|submit|image|file|range|color|hidden)$/i.test(element.type || "text")
    );
  }

  async function captchaFill(text) {
    const val = String(text || "");
    const targets = await controlTargets("include", "", "captcha");
    const localOf = item => {
      const entry = pickable.get(item.id);
      return entry && entry.control ? entry.control : null;
    };
    const match =
      targets.find(each => each.purpose === "answer" && isTypeableField(localOf(each))) ||
      targets.find(each => isTypeableField(localOf(each)));
    const element = match ? localOf(match) : null;
    if (!element) {
      const remoteMatch = targets.find(each => each.purpose === "answer" && pickable.get(each.id)?.frame);
      if (remoteMatch) {
        const entry = pickable.get(remoteMatch.id);
        if (entry && entry.frame && entry.frame.isConnected) {
          return (await evalInFrame(entry.frame, { op: "captcha_fill", text: val })) || { kind: "ok" };
        }
      }
      return { kind: "ok" };
    }
    element.focus();
    if (element.localName === "input" || element.localName === "textarea") {
      try {
        const proto = element.localName === "textarea" ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
        const desc = Object.getOwnPropertyDescriptor(proto, "value");
        if (desc && typeof desc.set === "function") desc.set.call(element, val);
        else element.value = val;
      } catch (_) {
        element.value = val;
      }
    } else {
      const sel = getSelection();
      if (sel) sel.selectAllChildren(element);
      document.execCommand("insertText", false, val);
    }
    element.dispatchEvent(new Event("input", { bubbles: true }));
    element.dispatchEvent(new Event("change", { bubbles: true }));
    return { kind: "ok" };
  }

  let activeTouchFrame = null;
  let activeTouchTarget = null;

  async function dispatchTouch(stage, x, y, resetChain) {
    if (resetChain) {
      activeTouchFrame = null;
      activeTouchTarget = null;
    }
    const frames = visibleFrames();
    let inner = null;
    if (stage !== "start" && activeTouchFrame) {
      inner = activeTouchFrame.isConnected ? activeTouchFrame : null;
    } else if (stage === "start") {
      for (let i = frames.length - 1; i >= 0; i--) {
        const box = frameBox(frames[i]);
        if (x >= box.left && x < box.right && y >= box.top && y < box.bottom) {
          inner = frames[i];
          break;
        }
      }
      activeTouchFrame = inner;
    }
    if (inner) {
      const box = frameBox(inner);
      await evalInFrame(inner, {
        op: "dispatch_touch",
        stage,
        x: (x - box.left) / box.scaleX,
        y: (y - box.top) / box.scaleY,
        reset_chain: !!resetChain,
      });
      if (stage === "end") activeTouchFrame = null;
      return { kind: "ok" };
    }
    const typeMap = { start: "touchstart", move: "touchmove", end: "touchend" };
    const eventType = typeMap[stage];
    if (!eventType) return { kind: "ok" };
    const el =
      (stage === "start" ? deepElementFromPoint(x, y) : activeTouchTarget) ||
      deepElementFromPoint(x, y) ||
      document.body ||
      document.documentElement;
    if (stage === "start") activeTouchTarget = el;
    if (stage === "end") activeTouchTarget = null;
    if (!el) return { kind: "ok" };
    try {
      if (typeof Touch === "function" && typeof TouchEvent === "function") {
        const touchObj = new Touch({
          identifier: 0,
          target: el,
          clientX: x,
          clientY: y,
          pageX: x + scrollX,
          pageY: y + scrollY,
          screenX: x,
          screenY: y,
        });
        const list = stage === "end" ? [] : [touchObj];
        el.dispatchEvent(
          new TouchEvent(eventType, {
            bubbles: true,
            cancelable: true,
            composed: true,
            touches: list,
            targetTouches: list,
            changedTouches: [touchObj],
          })
        );
        return { kind: "ok" };
      }
    } catch (_) {}
    try {
      const ev = new UIEvent(eventType, { bubbles: true, cancelable: true, composed: true });
      const pt = { identifier: 0, target: el, clientX: x, clientY: y, pageX: x + scrollX, pageY: y + scrollY };
      ev.touches = stage === "end" ? [] : [pt];
      ev.targetTouches = stage === "end" ? [] : [pt];
      ev.changedTouches = [pt];
      el.dispatchEvent(ev);
    } catch (_) {}
    return { kind: "ok" };
  }

  // ---------------------------------------------------------------------------------------------------------------
  // Requests
  // ---------------------------------------------------------------------------------------------------------------

  async function jumpTargets(request) {
    const pattern = request.pattern || "";
    const topOnly = !!request.top_only;
    switch (request.jump) {
      case "hints": {
        const items = await controlTargets(request.include_fields ? "include" : "exclude", "", "all", topOnly);
        if (topOnly) {
          items.sort((a, b) => (Math.abs(a.y - b.y) > ROW_TOLERANCE ? a.y - b.y : a.x - b.x));
        }
        return items;
      }
      case "controls":
        return controlTargets("include", pattern, "all", topOnly);
      case "inputs":
        return controlTargets("only", "", "all", topOnly);
      case "scrollers":
        return scrollerTargets();
      case "text":
        return pattern ? textTargets(pattern) : [];
      case "words":
      case "land":
        return wordTargets();
      case "captcha":
        return controlTargets("include", "", "captcha", topOnly);
      case "challenge":
        return controlTargets("include", "", "challenge", topOnly);
    }
    return [];
  }

  globalThis.__zendiaAutomation = async function (requestJson) {
    try {
      const request = JSON.parse(requestJson);
      let response;
      switch (request.op) {
        case "init":
          if (request.watch_mutations) enableMutationWatch();
          watchStart(true);
          await initChildFrames(false);
          await rememberFocusedEditable();
          response = { kind: "ok" };
          break;
        case "glance_config":
          glanceTrigger = typeof request.trigger === "string" && request.trigger ? request.trigger : null;
          response = { kind: "ok" };
          break;
        case "download_keys_config":
          downloadForceKeys = typeof request.force === "string" ? request.force : null;
          downloadSkipKeys = typeof request.skip === "string" ? request.skip : null;
          response = { kind: "ok" };
          break;
        case "captcha_watch_scan":
          watchStart(true);
          await Promise.all(allFrames().map(frame => evalInFrame(frame, { op: "captcha_watch_scan" })));
          response = { kind: "ok" };
          break;
        case "captcha_live_state":
          response = { kind: "agent_result", data: await captchaLiveState() };
          break;
        case "captcha_open":
          response = { kind: "agent_result", data: await captchaOpen(request.round, !!request.skip) };
          break;
        case "captcha_sound":
          response = { kind: "agent_result", data: await captchaSound() };
          break;
        case "captcha_frame_inner":
          response = { kind: "agent_result", data: captchaFrameInner(!!request.want_parts) };
          break;
        case "captcha_inspect":
          response = {
            kind: "agent_result",
            data: await captchaInspect(!!request.stay, !!request.want_parts),
          };
          break;
        case "has_editable_focus":
          response = {
            kind: "editable_focus",
            editing: isEditable(deepActiveElement()) || (await anyChildFrameEditing()),
          };
          break;
        case "frame_fields": {
          const all = await allFieldEntries();
          response = {
            kind: "frame_fields",
            fields: all.map((entry, index) => ({ index, rect: entry.rect, active: entry.active })),
          };
          break;
        }
        case "frame_focus_field": {
          const all = await allFieldEntries();
          const chosen = all[request.index || 0];
          response = chosen ? await focusFieldEntry(chosen) : { kind: "ok" };
          break;
        }
        case "frame_focus_last": {
          if (lastFieldFrame && lastFieldFrame.isConnected) {
            const sub = await evalInFrame(lastFieldFrame, { op: "frame_focus_last" });
            if (sub && sub.kind === "activated") {
              response = sub;
              break;
            }
          }
          const last = lastInput();
          response = last && isEditable(last) && isRendered(last) ? focusField(last) : { kind: "ok" };
          break;
        }
        case "scroll_if_able":
          response = await scrollIfAble(request);
          break;
        case "frame_scrollers": {
          const all = await allScrollerEntries();
          response = {
            kind: "frame_scrollers",
            scrollers: all.map(entry => ({
              id: entry.id,
              rect: plainRect(entry.rect),
              axis: entry.axis,
              label: entry.label,
              active: entry.active,
            })),
          };
          break;
        }
        case "frame_focus_scroller": {
          const targetEl = scrollerMap.get(request.id);
          if (targetEl && targetEl.isConnected) {
            response = pinLocalScroller(targetEl, "lock");
          } else {
            const entries = await allScrollerEntries();
            const found = entries.find(e => e.id === request.id);
            response = found ? await focusScrollerEntry(found, "lock") : { kind: "scroll_focus", active: false };
          }
          break;
        }
        case "frame_focus_last_scroller": {
          const last = deref(lastPinnedElement);
          if (last && last.isConnected && isScrollerVisible(last) && scrollerAxis(last, true)) {
            response = pinLocalScroller(last, "lock");
          } else {
            response = { kind: "scroll_focus", active: false };
          }
          break;
        }
        case "frame_scroll_pinned": {
          const el = activePinnedElement();
          if (!el || !isScrollerVisible(el)) {
            clearPinnedScroller("auto_clear", false);
            response = { kind: "frame_scroll_pinned", active: false, handled: false };
            break;
          }
          const rect = visibleScrollerRect(el, null);
          if (!rect) {
            clearPinnedScroller("auto_clear", false);
            response = { kind: "frame_scroll_pinned", active: false, handled: false };
            break;
          }
          const vertical = request.motion !== "left" && request.motion !== "right";
          if (!canScroll(el, vertical)) {
            response = { kind: "frame_scroll_pinned", active: true, handled: false };
            break;
          }
          applyScrollToTarget(el, request);
          response = {
            kind: "frame_scroll_pinned",
            active: true,
            handled: true,
            rect: plainRect(rect),
            axis: scrollerAxis(el, true) || (vertical ? "y" : "x"),
            label: describeScroller(el, rect),
          };
          break;
        }
        case "frame_pinned_rect": {
          const el = activePinnedElement();
          const rect = el && isScrollerVisible(el) && scrollerAxis(el, true) ? visibleScrollerRect(el, null) : null;
          if (!el || !rect) {
            clearPinnedScroller("auto_clear", false);
            response = { kind: "frame_pinned_rect", active: false };
          } else {
            response = {
              kind: "frame_pinned_rect",
              active: true,
              rect: plainRect(rect),
              axis: scrollerAxis(el, true) || "y",
              label: describeScroller(el, rect),
            };
          }
          break;
        }
        case "frame_clear_pinned":
          clearPinnedScroller("reset", false);
          response = { kind: "ok" };
          break;
        case "has_copy_selection":
          response = await hasCopySelection();
          break;
        case "has_cut_selection":
          response = await hasCutSelection();
          break;
        case "copy_selection":
          response = await copySelection();
          break;
        case "cut_selection":
          response = await cutSelection();
          break;
        case "collect_controls":
          response = { kind: "raw_controls", items: await collectControlsRaw() };
          break;
        case "captcha_tokens":
          response = { kind: "captcha_tokens", tokens: await captchaTokens() };
          break;
        case "captcha_areas":
          response = {
            kind: "captcha_areas",
            areas: await captchaAreas(),
            captcha_tokens: window.top === window ? await captchaTokens() : 0,
            viewport: [innerWidth, innerHeight],
          };
          break;
        case "jump_scan": {
          if (request.watch_mutations) enableMutationWatch();
          const targets = await jumpTargets(request);
          const includeCaptchaMeta =
            request.jump === "captcha" || request.jump === "challenge" || request.jump === "hints";
          const includeAreas =
            request.jump === "captcha" || request.jump === "challenge" || targets.some(t => t.challenge);
          response = {
            kind: "targets",
            jump: request.jump,
            pattern: request.pattern || "",
            targets,
            captcha_tokens: includeCaptchaMeta ? await captchaTokens() : 0,
            captcha_areas: includeAreas ? await captchaAreas() : [],
            viewport: [innerWidth, innerHeight],
          };
          break;
        }
        case "jump_pick":
          response = await pick(request.id, !!request.new_tab, !!request.extend);
          break;
        case "captcha_fill":
          response = await captchaFill(request.text);
          break;
        case "dispatch_touch":
          response = await dispatchTouch(request.stage, request.x, request.y, !!request.reset_chain);
          break;
        case "refocus_top":
          response = refocusTop();
          break;
        case "scroll":
          response = await scroll(request);
          break;
        case "scroll_choose":
          response = await scrollChoose(request.count);
          break;
        case "scroll_last":
          response = await scrollLast(request.count);
          break;
        case "scroll_step":
          response = await scrollStep(request.delta || 1);
          break;
        case "scroll_reset":
          response = scrollReset();
          break;
        case "input_choose":
          response = await inputChoose(request.count);
          break;
        case "input_first":
          response = await inputFirst(request.count);
          break;
        case "input_last":
          response = await inputLast(request.count);
          break;
        case "input_step":
          response = await inputStep(request.delta || 1);
          break;
        case "blur_field":
          response = await blurField();
          break;
        case "edit_delete_to_line_start":
          response = await editDeleteToLineStart();
          break;
        case "edit_delete_to_line_end":
          response = await editDeleteToLineEnd();
          break;
        case "edit_delete_char_forward":
          response = await editDeleteCharForward();
          break;
        case "visual_enter":
          // Visual mode starts from the page as it is now; the keys after it reuse what's read here.
          pageTextCached = null;
          response = await visualEnter();
          break;
        case "visual_exit":
          response = await visualExit();
          break;
        case "visual_yank":
          response = await visualYank();
          break;
        case "visual_swap_ends":
          response = await visualSwapEnds();
          break;
        case "visual_move":
          response = await visualMove(request.motion, request.count);
          break;
        case "visual_text_object":
          response = await visualObject(request.keys || "iw", request.count);
          break;
        case "caret":
          response = await visualCaret();
          break;
        case "yank_put":
          response = await yankPut(request.text, request.index || 0, !!request.replace);
          break;
        case "yank_cycle":
          response = await yankCycle(request.step || 1);
          break;
        case "captcha_action":
          response = await captchaAction(request.action);
          break;
        case "toggle_reader_mode":
          response = await extractReaderArticle(false);
          break;
        case "readerable_check":
          response = readerableCheck();
          break;
        case "extract_reader_article":
          response = await extractReaderArticle(!!request.for_simplify);
          break;
        case "reader_restore_scroll":
          response = readerRestoreScroll(request.x, request.y);
          break;
        case "element_box_of":
          response = elementBoxOf(request.path || [], request.tag || "");
          break;
        case "element_box_at":
          response = elementBoxAt(request.x, request.y);
          break;
        case "focused_box":
          response = focusedBox();
          break;
        case "login_watch":
          loginStart();
          autofillStart();
          response = loginScan();
          break;
        case "login_fill":
          response = loginFill(request);
          break;
        case "fields_fill":
          response = autofillFill(request);
          break;
        case "page_info":
          response = { kind: "agent_result", data: pageInfo() };
          break;
        case "agent_observe":
          response = { kind: "agent_result", data: await agentObserve(request) };
          break;
        case "agent_act":
          response = { kind: "agent_result", data: await agentAct(request) };
          break;
        case "agent_extract":
          response = { kind: "agent_result", data: await agentExtract(request) };
          break;
        case "agent_fetch":
          response = { kind: "agent_result", data: await agentFetch(request) };
          break;
        case "agent_version":
          response = { kind: "agent_result", data: await agentVersion(request) };
          break;
        case "agent_network_start":
          agentNetworkStart();
          response = { kind: "ok" };
          break;
        case "agent_network_drain":
          response = { kind: "agent_result", data: agentNetworkDrain() };
          break;
        case "agent_media_check":
          response = { kind: "agent_result", data: await agentMediaCheck(request) };
          break;
        case "agent_media_snapshot":
          response = { kind: "agent_result", data: await agentMediaSnapshotTree(request) };
          break;
        case "install_agent_ui_bridge":
          installAgentUiBridge(request.conversation_id || 0, request.page_id || "");
          response = { kind: "ok" };
          break;
        case "install_web_channel":
          installWebChannel(String(request.allowed_origin || ""), String(request.channel_id || ""));
          response = { kind: "ok" };
          break;
        case "web_channel_to_content":
          sendWebChannelToContent(
            String(request.allowed_origin || ""),
            String(request.channel_id || ""),
            String(request.message_json || "{}")
          );
          response = { kind: "ok" };
          break;
        case "dictation_probe":
          response = { kind: "dictation_result", data: dictationProbe(request.site) };
          break;
        case "dictation_start":
          response = { kind: "dictation_result", data: dictationStart(request.site, !!request.by_script) };
          break;
        case "dictation_check_login":
          response = { kind: "dictation_result", data: dictationCheckLogin(request.site) };
          break;
        case "dictation_stop":
          response = { kind: "dictation_result", data: dictationStop(request.site) };
          break;
        case "dictation_cancel":
          response = { kind: "dictation_result", data: dictationCancel(request.site, !!request.live) };
          break;
        case "dictation_finish":
          response = { kind: "dictation_result", data: dictationFinish(request.site) };
          break;
        case "dictation_microphone":
          response = { kind: "dictation_result", data: dictationMicrophone(request.command, request.value) };
          break;
        case "dictation_revoke":
          response = { kind: "dictation_result", data: dictationRevoke() };
          break;
        case "web_chat_selection":
          response = { kind: "web_chat_result", data: webChatSelection(!!request.remember) };
          break;
        case "web_chat_page":
          response = { kind: "web_chat_result", data: webChatPage() };
          break;
        case "web_chat_image":
          response = {
            kind: "web_chat_result",
            data: webChatImage(request.click_x, request.click_y, request.mark, request.src),
          };
          break;
        case "web_chat_mark_images":
          response = { kind: "web_chat_result", data: webChatMarkImages() };
          break;
        case "web_chat_unmark_images":
          response = { kind: "web_chat_result", data: webChatUnmarkImages() };
          break;
        case "web_chat_replace":
          response = { kind: "web_chat_result", data: webChatReplace(String(request.text || "")) };
          break;
        case "web_chat_has_target":
          response = { kind: "web_chat_result", data: webChatHasTarget() };
          break;
        case "web_chat_probe":
          response = { kind: "web_chat_result", data: webChatProbe(String(request.site || "")) };
          break;
        case "web_chat_clear":
          response = { kind: "web_chat_result", data: webChatClear(String(request.site || "")) };
          break;
        case "page_upload_files":
          response = { kind: "web_chat_result", data: pageUploadFiles(request.files || []) };
          break;
        case "web_chat_attach":
          response = {
            kind: "web_chat_result",
            data: webChatAttach(String(request.site || ""), String(request.way || "paste"), request.files || []),
          };
          break;
        case "web_chat_attachments_count":
          response = {
            kind: "web_chat_result",
            data: webChatAttachmentsCount(String(request.site || ""), request.names || []),
          };
          break;
        case "web_chat_insert_text":
          response = {
            kind: "web_chat_result",
            data: webChatInsertText(String(request.site || ""), String(request.text || "")),
          };
          break;
        case "web_chat_send_button":
          response = { kind: "web_chat_result", data: webChatSendButton(String(request.site || "")) };
          break;
        case "web_chat_focus_composer":
          response = { kind: "web_chat_result", data: webChatFocusComposer(String(request.site || "")) };
          break;
        case "web_chat_drop_data":
          response = {
            kind: "web_chat_result",
            data: webChatDropData(
              String(request.site || ""),
              request.text != null ? String(request.text) : null,
              Array.isArray(request.urls) ? request.urls.map(String) : [],
              request.title != null ? String(request.title) : null,
              typeof request.x === "number" ? request.x : null,
              typeof request.y === "number" ? request.y : null
            ),
          };
          break;
        case "link_text":
          response = { kind: "link_text", text: linkText(String(request.url || "")) };
          break;
        case "collect_links":
          response = collectLinks(String(request.scope || "page"));
          break;
        case "media_snapshot":
          response = collectMediaSnapshot();
          break;
        case "media_element_control":
          response = runMediaElementControl(
            String(request.action || ""),
            request.value,
            request.text,
            request.video_ref
          );
          break;
        case "pip_config":
          pipConfig.videoToggleEnabled = !!request.video_toggle_enabled;
          pipConfig.respectDisablePip = request.respect_disable_pip !== false;
          if (typeof request.min_video_secs === "number" && request.min_video_secs >= 0) {
            pipConfig.minVideoSecs = request.min_video_secs;
          }
          if (!pipConfig.videoToggleEnabled) pipHoverLeave();
          response = { kind: "ok" };
          break;
        case "serialize_page":
          response = serializePage(String(request.files_dir || "files"));
          break;
        case "serialize_for_print":
          response = serializeForPrint(!!request.selection_only);
          break;
        case "print_layout":
          response = await printLayout(!!request.backgrounds);
          break;
        case "pdf_print_capture":
          response = await pdfPrintCapture(
            Number(request.width || 0),
            Number(request.height || 0),
            !!request.wants_document
          );
          break;
        case "pdf_print_pages":
          response = pdfPrintPagesFrom(Number(request.first || 0), Number(request.most_characters || 0));
          break;
        case "pdf_print_document":
          response = pdfPrintDocumentFrom(Number(request.first || 0), Number(request.most_characters || 0));
          break;
        case "can_horizontal_scroll":
          response = checkHorizontalScroll(
            Number(request.probe_id || 0),
            Number(request.x || 0),
            Number(request.y || 0),
            Number(request.delta_x || 0)
          );
          break;
        default:
          response = { kind: "message", text: "Unknown automation request: " + request.op };
      }
      return JSON.stringify(response);
    } catch (error) {
      return JSON.stringify({ kind: "message", text: String(error) });
    }
  };

  // "Save Page As…" ("Web Page, complete"): a copy of the document whose images, stylesheets, scripts, icons and
  // media point into `filesDir`, the list of what to fetch there, and the page's text for "Text Files".
  function serializePage(filesDir) {
    const doc = document;
    const clone = doc.documentElement.cloneNode(true);
    const resources = [];
    const seen = new Map();
    let count = 0;
    const localFor = raw => {
      if (!raw) return null;
      let absolute;
      try {
        absolute = new URL(raw, doc.baseURI).href;
      } catch (error) {
        return null;
      }
      if (!/^https?:/i.test(absolute)) return null;
      if (seen.has(absolute)) return seen.get(absolute);
      count += 1;
      let name = absolute.split(/[?#]/)[0].split("/").pop() || "file";
      name = name.replace(/[^A-Za-z0-9._-]/g, "_").slice(0, 80) || "file";
      const path = filesDir + "/" + count + "-" + name;
      seen.set(absolute, path);
      resources.push({ url: absolute, path });
      return path;
    };
    // Resources inside stylesheets (backgrounds, fonts, imports) are saved too, as Firefox saves them: a stylesheet
    // the page can read becomes a file of its own whose url()s point at the saved copies, beside them in the folder.
    const sheetFiles = new Map();
    const inFolder = path => path.slice(filesDir.length + 1);
    const rewriteCss = (css, base, fromFolder) => {
      const local = raw => {
        if (/^(data|blob|about):/i.test(raw) || raw.startsWith("#")) return null;
        const path = localFor(new URL(raw, base).href);
        return path ? encodeURI(fromFolder ? inFolder(path) : path) : null;
      };
      const safe = raw => {
        try {
          return local(raw);
        } catch (error) {
          return null;
        }
      };
      // Imports first, kept aside so that the url() pass leaves them alone: a saved sheet's import points at its file,
      // any other at its address.
      const imports = [];
      const withoutImports = css.replace(/@import\s+(?:url\(\s*)?(['"]?)([^'")\s;]+)\1\s*\)?/g, (match, quote, url) => {
        let absolute = null;
        try {
          absolute = new URL(url, base).href;
        } catch (error) {
          return match;
        }
        const sheet = sheetFiles.get(absolute);
        imports.push('@import url("' + (sheet ? encodeURI(fromFolder ? inFolder(sheet) : sheet) : absolute) + '")');
        return "\u0000" + (imports.length - 1) + "\u0000";
      });
      return withoutImports
        .replace(/url\(\s*(['"]?)([^'")]+)\1\s*\)/g, (match, quote, url) => {
          const path = safe(url.trim());
          return path ? 'url("' + path + '")' : match;
        })
        .replace(/\u0000(\d+)\u0000/g, (match, index) => imports[Number(index)]);
    };
    // A readable sheet (same site or CORS) and the sheets it imports, deepest first; `null` if it cannot be read.
    const saveSheet = sheet => {
      if (!sheet || !sheet.href) return null;
      if (sheetFiles.has(sheet.href)) return sheetFiles.get(sheet.href);
      let rules;
      try {
        rules = Array.from(sheet.cssRules);
      } catch (error) {
        return null;
      }
      for (const rule of rules) {
        if (rule.styleSheet) saveSheet(rule.styleSheet);
      }
      count += 1;
      let name = sheet.href.split(/[?#]/)[0].split("/").pop() || "style.css";
      name = name.replace(/[^A-Za-z0-9._-]/g, "_").slice(0, 80) || "style.css";
      if (!/\.css$/i.test(name)) name += ".css";
      const path = filesDir + "/" + count + "-" + name;
      sheetFiles.set(sheet.href, path);
      seen.set(sheet.href, path);
      const css = rewriteCss(rules.map(rule => rule.cssText).join("\n"), sheet.href, true);
      resources.push({ url: sheet.href, path, content: css });
      return path;
    };
    for (const link of doc.querySelectorAll('link[rel~="stylesheet" i][href]')) saveSheet(link.sheet);
    for (const style of doc.querySelectorAll("style")) {
      try {
        for (const rule of Array.from(style.sheet ? style.sheet.cssRules : [])) {
          if (rule.styleSheet) saveSheet(rule.styleSheet);
        }
      } catch (error) {}
    }
    // Zendia's own helpers (hint overlays, reader overlay, PiP styles) are not part of the page.
    clone.querySelectorAll('[id^="__zendia"], [id^="zendia-"]').forEach(el => el.remove());
    clone.querySelectorAll("base").forEach(el => el.remove());
    clone.querySelectorAll("style").forEach(el => {
      el.textContent = rewriteCss(el.textContent || "", doc.baseURI, false);
    });
    clone.querySelectorAll("[style]").forEach(el => {
      el.setAttribute("style", rewriteCss(el.getAttribute("style"), doc.baseURI, false));
    });
    const attributes = [
      ["img", "src"],
      ["script", "src"],
      ["link", "href"],
      ["source", "src"],
      ["video", "src"],
      ["video", "poster"],
      ["audio", "src"],
      ["input", "src"],
    ];
    for (const [tag, attribute] of attributes) {
      clone.querySelectorAll(tag + "[" + attribute + "]").forEach(el => {
        if (tag === "link" && !/stylesheet|icon/i.test(el.getAttribute("rel") || "")) return;
        const local = localFor(el.getAttribute(attribute));
        if (local) el.setAttribute(attribute, encodeURI(local));
      });
    }
    // A saved page shows the picture it had; other candidates would point back at the site.
    clone.querySelectorAll("img[srcset], source[srcset]").forEach(el => el.removeAttribute("srcset"));
    const type = doc.doctype;
    const doctype = type
      ? "<!DOCTYPE " + type.name + (type.publicId ? ' PUBLIC "' + type.publicId + '"' : "") +
        (type.systemId ? ' "' + type.systemId + '"' : "") + ">\n"
      : "";
    return {
      kind: "page_serialized",
      html: doctype + clone.outerHTML,
      title: doc.title || "",
      url: doc.URL,
      text: doc.body ? doc.body.innerText : "",
      resources,
    };
  }

  // Printing: a static copy of the document to load into the print view (Firefox prints a static clone too).
  function serializeForPrint(selectionOnly) {
    const doc = document;
    const selection = window.getSelection();
    const hasSelection = !!selection && selection.rangeCount > 0 && !selection.isCollapsed &&
      String(selection).trim().length > 0;
    const absolute = (raw, base) => {
      try {
        return new URL(raw, base).href;
      } catch (error) {
        return raw;
      }
    };
    const withAbsoluteUrls = (css, base) =>
      css
        .replace(/url\(\s*(['"]?)([^'")]+)\1\s*\)/g, (match, quote, url) =>
          /^(data|blob|about):/i.test(url) ? match : "url(" + quote + absolute(url, base) + quote + ")")
        .replace(/@import\s+(['"])([^'"]+)\1/g, (match, quote, url) => "@import " + quote + absolute(url, base) + quote);
    const live = Array.from(doc.querySelectorAll("*"));
    const clone = doc.documentElement.cloneNode(true);
    // NB: The copy's elements come in the same order as the document's (the root first), so each is its live one's.
    const copies = [clone, ...clone.querySelectorAll("*")];
    const sheets = [];
    const sheetOf = el => {
      if (el.tagName === "STYLE") return { css: el.textContent || "", base: doc.baseURI };
      try {
        const rules = el.sheet && el.sheet.cssRules;
        if (!rules) return null;
        return { css: Array.from(rules, rule => rule.cssText).join("\n"), base: el.sheet.href || doc.baseURI };
      } catch (error) {
        return null;
      }
    };
    // Content in open and closed shadow roots (web components) goes along as declarative shadow DOM, with the
    // stylesheets the roots adopted; cloneNode leaves it out.
    const shadowRoots = [];
    const collectShadowRoots = root => root.querySelectorAll("*").forEach(el => {
      const sr = shadowRootOf(el);
      if (sr) {
        shadowRoots.push(sr);
        collectShadowRoots(sr);
      }
    });
    collectShadowRoots(doc);
    const adoptedCss = root => Array.from(root.adoptedStyleSheets || [], sheet => {
      try {
        return Array.from(sheet.cssRules, rule => rule.cssText).join("\n");
      } catch (error) {
        return "";
      }
    }).join("\n");
    // No script runs in the copy, inside shadow content (template contents, nested) included.
    const stripScripts = root => {
      root.querySelectorAll("script, noscript").forEach(el => el.remove());
      root.querySelectorAll("*").forEach(el => {
        for (const attribute of Array.from(el.attributes)) {
          if (/^on/i.test(attribute.name)) el.removeAttribute(attribute.name);
        }
      });
      root.querySelectorAll("template").forEach(template => stripScripts(template.content));
    };
    const shadowHtml = root => {
      let html;
      try {
        html = root.getHTML({ serializableShadowRoots: true, shadowRoots });
      } catch (error) {
        html = root.innerHTML;
      }
      const css = adoptedCss(root);
      return (css ? "<style>" + css + "</style>" : "") + html;
    };
    live.forEach((el, index) => {
      const copy = copies[index];
      if (!copy || copy.tagName !== el.tagName) return;
      const tag = el.tagName;
      const sr = shadowRootOf(el);
      if (sr) {
        const template = doc.createElement("template");
        template.setAttribute("shadowrootmode", "open");
        template.innerHTML = shadowHtml(sr);
        stripScripts(template.content);
        copy.insertBefore(template, copy.firstChild);
      }
      if (tag === "INPUT") {
        const type = (el.type || "").toLowerCase();
        if (type === "checkbox" || type === "radio") {
          if (el.checked) copy.setAttribute("checked", "");
          else copy.removeAttribute("checked");
        } else if (type !== "password" && type !== "file") {
          copy.setAttribute("value", el.value);
        }
      } else if (tag === "TEXTAREA") {
        copy.textContent = el.value;
      } else if (tag === "SELECT") {
        Array.from(el.options).forEach((option, i) => {
          const copied = copy.options && copy.options[i];
          if (!copied) return;
          if (option.selected) copied.setAttribute("selected", "");
          else copied.removeAttribute("selected");
        });
      } else if (tag === "CANVAS") {
        try {
          const img = doc.createElement("img");
          img.src = el.toDataURL();
          for (const attribute of ["class", "id", "style", "width", "height"]) {
            if (el.hasAttribute(attribute)) img.setAttribute(attribute, el.getAttribute(attribute));
          }
          copy.replaceWith(img);
        } catch (error) {
          // A canvas with pictures of other sites cannot be read; it prints empty.
        }
      } else if (tag === "IMG") {
        if (el.currentSrc) copy.setAttribute("src", el.currentSrc);
        copy.removeAttribute("srcset");
        copy.removeAttribute("loading");
      } else if (tag === "STYLE" || (tag === "LINK" && /(^|\s)stylesheet(\s|$)/i.test(el.rel || ""))) {
        const sheet = sheetOf(el);
        if (sheet) {
          const placeholder = doc.createElement("style");
          placeholder.setAttribute("data-zendia-print-sheet", String(sheets.length));
          if (el.hasAttribute("media")) placeholder.setAttribute("data-zendia-print-media", el.getAttribute("media"));
          sheets.push(withAbsoluteUrls(sheet.css, sheet.base));
          copy.replaceWith(placeholder);
        } else if (tag === "LINK") {
          copy.setAttribute("href", absolute(el.getAttribute("href"), doc.baseURI));
          if (el.hasAttribute("media")) {
            copy.setAttribute("data-zendia-print-media", el.getAttribute("media"));
            copy.removeAttribute("media");
          }
        }
      }
    });
    // The copy is not the page: no scripts run in it, and Zendia's own helpers are not printed.
    clone.querySelectorAll("script, noscript, base").forEach(el => el.remove());
    clone.querySelectorAll('[id^="__zendia"], [id^="zendia-"]').forEach(el => el.remove());
    clone.querySelectorAll("*").forEach(el => {
      for (const attribute of Array.from(el.attributes)) {
        if (/^on/i.test(attribute.name)) el.removeAttribute(attribute.name);
      }
    });
    if (selectionOnly && hasSelection) {
      // "Print selection only": the page's styles, with only the selected content in its body.
      const body = clone.querySelector("body") || clone.appendChild(doc.createElement("body"));
      body.replaceChildren();
      for (let i = 0; i < selection.rangeCount; i += 1) body.appendChild(selection.getRangeAt(i).cloneContents());
      body.querySelectorAll("script, noscript").forEach(el => el.remove());
      body.querySelectorAll("*").forEach(el => {
        for (const attribute of Array.from(el.attributes)) {
          if (/^on/i.test(attribute.name)) el.removeAttribute(attribute.name);
        }
      });
    }
    const head = clone.querySelector("head") || clone.insertBefore(doc.createElement("head"), clone.firstChild);
    const documentAdopted = adoptedCss(doc);
    if (documentAdopted) {
      const placeholder = doc.createElement("style");
      placeholder.setAttribute("data-zendia-print-sheet", String(sheets.length));
      sheets.push(withAbsoluteUrls(documentAdopted, doc.baseURI));
      head.appendChild(placeholder);
    }
    const base = doc.createElement("base");
    base.setAttribute("href", doc.baseURI);
    head.insertBefore(base, head.firstChild);
    const type = doc.doctype;
    const doctype = type ? "<!DOCTYPE " + type.name + ">\n" : "";
    return {
      kind: "print_snapshot",
      html: doctype + clone.outerHTML,
      title: doc.title || "",
      url: doc.URL,
      sheets,
      has_selection: hasSelection,
      scroll_fraction: (() => {
        const root = doc.scrollingElement || doc.documentElement;
        const range = root.scrollHeight - window.innerHeight;
        return range > 0 ? Math.min(1, Math.max(0, window.scrollY / range)) : 0;
      })(),
    };
  }

  // Printing a PDF tab. The viewer (pdfjs-zendia-print.mjs) draws the pages as they print and writes the document;
  // both are kept here until they are fetched.
  let pdfPrint = null;
  function isPdfViewer() {
    return !!(document.getElementById("viewerContainer") && document.getElementById("printButton"));
  }
  async function pdfPrintCapture(width, height, wantsDocument) {
    if (!isPdfViewer()) return { kind: "pdf_print_capture", pages: 0 };
    const capture = { pages: [], document: "" };
    const finished = await new Promise((done, fail) => {
      const stop = () => {
        clearInterval(watch);
        document.removeEventListener("zendiapdfprintpart", onPart);
      };
      let lastPart = Date.now();
      // Each page has its own time, so a long document has as much as it needs.
      const watch = setInterval(() => {
        if (Date.now() - lastPart < 90000) return;
        stop();
        fail(new Error("A page of the PDF could not be drawn for printing"));
      }, 1000);
      const onPart = event => {
        const colon = event.detail.indexOf(":");
        const kind = event.detail.slice(0, colon);
        const value = event.detail.slice(colon + 1);
        lastPart = Date.now();
        if (kind === "page") capture.pages.push(value);
        if (kind === "document") capture.document = value;
        if (kind === "error") {
          stop();
          fail(new Error(value));
        }
        if (kind === "done") {
          stop();
          done(JSON.parse(value));
        }
      };
      document.addEventListener("zendiapdfprintpart", onPart);
      const detail = JSON.stringify({ width, height, wants_document: wantsDocument });
      document.dispatchEvent(new CustomEvent("zendiapdfprint", { detail }));
    });
    pdfPrint = capture;
    return {
      kind: "pdf_print_capture",
      pages: capture.pages.length,
      document_characters: capture.document.length,
      rotation: finished.rotation,
      layers: finished.layers,
    };
  }
  function pdfPrintPagesFrom(first, mostCharacters) {
    const pngs = [];
    let characters = 0;
    for (const png of (pdfPrint?.pages || []).slice(first)) {
      characters += png.length;
      if (pngs.length > 0 && characters > mostCharacters) break;
      pngs.push(png);
    }
    // What was handed over with the last page is not needed again.
    if (pdfPrint && first + pngs.length >= pdfPrint.pages.length) pdfPrint.pages = [];
    return { kind: "pdf_print_pages", pngs };
  }
  function pdfPrintDocumentFrom(first, mostCharacters) {
    const written = pdfPrint?.document || "";
    if (pdfPrint && first + mostCharacters >= written.length) pdfPrint.document = "";
    return { kind: "pdf_print_document", base64: written.slice(first, first + mostCharacters) };
  }

  // Printing, in the print view: ready to be pictured, and where its pages must break.
  async function printLayout(backgrounds) {
    const doc = document;
    // A PDF's pages are drawn by the copy's own script; they take as long as the PDF needs.
    const pdfDeadline = Date.now() + 120000;
    while (doc.documentElement.hasAttribute("data-zendia-pdf-pending") && Date.now() < pdfDeadline) {
      await new Promise(done => setTimeout(done, 100));
    }
    const deadline = Date.now() + 8000;
    const settle = promise => Promise.race([promise, new Promise(done => setTimeout(done, Math.max(0, deadline - Date.now())))]);
    await settle(Promise.all(Array.from(doc.images, img =>
      img.complete ? null : new Promise(done => { img.addEventListener("load", done); img.addEventListener("error", done); }))));
    if (doc.fonts && doc.fonts.ready) await settle(doc.fonts.ready);
    const breaks = [];
    const all = Array.from(doc.querySelectorAll("*"));
    for (const el of all) {
      const style = getComputedStyle(el);
      if (!backgrounds) {
        const adjust = style.printColorAdjust || style.webkitPrintColorAdjust || "";
        if (adjust !== "exact") {
          el.style.setProperty("background-color", "transparent", "important");
          el.style.setProperty("background-image", "none", "important");
          el.style.setProperty("box-shadow", "none", "important");
          // Text that was light on a background now on white paper is darkened, as Firefox does, so it reads.
          const rgb = (style.color.match(/[\d.]+/g) || []).map(Number);
          if (rgb.length >= 3) {
            const luminance = (0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2]) / 255;
            if (luminance > 0.6) el.style.setProperty("color", "#1f1f1f", "important");
          }
        }
      }
      const forced = value => /^(page|always|left|right|recto|verso)$/.test(value || "");
      if (forced(style.breakBefore) || forced(style.pageBreakBefore) || forced(style.breakAfter) || forced(style.pageBreakAfter)) {
        const box = el.getBoundingClientRect();
        if (forced(style.breakBefore) || forced(style.pageBreakBefore)) breaks.push(box.top + window.scrollY);
        if (forced(style.breakAfter) || forced(style.pageBreakAfter)) breaks.push(box.bottom + window.scrollY);
      }
    }
    if (!backgrounds) {
      doc.documentElement.style.setProperty("background", "white", "important");
      if (doc.body) doc.body.style.setProperty("background-color", "transparent", "important");
    }
    await new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done)));
    const textRuns = [];
    const MAX_TEXT_RUNS = 16000;
    const collectTextRuns = root => {
      if (!root || textRuns.length >= MAX_TEXT_RUNS) return;
      const stack = [root];
      while (stack.length > 0 && textRuns.length < MAX_TEXT_RUNS) {
        const node = stack.pop();
        if (!node) continue;
        if (node.nodeType === 3) {
          const raw = node.nodeValue || "";
          const normalized = raw.replace(/\s+/g, " ").trim();
          if (!normalized) continue;
          const parent = node.parentElement;
          if (!parent) continue;
          const tag = (parent.tagName || "").toUpperCase();
          if (tag === "SCRIPT" || tag === "STYLE" || tag === "NOSCRIPT" || tag === "TEMPLATE") continue;
          const style = getComputedStyle(parent);
          if (style.display === "none" || style.visibility === "hidden" || parseFloat(style.opacity) === 0) continue;
          const fontSize = parseFloat(style.fontSize) || 12;
          try {
            const range = doc.createRange();
            range.selectNodeContents(node);
            const rects = range.getClientRects();
            if (rects.length === 1) {
              const r = rects[0];
              if (r.width > 0.5 && r.height > 0.5) {
                textRuns.push({
                  x: r.left + window.scrollX,
                  y: r.top + window.scrollY,
                  w: r.width,
                  h: r.height,
                  font_size: fontSize,
                  text: normalized,
                });
              }
            } else if (rects.length > 1) {
              // Multi-line text node: emit one run per visual line by splitting on word boundaries.
              const words = [];
              const re = /\S+/g;
              let m;
              while ((m = re.exec(raw)) !== null) {
                words.push({ start: m.index, end: m.index + m[0].length, word: m[0] });
              }
              let lineText = "";
              let lineBox = null;
              const flushLine = () => {
                if (lineText && lineBox && lineBox.w > 0.5 && lineBox.h > 0.5 && textRuns.length < MAX_TEXT_RUNS) {
                  textRuns.push({
                    x: lineBox.x,
                    y: lineBox.y,
                    w: lineBox.w,
                    h: lineBox.h,
                    font_size: fontSize,
                    text: lineText,
                  });
                }
                lineText = "";
                lineBox = null;
              };
              for (const w of words) {
                range.setStart(node, w.start);
                range.setEnd(node, w.end);
                const r = range.getBoundingClientRect();
                if (r.width <= 0.5 || r.height <= 0.5) continue;
                const rx = r.left + window.scrollX;
                const ry = r.top + window.scrollY;
                if (lineBox && Math.abs(ry - lineBox.y) > Math.max(fontSize * 0.5, 4)) {
                  flushLine();
                }
                if (!lineBox) {
                  lineBox = { x: rx, y: ry, w: r.width, h: r.height };
                  lineText = w.word;
                } else {
                  const right = Math.max(lineBox.x + lineBox.w, rx + r.width);
                  const bottom = Math.max(lineBox.y + lineBox.h, ry + r.height);
                  lineBox.x = Math.min(lineBox.x, rx);
                  lineBox.y = Math.min(lineBox.y, ry);
                  lineBox.w = right - lineBox.x;
                  lineBox.h = bottom - lineBox.y;
                  lineText += " " + w.word;
                }
              }
              flushLine();
            }
          } catch (_) {}
          continue;
        }
        if (node.nodeType === 1) {
          const tag = (node.tagName || "").toUpperCase();
          if (tag === "SCRIPT" || tag === "STYLE" || tag === "NOSCRIPT" || tag === "TEMPLATE") continue;
          const sr = shadowRootOf(node);
          if (sr && sr.childNodes) {
            for (let i = sr.childNodes.length - 1; i >= 0; i -= 1) stack.push(sr.childNodes[i]);
          }
        }
        if (node.childNodes) {
          for (let i = node.childNodes.length - 1; i >= 0; i -= 1) stack.push(node.childNodes[i]);
        }
      }
    };
    if (doc.body) collectTextRuns(doc.body);
    const links = [];
    const MAX_LINKS = 8000;
    for (const link of doc.querySelectorAll("a[href], area[href]")) {
      if (links.length >= MAX_LINKS) break;
      const url = String(link.href || "");
      if (!/^(https?|mailto|tel):/i.test(url) || url.length > 4096) continue;
      if (getComputedStyle(link).visibility === "hidden") continue;
      // A link around blocks has boxes without a size of its own; what is in it is what is clicked.
      let boxes = Array.from(link.getClientRects()).filter(box => box.width > 1 && box.height > 1);
      if (boxes.length === 0) {
        boxes = Array.from(link.children, child => child.getBoundingClientRect()).filter(box => box.width > 1 && box.height > 1);
      }
      for (const box of boxes) {
        links.push({ x: box.left + window.scrollX, y: box.top + window.scrollY, w: box.width, h: box.height, url });
      }
    }
    const root = doc.documentElement;
    return {
      kind: "print_layout",
      width: Math.max(root.scrollWidth, doc.body ? doc.body.scrollWidth : 0),
      height: Math.max(root.scrollHeight, doc.body ? doc.body.scrollHeight : 0),
      breaks: breaks.filter(y => y > 0),
      marker: (doc.querySelector('meta[name="zendia-print"]') || {}).content || "",
      text_runs: textRuns,
      links,
    };
  }

  function checkHorizontalScroll(probeId, x, y, deltaX) {
    if (!Number.isFinite(deltaX) || deltaX === 0) {
      return { kind: "horizontal_scrollability", probe_id: probeId, can_scroll: false };
    }
    try {
      // Visual viewport panning when pinch-zoomed keeps horizontal touchpad swipes on the page.
      var vv = window.visualViewport;
      if (vv && vv.scale > 1.01) {
        if (deltaX > 0 && vv.offsetLeft > 0.5) {
          return { kind: "horizontal_scrollability", probe_id: probeId, can_scroll: true };
        }
        if (deltaX < 0 && vv.offsetLeft + vv.width < window.innerWidth - 0.5) {
          return { kind: "horizontal_scrollability", probe_id: probeId, can_scroll: true };
        }
      }

      var checkDoc = function (doc, px, py) {
        var root = doc.documentElement;
        var body = doc.body;
        if (root) {
          var rootStyle = (doc.defaultView || window).getComputedStyle(root);
          if (rootStyle && rootStyle.overscrollBehaviorX === "none") return true;
        }
        if (body) {
          var bodyStyle = (doc.defaultView || window).getComputedStyle(body);
          if (bodyStyle && bodyStyle.overscrollBehaviorX === "none") return true;
        }

        // Pierce open shadow roots to find the deepest hit element at (px, py).
        var el = doc.elementFromPoint(px, py);
        var depth = 0;
        while (el && el.shadowRoot && typeof el.shadowRoot.elementFromPoint === "function" && depth < 12) {
          var inner = el.shadowRoot.elementFromPoint(px, py);
          if (!inner || inner === el) break;
          el = inner;
          depth++;
        }

        var win = doc.defaultView || window;
        var scrollingEl = doc.scrollingElement || root;
        var cur = el || scrollingEl;
        while (cur) {
          if (cur.tagName === "IFRAME" || cur.tagName === "FRAME") {
            try {
              var frameDoc = cur.contentDocument;
              if (frameDoc) {
                var r = cur.getBoundingClientRect();
                if (checkDoc(frameDoc, px - r.left, py - r.top)) return true;
              } else {
                return true;
              }
            } catch (_crossOrigin) {
              return true;
            }
          }
          var style = win.getComputedStyle(cur);
          if (style) {
            if (style.overscrollBehaviorX === "none") return true;
            var isRoot = cur === scrollingEl || cur === root || cur === body;
            var ox = style.overflowX;
            var scrollableStyle = isRoot
              ? ox !== "hidden" && ox !== "clip"
              : ox === "auto" || ox === "scroll" || ox === "overlay";
            if (scrollableStyle && cur.scrollWidth > cur.clientWidth + 1) {
              if (deltaX > 0 && cur.scrollLeft > 0.5) return true;
              if (deltaX < 0 && cur.scrollLeft + cur.clientWidth < cur.scrollWidth - 0.5) return true;
            }
          }
          if (cur.parentElement) {
            cur = cur.parentElement;
          } else {
            var rootNode = cur.getRootNode && cur.getRootNode();
            cur = rootNode && rootNode.host ? rootNode.host : null;
          }
        }
        return false;
      };

      var canScroll = checkDoc(document, x, y);
      return { kind: "horizontal_scrollability", probe_id: probeId, can_scroll: !!canScroll };
    } catch (_err) {
      return { kind: "horizontal_scrollability", probe_id: probeId, can_scroll: true };
    }
  }

  // ---------------------------------------------------------------------------------------------------------------
  // AI Agent Page Runtime (ported from ZendiaAgentContent.sys.mjs + network capture + UI bridge)
  // ---------------------------------------------------------------------------------------------------------------

  const AGENT_ROLES = [
    "button",
    "link",
    "checkbox",
    "radio",
    "switch",
    "tab",
    "menuitem",
    "menuitemcheckbox",
    "menuitemradio",
    "option",
    "gridcell",
    "combobox",
    "textbox",
    "searchbox",
    "spinbutton",
    "slider",
    "treeitem",
  ];
  const AGENT_SELECTOR = [
    "a[href]",
    "a",
    "button",
    "input",
    "textarea",
    "select",
    "summary",
    '[contenteditable="true"]',
    '[contenteditable=""]',
    '[contenteditable="plaintext-only"]',
    "[onclick]",
    '[tabindex]:not([tabindex="-1"])',
    ...AGENT_ROLES.map(role => '[role="' + role + '"]'),
  ].join(",");
  const AGENT_UNSAFE_TYPES = new Set(["file", "hidden"]);
  const AGENT_EDITABLE_ROLES = new Set(["textbox", "searchbox", "spinbutton", "slider"]);
  const AGENT_MAX_ELEMENTS = 250;
  const AGENT_MAX_TEXT = 6000;
  const AGENT_MAX_OPTIONS = 30;
  const AGENT_MIN_FRAME_SIZE = 8;
  const AGENT_MAX_FRAMES = 12;
  const AGENT_MAX_FRAME_DEPTH = 3;
  const AGENT_REVEAL_TIMEOUT_MS = 400;
  const AGENT_SHOW_TEXT = 4;
  const AGENT_MAX_OUTLINE = 60;
  const AGENT_MIN_ROWS = 5;
  const AGENT_MAX_DATA_REGIONS = 6;
  const AGENT_DATA_BUDGET_MS = 60;
  const AGENT_IN_VIEW_ROWS_MAX = 400;
  const AGENT_EXTRACT_ROWS = 100;
  const AGENT_EXTRACT_MAX_ROWS = 500;
  const AGENT_EXTRACT_MAX_CHARS = 30000;
  const AGENT_CELL_MAX = 200;
  const AGENT_FETCH_MAX_BYTES = 20 * 1024 * 1024;
  const AGENT_MAX_PAGERS = 8;
  const AGENT_PAGER_LABEL_MAX = 40;
  const AGENT_LABEL_MAX = 80;
  const AGENT_PAGER =
    /^(next|previous|prev|older|newer|first|last|more|next page|previous page|[<>‹›«»]+)$|\b(next|previous|prev)\s+page\b|\bpage\s+\d+\b|\b(load|show|view|see)\s+more\b|\b\d+\s*[-–]\s*\d+\b/i;

  const AGENT_LANDMARK_ROLES = new Set([
    "banner",
    "complementary",
    "contentinfo",
    "dialog",
    "alertdialog",
    "form",
    "main",
    "navigation",
    "region",
    "search",
  ]);
  const AGENT_IMPLICIT_LANDMARKS = {
    header: "banner",
    nav: "navigation",
    main: "main",
    aside: "complementary",
    footer: "contentinfo",
    dialog: "dialog",
    form: "form",
  };
  const AGENT_OUTLINE_SELECTOR = [
    "h1,h2,h3,h4,h5,h6,header,nav,main,aside,footer,dialog,form",
    '[role="heading"]',
    ...[...AGENT_LANDMARK_ROLES].map(role => '[role="' + role + '"]'),
  ].join(",");

  const AGENT_CELLS = [
    ":scope > td",
    ":scope > th",
    ":scope > [role=cell]",
    ":scope > [role=gridcell]",
    ":scope > [role=columnheader]",
    ":scope > [role=rowheader]",
  ].join(",");
  const AGENT_TABLES = "table,[role=table],[role=grid],[role=treegrid]";

  const AGENT_KEYS = {
    Enter: { code: "Enter", keyCode: 13 },
    Escape: { code: "Escape", keyCode: 27 },
    Tab: { code: "Tab", keyCode: 9 },
    Backspace: { code: "Backspace", keyCode: 8 },
    Delete: { code: "Delete", keyCode: 46 },
    ArrowUp: { code: "ArrowUp", keyCode: 38 },
    ArrowDown: { code: "ArrowDown", keyCode: 40 },
    ArrowLeft: { code: "ArrowLeft", keyCode: 37 },
    ArrowRight: { code: "ArrowRight", keyCode: 39 },
    Home: { code: "Home", keyCode: 36 },
    End: { code: "End", keyCode: 35 },
    PageUp: { code: "PageUp", keyCode: 33 },
    PageDown: { code: "PageDown", keyCode: 34 },
    Insert: { code: "Insert", keyCode: 45 },
    F1: { code: "F1", keyCode: 112 },
    F2: { code: "F2", keyCode: 113 },
    F3: { code: "F3", keyCode: 114 },
    F4: { code: "F4", keyCode: 115 },
    F5: { code: "F5", keyCode: 116 },
    F6: { code: "F6", keyCode: 117 },
    F7: { code: "F7", keyCode: 118 },
    F8: { code: "F8", keyCode: 119 },
    F9: { code: "F9", keyCode: 120 },
    F10: { code: "F10", keyCode: 121 },
    F11: { code: "F11", keyCode: 122 },
    F12: { code: "F12", keyCode: 123 },
    " ": { code: "Space", keyCode: 32 },
  };
  const AGENT_KEY_ALIASES = {
    space: " ",
    spacebar: " ",
    esc: "Escape",
    return: "Enter",
    del: "Delete",
    up: "ArrowUp",
    down: "ArrowDown",
    left: "ArrowLeft",
    right: "ArrowRight",
    pgup: "PageUp",
    pgdn: "PageDown",
    pagedown: "PageDown",
    pageup: "PageUp",
  };
  const AGENT_MODIFIER_KEYS = {
    shift: { key: "Shift", code: "ShiftLeft", keyCode: 16, flag: "shiftKey" },
    control: { key: "Control", code: "ControlLeft", keyCode: 17, flag: "ctrlKey" },
    ctrl: { key: "Control", code: "ControlLeft", keyCode: 17, flag: "ctrlKey" },
    alt: { key: "Alt", code: "AltLeft", keyCode: 18, flag: "altKey" },
    option: { key: "Alt", code: "AltLeft", keyCode: 18, flag: "altKey" },
    meta: { key: "Meta", code: "MetaLeft", keyCode: 91, flag: "metaKey" },
    cmd: { key: "Meta", code: "MetaLeft", keyCode: 91, flag: "metaKey" },
  };

  // CAPTCHA URL detection (unified with `nameOfUrl` so watch, jump, and agent_observe stay in sync).
  function agentCaptchaOfUrl(url) {
    return nameOfUrl(url);
  }

  let agentNextId = 1;
  let agentNextFrameNum = 1;
  let agentLastUserInputAt = 0;
  let agentSynthesizing = false;
  let agentSynthesizingUntil = 0;
  const agentFrameNumByEl = new WeakMap();
  const agentFrameElByNum = new Map();
  const agentPageState = {
    ids: new WeakMap(),
    nodes: new Map(),
    guards: new Map(),
    kinds: new Map(),
    regions: new Set(),
    version: 0,
    watching: false,
  };

  // Track real user input timestamps so agents wait when the user is actively interacting with the tab.
  for (const evtType of ["keydown", "pointerdown", "mousedown", "wheel"]) {
    window.addEventListener(
      evtType,
      ev => {
        if (!agentSynthesizing && Date.now() >= agentSynthesizingUntil && ev.isTrusted) {
          agentLastUserInputAt = Date.now();
        }
      },
      { capture: true, passive: true }
    );
  }

  function agentIsFxNode(node) {
    return !!(node && node.nodeType === 1 && node.getAttribute && node.getAttribute("data-zendia-agent-fx") === "1");
  }

  function agentWatch() {
    if (agentPageState.watching) return;
    agentPageState.watching = true;
    const bump = () => {
      agentPageState.version++;
    };
    try {
      new MutationObserver(records => {
        for (const rec of records) {
          if (agentIsFxNode(rec.target)) continue;
          if (rec.type === "childList") {
            const added = rec.addedNodes || [];
            const removed = rec.removedNodes || [];
            const allFx =
              (added.length > 0 || removed.length > 0) &&
              [...added].every(agentIsFxNode) &&
              [...removed].every(agentIsFxNode);
            if (allFx) continue;
          }
          agentPageState.version++;
          break;
        }
      }).observe(document, {
        subtree: true,
        childList: true,
        attributes: true,
        characterData: true,
      });
    } catch (_) {}
    for (const type of ["input", "change", "scroll", "resize", "load"]) {
      window.addEventListener(type, bump, { capture: true, passive: true });
    }
  }

  function agentIdentity(element) {
    let id = agentPageState.ids.get(element);
    if (!id) {
      id = agentNextId++;
      agentPageState.ids.set(element, id);
    }
    agentPageState.nodes.set(id, typeof WeakRef === "function" ? new WeakRef(element) : element);
    return id;
  }

  function agentDeref(entry) {
    if (!entry) return null;
    return typeof entry.deref === "function" ? entry.deref() : entry;
  }

  function agentVisible(element) {
    if (!element || !element.isConnected) return false;
    if (element.closest && element.closest('[aria-hidden="true"],[inert]')) return false;
    if (typeof element.checkVisibility === "function") {
      try {
        return element.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true, opacityProperty: true, visibilityProperty: true });
      } catch (_) {}
    }
    for (let each = element; each && each.nodeType === 1; each = composedParent(each)) {
      const style = getComputedStyle(each);
      if (!style || style.display === "none" || style.visibility === "hidden" || style.visibility === "collapse" || parseFloat(style.opacity) === 0) {
        return false;
      }
    }
    return element.getClientRects().length > 0;
  }

  function agentDisabled(element) {
    if (!element) return true;
    try {
      if (element.disabled || (element.matches && element.matches(":disabled"))) return true;
    } catch (_) {}
    return !!(element.closest && element.closest('[aria-disabled="true"]'));
  }

  function agentAccessibleName(element, seen) {
    if (!seen) seen = new Set();
    if (!element || seen.has(element)) return "";
    seen.add(element);
    const root = element.getRootNode ? element.getRootNode() : document;
    const referenced = (element.getAttribute("aria-labelledby") || "")
      .split(/\s+/)
      .filter(Boolean)
      .map(id => agentAccessibleName(root.getElementById ? root.getElementById(id) : document.getElementById(id), seen))
      .filter(Boolean)
      .join(" ");
    const type = element.getAttribute("type");
    const ownText = () => {
      const collect = nodes =>
        [...nodes]
          .map(node => {
            if (node.nodeType === 3) return node.textContent || "";
            if (node.nodeType === 1 && node.getAttribute("aria-hidden") !== "true") {
              return agentAccessibleName(node, seen);
            }
            return "";
          })
          .join(" ");
      const light = collect(element.childNodes);
      if (light.trim()) return light;
      const shadow = shadowRootOf(element);
      return shadow ? collect(shadow.childNodes) : "";
    };
    const labelsText = [...(element.labels || [])]
      .map(lbl => agentAccessibleName(lbl, seen))
      .filter(Boolean)
      .join(" ");
    const name =
      referenced ||
      element.getAttribute("aria-label") ||
      labelsText ||
      (["button", "submit", "reset"].includes(type) ? element.value : "") ||
      element.getAttribute("alt") ||
      (element.localName === "input" || element.localName === "select" ? "" : ownText()) ||
      element.getAttribute("title") ||
      element.getAttribute("placeholder") ||
      "";
    return String(name).replace(/\s+/g, " ").trim().slice(0, 120);
  }

  function agentRoleOf(element) {
    const explicit = element.getAttribute("role");
    if (AGENT_ROLES.includes(explicit)) return explicit;
    switch (element.localName) {
      case "button":
      case "summary":
        return "button";
      case "a":
        return "link";
      case "select":
        return "combobox";
      case "textarea":
        return "textbox";
      case "input": {
        const type = (element.getAttribute("type") || "text").toLowerCase();
        if (type === "checkbox" || type === "radio") return type;
        if (["button", "submit", "reset", "image"].includes(type)) return "button";
        if (type === "search") return "searchbox";
        if (type === "number") return "spinbutton";
        if (type === "range") return "slider";
        return "textbox";
      }
    }
    if (element.isContentEditable) return "textbox";
    if (element.hasAttribute && (element.hasAttribute("onclick") || element.hasAttribute("tabindex"))) {
      return "button";
    }
    try {
      const style = getComputedStyle(element);
      if (style && style.cursor === "pointer") return "button";
    } catch (_) {}
    return null;
  }

  function agentIsEditable(element, role) {
    if (element.readOnly || element.getAttribute("aria-readonly") === "true") return false;
    return (
      element.isContentEditable ||
      AGENT_EDITABLE_ROLES.has(role) ||
      (role === "combobox" && (element.localName === "input" || element.localName === "textarea"))
    );
  }

  function agentFieldValue(element, role) {
    if (
      ["checkbox", "radio", "switch", "button"].includes(role) ||
      ["checkbox", "radio", "submit", "reset", "button", "image"].includes(element.type)
    ) {
      return null;
    }
    if (element.localName === "input" && (element.getAttribute("type") || "").toLowerCase() === "password") {
      return null;
    }
    if ("value" in element && element.localName !== "button") {
      return String(element.value == null ? "" : element.value);
    }
    if (element.isContentEditable || role === "combobox") {
      return String(element.innerText || element.textContent || "").trim().slice(0, 200);
    }
    return null;
  }

  function agentGuardScopeOf(element) {
    return (
      (element.closest && element.closest('form,dialog,[role="dialog"],article,li,tr,[role="row"]')) ||
      element.parentElement
    );
  }

  function agentStableText(text) {
    return String(text || "").replace(/[$€£+\-−]?\d[\d.,:]*[%a-zA-Z]{0,2}(?![a-zA-Z])/g, "#");
  }

  function agentGuardOf(element) {
    return JSON.stringify([
      agentRoleOf(element),
      agentAccessibleName(element),
      agentDisabled(element),
      element.getAttribute("href"),
    ]);
  }

  const AGENT_SKIP_POINTER_TAGS = new Set([
    "html",
    "body",
    "main",
    "header",
    "footer",
    "nav",
    "section",
    "article",
    "aside",
    "form",
    "ul",
    "ol",
    "table",
    "tbody",
    "thead",
    "tfoot",
    "script",
    "style",
    "noscript",
    "template",
    "svg",
    "path",
    "g",
  ]);

  function agentIsClickablePointer(element) {
    if (!element || element.nodeType !== 1) return false;
    const tag = element.localName || "";
    if (AGENT_SKIP_POINTER_TAGS.has(tag)) return false;
    try {
      const style = getComputedStyle(element);
      if (!style || style.cursor !== "pointer") return false;
      const parent = composedParent(element);
      if (parent && parent.nodeType === 1) {
        const pstyle = getComputedStyle(parent);
        if (pstyle && pstyle.cursor === "pointer") return false;
      }
      const rect = element.getBoundingClientRect();
      if (rect.width < 8 || rect.height < 8 || rect.width > window.innerWidth * 0.92 && rect.height > window.innerHeight * 0.85) {
        return false;
      }
      return true;
    } catch (_) {
      return false;
    }
  }

  function* agentControls(root) {
    if (!root || !root.querySelectorAll) return;
    const yielded = new Set();
    let pointerChecked = 0;
    const POINTER_SCAN_CAP = 600;
    const walk = node => {
      const out = [];
      if (!node || !node.querySelectorAll) return out;
      const semantic = new Set(node.querySelectorAll(AGENT_SELECTOR));
      for (const element of node.querySelectorAll("*")) {
        if (semantic.has(element)) {
          if (!yielded.has(element)) {
            yielded.add(element);
            out.push(element);
          }
        } else if (pointerChecked < POINTER_SCAN_CAP && element.localName !== "iframe" && element.localName !== "frame") {
          pointerChecked++;
          if (
            agentIsClickablePointer(element) &&
            !(element.closest && element.closest(AGENT_SELECTOR)) &&
            !element.querySelector(AGENT_SELECTOR)
          ) {
            if (!yielded.has(element)) {
              yielded.add(element);
              out.push(element);
            }
          }
        }
        const shadow = shadowRootOf(element);
        if (shadow) {
          for (const child of walk(shadow)) out.push(child);
        }
      }
      return out;
    };
    yield* walk(root);
  }

  function* agentIframes(root) {
    if (!root || !root.querySelectorAll) return;
    yield* root.querySelectorAll("iframe,frame");
    for (const element of root.querySelectorAll("*")) {
      const shadow = shadowRootOf(element);
      if (shadow) yield* agentIframes(shadow);
    }
  }

  function agentFrameNum(frameEl) {
    let num = agentFrameNumByEl.get(frameEl);
    if (!num) {
      const info = frameInfoOf(frameEl);
      const engineId = info && (typeof info.id === "number" ? info.id : info.frameId);
      num = typeof engineId === "number" && engineId > 0 ? engineId : agentNextFrameNum++;
      agentFrameNumByEl.set(frameEl, num);
    }
    agentFrameElByNum.set(num, typeof WeakRef === "function" ? new WeakRef(frameEl) : frameEl);
    return num;
  }

  function agentVisibleFrames() {
    const frames = [];
    for (const element of agentIframes(document)) {
      const rect = element.getBoundingClientRect();
      if (
        rect.width < AGENT_MIN_FRAME_SIZE ||
        rect.height < AGENT_MIN_FRAME_SIZE ||
        rect.right <= 0 ||
        rect.bottom <= 0 ||
        rect.left >= window.innerWidth ||
        rect.top >= window.innerHeight ||
        !agentVisible(element)
      ) {
        continue;
      }
      const id = agentFrameNum(element);
      const info = frameInfoOf(element);
      const frameUrl = (info && info.url) || element.src || "";
      frames.push({
        id,
        element,
        title: String(element.title || element.name || "").slice(0, 80),
        src: String(frameUrl).slice(0, 200),
        rect: {
          x: Math.round(rect.x),
          y: Math.round(rect.y),
          w: Math.round(rect.width),
          h: Math.round(rect.height),
        },
      });
    }
    return frames;
  }

  function agentInViewport(rect) {
    return (
      rect.width > 0 &&
      rect.height > 0 &&
      rect.bottom > 0 &&
      rect.right > 0 &&
      rect.top < window.innerHeight &&
      rect.left < window.innerWidth
    );
  }

  function agentPressTarget(element) {
    if (agentVisible(element)) return element;
    if (
      element.localName === "input" &&
      (element.type === "checkbox" || element.type === "radio") &&
      !(element.closest && element.closest('[aria-hidden="true"],[inert]'))
    ) {
      return (
        [...(element.labels || [])].find(lbl => {
          const rect = lbl.getBoundingClientRect();
          return rect.width > 0 && rect.height > 0 && agentVisible(lbl);
        }) || null
      );
    }
    return null;
  }

  function agentListable(element, everywhere) {
    const type = (element.getAttribute("type") || "").toLowerCase();
    if ((element.localName === "input" && AGENT_UNSAFE_TYPES.has(type)) || agentDisabled(element)) return null;
    const target = agentPressTarget(element);
    if (!target) return null;
    const role = agentRoleOf(element);
    const rect = target.getBoundingClientRect();
    const shown = everywhere ? rect.width > 0 && rect.height > 0 : agentInViewport(rect);
    if (!role || !shown) return null;
    if (role === "gridcell" && element.querySelector('button,[role="button"]')) return null;
    return { role, rect, target };
  }

  function agentTextOfNode(node) {
    const text = node.nodeType === 3 ? node.textContent : node.innerText || node.textContent;
    return String(text || "").replace(/\s+/g, " ").trim();
  }

  function agentNearbyLabel(element) {
    const after = element.type === "checkbox" || element.type === "radio";
    const cell = element.closest && element.closest("td,th,[role='cell'],[role='gridcell']");
    if (cell && !after) {
      for (let prev = cell.previousElementSibling; prev; prev = prev.previousElementSibling) {
        if (prev.querySelector(AGENT_SELECTOR)) break;
        const text = agentTextOfNode(prev);
        if (text) return text.length <= AGENT_LABEL_MAX ? text : "";
      }
    }
    let node = element;
    for (let depth = 0; node && depth < 3; depth++) {
      for (
        let sibling = after ? node.nextSibling : node.previousSibling;
        sibling;
        sibling = after ? sibling.nextSibling : sibling.previousSibling
      ) {
        if (
          sibling.nodeType === 1 &&
          ((sibling.matches && sibling.matches(AGENT_SELECTOR)) || sibling.querySelector(AGENT_SELECTOR))
        ) {
          return "";
        }
        if (sibling.nodeType !== 3 && sibling.nodeType !== 1) continue;
        const text = agentTextOfNode(sibling);
        if (text) return text.length <= AGENT_LABEL_MAX ? text : "";
      }
      node = node.parentElement;
      if (!node || (node.matches && node.matches("form,body,[role='form'],fieldset"))) break;
    }
    return "";
  }

  function agentDescribe(element) {
    if (!element) return "element";
    const label = agentAccessibleName(element);
    return label ? element.localName + ' "' + label + '"' : element.localName || "element";
  }

  function agentIsWithin(hit, element) {
    for (let node = hit; node; ) {
      if (node === element) return true;
      node = node.parentNode || node.host || null;
    }
    return false;
  }

  function agentHitBelongsTo(hit, element) {
    if (!hit) return false;
    if (agentIsWithin(hit, element)) return true;
    try {
      const lbl = hit.closest && hit.closest("label");
      if (lbl && lbl.control === element) return true;
    } catch (_) {}
    return false;
  }

  function agentProbePoint(element) {
    const rects = [];
    try {
      const clientRects = element.getClientRects ? [...element.getClientRects()] : [];
      for (const r of clientRects) {
        if (r.width >= 2 && r.height >= 2 && agentInViewport(r)) rects.push(r);
        if (rects.length >= 4) break;
      }
    } catch (_) {}
    const bound = element.getBoundingClientRect();
    if (!rects.length && agentInViewport(bound)) rects.push(bound);
    let firstCover = null;
    for (const r of rects) {
      const left = Math.max(0, r.left);
      const top = Math.max(0, r.top);
      const right = Math.min(window.innerWidth - 1, r.right);
      const bottom = Math.min(window.innerHeight - 1, r.bottom);
      const w = right - left;
      const h = bottom - top;
      if (w < 1 || h < 1) continue;
      for (const [fx, fy] of SPOTS) {
        const x = left + w * fx;
        const y = top + h * fy;
        const hit = deepElementFromPoint(x, y);
        if (agentHitBelongsTo(hit, element)) {
          return { x, y, cover: null };
        }
        if (!firstCover && hit) firstCover = hit;
      }
    }
    return {
      x: Math.max(0, Math.min(window.innerWidth - 1, bound.left + bound.width / 2)),
      y: Math.max(0, Math.min(window.innerHeight - 1, bound.top + bound.height / 2)),
      cover: firstCover || document.documentElement,
    };
  }

  function agentCoverOf(element, _rect) {
    return agentProbePoint(element).cover;
  }

  function agentDescriptionOf(element) {
    const direct = element.getAttribute && element.getAttribute("aria-description");
    if (direct && direct.trim()) return direct.replace(/\s+/g, " ").trim().slice(0, 140);
    const ids = (element.getAttribute && element.getAttribute("aria-describedby")) || "";
    if (!ids.trim()) return "";
    const root = element.getRootNode ? element.getRootNode() : document;
    const parts = ids
      .split(/\s+/)
      .filter(Boolean)
      .map(id => {
        const ref = (root.getElementById && root.getElementById(id)) || document.getElementById(id);
        return ref ? String(ref.textContent || "").replace(/\s+/g, " ").trim() : "";
      })
      .filter(Boolean);
    return parts.join(" ").slice(0, 140);
  }

  function agentControlItem(element, info) {
    const item = {
      id: "e" + info.id,
      role: info.role,
      label: agentAccessibleName(element) || agentNearbyLabel(element) || info.role,
    };
    const desc = agentDescriptionOf(element);
    if (desc && desc !== item.label) {
      item.description = desc;
    }
    if (element.localName === "a") {
      const rawHref = element.getAttribute("href");
      if (rawHref && !rawHref.startsWith("javascript:")) {
        try {
          const abs = new URL(rawHref, document.baseURI).href;
          const origin = window.location.origin;
          item.href = (abs.startsWith(origin) ? abs.slice(origin.length) || "/" : abs).slice(0, 140);
        } catch (_) {
          item.href = rawHref.slice(0, 140);
        }
      }
    }
    if (element.localName === "input") {
      const itype = (element.getAttribute("type") || "text").toLowerCase();
      if (itype && itype !== "text" && itype !== "checkbox" && itype !== "radio" && itype !== "submit" && itype !== "button") {
        item.inputType = itype;
      }
    }
    const placeholder = element.getAttribute && element.getAttribute("placeholder");
    if (placeholder && placeholder.trim() && placeholder.trim() !== item.label) {
      item.placeholder = placeholder.trim().slice(0, 80);
    }
    if (document.activeElement === element || deepActiveElement() === element) {
      item.focused = true;
    }
    if (element.required || element.getAttribute("aria-required") === "true") {
      item.required = true;
    }
    let userInvalid = false;
    try {
      userInvalid = !!(element.matches && element.matches(":user-invalid"));
    } catch (_) {}
    if (userInvalid || element.getAttribute("aria-invalid") === "true") {
      item.invalid = true;
      if (element.validationMessage) {
        item.error = String(element.validationMessage).slice(0, 120);
      }
    }
    if (agentIsEditable(element, info.role)) {
      item.editable = true;
    }
    const cover = agentInViewport(info.rect) ? agentCoverOf(info.target, info.rect) : null;
    if (cover) {
      item.covered = agentDescribe(cover).slice(0, 80);
    }
    const value = agentFieldValue(element, info.role);
    if (value || (value !== null && item.editable)) {
      item.value = value.slice(0, 200);
    }
    for (const key of ["checked", "selected", "expanded", "pressed"]) {
      const state = element.getAttribute("aria-" + key);
      if (state !== null && state !== undefined) item[key] = state;
    }
    if (info.role === "checkbox" || info.role === "radio") {
      if (item.checked === undefined) item.checked = String(!!element.checked);
    }
    if (element.localName === "select") {
      item.value = [...(element.selectedOptions || [])].map(o => o.label || o.textContent || "").join(", ");
      const options = [...(element.options || [])].filter(o => !o.disabled);
      item.options = options.slice(0, AGENT_MAX_OPTIONS).map(o => o.label || o.textContent || "");
      if (options.length > AGENT_MAX_OPTIONS) {
        item.moreOptions = options.length - AGENT_MAX_OPTIONS;
      }
    }
    return item;
  }

  function agentVisibleText(root, everywhere) {
    const words = [];
    let length = 0;
    const range = document.createRange();
    for (const node of deepTextNodes(root || document.body)) {
      if (length >= AGENT_MAX_TEXT) break;
      const value = String(node.textContent || "").replace(/\s+/g, " ").trim();
      const parent = node.parentElement || composedParent(node);
      if (
        !value ||
        !parent ||
        (parent.closest && parent.closest("script,style,noscript,template")) ||
        !agentVisible(parent)
      ) {
        continue;
      }
      try {
        range.selectNodeContents(node);
        const rect = range.getBoundingClientRect();
        if (
          rect.width > 0 &&
          rect.height > 0 &&
          (everywhere ||
            (rect.bottom > 0 &&
              rect.top < window.innerHeight &&
              rect.right > 0 &&
              rect.left < window.innerWidth))
        ) {
          words.push(value);
          length += value.length + 1;
        }
      } catch (_) {}
    }
    const text = words.join("\n");
    return { text: text.slice(0, AGENT_MAX_TEXT), cut: text.length > AGENT_MAX_TEXT };
  }

  function agentOutlineOf() {
    const entries = [];
    const seen = new Set();
    const visit = root => {
      if (!root || !root.querySelectorAll) return;
      for (const element of root.querySelectorAll(AGENT_OUTLINE_SELECTOR)) {
        if (seen.has(element) || !agentVisible(element)) continue;
        seen.add(element);
        const explicit = element.getAttribute("role");
        const heading = /^h[1-6]$/.test(element.localName) || explicit === "heading";
        let kind = heading ? "heading" : AGENT_IMPLICIT_LANDMARKS[element.localName];
        if (AGENT_LANDMARK_ROLES.has(explicit)) kind = explicit;
        if (!kind) continue;
        const label =
          agentAccessibleName(element) ||
          (heading ? String(element.textContent || "").replace(/\s+/g, " ").trim().slice(0, 80) : "");
        if (!heading && !label && (kind === "form" || kind === "region")) continue;
        const id = agentIdentity(element);
        agentPageState.regions.add(id);
        const level = heading
          ? Number(element.getAttribute("aria-level") || element.localName[1]) || 2
          : undefined;
        const rect = element.getBoundingClientRect();
        const entry = {
          id: "e" + id,
          role: kind,
          label: label.slice(0, 80),
          inView:
            rect.bottom > 0 &&
            rect.top < window.innerHeight &&
            rect.right > 0 &&
            rect.left < window.innerWidth,
        };
        if (level) entry.level = level;
        entries.push(entry);
      }
      for (const element of root.querySelectorAll("*")) {
        const shadow = shadowRootOf(element);
        if (shadow) visit(shadow);
      }
    };
    visit(document);
    return entries.slice(0, AGENT_MAX_OUTLINE);
  }

  function agentPagerOf(element) {
    const rel = element.getAttribute("rel");
    const raw = element.getAttribute("aria-label") || element.textContent || element.title || "";
    if (raw.length > AGENT_PAGER_LABEL_MAX * 4 && rel !== "next" && rel !== "prev") return null;
    const label = String(raw).replace(/\s+/g, " ").trim();
    const named = !!label.length && label.length <= AGENT_PAGER_LABEL_MAX && AGENT_PAGER.test(label);
    if (!named && rel !== "next" && rel !== "prev") return null;
    const role = agentRoleOf(element);
    if (!role || agentDisabled(element) || !agentPressTarget(element)) return null;
    const id = agentIdentity(element);
    agentPageState.guards.set(id, agentGuardOf(element));
    agentPageState.kinds.set(id, { role, label: agentAccessibleName(element) });
    const rect = agentPressTarget(element).getBoundingClientRect();
    return {
      id: "e" + id,
      role,
      label: label || rel,
      where: rect.top >= window.innerHeight ? "below" : rect.bottom <= 0 ? "above" : "offscreen",
    };
  }

  function agentCellText(element) {
    return String(element.innerText || element.textContent || "")
      .replace(/\s*\n\s*/g, " / ")
      .replace(/\s+/g, " ")
      .trim()
      .slice(0, AGENT_CELL_MAX);
  }

  function agentHasOwnText(element) {
    return [...element.childNodes].some(node => node.nodeType === 3 && String(node.textContent || "").trim());
  }

  function agentCellsOf(row) {
    let named = [];
    try {
      named = [...row.querySelectorAll(AGENT_CELLS)];
    } catch (_) {}
    if (named.length) return named;
    let level = row;
    while (level.children && level.children.length === 1 && !agentHasOwnText(level)) {
      level = level.firstElementChild;
    }
    const parts = [...(level.children || [])].filter(
      child => !(child.matches && child.matches("script,style,template")) && agentVisible(child)
    );
    return parts.length > 1 ? parts : [level];
  }

  function agentRepeatedRows(container) {
    const groups = new Map();
    let all = 0;
    for (const child of container.children || []) {
      if (child.matches && child.matches("script,style,template")) continue;
      all++;
      const key = child.localName + "." + ((child.classList && child.classList[0]) || "");
      let group = groups.get(key);
      if (!group) {
        group = [];
        groups.set(key, group);
      }
      group.push(child);
    }
    let best = [];
    for (const group of groups.values()) {
      if (group.length > best.length) best = group;
    }
    return best.length >= 2 && best.length >= all * 0.6 ? best : [];
  }

  function agentRowsOf(container) {
    if (container.matches && container.matches(AGENT_TABLES)) {
      const rows = [...container.querySelectorAll("tr,[role=row]")].filter(
        row => row.closest(AGENT_TABLES) === container
      );
      const isHeader = row =>
        row.querySelector(":scope > th, :scope > [role=columnheader]") &&
        !row.querySelector(":scope > td, :scope > [role=cell], :scope > [role=gridcell]");
      return {
        header: rows.find(isHeader) || null,
        rows: rows.filter(row => !isHeader(row)),
      };
    }
    const rows = agentRepeatedRows(container);
    const header =
      (container.parentElement &&
        container.parentElement.querySelector("[role=columnheader]") &&
        container.parentElement.querySelector("[role=columnheader]").parentElement) ||
      null;
    return { header: rows.includes(header) ? null : header, rows };
  }

  function agentRegionLabel(container) {
    const caption = container.querySelector(":scope > caption");
    const sectionHeading =
      container.closest &&
      container.closest("section,[role=region],article") &&
      container.closest("section,[role=region],article").querySelector("h1,h2,h3,h4");
    const named =
      container.getAttribute("aria-label") ||
      (caption && caption.textContent) ||
      (sectionHeading && sectionHeading.textContent) ||
      "";
    return String(named).replace(/\s+/g, " ").trim().slice(0, 80);
  }

  function agentDataRegions() {
    const candidates = [];
    const deadline = Date.now() + AGENT_DATA_BUDGET_MS;
    const consider = container => {
      if (!agentVisible(container)) return;
      const { rows } = agentRowsOf(container);
      if (rows.length < AGENT_MIN_ROWS) return;
      const sample = rows
        .slice(0, 3)
        .map(row => agentCellsOf(row).length)
        .sort((a, b) => a - b);
      const cols = sample[Math.floor(sample.length / 2)] || 1;
      if (cols < 2 && !(container.matches && container.matches(AGENT_TABLES))) return;
      candidates.push({ container, rows, cols });
    };
    const visitDataRoot = root => {
      if (!root || !root.querySelectorAll) return;
      for (const table of root.querySelectorAll(AGENT_TABLES)) consider(table);
      const parents = new Set();
      for (const fifth of root.querySelectorAll(":nth-child(" + AGENT_MIN_ROWS + ")")) {
        if (fifth.parentElement) parents.add(fifth.parentElement);
      }
      for (const parent of parents) {
        if (Date.now() > deadline) break;
        if (
          parent &&
          !(parent.closest && parent.closest(AGENT_TABLES)) &&
          !(parent.matches && parent.matches("select,datalist,nav,head"))
        ) {
          consider(parent);
        }
      }
      for (const el of root.querySelectorAll("*")) {
        if (Date.now() > deadline) break;
        const shadow = shadowRootOf(el);
        if (shadow) visitDataRoot(shadow);
      }
    };
    visitDataRoot(document.body || document);
    candidates.sort((a, b) => b.rows.length * b.cols - a.rows.length * a.cols);
    const regions = [];
    for (const candidate of candidates) {
      if (regions.length >= AGENT_MAX_DATA_REGIONS) break;
      if (
        regions.some(
          kept => kept.container.contains(candidate.container) || candidate.container.contains(kept.container)
        )
      ) {
        continue;
      }
      regions.push(candidate);
    }
    return regions.map(({ container, rows, cols }) => {
      const id = agentIdentity(container);
      agentPageState.regions.add(id);
      let inView = 0;
      for (const row of rows.slice(0, AGENT_IN_VIEW_ROWS_MAX)) {
        const rect = row.getBoundingClientRect();
        if (rect.height > 0 && rect.bottom > 0 && rect.top < window.innerHeight) inView++;
      }
      return {
        id: "e" + id,
        kind: container.matches && container.matches(AGENT_TABLES) ? "table" : "list",
        label: agentRegionLabel(container),
        rows: rows.length,
        cols,
        inView,
        first: agentCellsOf(rows[0])
          .map(agentCellText)
          .filter(Boolean)
          .join(" | ")
          .slice(0, 100),
      };
    });
  }

  function agentMainScroller() {
    const root = document.scrollingElement || document.documentElement;
    if (root && root.scrollHeight > (window.innerHeight || root.clientHeight || 0) + 4) {
      return root;
    }
    // Find the largest visible vertical scrollable container (for SPA app-shell layouts where body is overflow:hidden).
    let best = null;
    let bestArea = 0;
    const scanRoot = document.body || document.documentElement;
    if (scanRoot) {
      let checked = 0;
      for (const el of deepElements(scanRoot)) {
        if (++checked > 400) break;
        if (el.localName === "textarea" || el.localName === "select") continue;
        if (el.scrollHeight <= el.clientHeight + 8 || el.clientHeight < 120 || el.clientWidth < 120) continue;
        const st = getComputedStyle(el);
        if (!st || !/auto|scroll|overlay/.test(st.overflowY || "")) continue;
        const rect = el.getBoundingClientRect();
        if (!agentInViewport(rect)) continue;
        const area = rect.width * rect.height;
        if (area > bestArea) {
          bestArea = area;
          best = el;
        }
      }
    }
    return best || root;
  }

  function agentScrollState(container) {
    const root = document.scrollingElement || document.documentElement;
    const target = container || agentMainScroller();
    if (!target || target === root) {
      return {
        y: Math.round(window.scrollY || (root && root.scrollTop) || 0),
        x: Math.round(window.scrollX || (root && root.scrollLeft) || 0),
        height: (root && root.scrollHeight) || 0,
        width: (root && root.scrollWidth) || 0,
        viewport: window.innerHeight || 0,
        viewportW: window.innerWidth || 0,
      };
    }
    return {
      y: Math.round(target.scrollTop || 0),
      x: Math.round(target.scrollLeft || 0),
      height: target.scrollHeight || 0,
      width: target.scrollWidth || 0,
      viewport: target.clientHeight || 0,
      viewportW: target.clientWidth || 0,
    };
  }

  function agentNormalizeId(raw) {
    let s = String(raw == null ? "" : raw).trim();
    if (s.startsWith("[") && s.endsWith("]") && s.length > 2) {
      s = s.slice(1, -1).trim();
    }
    return s;
  }

  function agentParseFrameElementId(id) {
    const clean = agentNormalizeId(id);
    const match = /^f(\d+)\.(.+)$/.exec(clean);
    return match ? { frame: Number(match[1]), local: match[2] } : null;
  }

  function agentResolveRegion(elementId) {
    const clean = agentNormalizeId(elementId);
    const match = /^e(\d+)$/.exec(clean);
    const id = match && Number(match[1]);
    const element = id && agentDeref(agentPageState.nodes.get(id));
    if (!element || !element.isConnected || !agentPageState.regions.has(id)) {
      const err = new Error(
        elementId + " is not a region from the page's outline, or it is gone. Observe with the outline again."
      );
      err.stale = true;
      throw err;
    }
    return element;
  }

  async function agentObserve(request) {
    const scope = request.scope || null;
    const outline = !!request.outline;
    const depth = request._depth || 0;
    const budget = request._budget != null ? request._budget : AGENT_MAX_FRAMES;

    if (scope) {
      const inFrame = agentParseFrameElementId(scope);
      if (inFrame) {
        const frameEl = agentDeref(agentFrameElByNum.get(inFrame.frame));
        if (!frameEl || !frameEl.isConnected) {
          return { error: scope + " is no longer on the page. Observe again." };
        }
        const sub = await evalInFrame(frameEl, {
          op: "agent_observe",
          scope: inFrame.local,
          outline,
          _depth: depth + 1,
          _budget: 0,
        });
        const data = sub && sub.data;
        if (!data || data.error) {
          return { error: (data && data.error) || scope + " is no longer on the page. Observe again." };
        }
        data.prefix = "f" + inFrame.frame + ".";
        return data;
      }
    }

    const scrollInfo = agentScrollState();
    const base = {
      url: document.URL,
      title: document.title || "",
      loading: document.readyState === "loading",
      scroll: scrollInfo,
    };
    if (!document.body) {
      return Object.assign({}, base, {
        elements: [],
        text: "",
        omitted: 0,
        frames: [],
        version: 0,
      });
    }
    agentWatch();
    for (const [id, ref] of agentPageState.nodes) {
      const el = agentDeref(ref);
      if (!el || !el.isConnected) {
        agentPageState.nodes.delete(id);
        agentPageState.guards.delete(id);
        agentPageState.kinds.delete(id);
        agentPageState.regions.delete(id);
      }
    }
    let root = document;
    if (scope) {
      try {
        root = agentResolveRegion(scope);
      } catch (e) {
        return { error: e.message };
      }
    }
    // Detect active in-page CAPTCHAs (widgets & page-drawn challenges, beyond iframe services) so `page_observe`
    // redacts their inner controls and tells the main agent to hand off cleanly to the user + browser subagent.
    const inPageCaptchaBoxes = [];
    let activeInPageCaptcha = null;
    let pageCapState = null;
    if (!scope) {
      try {
        const capState = captchaState();
        pageCapState = capState;
        if (capState && ["open", "unchecked", "failed", "shown", "checking"].includes(capState.state)) {
          const capFrames = watchFramesOf();
          for (const widget of widgetsOf(false)) {
            if (watchIsShown(widget) && !holdsFrame(widget, capFrames)) {
              inPageCaptchaBoxes.push(widget);
            }
          }
          for (const { box } of ownChallenges()) {
            if (box && watchIsShown(box)) {
              inPageCaptchaBoxes.push(box);
            }
          }
          if (inPageCaptchaBoxes.length > 0 || capState.name === "page" || capState.name === "widget") {
            activeInPageCaptcha = {
              state: capState.state,
              name: capState.name || "page",
              how: capState.how || "a challenge is shown",
            };
          }
        }
      } catch (_) {}
    }
    const elements = [];
    const pagers = [];
    let omitted = 0;
    const seen = new Set();
    for (const element of agentControls(root)) {
      if (seen.has(element)) continue;
      seen.add(element);
      if (
        inPageCaptchaBoxes.length > 0 &&
        inPageCaptchaBoxes.some(box => composedContains(box, element))
      ) {
        continue;
      }
      const listed = agentListable(element, !!scope);
      if (!listed) {
        if (!scope && pagers.length < AGENT_MAX_PAGERS) {
          const pager = agentPagerOf(element);
          if (pager) pagers.push(pager);
        }
        continue;
      }
      if (elements.length >= AGENT_MAX_ELEMENTS) {
        omitted++;
        continue;
      }
      const id = agentIdentity(element);
      agentPageState.guards.set(id, agentGuardOf(element));
      agentPageState.kinds.set(id, { role: listed.role, label: agentAccessibleName(element) });
      elements.push(
        agentControlItem(element, {
          id,
          role: listed.role,
          rect: listed.rect,
          target: listed.target,
        })
      );
    }
    const read = scope ? agentVisibleText(root, true) : agentVisibleText(document.body, false);

    // Recursively observe visible child frames (skipping CAPTCHA frames).
    const framesOut = [];
    if (!scope) {
      const rawFrames = agentVisibleFrames();
      let left = budget;
      for (const frame of rawFrames) {
        const isCaptcha = !!agentCaptchaOfUrl(frame.src);
        const skipped = !isCaptcha && (left <= 0 || depth >= AGENT_MAX_FRAME_DEPTH);
        if (!isCaptcha && !skipped) left--;
        const entry = {
          id: frame.id,
          title: frame.title,
          src: frame.src,
          rect: frame.rect,
          skipped,
          page: null,
        };
        if (!isCaptcha && !skipped) {
          const sub = await evalInFrame(frame.element, {
            op: "agent_observe",
            outline,
            _depth: depth + 1,
            _budget: Math.max(0, left),
          });
          if (sub && sub.data && !sub.data.error) {
            entry.page = sub.data;
          }
        } else if (isCaptcha) {
          // Read-only status check so `page_observe` distinguishes an already-completed checkbox/token from an
          // active blocking challenge without exposing or interacting with the widget's inner controls.
          const sub = await evalInFrame(frame.element, { op: "captcha_live_state" });
          const live = sub && sub.kind === "agent_result" ? sub.data : null;
          const liveSolved = !!(live && (live.state === "solved" || live.passed));
          const pageSolved =
            !!(pageCapState && pageCapState.state === "solved") &&
            !(live && (live.state === "open" || live.state === "failed" || live.expired));
          if (liveSolved) {
            entry.captcha_state = "solved";
            entry.captcha_how = live.how || (pageCapState && pageCapState.how) || "its checkbox is ticked";
          } else if (pageSolved) {
            entry.captcha_state = "solved";
            entry.captcha_how = pageCapState.how || "its answer field is filled";
          } else if (live && live.state) {
            entry.captcha_state = live.state;
            if (live.how) entry.captcha_how = live.how;
          }
        }
        framesOut.push(entry);
      }
    }

    const media = agentMediaSnapshot();
    const out = Object.assign({}, base, {
      elements,
      omitted,
      frames: framesOut,
      text: read.text,
      textCut: read.cut,
      selection: String((window.getSelection && window.getSelection().toString()) || "").slice(0, 2000),
      version: agentPageState.version,
    });
    if (media && (media.items.length || media.session)) {
      out.media = media;
    }
    if (activeInPageCaptcha) {
      out.captcha = activeInPageCaptcha;
    }
    if (!scope) {
      out.data = agentDataRegions();
      out.pagers = pagers;
    } else {
      out.scope = scope;
    }
    if (outline) {
      out.outline = agentOutlineOf();
    }
    return out;
  }

  async function agentExtract(request) {
    const id = request.id;
    const inFrame = agentParseFrameElementId(id);
    if (inFrame) {
      const frameEl = agentDeref(agentFrameElByNum.get(inFrame.frame));
      if (!frameEl || !frameEl.isConnected) {
        return { error: id + " is no longer on the page. Observe again." };
      }
      const sub = await evalInFrame(frameEl, {
        op: "agent_extract",
        id: inFrame.local,
        offset: request.offset,
        limit: request.limit,
      });
      return (sub && sub.data) || { error: id + " is no longer on the page. Observe again." };
    }
    try {
      let container = agentResolveRegion(id);
      let { header, rows } = agentRowsOf(container);
      if (rows.length < 2) {
        const inside = container.querySelector(AGENT_TABLES);
        if (inside) {
          container = inside;
          ({ header, rows } = agentRowsOf(container));
        }
      }
      if (!rows.length) {
        return {
          error: id + ' has no rows to read. Use an id from the "Data on the page" lines of an observation.',
        };
      }
      const from = Math.max(0, Math.min(rows.length, Number(request.offset) || 0));
      const to = Math.min(
        rows.length,
        from + Math.min(AGENT_EXTRACT_MAX_ROWS, Number(request.limit) || AGENT_EXTRACT_ROWS)
      );
      const origin = window.location.origin;
      const linkOf = row => {
        const anchor = row.localName === "a" ? row : row.querySelector("a[href]");
        if (!anchor || !anchor.href) return "";
        return anchor.href.startsWith(origin) ? anchor.href.slice(origin.length) : anchor.href;
      };
      const lines = [];
      let chars = 0;
      let last = from;
      const links = rows.slice(from, to).map(linkOf);
      const withLinks = links.filter(Boolean).length > (to - from) / 2;
      if (header) {
        lines.push([...agentCellsOf(header).map(agentCellText), ...(withLinks ? ["link"] : [])].join("\t"));
      }
      for (let i = from; i < to; i++) {
        const cells = agentCellsOf(rows[i]).map(agentCellText);
        if (withLinks) cells.push(links[i - from]);
        const line = cells.join("\t");
        if (chars + line.length > AGENT_EXTRACT_MAX_CHARS && i > from) break;
        chars += line.length + 1;
        lines.push(line);
        last = i + 1;
      }
      return { text: lines.join("\n"), total: rows.length, from, to: last };
    } catch (e) {
      return { error: String((e && e.message) || e) };
    }
  }

  function agentReplacementOf(id) {
    const kind = agentPageState.kinds.get(id);
    if (!kind || !kind.label) return null;
    const matches = [];
    for (const element of agentControls(document)) {
      if (
        agentRoleOf(element) === kind.role &&
        agentAccessibleName(element) === kind.label &&
        agentVisible(element) &&
        !agentDisabled(element)
      ) {
        matches.push(element);
      }
    }
    if (matches.length !== 1) return null;
    const found = agentIdentity(matches[0]);
    agentPageState.guards.set(found, agentGuardOf(matches[0]));
    agentPageState.kinds.set(found, kind);
    return "e" + found;
  }

  function agentResolveElement(elementId) {
    const clean = agentNormalizeId(elementId);
    const match = /^e(\d+)$/.exec(clean);
    if (!match) {
      const err = new Error(
        elementId == null
          ? 'This needs "element": an id such as e12 from page_observe'
          : '"' + elementId + '" is not an element id from page_observe'
      );
      err.stale = true;
      throw err;
    }
    const id = Number(match[1]);
    const element = agentDeref(agentPageState.nodes.get(id));
    if (agentPageState.regions.has(id) && !agentPageState.guards.has(id)) {
      const err = new Error(
        elementId +
          " is a region of the outline, not a control. Use it as scope, or pick a control from an observation of it."
      );
      err.stale = true;
      throw err;
    }
    if (!element || !element.isConnected || !agentPageState.guards.has(id)) {
      const successor = agentReplacementOf(id);
      const err = new Error(
        successor
          ? elementId +
              " was replaced by the page; " +
              successor +
              " has the same role and name. Observe again to check, then use it."
          : elementId + " is no longer on the page. Observe again."
      );
      err.stale = true;
      throw err;
    }
    if (agentGuardOf(element) !== agentPageState.guards.get(id)) {
      const err = new Error(elementId + " changed since it was observed. Observe again.");
      err.stale = true;
      throw err;
    }
    if (agentDisabled(element)) {
      const err = new Error(elementId + " is disabled now. Observe again.");
      err.stale = true;
      throw err;
    }
    if (!agentPressTarget(element)) {
      const err = new Error(elementId + " is hidden now, even with the mouse over it. Observe again.");
      err.stale = true;
      err.hidden = true;
      err.element = element;
      throw err;
    }
    return element;
  }

  function agentSettle(element, autocomplete) {
    return new Promise(resolve => {
      let frames = 0;
      let stopped = false;
      const finish = () => {
        if (stopped) return;
        stopped = true;
        resolve();
      };
      setTimeout(finish, autocomplete ? 200 : 50);
      const ready = () => {
        if (stopped) return;
        const ids = (
          (element && (element.getAttribute("aria-controls") || element.getAttribute("aria-owns"))) ||
          ""
        )
          .split(/\s+/)
          .filter(Boolean);
        const roots = ids.length ? ids.map(id => document.getElementById(id)).filter(Boolean) : [document];
        const options = autocomplete
          ? roots.flatMap(r => [...r.querySelectorAll('[role="option"]')])
          : [];
        if (++frames >= 2 && (!autocomplete || options.some(option => agentVisible(option)))) {
          finish();
        } else {
          requestAnimationFrame(ready);
        }
      };
      requestAnimationFrame(ready);
    });
  }

  async function agentRevealElement(elementId) {
    try {
      return agentResolveElement(elementId);
    } catch (e) {
      const rect = e && e.hidden && e.element ? e.element.getBoundingClientRect() : null;
      if (!rect || !rect.width || !rect.height) throw e;
      const x = rect.x + rect.width / 2;
      const y = rect.y + rect.height / 2;
      agentSynthesizing = true;
      try {
        for (const [dx, dy] of [
          [-12, -8],
          [-4, -2],
          [0, 0],
        ]) {
          e.element.dispatchEvent(
            new MouseEvent("mousemove", { clientX: x + dx, clientY: y + dy, bubbles: true, cancelable: true })
          );
        }
      } finally {
        agentSynthesizing = false;
      }
      const deadline = Date.now() + AGENT_REVEAL_TIMEOUT_MS;
      while (!agentVisible(e.element) && Date.now() < deadline) {
        await agentSettle(e.element, false);
      }
      return agentResolveElement(elementId);
    }
  }

  function agentHitPoint(element) {
    let rect = element.getBoundingClientRect();
    if (!agentInViewport(rect)) {
      element.scrollIntoView({ block: "center", inline: "center" });
      rect = element.getBoundingClientRect();
    }
    let probe = agentProbePoint(element);
    if (probe.cover) {
      // Sticky headers/footers often cover elements near the top/bottom edge; center-scrolling clears them.
      element.scrollIntoView({ block: "center", inline: "center" });
      probe = agentProbePoint(element);
    }
    if (probe.cover) {
      const err = new Error(
        agentDescribe(element) +
          " is covered by " +
          agentDescribe(probe.cover) +
          ". Close what covers it or observe again."
      );
      err.stale = true;
      throw err;
    }
    return { x: probe.x, y: probe.y };
  }

  function agentFlashPointer(x, y, color) {
    if (!color || !document.documentElement) return;
    try {
      const dot = document.createElement("div");
      dot.setAttribute("data-zendia-agent-fx", "1");
      dot.style.cssText =
        "position:fixed;left:" +
        Math.round(x - 10) +
        "px;top:" +
        Math.round(y - 10) +
        "px;width:20px;height:20px;border-radius:50%;pointer-events:none;z-index:2147483647;" +
        "border:2px solid " +
        color +
        ";background:" +
        color +
        "33;transform:scale(0.6);opacity:0.95;transition:transform 260ms ease-out,opacity 260ms ease-out;";
      document.documentElement.appendChild(dot);
      requestAnimationFrame(() => {
        dot.style.transform = "scale(1.6)";
        dot.style.opacity = "0";
      });
      setTimeout(() => dot.remove(), 320);
    } catch (_) {}
  }

  function agentDispatchInputEvents(element, text) {
    const inputType = text ? "insertText" : "deleteContentBackward";
    try {
      if (typeof InputEvent === "function") {
        element.dispatchEvent(
          new InputEvent("input", {
            bubbles: true,
            composed: true,
            inputType,
            data: text || null,
          })
        );
      } else {
        element.dispatchEvent(new Event("input", { bubbles: true, composed: true }));
      }
    } catch (_) {
      element.dispatchEvent(new Event("input", { bubbles: true }));
    }
    element.dispatchEvent(new Event("change", { bubbles: true }));
  }

  function agentSetNativeValue(element, text) {
    const doc = element.ownerDocument || document;
    const view = doc.defaultView || window;
    try {
      const InputEv = (view && view.InputEvent) || (typeof InputEvent === "function" ? InputEvent : null);
      if (typeof InputEv === "function") {
        element.dispatchEvent(
          new InputEv("beforeinput", {
            bubbles: true,
            cancelable: true,
            composed: true,
            inputType: text ? "insertReplacementText" : "deleteContentBackward",
            data: text || null,
          })
        );
      }
    } catch (_) {}
    const proto =
      element.localName === "textarea"
        ? view && view.HTMLTextAreaElement && view.HTMLTextAreaElement.prototype
        : view && view.HTMLInputElement && view.HTMLInputElement.prototype;
    const desc = proto && Object.getOwnPropertyDescriptor(proto, "value");
    if (desc && typeof desc.set === "function") {
      desc.set.call(element, text);
    } else {
      element.value = text;
    }
    agentDispatchInputEvents(element, text);
  }

  const AGENT_PICKER_INPUT_TYPES = new Set(["date", "datetime-local", "month", "week", "time", "color", "range"]);

  function agentFill(element, text, color, quiet) {
    const role = agentRoleOf(element);
    if (!agentIsEditable(element, role)) {
      throw new Error(agentDescribe(element) + " cannot be typed into");
    }
    const plain = element.localName === "input" || element.localName === "textarea";
    const inputType = plain ? (element.getAttribute("type") || "text").toLowerCase() : "";
    const rect = element.getBoundingClientRect();
    if (!agentInViewport(rect)) {
      element.scrollIntoView({ block: "center", inline: "center" });
    }
    const at = element.getBoundingClientRect();
    const cx = at.left + at.width / 2;
    const cy = at.top + at.height / 2;
    agentSynthesizing = true;
    try {
      if (!AGENT_PICKER_INPUT_TYPES.has(inputType)) {
        const opts = { clientX: cx, clientY: cy, button: 0, bubbles: true, cancelable: true, view: window };
        try {
          if (typeof PointerEvent === "function") {
            element.dispatchEvent(new PointerEvent("pointerdown", Object.assign({ pointerId: 1, buttons: 1 }, opts)));
          }
        } catch (_) {}
        element.dispatchEvent(new MouseEvent("mousedown", Object.assign({ buttons: 1, detail: 1 }, opts)));
        element.dispatchEvent(new MouseEvent("mouseup", Object.assign({ buttons: 0, detail: 1 }, opts)));
        try {
          if (typeof PointerEvent === "function") {
            element.dispatchEvent(new PointerEvent("pointerup", Object.assign({ pointerId: 1, buttons: 0 }, opts)));
          }
        } catch (_) {}
      }
      if (typeof element.focus === "function") {
        element.focus();
      }
      if (plain) {
        agentSetNativeValue(element, text);
      } else {
        const sel = window.getSelection();
        if (sel) {
          sel.selectAllChildren(element);
        }
        let updated = false;
        try {
          if (text === "") {
            updated = document.execCommand("delete", false);
          } else {
            updated = document.execCommand("insertText", false, text);
          }
        } catch (_) {}
        const currentText = String(element.innerText || element.textContent || "").trim();
        if (!updated || (text !== "" && !currentText.includes(text.trim()))) {
          let beforeHandled = false;
          try {
            if (typeof InputEvent === "function") {
              const ev = new InputEvent("beforeinput", {
                bubbles: true,
                cancelable: true,
                composed: true,
                inputType: text ? "insertReplacementText" : "deleteContentBackward",
                data: text || null,
              });
              beforeHandled = !element.dispatchEvent(ev);
            }
          } catch (_) {}
          if (!beforeHandled) {
            element.textContent = text;
            agentDispatchInputEvents(element, text);
          }
        }
      }
      if (quiet && plain && typeof element.blur === "function" && document.activeElement === element) {
        try {
          element.blur();
        } catch (_) {}
      }
    } finally {
      agentSynthesizing = false;
    }
    if (color) agentFlashPointer(cx, cy, color);
  }

  function agentOptionFor(element, choice) {
    const options = [...(element.options || [])].filter(
      o => !o.disabled && !(o.closest && o.closest("optgroup[disabled]"))
    );
    const exact = options.find(o => o.value === choice || o.label === choice || o.textContent === choice);
    if (exact) return exact;
    const norm = text => String(text || "").replace(/\s+/g, " ").trim().toLowerCase();
    const wanted = norm(choice);
    if (!wanted) return null;
    const same = options.find(o => norm(o.label || o.textContent) === wanted || norm(o.value) === wanted);
    if (same) return same;
    const containing = options.filter(o => norm(o.label || o.textContent).includes(wanted));
    return containing.length === 1 ? containing[0] : null;
  }

  function agentSelect(element, choice, color, quiet) {
    if (element.localName !== "select") {
      throw new Error(agentDescribe(element) + " is not a native list; click it and then its option");
    }
    const option = agentOptionFor(element, choice);
    if (!option) {
      throw new Error(agentDescribe(element) + ' has no option "' + choice + '"');
    }
    const rect = element.getBoundingClientRect();
    if (!agentInViewport(rect)) {
      element.scrollIntoView({ block: "center", inline: "center" });
    }
    const at = element.getBoundingClientRect();
    agentSynthesizing = true;
    try {
      if (!quiet && typeof element.focus === "function") element.focus();
      if (element.multiple) {
        option.selected = true;
      } else {
        element.selectedIndex = option.index;
        option.selected = true;
      }
      element.dispatchEvent(new Event("input", { bubbles: true }));
      element.dispatchEvent(new Event("change", { bubbles: true }));
    } finally {
      agentSynthesizing = false;
    }
    if (color) agentFlashPointer(at.left + at.width / 2, at.top + at.height / 2, color);
  }

  function agentParseKey(text) {
    const str = String(text || "");
    const parts = str.length > 1 ? str.split("+") : [str];
    if (parts.length > 1 && parts[parts.length - 1] === "" && parts[parts.length - 2] === "") {
      parts.splice(-2, 2, "+");
    }
    const name = parts.pop();
    const modifiers = [];
    for (const part of parts) {
      const mod = AGENT_MODIFIER_KEYS[part.trim().toLowerCase()];
      if (!mod) return null;
      modifiers.push(mod);
    }
    let key = AGENT_KEY_ALIASES[name.toLowerCase()] || name;
    key = Object.keys(AGENT_KEYS).find(k => k.toLowerCase() === key.toLowerCase()) || key;
    if (AGENT_KEYS[key]) return { key, info: AGENT_KEYS[key], modifiers };
    if ([...key].length !== 1) return null;
    const upper = key.toUpperCase();
    const keyCode = /^[A-Z0-9]$/.test(upper) ? upper.charCodeAt(0) : 0;
    return { key, info: { code: "", keyCode }, modifiers };
  }

  function agentRegard(elementId) {
    const clean = agentNormalizeId(elementId);
    const match = /^e(\d+)$/.exec(clean);
    const id = match && Number(match[1]);
    const acted = id && agentDeref(agentPageState.nodes.get(id));
    if (!acted || !acted.isConnected || !agentPageState.guards.has(id)) return;
    const scope = agentGuardScopeOf(acted);
    for (const known of agentPageState.guards.keys()) {
      const element = agentDeref(agentPageState.nodes.get(known));
      if (element && element.isConnected && (element === acted || (scope && scope.contains(element)))) {
        agentPageState.guards.set(known, agentGuardOf(element));
      }
    }
  }

  async function agentRegardDeep(elementId) {
    if (!elementId) return;
    const inFrame = agentParseFrameElementId(elementId);
    if (inFrame) {
      const frameEl = agentDeref(agentFrameElByNum.get(inFrame.frame));
      if (frameEl && frameEl.isConnected) {
        await evalInFrame(frameEl, { op: "agent_version", regard_element: inFrame.local, _depth: AGENT_MAX_FRAME_DEPTH });
      }
      return;
    }
    agentRegard(elementId);
  }

  async function agentAct(request) {
    const inFrame = agentParseFrameElementId(request.element);
    if (inFrame) {
      const frameEl = agentDeref(agentFrameElByNum.get(inFrame.frame));
      if (!frameEl || !frameEl.isConnected) {
        return { ok: false, stale: true, error: request.element + " is no longer on the page. Observe again." };
      }
      if (document.body) agentWatch();
      const topBeforeVersion = agentPageState.version;
      const topBeforeHref = location.href;
      const sub = await evalInFrame(frameEl, {
        op: "agent_act",
        action: request.action,
        element: inFrame.local,
        text: request.text,
        x: request.x,
        y: request.y,
        agent_color: request.agent_color,
        quiet: request.quiet,
      });
      const res =
        (sub && sub.data) || { ok: false, stale: true, error: request.element + " is no longer on the page. Observe again." };
      if (res && res.ok) {
        const ptrKey = res.trusted_click
          ? "trusted_click"
          : res.trusted_double_click
            ? "trusted_double_click"
            : res.trusted_right_click
              ? "trusted_right_click"
              : res.trusted_hover
                ? "trusted_hover"
                : null;
        if (ptrKey) {
          let box = frameBox(frameEl);
          let mappedX = box.left + Number(res[ptrKey].x || 0) * box.scaleX;
          let mappedY = box.top + Number(res[ptrKey].y || 0) * box.scaleY;
          if (mappedX < 0 || mappedY < 0 || mappedX >= window.innerWidth || mappedY >= window.innerHeight) {
            frameEl.scrollIntoView({ block: "center", inline: "center" });
            box = frameBox(frameEl);
            mappedX = box.left + Number(res[ptrKey].x || 0) * box.scaleX;
            mappedY = box.top + Number(res[ptrKey].y || 0) * box.scaleY;
          }
          if (!frameShowsAt(frameEl, mappedX, mappedY)) {
            const cover = deepElementFromPoint(mappedX, mappedY);
            return {
              ok: false,
              stale: true,
              error:
                "Frame f" +
                inFrame.frame +
                " is covered by " +
                agentDescribe(cover) +
                ". Close what covers it or observe again.",
            };
          }
          res[ptrKey] = { x: mappedX, y: mappedY };
          res.frame_id = String(inFrame.frame);
          res.frame_before_version = res.before_version;
          res.before_version = topBeforeVersion;
          res.before_href = topBeforeHref;
          res.regard_element = agentNormalizeId(request.element);
          agentSynthesizingUntil = Date.now() + 700;
        } else if (res.trusted_key || res.trusted_type) {
          res.frame_id = String(inFrame.frame);
          res.frame_before_version = res.before_version;
          res.before_version = topBeforeVersion;
          res.before_href = topBeforeHref;
          res.regard_element = agentNormalizeId(request.element);
          agentSynthesizingUntil = Date.now() + 700;
        }
      }
      return res;
    }

    if (document.body) agentWatch();
    const beforeVersion = agentPageState.version;
    const beforeHref = location.href;
    let navigated = null;
    const onNavigate = event => {
      navigated = event && event.destination && event.destination.sameDocument ? "same-document" : "document";
    };
    const onUnload = () => {
      navigated = "document";
    };
    if (window.navigation && window.navigation.addEventListener) {
      window.navigation.addEventListener("navigate", onNavigate);
    }
    window.addEventListener("pagehide", onUnload);
    try {
      const action = request.action;
      const elementId = request.element ? agentNormalizeId(request.element) : null;
      const text = request.text;
      const coordX = typeof request.x === "number" && Number.isFinite(request.x) ? request.x : null;
      const coordY = typeof request.y === "number" && Number.isFinite(request.y) ? request.y : null;
      const color = request.agent_color || null;
      const quiet = !!request.quiet;
      let done;
      switch (action) {
        case "scroll": {
          const dir = String(text || "").trim().toLowerCase();
          if (elementId && !dir) {
            let element;
            try {
              element = agentResolveElement(elementId);
            } catch (_) {
              element = agentResolveRegion(elementId);
            }
            element.scrollIntoView({ block: "center", inline: "center" });
            await agentSettle(element, false);
            done = "Scrolled " + agentDescribe(element) + " into view";
          } else {
            let target = null;
            if (elementId) {
              try {
                target = agentResolveElement(elementId);
              } catch (_) {
                target = agentResolveRegion(elementId);
              }
            } else {
              target = agentMainScroller();
            }
            const root = document.scrollingElement || document.documentElement;
            const isWin = !target || target === root || target === document.body;
            const before = agentScrollState(isWin ? null : target);
            const stepY = Math.max(120, Math.round((before.viewport || window.innerHeight || 600) * 0.85));
            const stepX = Math.max(120, Math.round((before.viewportW || window.innerWidth || 800) * 0.75));
            const doScroll = (dx, dy) => {
              if (isWin) window.scrollBy(dx, dy);
              else target.scrollBy(dx, dy);
            };
            const doScrollTo = (x, y) => {
              if (isWin) window.scrollTo(x, y);
              else target.scrollTo(x, y);
            };
            let labelDir = dir || "down";
            if (labelDir === "up") doScroll(0, -stepY);
            else if (labelDir === "left") doScroll(-stepX, 0);
            else if (labelDir === "right") doScroll(stepX, 0);
            else if (labelDir === "top") doScrollTo(before.x, 0);
            else if (labelDir === "bottom") doScrollTo(before.x, before.height);
            else {
              labelDir = "down";
              doScroll(0, stepY);
            }
            await agentSettle(isWin ? null : target, false);
            const after = agentScrollState(isWin ? null : target);
            if (after.y === before.y && after.x === before.x) {
              const edge =
                labelDir === "up" || labelDir === "top"
                  ? "top"
                  : labelDir === "left"
                    ? "left edge"
                    : labelDir === "right"
                      ? "right edge"
                      : "bottom";
              done = "Did not scroll: already at the " + edge;
            } else {
              done = "Scrolled " + labelDir + (elementId ? " in " + agentDescribe(target) : "");
            }
          }
          break;
        }
        case "press": {
          const element = elementId ? await agentRevealElement(elementId) : null;
          const keyText = text != null ? String(text) : "Enter";
          const parsed = agentParseKey(keyText);
          if (!parsed) {
            throw new Error(
              'Unknown key "' +
                keyText +
                '". Use a key such as Enter, Escape, Tab, Space, ArrowDown, F5 or a character, with modifiers like Shift+Tab or Control+a.'
            );
          }
          if (element) {
            const rect = element.getBoundingClientRect();
            if (!agentInViewport(rect)) {
              element.scrollIntoView({ block: "center", inline: "center" });
            }
            if (!quiet && typeof element.focus === "function") {
              agentSynthesizing = true;
              try {
                element.focus();
              } finally {
                agentSynthesizing = false;
              }
            }
            if (color) {
              const r = element.getBoundingClientRect();
              agentFlashPointer(r.x + r.width / 2, r.y + r.height / 2, color);
            }
          }
          agentSynthesizingUntil = Date.now() + 700;
          done = "Pressed " + keyText + (element ? " in " + agentDescribe(element) : "");
          return {
            ok: true,
            done,
            navigated: null,
            changed: true,
            before_version: beforeVersion,
            before_href: beforeHref,
            regard_element: elementId,
            trusted_key: {
              key: parsed.key,
              shift: parsed.modifiers.some(m => m.flag === "shiftKey"),
              ctrl: parsed.modifiers.some(m => m.flag === "ctrlKey"),
              alt: parsed.modifiers.some(m => m.flag === "altKey"),
              meta: parsed.modifiers.some(m => m.flag === "metaKey"),
            },
          };
        }
        case "type": {
          const element = elementId ? await agentRevealElement(elementId) : null;
          const typed = text != null ? String(text) : "";
          if (!typed) {
            throw new Error('type needs "text" to type');
          }
          if (element) {
            const rect = element.getBoundingClientRect();
            if (!agentInViewport(rect)) {
              element.scrollIntoView({ block: "center", inline: "center" });
            }
            agentSynthesizing = true;
            try {
              if (typeof element.focus === "function") element.focus();
            } finally {
              agentSynthesizing = false;
            }
            if (color) {
              const r = element.getBoundingClientRect();
              agentFlashPointer(r.x + r.width / 2, r.y + r.height / 2, color);
            }
          }
          agentSynthesizingUntil = Date.now() + Math.max(800, typed.length * 40);
          done = "Typed into " + (element ? agentDescribe(element) : "focused element");
          return {
            ok: true,
            done,
            navigated: null,
            changed: true,
            before_version: beforeVersion,
            before_href: beforeHref,
            regard_element: elementId,
            trusted_type: { text: typed },
          };
        }
        case "click":
        case "double_click":
        case "right_click":
        case "hover": {
          let x, y, what;
          if (elementId) {
            const element = await agentRevealElement(elementId);
            what = agentDescribe(element);
            const target = agentPressTarget(element) || element;
            const pt = agentHitPoint(target);
            x = pt.x;
            y = pt.y;
          } else if (coordX !== null && coordY !== null) {
            x = Math.max(0, Math.min(window.innerWidth - 1, coordX));
            y = Math.max(0, Math.min(window.innerHeight - 1, coordY));
            what = "(" + Math.round(x) + ", " + Math.round(y) + ")";
          } else {
            throw new Error('This needs "element" (an id such as e12) or viewport coordinates x and y');
          }
          if (color) agentFlashPointer(x, y, color);
          agentSynthesizingUntil = Date.now() + 700;
          const verb =
            action === "double_click"
              ? "Double-clicked "
              : action === "right_click"
                ? "Right-clicked "
                : action === "hover"
                  ? "Hovered "
                  : "Clicked ";
          const field =
            action === "double_click"
              ? "trusted_double_click"
              : action === "right_click"
                ? "trusted_right_click"
                : action === "hover"
                  ? "trusted_hover"
                  : "trusted_click";
          const out = {
            ok: true,
            done: verb + what,
            navigated: null,
            changed: true,
            before_version: beforeVersion,
            before_href: beforeHref,
            regard_element: elementId,
          };
          out[field] = { x, y };
          return out;
        }
        case "clear":
        case "fill":
        case "select": {
          const element = await agentRevealElement(elementId);
          const what = agentDescribe(element);
          if (action === "clear") {
            agentFill(element, "", color, quiet);
          } else if (action === "fill") {
            agentFill(element, text != null ? String(text) : "", color, quiet);
          } else {
            agentSelect(element, text != null ? String(text) : "", color, quiet);
          }
          const autocomplete = action === "fill" && element.getAttribute("role") === "combobox";
          await agentSettle(element, autocomplete);
          if (action === "clear") done = "Cleared " + what;
          else if (action === "fill") done = "Typed into " + what;
          else done = 'Selected "' + String(text != null ? text : "") + '" in ' + what;
          break;
        }
        default:
          throw new Error(
            'Unknown action "' +
              action +
              '". Use click, double_click, right_click, hover, fill, clear, type, select, press or scroll.'
          );
      }
      if (!navigated && location.href !== beforeHref) {
        navigated = "same-document";
      }
      agentRegard(elementId);
      return {
        ok: true,
        done,
        navigated,
        changed: navigated !== null || agentPageState.version !== beforeVersion,
      };
    } catch (e) {
      return {
        ok: false,
        stale: !!(e && e.stale),
        error: String((e && e.message) || e),
      };
    } finally {
      if (window.navigation && window.navigation.removeEventListener) {
        window.navigation.removeEventListener("navigate", onNavigate);
      }
      window.removeEventListener("pagehide", onUnload);
    }
  }

  async function agentFetch(request) {
    const url = String(request.url || "");
    const method = String(request.method || "GET").toUpperCase();
    const rawHeaders = request.headers && typeof request.headers === "object" ? request.headers : {};
    const headers = {};
    let hasAccept = false;
    for (const [k, v] of Object.entries(rawHeaders)) {
      if (String(k).toLowerCase() === "accept") hasAccept = true;
      headers[k] = v;
    }
    if (!hasAccept) headers.Accept = "application/json, text/plain, */*";
    const body = request.body !== undefined && request.body !== null ? String(request.body) : null;
    const started = Date.now();
    const send = credentials => {
      const init = {
        method,
        credentials,
        headers,
      };
      if (body !== null && method !== "GET" && method !== "HEAD") {
        init.body = body;
      }
      return fetch(url, init);
    };
    try {
      const response = await send("include").catch(() => send("same-origin"));
      const length = Number(response.headers.get("content-length")) || 0;
      if (length > AGENT_FETCH_MAX_BYTES) {
        if (response.body && response.body.cancel) response.body.cancel();
        return {
          error: "That response is " + length + " bytes, more than the " + AGENT_FETCH_MAX_BYTES + " that can be read.",
        };
      }
      const MAX_BODY_CHARS = 1024 * 1024;
      let text = "";
      let truncated = false;
      if (response.body && typeof response.body.getReader === "function") {
        const reader = response.body.getReader();
        const decoder = new TextDecoder();
        let bytesRead = 0;
        while (true) {
          const chunk = await reader.read();
          if (chunk.done) break;
          if (chunk.value) {
            bytesRead += chunk.value.byteLength;
            text += decoder.decode(chunk.value, { stream: true });
            if (text.length > MAX_BODY_CHARS || bytesRead > AGENT_FETCH_MAX_BYTES) {
              truncated = true;
              text = text.slice(0, MAX_BODY_CHARS);
              try {
                await reader.cancel();
              } catch (_) {}
              break;
            }
          }
        }
        if (!truncated) text += decoder.decode();
      } else {
        text = await response.text();
        if (text.length > MAX_BODY_CHARS) {
          truncated = true;
          text = text.slice(0, MAX_BODY_CHARS);
        }
      }
      const mime = String(response.headers.get("content-type") || "").split(";")[0].trim();
      return {
        status: response.status,
        mime,
        ms: Date.now() - started,
        size: text.length,
        body: text,
        truncated,
        url: response.url || url,
        method,
        headers,
        requestBody: body,
      };
    } catch (e) {
      return {
        error:
          "The page could not fetch it: " +
          String((e && e.message) || e) +
          ". A request to another site that does not allow this page's origin fails; page_navigate opens it in a tab instead.",
      };
    }
  }

  async function agentVersion(request) {
    const depth = (request && request._depth) || 0;
    if (document.body) agentWatch();
    if (request && request.regard_element) {
      await agentRegardDeep(request.regard_element);
    }
    const rawFrames = document.body ? agentVisibleFrames() : [];
    const childVersions = {};
    if (depth < AGENT_MAX_FRAME_DEPTH) {
      for (const frame of rawFrames.slice(0, AGENT_MAX_FRAMES)) {
        const sub = await evalInFrame(frame.element, { op: "agent_version", _depth: depth + 1 });
        childVersions[String(frame.id)] = sub && sub.data ? sub.data.version : "error";
      }
    }
    const age = agentLastUserInputAt ? Math.max(0, Date.now() - agentLastUserInputAt) : 999999999;
    return {
      version: document.body ? agentPageState.version : 0,
      loading: document.readyState === "loading",
      url: document.URL,
      frames: rawFrames.map(f => f.id),
      child_versions: childVersions,
      userInputAgeMs: age,
      user_input_age_ms: age,
    };
  }

  // Page-side network recording for network_list / network_read / network_fetch without touching upstream C++.
  let agentNetworkInstalled = false;
  let agentNetworkMainHookActive = false;
  const agentNetworkBuffer = [];
  const agentSeenResources = new Set();

  function agentNetworkStart() {
    if (agentNetworkInstalled) return;
    agentNetworkInstalled = true;
    // Record the document load itself from navigation timing.
    try {
      const navEntries = performance.getEntriesByType("navigation");
      if (navEntries && navEntries.length) {
        const nav = navEntries[0];
        agentNetworkBuffer.push({
          url: document.URL,
          method: "GET",
          type: "document",
          status: nav.responseStatus || 200,
          mime: "text/html",
          size: nav.decodedBodySize || (document.documentElement ? document.documentElement.outerHTML.length : 0),
          ms: Math.round(nav.duration || 0),
          cached: nav.transferSize === 0 && nav.decodedBodySize > 0,
          done: true,
          body: document.documentElement ? document.documentElement.outerHTML.slice(0, 1024 * 1024) : null,
          truncated: false,
          requestBody: null,
          requestBodyCut: false,
          headers: {},
        });
      }
    } catch (_) {}

    window.addEventListener("__zendia_net_ready", () => {
      agentNetworkMainHookActive = true;
    });
    window.addEventListener("__zendia_net_entry", ev => {
      agentNetworkMainHookActive = true;
      try {
        const entry = typeof ev.detail === "string" ? JSON.parse(ev.detail) : ev.detail;
        if (entry && entry.url) {
          agentNetworkBuffer.push(entry);
          while (agentNetworkBuffer.length > 300) agentNetworkBuffer.shift();
        }
      } catch (_) {}
    });

    // Inject main-world fetch & XMLHttpRequest wrapper so XHR/fetch responses and headers are captured.
    try {
      const script = document.createElement("script");
      script.textContent =
        "(function(){if(window.__zendiaNetHooked){try{window.dispatchEvent(new Event('__zendia_net_ready'));}catch(_){}return;}window.__zendiaNetHooked=true;try{window.dispatchEvent(new Event('__zendia_net_ready'));}catch(_){}" +
        "var TEXT=/json|xml|^text\\/|graphql|csv|javascript|x-www-form/i;" +
        "function emit(e){try{window.dispatchEvent(new CustomEvent('__zendia_net_entry',{detail:JSON.stringify(e)}));}catch(_){}}" +
        "var origFetch=window.fetch;" +
        "if(typeof origFetch==='function'){window.fetch=function(input,init){" +
        "var url=typeof input==='string'?input:(input&&input.url)||String(input||'');" +
        "try{url=new URL(url,location.href).href;}catch(_){}" +
        "var method=((init&&init.method)||(input&&input.method)||'GET').toUpperCase();" +
        "var reqHeaders={};try{var h=new Headers((init&&init.headers)||(input&&input.headers)||undefined);h.forEach(function(v,k){reqHeaders[k.toLowerCase()]=v;});}catch(_){}" +
        "var reqBody=null,reqCut=false;if(init&&typeof init.body==='string'){reqCut=init.body.length>65536;reqBody=init.body.slice(0,65536);}" +
        "var t0=Date.now();" +
        "return origFetch.apply(this,arguments).then(function(res){" +
        "var mime=String(res.headers.get('content-type')||'').split(';')[0].trim();" +
        "var ms=Date.now()-t0;var status=res.status||0;" +
        "if(TEXT.test(mime)){try{res.clone().text().then(function(txt){" +
        "var cut=txt.length>1048576;emit({url:url,method:method,type:'fetch',status:status,mime:mime,size:txt.length,ms:ms,cached:false,done:true,body:cut?txt.slice(0,1048576):txt,truncated:cut,requestBody:reqBody,requestBodyCut:reqCut,headers:reqHeaders});" +
        "}).catch(function(){emit({url:url,method:method,type:'fetch',status:status,mime:mime,size:0,ms:ms,cached:false,done:true,body:null,truncated:false,requestBody:reqBody,requestBodyCut:reqCut,headers:reqHeaders});});}catch(_){}}" +
        "else{emit({url:url,method:method,type:'fetch',status:status,mime:mime,size:Number(res.headers.get('content-length'))||0,ms:ms,cached:false,done:true,body:null,truncated:false,requestBody:reqBody,requestBodyCut:reqCut,headers:reqHeaders});}" +
        "return res;},function(err){emit({url:url,method:method,type:'fetch',status:0,mime:'',size:0,ms:Date.now()-t0,cached:false,done:true,body:null,truncated:false,requestBody:reqBody,requestBodyCut:reqCut,headers:reqHeaders});throw err;});};}" +
        "var OrigXHR=window.XMLHttpRequest;" +
        "if(OrigXHR&&OrigXHR.prototype){var oOpen=OrigXHR.prototype.open,oSet=OrigXHR.prototype.setRequestHeader,oSend=OrigXHR.prototype.send;" +
        "OrigXHR.prototype.open=function(m,u){this.__zn={method:String(m||'GET').toUpperCase(),url:String(u||''),headers:{}};try{this.__zn.url=new URL(this.__zn.url,location.href).href;}catch(_){}return oOpen.apply(this,arguments);};" +
        "OrigXHR.prototype.setRequestHeader=function(k,v){if(this.__zn)this.__zn.headers[String(k).toLowerCase()]=String(v);return oSet.apply(this,arguments);};" +
        "OrigXHR.prototype.send=function(b){var info=this.__zn;if(info){info.t0=Date.now();if(typeof b==='string'){info.cut=b.length>65536;info.reqBody=b.slice(0,65536);}" +
        "this.addEventListener('loadend',function(){var mime=String(this.getResponseHeader('content-type')||'').split(';')[0].trim();" +
        "var body=null,trunc=false,size=0;try{if(TEXT.test(mime)&&(this.responseType===''||this.responseType==='text')){var t=String(this.responseText||'');size=t.length;trunc=t.length>1048576;body=trunc?t.slice(0,1048576):t;}}catch(_){}" +
        "emit({url:info.url,method:info.method,type:'xhr',status:this.status||0,mime:mime,size:size,ms:Date.now()-info.t0,cached:false,done:true,body:body,truncated:trunc,requestBody:info.reqBody||null,requestBodyCut:!!info.cut,headers:info.headers});});}return oSend.apply(this,arguments);};}" +
        "})();";
      (document.head || document.documentElement).appendChild(script);
      script.remove();
    } catch (_) {}
  }

  function agentNetworkDrain() {
    agentNetworkStart();
    // Also harvest PerformanceResourceTiming for non-XHR/fetch assets (and for fetch/XHR if CSP blocked inline hook).
    try {
      const resources = performance.getEntriesByType("resource") || [];
      for (const r of resources) {
        const key = r.name + "|" + Math.round(r.startTime);
        if (agentSeenResources.has(key)) continue;
        agentSeenResources.add(key);
        const init = String(r.initiatorType || "").toLowerCase();
        if (agentNetworkMainHookActive && (init === "fetch" || init === "xmlhttprequest")) continue;
        const typeMap = {
          fetch: "fetch",
          xmlhttprequest: "xhr",
          script: "script",
          link: "style",
          css: "style",
          img: "image",
          image: "image",
          font: "font",
          audio: "media",
          video: "media",
          beacon: "ping",
          iframe: "document",
        };
        agentNetworkBuffer.push({
          url: r.name,
          method: "GET",
          type: typeMap[init] || "other",
          status: r.responseStatus || 200,
          mime: "",
          size: r.decodedBodySize || r.transferSize || 0,
          ms: Math.round(r.duration || 0),
          cached: r.transferSize === 0 && r.decodedBodySize > 0,
          done: true,
          body: null,
          truncated: false,
          requestBody: null,
          requestBodyCut: false,
          headers: {},
        });
      }
    } catch (_) {}
    return agentNetworkBuffer.splice(0);
  }

  // Installs `window.zendia` bridge inside sandboxed `ui_show` auxiliary pages (matching ZendiaUiChild).
  // ---------------------------------------------------------------------------------------------------------------
  // Media playback inspection & active advancing verification (`agentMediaSnapshot` / `agentMediaCheck`)
  // ---------------------------------------------------------------------------------------------------------------

  const agentMediaClock = new WeakMap();

  function agentMediaTextOf(selectors) {
    for (const sel of selectors) {
      try {
        const el = document.querySelector(sel);
        if (!el) continue;
        const txt = String(el.innerText || el.textContent || "").replace(/\s+/g, " ").trim();
        if (txt) return txt.slice(0, 200);
      } catch (_) {}
    }
    return "";
  }

  function agentMediaAdInfo(mediaEl) {
    try {
      const host = mediaEl && mediaEl.closest
        ? mediaEl.closest(".html5-video-player, [class*='player'], [id*='player']") || document
        : document;
      const ytAdPlayer =
        (host !== document && host.classList && (host.classList.contains("ad-showing") || host.classList.contains("ad-interrupting"))) ||
        !!document.querySelector(".html5-video-player.ad-showing, .html5-video-player.ad-interrupting");
      const adOverlay =
        (host.querySelector && host.querySelector(
          ".ytp-ad-player-overlay, .ytp-ad-player-overlay-layout, .ytp-ad-text, .ytp-ad-preview-text, .ytp-ad-badge, [data-ad-playing='true'], [class*='ad-overlay'][class*='active']"
        )) || null;
      const skipBtn =
        (host.querySelector && host.querySelector(
          ".ytp-ad-skip-button, .ytp-ad-skip-button-modern, .ytp-skip-ad-button, button[aria-label*='skip ad' i]"
        )) || null;
      const overlayVisible = !!(adOverlay && agentVisible(adOverlay));
      const skipVisible = !!(skipBtn && agentVisible(skipBtn));
      const ad = ytAdPlayer || overlayVisible || skipVisible;
      const adText = ad
        ? String((adOverlay && (adOverlay.innerText || adOverlay.textContent)) || "").replace(/\s+/g, " ").trim().slice(0, 120)
        : "";
      return { ad, adText, skippable: skipVisible };
    } catch (_) {
      return { ad: false, adText: "", skippable: false };
    }
  }

  function agentMediaPageMeta() {
    const title = agentMediaTextOf([
      "ytd-watch-metadata h1 yt-formatted-string",
      "ytd-watch-metadata h1",
      "#title h1 yt-formatted-string",
      ".ytp-title-link",
      "[data-testid='context-item-info-title']",
      ".playbackSoundBadge__titleLink",
      ".player-title",
      "h1",
    ]);
    const channel = agentMediaTextOf([
      "ytd-watch-metadata ytd-channel-name a",
      "#owner #channel-name a",
      "[data-testid='context-item-info-subtitles']",
      ".playbackSoundBadge__lightLink",
    ]);
    let session = null;
    try {
      const ms = navigator.mediaSession;
      if (ms) {
        const md = ms.metadata;
        const playbackState = String(ms.playbackState || "none");
        const hasMeta = !!(md && (md.title || md.artist || md.album));
        if (hasMeta || (playbackState && playbackState !== "none")) {
          session = {
            playbackState,
            title: md && md.title ? String(md.title).slice(0, 200) : "",
            artist: md && md.artist ? String(md.artist).slice(0, 200) : "",
            album: md && md.album ? String(md.album).slice(0, 200) : "",
          };
        }
      }
    } catch (_) {}
    return { title, channel, session };
  }

  function agentMediaElements() {
    const root = document.body || document.documentElement;
    if (!root) return [];
    const found = [];
    for (const el of deepElements(root)) {
      const tag = el.localName;
      if (tag === "video" || tag === "audio") {
        found.push(el);
      }
    }
    return found;
  }

  function agentDescribeMediaEl(el, pageMeta, nowMs, sampleDelta) {
    const paused = !!el.paused;
    const ended = !!el.ended;
    const muted = !!el.muted;
    const volume = typeof el.volume === "number" && isFinite(el.volume) ? Math.round(el.volume * 100) / 100 : 1;
    const playbackRate =
      typeof el.playbackRate === "number" && isFinite(el.playbackRate) ? Math.round(el.playbackRate * 100) / 100 : 1;
    const readyState = Number(el.readyState) || 0;
    const networkState = Number(el.networkState) || 0;
    const rawTime = Number(el.currentTime);
    const currentTime = isFinite(rawTime) ? Math.round(rawTime * 100) / 100 : 0;
    const rawDur = Number(el.duration);
    const live = rawDur === Infinity;
    const duration = isFinite(rawDur) ? Math.round(rawDur * 100) / 100 : null;
    const src = String(el.currentSrc || el.src || "").slice(0, 240);
    const rect = el.getBoundingClientRect ? el.getBoundingClientRect() : { width: 0, height: 0 };
    const visible = el.localName === "video" ? rect.width >= 8 && rect.height >= 8 && agentVisible(el) : true;
    const err = el.error ? { code: el.error.code || 0, message: String(el.error.message || "").slice(0, 120) } : null;

    let advancing = null;
    let deltaTime = null;
    if (sampleDelta !== undefined && sampleDelta !== null) {
      deltaTime = Math.round(sampleDelta * 100) / 100;
      advancing = !paused && !ended && sampleDelta >= 0.15;
    } else {
      const prev = agentMediaClock.get(el);
      if (prev && nowMs - prev.at >= 200 && nowMs - prev.at <= 15000) {
        deltaTime = Math.round((currentTime - prev.t) * 100) / 100;
        advancing = !paused && !ended && currentTime - prev.t >= 0.1;
      }
      agentMediaClock.set(el, { t: currentTime, at: nowMs });
    }

    let state = "idle";
    if (err) {
      state = "error";
    } else if (ended) {
      state = "ended";
    } else if (paused) {
      state = readyState === 0 && currentTime === 0 && !src ? "idle" : "paused";
    } else if (readyState < 3) {
      state = "buffering";
    } else if (advancing === false && sampleDelta !== undefined && sampleDelta !== null) {
      state = "stalled";
    } else {
      state = "playing";
    }

    const adInfo = agentMediaAdInfo(el);
    const elTitle = String(
      el.getAttribute("title") ||
        el.getAttribute("aria-label") ||
        (pageMeta.session && pageMeta.session.title) ||
        pageMeta.title ||
        ""
    )
      .replace(/\s+/g, " ")
      .trim()
      .slice(0, 200);

    return {
      kind: el.localName,
      state,
      paused,
      ended,
      muted,
      volume,
      playbackRate,
      readyState,
      networkState,
      currentTime,
      duration,
      live,
      visible,
      title: elTitle,
      artist: (pageMeta.session && pageMeta.session.artist) || pageMeta.channel || "",
      album: (pageMeta.session && pageMeta.session.album) || "",
      src,
      ad: adInfo.ad,
      adText: adInfo.adText,
      skippable: adInfo.skippable,
      advancing,
      deltaTime,
      error: err,
    };
  }

  function agentMediaSnapshot() {
    const pageMeta = agentMediaPageMeta();
    const nowMs = Date.now();
    const els = agentMediaElements();
    const items = els.map(el => agentDescribeMediaEl(el, pageMeta, nowMs, null));
    return {
      pageTitle: String(document.title || "").slice(0, 200),
      url: String(document.URL || ""),
      playerTitle: pageMeta.title,
      channel: pageMeta.channel,
      session: pageMeta.session,
      items,
    };
  }

  async function agentMediaSnapshotTree(request) {
    const depth = (request && request._depth) || 0;
    const snap = agentMediaSnapshot();
    const frames = [];
    if (depth < AGENT_MAX_FRAME_DEPTH && document.body) {
      const rawFrames = agentVisibleFrames();
      const subs = await Promise.all(
        rawFrames.slice(0, AGENT_MAX_FRAMES).map(async frame => {
          if (agentCaptchaOfUrl(frame.src)) return null;
          const sub = await evalInFrame(frame.element, { op: "agent_media_snapshot", _depth: depth + 1 });
          return {
            id: "f" + frame.id,
            src: frame.src,
            media: sub && sub.data ? sub.data : null,
          };
        })
      );
      for (const s of subs) {
        if (s && s.media && ((s.media.items && s.media.items.length) || s.media.session || (s.media.frames && s.media.frames.length))) {
          frames.push(s);
        }
      }
    }
    snap.frames = frames;
    return snap;
  }

  function agentDiffMediaTree(before, after) {
    if (!after) return null;
    const beforeItems = (before && before.items) || [];
    const items = (after.items || []).map((item, idx) => {
      const prev = beforeItems[idx];
      const delta = prev && typeof prev.currentTime === "number" ? Math.round((item.currentTime - prev.currentTime) * 100) / 100 : 0;
      const advancing = !item.paused && !item.ended && delta >= 0.15;
      let state = item.state;
      if (state === "playing" && !advancing) state = "stalled";
      return Object.assign({}, item, { deltaTime: delta, advancing, state });
    });
    const beforeFrames = new Map(((before && before.frames) || []).map(f => [f.id, f.media]));
    const frames = (after.frames || [])
      .map(f => ({
        id: f.id,
        src: f.src,
        media: agentDiffMediaTree(beforeFrames.get(f.id), f.media),
      }))
      .filter(f => f.media && ((f.media.items && f.media.items.length) || f.media.session || (f.media.frames && f.media.frames.length)));
    return Object.assign({}, after, { items, frames });
  }

  async function agentMediaCheck(request) {
    const sampleMs = Math.max(300, Math.min(5000, Number(request && request.sample_ms) || 1000));
    const depth = (request && request._depth) || 0;
    const els = agentMediaElements();
    const startTimes = new Map();
    const eventsByEl = new Map();
    const cleanups = [];

    for (const el of els) {
      const t0 = Number(el.currentTime);
      startTimes.set(el, isFinite(t0) ? t0 : 0);
      const evList = [];
      eventsByEl.set(el, evList);
      for (const name of ["playing", "pause", "waiting", "stalled", "ended", "error"]) {
        const handler = () => {
          if (evList.length < 12) evList.push(name);
        };
        el.addEventListener(name, handler);
        cleanups.push(() => el.removeEventListener(name, handler));
      }
    }

    // Take an instant pre-sample snapshot of visible child frames (stays well under Ladybird's 1s cross-process frame eval timeout).
    const beforeFrames = new Map();
    if (depth < AGENT_MAX_FRAME_DEPTH && document.body) {
      const rawFrames = agentVisibleFrames();
      await Promise.all(
        rawFrames.slice(0, AGENT_MAX_FRAMES).map(async frame => {
          if (agentCaptchaOfUrl(frame.src)) return;
          const sub = await evalInFrame(frame.element, { op: "agent_media_snapshot", _depth: depth + 1 });
          if (sub && sub.data) beforeFrames.set("f" + frame.id, sub.data);
        })
      );
    }

    const tStart = Date.now();
    await new Promise(resolve => setTimeout(resolve, sampleMs));
    const wallMs = Date.now() - tStart;
    for (const fn of cleanups) {
      try {
        fn();
      } catch (_) {}
    }

    const pageMeta = agentMediaPageMeta();
    const nowMs = Date.now();
    const currentEls = agentMediaElements();
    const items = currentEls.map(el => {
      const t1 = Number(el.currentTime);
      const cur = isFinite(t1) ? t1 : 0;
      const had = startTimes.has(el);
      const delta = had ? cur - startTimes.get(el) : 0;
      agentMediaClock.set(el, { t: cur, at: nowMs });
      const desc = agentDescribeMediaEl(el, pageMeta, nowMs, delta);
      desc.events = eventsByEl.get(el) || [];
      return desc;
    });

    const frames = [];
    if (depth < AGENT_MAX_FRAME_DEPTH && document.body) {
      const rawFrames = agentVisibleFrames();
      const subs = await Promise.all(
        rawFrames.slice(0, AGENT_MAX_FRAMES).map(async frame => {
          if (agentCaptchaOfUrl(frame.src)) return null;
          const sub = await evalInFrame(frame.element, { op: "agent_media_snapshot", _depth: depth + 1 });
          if (!sub || !sub.data) return null;
          const fid = "f" + frame.id;
          return {
            id: fid,
            src: frame.src,
            media: agentDiffMediaTree(beforeFrames.get(fid), sub.data),
          };
        })
      );
      for (const f of subs) {
        if (f && f.media && ((f.media.items && f.media.items.length) || f.media.session || (f.media.frames && f.media.frames.length))) {
          frames.push(f);
        }
      }
    }

    return {
      pageTitle: String(document.title || "").slice(0, 200),
      url: String(document.URL || ""),
      playerTitle: pageMeta.title,
      channel: pageMeta.channel,
      session: pageMeta.session,
      sampleMs: wallMs,
      items,
      frames,
    };
  }

  // Firefox Accounts WebChannel bridge: strictly scoped to the configured FxA origin.
  let webChannelConfig = null;
  let webChannelInstalled = false;

  function installWebChannel(allowedOrigin, channelId) {
    if (!allowedOrigin || !channelId) return;
    if (String(window.location.origin) !== String(allowedOrigin)) return;
    webChannelConfig = {
      allowedOrigin: String(allowedOrigin),
      channelId: String(channelId),
    };
    if (webChannelInstalled) return;
    webChannelInstalled = true;
    window.addEventListener(
      "WebChannelMessageToChrome",
      ev => {
        try {
          if (!webChannelConfig) return;
          if (String(window.location.origin) !== webChannelConfig.allowedOrigin) return;
          // Firefox Desktop sends stringified JSON detail; accept object detail as a defensive fallback.
          const envelope = typeof ev.detail === "string" ? JSON.parse(ev.detail) : ev.detail;
          if (!envelope || typeof envelope !== "object") return;
          if (String(envelope.id || "") !== webChannelConfig.channelId) return;
          const msg = envelope.message;
          if (!msg || typeof msg !== "object" || typeof msg.command !== "string") return;
          postEvent({
            kind: "web_channel_to_chrome",
            origin: String(window.location.origin),
            channel_id: String(envelope.id),
            command: String(msg.command),
            message_id: msg.messageId != null ? String(msg.messageId) : null,
            data_json: JSON.stringify(msg.data != null ? msg.data : {}),
          });
        } catch (_) {}
      },
      true
    );
  }

  function sendWebChannelToContent(allowedOrigin, channelId, messageJson) {
    if (!allowedOrigin || !channelId) return;
    if (String(window.location.origin) !== String(allowedOrigin)) return;
    try {
      const message = JSON.parse(messageJson);
      // Match Firefox Desktop by passing stringified JSON detail (primitive string avoids cross-world cloning).
      const detail = JSON.stringify({ id: String(channelId), message });
      window.dispatchEvent(new CustomEvent("WebChannelMessageToContent", { detail }));
    } catch (_) {}
  }

  function installAgentUiBridge(conversationId, pageId) {
    window.__zendiaUiBridgeMeta = {
      conversationId: Number(conversationId) || 0,
      pageId: pageId ? String(pageId) : null,
    };
    const forward = msg => {
      if (!msg || !msg.action) return;
      const meta = window.__zendiaUiBridgeMeta || { conversationId: 0, pageId: null };
      const rawHeight = typeof msg.height === "number" && Number.isFinite(msg.height) && msg.height > 0
        ? Math.round(msg.height)
        : null;
      postEvent({
        kind: "agent_ui_bridge",
        conversation_id: meta.conversationId,
        page_id: meta.pageId,
        action: String(msg.action),
        text: msg.text != null ? String(msg.text) : null,
        url: msg.url != null ? String(msg.url) : null,
        tab: msg.tab != null ? String(msg.tab) : null,
        height: rawHeight,
      });
    };
    if (!window.__zendiaUiBridgeInstalled) {
      window.__zendiaUiBridgeInstalled = true;
      window.addEventListener("message", ev => {
        try {
          const frame = document.querySelector("iframe");
          if (!frame || ev.source !== frame.contentWindow) return;
          const msg = typeof ev.data === "string" ? JSON.parse(ev.data) : ev.data;
          if (!msg || msg.__zendia_ui !== true) return;
          forward(msg);
        } catch (_) {}
      });
    }
    try {
      const frame = document.querySelector("iframe");
      const ping = () => {
        try {
          if (frame && frame.contentWindow) {
            frame.contentWindow.postMessage({ __zendia_ui_ping: true }, "*");
          }
        } catch (_) {}
      };
      if (frame) {
        if (!frame.__zendiaLoadBound) {
          frame.__zendiaLoadBound = true;
          frame.addEventListener("load", ping);
        }
        ping();
      }
    } catch (_) {}
  }

  // Exact Firefox Readerable.shouldCheckUri rules (toolkit/components/reader/Readerable.sys.mjs).
  const READER_BLOCKED_HOSTS = [
    "amazon.com",
    "github.com",
    "mail.google.com",
    "pinterest.com",
    "reddit.com",
    "twitter.com",
    "youtube.com",
    "app.slack.com",
  ];

  function readerShouldCheckUrl(urlStr, isBaseUri) {
    let parsed;
    try {
      parsed = new URL(urlStr);
    } catch (_) {
      return false;
    }
    const proto = parsed.protocol;
    if (proto !== "http:" && proto !== "https:" && proto !== "file:") {
      return false;
    }
    if (!isBaseUri && (proto === "http:" || proto === "https:")) {
      const host = parsed.hostname || "";
      const path = parsed.pathname || "/";
      if (READER_BLOCKED_HOSTS.some((b) => host === b || host.endsWith("." + b))) {
        if (host === "github.com" && !path.includes("/projects") && !path.includes("/issues")) {
          return true;
        }
        return false;
      }
      if (path === "/") {
        return false;
      }
    }
    return true;
  }

  // Decides readability using vendored unmodified Mozilla Readability-readerable.js (`isProbablyReaderable`).
  function readerableCheck() {
    if (!document.body || document.contentType === "application/pdf") {
      return { kind: "readerable", readerable: false, active: false };
    }
    const href = String((window.location && window.location.href) || "");
    if (!readerShouldCheckUrl(href, false) || !readerShouldCheckUrl(document.baseURI || href, true)) {
      return { kind: "readerable", readerable: false, active: false };
    }
    if (typeof globalThis.__zendiaIsProbablyReaderable === "function") {
      try {
        const readable = !!globalThis.__zendiaIsProbablyReaderable(
          document,
          (node) => node.clientHeight > 0 && node.clientWidth > 0,
        );
        return { kind: "readerable", readerable: readable, active: false };
      } catch (_) {
        return { kind: "readerable", readerable: false, active: false };
      }
    }
    return { kind: "readerable", readerable: false, active: false };
  }

  // The document's facts for Page Info, collected as Firefox's PageInfoChild does: the General tab's fields and every
  // meta element, and the Media tab's items (images, CSS images, video, audio, icons, image inputs, objects, embeds).
  function pageInfo() {
    const resourceSize = (url) => {
      try {
        const entry = performance.getEntriesByName(url)[0];
        return entry ? entry.encodedBodySize || entry.decodedBodySize || 0 : 0;
      } catch (_) {
        return 0;
      }
    };
    let pageSize = 0;
    try {
      const nav = performance.getEntriesByType("navigation")[0];
      pageSize = nav ? nav.encodedBodySize || nav.decodedBodySize || 0 : 0;
    } catch (_) {}
    let modified = "";
    const date = new Date(document.lastModified);
    if (date.valueOf()) {
      try {
        modified = new Intl.DateTimeFormat("en-US", { dateStyle: "long", timeStyle: "long" }).format(date);
      } catch (_) {
        modified = date.toString();
      }
    }
    const meta = [];
    for (const node of document.getElementsByTagName("meta")) {
      meta.push([node.name || node.httpEquiv || node.getAttribute("property") || "", node.content || ""]);
    }

    const media = [];
    const index = new Map();
    const valueText = (el) => (el.title || el.textContent || "").trim().replace(/\s+/g, " ");
    const add = (url, type, alt, el, isBg, altNotProvided) => {
      if (!url) return;
      const key = url + "\n" + type + "\n" + (altNotProvided ? "\u0000" : alt);
      const existing = index.get(key);
      if (existing !== undefined) {
        media[existing].count += 1;
        return;
      }
      let mime = "";
      const data = /^data:(image\/[^;,]+)/i.exec(url);
      if (data) mime = data[1].toLowerCase();
      else if (el && el.type && /^(image|video|audio)\//i.test(el.type)) mime = el.type.toLowerCase();
      let imageText = "";
      if (!isBg && el) {
        imageText = el.title || el.alt || "";
        if (!imageText && !(el instanceof HTMLImageElement)) imageText = valueText(el);
      }
      const item = {
        url, type, alt: altNotProvided ? null : (alt || ""), isBg: !!isBg, count: 1, mime,
        size: resourceSize(url), imageText,
        naturalWidth: 0, naturalHeight: 0, width: 0, height: 0,
      };
      if (!isBg && el instanceof HTMLImageElement) {
        item.naturalWidth = el.naturalWidth; item.naturalHeight = el.naturalHeight;
        item.width = el.width; item.height = el.height;
      } else if (!isBg && el instanceof HTMLVideoElement) {
        item.naturalWidth = el.videoWidth; item.naturalHeight = el.videoHeight;
      } else if (!isBg && el instanceof HTMLInputElement) {
        item.width = el.width; item.height = el.height;
      }
      index.set(key, media.length);
      media.push(item);
    };
    const cssUrls = (value) => {
      const urls = [];
      if (!value || value === "none") return urls;
      const re = /url\(\s*(["']?)(.*?)\1\s*\)/g;
      let m;
      while ((m = re.exec(value))) {
        try { urls.push(new URL(m[2], document.baseURI).href); } catch (_) {}
      }
      return urls;
    };
    const walk = (root) => {
      for (const el of root.querySelectorAll("*")) {
        const style = getComputedStyle(el);
        if (style) {
          for (const u of cssUrls(style.backgroundImage)) add(u, "bg-img", "", el, true, true);
          for (const u of cssUrls(style.borderImageSource)) add(u, "border-img", "", el, true, true);
          for (const u of cssUrls(style.listStyleImage)) add(u, "list-img", "", el, true, true);
          for (const u of cssUrls(style.cursor)) add(u, "cursor", "", el, true, true);
        }
        if (el instanceof HTMLImageElement) {
          add(el.currentSrc || el.src, "img", el.getAttribute("alt"), el, false, !el.hasAttribute("alt"));
        } else if (typeof SVGImageElement !== "undefined" && el instanceof SVGImageElement) {
          const base = el.href && el.href.baseVal;
          if (base) { try { add(new URL(base, el.baseURI).href, "img", "", el, false, false); } catch (_) {} }
        } else if (el instanceof HTMLVideoElement) {
          add(el.currentSrc || el.src, "video", "", el, false, false);
        } else if (el instanceof HTMLAudioElement) {
          add(el.currentSrc || el.src, "audio", "", el, false, false);
        } else if (el instanceof HTMLLinkElement) {
          if (el.rel && /\bicon\b/i.test(el.rel)) add(el.href, "link", "", el, false, false);
        } else if (el instanceof HTMLInputElement || el instanceof HTMLButtonElement) {
          if ((el.type || "").toLowerCase() === "image") {
            add(el.src, "input", el.getAttribute("alt"), el, false, !el.hasAttribute("alt"));
          }
        } else if (el instanceof HTMLObjectElement) {
          add(el.data, "object", valueText(el), el, false, false);
        } else if (el instanceof HTMLEmbedElement) {
          add(el.src, "embed", "", el, false, false);
        }
      }
    };
    walk(document);

    return {
      title: document.title || "",
      url: location.href,
      referrer: document.referrer || "",
      contentType: document.contentType || "",
      quirks: document.compatMode === "BackCompat",
      encoding: document.characterSet || "",
      size: pageSize,
      modified,
      meta,
      media,
      todayStart: Math.floor(new Date().setHours(0, 0, 0, 0) / 1000),
    };
  }

  // The element the screenshot tool highlights under the pointer: the one there, or its first ancestor big enough
  // to be worth a shot (at least 40 x 40 CSS pixels), clipped to the viewport.
  // ---------------------------------------------------------------------------------------------------------------
  // Logins: the page's login forms for the password manager, what they send, and filling them. It follows the old
  // Zendia's (Firefox's) heuristics: a group is a <form>, or the document for fields outside any form
  // (`signon.formlessCapture.enabled`); its username is the `autocomplete=username` field or the last text-like field
  // before the first password; two or three password fields are a change-password form; a form with only a username
  // field is the first step of a login (`signon.usernameOnlyForm.enabled`).

  let loginWatching = false;
  let loginNextRef = 1;
  const loginRefs = new Map();
  let loginLastReport = "";
  let loginLastReportAt = 0;
  let loginInputs = new Set();
  const LOGIN_TEXT_TYPES = new Set(["text", "email", "tel", "url", "number", "search", ""]);

  function loginRef(element) {
    if (!element.__zendiaLoginRef) {
      element.__zendiaLoginRef = loginNextRef++;
      loginRefs.set(element.__zendiaLoginRef, new WeakRef(element));
    }
    return element.__zendiaLoginRef;
  }

  function loginElement(ref) {
    const weak = loginRefs.get(ref);
    const element = weak && weak.deref();
    return element && element.isConnected ? element : null;
  }

  function loginIsTextField(input) {
    return input.localName === "input" && LOGIN_TEXT_TYPES.has((input.getAttribute("type") || "").toLowerCase());
  }

  function loginAutocomplete(input) {
    return (input.getAttribute("autocomplete") || "").toLowerCase();
  }

  function loginUsable(input) {
    return !input.disabled && (isRendered(input) || input.value);
  }

  // Every field group of the document and its same-origin frames.
  function loginGroups() {
    const groups = new Map();
    const docs = [document];
    for (const frame of document.querySelectorAll("iframe, frame")) {
      try {
        if (frame.contentDocument) docs.push(frame.contentDocument);
      } catch (_) {}
    }
    for (const doc of docs) {
      for (const input of doc.querySelectorAll("input")) {
        const key = input.form || doc;
        if (!groups.has(key)) groups.set(key, []);
        groups.get(key).push(input);
      }
    }
    return groups;
  }

  const loginSeenPasswords = new WeakSet();

  function loginIsPasswordField(input) {
    if (!input || input.localName !== "input") return false;
    const attrType = (input.getAttribute("type") || "").toLowerCase();
    const propType = (input.type || "").toLowerCase();
    if (attrType === "password" || propType === "password") {
      loginSeenPasswords.add(input);
      return true;
    }
    return (
      loginSeenPasswords.has(input) &&
      !/^(email|search|tel|url|number|hidden|checkbox|radio|submit|button|reset|file|date|time|month|week|datetime-local|color|range)$/.test(
        propType || attrType
      ) &&
      !/\b(username|email|one-time-code)\b/i.test(loginAutocomplete(input))
    );
  }

  function loginLabelText(input) {
    const parts = [];
    try {
      const doc = input.ownerDocument || document;
      if (input.labels && input.labels.length) {
        for (const label of input.labels) parts.push(label.textContent || "");
      } else if (input.id && doc.querySelectorAll) {
        for (const label of doc.querySelectorAll("label[for]")) {
          if (label.getAttribute("for") === input.id) parts.push(label.textContent || "");
        }
      }
      const parentLabel = input.closest ? input.closest("label") : null;
      if (parentLabel) parts.push(parentLabel.textContent || "");
      const labelledBy = input.getAttribute("aria-labelledby") || "";
      if (labelledBy && doc.getElementById) {
        for (const id of labelledBy.trim().split(/\s+/)) {
          const ref = id && doc.getElementById(id);
          if (ref) parts.push(ref.textContent || "");
        }
      }
    } catch (_) {}
    return parts.join(" ").trim();
  }

  function loginFieldHints(input) {
    if (!input) return "";
    return [
      input.name || "",
      input.id || "",
      input.getAttribute("placeholder") || "",
      input.getAttribute("aria-label") || "",
      input.getAttribute("data-testid") || "",
      loginLabelText(input),
    ]
      .join(" ")
      .toLowerCase();
  }

  function loginIsConfirmPasswordHint(input) {
    return /\b(confirm|repeat|re-?type|re-?enter|verify|again|match)\b|pw2|pass(word)?_?2|confirm_?pass|pass(word)?_?confirm|repeat_?pass/i.test(
      loginFieldHints(input)
    );
  }

  function loginIsOldPasswordHint(input) {
    return /\b(current|old|existing|previous)\b|cur_?pass|old_?pass|current_?pass/i.test(loginFieldHints(input));
  }

  function loginIsNewPasswordHint(input) {
    return /\b(new|create|choose|desired)\b|new_?pass|set_?pass/i.test(loginFieldHints(input));
  }

  function loginFormLooksLikeSignup(owner, described) {
    const snippets = [];
    const scope =
      (owner && owner.localName === "form" && owner) ||
      (described && described.passwords[0] && described.passwords[0].closest && described.passwords[0].closest("main,section,dialog,[role=dialog]")) ||
      owner;
    if (scope) {
      if (scope.getAttribute) {
        snippets.push(
          scope.getAttribute("id") || "",
          scope.getAttribute("name") || "",
          scope.getAttribute("action") || "",
          scope.getAttribute("data-testid") || ""
        );
      }
      if (scope.querySelectorAll) {
        for (const el of scope.querySelectorAll("h1, h2, h3, legend, [role=heading], button, input[type=submit], [role=button]")) {
          const text = el.localName === "input" ? el.value || "" : el.textContent || "";
          if (text) snippets.push(text);
        }
      }
    }
    try {
      snippets.push(location.pathname || "", location.search || "");
    } catch (_) {}
    const combined = snippets.join(" ");
    if (/\b(change\s+(your\s+)?password|update\s+(your\s+)?password)\b|change[-_]?password|update[-_]?password/i.test(combined)) {
      return false;
    }
    return /\b(create\s+(your\s+|an?\s+)?(account|password)|sign\s*up|register|join(\s+now)?|reset(\s+your)?\s+password|set\s+(your\s+|a\s+)?password|choose\s+(a\s+)?password|new\s+password)\b|create[-_]?account|sign[-_]?up|register|reset[-_]?password|set[-_]?password/i.test(
      combined
    );
  }

  function loginDescribe(group, owner) {
    const inputs = group.filter(loginUsable);
    const passwords = inputs.filter(loginIsPasswordField).slice(0, 3);
    let username = inputs.find((i) => loginIsTextField(i) && /\busername\b/.test(loginAutocomplete(i))) || null;
    if (!username && passwords.length) {
      const all = Array.from(group);
      const firstPassword = all.indexOf(passwords[0]);
      for (let i = firstPassword - 1; i >= 0; i--) {
        if (loginIsTextField(all[i]) && loginUsable(all[i])) {
          username = all[i];
          break;
        }
      }
    }
    if (!passwords.length) {
      // A username-only first step: one text field said to be a username, in a form.
      const texts = inputs.filter(loginIsTextField);
      const named = texts.find(
        (i) =>
          /\busername\b/.test(loginAutocomplete(i)) ||
          /user|login|email|account|identifier/i.test((i.name || "") + " " + (i.id || ""))
      );
      if (owner && owner.localName === "form" && texts.length === 1 && named) {
        return { username: named, passwords: [], usernameOnly: true };
      }
      return null;
    }
    return { username, passwords, usernameOnly: false };
  }

  function loginRoles(described, owner = null) {
    const passwords = described.passwords;
    const isNew = (i) => /new-password/.test(loginAutocomplete(i));
    const isCurrent = (i) => /current-password/.test(loginAutocomplete(i));
    let current = null;
    let fresh = null;
    let confirm = null;
    const markedNew = passwords.find(isNew);
    if (markedNew) {
      const freshIdx = passwords.indexOf(markedNew);
      if (
        passwords.length === 2 &&
        freshIdx === 1 &&
        !isCurrent(passwords[0]) &&
        (loginIsConfirmPasswordHint(passwords[1]) ||
          (!loginIsOldPasswordHint(passwords[0]) && loginFormLooksLikeSignup(owner, described)))
      ) {
        fresh = passwords[0];
        confirm = passwords[1];
      } else {
        // The page says which is the new one; a field after it is confirmation, a field before it the old password.
        fresh = markedNew;
        confirm = passwords.find((p, idx) => idx > freshIdx && !isCurrent(p)) || null;
        current =
          passwords.find(isCurrent) ||
          passwords.find((p, idx) => p !== markedNew && p !== confirm && !isNew(p) && idx < freshIdx) ||
          null;
      }
    } else if (passwords.length === 1) {
      current = passwords[0];
    } else if (passwords.length >= 2) {
      const marked = passwords.find(isCurrent);
      if (marked) {
        current = marked;
        const curIdx = passwords.indexOf(marked);
        const after = passwords.filter((p, idx) => idx > curIdx && !isCurrent(p));
        fresh = after[0] || passwords.find((p) => p !== marked) || null;
        confirm = after[1] || null;
      } else if (passwords.length === 3) {
        current = passwords[0];
        fresh = passwords[1];
        confirm = passwords[2];
      } else {
        const p0 = passwords[0];
        const p1 = passwords[1];
        if (loginIsOldPasswordHint(p0) && !loginIsConfirmPasswordHint(p1)) {
          current = p0;
          fresh = p1;
        } else if (loginIsConfirmPasswordHint(p1) && !loginIsOldPasswordHint(p0)) {
          fresh = p0;
          confirm = p1;
        } else if (loginIsNewPasswordHint(p1) && !loginIsNewPasswordHint(p0)) {
          current = p0;
          fresh = p1;
        } else if (loginIsNewPasswordHint(p0)) {
          fresh = p0;
          confirm = p1;
        } else if (loginFormLooksLikeSignup(owner, described) || Boolean(described.username) || (p0.value && p0.value === p1.value)) {
          fresh = p0;
          confirm = p1;
        } else {
          current = p0;
          fresh = p1;
        }
      }
    }
    return { current, fresh, confirm };
  }

  function loginActionOrigin(owner) {
    if (!owner || owner.localName !== "form") return null;
    try {
      const action = owner.getAttribute("action");
      if (!action || /^\s*javascript:/i.test(action)) return null;
      return new URL(action, owner.ownerDocument.baseURI).origin;
    } catch (_) {
      return null;
    }
  }

  function loginScan() {
    const forms = [];
    for (const [owner, group] of loginGroups()) {
      const described = loginDescribe(group, owner);
      if (!described || described.usernameOnly) continue;
      const roles = loginRoles(described, owner);
      const password = roles.current || roles.fresh;
      forms.push({
        username_ref: described.username ? loginRef(described.username) : 0,
        password_ref: password ? loginRef(password) : 0,
        new_password_ref: roles.fresh ? loginRef(roles.fresh) : 0,
        username_field: described.username ? described.username.name || described.username.id || "" : "",
        password_field: password ? password.name || password.id || "" : "",
        username_value: described.username ? described.username.value : "",
        password_value: password ? password.value : "",
        action_origin: loginActionOrigin(owner),
        password_rules: roles.fresh ? roles.fresh.getAttribute("passwordrules") || "" : "",
        max_length: roles.fresh && roles.fresh.maxLength > 0 ? roles.fresh.maxLength : 0,
      });
    }
    return { kind: "login_forms", origin: location.origin, forms };
  }

  function loginCapture(owner, group) {
    const described = loginDescribe(group, owner);
    if (!described) return;
    if (described.usernameOnly) {
      const value = described.username.value.trim();
      if (value) postEvent({ kind: "login_username_submitted", origin: location.origin, username: value });
      return;
    }
    const roles = loginRoles(described, owner);
    const password = (roles.fresh && roles.fresh.value ? roles.fresh : roles.confirm && roles.confirm.value ? roles.confirm : null) || roles.fresh || roles.current;
    if (!password || !password.value) return;
    const report = {
      kind: "login_submitted",
      origin: location.origin,
      action_origin: loginActionOrigin(owner),
      username: described.username ? described.username.value.trim() : "",
      password: password.value,
      old_password: roles.fresh && roles.current && roles.current.value ? roles.current.value : null,
      username_field: described.username ? described.username.name || described.username.id || "" : "",
      password_field: password.name || password.id || "",
    };
    // NB: A form both submitted and navigated away from reports once.
    const key = JSON.stringify([report.username, report.password, report.old_password]);
    const now = Date.now();
    if (key === loginLastReport && now - loginLastReportAt < 5000) return;
    loginLastReport = key;
    loginLastReportAt = now;
    postEvent(report);
  }

  function loginGroupOf(element) {
    if (!element) return null;
    const owner = element.form || element.ownerDocument;
    const group = Array.from(owner.querySelectorAll ? owner.querySelectorAll("input") : []);
    if (owner.localName === "form") {
      for (const input of element.ownerDocument.querySelectorAll("input[form]")) {
        if (input.form === owner && !group.includes(input)) group.push(input);
      }
    } else {
      // NB: Fields outside forms only.
      return { owner, group: group.filter((input) => !input.form) };
    }
    return { owner, group };
  }

  function loginFieldRole(element) {
    if (!element || element.localName !== "input") return null;
    const found = loginGroupOf(element);
    if (!found) return null;
    const described = loginDescribe(found.group, found.owner);
    if (!described || described.usernameOnly) return null;
    const roles = loginRoles(described, found.owner);
    if (element === described.username) return "username";
    if (element === roles.fresh || element === roles.confirm) return "new_password";
    if (described.passwords.includes(element)) return "password";
    return null;
  }

  const EXTENSION_OVERLAY_Z_MIN = 2147480000;
  const EXTENSION_AFFORDANCE_DEFER_MS = 220;

  let trackedDropdownEl = null;
  let trackedDropdownKey = "";
  let trackedDropdownRaf = 0;
  let trackedDropdownWindowBound = false;
  let trackedDropdownObscured = false;
  let deferredFocusTimer = 0;
  let deferredFocusEl = null;
  let overlayCheckTimers = [];
  const trackedDropdownDocs = new WeakSet();

  // Returns true when `ancestor` contains `descendant` across open Shadow DOM boundaries as well as light DOM.
  function composedContains(ancestor, descendant) {
    if (!ancestor || !descendant) return false;
    try {
      if (ancestor.contains(descendant)) return true;
    } catch (_) {}
    let node = descendant;
    while (node) {
      if (node === ancestor) return true;
      const root = node.getRootNode ? node.getRootNode() : null;
      if (root && root !== node && root.host) {
        node = root.host;
        try {
          if (ancestor.contains(node)) return true;
        } catch (_) {}
      } else {
        break;
      }
    }
    return false;
  }

  function isExtensionIframe(node) {
    if (!node || node.nodeType !== 1) return false;
    if (node.localName === "iframe") {
      const src = node.getAttribute("src") || "";
      return src.startsWith("chrome-extension://") || src.startsWith("moz-extension://");
    }
    if (node.shadowRoot) {
      try {
        if (node.shadowRoot.querySelector("iframe[src^='chrome-extension://'], iframe[src^='moz-extension://']")) {
          return true;
        }
      } catch (_) {}
    }
    return false;
  }

  // Returns true when `candidate` hit at (px, py) in `doc` is an injected floating overlay (such as any password
  // manager extension's inline icon or dropdown, whether light DOM, open/closed shadow host, popover, or iframe),
  // never an ancestor/descendant of `field` or regular in-flow page UI.
  function isExternalOverlayElement(candidate, field, doc, px, py) {
    if (!candidate || candidate.nodeType !== 1 || candidate === field) return false;
    if (candidate === doc.body || candidate === doc.documentElement) return false;
    if (composedContains(candidate, field) || composedContains(field, candidate)) return false;
    if (isExtensionIframe(candidate)) return true;
    try {
      if (candidate.matches && candidate.matches(":popover-open")) return true;
    } catch (_) {}
    // Fast O(1) pre-filter before forcing style/layout queries: ordinary static text/form/table tags not mounted at
    // root and without custom tag / popover / inline style are not extension floating overlays.
    const tag = candidate.localName;
    const isCustomEl = tag.includes("-");
    const atRoot = candidate.parentNode === doc.body || candidate.parentNode === doc.documentElement;
    if (
      !isCustomEl &&
      !atRoot &&
      !candidate.hasAttribute("popover") &&
      !candidate.hasAttribute("style") &&
      /^(p|li|ul|ol|dl|dt|dd|h[1-6]|label|input|textarea|select|option|td|th|tr|tbody|thead|table|br|hr|a|strong|em|b|i|small|code|pre|svg|path)$/.test(
        tag
      )
    ) {
      return false;
    }
    const win = doc.defaultView || window;
    let cs;
    let cr;
    try {
      cs = win.getComputedStyle(candidate);
      cr = candidate.getBoundingClientRect();
    } catch (_) {
      return false;
    }
    if (!cs || cs.display === "none" || cs.visibility === "hidden" || parseFloat(cs.opacity) === 0) return false;
    const z = parseInt(cs.zIndex, 10) || 0;
    const positioned = cs.position === "fixed" || cs.position === "absolute";
    // Closed-shadow-root hosts (e.g. Proton Pass, Bitwarden) often have a 0x0 or off-rect light-DOM box while
    // elementsFromPoint(px, py) hits their fixed-position shadow dropdown and retargets to the host.
    const outsideOwnRect =
      cr.width <= 1 ||
      cr.height <= 1 ||
      px < cr.left - 2 ||
      px > cr.right + 2 ||
      py < cr.top - 2 ||
      py > cr.bottom + 2;
    if (positioned && z >= EXTENSION_OVERLAY_Z_MIN) return true;
    if (isCustomEl && atRoot && (cs.position === "fixed" || (positioned && z >= 10000) || outsideOwnRect)) return true;
    if (outsideOwnRect && (atRoot || positioned || isCustomEl || z >= 1000)) return true;
    return false;
  }

  function hasExtensionOverlayInDoc(doc, rect, field) {
    if (!doc || !rect || rect.width <= 0 || rect.height <= 0) return false;
    const win = doc.defaultView || window;
    const vw = win.innerWidth || 0;
    const vh = win.innerHeight || 0;
    if (vw <= 0 || vh <= 0) return false;
    if (doc.getElementsByTagName("iframe").length > 0) {
      try {
        const extIframes = doc.querySelectorAll(
          "iframe[src^='chrome-extension://'], iframe[src^='moz-extension://']"
        );
        for (let i = 0; i < extIframes.length; i++) {
          const ifr = extIframes[i];
          if (composedContains(ifr, field)) continue;
          const ir = ifr.getBoundingClientRect();
          if (ir.width < 60 || ir.height < 24) continue;
          const cs = win.getComputedStyle(ifr);
          if (cs.display === "none" || cs.visibility === "hidden" || parseFloat(cs.opacity) === 0) continue;
          const overlapX = ir.left < rect.right + 80 && ir.right > rect.left - 32;
          const overlapY = ir.top < rect.bottom + 140 && ir.bottom > rect.top - 80;
          if (overlapX && overlapY) return true;
        }
      } catch (_) {}
    }

    const x1 = rect.left + Math.min(24, rect.width * 0.25);
    const x2 = rect.left + Math.min(96, rect.width * 0.6);
    const x3 = rect.right - Math.min(24, rect.width * 0.25);
    const points = [
      [x1, rect.bottom + 14],
      [x2, rect.bottom + 24],
      [x1, rect.bottom + 46],
      [x3, rect.bottom + 18],
    ];
    if (rect.top > 48) {
      points.push([x1, rect.top - 16], [x2, rect.top - 28]);
    }
    const checked = new Set();
    for (let p = 0; p < points.length; p++) {
      const px = points[p][0];
      const py = points[p][1];
      if (px < 0 || py < 0 || px >= vw || py >= vh) continue;
      let hits;
      try {
        hits = doc.elementsFromPoint(px, py);
      } catch (_) {
        continue;
      }
      for (let i = 0; i < hits.length && i < 3; i++) {
        const hit = hits[i];
        if (!hit || hit === doc.body || hit === doc.documentElement) break;
        if (hit === field || composedContains(hit, field)) break;
        if (checked.has(hit)) continue;
        checked.add(hit);
        if (isExternalOverlayElement(hit, field, doc, px, py)) return true;
      }
    }
    return false;
  }

  function hasExtensionDropdownOverlay(element) {
    if (!element || !element.isConnected) return false;
    const doc = element.ownerDocument;
    if (hasExtensionOverlayInDoc(doc, element.getBoundingClientRect(), element)) return true;
    if (doc !== document) {
      const b = loginBox(element);
      const topRect = { left: b.x, top: b.y, right: b.x + b.width, bottom: b.y + b.height, width: b.width, height: b.height };
      if (hasExtensionOverlayInDoc(document, topRect, element)) return true;
    }
    return false;
  }

  // Detects an extension's inline button/icon overlaid inside a focused field (e.g. Proton Pass, 1Password,
  // Bitwarden, KeePassXC), so we can briefly wait for its async dropdown instead of flashing Zendia's dropdown.
  function hasExtensionFieldAffordance(element) {
    if (!element || !element.isConnected) return false;
    const doc = element.ownerDocument;
    const win = doc.defaultView || window;
    try {
      const bg = win.getComputedStyle(element).backgroundImage || "";
      if (bg.includes("chrome-extension://") || bg.includes("moz-extension://")) return true;
    } catch (_) {}
    const r = element.getBoundingClientRect();
    if (r.width < 24 || r.height < 12) return false;
    const vw = win.innerWidth || 0;
    const vh = win.innerHeight || 0;
    const cy = r.top + r.height / 2;
    if (cy < 0 || cy >= vh) return false;
    const pts = [
      [r.right - 14, cy],
      [r.right - 28, cy],
      [r.right - 44, cy],
      [r.right - 60, cy],
      [r.left + 16, cy],
    ];
    const checked = new Set();
    for (let p = 0; p < pts.length; p++) {
      const px = pts[p][0];
      const py = pts[p][1];
      if (px < r.left || px > r.right || px < 0 || px >= vw) continue;
      let hits;
      try {
        hits = doc.elementsFromPoint(px, py);
      } catch (_) {
        continue;
      }
      for (let i = 0; i < hits.length && i < 4; i++) {
        const hit = hits[i];
        if (!hit || hit === element || hit === doc.body || hit === doc.documentElement) break;
        if (composedContains(hit, element)) break;
        if (checked.has(hit)) continue;
        checked.add(hit);
        if (isExternalOverlayElement(hit, element, doc, px, py)) return true;
      }
    }
    return false;
  }

  function cancelDeferredFocus() {
    if (deferredFocusTimer) {
      clearTimeout(deferredFocusTimer);
      deferredFocusTimer = 0;
    }
    deferredFocusEl = null;
  }

  function clearOverlayCheckTimers() {
    for (let i = 0; i < overlayCheckTimers.length; i++) clearTimeout(overlayCheckTimers[i]);
    overlayCheckTimers.length = 0;
  }

  function checkTrackedDropdownOverlay() {
    if (!trackedDropdownEl || !trackedDropdownEl.isConnected) return false;
    const obscured = hasExtensionDropdownOverlay(trackedDropdownEl);
    if (obscured && deferredFocusTimer && deferredFocusEl === trackedDropdownEl) {
      cancelDeferredFocus();
    }
    if (obscured !== trackedDropdownObscured) {
      trackedDropdownObscured = obscured;
      postEvent({
        kind: "field_overlay_changed",
        field_ref: loginRef(trackedDropdownEl),
        obscured,
      });
    }
    return obscured;
  }

  function scheduleOverlayRechecks() {
    if (!trackedDropdownEl) return;
    clearOverlayCheckTimers();
    for (const delay of [50, 180, 400]) {
      overlayCheckTimers.push(
        setTimeout(() => {
          if (trackedDropdownEl) checkTrackedDropdownOverlay();
        }, delay)
      );
    }
  }

  function loginBox(element) {
    let x = 0;
    let y = 0;
    let sx = 1;
    let sy = 1;
    const rects = [];
    let win = element.ownerDocument.defaultView;
    while (win && win !== window && win.frameElement) {
      rects.push(win.frameElement);
      win = win.parent;
    }
    for (let i = rects.length - 1; i >= 0; i--) {
      const fb = frameBox(rects[i]);
      x += fb.left * sx;
      y += fb.top * sy;
      sx *= fb.scaleX;
      sy *= fb.scaleY;
    }
    const r = element.getBoundingClientRect();
    return { x: x + r.left * sx, y: y + r.top * sy, width: r.width * sx, height: r.height * sy };
  }

  function boxKey(box) {
    return `${Math.round(box.x)},${Math.round(box.y)},${Math.round(box.width)},${Math.round(box.height)}`;
  }

  function emitTrackedDropdownAnchor() {
    if (!trackedDropdownEl) return;
    if (!trackedDropdownEl.isConnected) {
      stopTrackingDropdownField(trackedDropdownEl);
      return;
    }
    const box = loginBox(trackedDropdownEl);
    const key = boxKey(box);
    if (key !== trackedDropdownKey) {
      trackedDropdownKey = key;
      postEvent({
        kind: "field_anchor_changed",
        field_ref: loginRef(trackedDropdownEl),
        box,
      });
    }
  }

  function scheduleDropdownAnchorUpdate() {
    if (!trackedDropdownEl || trackedDropdownRaf) return;
    trackedDropdownRaf = requestAnimationFrame(() => {
      trackedDropdownRaf = 0;
      emitTrackedDropdownAnchor();
    });
  }

  function bindDropdownAnchorWatchers(element) {
    if (!trackedDropdownWindowBound) {
      trackedDropdownWindowBound = true;
      window.addEventListener("resize", scheduleDropdownAnchorUpdate, { passive: true });
    }
    let doc = element.ownerDocument;
    while (doc) {
      if (!trackedDropdownDocs.has(doc)) {
        trackedDropdownDocs.add(doc);
        doc.addEventListener("scroll", scheduleDropdownAnchorUpdate, { capture: true, passive: true });
        doc.addEventListener("transitionend", scheduleDropdownAnchorUpdate, { capture: true, passive: true });
        doc.addEventListener("animationend", scheduleDropdownAnchorUpdate, { capture: true, passive: true });
        doc.addEventListener("pointerdown", scheduleOverlayRechecks, { capture: true, passive: true });
        doc.addEventListener("click", scheduleOverlayRechecks, { capture: true, passive: true });
        doc.addEventListener("beforetoggle", scheduleOverlayRechecks, { capture: true, passive: true });
        doc.addEventListener("toggle", scheduleOverlayRechecks, { capture: true, passive: true });
      }
      const win = doc.defaultView;
      doc = win && win !== window && win.frameElement ? win.frameElement.ownerDocument : null;
    }
  }

  function trackDropdownField(element, initialBox, initialObscured) {
    trackedDropdownEl = element;
    trackedDropdownKey = boxKey(initialBox);
    trackedDropdownObscured =
      typeof initialObscured === "boolean" ? initialObscured : hasExtensionDropdownOverlay(element);
    bindDropdownAnchorWatchers(element);
    if (trackedDropdownRaf) {
      cancelAnimationFrame(trackedDropdownRaf);
      trackedDropdownRaf = 0;
    }
    // Event-driven bounded rechecks (50 / 180 / 400 ms) catch async extension popovers and short post-focus layout
    // shifts without running a live MutationObserver, a 60 Hz rAF loop, or an indefinite 250 ms polling interval.
    scheduleOverlayRechecks();
    overlayCheckTimers.push(
      setTimeout(() => {
        if (trackedDropdownEl === element) emitTrackedDropdownAnchor();
      }, 260)
    );
  }

  function stopTrackingDropdownField(element) {
    if (deferredFocusEl && (!element || deferredFocusEl === element)) {
      cancelDeferredFocus();
    }
    if (!trackedDropdownEl || (element && element !== trackedDropdownEl)) return;
    trackedDropdownEl = null;
    trackedDropdownKey = "";
    trackedDropdownObscured = false;
    clearOverlayCheckTimers();
    if (trackedDropdownRaf) {
      cancelAnimationFrame(trackedDropdownRaf);
      trackedDropdownRaf = 0;
    }
  }

  function postLoginFocusEvent(element, described, roles, role, box, silentFocus) {
    const primaryPassword = role === "new_password" ? roles.fresh || roles.confirm : roles.current || roles.fresh;
    const confirmTarget =
      roles.confirm && roles.confirm !== primaryPassword
        ? roles.confirm
        : roles.fresh && element === roles.confirm
          ? null
          : roles.confirm;
    postEvent({
      kind: "login_field_focus",
      origin: location.origin,
      role,
      field_ref: loginRef(element),
      username_ref: described.username ? loginRef(described.username) : 0,
      password_ref: primaryPassword ? loginRef(primaryPassword) : 0,
      confirm_ref: confirmTarget ? loginRef(confirmTarget) : 0,
      box,
      value: element.value || "",
      password_rules: roles.fresh ? roles.fresh.getAttribute("passwordrules") || "" : "",
      max_length: roles.fresh && roles.fresh.maxLength > 0 ? roles.fresh.maxLength : 0,
      context_menu: silentFocus,
    });
  }

  function loginPostFocus(element, contextMenu) {
    const role = loginFieldRole(element);
    if (!role) return false;
    const found = loginGroupOf(element);
    const described = loginDescribe(found.group, found.owner);
    const roles = loginRoles(described, found.owner);
    const box = loginBox(element);
    // Avoid auto-popping the generated-password dropdown on confirmation focus when the new password is already typed,
    // while still recording FocusedLoginField so right-click menu actions work on either field.
    const silentFocus =
      !!contextMenu || (element === roles.confirm && roles.fresh && Boolean(roles.fresh.value));
    const overlayNow = !silentFocus && hasExtensionDropdownOverlay(element);
    const deferForAffordance = !silentFocus && !overlayNow && hasExtensionFieldAffordance(element);
    if (!silentFocus) trackDropdownField(element, box, overlayNow);
    if (overlayNow || deferForAffordance) {
      postLoginFocusEvent(element, described, roles, role, box, true);
      if (deferForAffordance) {
        cancelDeferredFocus();
        deferredFocusEl = element;
        deferredFocusTimer = setTimeout(() => {
          deferredFocusTimer = 0;
          if (deferredFocusEl !== element || !element.isConnected) return;
          deferredFocusEl = null;
          if (element.ownerDocument.activeElement !== element) return;
          if (hasExtensionDropdownOverlay(element)) {
            checkTrackedDropdownOverlay();
            return;
          }
          postLoginFocusEvent(element, described, roles, role, loginBox(element), false);
        }, EXTENSION_AFFORDANCE_DEFER_MS);
      }
      return true;
    }
    postLoginFocusEvent(element, described, roles, role, box, silentFocus);
    return true;
  }

  function loginOnFocus(event) {
    const element = event.composedPath ? event.composedPath()[0] : event.target;
    loginPostFocus(element, false);
  }

  function loginOnBlur(event) {
    const element = event.composedPath ? event.composedPath()[0] : event.target;
    const wasTracked = element && (element === trackedDropdownEl || element === deferredFocusEl);
    if (wasTracked) stopTrackingDropdownField(element);
    if (loginFieldRole(element) || wasTracked) {
      postEvent({ kind: "login_field_blur" });
    }
  }

  function loginLook(added) {
    if (!added) return;
    const before = loginInputs;
    const inputs = document.getElementsByTagName("input");
    const next = new Set();
    let hasNew = false;
    for (let i = 0; i < inputs.length; i++) {
      const input = inputs[i];
      next.add(input);
      if (!before.has(input)) hasNew = true;
    }
    loginInputs = next;
    if (!hasNew) return;
    const scan = loginScan();
    if (scan.forms.length) postEvent(scan);
  }

  function loginWatch(doc) {
    doc.addEventListener("focusin", loginOnFocus, true);
    doc.addEventListener("focusout", loginOnBlur, true);
    doc.addEventListener(
      "contextmenu",
      (event) => {
        const element = event.composedPath ? event.composedPath()[0] : event.target;
        if (!loginPostFocus(element, true)) {
          postEvent({ kind: "login_context_clear" });
        }
      },
      true
    );
    doc.addEventListener(
      "submit",
      (event) => {
        const form = event.target;
        if (form && form.localName === "form") {
          const found = loginGroupOf(form.querySelector("input") || form);
          if (found) loginCapture(form, found.group);
        }
      },
      true
    );
    // Logins sent by script (no submit event): a click on the group's button, Enter in a field, or leaving the
    // page with a password typed (`signon.formlessCapture.enabled`).
    doc.addEventListener(
      "click",
      (event) => {
        const button = event.target && event.target.closest ? event.target.closest("button, input[type=submit], [role=button]") : null;
        if (!button) return;
        const scope = button.form || button.closest("form") || doc;
        let input = null;
        if (scope.getElementsByTagName) {
          const inputs = scope.getElementsByTagName("input");
          for (let i = 0; i < inputs.length; i++) {
            const candidate = inputs[i];
            if ((candidate.type || "").toLowerCase() === "password" && candidate.value) {
              input = candidate;
              break;
            }
          }
        } else if (scope.querySelector) {
          input = scope.querySelector("input[type=password]");
        }
        if (!input || !input.value) return;
        const found = loginGroupOf(input);
        if (found) setTimeout(() => loginCapture(found.owner, found.group), 0);
      },
      true
    );
    doc.addEventListener(
      "keydown",
      (event) => {
        if (event.key !== "Enter") return;
        const target = event.target;
        if (!target || target.localName !== "input" || !loginFieldRole(target)) return;
        const found = loginGroupOf(target);
        if (found && found.owner.localName !== "form") setTimeout(() => loginCapture(found.owner, found.group), 0);
      },
      true
    );
  }

  // ---------------------------------------------------------------------------------------------------------------
  // Form autofill and form history: what fields a form has, what it sent, and filling several fields at once. The
  // browser core classifies the fields from what is reported here (`autofill.rs`).

  let autofillWatching = false;
  let autofillInputTimer = null;
  const AUTOFILL_TYPES = new Set(["text", "email", "tel", "url", "search", "number", "month", ""]);

  function autofillIsField(element) {
    if (!element) return false;
    if (element.localName === "select") return true;
    if (element.localName === "textarea") return true;
    return element.localName === "input" && AUTOFILL_TYPES.has((element.getAttribute("type") || "").toLowerCase());
  }

  // The texts inside an element, one for each text node.
  function autofillTexts(element, out) {
    if (/^(script|noscript|option|style)$/.test(element.localName || "")) return out;
    for (const node of element.childNodes) {
      if (out.length >= 20) break;
      if (node.nodeType === Node.TEXT_NODE) {
        const text = node.nodeValue.trim();
        if (text) out.push(text.slice(0, 200));
      } else if (node.nodeType === Node.ELEMENT_NODE) {
        autofillTexts(node, out);
      }
    }
    return out;
  }

  // The nodes before (or after) one in the page, nearest first, up to the next control, label or form.
  function* autofillNodesFrom(node, backwards) {
    const ends = (each) =>
      each.nodeType === Node.ELEMENT_NODE &&
      /^(button|input|label|meter|output|progress|select|textarea|form|fieldset|script|style)$/.test(each.localName);
    while (node) {
      let next = backwards ? node.previousSibling : node.nextSibling;
      if (!next) {
        node = node.parentNode;
        if (node && ends(node)) return;
        continue;
      }
      while (next) {
        yield next;
        if (ends(next)) return;
        node = next;
        next = backwards ? node.lastChild : node.firstChild;
      }
    }
  }

  // Labels tied to no field, by the field they stand next to.
  function autofillLooseLabels(root) {
    const out = new Map();
    for (const label of root.querySelectorAll("label")) {
      if (label.control) continue;
      const near = (backwards) => {
        for (const node of autofillNodesFrom(label, backwards)) if (autofillIsField(node)) return node;
        return null;
      };
      const after = near(false);
      const before = after && after.parentNode === label.parentNode ? null : near(true);
      const field = before && before.parentNode === label.parentNode ? before : after;
      if (field && !out.has(field)) out.set(field, label);
    }
    return out;
  }

  function autofillLabels(element, looseLabels) {
    const labels = Array.from(element.labels || []);
    if (!labels.length && looseLabels.has(element)) labels.push(looseLabels.get(element));
    const out = [];
    for (const label of labels) autofillTexts(label, out);
    if (!labels.length) {
      let text = "";
      let count = 10;
      for (const node of autofillNodesFrom(element, true)) {
        if (!count-- || (text.trim() && node.localName === "div")) break;
        if (node.nodeType === Node.TEXT_NODE) text = node.nodeValue + text;
      }
      text = text.replace(/\s+/g, " ").trim();
      if (text) out.push(text.slice(-200));
    }
    const aria = element.getAttribute("aria-label");
    if (aria) out.push(aria.slice(0, 200));
    return out;
  }

  // What a list is for, when its options tell: a card's expiry month or year, or its network.
  function autofillSelectKind(element) {
    if (element.localName !== "select") return "";
    const options = Array.from(element.options);
    const counts = (from, length) =>
      [(option) => Number(option.value), (option) => Number(option.label)].some((read) => {
        const numbers = options.map(read);
        return numbers.some((_, at) => Array.from({ length }, (_, i) => from + i).every((n, i) => numbers[at + i] === n));
      });
    if ((options.length === 12 || options.length === 13) && counts(1, 12)) return "cc-exp-month";
    if (counts(new Date().getFullYear(), 3)) return "cc-exp-year";
    const network = /^(visa|master ?card|mc|american express|amex|discover|jcb|diners( club)?|union ?pay|mir|cartes? bancaires?)$/i;
    return options.some((option) => network.test(option.value.trim()) || network.test(option.text.trim())) ? "cc-type" : "";
  }

  function autofillIsVisible(element) {
    try {
      return element.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true });
    } catch (_) {
      return isRendered(element);
    }
  }

  function autofillInfo(element, looseLabels) {
    const maxLength = Number(element.getAttribute("maxlength"));
    return {
      field_ref: loginRef(element),
      field_name: element.name || element.id || "",
      autocomplete: (element.getAttribute("autocomplete") || "").toLowerCase(),
      names: [element.id || "", element.name || "", element.getAttribute("placeholder") || ""].map((name) => name.slice(0, 200)),
      labels: autofillLabels(element, looseLabels),
      select_kind: autofillSelectKind(element),
      max_length: Number.isInteger(maxLength) && maxLength > 0 && maxLength < 10000 ? maxLength : null,
      visible: autofillIsVisible(element),
      input_type: element.localName === "input" ? (element.getAttribute("type") || "text").toLowerCase() : element.localName,
      value: element.localName === "select" ? (element.selectedOptions[0] ? element.selectedOptions[0].textContent.trim() : "") : element.value || "",
      autocomplete_off: (element.getAttribute("autocomplete") || "").toLowerCase() === "off" ||
        ((element.form && (element.form.getAttribute("autocomplete") || "").toLowerCase() === "off") || false),
    };
  }

  // The fields of a form, or the page's fields that are in none. A list can be hidden behind the page's own drawing
  // of it, so those are always taken.
  function autofillFields(scope, looseLabels, wanted) {
    const out = [];
    for (const each of scope.querySelectorAll("input, select, textarea")) {
      if ((scope.localName === "form" || !each.form) && autofillIsField(each) && wanted(each)) {
        out.push(autofillInfo(each, looseLabels));
      }
      if (out.length >= 60) break;
    }
    return out;
  }

  function postAutofillFocusEvent(element, box, suppressDropdown) {
    const scope = element.form || element.ownerDocument;
    const looseLabels = autofillLooseLabels(scope);
    const siblings = autofillFields(
      scope,
      looseLabels,
      (each) => each === element || (!each.disabled && (each.localName === "select" || autofillIsVisible(each)))
    );
    postEvent(
      Object.assign(
        { kind: "field_focus", origin: location.origin, box, siblings, suppress_dropdown: !!suppressDropdown },
        autofillInfo(element, looseLabels)
      )
    );
  }

  function autofillOnFocus(event) {
    const element = event.composedPath ? event.composedPath()[0] : event.target;
    if (!autofillIsField(element) || loginFieldRole(element)) return;
    const box = loginBox(element);
    const overlayNow = hasExtensionDropdownOverlay(element);
    const deferForAffordance = !overlayNow && hasExtensionFieldAffordance(element);
    trackDropdownField(element, box, overlayNow);
    if (overlayNow || deferForAffordance) {
      postAutofillFocusEvent(element, box, true);
      if (deferForAffordance) {
        cancelDeferredFocus();
        deferredFocusEl = element;
        deferredFocusTimer = setTimeout(() => {
          deferredFocusTimer = 0;
          if (deferredFocusEl !== element || !element.isConnected) return;
          deferredFocusEl = null;
          if (element.ownerDocument.activeElement !== element) return;
          if (hasExtensionDropdownOverlay(element)) {
            checkTrackedDropdownOverlay();
            return;
          }
          postAutofillFocusEvent(element, loginBox(element), false);
        }, EXTENSION_AFFORDANCE_DEFER_MS);
      }
      return;
    }
    postAutofillFocusEvent(element, box, false);
  }

  function autofillOnInput(event) {
    const element = event.composedPath ? event.composedPath()[0] : event.target;
    if (!event.isTrusted || !autofillIsField(element) || loginFieldRole(element)) return;
    if (autofillInputTimer !== null) clearTimeout(autofillInputTimer);
    autofillInputTimer = setTimeout(() => {
      autofillInputTimer = null;
      if (checkTrackedDropdownOverlay()) return;
      postEvent({ kind: "field_input", field_ref: loginRef(element), value: element.value || "" });
    }, 80);
  }

  function autofillOnBlur(event) {
    const element = event.composedPath ? event.composedPath()[0] : event.target;
    const wasTracked = element && (element === trackedDropdownEl || element === deferredFocusEl);
    if (wasTracked) stopTrackingDropdownField(element);
    if ((autofillIsField(element) && !loginFieldRole(element)) || wasTracked) {
      postEvent({ kind: "field_blur" });
    }
  }

  function autofillReportForm(scope) {
    const fields = autofillFields(scope, autofillLooseLabels(scope), (each) => !loginFieldRole(each));
    if (fields.some((field) => field.value)) postEvent({ kind: "form_submitted", origin: location.origin, fields });
  }

  function autofillWatch(doc) {
    doc.addEventListener("focusin", autofillOnFocus, true);
    doc.addEventListener("focusout", autofillOnBlur, true);
    doc.addEventListener("input", autofillOnInput, true);
    doc.addEventListener(
      "submit",
      (event) => {
        if (event.target && event.target.localName === "form") autofillReportForm(event.target);
      },
      true
    );
  }

  function autofillStart() {
    if (autofillWatching) return;
    autofillWatching = true;
    autofillWatch(document);
    for (const frame of document.querySelectorAll("iframe, frame")) {
      try {
        if (frame.contentDocument) autofillWatch(frame.contentDocument);
      } catch (_) {}
    }
  }

  function autofillSet(element, value) {
    if (element.localName === "select") {
      const wanted = String(value).trim().toLowerCase();
      const option = Array.from(element.options).find(
        (o) => o.value.trim().toLowerCase() === wanted || o.textContent.trim().toLowerCase() === wanted ||
          (wanted.length > 1 && o.textContent.trim().toLowerCase().startsWith(wanted))
      );
      if (!option) return;
      element.value = option.value;
      element.dispatchEvent(new Event("input", { bubbles: true }));
      element.dispatchEvent(new Event("change", { bubbles: true }));
      return;
    }
    agentSetNativeValue(element, value);
  }

  function autofillFill(request) {
    for (const each of request.values || []) {
      const element = loginElement(each.field_ref);
      if (element && typeof each.value === "string" && each.value !== "") autofillSet(element, each.value);
    }
    return { kind: "ok" };
  }

  function loginStart() {
    if (loginWatching) return;
    loginWatching = true;
    loginWatch(document);
    for (const frame of document.querySelectorAll("iframe, frame")) {
      try {
        if (frame.contentDocument) loginWatch(frame.contentDocument);
      } catch (_) {}
    }
    window.addEventListener(
      "pagehide",
      () => {
        stopTrackingDropdownField();
        if (autofillInputTimer !== null) {
          clearTimeout(autofillInputTimer);
          autofillInputTimer = null;
        }
        unfollowPage(loginLook);
        loginInputs = new Set();
        for (const [owner, group] of loginGroups()) {
          const passwordTyped = group.some((i) => (i.getAttribute("type") || "").toLowerCase() === "password" && i.value);
          if (passwordTyped) loginCapture(owner, group);
        }
      },
      true
    );
    // Single-page sites show their login forms late.
    loginInputs = new Set(document.getElementsByTagName("input"));
    followPage(loginLook);
  }

  function loginFill(request) {
    const fill = (element, value) => {
      if (!element || value === null || value === undefined) return;
      agentSetNativeValue(element, value);
    };
    const username = request.username_ref ? loginElement(request.username_ref) : null;
    let password = request.password_ref ? loginElement(request.password_ref) : null;
    if (!password && typeof request.password === "string") {
      const active = deepActiveElement();
      if (active && active.localName === "input" && loginIsPasswordField(active)) {
        password = active;
      }
    }
    if (username && typeof request.username === "string" && (request.overwrite || !username.value)) {
      fill(username, request.username);
    }
    if (password && typeof request.password === "string") fill(password, request.password);
    // A generated password goes in its confirmation field too.
    if (request.confirm && typeof request.password === "string") {
      let confirm = request.confirm_ref ? loginElement(request.confirm_ref) : null;
      if (!confirm && password) {
        const found = loginGroupOf(password);
        if (found) {
          const described = loginDescribe(found.group, found.owner);
          const roles = loginRoles(described, found.owner);
          if (roles.confirm && roles.confirm !== password) {
            confirm = roles.confirm;
          } else if (roles.fresh && roles.fresh !== password && !roles.fresh.value) {
            confirm = roles.fresh;
          } else {
            const idx = described.passwords.indexOf(password);
            if (idx >= 0) {
              confirm = described.passwords.slice(idx + 1).find((i) => !i.value) || null;
            }
          }
        }
      }
      if (confirm && confirm !== password && (request.overwrite || !confirm.value)) {
        fill(confirm, request.password);
      }
    }
    return { kind: "ok" };
  }

  function focusedBox() {
    let doc = document;
    let offsetX = 0;
    let offsetY = 0;
    let el = doc.activeElement;
    // Into same-origin frames, adding each frame's place in its parent.
    while (el && (el.tagName === "IFRAME" || el.tagName === "FRAME")) {
      let inner = null;
      try {
        inner = el.contentDocument;
      } catch (_) {
        inner = null;
      }
      if (!inner || !inner.activeElement) break;
      const frame = el.getBoundingClientRect();
      offsetX += frame.left + (el.clientLeft || 0);
      offsetY += frame.top + (el.clientTop || 0);
      doc = inner;
      el = inner.activeElement;
    }
    if (!el || el === doc.body || el === doc.documentElement) {
      return { kind: "element_box", x: 0, y: 0, width: 0, height: 0 };
    }
    const r = el.getBoundingClientRect();
    return { kind: "element_box", x: offsetX + r.left, y: offsetY + r.top, width: r.width, height: r.height };
  }

  function elementBoxOf(path, tag) {
    const none = { kind: "element_box", x: 0, y: 0, width: 0, height: 0 };
    let node = document;
    let offsetX = window.scrollX;
    let offsetY = window.scrollY;
    for (const step of path) {
      if (step === -1) {
        const frame = node.getBoundingClientRect();
        offsetX += frame.left + (node.clientLeft || 0);
        offsetY += frame.top + (node.clientTop || 0);
        try {
          node = node.contentDocument;
        } catch (_) {
          node = null;
        }
      } else if (step === -2) {
        node = shadowRootOf(node);
      } else {
        node = node.children[step];
      }
      if (!node) return none;
    }
    if (!node.getBoundingClientRect || String(node.tagName).toLowerCase() !== tag.toLowerCase()) return none;
    const box = node.getBoundingClientRect();
    const scale = window.devicePixelRatio || 1;
    return {
      kind: "element_box",
      x: (offsetX + box.left) * scale,
      y: (offsetY + box.top) * scale,
      width: box.width * scale,
      height: box.height * scale,
    };
  }

  function elementBoxAt(x, y) {
    let el = document.elementFromPoint(x, y);
    while (el && el !== document.body && el !== document.documentElement) {
      const r = el.getBoundingClientRect();
      if (r.width >= 40 && r.height >= 40) break;
      el = el.parentElement;
    }
    if (!el || el === document.body || el === document.documentElement) {
      return { kind: "element_box", x: 0, y: 0, width: 0, height: 0 };
    }
    const r = el.getBoundingClientRect();
    const left = Math.max(0, r.left);
    const top = Math.max(0, r.top);
    const right = Math.min(window.innerWidth, r.right);
    const bottom = Math.min(window.innerHeight, r.bottom);
    return { kind: "element_box", x: left, y: top, width: Math.max(0, right - left), height: Math.max(0, bottom - top) };
  }

  // ---------------------------------------------------------------------------------------------------------------
  // Reader View extraction via vendored unmodified Mozilla Readability.js (Apache-2.0)
  // ---------------------------------------------------------------------------------------------------------------

  const READER_CLASSES_TO_PRESERVE = [
    "caption",
    "emoji",
    "hidden",
    "invisible",
    "sr-only",
    "visually-hidden",
    "visuallyhidden",
    "wp-caption",
    "wp-caption-text",
    "wp-smiley",
  ];

  const READER_RTL_LANGS = new Set(["ar", "he", "iw", "fa", "ur", "yi", "ps", "sd", "ug", "dv"]);
  const READER_MAX_IMAGES = 16;
  const READER_MAX_IMAGE_BYTES = 1_500_000;
  const READER_MAX_TOTAL_IMAGE_BYTES = 6_000_000;

  function bytesToBase64(bytes) {
    let binary = "";
    const chunk = 8192;
    for (let i = 0; i < bytes.length; i += chunk) {
      binary += String.fromCharCode.apply(null, bytes.subarray(i, Math.min(i + chunk, bytes.length)));
    }
    return btoa(binary);
  }

  function readerInferDirection(articleDir, lang, textSample) {
    if (articleDir === "rtl" || articleDir === "ltr") return articleDir;
    const docDir = (document.dir || (document.documentElement && document.documentElement.dir) || "").toLowerCase();
    if (docDir === "rtl" || docDir === "ltr") return docDir;
    try {
      const comp = document.body ? getComputedStyle(document.body).direction : "";
      if (comp === "rtl") return "rtl";
    } catch (_) {}
    if (lang) {
      const primary = String(lang).toLowerCase().split(/[-_]/)[0];
      if (READER_RTL_LANGS.has(primary)) return "rtl";
    }
    if (textSample) {
      const rtlChars = (textSample.match(/[\u0590-\u08FF\uFB1D-\uFDFF\uFE70-\uFEFC]/g) || []).length;
      const latinChars = (textSample.match(/[A-Za-z]/g) || []).length;
      if (rtlChars > 20 && rtlChars > latinChars) return "rtl";
    }
    return "ltr";
  }

  function readerResolveUrl(raw) {
    if (!raw) return "";
    try {
      return new URL(raw, document.baseURI).href;
    } catch (_) {
      return String(raw);
    }
  }

  function readerConvertPlainTextClone(cloneDoc) {
    const preTag = cloneDoc.querySelector("pre");
    if (!preTag) return;
    const frag = cloneDoc.createDocumentFragment();
    const content = preTag.textContent || "";
    const paragraphs = content.split(/\r?\n\r?\n/);
    for (const para of paragraphs) {
      const pElem = cloneDoc.createElement("p");
      const lines = para.split(/\n/);
      for (let i = 0; i < lines.length; i++) {
        pElem.append(lines[i]);
        if (i + 1 < lines.length) {
          pElem.append(cloneDoc.createElement("br"));
        }
      }
      frag.append(pElem);
    }
    preTag.replaceWith(frag);
  }

  function readerCollectRuns(node, style, out) {
    if (!node) return;
    if (node.nodeType === Node.TEXT_NODE) {
      let text = String(node.nodeValue || "");
      if (!style.code) {
        text = text.replace(/\s+/g, " ");
      }
      if (!text) return;
      const prev = out.length > 0 ? out[out.length - 1] : null;
      if (
        prev &&
        prev.bold === style.bold &&
        prev.italic === style.italic &&
        prev.code === style.code &&
        prev.strike === style.strike &&
        prev.link === style.link
      ) {
        prev.text += text;
      } else {
        out.push({
          text,
          bold: style.bold,
          italic: style.italic,
          code: style.code,
          strike: style.strike,
          link: style.link,
        });
      }
      return;
    }
    if (node.nodeType !== Node.ELEMENT_NODE) return;
    const tag = node.tagName.toLowerCase();
    if (tag === "script" || tag === "style" || tag === "noscript" || tag === "template") return;
    if (tag === "br") {
      out.push({ text: "\n", bold: false, italic: false, code: false, strike: false, link: style.link });
      return;
    }
    const next = {
      bold: style.bold || tag === "strong" || tag === "b",
      italic: style.italic || tag === "em" || tag === "i" || tag === "cite",
      code: style.code || tag === "code" || tag === "kbd" || tag === "samp",
      strike: style.strike || tag === "del" || tag === "s" || tag === "strike",
      link: style.link,
    };
    if (tag === "a") {
      const href = node.getAttribute("href");
      if (href) {
        const abs = readerResolveUrl(href);
        if (/^(https?|mailto|file):/i.test(abs)) {
          next.link = abs;
        }
      }
    }
    for (let child = node.firstChild; child; child = child.nextSibling) {
      readerCollectRuns(child, next, out);
    }
  }

  function readerTrimRuns(runs) {
    if (!runs || !runs.length) return [];
    const cleaned = [];
    for (const r of runs) {
      if (r.text) cleaned.push(r);
    }
    while (cleaned.length && !cleaned[0].text.trim() && cleaned[0].text !== "\n") {
      cleaned.shift();
    }
    while (cleaned.length && !cleaned[cleaned.length - 1].text.trim() && cleaned[cleaned.length - 1].text !== "\n") {
      cleaned.pop();
    }
    if (cleaned.length) {
      cleaned[0] = Object.assign({}, cleaned[0], { text: cleaned[0].text.replace(/^\s+/, "") });
      const last = cleaned.length - 1;
      cleaned[last] = Object.assign({}, cleaned[last], { text: cleaned[last].text.replace(/\s+$/, "") });
    }
    return cleaned.filter((r) => r.text.length > 0);
  }

  function readerSanitizeHtmlRoot(root) {
    const forbidden = root.querySelectorAll("script, style, iframe, form, object, embed, link, meta, base, noscript");
    for (const el of forbidden) el.remove();
    for (const el of root.querySelectorAll("*")) {
      for (const attr of Array.from(el.attributes || [])) {
        const name = attr.name.toLowerCase();
        if (name.startsWith("on") || name === "srcdoc") {
          el.removeAttribute(attr.name);
        } else if (name === "href" || name === "src") {
          const val = String(attr.value || "").trim();
          if (/^\s*javascript:/i.test(val)) {
            el.removeAttribute(attr.name);
          } else if (val && !val.startsWith("data:") && !val.startsWith("#")) {
            el.setAttribute(attr.name, readerResolveUrl(val));
          }
        }
      }
    }
  }

  async function readerInlineImageBytes(src, liveImg, budget) {
    if (!src || budget.count >= READER_MAX_IMAGES || budget.total >= READER_MAX_TOTAL_IMAGE_BYTES) {
      return { data_base64: null, mime: null, width: liveImg ? liveImg.naturalWidth || 0 : 0, height: liveImg ? liveImg.naturalHeight || 0 : 0 };
    }
    let width = liveImg ? liveImg.naturalWidth || 0 : 0;
    let height = liveImg ? liveImg.naturalHeight || 0 : 0;

    if (src.startsWith("data:")) {
      const comma = src.indexOf(",");
      if (comma > 5) {
        const header = src.slice(5, comma);
        const body = src.slice(comma + 1);
        const isBase64 = /;base64/i.test(header);
        const mime = (header.split(";")[0] || "image/png").trim().toLowerCase();
        if (mime.startsWith("image/")) {
          let b64 = null;
          if (isBase64) {
            b64 = body.replace(/\s+/g, "");
          } else {
            try {
              const decoded = decodeURIComponent(body);
              const enc = new TextEncoder().encode(decoded);
              b64 = bytesToBase64(enc);
            } catch (_) {}
          }
          if (b64 && b64.length * 0.75 <= READER_MAX_IMAGE_BYTES && budget.total + b64.length * 0.75 <= READER_MAX_TOTAL_IMAGE_BYTES) {
            budget.count++;
            budget.total += Math.ceil(b64.length * 0.75);
            return { data_base64: b64, mime, width, height };
          }
        }
      }
      return { data_base64: null, mime: null, width, height };
    }

    // Prefer fetching bytes directly within the page's origin/cookies so PNG/JPEG/WebP/SVG bytes stay exact.
    try {
      const resp = await fetch(src, { credentials: "same-origin" });
      if (resp && resp.ok) {
        let mime = (resp.headers.get("content-type") || "").split(";")[0].trim().toLowerCase();
        if (!mime && /\.svg(\?|#|$)/i.test(src)) mime = "image/svg+xml";
        if (!mime && /\.png(\?|#|$)/i.test(src)) mime = "image/png";
        if (!mime && /\.jpe?g(\?|#|$)/i.test(src)) mime = "image/jpeg";
        if (!mime && /\.webp(\?|#|$)/i.test(src)) mime = "image/webp";
        if (!mime && /\.gif(\?|#|$)/i.test(src)) mime = "image/gif";
        if (mime.startsWith("image/")) {
          const buf = await resp.arrayBuffer();
          if (buf.byteLength > 0 && buf.byteLength <= READER_MAX_IMAGE_BYTES && budget.total + buf.byteLength <= READER_MAX_TOTAL_IMAGE_BYTES) {
            const b64 = bytesToBase64(new Uint8Array(buf));
            budget.count++;
            budget.total += buf.byteLength;
            return { data_base64: b64, mime, width, height };
          }
        }
      }
    } catch (_) {}

    // Fallback: export already-loaded live <img> via offscreen canvas.
    if (liveImg && liveImg.complete && liveImg.naturalWidth > 0 && liveImg.naturalHeight > 0) {
      try {
        const maxW = 1400;
        const scale = liveImg.naturalWidth > maxW ? maxW / liveImg.naturalWidth : 1;
        const cw = Math.max(1, Math.round(liveImg.naturalWidth * scale));
        const ch = Math.max(1, Math.round(liveImg.naturalHeight * scale));
        const canvas = document.createElement("canvas");
        canvas.width = cw;
        canvas.height = ch;
        const ctx = canvas.getContext("2d");
        if (ctx) {
          ctx.drawImage(liveImg, 0, 0, cw, ch);
          const dataUrl = canvas.toDataURL("image/png");
          const comma = dataUrl.indexOf(",");
          if (comma > 0) {
            const b64 = dataUrl.slice(comma + 1);
            const approx = Math.ceil(b64.length * 0.75);
            if (approx <= READER_MAX_IMAGE_BYTES && budget.total + approx <= READER_MAX_TOTAL_IMAGE_BYTES) {
              budget.count++;
              budget.total += approx;
              return { data_base64: b64, mime: "image/png", width: liveImg.naturalWidth, height: liveImg.naturalHeight };
            }
          }
        }
      } catch (_) {}
    }

    return { data_base64: null, mime: null, width, height };
  }

  async function extractReaderArticle(forSimplify) {
    const scrollX = Number(window.scrollX || document.documentElement.scrollLeft || 0);
    const scrollY = Number(window.scrollY || document.documentElement.scrollTop || 0);
    const href = String((window.location && window.location.href) || "");
    const proto = String((window.location && window.location.protocol) || "");
    if (!document.body || (proto !== "http:" && proto !== "https:" && proto !== "file:")) {
      return {
        kind: "reader_article_extracted",
        ok: false,
        for_simplify: !!forSimplify,
        error: "Reader view is not available on this page",
        url: href,
        scroll_x: scrollX,
        scroll_y: scrollY,
      };
    }
    if (typeof globalThis.__zendiaReadability !== "function") {
      return {
        kind: "reader_article_extracted",
        ok: false,
        for_simplify: !!forSimplify,
        error: "Failed to load article from page",
        url: href,
        scroll_x: scrollX,
        scroll_y: scrollY,
      };
    }

    // Index live loaded images before cloning so we know natural dimensions and can inline loaded pixels.
    const liveImages = new Map();
    for (const img of document.querySelectorAll("img")) {
      const cur = readerResolveUrl(img.currentSrc || img.getAttribute("src") || "");
      const raw = readerResolveUrl(img.getAttribute("src") || "");
      if (cur && !liveImages.has(cur)) liveImages.set(cur, img);
      if (raw && !liveImages.has(raw)) liveImages.set(raw, img);
    }

    const isPlainText = document.contentType === "text/plain";
    let article = null;
    try {
      const docClone = document.cloneNode(true);
      if (isPlainText) {
        readerConvertPlainTextClone(docClone);
      }
      const reader = new globalThis.__zendiaReadability(docClone, {
        classesToPreserve: READER_CLASSES_TO_PRESERVE,
      });
      article = reader.parse();
    } catch (_) {
      article = null;
    }

    if (!article || !article.content) {
      return {
        kind: "reader_article_extracted",
        ok: false,
        for_simplify: !!forSimplify,
        error: "Failed to load article from page",
        url: href,
        scroll_x: scrollX,
        scroll_y: scrollY,
      };
    }

    const parsedDoc = new DOMParser().parseFromString(article.content, "text/html");
    readerSanitizeHtmlRoot(parsedDoc.body);
    const sanitizedHtml = parsedDoc.body.innerHTML;

    const title = String(article.title || document.title || "").trim();
    const byline = article.byline ? String(article.byline).trim() || null : null;
    const siteName = article.siteName ? String(article.siteName).trim() || null : null;
    const excerpt = article.excerpt ? String(article.excerpt).trim() || null : null;
    const lang = article.lang || (document.documentElement && document.documentElement.lang) || null;
    const dir = readerInferDirection(article.dir, lang, article.textContent || title);

    const blocks = [];
    const imageJobs = [];
    const baseStyle = { bold: false, italic: false, code: false, strike: false, link: null };

    const pushImage = (imgEl, captionText) => {
      const src = readerResolveUrl(imgEl.getAttribute("src") || "");
      if (!src) return;
      const alt = String(imgEl.getAttribute("alt") || "").trim();
      const attrW = parseInt(imgEl.getAttribute("width") || "0", 10) || 0;
      const attrH = parseInt(imgEl.getAttribute("height") || "0", 10) || 0;
      const liveImg = liveImages.get(src) || null;
      const block = {
        kind: "image",
        src,
        alt,
        caption: captionText ? String(captionText).trim() || null : null,
        width: (liveImg && liveImg.naturalWidth) || attrW,
        height: (liveImg && liveImg.naturalHeight) || attrH,
        data_base64: null,
        mime: null,
      };
      blocks.push(block);
      imageJobs.push({ block, liveImg });
    };

    const walkBlocks = (container) => {
      for (let node = container.firstChild; node; node = node.nextSibling) {
        if (node.nodeType === Node.TEXT_NODE) {
          const t = String(node.nodeValue || "").replace(/\s+/g, " ").trim();
          if (t) {
            blocks.push({
              kind: "paragraph",
              runs: [{ text: t, bold: false, italic: false, code: false, strike: false, link: null }],
            });
          }
          continue;
        }
        if (node.nodeType !== Node.ELEMENT_NODE) continue;
        const tag = node.tagName.toLowerCase();

        if (/^h[1-6]$/.test(tag)) {
          const level = parseInt(tag[1], 10);
          const runs = readerTrimRuns((() => { const r = []; readerCollectRuns(node, baseStyle, r); return r; })());
          const plain = runs.map((r) => r.text).join("").trim();
          if (plain) {
            if (blocks.length === 0 && level === 1 && plain.toLowerCase() === title.toLowerCase()) {
              continue;
            }
            blocks.push({ kind: "heading", level, runs });
          }
          continue;
        }

        if (tag === "figure") {
          const img = node.querySelector("img");
          const cap = node.querySelector("figcaption");
          if (img) {
            pushImage(img, cap ? cap.textContent : null);
          } else {
            walkBlocks(node);
          }
          continue;
        }

        if (tag === "img") {
          pushImage(node, null);
          continue;
        }

        if (tag === "p") {
          const imgs = node.querySelectorAll("img");
          const textOnly = (node.textContent || "").trim();
          if (imgs.length > 0 && !textOnly) {
            for (const img of imgs) pushImage(img, null);
            continue;
          }
          const runs = readerTrimRuns((() => { const r = []; readerCollectRuns(node, baseStyle, r); return r; })());
          if (runs.length) {
            blocks.push({ kind: "paragraph", runs });
          }
          if (imgs.length > 0 && textOnly) {
            for (const img of imgs) pushImage(img, null);
          }
          continue;
        }

        if (tag === "blockquote") {
          const qParagraphs = [];
          const innerPs = node.querySelectorAll("p");
          if (innerPs.length) {
            for (const p of innerPs) {
              const r = [];
              readerCollectRuns(p, baseStyle, r);
              const trimmed = readerTrimRuns(r);
              if (trimmed.length) qParagraphs.push(trimmed);
            }
          } else {
            const r = [];
            readerCollectRuns(node, baseStyle, r);
            const trimmed = readerTrimRuns(r);
            if (trimmed.length) qParagraphs.push(trimmed);
          }
          if (qParagraphs.length) {
            blocks.push({ kind: "blockquote", paragraphs: qParagraphs });
          }
          continue;
        }

        if (tag === "ul" || tag === "ol") {
          const ordered = tag === "ol";
          const start = ordered ? Math.max(1, parseInt(node.getAttribute("start") || "1", 10) || 1) : 1;
          const items = [];
          for (const li of node.children) {
            if (li.tagName && li.tagName.toLowerCase() === "li") {
              const r = [];
              readerCollectRuns(li, baseStyle, r);
              const trimmed = readerTrimRuns(r);
              if (trimmed.length) items.push(trimmed);
            }
          }
          if (items.length) {
            blocks.push({ kind: "list", ordered, start, items });
          }
          continue;
        }

        if (tag === "pre") {
          const codeEl = node.querySelector("code");
          const codeText = String((codeEl || node).textContent || "").replace(/\r\n/g, "\n");
          let language = null;
          if (codeEl && codeEl.className) {
            const m = String(codeEl.className).match(/language-([a-z0-9_+-]+)/i);
            if (m) language = m[1];
          }
          if (codeText.trim()) {
            blocks.push({ kind: "code_block", code: codeText.replace(/^\n+|\n+$/g, ""), language });
          }
          continue;
        }

        if (tag === "hr") {
          blocks.push({ kind: "horizontal_rule" });
          continue;
        }

        if (tag === "table") {
          const headers = [];
          const rows = [];
          const trList = node.querySelectorAll("tr");
          for (let i = 0; i < trList.length; i++) {
            const tr = trList[i];
            const ths = tr.querySelectorAll("th");
            const tds = tr.querySelectorAll("td");
            if (i === 0 && ths.length > 0 && tds.length === 0) {
              for (const th of ths) headers.push((th.textContent || "").replace(/\s+/g, " ").trim());
            } else {
              const cells = tr.querySelectorAll("th, td");
              const row = [];
              for (const cell of cells) row.push((cell.textContent || "").replace(/\s+/g, " ").trim());
              if (row.some((c) => c.length > 0)) rows.push(row);
            }
          }
          if (headers.length || rows.length) {
            blocks.push({ kind: "table", headers, rows });
          }
          continue;
        }

        // Container elements (`div`, `section`, `article`, `main`, `dl`, etc.)
        const hasBlockChild = !!node.querySelector("p, div, section, article, h1, h2, h3, h4, h5, h6, ul, ol, blockquote, pre, figure, table, hr");
        if (hasBlockChild) {
          walkBlocks(node);
        } else {
          const imgs = node.querySelectorAll("img");
          const r = [];
          readerCollectRuns(node, baseStyle, r);
          const trimmed = readerTrimRuns(r);
          if (trimmed.length) {
            blocks.push({ kind: "paragraph", runs: trimmed });
          }
          for (const img of imgs) pushImage(img, null);
        }
      }
    };

    walkBlocks(parsedDoc.body);

    const budget = { count: 0, total: 0 };
    for (const job of imageJobs) {
      const inlined = await readerInlineImageBytes(job.block.src, job.liveImg, budget);
      job.block.data_base64 = inlined.data_base64;
      job.block.mime = inlined.mime;
      if (inlined.width > 0) job.block.width = inlined.width;
      if (inlined.height > 0) job.block.height = inlined.height;
    }

    return {
      kind: "reader_article_extracted",
      ok: true,
      for_simplify: !!forSimplify,
      error: null,
      url: href,
      title,
      byline,
      site_name: siteName,
      excerpt,
      dir,
      lang,
      length: Number(article.length || (article.textContent || "").length || 0),
      content_html: sanitizedHtml,
      blocks,
      scroll_x: scrollX,
      scroll_y: scrollY,
      text_plain_doc: isPlainText,
    };
  }

  function readerRestoreScroll(x, y) {
    const sx = Number(x) || 0;
    const sy = Number(y) || 0;
    try {
      window.scrollTo({ left: sx, top: sy, behavior: "auto" });
    } catch (_) {
      window.scrollTo(sx, sy);
    }
    return { kind: "ok" };
  }

  // ---------------------------------------------------------------------------------------------------------------
  // Web Chat Speech-to-Text Dictation (ported 1:1 from ZendiaDictationChild.sys.mjs)
  // ---------------------------------------------------------------------------------------------------------------

  const DICTATION_MAX_TEXT = 20000;
  const DICTATION_REPORT_DELAY_MS = 60;
  const DICTATION_REPORT_EVERY_MS = 500;

  // What dictation is called, in the languages the sites speak most, and the names of the microphone icon.
  const DICTATION_MIC_WORDS =
    /dictat|dikte|diktier|dicter|dictar|dettat|\bmic\b|microphone|micr[oó]fono|microfone|mikrofon|микрофон|マイク|麦克风|麥克風|마이크|voice input|voice typing/i;
  // The site's other voice buttons: a spoken conversation is not dictation.
  const DICTATION_NOT_MIC_WORDS =
    /mode|start voice|\blive\b|speech-button|send|kirim|submit|cancel|stop|batal|berhenti/i;
  // A button that would send the message to the site.
  const DICTATION_SEND_WORDS =
    /\bsend\b|kirim|enviar|envoyer|senden|invia|verzend|отправ|送信|发送|傳送|전송/i;

  const DICTATION_SITES = {
    gemini: {
      loginHosts: ["accounts.google.com"],
      composer: [
        "rich-textarea .ql-editor[contenteditable='true']",
        ".ql-editor[contenteditable='true']",
        "rich-textarea [contenteditable='true']",
        "[role='textbox'][contenteditable='true']",
      ],
      // Where what was said is read from: the box, even while the site makes it read-only or hides it to listen.
      text: [
        "rich-textarea .ql-editor",
        ".ql-editor",
        "rich-textarea [contenteditable]",
        "[role='textbox'][contenteditable]",
      ],
      mic: [
        "speech-dictation-mic-button button",
        "button.speech_dictation_mic_button",
        "button[data-test-id*='mic' i]",
        "[data-test-id*='speech' i] button",
        "button:has(mat-icon[fonticon='mic'])",
        "button:has(mat-icon[data-mat-icon-name='mic'])",
      ],
      // Its microphone button stops what it starts.
      submit: [
        "speech-dictation-mic-button button",
        "button.speech_dictation_mic_button",
      ],
      cancel: [],
      signIn: [
        "a[href*='ServiceLogin']",
        "a[href*='accounts.google.com/signin']",
        "a[href*='accounts.google.com/v3/signin']",
      ],
      signedIn: [
        "a[href*='SignOutOptions']",
        "a[href*='accounts.google.com/SignOut']",
      ],
      loginDialog: [],
    },
    chatgpt: {
      loginHosts: ["auth.openai.com", "auth0.openai.com"],
      composer: [
        "#prompt-textarea[contenteditable='true']",
        "form[data-chatgpt-composer] .ProseMirror[contenteditable='true']",
        ".ProseMirror[contenteditable='true']",
        "textarea#prompt-textarea",
        "textarea#mobile-composer-prompt",
        "textarea[name='prompt']",
      ],
      text: [
        "#prompt-textarea",
        "form[data-chatgpt-composer] .ProseMirror",
        ".ProseMirror",
        "textarea#mobile-composer-prompt",
        "textarea[name='prompt']",
      ],
      mic: [
        "button[aria-label='Start dictation']",
        "button[aria-label='Dictate button']",
        "button[aria-label='Dictate']",
        "button[data-testid*='dictat' i]",
      ],
      submit: [
        "button[aria-label='Submit dictation']",
        "button[data-testid*='submit-dictation' i]",
      ],
      cancel: [
        "button[aria-label='Cancel dictation']",
        "button[aria-label='Stop dictation']",
        "button[data-testid*='cancel-dictation' i]",
      ],
      signIn: [
        "[data-testid='login-button']",
        "[data-testid='mobile-login-button']",
        "a[href*='auth.openai.com']",
      ],
      signedIn: [
        "[data-testid='accounts-profile-button']",
        "[data-testid='profile-button']",
      ],
      loginDialog: [
        "[role='dialog'] [data-testid='login-button']",
        "[role='dialog'] a[href*='auth']",
        "[data-testid='modal-no-auth-login']",
        "dialog[open] input#mobile-auth-email",
        "dialog[open] [id^='mobile-auth-']",
        "dialog[open] [data-mobile-auth-chatgpt-login]",
      ],
    },
  };

  let dictationSite = null;
  let dictationComposer = null;
  let dictationBefore = new Set();
  let dictationMicAt = null;
  let dictationBaseline = "";
  let dictationLast = null;
  let dictationObserver = null;
  let dictationInterval = null;
  let dictationReportTimer = null;
  // The last press of the microphone button: whether its click reached the button, and what the button was then.
  let dictationPress = null;
  let dictationStopPress = null;

  function dictationIsShown(element) {
    if (!element || !element.isConnected || element.disabled) {
      return false;
    }
    const rect = element.getBoundingClientRect();
    return rect.width > 0 && rect.height > 0;
  }

  function dictationQueryAll(root, selector) {
    if (!root) return [];
    let list = [];
    try {
      list = [...root.querySelectorAll(selector)];
    } catch (_) {
      list = [];
    }
    if (list.length > 0) return list;
    // Edge-case fallback: also inspect shadow roots under root when light DOM has no match.
    const found = [];
    for (const el of deepElements(root)) {
      const shadow = shadowRootOf(el);
      if (!shadow) continue;
      try {
        for (const match of shadow.querySelectorAll(selector)) {
          found.push(match);
        }
      } catch (_) {}
    }
    return found;
  }

  function dictationFindAny(root, selectors) {
    let hiddenOne = null;
    for (const selector of selectors) {
      for (const element of dictationQueryAll(root, selector)) {
        if (dictationIsShown(element)) {
          return element;
        }
        if (!hiddenOne) hiddenOne = element;
      }
    }
    return hiddenOne;
  }

  function dictationFindShown(root, selectors) {
    for (const selector of selectors) {
      for (const element of dictationQueryAll(root, selector)) {
        if (dictationIsShown(element)) {
          return element;
        }
      }
    }
    return null;
  }

  function dictationDescribe(element) {
    if (!element) return null;
    const rect = element.getBoundingClientRect();
    const attributes = ["id", "aria-label", "title", "data-testid", "data-test-id"]
      .map(name => [name, element.getAttribute(name)])
      .filter(([, value]) => value)
      .map(([name, value]) => `${name}="${String(value).slice(0, 60)}"`);
    const rawClass =
      element.className && typeof element.className === "object" && "baseVal" in element.className
        ? element.className.baseVal
        : element.className;
    const className = String(rawClass || "").trim().slice(0, 80);
    if (className) {
      attributes.push(`class="${className}"`);
    }
    const icon = element.querySelector ? element.querySelector("mat-icon") : null;
    if (icon) {
      attributes.push(`icon="${icon.getAttribute("fonticon") || (icon.textContent || "").trim()}"`);
    }
    const parent = element.parentElement ? element.parentElement.localName : "none";
    return `<${element.localName} ${attributes.join(" ")}> in <${parent}> at ${Math.round(rect.left)},${Math.round(rect.top)} ${Math.round(rect.width)}x${Math.round(rect.height)}`;
  }

  function dictationLabelOf(element) {
    const rawClass =
      element.className && typeof element.className === "object" && "baseVal" in element.className
        ? element.className.baseVal
        : element.className;
    const parts = [
      element.getAttribute("aria-label"),
      element.getAttribute("title"),
      element.getAttribute("data-testid"),
      element.getAttribute("data-test-id"),
      element.getAttribute("mattooltip"),
      rawClass,
    ];
    for (const icon of element.querySelectorAll("mat-icon")) {
      parts.push(
        icon.getAttribute("fonticon"),
        icon.getAttribute("data-mat-icon-name"),
        icon.textContent
      );
    }
    return parts.filter(part => typeof part === "string" && part).join(" ");
  }

  function dictationIsSendLike(element) {
    const testId = element.getAttribute("data-testid") || "";
    return (
      element.id === "composer-submit-button" ||
      /send-button/i.test(testId) ||
      /send-button/i.test(element.getAttribute("data-test-id") || "") ||
      element.classList.contains("send-button") ||
      DICTATION_SEND_WORDS.test(element.getAttribute("aria-label") || "") ||
      DICTATION_SEND_WORDS.test(element.getAttribute("title") || "")
    );
  }

  function dictationButtonsIn(root) {
    return dictationQueryAll(root, "button, [role='button']").filter(dictationIsShown);
  }

  function dictationWithoutControls(text) {
    let out = "";
    for (const char of text) {
      const code = char.charCodeAt(0);
      if (code === 9 || code === 10 || (code >= 32 && code !== 127)) {
        out += char;
      }
    }
    return out;
  }

  function dictationTextOf(element) {
    let raw = element.localName === "textarea" ? element.value : element.innerText;
    // Fallback to textContent if layout has not flushed for newly inserted nodes yet.
    if (element.localName !== "textarea" && !String(raw || "").trim()) {
      raw = element.textContent;
    }
    return dictationWithoutControls(String(raw || "").replace(/\u00a0/g, " "))
      .replace(/[ \t]+\n/g, "\n")
      .trim();
  }

  function dictationOnLoginHost(site) {
    const host = (window.location && window.location.hostname) || "";
    return site.loginHosts.some(login => host === login || host.endsWith("." + login));
  }

  function dictationBox(site) {
    return (
      dictationFindShown(document, site.composer) ||
      dictationFindAny(document, site.text) ||
      (dictationComposer && dictationComposer.isConnected ? dictationComposer : null)
    );
  }

  function dictationScopeOf(composer) {
    const form = composer.closest("form");
    if (form) return form;
    let node = composer.parentElement;
    for (let depth = 0; node && depth < 8; depth++) {
      if (dictationButtonsIn(node).length >= 2) {
        return node;
      }
      node = node.parentElement;
    }
    return document.body || document.documentElement;
  }

  function dictationButtonsNear(site) {
    const box = dictationBox(site);
    const scope = box ? dictationScopeOf(box) : document.body;
    return scope ? dictationButtonsIn(scope).map(dictationDescribe) : [];
  }

  function dictationFindMic(site, composer) {
    const scope = dictationScopeOf(composer);
    for (const root of [scope, document]) {
      const known = dictationFindShown(root, site.mic);
      if (known && !dictationIsSendLike(known)) {
        return known;
      }
    }
    return (
      dictationButtonsIn(scope).find(button => {
        const label = dictationLabelOf(button);
        return (
          DICTATION_MIC_WORDS.test(label) &&
          !DICTATION_NOT_MIC_WORDS.test(label) &&
          !dictationIsSendLike(button)
        );
      }) || null
    );
  }

  function dictationSubmitButton(site) {
    const known = dictationFindShown(document, site.submit);
    if (known) return known;
    const composer = dictationBox(site);
    if (composer) {
      // One the press showed, the last in reading order: a check mark after the recording's waveform.
      const shown = dictationButtonsIn(dictationScopeOf(composer)).filter(
        button =>
          !dictationBefore.has(button) &&
          !dictationIsSendLike(button) &&
          !site.cancel.some(selector => {
            try {
              return button.matches(selector);
            } catch (_) {
              return false;
            }
          })
      );
      const last = shown.length ? shown[shown.length - 1] : null;
      if (last) return last;
    }
    // The microphone button itself, turned into its stop button.
    if (dictationMicAt) {
      const hit = document.elementFromPoint(dictationMicAt.x, dictationMicAt.y);
      const button = hit && hit.closest ? hit.closest("button, [role='button']") : null;
      if (button && dictationIsShown(button) && !dictationIsSendLike(button)) {
        return button;
      }
    }
    return null;
  }

  // What tells a microphone button that listens from one that waits. Not its classes: those change with every hover.
  function dictationMicState(button) {
    const icons = [...button.querySelectorAll("mat-icon")].map(
      icon => icon.getAttribute("fonticon") || (icon.textContent || "").trim()
    );
    return [button.getAttribute("aria-label"), button.getAttribute("aria-pressed"), button.disabled, ...icons].join("|");
  }

  // Watches whether a press reaches the button. A click that comes from the browser takes its way through the page's
  // event loop, and the page may move or replace the button meanwhile.
  function dictationExpectClick(button) {
    const press = { hit: false, state: dictationMicState(button), listener: null };
    press.listener = event => {
      const path = event.composedPath ? event.composedPath() : [event.target];
      if (path.includes(button)) press.hit = true;
    };
    window.addEventListener("click", press.listener, true);
    return press;
  }

  function dictationForgetClicks() {
    for (const press of [dictationPress, dictationStopPress]) {
      if (press) window.removeEventListener("click", press.listener, true);
    }
    dictationPress = null;
    dictationStopPress = null;
  }

  // Whether the site did anything with the press: another microphone button, or buttons that were not there.
  function dictationSiteReacted(site) {
    if (!dictationPress) return false;
    const composer = dictationBox(site);
    const mic = composer && dictationFindMic(site, composer);
    if (!mic || dictationMicState(mic) !== dictationPress.state) return true;
    return dictationButtonsIn(dictationScopeOf(composer)).some(button => !dictationBefore.has(button) && button !== mic);
  }

  // Whether the microphone button is back to what it was before the press: the site is done, or never began.
  function dictationSiteIsAtRest(site) {
    if (!dictationPress) return false;
    const composer = dictationBox(site);
    const mic = composer && dictationFindMic(site, composer);
    return !!mic && dictationMicState(mic) === dictationPress.state;
  }

  // The microphone that the browser opens for the page as soon as the user begins to speak (PageClient.cpp has the
  // commands): the site gets what was said since then when it asks for the microphone itself.
  function dictationMicrophone(command, value) {
    if (typeof globalThis.__zendiaMicrophone !== "function") return null;
    try {
      const answer = globalThis.__zendiaMicrophone(command, value);
      return command === "take" ? { sound: answer } : JSON.parse(answer);
    } catch (_) {
      return null;
    }
  }

  // Press like a user would via real Hub mouse events when uncovered; plain element.click() when something lies over it.
  function dictationPreparePress(element, byScript = false) {
    const rect = element.getBoundingClientRect();
    const x = rect.left + rect.width / 2;
    const y = rect.top + rect.height / 2;
    const hit = document.elementFromPoint(x, y);
    if (byScript) {
      element.click();
      return { how: "click", click_x: null, click_y: null };
    }
    if (hit && (hit === element || element.contains(hit))) {
      return { how: "mouse", click_x: x, click_y: y };
    }
    element.click();
    return { how: `click (covered by ${dictationDescribe(hit)})`, click_x: null, click_y: null };
  }

  // Empty the site's box without focusing it so keys stay in the agent panel.
  function dictationClear(site) {
    const composer = dictationBox(site);
    if (!composer || !dictationTextOf(composer)) {
      return;
    }
    try {
      if (composer.localName === "textarea") {
        const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")?.set;
        if (setter) {
          setter.call(composer, "");
        } else {
          composer.value = "";
        }
      } else {
        const paragraph = document.createElement("p");
        paragraph.append(document.createElement("br"));
        composer.replaceChildren(paragraph);
      }
      composer.dispatchEvent(
        new InputEvent("input", {
          bubbles: true,
          inputType: "deleteContent",
        })
      );
    } catch (_) {}
  }

  function dictationReport() {
    dictationReportTimer = null;
    const site = dictationSite;
    if (!site) return;
    const composer = dictationBox(site);
    let text = composer ? dictationTextOf(composer) : "";
    if (dictationBaseline && text.startsWith(dictationBaseline)) {
      text = text.slice(dictationBaseline.length).trim();
    }
    text = text.slice(0, DICTATION_MAX_TEXT);
    if (text !== dictationLast) {
      dictationLast = text;
      postEvent({ kind: "dictation_text", text });
    }
  }

  function dictationWatch() {
    dictationUnwatch();
    const schedule = () => {
      if (dictationReportTimer === null) {
        dictationReportTimer = setTimeout(() => dictationReport(), DICTATION_REPORT_DELAY_MS);
      }
    };
    if (document.documentElement) {
      dictationObserver = new MutationObserver(schedule);
      dictationObserver.observe(document.documentElement, {
        subtree: true,
        childList: true,
        characterData: true,
      });
    }
    // The site may swap its box for another one the observer misses.
    dictationInterval = setInterval(() => dictationReport(), DICTATION_REPORT_EVERY_MS);
  }

  function dictationUnwatch() {
    if (dictationObserver) {
      try {
        dictationObserver.disconnect();
      } catch (_) {}
      dictationObserver = null;
    }
    if (dictationInterval !== null) {
      clearInterval(dictationInterval);
      dictationInterval = null;
    }
    if (dictationReportTimer !== null) {
      clearTimeout(dictationReportTimer);
      dictationReportTimer = null;
    }
  }

  function dictationProbe(siteId) {
    const site = DICTATION_SITES[siteId];
    if (!site || !document) {
      return { state: "loading" };
    }
    const url = (window.location && window.location.href) || "";
    // The engine's own page for one that could not be loaded.
    if (document.querySelector("body > main > svg.network-icon + svg.certificate-icon + h1")) {
      return { state: "failed", url };
    }
    if (dictationOnLoginHost(site)) {
      return { state: "login", url };
    }
    const signedOut =
      !!dictationFindShown(document, site.signIn) && !dictationFindShown(document, site.signedIn);
    const composer = dictationFindShown(document, site.composer);
    const mic = composer && dictationFindMic(site, composer);
    const found = {
      url,
      signedOut,
      loaded: document.readyState === "complete",
      microphone: dictationMicrophone("state"),
      composer: dictationDescribe(composer),
      mic: dictationDescribe(mic),
    };
    if (mic) {
      return { state: "ready", ...found };
    }
    if (signedOut && document.readyState === "complete") {
      return { state: "login", ...found };
    }
    return { state: "loading", ...found };
  }

  function dictationStart(siteId, byScript) {
    const site = DICTATION_SITES[siteId];
    if (!site || !document) {
      return { ok: false };
    }
    const composer = dictationFindShown(document, site.composer);
    const mic = composer && dictationFindMic(site, composer);
    if (!mic) {
      return { ok: false };
    }
    dictationSite = site;
    dictationComposer = composer;
    dictationClear(site);
    // A draft the site would not let go of is not part of what is said.
    dictationBaseline = dictationTextOf(composer);
    dictationBefore = new Set(dictationButtonsIn(dictationScopeOf(composer)));
    const rect = mic.getBoundingClientRect();
    dictationMicAt = {
      x: rect.left + rect.width / 2,
      y: rect.top + rect.height / 2,
    };
    dictationLast = null;
    const pressed = dictationDescribe(mic);
    dictationForgetClicks();
    dictationPress = dictationExpectClick(mic);
    const press = dictationPreparePress(mic, byScript);
    dictationWatch();
    return {
      ok: true,
      pressed,
      how: press.how,
      click_x: press.click_x,
      click_y: press.click_y,
      buttons: dictationButtonsNear(site),
    };
  }

  function dictationCheckLogin(siteId) {
    const site = DICTATION_SITES[siteId];
    if (!site || !document) {
      return { login: false, microphone: dictationMicrophone("state") };
    }
    let login = dictationOnLoginHost(site) || !!dictationFindShown(document, site.loginDialog);
    if (!login && siteId === "chatgpt") {
      // Narrow/mobile ChatGPT opens a native `<dialog open>` prompting the user to log in.
      for (const dlg of dictationQueryAll(document, "dialog[open], [role='dialog']")) {
        if (!dictationIsShown(dlg)) continue;
        const buttons = dictationButtonsIn(dlg);
        if (buttons.some(b => /\b(?:log ?in|sign ?in)\b/i.test((b.innerText || "").trim()))) {
          login = true;
          break;
        }
      }
    }
    if (login) {
      dictationUnwatch();
    }
    return {
      login,
      hit: !!dictationPress && dictationPress.hit,
      reacted: dictationSiteReacted(site),
      stop_hit: !!dictationStopPress && dictationStopPress.hit,
      at_rest: dictationSiteIsAtRest(site),
      microphone: dictationMicrophone("state"),
    };
  }

  function dictationStop(siteId) {
    const site = DICTATION_SITES[siteId];
    if (!site || !document) {
      return { pressed: false };
    }
    const buttons = dictationButtonsNear(site);
    const button = dictationSubmitButton(site);
    if (!button) {
      return { pressed: false, buttons };
    }
    const described = dictationDescribe(button);
    if (dictationStopPress) window.removeEventListener("click", dictationStopPress.listener, true);
    dictationStopPress = dictationExpectClick(button);
    const press = dictationPreparePress(button);
    return {
      pressed: true,
      button: described,
      how: press.how,
      click_x: press.click_x,
      click_y: press.click_y,
      buttons,
    };
  }

  function dictationCancel(siteId, live) {
    const site = DICTATION_SITES[siteId];
    if (!site || !document) {
      return {};
    }
    let press = null;
    const button = dictationFindShown(document, site.cancel);
    if (button && !dictationIsSendLike(button)) {
      press = dictationPreparePress(button);
    } else if (live && !site.cancel.length) {
      // A site whose microphone button is its only control: pressed while it does not listen, it would start.
      const stop = dictationSubmitButton(site);
      if (stop) {
        press = dictationPreparePress(stop);
      }
    }
    dictationForgetClicks();
    dictationUnwatch();
    dictationClear(site);
    return {
      click_x: press ? press.click_x : null,
      click_y: press ? press.click_y : null,
    };
  }

  function dictationFinish(siteId) {
    const site = DICTATION_SITES[siteId];
    dictationForgetClicks();
    let finalText = "";
    if (site && document) {
      // Flush any trailing word in the debounce window and also return it synchronously to avoid IPC ordering races.
      dictationReport();
      finalText = typeof dictationLast === "string" ? dictationLast : "";
      dictationUnwatch();
      dictationClear(site);
    } else {
      dictationUnwatch();
    }
    return { text: finalText };
  }

  function dictationRevoke() {
    let stopped = false;
    dictationMicrophone("let_go");
    if (typeof globalThis.__zendiaStopMicrophone === "function") {
      try {
        stopped = !!globalThis.__zendiaStopMicrophone();
      } catch (_) {}
    }
    return { stopped };
  }

  // ---------------------------------------------------------------------------------------------------------------
  // The download button over videos: which media element the pointer is over, as fractions of the viewport. The
  // browser draws the button; this only reports. Any site: the browser asks yt-dlp about the page, or takes the file
  // the element plays.

  const MEDIA_MIN_WIDTH = 200;
  const MEDIA_MIN_HEIGHT = 110;
  let mediaHovered = null;
  let mediaLastRect = "";
  let mediaLeaveTimer = 0;
  let mediaFrame = 0;
  let mediaPointer = null;

  function mediaEligible(found) {
    const el = found.el;
    if (!el || (el.localName !== "video" && el.localName !== "audio")) return false;
    const r = found.rect;
    // A hidden player is judged by the box it plays in (checked when it was found).
    if (found.hidden) return true;
    if (el.localName === "audio") return el.controls && r.width >= 120 && r.height > 0;
    if (r.width < MEDIA_MIN_WIDTH || r.height < MEDIA_MIN_HEIGHT) return false;
    // Backgrounds and animated pictures: muted loops without controls.
    if (el.muted && el.loop && !el.controls) return false;
    return true;
  }

  function mediaIsHidden(el, own) {
    if (own.width < 4 || own.height < 4) return true;
    const style = getComputedStyle(el);
    return style.visibility === "hidden" || style.display === "none" || Number(style.opacity) === 0;
  }

  // The box a media element is seen in: its own; or (when its own does not hold the pointer: a cued player, a
  // picture drawn by an overlay, a layout that moves the element) the nearest ancestor of about its size that does;
  // or, for a player that hides its picture while it plays sound (a music player showing album art instead), the
  // visible player box around it.
  function mediaBox(el, x, y) {
    const own = el.getBoundingClientRect();
    const holds = r => x >= r.left && x <= r.right && y >= r.top && y <= r.bottom;
    if (mediaIsHidden(el, own)) {
      // Only what the page plays (or has played): a hidden element that never played is not the page's sound.
      const playing = !el.paused || el.currentTime > 0;
      if (!playing || !(el.currentSrc || el.getAttribute("src"))) return null;
      const viewport = (window.innerWidth || 1) * (window.innerHeight || 1);
      let node = el.parentElement;
      for (let depth = 0; node && depth < 12; depth++, node = node.parentElement) {
        const r = node.getBoundingClientRect();
        if (r.width < MEDIA_MIN_WIDTH || r.height < MEDIA_MIN_HEIGHT) continue;
        if (r.width * r.height > viewport * 0.8) break;
        return holds(r) ? { rect: r, hidden: true } : null;
      }
      return null;
    }
    // An element box mostly outside its own parent is displaced (a cued player's <video>): not where it is seen.
    const parent = el.parentElement ? el.parentElement.getBoundingClientRect() : null;
    const overlap = parent ? Math.max(0, Math.min(own.bottom, parent.bottom) - Math.max(own.top, parent.top)) : own.height;
    const displaced = parent && parent.height > 0 && own.height > 0 && overlap < own.height * 0.5;
    if (!displaced && holds(own)) return { rect: own, hidden: false };
    let node = el.parentElement;
    for (let depth = 0; node && depth < 6; depth++, node = node.parentElement) {
      const r = node.getBoundingClientRect();
      if (!holds(r)) continue;
      const wide = own.width > 0 ? r.width / own.width : 0;
      const tall = own.height > 0 ? r.height / own.height : 0;
      if (wide > 0.7 && wide < 1.6 && tall > 0.7 && tall < 1.6) return { rect: r, hidden: false };
      break;
    }
    return null;
  }

  // Live lists: the engine keeps them up to date, and a page without media pays nothing for them.
  const lightMediaLists = [document.getElementsByTagName("video"), document.getElementsByTagName("audio")];
  let allMediaCache = null;
  let allMediaCacheSet = null;
  let allMediaCacheAt = 0;
  let allMediaCachePageSize = 0;
  const mediaItemUrlCache = new WeakMap();
  const ALL_MEDIA_CACHE_TTL_MS = 2000;
  // Short, because feeds reuse the elements of posts that scrolled away.
  const MEDIA_ITEM_URL_TTL_MS = 300;

  function invalidateMediaCaches() {
    allMediaCache = null;
    allMediaCacheSet = null;
    allMediaCacheAt = 0;
  }

  function mediaUnder(x, y) {
    // By geometry, not hit testing: players lay their controls over the picture, and many make the <video> itself
    // ignore the pointer (pointer-events: none), which hides it from elementsFromPoint.
    let best = null;
    let bestArea = Infinity;
    for (let li = 0; li < lightMediaLists.length; li++) {
      const list = lightMediaLists[li];
      for (let i = 0; i < list.length; i++) {
        const el = list[i];
        if (!el.isConnected) continue;
        const box = mediaBox(el, x, y);
        if (!box) continue;
        const found = { el, rect: box.rect, hidden: box.hidden };
        if (!mediaEligible(found)) continue;
        // A visible picture wins over a hidden player's box; then the smallest box.
        const area = box.rect.width * box.rect.height * (box.hidden ? 4 : 1);
        if (area > 0 && area < bestArea) {
          best = found;
          bestArea = area;
        }
      }
    }
    return best;
  }

  // Whether the page looks dark: what it declares, else the colour behind its content.
  function pageIsDark() {
    try {
      const declared = (document.querySelector('meta[name="color-scheme"]') || {}).content || getComputedStyle(document.documentElement).colorScheme || "";
      if (/^\s*dark\b/.test(declared)) return true;
      for (const el of [document.body, document.documentElement]) {
        if (!el) continue;
        const m = /rgba?\(([\d.]+),\s*([\d.]+),\s*([\d.]+)(?:,\s*([\d.]+))?/.exec(getComputedStyle(el).backgroundColor);
        if (m && (m[4] === undefined || Number(m[4]) > 0.5)) {
          return 0.2126 * m[1] + 0.7152 * m[2] + 0.0722 * m[3] < 128;
        }
      }
    } catch (_) {}
    return null;
  }

  function mediaSource(el) {
    const src = String(el.currentSrc || el.getAttribute("src") || "");
    // A stream played through Media Source Extensions shows only a blob: address; the page's address is the way in.
    return /^https?:/i.test(src) ? src.split("#")[0] : "";
  }

  function mediaParentOf(node) {
    if (!node) return null;
    if (node.parentElement) return node.parentElement;
    try {
      const root = node.getRootNode && node.getRootNode();
      if (root && root.host && root.host !== node) return root.host;
    } catch (_) {}
    return null;
  }

  function mediaNormalizeItemUrl(raw) {
    if (!raw) return "";
    const first = raw.charCodeAt(0);
    // Fast-skip `#...`, `javascript:`, `mailto:`, `data:`, `blob:` before invoking the URL parser.
    if (first === 35 || /^(?:javascript|mailto|data|blob|tel):/i.test(raw)) return "";
    let u;
    try {
      u = new URL(raw, document.baseURI);
    } catch (_) {
      return "";
    }
    if (u.protocol !== "http:" && u.protocol !== "https:") return "";
    u.hash = "";
    // On X/Twitter, skip engagement/analytics subpaths and normalize `/photo/N` to the post permalink.
    if (/(^|\.)(x|twitter)\.com$/i.test(u.hostname)) {
      const m = /^(\/[^/]+\/status\/\d+)(?:\/(video\/\d+|photo\/\d+|analytics|quotes|likes|retweets|history|hidden))?\/?$/i.exec(u.pathname);
      if (m) {
        if (m[2] && !/^video\/\d+$/i.test(m[2])) {
          if (/^(analytics|quotes|likes|retweets|history|hidden)$/i.test(m[2])) return "";
          u.pathname = m[1];
        }
        u.search = "";
        return u.href;
      }
    }
    return u.href;
  }

  const MEDIA_PERMALINK_RE = /\/(?:status|statuses)\/\d+(?:\/video\/\d+)?(?:\/|$)|\/watch\?(?:.*&)?v=|\/shorts\/[^/?#]+|\/reels?\/[^/?#]+|\/p\/[^/?#]+|\/videos?\/[^/?#]+|\/post\/[^/?#]+|\/comments\/[^/?#]+|\/clip\/[^/?#]+/i;
  const MEDIA_ITEM_CONTAINER_SELECTOR = [
    "article",
    '[role="article"]',
    "shreddit-post",
    '[data-testid="tweet"]',
    '[data-testid^="feedItem"]',
    '[data-testid^="postThreadItem"]',
    "ytd-rich-item-renderer",
    "ytd-video-renderer",
    "ytd-grid-video-renderer",
    "ytd-reel-video-renderer",
    "ytd-compact-video-renderer",
    '[data-e2e="recommend-list-item-container"]',
    '[data-pressable-container="true"]',
  ].join(",");

  function mediaContains(ancestor, node) {
    if (!ancestor || !node) return false;
    try {
      if (ancestor.contains(node)) return true;
    } catch (_) {}
    let cur = node;
    for (let i = 0; cur && i < 40; i++) {
      if (cur === ancestor) return true;
      cur = mediaParentOf(cur);
    }
    return false;
  }

  function mediaLinkInForeignSubcard(link, container, el) {
    let cur = mediaParentOf(link);
    while (cur && cur !== container) {
      try {
        if (
          cur.matches &&
          cur.matches('article, [role="article"], shreddit-post, [data-testid="tweet"], [role="link"]') &&
          !mediaContains(cur, el)
        ) {
          return true;
        }
      } catch (_) {}
      cur = mediaParentOf(cur);
    }
    return false;
  }

  function mediaPermalinkIn(container, el) {
    if (!container) return "";
    // Reddit's `<shreddit-post permalink="/r/.../comments/...">`.
    try {
      const permalink = container.getAttribute && (container.getAttribute("permalink") || container.getAttribute("content-href"));
      if (permalink) {
        const abs = mediaNormalizeItemUrl(permalink);
        if (abs && MEDIA_PERMALINK_RE.test(abs)) return abs;
      }
    } catch (_) {}

    const origin = location.origin;
    const stripHost = h => h.replace(/^(www|m|mobile)\./i, "").toLowerCase();
    const pageHost = stripHost(location.hostname);
    const pageIsX = pageHost === "x.com" || pageHost === "twitter.com";
    const isSameSite = href => {
      if (href.startsWith(origin)) {
        const next = href.charCodeAt(origin.length);
        if (next === 47 || next === 63 || Number.isNaN(next)) return true;
      }
      try {
        const u = new URL(href);
        if (u.origin === origin) return true;
        // Allow twitter.com <-> x.com and m./www. variants of the same site.
        const a = stripHost(u.hostname);
        return a === pageHost || (pageIsX && (a === "x.com" || a === "twitter.com"));
      } catch (_) {
        return false;
      }
    };

    let anchors = null;
    try {
      anchors = container.querySelectorAll("a[href]");
    } catch (_) {
      return "";
    }
    if (!anchors || !anchors.length) return "";

    // Single pass over anchors: prefer a timestamp/bookmark permalink immediately; remember the first
    // non-timestamp same-site permalink and fallback timestamp URL without walking the DOM twice.
    let firstPermalink = "";
    let fallbackTimeUrl = "";
    for (let i = 0; i < anchors.length; i++) {
      const a = anchors[i];
      const rawHref = a.getAttribute("href");
      if (!rawHref) continue;
      const href = mediaNormalizeItemUrl(rawHref);
      if (!href || !isSameSite(href)) continue;
      const matchesPermalink = MEDIA_PERMALINK_RE.test(href);
      const isTimeOrBookmark = !!(
        a.querySelector("time") ||
        /\bbookmark\b/i.test(a.getAttribute("rel") || "") ||
        a.getAttribute("itemprop") === "url"
      );
      if (!matchesPermalink && !isTimeOrBookmark) continue;
      if (mediaLinkInForeignSubcard(a, container, el)) continue;
      if (isTimeOrBookmark) {
        if (matchesPermalink) return href;
        if (!fallbackTimeUrl) fallbackTimeUrl = href;
      } else if (!firstPermalink) {
        firstPermalink = href;
      }
    }

    return firstPermalink || fallbackTimeUrl;
  }

  // The post or card permalink enclosing `el` on feed pages (X Home/Profile/Search, replies, quoted posts, Reddit,
  // Bluesky, YouTube feeds, etc.). Empty on standalone watch pages so the tab's own address is used.
  function mediaItemUrl(el) {
    if (!el) return "";
    const pageHref = location.href;
    const cached = mediaItemUrlCache.get(el);
    if (cached && performance.now() - cached.at < MEDIA_ITEM_URL_TTL_MS && cached.href === pageHref) {
      return cached.url;
    }
    let resolved = "";
    // Direct link wrapping the video preview itself (e.g. YouTube home hover previews or linked video cards).
    let cur = el;
    for (let depth = 0; cur && depth < 40; depth++) {
      if (cur.localName === "a" && cur.getAttribute("href")) {
        const href = mediaNormalizeItemUrl(cur.getAttribute("href"));
        if (href && MEDIA_PERMALINK_RE.test(href)) {
          resolved = href;
          break;
        }
      }
      // Quoted card wrapper inside a post (e.g. X's quoted tweet `[role="link"]`): check innermost card first.
      try {
        if (
          cur !== el &&
          cur.matches &&
          cur.matches('[role="link"], [data-testid="card.wrapper"], [data-testid="quoteTweet"]')
        ) {
          const found = mediaPermalinkIn(cur, el);
          if (found) {
            resolved = found;
            break;
          }
        }
      } catch (_) {}
      // Semantic post / feed-item container: resolve within it and stop climbing past the post boundary.
      try {
        if (cur !== el && cur.matches && cur.matches(MEDIA_ITEM_CONTAINER_SELECTOR)) {
          const found = mediaPermalinkIn(cur, el);
          if (found) {
            resolved = found;
            break;
          }
          // Keep climbing only if this is a nested wrapper inside a parent article/post without its own link.
          if (cur.matches('article, [role="article"], shreddit-post, [data-testid="tweet"]')) {
            break;
          }
        }
      } catch (_) {}
      cur = mediaParentOf(cur);
      if (
        !cur ||
        cur === document.body ||
        cur === document.documentElement ||
        cur.localName === "main" ||
        (cur.getAttribute && cur.getAttribute("role") === "main")
      ) {
        break;
      }
    }
    mediaItemUrlCache.set(el, { at: performance.now(), href: pageHref, url: resolved });
    return resolved;
  }

  let streamResourceCursor = 0;
  let streamResourceUrls = [];
  let streamResourceSet = new Set();

  function refreshStreamResourceCache() {
    let entries;
    try {
      entries = performance.getEntriesByType("resource");
    } catch (_) {
      return streamResourceUrls;
    }
    if (!entries || !entries.length) {
      streamResourceCursor = 0;
      streamResourceUrls = [];
      streamResourceSet.clear();
      return streamResourceUrls;
    }
    if (entries.length < streamResourceCursor) {
      streamResourceCursor = 0;
      streamResourceUrls = [];
      streamResourceSet.clear();
    }
    for (let i = streamResourceCursor; i < entries.length; i++) {
      const name = String((entries[i] && entries[i].name) || "");
      if (!/^https?:/i.test(name)) continue;
      if (!/\.(m3u8|mpd)(\?|#|$)/i.test(name)) continue;
      const clean = name.split("#")[0];
      if (streamResourceSet.has(clean)) {
        const idx = streamResourceUrls.indexOf(clean);
        if (idx >= 0) streamResourceUrls.splice(idx, 1);
      } else {
        streamResourceSet.add(clean);
      }
      streamResourceUrls.push(clean);
      if (streamResourceUrls.length > 64) {
        const evicted = streamResourceUrls.shift();
        if (evicted) streamResourceSet.delete(evicted);
      }
    }
    streamResourceCursor = entries.length;
    return streamResourceUrls;
  }

  // HLS/DASH playlist URLs the page's players have fetched (newest first, poster-matched IDs first), as a fallback
  // when yt-dlp has no extractor for the page URL itself.
  function mediaStreamUrls(el) {
    const streams = refreshStreamResourceCache();
    if (!streams.length) return [];

    const ids = new Set();
    const collectIds = url => {
      if (!url) return;
      for (const m of String(url).matchAll(/(?:^|[\/_=-])(\d{8,})(?=[\/.?&#_-]|$)/g)) {
        ids.add(m[1]);
      }
    };
    try {
      collectIds(el.poster || el.getAttribute("poster"));
      const parent = el.parentElement;
      if (parent) {
        const img = parent.querySelector("img[src]");
        if (img) collectIds(img.currentSrc || img.getAttribute("src"));
      }
    } catch (_) {}

    const candidates = [];
    for (let i = streams.length - 1; i >= 0; i--) {
      const clean = streams[i];
      let score = 0;
      for (const id of ids) {
        if (clean.includes(id)) {
          score += 100;
          break;
        }
      }
      // Prefer master manifests over single-track audio/video variant sub-playlists.
      if (!/\/(?:mp4a|avc1|vp09|av01)\/|[_/-]audio[_/.]|audio[_-]?only/i.test(clean)) {
        score += 20;
      }
      candidates.push({ url: clean, score, order: candidates.length });
    }
    candidates.sort((a, b) => b.score - a.score || a.order - b.order);
    return candidates.slice(0, 6).map(c => c.url);
  }

  // The corner of the video the button takes: the top right unless the page has its own buttons there (a player's
  // full screen or settings button), then the next free one. Kept per video, so the button stays put while the
  // player shows and hides its controls.
  const mediaCorners = new WeakMap();
  const BUTTON_W = 230;
  const BUTTON_H = 32;
  const CORNER_INSET = 10;

  function cornerIsFree(rect, corner, el) {
    const w = Math.min(BUTTON_W, rect.width - 2 * CORNER_INSET);
    const left = corner.endsWith("right") ? rect.right - CORNER_INSET - w : rect.left + CORNER_INSET;
    const top = corner.startsWith("top") ? rect.top + CORNER_INSET : rect.bottom - CORNER_INSET - BUTTON_H;
    for (let i = 0; i <= 4; i++) {
      for (let j = 0; j <= 1; j++) {
        const x = left + (w * i) / 4;
        const y = top + 4 + ((BUTTON_H - 8) * j);
        let hit = null;
        try {
          hit = document.elementFromPoint(x, y);
        } catch (_) {}
        if (!hit || hit === el) continue;
        const control = hit.closest('button, a[href], input, select, textarea, [role="button"], [role="slider"], [role="menuitem"]');
        if (control && !control.contains(el)) return false;
      }
    }
    return true;
  }

  function mediaCorner(found) {
    const known = mediaCorners.get(found.el);
    if (known) return known;
    const order = ["top-right", "top-left", "bottom-right", "bottom-left"];
    const corner = order.find(c => cornerIsFree(found.rect, c, found.el)) || "top-right";
    mediaCorners.set(found.el, corner);
    return corner;
  }

  // ---------------------------------------------------------------------------------------------------------------
  // Per-tab Media Controls & Picture-in-Picture (Automation World)
  // ---------------------------------------------------------------------------------------------------------------

  const pipConfig = {
    videoToggleEnabled: true,
    respectDisablePip: true,
    minVideoSecs: 45,
  };
  let nextVideoRefId = 1;
  const videoRefMap = new WeakMap();
  const videoByRef = new Map();
  let lastPipHoverVideo = null;
  let lastPipHoverKey = "";
  let pipHoverLeaveTimer = 0;
  let mediaPushTimer = 0;

  function ensureVideoRef(video) {
    let ref = videoRefMap.get(video);
    if (!ref) {
      ref = nextVideoRefId++;
      videoRefMap.set(video, ref);
      videoByRef.set(ref, new WeakRef(video));
    }
    return ref;
  }

  function lookupVideoRef(ref) {
    if (!ref) return null;
    const wr = videoByRef.get(ref);
    const el = wr ? wr.deref() : null;
    if (!el || !el.isConnected) {
      videoByRef.delete(ref);
      return null;
    }
    return el;
  }

  function allMediaElements() {
    const now = Date.now();
    const pageSize = document.getElementsByTagName("*").length;
    if (allMediaCache && allMediaCacheSet && now - allMediaCacheAt < ALL_MEDIA_CACHE_TTL_MS && pageSize === allMediaCachePageSize) {
      let allCached = true;
      for (let li = 0; li < lightMediaLists.length && allCached; li++) {
        const list = lightMediaLists[li];
        for (let i = 0; i < list.length; i++) {
          if (!allMediaCacheSet.has(list[i])) {
            allCached = false;
            break;
          }
        }
      }
      if (allCached) return allMediaCache.filter(el => el && el.isConnected);
    }
    const out = [];
    const seen = new Set();
    const visit = root => {
      if (!root) return;
      let list = [];
      try {
        list = root.querySelectorAll("video, audio");
      } catch (_) {}
      for (const el of list) {
        if (!seen.has(el)) {
          seen.add(el);
          out.push(el);
        }
      }
      let all = [];
      try {
        all = root.querySelectorAll("*");
      } catch (_) {}
      for (const node of all) {
        const sr = shadowRootOf(node);
        if (sr) visit(sr);
      }
    };
    visit(document);
    try {
      for (const frame of document.querySelectorAll("iframe")) {
        try {
          if (frame.contentDocument) visit(frame.contentDocument);
        } catch (_) {}
      }
    } catch (_) {}
    allMediaCache = out;
    allMediaCacheSet = seen;
    allMediaCacheAt = now;
    allMediaCachePageSize = pageSize;
    return out;
  }

  function isElementVisibleInViewport(el, requireFull) {
    try {
      const style = getComputedStyle(el);
      if (style.display === "none" || style.visibility === "hidden" || Number(style.opacity) === 0) return false;
      const r = el.getBoundingClientRect();
      if (r.width <= 0 || r.height <= 0) return false;
      const vw = window.innerWidth || document.documentElement.clientWidth || 1;
      const vh = window.innerHeight || document.documentElement.clientHeight || 1;
      if (requireFull) {
        return r.left >= -2 && r.top >= -2 && r.right <= vw + 2 && r.bottom <= vh + 2;
      }
      return r.right > 0 && r.bottom > 0 && r.left < vw && r.top < vh;
    } catch (_) {
      return false;
    }
  }

  function isVideoPipHoverEligible(video) {
    if (!pipConfig.videoToggleEnabled) return false;
    if (!video || video.localName !== "video") return false;
    if (document.fullscreenElement || document.pictureInPictureElement === video) return false;
    if (pipConfig.respectDisablePip && video.disablePictureInPicture) return false;
    if (video.readyState < 1 || !video.videoWidth || !video.videoHeight) return false;
    const dur = video.duration;
    if (Number.isNaN(dur) || dur < pipConfig.minVideoSecs) return false;
    const r = video.getBoundingClientRect();
    if (r.width < 140 || r.height < 140) return false;
    return isElementVisibleInViewport(video, true);
  }

  function isVideoPipEligible(video) {
    if (!video || video.localName !== "video") return false;
    if (video.readyState < 1 || !video.videoWidth || !video.videoHeight) return false;
    const r = video.getBoundingClientRect();
    if (r.width < 40 || r.height < 40) return false;
    return true;
  }

  function isMediaActivelyPlaying(el) {
    return !el.paused && !el.ended && el.readyState >= 2;
  }

  function mediaHasAudioTrack(el) {
    if (!el || el.localName === "audio") return true;
    try {
      if (el.audioTracks && typeof el.audioTracks.length === "number" && el.readyState >= 1) {
        return el.audioTracks.length > 0;
      }
      if (typeof el.mozHasAudio === "boolean") return el.mozHasAudio;
      if (typeof el.webkitAudioDecodedByteCount === "number" && el.currentTime > 0.25) {
        return el.webkitAudioDecodedByteCount > 0;
      }
    } catch (_) {}
    return true;
  }

  function isAmbientBackgroundVideo(el) {
    if (!el || el.localName !== "video") return false;
    if (el.muted || el.volume === 0 || !mediaHasAudioTrack(el)) return true;
    let hasMediaSessionTitle = false;
    try {
      hasMediaSessionTitle = !!(
        navigator.mediaSession &&
        navigator.mediaSession.metadata &&
        navigator.mediaSession.metadata.title
      );
    } catch (_) {}
    if (!hasMediaSessionTitle && el.loop && !el.controls) {
      try {
        if (el.getAttribute("aria-hidden") === "true" || getComputedStyle(el).pointerEvents === "none") {
          return true;
        }
      } catch (_) {}
    }
    return false;
  }

  function pickPrimaryMedia(elements) {
    if (!elements.length) return null;
    if (document.pictureInPictureElement) return document.pictureInPictureElement;
    const playingForeground = elements.find(
      el =>
        isMediaActivelyPlaying(el) &&
        !el.muted &&
        el.volume > 0 &&
        mediaHasAudioTrack(el) &&
        !isAmbientBackgroundVideo(el)
    );
    if (playingForeground) return playingForeground;
    const playingAudible = elements.find(
      el => isMediaActivelyPlaying(el) && !el.muted && el.volume > 0 && mediaHasAudioTrack(el)
    );
    if (playingAudible) return playingAudible;
    const loadedForeground = elements.filter(
      el => !isAmbientBackgroundVideo(el) && (el.readyState >= 1 || el.currentSrc || el.src)
    );
    if (loadedForeground.length) {
      loadedForeground.sort((a, b) => {
        const da = Number.isFinite(a.duration) ? a.duration : 0;
        const db = Number.isFinite(b.duration) ? b.duration : 0;
        return db - da;
      });
      return loadedForeground[0];
    }
    const playingAny = elements.find(el => isMediaActivelyPlaying(el));
    if (playingAny) return playingAny;
    const loaded = elements.filter(el => el.readyState >= 1 || el.currentSrc || el.src);
    if (!loaded.length) return elements[0];
    loaded.sort((a, b) => {
      const da = Number.isFinite(a.duration) ? a.duration : 0;
      const db = Number.isFinite(b.duration) ? b.duration : 0;
      return db - da;
    });
    return loaded[0];
  }

  function pickVideoForPip(videoRef) {
    const explicit = lookupVideoRef(videoRef);
    if (explicit && explicit.localName === "video") {
      if (!(pipConfig.respectDisablePip && explicit.disablePictureInPicture)) return explicit;
    }
    if (document.pictureInPictureElement) return document.pictureInPictureElement;
    const videos = allMediaElements().filter(
      el =>
        el.localName === "video" &&
        el.readyState >= 1 &&
        el.videoWidth > 0 &&
        el.videoHeight > 0 &&
        !(pipConfig.respectDisablePip && el.disablePictureInPicture)
    );
    if (!videos.length) return null;
    if (document.activeElement && videos.includes(document.activeElement)) return document.activeElement;
    const playing = videos.find(v => !v.paused && !v.ended);
    if (playing) return playing;
    videos.sort((a, b) => {
      const da = Number.isFinite(a.duration) ? a.duration : 1e9;
      const db = Number.isFinite(b.duration) ? b.duration : 1e9;
      return db - da;
    });
    return videos[0];
  }

  function collectMediaSnapshot() {
    const elements = allMediaElements();
    const primary = pickPrimaryMedia(elements);
    let title = null;
    let artist = null;
    let album = null;
    let artworkSrc = null;
    let playbackState = "none";
    try {
      const ms = navigator.mediaSession;
      if (ms) {
        if (ms.playbackState) playbackState = String(ms.playbackState);
        if (ms.metadata) {
          if (ms.metadata.title) title = String(ms.metadata.title);
          if (ms.metadata.artist) artist = String(ms.metadata.artist);
          if (ms.metadata.album) album = String(ms.metadata.album);
          if (Array.isArray(ms.metadata.artwork) && ms.metadata.artwork.length > 0 && ms.metadata.artwork[0].src) {
            try {
              artworkSrc = new URL(String(ms.metadata.artwork[0].src), document.baseURI).href;
            } catch (_) {
              artworkSrc = String(ms.metadata.artwork[0].src);
            }
          }
        }
      }
    } catch (_) {}

    let eligiblePipCount = 0;
    let disabledPipCount = 0;
    let hasPlayingVideo = false;
    let hasUnmutedPlayingVideo = false;
    let hasVisiblePlayingVideo = false;
    let videoWidth = 0;
    let videoHeight = 0;

    for (const el of elements) {
      if (el.localName !== "video") continue;
      const playing = isMediaActivelyPlaying(el);
      if (playing) {
        hasPlayingVideo = true;
        if (!el.muted && el.volume > 0) hasUnmutedPlayingVideo = true;
        if (document.fullscreenElement === el || isElementVisibleInViewport(el, false)) {
          hasVisiblePlayingVideo = true;
        }
      }
      if (isVideoPipEligible(el)) {
        if (el.disablePictureInPicture) {
          disabledPipCount++;
        } else {
          eligiblePipCount++;
        }
        if (!videoWidth && el.videoWidth && el.videoHeight) {
          videoWidth = el.videoWidth;
          videoHeight = el.videoHeight;
        }
      }
    }

    const pipEl = document.pictureInPictureElement || null;
    const pipVideoPresent = !!(
      pipEl &&
      pipEl.isConnected &&
      pipEl.readyState > 0 &&
      (pipEl.currentSrc || pipEl.src || pipEl.srcObject)
    );

    const isPlaying = primary ? isMediaActivelyPlaying(primary) : playbackState === "playing";
    const durRaw = primary ? primary.duration : NaN;
    const isLive = primary
      ? durRaw === Infinity || (Number.isFinite(durRaw) && durRaw >= 900000)
      : false;
    const durationSecs = primary && Number.isFinite(durRaw) && durRaw > 0 && durRaw < 900000 ? durRaw : null;
    const positionSecs = primary && Number.isFinite(primary.currentTime) ? primary.currentTime : 0;

    let hasSubtitles = false;
    let subtitlesEnabled = false;
    const subTarget = pipEl || (primary && primary.localName === "video" ? primary : null);
    if (subTarget && subTarget.textTracks) {
      for (let i = 0; i < subTarget.textTracks.length; i++) {
        const track = subTarget.textTracks[i];
        if (track.kind === "subtitles" || track.kind === "captions") {
          hasSubtitles = true;
          if (track.mode === "showing") subtitlesEnabled = true;
        }
      }
    }
    // The cues showing now on the Picture-in-Picture video, for its window to draw (the window shows the video's
    // frames, which don't carry the page's cue rendering).
    let subtitleText = "";
    if (pipEl && pipEl.textTracks) {
      const lines = [];
      for (let i = 0; i < pipEl.textTracks.length; i++) {
        const track = pipEl.textTracks[i];
        if ((track.kind !== "subtitles" && track.kind !== "captions") || track.mode !== "showing") continue;
        watchPipTrack(track);
        const cues = track.activeCues;
        for (let j = 0; cues && j < cues.length; j++) {
          const text = String(cues[j].text || "")
            .replace(/<[^>]*>/g, "")
            .trim();
          if (text) lines.push(text);
        }
      }
      subtitleText = lines.join("\n");
    }

    if (playbackState === "none" && primary) {
      playbackState = isPlaying ? "playing" : "paused";
    }

    return {
      kind: "media_snapshot",
      title,
      artist,
      album,
      artwork_src: artworkSrc,
      playback_state: playbackState,
      has_media: elements.some(el => el.readyState >= 1 || el.currentSrc || el.src || el.srcObject),
      is_playing: isPlaying,
      is_muted: primary ? !!primary.muted : false,
      has_audio: primary ? mediaHasAudioTrack(primary) : true,
      is_background: primary ? isAmbientBackgroundVideo(primary) : false,
      volume: primary && Number.isFinite(primary.volume) ? primary.volume : 1.0,
      position_secs: positionSecs,
      duration_secs: durationSecs,
      is_live: isLive,
      playback_rate: primary && Number.isFinite(primary.playbackRate) && primary.playbackRate > 0 ? primary.playbackRate : 1.0,
      eligible_pip_count: eligiblePipCount,
      disabled_pip_count: disabledPipCount,
      has_playing_video: hasPlayingVideo,
      has_unmuted_playing_video: hasUnmutedPlayingVideo,
      has_visible_playing_video: hasVisiblePlayingVideo,
      is_in_pip: !!pipEl,
      in_fullscreen: !!document.fullscreenElement,
      video_width: videoWidth,
      video_height: videoHeight,
      has_subtitles: hasSubtitles,
      subtitles_enabled: subtitlesEnabled,
      subtitle_text: subtitleText,
      pip_video_present: pipVideoPresent,
    };
  }

  function applySubtitleSizeCss(size) {
    const px = size === "small" ? "14px" : size === "large" ? "24px" : "18px";
    let style = document.getElementById("zendia-pip-subtitle-style");
    if (!style) {
      style = document.createElement("style");
      style.id = "zendia-pip-subtitle-style";
      (document.head || document.documentElement).appendChild(style);
    }
    style.textContent = `video::cue { font-size: ${px}; }`;
  }

  function runMediaElementControl(action, value, text, videoRef) {
    const elements = allMediaElements();
    const target = lookupVideoRef(videoRef) || pickPrimaryMedia(elements);

    if (action === "exit_pip") {
      if (document.pictureInPictureElement && typeof document.exitPictureInPicture === "function") {
        try {
          document.exitPictureInPicture().catch(() => {});
        } catch (_) {}
      }
      return { kind: "ok" };
    }

    if (action === "enter_pip") {
      // Sent in the activation world (`zendia-automation#activation`): the engine gives the document user activation
      // first, as a click on Zendia's own Picture-in-Picture control would.
      const video = pickVideoForPip(videoRef);
      if (!video || typeof video.requestPictureInPicture !== "function") {
        return { kind: "message", text: "No eligible video for Picture-in-Picture" };
      }
      try {
        const p = video.requestPictureInPicture();
        if (p && typeof p.catch === "function") p.catch(() => {});
      } catch (_) {}
      return { kind: "ok" };
    }

    if (!target) {
      return { kind: "message", text: "No media element found" };
    }

    switch (action) {
      case "play":
        try {
          const p = target.play();
          if (p && typeof p.catch === "function") p.catch(() => {});
        } catch (_) {}
        break;
      case "pause":
        for (const el of elements) {
          if (!el.paused) {
            try {
              el.pause();
            } catch (_) {}
          }
        }
        break;
      case "toggle_play":
        if (!target.paused && !target.ended) {
          try {
            target.pause();
          } catch (_) {}
        } else {
          try {
            const p = target.play();
            if (p && typeof p.catch === "function") p.catch(() => {});
          } catch (_) {}
        }
        break;
      case "seek_to":
        if (typeof value === "number" && Number.isFinite(value)) {
          const end = Number.isFinite(target.duration) ? target.duration : value;
          try {
            target.currentTime = Math.max(0, Math.min(value, end));
          } catch (_) {}
        }
        break;
      case "seek_offset":
        if (typeof value === "number" && Number.isFinite(value)) {
          const end = Number.isFinite(target.duration) ? target.duration : Infinity;
          try {
            target.currentTime = Math.max(0, Math.min((target.currentTime || 0) + value, end));
          } catch (_) {}
        }
        break;
      case "toggle_mute":
        try {
          target.muted = !target.muted;
        } catch (_) {}
        break;
      case "set_volume":
        if (typeof value === "number" && Number.isFinite(value)) {
          const v = Math.max(0, Math.min(1, value));
          try {
            target.volume = v;
            target.muted = v <= 0.001;
          } catch (_) {}
        }
        break;
      case "set_playback_rate":
        if (typeof value === "number" && Number.isFinite(value) && value > 0) {
          try {
            target.playbackRate = Math.max(0.25, Math.min(4.0, value));
          } catch (_) {}
        }
        break;
      case "toggle_subtitles":
        if (target.textTracks) {
          let anyShowing = false;
          for (let i = 0; i < target.textTracks.length; i++) {
            const t = target.textTracks[i];
            if ((t.kind === "subtitles" || t.kind === "captions") && t.mode === "showing") {
              anyShowing = true;
            }
          }
          let enabledOne = false;
          for (let i = 0; i < target.textTracks.length; i++) {
            const t = target.textTracks[i];
            if (t.kind !== "subtitles" && t.kind !== "captions") continue;
            if (anyShowing) {
              t.mode = "disabled";
            } else if (!enabledOne) {
              t.mode = "showing";
              enabledOne = true;
            }
          }
        }
        break;
      case "set_subtitle_size":
        applySubtitleSizeCss(String(text || "medium"));
        break;
      case "previous":
        try {
          target.currentTime = 0;
        } catch (_) {}
        break;
      case "next":
        if (Number.isFinite(target.duration) && target.duration > 0) {
          try {
            target.currentTime = Math.max(0, target.duration - 0.1);
          } catch (_) {}
        }
        break;
      default:
        return { kind: "message", text: "Unknown media action: " + action };
    }
    scheduleMediaSnapshotPush();
    return collectMediaSnapshot();
  }

  // Text tracks of the Picture-in-Picture video whose cue changes push a snapshot, so its window's captions keep time.
  const watchedPipTracks = new WeakSet();
  function watchPipTrack(track) {
    if (watchedPipTracks.has(track)) return;
    watchedPipTracks.add(track);
    try {
      track.addEventListener("cuechange", () => {
        if (document.pictureInPictureElement) scheduleMediaSnapshotPush();
      });
    } catch (_) {}
  }

  function scheduleMediaSnapshotPush() {
    if (mediaPushTimer) return;
    mediaPushTimer = setTimeout(() => {
      mediaPushTimer = 0;
      try {
        postEvent(collectMediaSnapshot());
      } catch (_) {}
    }, 60);
  }

  function pipHoverReport(found) {
    const el = found && found.el;
    if (!isVideoPipHoverEligible(el)) {
      pipHoverLeave();
      return;
    }
    const r = found.rect;
    const width = window.innerWidth || document.documentElement.clientWidth || 1;
    const height = window.innerHeight || document.documentElement.clientHeight || 1;
    const box = [r.left / width, r.top / height, r.width / width, r.height / height].map(
      v => Math.round(v * 10000) / 10000
    );
    const ref = ensureVideoRef(el);
    const key = box.join(",") + "|" + ref;
    if (lastPipHoverVideo === el && key === lastPipHoverKey) return;
    lastPipHoverVideo = el;
    lastPipHoverKey = key;
    postEvent({
      kind: "pip_hover",
      x: box[0],
      y: box[1],
      width: box[2],
      height: box[3],
      duration_secs: Number.isFinite(el.duration) ? el.duration : 999999,
      video_ref: ref,
      page_dark: pageIsDark(),
    });
  }

  function pipHoverLeave() {
    if (!lastPipHoverVideo) return;
    lastPipHoverVideo = null;
    lastPipHoverKey = "";
    postEvent({ kind: "pip_hover_end" });
  }

  function mediaReport(found) {
    const el = found.el;
    const r = found.rect;
    const width = window.innerWidth || document.documentElement.clientWidth || 1;
    const height = window.innerHeight || document.documentElement.clientHeight || 1;
    const box = [r.left / width, r.top / height, r.width / width, r.height / height].map(v => Math.round(v * 10000) / 10000);
    const src = mediaSource(el);
    const itemUrl = src ? "" : mediaItemUrl(el);
    const key = box.join(",") + "|" + src + "|" + itemUrl;
    pipHoverReport(found);
    if (mediaHovered && el === mediaHovered.el && key === mediaLastRect) return;
    mediaHovered = found;
    mediaLastRect = key;
    postEvent({
      kind: "media_hover",
      x: box[0],
      y: box[1],
      width: box[2],
      height: box[3],
      src,
      item_url: itemUrl,
      stream_urls: src ? [] : mediaStreamUrls(el),
      // A player whose picture is hidden plays sound (album art shows instead): the button offers sound.
      is_video: el.localName === "video" && !found.hidden,
      video_height: el.localName === "video" && !found.hidden && el.videoHeight ? el.videoHeight : null,
      protected: !!el.mediaKeys,
      page_dark: pageIsDark(),
      corner: mediaCorner(found),
    });
  }

  function mediaLeave() {
    pipHoverLeave();
    if (!mediaHovered) return;
    mediaHovered = null;
    mediaLastRect = "";
    postEvent({ kind: "media_hover_end" });
  }

  let pipRemovalObserver = null;

  // Sees the video in Picture-in-Picture leave the page, which starts the core's one second until the window closes.
  // Only while there is one: watching every change to a page slows the page down.
  function watchPipVideo() {
    if (pipRemovalObserver || typeof MutationObserver !== "function" || !document.documentElement) return;
    pipRemovalObserver = new MutationObserver(() => {
      const video = document.pictureInPictureElement;
      if (video && !video.isConnected) {
        stopWatchingPipVideo();
        postEvent({ kind: "pip_video_gone" });
      }
    });
    pipRemovalObserver.observe(document.documentElement, { childList: true, subtree: true });
  }

  function stopWatchingPipVideo() {
    if (pipRemovalObserver) pipRemovalObserver.disconnect();
    pipRemovalObserver = null;
  }

  window.addEventListener("pagehide", stopWatchingPipVideo);

  // Watch media playback & PiP lifecycle events so the browser chrome updates immediately.
  if (docInfo().top !== false) {
    for (const evName of ["play", "pause", "ended", "loadedmetadata", "durationchange", "volumechange", "ratechange"]) {
      document.addEventListener(
        evName,
        ev => {
          const t = (ev && ev.composedPath && ev.composedPath()[0]) || (ev && ev.target);
          if (t && (t.localName === "video" || t.localName === "audio")) {
            if (allMediaCache && !allMediaCache.includes(t)) {
              invalidateMediaCaches();
            }
            scheduleMediaSnapshotPush();
          }
        },
        { capture: true, passive: true }
      );
    }
    document.addEventListener(
      "enterpictureinpicture",
      () => {
        watchPipVideo();
        pipHoverLeave();
        scheduleMediaSnapshotPush();
      },
      { capture: true, passive: true }
    );
    document.addEventListener(
      "leavepictureinpicture",
      () => {
        if (!document.pictureInPictureElement) stopWatchingPipVideo();
        scheduleMediaSnapshotPush();
      },
      { capture: true, passive: true }
    );
    document.addEventListener(
      "emptied",
      ev => {
        const t = (ev && ev.composedPath && ev.composedPath()[0]) || (ev && ev.target);
        if (t && t.localName === "video") {
          if (document.pictureInPictureElement === t) {
            postEvent({ kind: "pip_video_gone" });
          }
          scheduleMediaSnapshotPush();
        }
      },
      { capture: true, passive: true }
    );
  }

  function mediaCheck() {
    mediaFrame = 0;
    if (!mediaPointer || document.fullscreenElement || document.pointerLockElement) {
      if (document.fullscreenElement || document.pointerLockElement) mediaLeave();
      return;
    }
    const found = mediaUnder(mediaPointer.x, mediaPointer.y);
    if (found) {
      clearTimeout(mediaLeaveTimer);
      mediaLeaveTimer = 0;
      mediaReport(found);
    } else if (mediaHovered && !mediaLeaveTimer) {
      // A moment's grace: the button sits just outside the video, and the pointer crosses the gap to reach it.
      mediaLeaveTimer = setTimeout(() => {
        mediaLeaveTimer = 0;
        mediaLeave();
      }, 700);
    }
  }

  // ===============================================================================================================
  // Web Chat Ask — Tab gatherers & Chat-site adapters (ported from `ZendiaWebChatChild.sys.mjs`)
  // ===============================================================================================================

  const WC_SITES = {
    chatgpt: {
      box: [
        "#prompt-textarea[contenteditable='true']",
        "form[data-chatgpt-composer] .ProseMirror[contenteditable='true']",
        ".ProseMirror[contenteditable='true']",
        "textarea#prompt-textarea",
      ],
      send: [
        "button[data-testid='send-button']",
        "#composer-submit-button",
        "button[data-composer-submit]",
        "button[aria-label='Send prompt']",
      ],
      stop: [
        "button[data-testid='stop-button']",
        "button[aria-label='Stop streaming']",
        "button[data-composer-submit][aria-label='Stop generating']",
      ],
      streaming: [
        "[data-message-role='assistant'][data-assistant-content-started]:not([data-message-complete])",
      ],
      reply: [
        "[data-message-author-role='assistant'] .markdown",
        "[data-message-author-role='assistant']",
        "[data-message-role='assistant']",
      ],
    },
    claude: {
      box: [
        "[data-testid='chat-input'] [contenteditable='true']",
        "[data-testid='chat-input'][contenteditable='true']",
        "div.ProseMirror[contenteditable='true']",
        "fieldset [contenteditable='true']",
      ],
      send: [
        "button[aria-label='Send message']",
        "button[aria-label='Send Message']",
        "button[data-testid='send-button']",
      ],
      stop: [
        "button[aria-label='Stop response']",
        "button[aria-label='Stop Response']",
        "button[data-testid='stop-button']",
      ],
      streaming: ["[data-is-streaming='true']"],
      reply: [
        "[data-is-streaming] .font-claude-response",
        ".font-claude-response",
        "[data-testid='assistant-message']",
      ],
    },
    gemini: {
      box: [
        "rich-textarea .ql-editor[contenteditable='true']",
        ".ql-editor[contenteditable='true']",
        "rich-textarea [contenteditable='true']",
      ],
      send: [
        "button.send-button:not(.stop)",
        "button[aria-label='Send message']",
        "button[data-test-id='send-button']",
      ],
      stop: [
        "button.send-button.stop",
        "button[aria-label='Stop response']",
        "button[aria-label='Stop generating']",
      ],
      reply: [
        "model-response message-content",
        "model-response .markdown",
        ".model-response-text",
      ],
    },
    kimi: {
      box: [
        ".chat-input-editor[contenteditable='true']",
        ".chat-input [contenteditable='true']",
        "[contenteditable='true'][role='textbox']",
        "textarea",
      ],
      send: [
        ".send-button-container:not(.disabled) .send-button",
        ".send-button",
        "[data-testid='msh-chatinput-send-button']",
      ],
      stop: [".send-button-container.stop", "[class*='stop-button']"],
      reply: [
        ".segment-assistant .markdown",
        ".chat-content-item-assistant .markdown",
        ".segment-assistant",
      ],
    },
    grok: {
      box: [
        "div.tiptap[contenteditable='true']",
        ".ProseMirror[contenteditable='true']",
        "textarea[aria-label]",
        "textarea",
      ],
      send: [
        "button[data-testid='chat-submit']",
        "button[data-composer-action='send']",
        "button[type='submit'][aria-label='Submit']",
        "button[aria-label='Submit']",
        "button[type='submit']",
      ],
      stop: [
        "button[aria-label='Stop model response']",
        "button[data-composer-action='stop']",
      ],
      reply: [
        "[id^='response-'] .response-content-markdown",
        ".message-bubble .response-content-markdown",
        ".response-content-markdown",
      ],
    },
    deepseek: {
      box: ["textarea#chat-input", "textarea"],
      reply: [".ds-markdown"],
    },
    perplexity: {
      box: [
        "#ask-input[contenteditable='true']",
        "div[contenteditable='true'][role='textbox']",
        "textarea",
      ],
      send: [
        "button[data-testid='submit-button']",
        "button[aria-label='Submit']",
      ],
      stop: [
        "button[data-testid='stop-generating-response-button']",
        "button[aria-label='Stop']",
      ],
      reply: ["[id^='markdown-content'] .prose", ".prose"],
    },
    copilot: {
      box: [
        "textarea#userInput",
        "textarea[data-testid='composer-input']",
        "textarea",
      ],
      send: [
        "button[data-testid='submit-button']",
        "button[aria-label='Submit message']",
      ],
      stop: [
        "button[data-testid='stop-button']",
        "button[aria-label='Interrupt message']",
      ],
      reply: ["[data-content='ai-message']"],
    },
  };

  const WC_GENERIC = {
    box: [
      "[contenteditable='true'][role='textbox']",
      ".ProseMirror[contenteditable='true']",
      "[contenteditable='true']",
      "textarea",
    ],
    reply: [
      "[data-message-author-role='assistant']",
      "[data-message-role='assistant']",
      "[data-testid*='assistant']",
      "[class*='assistant'] [class*='markdown']",
      "[class*='markdown']",
      ".prose",
    ],
  };

  const WC_SEND_WORDS = /\b(send|submit|ask)\b|发送/i;
  const WC_STOP_WORDS = /\b(stop|cancel|interrupt|abort)\b|停止/i;
  const WC_NOT_SEND_WORDS =
    /\b(attach|upload|voice|mic|dictat|speech|audio|search|web|reason|think|model|file|image|photo|camera|plus|add|menu|more|record|new|clear|close|remove|delete|cancel|stop)\b/i;

  const WC_MARK_KEYS = "asdfghjklqwertyuiopzxcvbnm1234";
  const WC_MIN_IMAGE = 48;
  const WC_MAX_MARKS = 30;
  const WC_MAX_SIDE = 4096;
  const WC_MAX_IMAGE_BYTES = 4 * 1024 * 1024;

  let webchatTarget = null;
  let webchatImageMarks = new Map();

  function wcVisible(el) {
    if (!el || !el.isConnected) return false;
    try {
      const style = getComputedStyle(el);
      if (style.display === "none" || style.visibility === "hidden" || Number(style.opacity) === 0) {
        return false;
      }
      const r = el.getBoundingClientRect();
      return r.width > 1 && r.height > 1;
    } catch (_) {
      return false;
    }
  }

  function wcIsDisabled(el) {
    if (!el) return true;
    if (el.disabled) return true;
    if (el.getAttribute && el.getAttribute("aria-disabled") === "true") return true;
    if (el.classList && (el.classList.contains("disabled") || el.classList.contains("is-disabled"))) return true;
    return false;
  }

  function wcSiteSpec(site) {
    return WC_SITES[site] || WC_GENERIC;
  }

  function wcFindFirst(selectors, root) {
    const scope = root || document;
    for (const sel of selectors || []) {
      try {
        const list = scope.querySelectorAll(sel);
        for (const el of list) {
          if (wcVisible(el)) return el;
        }
      } catch (_) {}
    }
    return null;
  }

  function wcFindComposer(site) {
    const spec = wcSiteSpec(site);
    let box = wcFindFirst(spec.box);
    if (!box && spec !== WC_GENERIC) {
      box = wcFindFirst(WC_GENERIC.box);
    }
    if (!box) {
      // Fallback: pick largest visible textarea or contenteditable.
      let best = null;
      let bestArea = 0;
      for (const el of document.querySelectorAll("textarea, [contenteditable='true']")) {
        if (!wcVisible(el) || el.readOnly || el.disabled) continue;
        const r = el.getBoundingClientRect();
        const area = r.width * r.height;
        if (area > bestArea) {
          bestArea = area;
          best = el;
        }
      }
      box = best;
    }
    return box;
  }

  function wcComposerText(box) {
    if (!box) return "";
    if (box.localName === "textarea" || box.localName === "input") {
      return String(box.value || "").trim();
    }
    return String(box.innerText || box.textContent || "").replace(/\u200b/g, "").trim();
  }

  function wcButtonLabel(el) {
    if (!el) return "";
    const parts = [
      el.getAttribute && el.getAttribute("aria-label"),
      el.getAttribute && el.getAttribute("title"),
      el.getAttribute && el.getAttribute("data-testid"),
      el.getAttribute && el.getAttribute("data-test-id"),
      el.textContent,
    ];
    return parts.filter(Boolean).join(" ").replace(/\s+/g, " ").trim();
  }

  function wcComposerRoot(box) {
    if (!box) return document.body || document.documentElement;
    return (
      box.closest("form") ||
      box.closest("[data-testid*='composer'], [class*='composer'], [class*='chat-input'], [class*='input-box'], footer, main") ||
      box.parentElement ||
      document.body
    );
  }

  function wcFindSendButton(site, box) {
    const spec = wcSiteSpec(site);
    if (spec.send) {
      for (const sel of spec.send) {
        try {
          for (const el of document.querySelectorAll(sel)) {
            if (!wcVisible(el)) continue;
            const lbl = wcButtonLabel(el);
            if (WC_STOP_WORDS.test(lbl)) continue;
            return el;
          }
        } catch (_) {}
      }
    }
    // Heuristic scan around composer form/container.
    const root = wcComposerRoot(box);
    if (!root) return null;
    const buttons = Array.from(root.querySelectorAll("button, [role='button']")).filter(wcVisible);
    for (const btn of buttons) {
      const lbl = wcButtonLabel(btn);
      if (WC_STOP_WORDS.test(lbl) || WC_NOT_SEND_WORDS.test(lbl)) continue;
      if (WC_SEND_WORDS.test(lbl) || btn.type === "submit") {
        return btn;
      }
    }
    return null;
  }

  function wcIsGenerating(site) {
    const spec = wcSiteSpec(site);
    if (spec.streaming) {
      for (const sel of spec.streaming) {
        try {
          if (document.querySelector(sel)) return true;
        } catch (_) {}
      }
    }
    if (spec.stop) {
      for (const sel of spec.stop) {
        try {
          for (const el of document.querySelectorAll(sel)) {
            if (wcVisible(el) && !wcIsDisabled(el)) return true;
          }
        } catch (_) {}
      }
    }
    // Generic check for a visible Stop button near the composer.
    const box = wcFindComposer(site);
    const root = wcComposerRoot(box);
    if (root) {
      for (const btn of root.querySelectorAll("button, [role='button']")) {
        if (!wcVisible(btn) || wcIsDisabled(btn)) continue;
        const lbl = wcButtonLabel(btn);
        if (WC_STOP_WORDS.test(lbl) && !/\b(dictat|voice|mic|record)\b/i.test(lbl)) {
          return true;
        }
      }
    }
    return false;
  }

  function wcReplyElements(site) {
    const spec = wcSiteSpec(site);
    const selectors = (spec.reply || []).concat(spec === WC_GENERIC ? [] : WC_GENERIC.reply);
    for (const sel of selectors) {
      try {
        const list = Array.from(document.querySelectorAll(sel)).filter(wcVisible);
        if (list.length) return list;
      } catch (_) {}
    }
    return [];
  }

  function wcCleanReplyText(el) {
    if (!el) return "";
    try {
      const clone = el.cloneNode(true);
      const strip = clone.querySelectorAll(
        "button, [role='button'], svg, style, script, noscript, nav, [aria-hidden='true'], .sr-only, [data-testid*='action'], [class*='toolbar'], [class*='copy-btn'], [class*='action-bar']"
      );
      for (const node of strip) node.remove();
      const blocks = [];
      const walk = node => {
        if (!node) return;
        if (node.nodeType === 3) {
          blocks.push(node.nodeValue || "");
          return;
        }
        if (node.nodeType !== 1) return;
        const tag = node.localName;
        if (tag === "br") {
          blocks.push("\n");
          return;
        }
        const isBlock =
          tag === "p" ||
          tag === "div" ||
          tag === "li" ||
          tag === "pre" ||
          tag === "blockquote" ||
          tag === "tr" ||
          /^h[1-6]$/.test(tag);
        if (isBlock && blocks.length && !blocks[blocks.length - 1].endsWith("\n")) {
          blocks.push("\n");
        }
        for (const child of node.childNodes) walk(child);
        if (isBlock && blocks.length && !blocks[blocks.length - 1].endsWith("\n")) {
          blocks.push("\n");
        }
      };
      walk(clone);
      let text = blocks
        .join("")
        .replace(/\r\n?/g, "\n")
        .replace(/[ \t]+\n/g, "\n")
        .replace(/\n{3,}/g, "\n\n")
        .trim();
      // Remove standalone trailing action lines if any escaped class stripping.
      text = text
        .replace(/\n+(?:Copy|Copy code|Edit|Retry|Regenerate|Share|Good response|Bad response|Learn more|Sources)\s*$/i, "")
        .trim();
      return text;
    } catch (_) {
      return String(el.innerText || el.textContent || "").trim();
    }
  }

  function wcCountAttachments(site, names) {
    const box = wcFindComposer(site);
    const root = wcComposerRoot(box) || document.body;
    // Attachment trays often sit in a sibling container directly above `<form>` (e.g., Claude, Gemini, Copilot).
    const scopes = [];
    if (root) {
      scopes.push(root);
      if (root.parentElement && root.parentElement !== document.documentElement) {
        scopes.push(root.parentElement);
      }
    } else if (document.body) {
      scopes.push(document.body);
    }
    const inMessageHistory = (el) =>
      !!el.closest(
        "#messages, [data-message-author-role], [data-message-role], .font-claude-response, model-response, .segment-assistant, .ds-markdown, [data-content='ai-message'], .response-content-markdown"
      );
    let count = 0;
    let uploading = false;
    try {
      const candidates = new Set();
      const selectors = [
        "img[src^='blob:']",
        "img[src^='data:']",
        "[style*='blob:']",
        "[data-testid*='attachment']",
        "[data-testid*='file-preview']",
        "[data-testid*='image-preview']",
        "[class*='attachment']",
        "[class*='file-chip']",
        "[class*='file-preview']",
        "[class*='upload-item']",
        "[data-attachment-name]",
        "[aria-label*='remove' i][aria-label*='file' i]",
        "[aria-label*='remove' i][aria-label*='image' i]",
      ];
      let nameMatches = 0;
      const seenNameEls = new Set();
      for (const scope of scopes) {
        for (const sel of selectors) {
          try {
            for (const el of scope.querySelectorAll(sel)) {
              if (!wcVisible(el) || inMessageHistory(el)) continue;
              if (el.localName === "img") {
                const r = el.getBoundingClientRect();
                if (r.width < 20 || r.height < 20) continue;
              }
              candidates.add(el);
            }
          } catch (_) {}
        }
        if (Array.isArray(names) && names.length) {
          for (const el of scope.querySelectorAll("*")) {
            if (el.children.length > 0 || !wcVisible(el) || inMessageHistory(el) || seenNameEls.has(el)) continue;
            const txt = String(el.textContent || "");
            for (const name of names) {
              if (name && txt.includes(name)) {
                seenNameEls.add(el);
                nameMatches += 1;
                break;
              }
            }
          }
        }
        const spinners = scope.querySelectorAll(
          "[aria-busy='true'], [role='progressbar'], [data-uploading='true'], [data-state='uploading'], [class*='uploading'], [class*='spinner']"
        );
        for (const sp of spinners) {
          if (wcVisible(sp) && !inMessageHistory(sp)) {
            uploading = true;
            break;
          }
        }
      }
      count = candidates.size + nameMatches;
    } catch (_) {}
    return { count, uploading };
  }

  function wcLooksLikeLogin() {
    try {
      const href = String(location.href || "").toLowerCase();
      if (/\/(login|signin|sign-in|auth|oauth|accounts)\b/.test(href)) return true;
      const pw = document.querySelector("input[type='password']");
      if (pw && wcVisible(pw)) return true;
    } catch (_) {}
    return false;
  }

  function webChatProbe(site) {
    const box = wcFindComposer(site);
    const replies = wcReplyElements(site);
    const lastReply = replies.length ? wcCleanReplyText(replies[replies.length - 1]) : "";
    const att = wcCountAttachments(site, []);
    return {
      url: String(location.href || ""),
      ready: !!box,
      draft: wcComposerText(box),
      files: att.count,
      uploading: att.uploading,
      generating: wcIsGenerating(site),
      replies: replies.length,
      reply: lastReply,
      login: !box && wcLooksLikeLogin(),
    };
  }

  function wcRunInMainWorld(fnSource, payload) {
    const marker = "__zendia_wc_" + Math.random().toString(36).slice(2);
    const holder = document.createElement("div");
    holder.id = marker;
    holder.style.display = "none";
    holder.setAttribute("data-payload", JSON.stringify(payload));
    (document.documentElement || document.body).appendChild(holder);
    let ran = false;
    try {
      const s = document.createElement("script");
      s.textContent =
        "(function(){var h=document.getElementById(" +
        JSON.stringify(marker) +
        ");if(!h)return;try{var p=JSON.parse(h.getAttribute('data-payload')||'{}');var res=(" +
        fnSource +
        ")(p);h.setAttribute('data-result',JSON.stringify(res||{ok:true}));}catch(e){h.setAttribute('data-result',JSON.stringify({ok:false,error:String(e)}));}})();";
      (document.head || document.documentElement).appendChild(s);
      s.remove();
      const raw = holder.getAttribute("data-result");
      if (raw) {
        ran = true;
        holder.remove();
        return { ran: true, result: JSON.parse(raw) };
      }
    } catch (_) {}
    holder.remove();
    return { ran, result: null };
  }

  function wcSetTextareaValue(el, value) {
    try {
      const proto = el.localName === "textarea" ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
      const desc = Object.getOwnPropertyDescriptor(proto, "value");
      if (desc && desc.set) desc.set.call(el, value);
      else el.value = value;
    } catch (_) {
      el.value = value;
    }
    try {
      el.selectionStart = value.length;
      el.selectionEnd = value.length;
    } catch (_) {}
    try {
      el.dispatchEvent(new InputEvent("input", { bubbles: true, inputType: "insertFromPaste", data: value }));
    } catch (_) {
      el.dispatchEvent(new Event("input", { bubbles: true }));
    }
    el.dispatchEvent(new Event("change", { bubbles: true }));
  }

  function webChatClear(site) {
    const box = wcFindComposer(site);
    if (!box) return { ok: false, reason: "no_box" };
    try {
      box.focus();
      if (box.localName === "textarea" || box.localName === "input") {
        wcSetTextareaValue(box, "");
      } else {
        const sel = window.getSelection();
        if (sel) {
          const range = document.createRange();
          range.selectNodeContents(box);
          sel.removeAllRanges();
          sel.addRange(range);
        }
        try {
          document.execCommand("delete", false);
        } catch (_) {}
        if (wcComposerText(box)) {
          box.textContent = "";
          box.dispatchEvent(new Event("input", { bubbles: true }));
        }
      }
      return { ok: true };
    } catch (e) {
      return { ok: false, error: String(e) };
    }
  }

  function webChatInsertText(site, text) {
    const box = wcFindComposer(site);
    if (!box) return { ok: false, reason: "no_box" };
    try {
      box.focus();
      if (box.localName === "textarea" || box.localName === "input") {
        // Also run native setter in main world so React/framework value trackers update cleanly.
        const selectors = (wcSiteSpec(site).box || []).concat(WC_GENERIC.box);
        const mw = wcRunInMainWorld(
          function (p) {
            var el = document.activeElement;
            if (!el || (el.localName !== "textarea" && el.localName !== "input")) {
              for (var i = 0; i < p.selectors.length; i++) {
                var c = document.querySelector(p.selectors[i]);
                if (c && (c.localName === "textarea" || c.localName === "input")) {
                  el = c;
                  break;
                }
              }
            }
            if (!el) return { ok: false };
            el.focus();
            var proto = el.localName === "textarea" ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
            var desc = Object.getOwnPropertyDescriptor(proto, "value");
            if (desc && desc.set) desc.set.call(el, p.text);
            else el.value = p.text;
            try {
              el.selectionStart = p.text.length;
              el.selectionEnd = p.text.length;
            } catch (_) {}
            try {
              el.dispatchEvent(new InputEvent("input", { bubbles: true, inputType: "insertFromPaste", data: p.text }));
            } catch (_) {
              el.dispatchEvent(new Event("input", { bubbles: true }));
            }
            el.dispatchEvent(new Event("change", { bubbles: true }));
            return { ok: true, length: (el.value || "").length };
          }.toString(),
          { selectors, text }
        );
        if (!mw.ran || !mw.result || !mw.result.ok) {
          wcSetTextareaValue(box, text);
        }
        return { ok: true, length: wcComposerText(box).length };
      }

      // Contenteditable / ProseMirror / TipTap / Quill: try main-world paste event, then execCommand, then DOM fallback.
      const before = wcComposerText(box);
      const sel = window.getSelection();
      if (sel) {
        const range = document.createRange();
        range.selectNodeContents(box);
        range.collapse(false);
        sel.removeAllRanges();
        sel.addRange(range);
      }
      if (text.length > 3000) {
        wcRunInMainWorld(
          function (p) {
            var el = document.activeElement;
            if (!el) return { ok: false };
            try {
              var dt = new DataTransfer();
              dt.setData("text/plain", p.text);
              var ev = new ClipboardEvent("paste", { bubbles: true, cancelable: true, clipboardData: dt });
              el.dispatchEvent(ev);
              return { ok: true };
            } catch (e) {
              return { ok: false, error: String(e) };
            }
          }.toString(),
          { text }
        );
      }
      if (wcComposerText(box) === before) {
        try {
          document.execCommand("insertText", false, text);
        } catch (_) {}
      }
      if (wcComposerText(box) === before) {
        // Direct paragraph/text-node insertion fallback + input event.
        box.textContent = text;
        try {
          box.dispatchEvent(new InputEvent("input", { bubbles: true, inputType: "insertFromPaste", data: text }));
        } catch (_) {
          box.dispatchEvent(new Event("input", { bubbles: true }));
        }
      }
      return { ok: true, length: wcComposerText(box).length };
    } catch (e) {
      return { ok: false, error: String(e) };
    }
  }

  // Files dropped on a sidebar tab: the page's own upload area takes them. A drop goes where a user's drop would
  // (the drop zone the page shows once a drag enters, else the page itself); when nothing takes it, the page's file
  // input gets them. `how` says which, or is missing when the page has nowhere to upload.
  function pageUploadFiles(files) {
    if (!Array.isArray(files) || !files.length) return { ok: false };
    // Self-contained (only DOM globals): it runs in the page's world, or here when the page's CSP refuses that.
    const upload = function (p) {
        function makeDT(list) {
          var dt = new DataTransfer();
          for (var i = 0; i < list.length; i++) {
            var f = list[i];
            var bin = atob(f.data_base64 || "");
            var bytes = new Uint8Array(bin.length);
            for (var j = 0; j < bin.length; j++) bytes[j] = bin.charCodeAt(j);
            dt.items.add(new File([bytes], f.name || "file", { type: f.mime || "application/octet-stream" }));
          }
          return dt;
        }
        var cx = Math.round((window.innerWidth || 800) / 2);
        var cy = Math.round((window.innerHeight || 600) / 2);
        function fire(target, type, dt) {
          var ev = new DragEvent(type, {
            bubbles: true,
            cancelable: true,
            composed: true,
            clientX: cx,
            clientY: cy,
            dataTransfer: dt,
          });
          target.dispatchEvent(ev);
          return ev;
        }
        var dt = makeDT(p.files);
        var first = document.elementFromPoint(cx, cy) || document.body || document.documentElement;
        fire(first, "dragenter", dt);
        var over = fire(first, "dragover", dt);
        // A page that shows a drop zone once a drag enters (mail, drives) wants the drop on it.
        var zone = document.elementFromPoint(cx, cy) || first;
        if (zone !== first) {
          fire(zone, "dragenter", dt);
          over = fire(zone, "dragover", dt);
        }
        if (over.defaultPrevented) {
          var dropped = fire(zone, "drop", dt);
          if (dropped.defaultPrevented) return { ok: true, how: "drop" };
        } else {
          fire(zone, "dragleave", dt);
        }
        var inputs = Array.prototype.slice.call(document.querySelectorAll("input[type='file']")).filter(function (i) {
          return !i.disabled;
        });
        if (!inputs.length) return { ok: false };
        var allImages = p.files.every(function (f) {
          return String(f.mime || "").indexOf("image/") === 0;
        });
        function score(i) {
          var acc = String(i.getAttribute("accept") || "").toLowerCase();
          var s = 0;
          if (!acc || acc.indexOf("*/*") !== -1) s += 10;
          else if (allImages && acc.indexOf("image") !== -1) s += 10;
          if (p.files.length > 1 && i.multiple) s += 4;
          var r = i.getBoundingClientRect();
          if (r.width > 0 && r.height > 0) s += 2;
          return s;
        }
        inputs.sort(function (a, b) {
          return score(b) - score(a);
        });
        var chosen = inputs[0];
        var chosenDT = p.files.length > 1 && !chosen.multiple ? makeDT([p.files[0]]) : makeDT(p.files);
        try {
          chosen.files = chosenDT.files;
        } catch (_) {
          Object.defineProperty(chosen, "files", { configurable: true, value: chosenDT.files });
        }
        chosen.dispatchEvent(new Event("input", { bubbles: true }));
        chosen.dispatchEvent(new Event("change", { bubbles: true }));
        return { ok: true, how: "input" };
      };
    const mw = wcRunInMainWorld(upload.toString(), { files });
    if (mw.ran && mw.result) return mw.result;
    try {
      return upload({ files });
    } catch (_) {
      return { ok: false };
    }
  }

  function webChatAttach(site, way, files) {
    const box = wcFindComposer(site);
    if (!box || !Array.isArray(files) || !files.length) {
      return { ok: false, attempted: false };
    }
    box.focus();
    const selectors = (wcSiteSpec(site).box || []).concat(WC_GENERIC.box);
    const allImages = files.every(f => String((f && f.mime) || "").toLowerCase().startsWith("image/"));
    const mw = wcRunInMainWorld(
      function (p) {
        function makeDT(fileList) {
          var dt = new DataTransfer();
          for (var i = 0; i < fileList.length; i++) {
            var f = fileList[i];
            var bin = atob(f.data_base64 || "");
            var bytes = new Uint8Array(bin.length);
            for (var j = 0; j < bin.length; j++) bytes[j] = bin.charCodeAt(j);
            var file = new File([bytes], f.name || "file", {
              type: f.mime || "application/octet-stream",
              lastModified: Date.now(),
            });
            dt.items.add(file);
          }
          return dt;
        }
        function pickFileInput(root, wantImage, multi) {
          var scoped = root ? Array.from(root.querySelectorAll("input[type='file']")) : [];
          var all = Array.from(document.querySelectorAll("input[type='file']"));
          var pools = scoped.length ? [scoped, all] : [all];
          for (var pi = 0; pi < pools.length; pi++) {
            var list = pools[pi];
            if (!list.length) continue;
            var scored = list
              .map(function (inp, idx) {
                var acc = String(inp.getAttribute("accept") || "").trim().toLowerCase();
                var score = 0;
                if (wantImage) {
                  if (!acc || acc.indexOf("*/*") !== -1 || acc.indexOf("image") !== -1) score += 10;
                } else {
                  if (!acc || acc.indexOf("*/*") !== -1) score += 12;
                  else if (acc.indexOf("image") === -1) score += 8;
                  else score += 1;
                }
                if (multi && inp.multiple) score += 4;
                return { inp: inp, score: score, idx: idx };
              })
              .sort(function (a, b) {
                return b.score - a.score || a.idx - b.idx;
              });
            if (scored.length) return scored[0].inp;
          }
          return null;
        }
        var box = document.activeElement;
        if (!box || box === document.body) {
          for (var s = 0; s < p.selectors.length; s++) {
            var cand = document.querySelector(p.selectors[s]);
            if (cand) {
              box = cand;
              break;
            }
          }
        }
        if (!box) return { ok: false, attempted: false };
        var dt = makeDT(p.files);
        if (p.way === "paste") {
          box.focus();
          var ev = new ClipboardEvent("paste", { bubbles: true, cancelable: true, composed: true, clipboardData: dt });
          box.dispatchEvent(ev);
          return { ok: true, attempted: true, default_prevented: !!ev.defaultPrevented };
        }
        if (p.way === "input") {
          var scope =
            box.closest("form") ||
            box.closest("[data-testid*='composer'], [class*='composer'], [class*='chat-input'], footer, main") ||
            box.parentElement;
          var chosen = pickFileInput(scope, p.allImages, p.files.length > 1);
          if (!chosen) return { ok: false, attempted: false };
          try {
            chosen.files = dt.files;
          } catch (_) {
            Object.defineProperty(chosen, "files", { configurable: true, value: dt.files });
          }
          chosen.dispatchEvent(new Event("input", { bubbles: true }));
          chosen.dispatchEvent(new Event("change", { bubbles: true }));
          return { ok: true, attempted: true };
        }
        if (p.way === "drop") {
          var target = box.closest("form") || box;
          for (var k = 0; k < 3; k++) {
            var type = k === 0 ? "dragenter" : k === 1 ? "dragover" : "drop";
            var dev = new DragEvent(type, { bubbles: true, cancelable: true, composed: true, dataTransfer: dt });
            target.dispatchEvent(dev);
          }
          return { ok: true, attempted: true };
        }
        return { ok: false, attempted: false };
      }.toString(),
      { selectors, way, files, allImages }
    );
    if (mw.ran && mw.result) return mw.result;
    // CSP fallback in isolated world.
    try {
      const dt = new DataTransfer();
      for (const f of files) {
        const bin = atob(f.data_base64 || "");
        const bytes = new Uint8Array(bin.length);
        for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
        dt.items.add(new File([bytes], f.name || "file", { type: f.mime || "application/octet-stream" }));
      }
      if (way === "paste") {
        const ev = new ClipboardEvent("paste", { bubbles: true, cancelable: true, composed: true, clipboardData: dt });
        box.dispatchEvent(ev);
        return { ok: true, attempted: true, default_prevented: !!ev.defaultPrevented };
      }
      if (way === "input") {
        const scope = wcComposerRoot(box);
        const scoped = scope ? Array.from(scope.querySelectorAll("input[type='file']")) : [];
        const all = Array.from(document.querySelectorAll("input[type='file']"));
        const pool = scoped.length ? scoped : all;
        const chosen = allImages
          ? pool.find(i => !i.accept || /image|\*/i.test(i.accept)) || pool[0]
          : pool.find(i => !i.accept || /\*\/\*/.test(i.accept)) || pool.find(i => !/image/i.test(i.accept)) || pool[0];
        if (!chosen) return { ok: false, attempted: false };
        chosen.files = dt.files;
        chosen.dispatchEvent(new Event("input", { bubbles: true }));
        chosen.dispatchEvent(new Event("change", { bubbles: true }));
        return { ok: true, attempted: true };
      }
      if (way === "drop") {
        const target = box.closest("form") || box;
        for (const t of ["dragenter", "dragover", "drop"]) {
          target.dispatchEvent(new DragEvent(t, { bubbles: true, cancelable: true, composed: true, dataTransfer: dt }));
        }
        return { ok: true, attempted: true };
      }
    } catch (e) {
      return { ok: false, attempted: false, error: String(e) };
    }
    return { ok: false, attempted: false };
  }

  function webChatAttachmentsCount(site, names) {
    return wcCountAttachments(site, names);
  }

  function webChatSendButton(site) {
    const box = wcFindComposer(site);
    const btn = wcFindSendButton(site, box);
    const boxRect = box ? box.getBoundingClientRect() : null;
    const composerX = boxRect ? Math.round(boxRect.left + boxRect.width / 2) : null;
    const composerY = boxRect ? Math.round(boxRect.top + boxRect.height / 2) : null;
    if (!btn) {
      return {
        found: false,
        enabled: false,
        x: null,
        y: null,
        composer_x: composerX,
        composer_y: composerY,
        has_stop: wcIsGenerating(site),
      };
    }
    const r = btn.getBoundingClientRect();
    return {
      found: true,
      enabled: !wcIsDisabled(btn),
      x: Math.round(r.left + r.width / 2),
      y: Math.round(r.top + r.height / 2),
      composer_x: composerX,
      composer_y: composerY,
      has_stop: wcIsGenerating(site),
    };
  }

  function webChatFocusComposer(site) {
    const box = wcFindComposer(site);
    if (!box) return { ok: false };
    try {
      box.focus();
      const r = box.getBoundingClientRect();
      return { ok: true, x: Math.round(r.left + r.width / 2), y: Math.round(r.top + r.height / 2) };
    } catch (e) {
      return { ok: false, error: String(e) };
    }
  }

  function wcFindEditable(el) {
    if (!el || el.nodeType !== 1) return null;
    if (el.localName === "textarea" && !el.readOnly && !el.disabled) return el;
    if (
      el.localName === "input" &&
      !el.readOnly &&
      !el.disabled &&
      /^(text|search|url|email|tel|)$/i.test(el.type || "")
    ) {
      return el;
    }
    const ce = el.closest && el.closest("[contenteditable='true']");
    if (ce && ce.isContentEditable) return ce;
    return null;
  }

  function wcAppendEditableText(el, addition) {
    if (!el || !addition) return false;
    try {
      el.focus();
      if (el.localName === "textarea" || el.localName === "input") {
        const cur = String(el.value || "");
        const start = typeof el.selectionStart === "number" ? el.selectionStart : cur.length;
        const end = typeof el.selectionEnd === "number" ? el.selectionEnd : cur.length;
        const next = cur.slice(0, start) + addition + cur.slice(end);
        wcSetTextareaValue(el, next);
        try {
          el.selectionStart = start + addition.length;
          el.selectionEnd = start + addition.length;
        } catch (_) {}
        return true;
      }
      const before = wcComposerText(el);
      const sel = window.getSelection();
      if (sel) {
        const range = document.createRange();
        range.selectNodeContents(el);
        range.collapse(false);
        sel.removeAllRanges();
        sel.addRange(range);
      }
      try {
        document.execCommand("insertText", false, addition);
      } catch (_) {}
      if (wcComposerText(el) === before) {
        el.appendChild(document.createTextNode(addition));
        try {
          el.dispatchEvent(new InputEvent("input", { bubbles: true, inputType: "insertFromDrop", data: addition }));
        } catch (_) {
          el.dispatchEvent(new Event("input", { bubbles: true }));
        }
      }
      return true;
    } catch (_) {
      return false;
    }
  }

  function webChatDropData(site, text, urls, title, x, y) {
    const plainText = text != null && text.length ? text : urls.join("\n");
    if (!plainText) return { ok: false, prevented: false, inserted: false };
    const hasCoords = typeof x === "number" && typeof y === "number";
    const hit = hasCoords ? document.elementFromPoint(x, y) : null;
    const composer = wcFindComposer(site);
    const target = hit || composer || document.body || document.documentElement;
    if (!target) return { ok: false, prevented: false, inserted: false };

    const escHtml = s =>
      String(s).replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
    const html = urls.length
      ? '<a href="' + escHtml(urls[0]) + '">' + escHtml(title || urls[0]) + "</a>"
      : null;
    const uriList = urls.length ? urls.join("\r\n") : null;
    const selectors = (wcSiteSpec(site).box || []).concat(WC_GENERIC.box);

    const mw = wcRunInMainWorld(
      function (p) {
        var el = p.hasCoords ? document.elementFromPoint(p.x, p.y) : null;
        if (!el) {
          for (var i = 0; i < p.selectors.length; i++) {
            var c = document.querySelector(p.selectors[i]);
            if (c) {
              el = c;
              break;
            }
          }
        }
        el = el || document.body || document.documentElement;
        if (!el) return { ok: false, prevented: false };
        var dt = new DataTransfer();
        if (p.uriList) dt.setData("text/uri-list", p.uriList);
        if (p.html) dt.setData("text/html", p.html);
        dt.setData("text/plain", p.plainText);
        var cx = p.hasCoords ? p.x : 0;
        var cy = p.hasCoords ? p.y : 0;
        el.dispatchEvent(new DragEvent("dragenter", { bubbles: true, cancelable: true, composed: true, clientX: cx, clientY: cy, dataTransfer: dt }));
        el.dispatchEvent(new DragEvent("dragover", { bubbles: true, cancelable: true, composed: true, clientX: cx, clientY: cy, dataTransfer: dt }));
        var dropEv = new DragEvent("drop", { bubbles: true, cancelable: true, composed: true, clientX: cx, clientY: cy, dataTransfer: dt });
        el.dispatchEvent(dropEv);
        return { ok: true, prevented: !!dropEv.defaultPrevented };
      }.toString(),
      {
        hasCoords,
        x: hasCoords ? x : 0,
        y: hasCoords ? y : 0,
        plainText,
        uriList,
        html,
        selectors,
      }
    );

    let prevented = mw.ran && mw.result ? !!mw.result.prevented : false;
    if (!mw.ran) {
      try {
        const dt = new DataTransfer();
        if (uriList) dt.setData("text/uri-list", uriList);
        if (html) dt.setData("text/html", html);
        dt.setData("text/plain", plainText);
        const cx = hasCoords ? x : 0;
        const cy = hasCoords ? y : 0;
        target.dispatchEvent(new DragEvent("dragenter", { bubbles: true, cancelable: true, composed: true, clientX: cx, clientY: cy, dataTransfer: dt }));
        target.dispatchEvent(new DragEvent("dragover", { bubbles: true, cancelable: true, composed: true, clientX: cx, clientY: cy, dataTransfer: dt }));
        const dropEv = new DragEvent("drop", { bubbles: true, cancelable: true, composed: true, clientX: cx, clientY: cy, dataTransfer: dt });
        target.dispatchEvent(dropEv);
        prevented = !!dropEv.defaultPrevented;
      } catch (_) {}
    }

    let inserted = false;
    if (!prevented) {
      const editable = wcFindEditable(target) || (!hasCoords ? wcFindEditable(composer) : null);
      if (editable) {
        inserted = wcAppendEditableText(editable, plainText);
      }
    }
    return { ok: true, prevented, inserted };
  }

  // --- Tab-side gatherers ---

  function wcSurroundingContext(node) {
    let cur = node && node.nodeType === 1 ? node : node && node.parentElement;
    while (cur && cur !== document.body && cur !== document.documentElement) {
      const tag = cur.localName;
      if (tag === "p" || tag === "li" || tag === "blockquote" || tag === "td" || tag === "article" || tag === "section" || tag === "div") {
        const txt = String(cur.innerText || cur.textContent || "").replace(/\s+/g, " ").trim();
        if (txt.length >= 24) return txt.slice(0, 1500);
      }
      cur = cur.parentElement;
    }
    return "";
  }

  function webChatSelection(remember) {
    const title = String(document.title || "").trim();
    const url = String(location.href || "");
    const active = document.activeElement;
    if (
      active &&
      (active.localName === "textarea" ||
        (active.localName === "input" && /^(text|search|email|url|tel|password|)$/i.test(active.type || "")))
    ) {
      const start = Number(active.selectionStart ?? 0);
      const end = Number(active.selectionEnd ?? 0);
      const val = String(active.value || "");
      const selected = end > start ? val.slice(start, end) : "";
      if (selected.trim()) {
        if (remember && !active.readOnly && !active.disabled) {
          webchatTarget = { kind: "field", el: active, start, end };
        }
        return {
          text: selected,
          context: val.slice(Math.max(0, start - 300), Math.min(val.length, end + 300)),
          editable: !active.readOnly && !active.disabled,
          title,
          url,
        };
      }
    }

    const sel = window.getSelection();
    const text = sel ? String(sel.toString() || "") : "";
    if (!text.trim() || !sel || sel.rangeCount === 0) {
      return { text: "", context: "", editable: false, title, url };
    }
    const range = sel.getRangeAt(0);
    const anchorEl =
      range.commonAncestorContainer.nodeType === 1
        ? range.commonAncestorContainer
        : range.commonAncestorContainer.parentElement;
    const ceHost = anchorEl && anchorEl.closest ? anchorEl.closest("[contenteditable='true'], [contenteditable='']") : null;
    const editable = !!(ceHost && ceHost.isContentEditable);
    if (remember && editable) {
      webchatTarget = { kind: "range", host: ceHost, range: range.cloneRange() };
    }
    return {
      text,
      context: wcSurroundingContext(anchorEl),
      editable,
      title,
      url,
    };
  }

  function webChatHasTarget() {
    if (!webchatTarget) return { ok: false };
    if (webchatTarget.kind === "field") {
      return { ok: !!(webchatTarget.el && webchatTarget.el.isConnected && !webchatTarget.el.readOnly && !webchatTarget.el.disabled) };
    }
    return { ok: !!(webchatTarget.host && webchatTarget.host.isConnected && webchatTarget.range) };
  }

  function webChatReplace(text) {
    const check = webChatHasTarget();
    if (!check.ok || !webchatTarget) {
      return { ok: false, reason: "no_target" };
    }
    try {
      if (webchatTarget.kind === "field") {
        const el = webchatTarget.el;
        const val = String(el.value || "");
        const start = Math.max(0, Math.min(webchatTarget.start, val.length));
        const end = Math.max(start, Math.min(webchatTarget.end, val.length));
        el.focus();
        const nextVal = val.slice(0, start) + text + val.slice(end);
        const proto = el.localName === "textarea" ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
        const desc = Object.getOwnPropertyDescriptor(proto, "value");
        if (desc && desc.set) desc.set.call(el, nextVal);
        else el.value = nextVal;
        const newEnd = start + text.length;
        try {
          el.selectionStart = start;
          el.selectionEnd = newEnd;
        } catch (_) {}
        webchatTarget.start = start;
        webchatTarget.end = newEnd;
        try {
          el.dispatchEvent(new InputEvent("input", { bubbles: true, inputType: "insertReplacementText", data: text }));
        } catch (_) {
          el.dispatchEvent(new Event("input", { bubbles: true }));
        }
        el.dispatchEvent(new Event("change", { bubbles: true }));
        return { ok: true };
      }
      const host = webchatTarget.host;
      host.focus();
      const sel = window.getSelection();
      if (sel) {
        sel.removeAllRanges();
        sel.addRange(webchatTarget.range);
      }
      let replaced = false;
      try {
        replaced = document.execCommand("insertText", false, text);
      } catch (_) {}
      if (!replaced) {
        const r = webchatTarget.range;
        r.deleteContents();
        const node = document.createTextNode(text);
        r.insertNode(node);
        const nextRange = document.createRange();
        nextRange.selectNodeContents(node);
        webchatTarget.range = nextRange;
        host.dispatchEvent(new Event("input", { bubbles: true }));
      } else if (sel && sel.rangeCount > 0) {
        webchatTarget.range = sel.getRangeAt(0).cloneRange();
      }
      return { ok: true };
    } catch (e) {
      return { ok: false, error: String(e) };
    }
  }

  function wcExtractYouTube() {
    const parts = [];
    const title =
      (document.querySelector("h1.ytd-watch-metadata, h1.title, meta[name='title']") &&
        (document.querySelector("h1.ytd-watch-metadata, h1.title")?.innerText ||
          document.querySelector("meta[name='title']")?.content)) ||
      document.title;
    const descEl = document.querySelector(
      "#description-inline-expander, ytd-text-inline-expander, #description, meta[name='description']"
    );
    const desc = descEl ? (descEl.innerText || descEl.content || "").trim() : "";
    if (desc) parts.push("Description:\n" + desc);
    const segments = Array.from(document.querySelectorAll("ytd-transcript-segment-renderer"));
    if (segments.length) {
      const lines = segments
        .map(seg => String(seg.innerText || "").replace(/\s+/g, " ").trim())
        .filter(Boolean);
      if (lines.length) parts.push("Transcript:\n" + lines.join("\n"));
    }
    return { title: String(title || "").trim(), text: parts.join("\n\n") };
  }

  function wcCleanArticleText(root) {
    if (!root) return "";
    const clone = root.cloneNode(true);
    for (const bad of clone.querySelectorAll(
      "script, style, noscript, svg, template, iframe, nav, footer, aside, [aria-hidden='true'], [role='navigation'], [role='banner'], [role='contentinfo']"
    )) {
      bad.remove();
    }
    const out = [];
    const walk = node => {
      if (!node) return;
      if (node.nodeType === 3) {
        const s = (node.nodeValue || "").replace(/\s+/g, " ");
        if (s.trim()) out.push(s);
        return;
      }
      if (node.nodeType !== 1) return;
      const tag = node.localName;
      if (/^h[1-6]$/.test(tag)) {
        const level = Number(tag[1]);
        const heading = String(node.textContent || "").replace(/\s+/g, " ").trim();
        if (heading) out.push("\n\n" + "#".repeat(level) + " " + heading + "\n\n");
        return;
      }
      if (tag === "br") {
        out.push("\n");
        return;
      }
      const block = tag === "p" || tag === "li" || tag === "blockquote" || tag === "pre" || tag === "tr" || tag === "div";
      if (block) out.push("\n");
      for (const ch of node.childNodes) walk(ch);
      if (block) out.push("\n");
    };
    walk(clone);
    return out
      .join("")
      .replace(/[ \t]+\n/g, "\n")
      .replace(/\n{3,}/g, "\n\n")
      .trim();
  }

  function webChatPage() {
    const url = String(location.href || "");
    let title = String(document.title || "").trim();
    if (/youtube\.com\/watch/i.test(url)) {
      const yt = wcExtractYouTube();
      if (yt.title) title = yt.title;
      if (yt.text.length >= 40) {
        return { title, url, text: yt.text };
      }
    }
    let text = "";
    const article =
      document.querySelector("article") ||
      document.querySelector("main") ||
      document.querySelector("[role='main']");
    if (article) {
      text = wcCleanArticleText(article);
    }
    if (text.length < 120 && document.body) {
      text = wcCleanArticleText(document.body);
    }
    if (!text && document.body) {
      text = String(document.body.innerText || document.body.textContent || "").trim();
    }
    return { title, url, text };
  }

  function wcDrawElementToBase64(el) {
    try {
      const tag = el.localName;
      let w = 0;
      let h = 0;
      if (tag === "img") {
        w = el.naturalWidth || Math.round(el.getBoundingClientRect().width);
        h = el.naturalHeight || Math.round(el.getBoundingClientRect().height);
      } else if (tag === "video") {
        w = el.videoWidth || Math.round(el.getBoundingClientRect().width);
        h = el.videoHeight || Math.round(el.getBoundingClientRect().height);
      } else if (tag === "canvas") {
        w = el.width || Math.round(el.getBoundingClientRect().width);
        h = el.height || Math.round(el.getBoundingClientRect().height);
      } else {
        return null;
      }
      if (w <= 0 || h <= 0) return null;
      const scale = Math.min(1, WC_MAX_SIDE / Math.max(w, h));
      const dw = Math.max(1, Math.round(w * scale));
      const dh = Math.max(1, Math.round(h * scale));
      const canvas = document.createElement("canvas");
      canvas.width = dw;
      canvas.height = dh;
      const ctx = canvas.getContext("2d");
      if (!ctx) return null;
      ctx.drawImage(el, 0, 0, dw, dh);
      let dataUrl = canvas.toDataURL("image/png");
      let mime = "image/png";
      let ext = "png";
      if (dataUrl.length * 0.75 > WC_MAX_IMAGE_BYTES) {
        dataUrl = canvas.toDataURL("image/jpeg", 0.88);
        mime = "image/jpeg";
        ext = "jpg";
      }
      const comma = dataUrl.indexOf(",");
      if (comma < 0) return null;
      return { data_base64: dataUrl.slice(comma + 1), mime, ext };
    } catch (_) {
      return null;
    }
  }

  function wcCollectScreenMedia() {
    const vw = window.innerWidth || document.documentElement.clientWidth || 0;
    const vh = window.innerHeight || document.documentElement.clientHeight || 0;
    const found = [];
    for (const el of document.querySelectorAll("img, video, canvas, svg")) {
      if (!wcVisible(el)) continue;
      if (el.closest("[data-zendia-webchat-marks]")) continue;
      const r = el.getBoundingClientRect();
      if (r.width < WC_MIN_IMAGE || r.height < WC_MIN_IMAGE) continue;
      if (r.right <= 0 || r.bottom <= 0 || r.left >= vw || r.top >= vh) continue;
      if (el.localName === "img" && el.complete && el.naturalWidth === 0) continue;
      found.push({ el, rect: r });
      if (found.length >= WC_MAX_MARKS) break;
    }
    return found;
  }

  function webChatUnmarkImages() {
    const existing = document.querySelector("[data-zendia-webchat-marks]");
    if (existing) existing.remove();
    return { ok: true };
  }

  function webChatMarkImages() {
    webChatUnmarkImages();
    webchatImageMarks.clear();
    const media = wcCollectScreenMedia();
    if (!media.length) return { count: 0, items: [] };
    const host = document.createElement("div");
    host.setAttribute("data-zendia-webchat-marks", "1");
    host.style.cssText =
      "position:fixed;inset:0;pointer-events:none;z-index:2147483647;font-family:system-ui,-apple-system,sans-serif;";
    const items = [];
    for (let i = 0; i < media.length && i < WC_MARK_KEYS.length; i++) {
      const key = WC_MARK_KEYS[i];
      const { el, rect } = media[i];
      webchatImageMarks.set(key, el);
      const badge = document.createElement("div");
      badge.textContent = key.toUpperCase();
      badge.style.cssText =
        "position:fixed;left:" +
        Math.max(4, Math.round(rect.left + 6)) +
        "px;top:" +
        Math.max(4, Math.round(rect.top + 6)) +
        "px;padding:3px 7px;border-radius:8px;background:rgba(16,18,24,0.88);color:#fff;border:1px solid rgba(255,255,255,0.28);font-size:12px;font-weight:700;letter-spacing:0.04em;box-shadow:0 4px 12px rgba(0,0,0,0.35);";
      host.appendChild(badge);
      const src = el.currentSrc || el.src || "";
      const alt = (el.getAttribute && (el.getAttribute("alt") || el.getAttribute("aria-label"))) || "";
      items.push({
        mark: key,
        label: alt || (el.localName === "video" ? "Video frame" : el.localName.toUpperCase() + " (" + Math.round(rect.width) + "×" + Math.round(rect.height) + ")"),
        src,
        video: el.localName === "video",
        width: Math.round(rect.width),
        height: Math.round(rect.height),
      });
    }
    (document.documentElement || document.body).appendChild(host);
    return { count: items.length, items };
  }

  function webChatImage(clickX, clickY, mark, srcHint) {
    let el = null;
    if (mark && webchatImageMarks.has(mark)) {
      el = webchatImageMarks.get(mark);
    }
    webChatUnmarkImages();
    if (!el && typeof clickX === "number" && typeof clickY === "number") {
      try {
        const stack = document.elementsFromPoint(clickX, clickY) || [];
        for (const cand of stack) {
          if (cand.localName === "img" || cand.localName === "video" || cand.localName === "canvas" || cand.localName === "svg") {
            el = cand;
            break;
          }
          const inner = cand.querySelector && cand.querySelector("img, video, canvas");
          if (inner && wcVisible(inner)) {
            const r = inner.getBoundingClientRect();
            if (clickX >= r.left && clickX <= r.right && clickY >= r.top && clickY <= r.bottom) {
              el = inner;
              break;
            }
          }
        }
      } catch (_) {}
    }
    if (!el && srcHint === "zendia:playing-video") {
      // The video a media card stands for: the one playing (the largest, if several), else the largest shown.
      let bestScore = -1;
      for (const cand of document.querySelectorAll("video")) {
        if (cand.readyState < 2) continue;
        const r = cand.getBoundingClientRect();
        const score = (!cand.paused && !cand.ended ? 1e12 : 0) + Math.max(0, r.width) * Math.max(0, r.height);
        if (score > bestScore) {
          bestScore = score;
          el = cand;
        }
      }
      srcHint = "";
    }
    if (!el && srcHint) {
      for (const cand of document.querySelectorAll("img, video")) {
        if (cand.currentSrc === srcHint || cand.src === srcHint) {
          el = cand;
          break;
        }
      }
    }
    const title = String(document.title || "").trim();
    const url = String(location.href || "");
    if (!el) {
      return { found: false, src: srcHint || "", title, url };
    }
    const r = el.getBoundingClientRect();
    const drawn = wcDrawElementToBase64(el);
    const src = el.currentSrc || el.src || srcHint || "";
    const alt = (el.getAttribute && (el.getAttribute("alt") || el.getAttribute("aria-label"))) || "";
    const isVideo = el.localName === "video";
    const name = isVideo ? "video-frame." + ((drawn && drawn.ext) || "png") : "image." + ((drawn && drawn.ext) || "png");
    return {
      found: true,
      src,
      alt,
      video: isVideo,
      name,
      mime: drawn ? drawn.mime : "image/png",
      data_base64: drawn ? drawn.data_base64 : null,
      time: isVideo && Number.isFinite(el.currentTime) ? el.currentTime : null,
      rect: { x: r.left, y: r.top, width: r.width, height: r.height },
      view: {
        width: window.innerWidth || document.documentElement.clientWidth || 1,
        height: window.innerHeight || document.documentElement.clientHeight || 1,
      },
      title,
      url,
    };
  }

  // The top page only (an isolated world's window wrappers do not compare equal, so ask the browser).
  if (docInfo().top !== false) {
    const scheduleMediaFrame = fn => {
      if (typeof requestAnimationFrame === "function") {
        requestAnimationFrame(fn);
      } else {
        fn();
      }
    };
    const onMove = event => {
      if (document.pointerLockElement || document.fullscreenElement) return;
      mediaPointer = { x: event.clientX, y: event.clientY };
      if (!mediaFrame) {
        mediaFrame = setTimeout(() => scheduleMediaFrame(mediaCheck), 80);
      }
    };
    if ("PointerEvent" in window) {
      document.addEventListener("pointermove", onMove, { capture: true, passive: true });
    } else {
      document.addEventListener("mousemove", onMove, { capture: true, passive: true });
    }
    document.addEventListener(
      "scroll",
      () => {
        if (mediaHovered && !mediaFrame) {
          mediaFrame = setTimeout(() => {
            scheduleMediaFrame(() => {
              mediaFrame = 0;
              const again = mediaPointer && mediaUnder(mediaPointer.x, mediaPointer.y);
              if (again) mediaReport(again);
              else mediaLeave();
            });
          }, 80);
        }
      },
      { capture: true, passive: true }
    );
    document.addEventListener("pointerleave", () => {
      mediaPointer = null;
      clearTimeout(mediaLeaveTimer);
      mediaLeaveTimer = setTimeout(() => {
        mediaLeaveTimer = 0;
        mediaLeave();
      }, 700);
    });
    document.addEventListener("fullscreenchange", () => document.fullscreenElement && mediaLeave());
    document.addEventListener("pointerlockchange", () => document.pointerLockElement && mediaLeave());
    window.addEventListener("pagehide", mediaLeave);
  }
})();
