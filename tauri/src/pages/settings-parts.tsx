import { children, Show, type Component } from "solid-js";
import { Dynamic, type JSX } from "@solidjs/web";
import { DownloadIcon } from "../components/icons";
import { VideoIcon } from "../components/recordingIcons";
import {
  SlidersIcon,
  PanelLeftIcon,
  DatabaseIcon,
  ArchiveIcon,
  WrenchIcon,
  InfoIcon,
  LockIcon,
} from "../components/SettingsIcons";

// The pieces every Settings section is built from, shared by Settings and the
// sections that live in files of their own.

// A crisp-cornered switch in the toolbar's language: a dark outlined trough
// with a muted knob when off, gold with a dark knob when on. A switch held on
// (the home page, the last queue) reads as on, in dimmed gold with a lock in
// the knob; one that is `unavailable` here fades right back with a lock beside
// it. Either way `lockedNote` says why as a tooltip, and `shortNote` in a few
// words beside it.
export function Switch(props: {
  checked: boolean;
  onChange: () => void;
  disabled?: boolean;
  label?: string;
  lockedNote?: string;
  // The reason in a few words, shown beside the switch while it can't be flipped
  shortNote?: string;
  // Can't be used here at all, rather than held in place
  unavailable?: boolean;
}) {
  const disabled = () => props.disabled ?? false;
  const lockedOn = () => disabled() && props.checked && !props.unavailable;
  return (
    <span
      class="inline-flex shrink-0 items-center gap-2"
      title={disabled() ? props.lockedNote : undefined}
    >
      <Show when={disabled() && (props.shortNote || !lockedOn())}>
        <span class="flex items-center gap-1.5 text-[13px] text-lol-text">
          <LockIcon class="h-4 w-4 shrink-0" aria-hidden="true" />
          {props.shortNote}
        </span>
      </Show>
      <button
        type="button"
        role="switch"
        aria-checked={props.checked ? "true" : "false"}
        aria-label={props.label}
        disabled={disabled()}
        onClick={() => props.onChange()}
        class={[
          "relative inline-flex h-[22px] w-10 shrink-0 rounded-md border transition-colors duration-200 focus-visible:outline-offset-2",
          disabled() ? "cursor-not-allowed" : "cursor-pointer",
          lockedOn() ? "opacity-60" : disabled() ? "opacity-40" : "",
          props.checked
            ? "border-lol-gold bg-gradient-to-b from-[#e2c487] to-lol-gold"
            : `border-[#3a4680] bg-[#1a2247] ${disabled() ? "" : "hover:border-[#4d5a9c] hover:bg-[#1f2853]"}`,
        ]}
      >
        <span
          class={[
            "pointer-events-none absolute top-[2px] left-[2px] flex h-4 w-4 items-center justify-center rounded-sm transition-transform duration-200 ease-snap",
            props.checked
              ? "translate-x-[18px] bg-[#1a1407] text-lol-gold shadow-[0_1px_2px_rgb(0_0_0/0.4)]"
              : "translate-x-0 bg-[#8a90b0] shadow-[0_1px_2px_rgb(0_0_0/0.45)]",
          ]}
        />
      </button>
    </span>
  );
}

export type SectionId =
  | "general"
  | "sidebar"
  | "recording"
  | "updates"
  | "data"
  | "backups"
  | "troubleshooting"
  | "about";

type IconComponent = Component<JSX.SvgSVGAttributes<SVGSVGElement>>;

export const SECTIONS: { id: SectionId; title: string; icon: IconComponent }[] = [
  { id: "general", title: "General", icon: SlidersIcon },
  { id: "sidebar", title: "Sidebar", icon: PanelLeftIcon },
  { id: "recording", title: "Recording", icon: VideoIcon },
  { id: "updates", title: "Updates", icon: DownloadIcon },
  { id: "data", title: "Match Data", icon: DatabaseIcon },
  { id: "backups", title: "Backups", icon: ArchiveIcon },
  { id: "troubleshooting", title: "Troubleshooting", icon: WrenchIcon },
  { id: "about", title: "About", icon: InfoIcon },
];

export const sectionDomId = (id: SectionId) => `settings-${id}`;

// One card of settings: a header strip naming the group, then its rows split
// by hairlines
export function Section(props: { id: SectionId; actions?: JSX.Element; children: JSX.Element }) {
  const meta = () => SECTIONS.find((s) => s.id === props.id)!;
  const actions = children(() => props.actions);
  return (
    <section id={sectionDomId(props.id)} class="panel scroll-mt-4 overflow-hidden">
      <header class="panel-head gap-3 px-5">
        <span class="flex h-7 w-7 items-center justify-center rounded-md bg-lol-gold/10 text-lol-gold">
          <Dynamic component={meta().icon} class="h-4 w-4" />
        </span>
        <h2 class="section-title">{meta().title}</h2>
        <Show when={actions()}>
          <div class="ml-auto flex items-center gap-2">{actions()}</div>
        </Show>
      </header>
      <div class="divide-y divide-lol-line">{props.children}</div>
    </section>
  );
}

// A setting: what it is and what it does on the left, its control on the right,
// and room underneath for anything it reports back
export function Row(props: {
  title: JSX.Element;
  description?: JSX.Element;
  control?: JSX.Element;
  children?: JSX.Element;
}) {
  const description = children(() => props.description);
  const control = children(() => props.control);
  return (
    <div class="px-5 py-4">
      <div class="flex items-center justify-between gap-10">
        <div class="min-w-0 max-w-[600px]">
          <p class="text-[14px] font-semibold leading-5 text-lol-text-bright">{props.title}</p>
          <Show when={description()}>
            <p class="mt-1 text-[13px] leading-[1.5] text-lol-text">{description()}</p>
          </Show>
        </div>
        <Show when={control()}>
          <div class="flex shrink-0 items-center gap-2">{control()}</div>
        </Show>
      </div>
      {props.children}
    </div>
  );
}

// The line a data action leaves behind: how far it has got while it runs, then
// how it went
export function Status(props: { text: string | null; running?: boolean }) {
  const failed = () => props.text?.startsWith("Error") ?? false;
  return (
    <Show when={props.text}>
      {(text) => (
        <p
          class={[
            "mt-3 flex items-start gap-2.5 rounded-md border px-3 py-2 text-[13px] leading-[1.45]",
            failed()
              ? "border-lol-loss/30 bg-lol-loss/[0.07] text-lol-loss"
              : "border-lol-line bg-black/20 text-lol-text-bright/90",
          ]}
        >
          <span
            class={[
              "mt-[6px] h-1.5 w-1.5 shrink-0 rounded-full",
              failed() ? "bg-lol-loss" : props.running ? "live-pulse bg-lol-gold" : "bg-lol-win",
            ]}
          />
          <span class="min-w-0 break-words">{text()}</span>
        </p>
      )}
    </Show>
  );
}
