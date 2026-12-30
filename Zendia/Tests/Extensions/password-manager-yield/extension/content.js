(() => {
  let mode = "plain";
  let controlHost = null;
  let popoverHost = null;
  let lateHost = null;
  let openTimer = 0;

  function teardownOverlays() {
    if (openTimer) {
      clearTimeout(openTimer);
      openTimer = 0;
    }
    if (popoverHost) {
      try {
        popoverHost.hidePopover();
      } catch (_) {}
      popoverHost.remove();
      popoverHost = null;
    }
    if (controlHost) {
      controlHost.remove();
      controlHost = null;
    }
    if (lateHost) {
      lateHost.remove();
      lateHost = null;
    }
  }

  function mountControlAndPopover(input) {
    teardownOverlays();
    const r = input.getBoundingClientRect();

    // Inline icon inside the input's right edge (closed shadow root, max z-index).
    controlHost = document.createElement("x-pass-control");
    controlHost.style.cssText = "all:initial;position:fixed;left:0;top:0;width:0;height:0;z-index:2147483647;";
    const ctrlShadow = controlHost.attachShadow({ mode: "closed" });
    const btn = document.createElement("div");
    btn.style.cssText =
      `position:fixed;left:${Math.round(r.right - 34)}px;top:${Math.round(r.top + (r.height - 24) / 2)}px;` +
      "width:24px;height:24px;background:#6d4aff;border-radius:6px;z-index:2147483647;";
    ctrlShadow.appendChild(btn);
    document.documentElement.appendChild(controlHost);

    // Top-layer popover dropdown root (closed shadow root), opened asynchronously on focus.
    popoverHost = document.createElement("x-pass-root");
    popoverHost.setAttribute("popover", "manual");
    popoverHost.style.cssText =
      "all:initial;position:fixed;inset:0;width:0;height:0;overflow:visible;border:0;padding:0;margin:0;background:transparent;";
    const popShadow = popoverHost.attachShadow({ mode: "closed" });
    const box = document.createElement("div");
    box.textContent = "Mock Password Manager Dropdown";
    box.style.cssText =
      `position:fixed;left:${Math.round(r.left)}px;top:${Math.round(r.bottom + 4)}px;` +
      `width:${Math.round(r.width)}px;height:140px;background:#1f1b2e;color:#fff;padding:12px;` +
      "border-radius:10px;box-sizing:border-box;z-index:2147483647;font:14px sans-serif;";
    popShadow.appendChild(box);
    document.documentElement.appendChild(popoverHost);
  }

  function mountLateOverlay(input) {
    if (lateHost) lateHost.remove();
    const r = input.getBoundingClientRect();
    lateHost = document.createElement("x-pass-late");
    lateHost.style.cssText = "all:initial;position:fixed;left:0;top:0;width:0;height:0;z-index:2147483647;";
    const shadow = lateHost.attachShadow({ mode: "closed" });
    const box = document.createElement("div");
    box.textContent = "Late Password Manager Overlay";
    box.style.cssText =
      `position:fixed;left:${Math.round(r.left)}px;top:${Math.round(r.bottom + 4)}px;` +
      `width:${Math.round(r.width)}px;height:140px;background:#16382c;color:#fff;padding:12px;` +
      "border-radius:10px;box-sizing:border-box;z-index:2147483647;font:14px sans-serif;";
    shadow.appendChild(box);
    document.documentElement.appendChild(lateHost);
  }

  document.addEventListener(
    "focusin",
    (e) => {
      const target = e.target;
      if (!target || target.id !== "username") return;
      if (openTimer) {
        clearTimeout(openTimer);
        openTimer = 0;
      }
      if (mode === "overlay" && popoverHost) {
        // Simulate async service-worker vault lookup (~90ms).
        openTimer = setTimeout(() => {
          openTimer = 0;
          if (popoverHost && document.activeElement === target) {
            try {
              popoverHost.showPopover();
            } catch (_) {}
          }
        }, 90);
      } else if (mode === "late_overlay") {
        // Simulate a slow extension opening its overlay AFTER Zendia's dropdown is already visible.
        openTimer = setTimeout(() => {
          openTimer = 0;
          if (document.activeElement === target) {
            mountLateOverlay(target);
          }
        }, 350);
      }
    },
    true
  );

  document.addEventListener(
    "focusout",
    (e) => {
      if (!e.target || e.target.id !== "username") return;
      if (openTimer) {
        clearTimeout(openTimer);
        openTimer = 0;
      }
      if (popoverHost) {
        try {
          popoverHost.hidePopover();
        } catch (_) {}
      }
      if (lateHost) {
        lateHost.remove();
        lateHost = null;
      }
    },
    true
  );

  window.addEventListener("message", async (e) => {
    if (e.source !== window || !e.data || typeof e.data !== "object") return;
    if (e.data.type === "ztest-mode") {
      mode = e.data.mode || "plain";
      const input = document.getElementById("username");
      if (mode === "overlay" && input) {
        mountControlAndPopover(input);
      } else {
        teardownOverlays();
      }
      window.postMessage({ type: "ztest-mode-ack", mode }, "*");
    } else if (e.data.type === "ztest-privacy") {
      const res = await chrome.runtime.sendMessage({
        type: "set-privacy",
        autofillEnabled: e.data.autofillEnabled,
        passwordSavingEnabled: e.data.passwordSavingEnabled,
      });
      window.postMessage({ type: "ztest-privacy-ack", ok: !!(res && res.ok), error: res && res.error }, "*");
    }
  });

  document.documentElement.dataset.pmReady = "1";
})();
