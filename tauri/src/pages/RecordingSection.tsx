import { createSignal, For, onSettled, Show } from "solid-js";
import PermissionLine, { type PermissionKind } from "../components/PermissionLine";
import type { Capabilities, AudioDevice, RecordingStorage } from "../bindings";
import KeyCapture from "../components/KeyCapture";
import Select from "../components/Select";
import { FolderOpenIcon } from "../components/SettingsIcons";
import { api } from "../lib/api-shim";
import { keyLabel, keyTypes } from "../lib/bookmarkKey";
import {
  RECORDING_DEFAULTS,
  RECORDING_SETTING,
  formatStorage,
  parseRecordingSettings,
  type ClipEvents,
  type DeleteFirst,
  type Keep,
  type Quality,
  type RecordingSettings,
} from "./settings-model";
import { Row, Section, Switch } from "./settings-parts";

const IS_MAC = api.platform === "darwin";

const KEEP_OPTIONS: { value: Keep; label: string }[] = [
  { value: "clips", label: "Clips only" },
  { value: "fullGame", label: "Full game only" },
  { value: "both", label: "Full game and clips" },
];

const DELETE_FIRST_OPTIONS: { value: DeleteFirst; label: string }[] = [
  { value: "fullGame", label: "Oldest full games" },
  { value: "clip", label: "Oldest clips" },
];

const QUALITY_OPTIONS: { value: Quality; label: string }[] = [
  { value: "p720At30", label: "720p · 30 fps" },
  { value: "p1080At60", label: "1080p · 60 fps" },
  { value: "nativeAt60", label: "Native · 60 fps" },
];

// The same colors the match history's multikill filters use
const CLIP_EVENTS: { key: keyof ClipEvents; label: string; color: string }[] = [
  { key: "doubleKill", label: "Double kill", color: "text-sky-400" },
  { key: "tripleKill", label: "Triple kill", color: "text-amber-400" },
  { key: "quadraKill", label: "Quadra kill", color: "text-purple-400" },
  { key: "pentaKill", label: "Penta kill", color: "text-red-400" },
  { key: "ace", label: "Ace", color: "text-lol-text-bright" },
  { key: "firstBlood", label: "First blood", color: "text-lol-text-bright" },
  { key: "killStreak", label: "Kill streak 5+", color: "text-lol-text-bright" },
  { key: "deaths", label: "My deaths", color: "text-lol-text-bright" },
  { key: "bookmarks", label: "Bookmarks", color: "text-lol-text-bright" },
];

const NO_CAPS: Capabilities = {
  screen: "unsupported",
  microphone: "unsupported",
  keyboard: "unsupported",
  desktopAudio: false,
  desktopAudioReason: null,
  supported: false,
  unsupportedReason: null,
};

// A whole number typed in place, saved when the field is left or Enter is
// pressed rather than on every keystroke
function NumberField(props: {
  value: number;
  min: number;
  max: number;
  unit: string;
  label: string;
  onCommit: (value: number) => void;
}) {
  const commit = (el: HTMLInputElement) => {
    const n = Math.round(Number(el.value));
    const next = Number.isFinite(n) ? Math.min(props.max, Math.max(props.min, n)) : props.value;
    el.value = String(next);
    if (next !== props.value) props.onCommit(next);
  };
  return (
    <label class="flex items-center gap-2 text-[13px] text-lol-text">
      <input
        type="number"
        min={props.min}
        max={props.max}
        value={props.value}
        aria-label={props.label}
        onBlur={(e) => commit(e.currentTarget)}
        onKeyDown={(e) => {
          if (e.key === "Enter") commit(e.currentTarget);
        }}
        class="input w-[72px] px-2 text-right tabular-nums [appearance:textfield] [&::-webkit-inner-spin-button]:appearance-none [&::-webkit-outer-spin-button]:appearance-none"
      />
      {props.unit}
    </label>
  );
}

function Volume(props: {
  value: number;
  disabled: boolean;
  label: string;
  onChange: (value: number) => void;
}) {
  return (
    <span class={["flex items-center gap-2", props.disabled && "opacity-40"]}>
      <input
        type="range"
        min={0}
        max={200}
        step={5}
        value={props.value}
        disabled={props.disabled}
        aria-label={`${props.label} volume`}
        onInput={(e) => props.onChange(Number(e.currentTarget.value))}
        class="w-28 accent-lol-gold"
      />
      <span class="font-num w-10 text-right text-[13px] text-lol-text-bright">{props.value}%</span>
    </span>
  );
}

export default function RecordingSection() {
  const [settings, setSettings] = createSignal<RecordingSettings>(RECORDING_DEFAULTS);
  const [caps, setCaps] = createSignal<Capabilities>(NO_CAPS);
  const [mics, setMics] = createSignal<AudioDevice[]>([]);
  const [outputs, setOutputs] = createSignal<AudioDevice[]>([]);
  const [storage, setStorage] = createSignal<RecordingStorage | null>(null);

  const refreshCaps = () => void api.getRecordingCapabilities().then((c) => c && setCaps(c));
  const refreshStorage = () => void api.getRecordingStorage().then((s) => s && setStorage(s));

  onSettled(() => {
    void api.getSetting(RECORDING_SETTING).then((raw) => setSettings(parseRecordingSettings(raw)));
    refreshCaps();
    refreshStorage();
    void api.getMicDevices().then((list) => setMics(list ?? []));
    void api.getOutputDevices().then((list) => setOutputs(list ?? []));
    // Back from System Settings with a grant changed
    window.addEventListener("focus", refreshCaps);
    return () => window.removeEventListener("focus", refreshCaps);
  });

  let pending: ReturnType<typeof setTimeout> | undefined;
  const save = (next: RecordingSettings, delay = 0) => {
    setSettings(next);
    clearTimeout(pending);
    pending = setTimeout(() => {
      void api.setSetting(RECORDING_SETTING, JSON.stringify(next)).then(refreshStorage);
    }, delay);
  };
  const update = (patch: Partial<RecordingSettings>, delay = 0) =>
    save({ ...settings(), ...patch }, delay);

  const ask = async (kind: PermissionKind) => {
    await api.requestRecordingPermission(kind);
    refreshCaps();
  };

  const toggleRecording = () => {
    const on = !settings().enabled;
    update({ enabled: on });
    if (on && !["granted", "notNeeded"].includes(caps().screen)) void ask("screen");
  };

  const toggleMic = () => {
    const on = !settings().micAudio.enabled;
    update({ micAudio: { ...settings().micAudio, enabled: on } });
    if (on && !["granted", "notNeeded"].includes(caps().microphone)) void ask("microphone");
  };

  const toggleHotkey = () => {
    const on = !settings().bookmarkHotkey;
    update({ bookmarkHotkey: on });
    if (on && IS_MAC && caps().keyboard === "notDetermined") void ask("keyboard");
  };

  const chooseFolder = async () => {
    const picked = await api.chooseRecordingFolder();
    if (picked) update({ folder: picked });
  };

  const unsupported = () => !caps().supported;
  const desktopAudioOff = () => !caps().desktopAudio;
  const usedShare = () => {
    const used = storage()?.usedBytes ?? 0;
    return Math.min(1, used / (settings().maxStorageGb * 1e9));
  };
  const outputOptions = () => [
    { value: "", label: "System default" },
    ...outputs().map((d) => ({
      value: d.id,
      label: d.isDefault ? `${d.name} (default)` : d.name,
    })),
  ];
  const micOptions = () => [
    { value: "", label: "System default" },
    ...mics().map((m) => ({ value: m.id, label: m.isDefault ? `${m.name} (default)` : m.name })),
  ];

  return (
    <Section id="recording">
      <Row
        title="Record games"
        description="Record the League game window while you play. Nothing else on your screen is captured. When the game ends, the app keeps what you pick below."
        control={
          <Switch
            label="Record games"
            checked={settings().enabled}
            onChange={toggleRecording}
            unavailable={unsupported()}
            disabled={unsupported()}
            lockedNote={caps().unsupportedReason ?? "Recording isn't available on this computer"}
            shortNote={unsupported() ? "Not available" : undefined}
          />
        }
      >
        <Show when={unsupported() && caps().unsupportedReason}>
          {(reason) => <p class="mt-2 text-[13px] text-lol-text">{reason()}</p>}
        </Show>
        <Show when={IS_MAC && !unsupported()}>
          <PermissionLine
            state={caps().screen}
            what="Screen Recording"
            kind="screen"
            onAsk={() => void ask("screen")}
          />
        </Show>
      </Row>

      <Row
        title="What to keep"
        description="When a game ends, keep clips of the moments below, the full game, or both."
        control={
          <Select
            class="w-[188px]"
            aria-label="What to keep"
            value={settings().keep}
            options={KEEP_OPTIONS}
            onChange={(keep) => update({ keep })}
          />
        }
      />

      <Row
        title="Moments to clip"
        description="Each moment you pick gets its own clip. Moments close together share one clip."
      >
        <div class="mt-3 flex flex-wrap gap-2">
          <For each={CLIP_EVENTS}>
            {(event) => {
              const on = () => settings().clipEvents[event.key];
              return (
                <button
                  type="button"
                  aria-pressed={on() ? "true" : "false"}
                  onClick={() =>
                    update({ clipEvents: { ...settings().clipEvents, [event.key]: !on() } })
                  }
                  class={[
                    "font-display rounded-[3px] border px-3 py-1.5 text-[12px] font-bold uppercase tracking-[0.06em] transition-colors",
                    on()
                      ? [event.color, "border-lol-gold/60 bg-lol-gold/10"]
                      : "border-lol-border text-lol-text/70 hover:border-lol-gold/50",
                  ]}
                >
                  {event.label}
                </button>
              );
            }}
          </For>
        </div>
      </Row>

      <Row
        title="Allies' multikills"
        description="Also clip your teammates' multikills, not only yours."
        control={
          <Switch
            label="Allies' multikills"
            checked={settings().allyMultikills}
            onChange={() => update({ allyMultikills: !settings().allyMultikills })}
          />
        }
      />

      <Row
        title="Clip length"
        description="How many seconds each clip shows before and after its moment."
        control={
          <>
            <NumberField
              label="Seconds before"
              unit="s before"
              min={0}
              max={60}
              value={settings().secondsBefore}
              onCommit={(secondsBefore) => update({ secondsBefore })}
            />
            <NumberField
              label="Seconds after"
              unit="s after"
              min={0}
              max={60}
              value={settings().secondsAfter}
              onCommit={(secondsAfter) => update({ secondsAfter })}
            />
          </>
        }
      />

      <Row
        title="Quality"
        description="Higher quality looks sharper and takes more space. Native matches your game's own resolution."
        control={
          <Select
            class="w-[168px]"
            aria-label="Quality"
            value={settings().quality}
            options={QUALITY_OPTIONS}
            onChange={(quality) => update({ quality })}
          />
        }
      />

      <Row
        title="Desktop audio"
        description={
          desktopAudioOff()
            ? (caps().desktopAudioReason ?? "Not available on this computer")
            : "The sound your computer plays during a game: the game, voice chat and music."
        }
        control={
          <>
            <Volume
              label="Desktop audio"
              value={settings().desktopAudio.volume}
              disabled={!settings().desktopAudio.enabled || desktopAudioOff()}
              onChange={(volume) =>
                update({ desktopAudio: { ...settings().desktopAudio, volume } }, 300)
              }
            />
            <Switch
              label="Desktop audio"
              checked={settings().desktopAudio.enabled && !desktopAudioOff()}
              disabled={desktopAudioOff()}
              unavailable={desktopAudioOff()}
              lockedNote={caps().desktopAudioReason ?? undefined}
              onChange={() =>
                update({
                  desktopAudio: {
                    ...settings().desktopAudio,
                    enabled: !settings().desktopAudio.enabled,
                  },
                })
              }
            />
          </>
        }
      >
        {/* macOS records the whole system mix; Windows can take one output device */}
        <Show when={outputs().length > 0}>
          <div class="mt-3 flex items-center gap-3">
            <span class="text-[13px] text-lol-text">Device</span>
            <Select
              class="w-[280px]"
              aria-label="Desktop audio device"
              value={settings().desktopDevice ?? ""}
              options={outputOptions()}
              onChange={(id) => update({ desktopDevice: id || null })}
            />
          </div>
        </Show>
      </Row>

      <Row
        title="Microphone"
        description="Record your voice too."
        control={
          <>
            <Volume
              label="Microphone"
              value={settings().micAudio.volume}
              disabled={!settings().micAudio.enabled}
              onChange={(volume) => update({ micAudio: { ...settings().micAudio, volume } }, 300)}
            />
            <Switch label="Microphone" checked={settings().micAudio.enabled} onChange={toggleMic} />
          </>
        }
      >
        <div class="mt-3 flex items-center gap-3">
          <span class="text-[13px] text-lol-text">Device</span>
          <Select
            class="w-[280px]"
            aria-label="Microphone device"
            value={settings().micDevice ?? ""}
            options={micOptions()}
            onChange={(id) => update({ micDevice: id || null })}
          />
        </div>
        <Show when={settings().micAudio.enabled && !unsupported()}>
          <PermissionLine
            state={caps().microphone}
            what="Microphone"
            kind="microphone"
            onAsk={() => void ask("microphone")}
          />
        </Show>
      </Row>

      <Row
        title="Bookmark hotkey"
        description="Press it in a game to mark a moment. Marks show on the game's timeline, and get their own clip when Bookmarks is picked above. Click the key to change it."
        control={
          <>
            <KeyCapture
              class={settings().bookmarkHotkey ? "min-w-[88px]" : "min-w-[88px] opacity-40"}
              aria-label="Bookmark key"
              value={settings().hotkey}
              mac={IS_MAC}
              onChange={(hotkey) => update({ hotkey })}
            />
            <Switch
              label="Bookmark hotkey"
              checked={settings().bookmarkHotkey}
              onChange={toggleHotkey}
            />
          </>
        }
      >
        <Show when={settings().bookmarkHotkey && keyTypes(settings().hotkey)}>
          <p class="mt-2 text-[13px] text-amber-300">
            {IS_MAC
              ? `Typing ${keyLabel(settings().hotkey, IS_MAC)} in chat makes a bookmark too.`
              : `${keyLabel(settings().hotkey, IS_MAC)} won't type in League or other apps while the bookmark key is on.`}
          </p>
        </Show>
        <Show when={IS_MAC && settings().bookmarkHotkey && !unsupported()}>
          <PermissionLine
            state={caps().keyboard}
            what="Input Monitoring"
            kind="keyboard"
            onAsk={() => void ask("keyboard")}
          />
        </Show>
      </Row>

      <Row
        title="Recordings folder"
        description={storage()?.folder ?? ""}
        control={
          <>
            <button class="btn" onClick={() => void chooseFolder()}>
              Change…
            </button>
            <Show when={settings().folder}>
              <button class="btn" onClick={() => update({ folder: null })}>
                Use default
              </button>
            </Show>
            <button class="btn" onClick={() => void api.openRecordingFolder()}>
              <FolderOpenIcon class="h-4 w-4" />
              Open folder
            </button>
          </>
        }
      />

      <Row
        title="Storage limit"
        description="When your recordings take more than this, the oldest are deleted to make room."
        control={
          <NumberField
            label="Storage limit"
            unit="GB"
            min={1}
            max={100_000}
            value={settings().maxStorageGb}
            onCommit={(maxStorageGb) => update({ maxStorageGb })}
          />
        }
      >
        <div class="mt-3 flex items-center gap-3" data-testid="recording-usage">
          <div class="h-1.5 flex-1 overflow-hidden rounded-full bg-black/30">
            <div
              class="h-full rounded-full bg-lol-gold"
              style={{ width: `${(usedShare() * 100).toFixed(1)}%` }}
            />
          </div>
          <span class="font-num shrink-0 text-[13px] text-lol-text-bright">
            {formatStorage(storage()?.usedBytes ?? 0)} of {settings().maxStorageGb} GB
          </span>
        </div>
      </Row>

      <Row
        title="When storage is full, delete first"
        description="Full games take up the most space, so deleting them first keeps your clips longer."
        control={
          <Select
            class="w-[188px]"
            aria-label="When storage is full, delete first"
            value={settings().deleteFirst}
            options={DELETE_FIRST_OPTIONS}
            onChange={(deleteFirst) => update({ deleteFirst })}
          />
        }
      />

      <Row
        title="Delete full games after"
        description="Full games are deleted after this many days. Clips made from them are kept."
        control={
          <NumberField
            label="Delete full games after"
            unit="days"
            min={1}
            max={3650}
            value={settings().keepFullGamesDays}
            onCommit={(keepFullGamesDays) => update({ keepFullGamesDays })}
          />
        }
      />

      <Row
        title="Never delete favorites"
        description="Clips and full games you star on the Recordings page are kept, whatever the storage limit and the days above. They still count toward the storage limit."
        control={
          <Switch
            label="Never delete favorites"
            checked={settings().keepFavorites}
            onChange={() => update({ keepFavorites: !settings().keepFavorites })}
          />
        }
      />
    </Section>
  );
}
