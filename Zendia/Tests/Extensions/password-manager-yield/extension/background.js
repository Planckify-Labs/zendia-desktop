chrome.runtime.onMessage.addListener((msg, _sender, sendResponse) => {
  if (!msg || msg.type !== "set-privacy") return false;
  (async () => {
    try {
      const update = async (setting, value) => {
        if (value === undefined) return;
        if (value === null) {
          await setting.clear({});
        } else {
          await setting.set({ value });
        }
      };
      await update(chrome.privacy.services.autofillEnabled, msg.autofillEnabled);
      await update(chrome.privacy.services.passwordSavingEnabled, msg.passwordSavingEnabled);
      sendResponse({ ok: true });
    } catch (e) {
      sendResponse({ ok: false, error: String(e) });
    }
  })();
  return true;
});
