import { createSignal, onSettled, Show } from "solid-js";
import type { JSX } from "@solidjs/web";
import type { Capabilities } from "../bindings";
import { api } from "../lib/api-shim";
import { keyLabel } from "../lib/bookmarkKey";
import type { SetupReason } from "../lib/recordingSetup";
import {
  RECORDING_DEFAULTS,
  RECORDING_SETTING,
  parseRecordingSettings,
  type RecordingSettings,
} from "../pages/settings-model";
import { Switch } from "../pages/settings-parts";
import DialogFrame from "./DialogFrame";
import PermissionLine, { type PermissionKind } from "./PermissionLine";

const IS_MAC = api.platform === "darwin";

// One thing recording can do, its switch, and the grant it needs under it
function Part(props: {
  title: string;
  description: string;
  checked: boolean;
  onChange: () => void;
  children?: JSX.Element;
}) {
  return (
    <div class="border-t border-lol-line py-4 first:border-t-0 first:pt-1">
      <div class="flex items-start justify-between gap-6">
        <div>
          <p class="text-[15px] font-semibold text-lol-text-bright">{props.title}</p>
          <p class="mt-1 text-[13px] leading-[1.5] text-lol-text">{props.description}</p>
        </div>
        <Switch label={props.title} checked={props.checked} onChange={props.onChange} />
      </div>
      <Show when={props.checked}>{props.children}</Show>
    </div>
  );
}

// Opened at launch: once to introduce recording, and again whenever recording
// is on but a grant it needs is missing (an update can take one away on macOS).
// Its switches save the same setting the Recording section of Settings does.
export default function RecordingSetupDialog(props: {
  reason: SetupReason;
  /** The grants as the launch saw them, refreshed from here */
  initialCaps: Capabilities;
  onClose: () => void;
}) {
  const [settings, setSettings] = createSignal<RecordingSettings>(RECORDING_DEFAULTS);
  const [caps, setCaps] = createSignal<Capabilities>(props.initialCaps);
  const refreshCaps = () => void api.getRecordingCapabilities().then((c) => c && setCaps(c));

  onSettled(() => {
    void api.getSetting(RECORDING_SETTING).then((raw) => setSettings(parseRecordingSettings(raw)));
    // Back from System Settings with a grant changed
    window.addEventListener("focus", refreshCaps);
    return () => window.removeEventListener("focus", refreshCaps);
  });

  const update = (patch: Partial<RecordingSettings>) => {
    const next = { ...settings(), ...patch };
    setSettings(next);
    void api.setSetting(RECORDING_SETTING, JSON.stringify(next));
  };
  const ask = async (kind: PermissionKind) => {
    await api.requestRecordingPermission(kind);
    refreshCaps();
  };
  const needs = (state: string) => !["granted", "notNeeded"].includes(state);

  const toggleRecording = () => {
    const on = !settings().enabled;
    update({ enabled: on });
    if (on && needs(caps().screen)) void ask("screen");
  };
  const toggleMic = () => {
    const on = !settings().micAudio.enabled;
    update({ micAudio: { ...settings().micAudio, enabled: on } });
    if (on && needs(caps().microphone)) void ask("microphone");
  };
  const toggleHotkey = () => {
    const on = !settings().bookmarkHotkey;
    update({ bookmarkHotkey: on });
    if (on && IS_MAC && caps().keyboard === "notDetermined") void ask("keyboard");
  };

  return (
    <DialogFrame
      kicker="Game recording"
      title={props.reason === "intro" ? "Record your games" : "Recording needs a permission"}
      onDismiss={props.onClose}
      footer={
        <>
          <a
            href="#/settings?section=recording"
            class="btn btn-ghost -ml-2"
            onClick={() => props.onClose()}
          >
            All recording settings
          </a>
          <button onClick={() => props.onClose()} class="btn btn-primary min-w-[96px]">
            {props.reason === "intro" && !settings().enabled ? "Not now" : "Done"}
          </button>
        </>
      }
    >
      <p class="text-[14px] leading-[1.55] text-lol-text">
        <Show
          when={props.reason === "intro"}
          fallback="Recording is on, but something it needs isn't allowed, so games may not be recorded. Fix it below."
        >
          Better Mayhem Tracker can record each game and cut clips of its best moments: multikills,
          aces and the moments you mark. It records only the League game window.
        </Show>
      </p>
      <div
        class="mt-4 min-h-0 flex-1 overflow-y-auto rounded-lg border border-lol-line bg-black/25 px-4 py-2"
        data-recording-setup
      >
        <Part
          title="Record games"
          description="Records while you play and keeps the clips you choose when the game ends."
          checked={settings().enabled}
          onChange={toggleRecording}
        >
          <Show when={caps().screen !== "notNeeded"}>
            <PermissionLine
              state={caps().screen}
              what="Screen Recording"
              kind="screen"
              onAsk={() => void ask("screen")}
              stacked
            />
          </Show>
        </Part>
        <Show when={settings().enabled}>
          <Part
            title="Microphone"
            description="Puts your own voice in recordings."
            checked={settings().micAudio.enabled}
            onChange={toggleMic}
          >
            <PermissionLine
              state={caps().microphone}
              what="Microphone"
              kind="microphone"
              onAsk={() => void ask("microphone")}
              stacked
            />
          </Part>
          <Part
            title={`Bookmark key (${keyLabel(settings().hotkey, IS_MAC)})`}
            description="Press it in a game to mark a moment and get a clip of it."
            checked={settings().bookmarkHotkey}
            onChange={toggleHotkey}
          >
            <Show when={IS_MAC}>
              <PermissionLine
                state={caps().keyboard}
                what="Input Monitoring"
                kind="keyboard"
                onAsk={() => void ask("keyboard")}
                stacked
              />
            </Show>
          </Part>
        </Show>
      </div>
    </DialogFrame>
  );
}
