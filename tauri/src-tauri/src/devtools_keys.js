// Electron's `before-input-event` toggle, which `devtools_keys_script` in shell.rs
// injects into the page (without the export), called with whether this is macOS.
// Settings' bookmark key picker takes F12 while it listens, focused or not.
export default function devtoolsKeys(mac) {
  const toggle = () => window.__TAURI_INTERNALS__.invoke("plugin:webview|internal_toggle_devtools");
  window.addEventListener(
    "keydown",
    (event) => {
      const picking = document.querySelector("[data-key-capture]") !== null;
      const opens =
        event.key === "F12" ||
        (mac && event.ctrlKey && event.shiftKey && event.key.toLowerCase() === "i");
      if (!picking && opens) toggle();
      else if (mac && event.metaKey && event.altKey && event.code === "KeyI") {
        event.stopImmediatePropagation();
      }
    },
    true,
  );
}
