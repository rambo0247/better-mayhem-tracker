import { createSignal, onSettled, Show } from "solid-js";
import type { JSX } from "@solidjs/web";
import type { ClipInfo } from "../bindings";
import { mediaUrl } from "../lib/asset-url";
import { ensureThumbnail } from "../lib/thumbnails";
import { formatGameTime } from "../lib/gameEvents";
import { StarIcon } from "./icons";
import { FilmIcon, PlayIcon } from "./recordingIcons";

// A clip's cover, 16:9. One without a saved thumbnail is drawn from its video
// once it scrolls into view, one at a time, then saved for the next launch.
export default function ClipThumb(props: {
  clip: ClipInfo;
  class?: string;
  children?: JSX.Element;
}) {
  const [ready, setReady] = createSignal(() => props.clip.hasThumbnail);
  let box: HTMLDivElement | undefined;

  onSettled(() => {
    if (props.clip.hasThumbnail || !box) return;
    const id = props.clip.id;
    const draw = () => void ensureThumbnail(id).then((ok) => ok && setReady(true));
    if (typeof IntersectionObserver === "undefined") return draw();
    const watcher = new IntersectionObserver((seen) => {
      if (!seen.some((e) => e.isIntersecting)) return;
      watcher.disconnect();
      draw();
    });
    watcher.observe(box);
    return () => watcher.disconnect();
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
          src={mediaUrl("thumb", props.clip.id)}
          alt=""
          draggable="false"
          class="absolute inset-0 h-full w-full object-cover"
        />
      </Show>
      {props.children}
    </div>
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
