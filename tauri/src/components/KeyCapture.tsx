import { createSignal } from "solid-js";
import { heldLabel, keyFromPress, keyLabel } from "../lib/bookmarkKey";

// A key picker: shows the key, and once clicked takes the next key pressed,
// with any of Ctrl, Alt and Shift held. Escape or clicking away leaves the key
// as it was. While it listens it takes every key, F12 included (the devtools
// script in shell.rs steps aside for `data-key-capture`).

export default function KeyCapture(props: {
  value: string;
  onChange: (key: string) => void;
  mac: boolean;
  class?: string;
  "aria-label"?: string;
}) {
  const [listening, setListening] = createSignal(false);
  // The modifiers held so far, as the box shows them
  const [held, setHeld] = createSignal<string | null>(null);

  // The key just picked, whose release must not reach the button: a Space
  // coming up would click it and start listening again
  let picked: string | null = null;

  const stop = () => {
    setListening(false);
    setHeld(null);
  };

  const onKey = (e: KeyboardEvent) => {
    if (!listening()) {
      if (e.type === "keyup") {
        if (e.code === picked) e.preventDefault();
        picked = null;
      }
      return;
    }
    e.preventDefault();
    e.stopPropagation();
    if (e.type === "keydown" && e.code === "Escape" && !e.ctrlKey && !e.altKey && !e.shiftKey) {
      stop();
      return;
    }
    // Windows sends Print Screen only as it comes up
    if (e.type === "keyup" && e.code !== "PrintScreen") {
      setHeld(e.ctrlKey || e.altKey || e.shiftKey ? heldLabel(e, props.mac) : null);
      return;
    }
    const key = keyFromPress(e);
    if (!key) {
      setHeld(e.ctrlKey || e.altKey || e.shiftKey ? heldLabel(e, props.mac) : null);
      return;
    }
    stop();
    picked = e.code;
    if (key !== props.value) props.onChange(key);
  };

  return (
    <button
      type="button"
      aria-label={props["aria-label"]}
      aria-pressed={listening() ? "true" : "false"}
      data-key-capture={listening() ? "" : undefined}
      title={listening() ? "Press a key, or Escape to keep the current one" : "Click to change"}
      onClick={() => (listening() ? stop() : setListening(true))}
      onKeyDown={onKey}
      onKeyUp={onKey}
      onBlur={stop}
      class={[
        "select bg-none! px-3! text-center whitespace-nowrap",
        listening() && "border-lol-gold! text-lol-gold-light! animate-pulse",
        props.class,
      ]}
    >
      {listening() ? (held() ?? "Press a key…") : keyLabel(props.value, props.mac)}
    </button>
  );
}
