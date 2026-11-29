import { createEffect, createSignal, For, Show } from "solid-js";
import type { ClipInfo } from "../bindings";
import { api } from "../lib/api-shim";
import { clipKindLabel, viewerPath } from "../lib/recordings";
import ClipThumb, { ClipOverlay } from "./ClipThumb";
import Panel from "./Panel";
import { VideoIcon } from "./recordingIcons";

// The clips cut from a game, under its recap, each opening the viewer on it.
// A game with none draws nothing. Clips are written a moment after a game ends,
// so the strip fills in when they land.
export default function RecapClips(props: { gameId: number }) {
  const [clips, setClips] = createSignal<ClipInfo[]>([]);

  createEffect(
    () => props.gameId,
    (gameId) => {
      let active = true;
      const load = () =>
        void api
          .getGameMedia(gameId)
          .then((game) => active && setClips(game?.clips ?? []))
          .catch(() => active && setClips([]));
      load();
      const stop = api.onRecordingReady((readyId) => readyId === gameId && load());
      return () => {
        active = false;
        stop();
      };
    },
  );

  return (
    <Show when={clips().length > 0}>
      <Panel
        title={`${clips().length} ${clips().length === 1 ? "clip" : "clips"} saved`}
        icon={<VideoIcon class="h-3.5 w-3.5" />}
        accent="gold"
      >
        <div class="flex flex-wrap gap-3" data-testid="recap-clips">
          <For each={clips()} keyed={(clip) => clip.id}>
            {(clip) => (
              <a
                href={`#${viewerPath(props.gameId, { clipId: clip().id })}`}
                class="group block w-44"
                title={clip().title}
              >
                <ClipThumb
                  clip={clip()}
                  class="rounded-md ring-1 ring-white/10 transition-shadow group-hover:ring-lol-gold/60"
                >
                  <ClipOverlay clip={clip()} />
                </ClipThumb>
                <div class="label mt-1.5 truncate text-[11px] text-lol-gold">
                  {clipKindLabel(clip().kind)}
                </div>
                <div class="truncate text-[13px] text-lol-text-bright">{clip().title}</div>
              </a>
            )}
          </For>
        </div>
      </Panel>
    </Show>
  );
}
