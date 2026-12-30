import { act, renderHook } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { useVoiceLayout } from "./use-voice-layout";
import type { VoiceSessionSnapshot } from "./voice-session";

const active: VoiceSessionSnapshot = {
  phase: "active", activeChannelId: "first", target: { identity: "alpha", label: "Alpha" },
  microphoneMuted: false, speakerMuted: false, error: null, notice: null, liveSpeech: [],
  camera: "off",
};
const sharing: VoiceSessionSnapshot = { ...active, camera: "sharing", videoSource: "camera" };
const mount = (state: VoiceSessionSnapshot = active) =>
  renderHook(({ snapshot, identity }: { snapshot: VoiceSessionSnapshot; identity: string | null }) =>
    useVoiceLayout(snapshot, identity), { initialProps: { snapshot: state, identity: "alpha" as string | null } });

afterEach(() => vi.restoreAllMocks());

it("keeps a user's Strip selection through captions and camera switches but opens Stage on a new share", () => {
  const { result, rerender } = mount();
  expect(result.current.layout).toBe("strip");
  rerender({ snapshot: { ...active, camera: "requesting" }, identity: "alpha" });
  expect(result.current.layout).toBe("strip");
  rerender({ snapshot: sharing, identity: "alpha" });
  expect(result.current.layout).toBe("stage");
  act(() => result.current.setLayout("strip"));
  rerender({ snapshot: { ...sharing, microphoneMuted: true }, identity: "alpha" });
  expect(result.current.layout).toBe("strip");
  rerender({ snapshot: { ...sharing, camera: "requesting" }, identity: "alpha" });
  rerender({ snapshot: { ...sharing, videoSource: "screen" }, identity: "alpha" });
  expect(result.current.layout).toBe("strip");
  rerender({ snapshot: active, identity: "alpha" });
  rerender({ snapshot: sharing, identity: "alpha" });
  expect(result.current.layout).toBe("stage");
});

it("keeps Focus on the matching conversation and restores its normal pane on exit", () => {
  const { result, rerender } = mount(sharing);
  act(() => result.current.setLayout("focus"));
  expect(result.current.layout).toBe("focus");
  rerender({ snapshot: sharing, identity: "beta" });
  expect(result.current.focusAvailable).toBe(false);
  expect(result.current.layout).toBe("strip");
  rerender({ snapshot: sharing, identity: "alpha" });
  expect(result.current.layout).toBe("stage");
  act(() => result.current.setLayout("focus"));
  rerender({ snapshot: active, identity: "alpha" });
  expect(result.current.layout).toBe("strip");
});

it("keeps elapsed time across a peer replacement without carrying layout into the new channel", () => {
  const clock = vi.spyOn(Date, "now").mockReturnValue(100);
  const { result, rerender } = mount(sharing);
  act(() => result.current.setLayout("focus"));
  expect(result.current.startedAt).toBe(100);
  clock.mockReturnValue(200);
  rerender({ snapshot: { ...active, phase: "connecting", activeChannelId: null }, identity: "alpha" });
  rerender({ snapshot: { ...active, activeChannelId: "second" }, identity: "alpha" });
  expect(result.current.layout).toBe("strip");
  expect(result.current.startedAt).toBe(100);
  rerender({ snapshot: { ...active, phase: "idle", target: null }, identity: null });
  expect(result.current.startedAt).toBeUndefined();
  rerender({ snapshot: sharing, identity: "alpha" });
  expect(result.current.startedAt).toBe(200);
});
