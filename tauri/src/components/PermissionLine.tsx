import { Show } from "solid-js";
import type { PermissionState } from "../bindings";
import { api } from "../lib/api-shim";
import { type PermissionTone, type PermissionWhat, permissionView } from "../pages/settings-model";

export type PermissionKind = "screen" | "microphone" | "keyboard";

const IS_MAC = api.platform === "darwin";

const TONE_DOT: Record<PermissionTone, string> = {
  ok: "bg-lol-win",
  warn: "bg-lol-gold",
  bad: "bg-lol-loss",
  muted: "bg-lol-text/50",
};

// A grant still to be given, under the setting that needs it, with the way to fix it:
// ask for it, open the OS's privacy pane, or restart so a new grant applies
export default function PermissionLine(props: {
  state: PermissionState;
  what: PermissionWhat;
  kind: PermissionKind;
  onAsk: () => void;
  /** Status, note and buttons one under another, for a narrow place */
  stacked?: boolean;
}) {
  const view = () => permissionView(props.state, props.what);
  // Nothing to say once it's allowed, or where there's nothing to allow
  const settled = () => props.state === "granted" || props.state === "notNeeded";
  return (
    <Show when={!settled()}>
      <div
        class={[
          "mt-3 flex rounded-md border border-lol-line bg-black/20 px-3 py-2 text-[13px]",
          props.stacked ? "flex-col gap-2" : "flex-wrap items-center gap-x-4 gap-y-2",
        ]}
        data-permission={props.kind}
      >
        <span class="flex items-center gap-2 text-lol-text-bright">
          <span class={["h-1.5 w-1.5 shrink-0 rounded-full", TONE_DOT[view().tone]]} />
          {props.what}: {view().label}
        </span>
        <Show when={view().note}>
          <span class={["min-w-0 text-lol-text", !props.stacked && "flex-1"]}>{view().note}</span>
        </Show>
        <Show when={view().ask || view().settings || view().restart}>
          <div class={["flex flex-wrap gap-2", !props.stacked && "ml-auto"]}>
            <Show when={view().ask}>
              <button class="btn btn-sm" onClick={() => props.onAsk()}>
                Allow {props.what}
              </button>
            </Show>
            <Show when={view().settings}>
              <button
                class="btn btn-sm"
                onClick={() => void api.openPermissionSettings(props.kind)}
              >
                {IS_MAC ? "Open System Settings" : "Open Windows Settings"}
              </button>
            </Show>
            <Show when={view().restart}>
              <button class="btn btn-sm" onClick={() => void api.restartApp()}>
                Restart app
              </button>
            </Show>
          </div>
        </Show>
      </div>
    </Show>
  );
}
