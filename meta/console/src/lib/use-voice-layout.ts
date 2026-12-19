import React from "react";
import type { VoiceLayout } from "../panels/VoiceBar";
import type { VoiceSessionSnapshot } from "./voice-session";

/** Keep layout local to the share and elapsed time local to the call.
 * A channel replacement clears the former and keeps the latter. */
export function useVoiceLayout(state: VoiceSessionSnapshot, focusedIdentity: string | null) {
  const [clock, setClock] = React.useState<{ identity: string; startedAt: number }>();
  const [choice, setChoice] = React.useState<VoiceLayout | null>(null);
  const active = state.phase === "active";
  const sharing = active && state.camera === "sharing";
  const identity = state.target?.identity;
  const focusAvailable = active && !state.reconnecting && identity === focusedIdentity;

  React.useLayoutEffect(() => {
    if (active && identity) {
      const startedAt = Date.now();
      setClock(previous => previous?.identity === identity ? previous : { identity, startedAt });
    } else if (state.phase !== "connecting") setClock(undefined);
  }, [active, state.phase, identity]);

  // Switching sources can briefly be "requesting". Keep the selection for
  // that transition, but never carry it across a new channel or a stop.
  React.useLayoutEffect(() => {
    setChoice(null);
  }, [state.activeChannelId]);
  React.useLayoutEffect(() => {
    if (!active || !state.camera || state.camera === "off") setChoice(null);
    else if (!focusAvailable) setChoice(previous => previous === "focus" ? null : previous);
  }, [active, state.camera, focusAvailable]);

  const layout: VoiceLayout = focusAvailable ? choice ?? (sharing ? "stage" : "strip") : "strip";
  return { layout, setLayout: setChoice, startedAt: clock?.startedAt, focusAvailable };
}
