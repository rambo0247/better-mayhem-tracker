import { createSignal, onSettled, Show, untrack } from "solid-js";
import type { JSX } from "@solidjs/web";
import type { ClipInfo, RecordingInfo } from "../bindings";
import { mediaUrl } from "../lib/asset-url";
import { drawUntilStored, ensureCover, ensureThumbnail } from "../lib/thumbnails";
import { formatGameTime } from "../lib/gameEvents";
import { StarIcon } from "./icons";
import { FilmIcon, PlayIcon } from "./recordingIcons";

// A video's cover, 16:9. One without a saved image is drawn from its video
// once it scrolls into view, one at a time, then saved for the next launch. A
// draw that fails (the page hidden behind the game, a frame that came back
// black) is tried again a while later, not left as the film icon.
function Thumb(props: {
  saved: boolean;
  src: string;
  draw: () => Promise<boolean>;
  class?: string;
  children?: JSX.Element;
}) {
  const [ready, setReady] = createSignal(() => props.saved);
  let box: HTMLDivElement | undefined;

  onSettled(() => {
    if (props.saved || !box) return;
    let gone = false;
    const draw = () =>
      void drawUntilStored(props.draw, () => gone).then((ok) => ok && !gone && setReady(true));
    if (typeof IntersectionObserver === "undefined") {
      draw();
      return () => (gone = true);
    }
    const watcher = new IntersectionObserver((seen) => {
      if (!seen.some((e) => e.isIntersecting)) return;
      watcher.disconnect();
      draw();
    });
    watcher.observe(box);
    return () => {
      gone = true;
      watcher.disconnect();
    };
  });

  return (
    <div
      ref={(el) => (box = el)}
      class={["relative aspect-video overflow-hidden bg-black/40", props.class ?? ""]}
    >
      <Show
        when={ready()}
        fallback={
          <span class="absolute inset-0 flex items-center justify-center text-lol-text/40">
            <FilmIcon class="h-6 w-6" />
          </span>
        }
      >
        <img
          src={props.src}
          alt=""
          draggable="false"
          class="absolute inset-0 h-full w-full object-cover"
        />
      </Show>
      {props.children}
    </div>
  );
}

/** A clip's cover: a frame a second in. */
export default function ClipThumb(props: {
  clip: ClipInfo;
  class?: string;
  children?: JSX.Element;
}) {
  const id = untrack(() => props.clip.id);
  return (
    <Thumb
      saved={props.clip.hasThumbnail}
      src={mediaUrl("thumb", id)}
      draw={() => ensureThumbnail(id)}
      class={props.class}
    >
      {props.children}
    </Thumb>
  );
}

/** A game's full-recording cover: a frame from its busiest fight. */
export function CoverThumb(props: {
  recording: RecordingInfo;
  class?: string;
  children?: JSX.Element;
}) {
  const { id, gameId } = untrack(() => props.recording);
  return (
    <Thumb
      saved={props.recording.hasCover}
      src={mediaUrl("cover", id)}
      draw={() => ensureCover(gameId)}
      class={props.class}
    >
      {props.children}
    </Thumb>
  );
}

/**
 * What goes over a clip's cover: its length, a star when it is a favorite, and
 * a play mark on hover of the `group` that holds it.
 */
export function ClipOverlay(props: { clip: ClipInfo }) {
  return (
    <>
      <span class="absolute inset-0 flex items-center justify-center bg-black/40 text-white opacity-0 transition-opacity group-hover:opacity-100">
        <PlayIcon class="h-7 w-7" fill="currentColor" />
      </span>
      <span class="font-num absolute bottom-1 right-1 rounded-[3px] bg-black/75 px-1 text-[11px] font-semibold leading-4 text-lol-text-bright">
        {formatGameTime(props.clip.endMs - props.clip.startMs)}
      </span>
      <Show when={props.clip.favorite}>
        <StarIcon
          class="absolute left-1.5 top-1.5 h-3.5 w-3.5 text-amber-400 drop-shadow"
          fill="currentColor"
          aria-label="Favorite"
        />
      </Show>
    </>
  );
}
