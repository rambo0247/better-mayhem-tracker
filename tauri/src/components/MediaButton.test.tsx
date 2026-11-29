import { afterEach, expect, test } from "bun:test";
import { fake } from "../../test/fakeApi";
import { mount, settle } from "../../test/render";
import MediaButton from "./MediaButton";

let view: ReturnType<typeof mount> | undefined;
afterEach(() => {
  view?.dispose();
  fake.reset();
});

const link = () => view!.container.querySelector<HTMLAnchorElement>("a[data-media-button]");

test("a game with clips gets a camera that opens its viewer, with the count", async () => {
  fake.returns.set("getMediaCounts", [{ gameId: 42, clips: 3, hasRecording: false }]);
  view = mount(() => <MediaButton gameId={42} />);
  await settle();
  expect(link()!.getAttribute("href")).toBe("#/recordings/42");
  expect(link()!.textContent).toBe("3");
  expect(link()!.title).toBe("Watch 3 clips");
});

test("a game with only its full recording shows the camera without a count", async () => {
  fake.returns.set("getMediaCounts", [{ gameId: 42, clips: 0, hasRecording: true }]);
  view = mount(() => <MediaButton gameId={42} />);
  await settle();
  expect(link()!.textContent).toBe("");
  expect(link()!.title).toBe("Watch the full game");
});

test("a game with no media gets nothing", async () => {
  fake.returns.set("getMediaCounts", [{ gameId: 7, clips: 2, hasRecording: true }]);
  view = mount(() => <MediaButton gameId={42} />);
  await settle();
  expect(link()).toBeNull();
});

test("the counts load once for any number of rows, and again when a game's clips land", async () => {
  fake.returns.set("getMediaCounts", [{ gameId: 1, clips: 1, hasRecording: false }]);
  view = mount(() => (
    <>
      <MediaButton gameId={1} />
      <MediaButton gameId={2} />
      <MediaButton gameId={3} />
    </>
  ));
  await settle();
  expect(fake.calls.filter((c) => c.method === "getMediaCounts")).toHaveLength(1);

  fake.returns.set("getMediaCounts", [
    { gameId: 1, clips: 1, hasRecording: false },
    { gameId: 2, clips: 4, hasRecording: false },
  ]);
  fake.emit("onRecordingReady", 2);
  await settle();
  expect(view.container.querySelectorAll("a[data-media-button]")).toHaveLength(2);
});
