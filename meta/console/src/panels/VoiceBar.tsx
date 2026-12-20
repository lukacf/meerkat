import React from "react";
import { StatusMark, type Tone } from "../../../packages/console-components/src/panel-kit";
import { useReducedMotion, useVizTokens } from "../../../packages/console-components/src/viz/tokens";
import { Icon } from "../icon";
import { LivePreview } from "./LivePreview";
import type { LiveSpeechItem, VoiceSessionSnapshot } from "../lib/voice-session";
import { voiceContextFailureMessage } from "../lib/voice-context";
import "./voice-bar.css";
import { countRender } from "../lib/render-counts";

type WaveformSource = "microphone" | "speaker";

/** Primary status once the microphone is open. Context arrival never gates it. */
export const TALK_READY_STATUS = "Listening, you can talk";
const CONTEXT_STAGE_TITLES = {
  capturing: "being read",
  generating: "being summarised",
  delivering: "being sent to the voice model",
} as const;
export type WaveformSampler = (source: WaveformSource, samples: Float32Array<ArrayBuffer>) => void;

export type VoiceLayout = "strip" | "stage" | "focus";
type DeviceSelect = (channelId: string, deviceId: string) => void;

export interface VoiceBarProps {
  state: VoiceSessionSnapshot;
  sampleWaveform: WaveformSampler;
  onClose: () => void;
  onToggleMicrophone: () => void;
  onToggleSpeaker: () => void;
  onStartCamera: (channelId: string, deviceId?: string) => void;
  onStopCamera: () => void;
  onStartScreen?: (channelId: string) => void;
  onFlipCamera?: (channelId: string) => void;
  onSelectMicrophone?: DeviceSelect;
  onSelectSpeaker?: DeviceSelect;
  layout?: VoiceLayout;
  focusAvailable?: boolean;
  onLayoutChange?: (layout: VoiceLayout) => void;
  provisionalSpeech?: readonly LiveSpeechItem[];
  startedAt?: number;
}

function Elapsed({ startedAt }: { startedAt: number }) {
  const [now, setNow] = React.useState(Date.now);
  React.useEffect(() => {
    const interval = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(interval);
  }, []);
  const elapsed = Math.max(0, Math.floor((now - startedAt) / 1000));
  const minutes = String(Math.floor(elapsed / 60)).padStart(2, "0");
  const seconds = String(elapsed % 60).padStart(2, "0");
  return <time className="voice-bar__time" dateTime={`PT${elapsed}S`}>{minutes}:{seconds}</time>;
}

function DevicePicker({
  name, devices, current, onSelect, disabled,
}: {
  name: string;
  devices?: readonly { deviceId: string; label: string }[];
  current?: string;
  onSelect?: (id: string) => void;
  disabled?: boolean;
}) {
  if (!onSelect || !devices?.length) return null;
  const selected = devices.find((device) => device.deviceId === current);
  return (
    <label className="voice-key__picker" title={selected?.label || `Choose ${name}`}>
      <Glyph name="i-chevron" />
      <select
        aria-label={`Choose ${name}`}
        disabled={disabled}
        value={selected?.deviceId ?? ""}
        onChange={(event) => onSelect(event.currentTarget.value)}
      >
        {!selected && <option value="" disabled>Choose {name}</option>}
        {devices.map(({ deviceId, label }, index) => (
          <option key={deviceId} value={deviceId}>{label || `${name[0].toUpperCase()}${name.slice(1)} ${index + 1}`}</option>
        ))}
      </select>
    </label>
  );
}

function MediaKey({
  title, label, glyph, pressed, lit, onClick, disabled, picker, stop,
}: {
  title: string;
  label: string;
  glyph: React.ReactNode;
  pressed?: boolean;
  lit?: boolean;
  onClick: () => void;
  disabled?: boolean;
  picker?: React.ReactNode;
  stop?: boolean;
}) {
  return (
    <div className="voice-key" data-stop={stop || undefined}>
      <div className="voice-key__cap">
        <button
          type="button"
          aria-label={title}
          title={title}
          aria-pressed={pressed}
          data-lit={lit}
          disabled={disabled}
          className="voice-bar__control"
          onClick={onClick}
        >
          {glyph}
          <span className="voice-key__label" aria-hidden="true">{label}</span>
        </button>
        {picker}
      </div>
    </div>
  );
}

function VideoControls({
  state, onStartCamera, onStopCamera, onStartScreen, onFlipCamera, focusAvailable,
}: VoiceBarProps) {
  const { camera, activeChannelId, videoSource = "camera" } = state;
  if (state.phase !== "active" || state.reconnecting || !camera) return null;
  const requesting = camera === "requesting";
  const sharing = camera === "sharing";
  const canStart = activeChannelId && focusAvailable !== false && !requesting;
  function sourceKey(source: "camera" | "screen") {
    const cameraKey = source === "camera";
    const selected = videoSource === source && (requesting || sharing);
    if (!selected && !(canStart && (cameraKey || (state.screenAvailable && onStartScreen)))) return null;
    const title = selected
      ? requesting ? `Cancel ${source} request` : `Stop sharing ${source}`
      : sharing ? `Switch to ${source} sharing with GPT Live` : `Share ${source} with GPT Live`;
    const label = selected ? (requesting ? "Cancel" : "Stop") : cameraKey ? "Camera" : "Screen";
    return (
      <MediaKey
        title={title}
        label={label}
        glyph={(
          <svg viewBox="0 0 24 24" aria-hidden="true">
            {cameraKey ? (
              <>
                <rect x="3" y="6" width="11" height="12" rx="1.5" />
                <path d="m14 10 7-4v12l-7-4" />
                {!selected && <path d="m3 3 18 18" />}
              </>
            ) : (
              <>
                <rect x="3" y="4" width="18" height="12" rx="2" />
                <path d="M8 20h8M12 16v4M12 13V8M9.5 10.5 12 8l2.5 2.5" />
              </>
            )}
          </svg>
        )}
        lit={selected && sharing}
        stop={selected}
        onClick={() => {
          if (selected) onStopCamera();
          else if (activeChannelId && cameraKey) onStartCamera(activeChannelId);
          else if (activeChannelId) onStartScreen?.(activeChannelId);
        }}
        picker={cameraKey && canStart && selected && activeChannelId && (
          <DevicePicker
            name="camera"
            devices={state.cameraDevices}
            current={state.cameraDeviceId}
            onSelect={(deviceId) => onStartCamera(activeChannelId, deviceId)}
          />
        )}
      />
    );
  }
  return (
    <>
      {sourceKey("camera")}
      {canStart && activeChannelId && sharing && videoSource === "camera" && state.canFlipCamera && onFlipCamera && (
        <MediaKey title="Flip camera" label="Flip" glyph={<Glyph name="i-refresh" />} onClick={() => onFlipCamera(activeChannelId)} />
      )}
      {sourceKey("screen")}
    </>
  );
}

function Glyph({ name }: { name: string }): React.JSX.Element {
  return <span className="voice-glyph" aria-hidden="true"><Icon name={name} /></span>;
}

export function VoiceButton({
  agentLabel,
  active = false,
  disabled = false,
  checking = false,
  onClick,
}: {
  agentLabel: string;
  active?: boolean;
  disabled?: boolean;
  /** Readiness has no definite answer yet. The button stays usable: starting voice confirms. */
  checking?: boolean;
  onClick: () => void;
}): React.JSX.Element {
  const label = active
    ? `End voice with ${agentLabel}`
    : checking
      ? `Start voice with ${agentLabel} (checking availability)`
      : `Start voice with ${agentLabel}`;
  return (
    <button
      type="button"
      className={checking ? "composer__voice composer__voice--checking" : "composer__voice"}
      aria-label={label}
      aria-pressed={active}
      aria-busy={checking || undefined}
      title={label}
      disabled={disabled}
      onClick={onClick}
      data-testid="voice-start"
      data-readiness={checking ? "checking" : "confirmed"}
    >
      <Glyph name="i-voice" />
    </button>
  );
}

/**
 * A KNOWN LIMIT of this release: voice works with the agents of the mob the
 * gateway was launched with. A gateway that hosts other mobs serves voice
 * for that one mob only (its voice requests refuse another mob for every
 * caller), so the console does not ask for voice with an agent of another
 * mob. This is the sentence it shows there, in the place of the voice
 * button: what is not available, and where voice works, by the mob's name.
 */
export function voiceLimitedToLaunchMobReason(agentLabel: string, launchMobName: string | null | undefined): string {
  const where = launchMobName?.trim() || "this console's own team";
  return `Voice is not available for ${agentLabel} yet. For now it works with agents of ${where} only.`;
}

/**
 * The voice control of an agent voice cannot be started with, where the
 * console offers voice: shown in the place of {@link VoiceButton}, marked
 * unavailable, with the reason as its label and tooltip. It stays reachable
 * (not a disabled button, which a reader would skip and which shows no
 * tooltip): pressing it starts nothing and reports the reason.
 */
export function VoiceUnavailable({
  reason,
  onExplain,
}: {
  /** One or two sentences a person reads or hears: what is not available, and where voice works. */
  reason: string;
  onExplain?: () => void;
}): React.JSX.Element {
  return (
    <button
      type="button"
      className="composer__voice composer__voice--unavailable"
      aria-label={reason}
      aria-disabled="true"
      title={reason}
      onClick={() => onExplain?.()}
      data-testid="voice-unavailable"
    >
      <Glyph name="i-voice" />
    </button>
  );
}

/// A channel counts as speaking above this level and stops below the lower
/// one (RMS of the sampled waveform), so the colour does not flicker.
const SPEAKING_ON = 0.04;
const SPEAKING_OFF = 0.02;

function AudioWaveform({
  source,
  sampleWaveform,
  active,
}: {
  source: WaveformSource;
  sampleWaveform: WaveformSampler;
  active: boolean;
}): React.JSX.Element {
  const canvasRef = React.useRef<HTMLCanvasElement>(null);
  // Canvas colours come from the visualisation tokens (spec A2.3): the
  // waveform in viz-mid, the one speaking now in viz-live. Resolved again
  // when the theme or the variant changes.
  const tokens = useVizTokens(canvasRef);
  const reduced = useReducedMotion(canvasRef);
  React.useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const context = canvas.getContext("2d");
    if (!context) return;
    const samples = new Float32Array(512);
    let frame = 0;
    let lastDraw = -Infinity;
    let width = 0;
    let height = 0;
    let speaking = false;

    const resize = () => {
      const rect = canvas.getBoundingClientRect();
      width = rect.width;
      height = rect.height;
      const scale = Math.min(window.devicePixelRatio || 1, 2);
      canvas.width = Math.round(width * scale);
      canvas.height = Math.round(height * scale);
      context.setTransform(scale, 0, 0, scale, 0, 0);
      lastDraw = -Infinity;
      schedule();
    };
    const schedule = () => {
      if (!frame && width && height && !document.hidden) frame = window.requestAnimationFrame(draw);
    };
    const draw = (now: number) => {
      frame = 0;
      if (document.hidden || !width || !height) return;
      // A muted microphone and a connecting channel need one still line.
      // Keep showing received audio even when speaker playback is muted.
      if (active) schedule();
      if (now - lastDraw < (reduced ? 125 : 33)) return;
      lastDraw = now;
      samples.fill(0);
      if (active) sampleWaveform(source, samples);
      let energy = 0;
      for (let index = 0; index < samples.length; index += 1) energy += samples[index] * samples[index];
      const level = Math.sqrt(energy / samples.length);
      const nextSpeaking = active && (speaking ? level > SPEAKING_OFF : level > SPEAKING_ON);
      if (nextSpeaking !== speaking) {
        speaking = nextSpeaking;
        // Read by CSS for the channel's live mark; React never renders it.
        if (speaking) canvas.setAttribute("data-speaking", "true");
        else canvas.removeAttribute("data-speaking");
      }
      const colour = speaking ? tokens.live : tokens.mid;
      context.clearRect(0, 0, width, height);
      const middle = height / 2;
      context.strokeStyle = colour;
      context.globalAlpha = 0.35;
      context.lineWidth = 1;
      context.beginPath();
      context.moveTo(0, middle);
      context.lineTo(width, middle);
      context.stroke();
      context.globalAlpha = 1;
      context.lineWidth = 1.5;
      context.lineJoin = "round";
      context.lineCap = "round";
      context.beginPath();
      // Keep the same pixels per sample in Strip as on the full-size meter.
      // Otherwise quiet incoming speech disappears when the display shrinks.
      const headroom = Math.max(0, middle - 2);
      const gain = Math.max(17, headroom) * 2.4;
      for (let index = 0; index < samples.length; index += 1) {
        const x = index * width / (samples.length - 1);
        const amplitude = Math.max(-headroom, Math.min(headroom, samples[index] * gain));
        const y = middle - amplitude;
        if (index === 0) context.moveTo(x, y);
        else context.lineTo(x, y);
      }
      context.stroke();
    };
    resize();
    const observer = new ResizeObserver(resize);
    observer.observe(canvas);
    document.addEventListener("visibilitychange", schedule);
    return () => {
      document.removeEventListener("visibilitychange", schedule);
      window.cancelAnimationFrame(frame);
      observer.disconnect();
      canvas.removeAttribute("data-speaking");
    };
  }, [active, sampleWaveform, source, reduced, tokens]);

  return <canvas className={`voice-waveform voice-waveform--${source}`} ref={canvasRef} aria-hidden="true" />;
}

/// Memoised: the app root re-renders on every coalesced frame flush and on
/// each debounced draft publish, and the props here are stable references
/// (see ConsoleApp), so unchanged input skips the whole subtree.
export const VoiceBar = React.memo(function VoiceBar(props: VoiceBarProps): React.JSX.Element | null {
  const { state, sampleWaveform, onClose, onToggleMicrophone, onToggleSpeaker } = props;
  countRender("VoiceBar");
  if (!state.target && !state.error && !state.notice) return null;
  const active = state.phase === "active";
  const transitioning = state.phase === "requesting" || state.phase === "connecting";
  const status = state.phase === "requesting"
    ? "Allow microphone access"
    : state.phase === "connecting"
      ? state.connectionStage === "opening"
        ? "Starting voice"
        : state.connectionStage === "recovery"
          ? "Reconnecting"
          : "Connecting audio"
      : state.phase === "closing"
        ? "Ending voice"
        : active
          ? state.reconnecting
            ? "Reconnecting"
            : state.microphoneMuted ? "Microphone muted" : TALK_READY_STATUS
          : "Voice ended";
  // The microphone is open as soon as the phase is active; context
  // preparation is a secondary hint that never gates talking.
  const talkReady = active && !state.reconnecting && !state.microphoneMuted;
  const reconnecting = (active && state.reconnecting) || (state.phase === "connecting" && state.connectionStage === "recovery");
  const statusTone: Tone = state.phase === "error" ? "crit"
    : reconnecting ? "warn"
      : talkReady ? "live"
        : state.phase === "requesting" || state.phase === "connecting" ? "info"
          : "neutral";
  const preparation = state.contextPreparation;
  const contextState = !active || preparation === undefined ? null
    : state.contextStatusError ? "status_unavailable"
      : preparation === null ? "checking"
        : preparation.phase;
  const contextLabel = contextState === null ? null
    : contextState === "status_unavailable" ? "Context status unavailable"
      : contextState === "checking" || contextState === "preparing" ? "Context arriving"
        : contextState === "provider_acknowledged" ? "Context supplied"
          : contextState === "not_requested" ? "No summary pending"
            : "Context unavailable";
  const contextTitle = contextState === "checking"
    ? "Checking whether the agent's context is on its way. You can talk now."
    : contextState === "preparing"
      ? `The agent's context is ${CONTEXT_STAGE_TITLES[(preparation as { stage: keyof typeof CONTEXT_STAGE_TITLES }).stage]}. You can talk now; the model receives it as it arrives.`
      : contextState === "provider_acknowledged"
        ? "The voice provider acknowledged the initial context. This does not confirm recall or speech completion."
        : contextState === "not_requested"
          ? "No concurrent context preparation was requested for this call."
          : undefined;
  const contextMessage = !active ? null : state.contextStatusError ??
    (preparation?.phase === "failed" ? voiceContextFailureMessage(preparation.reason) : null);

  const { startedAt, onLayoutChange, focusAvailable, onSelectMicrophone, onSelectSpeaker } = props;
  const { activeChannelId, videoSource = "camera", camera } = state;
  const interactive = active && !reconnecting;
  const layout = !interactive || focusAvailable === false ? "strip" : props.layout ?? "strip";
  const sharing = interactive && camera === "sharing";
  const videoStatus = !interactive ? null
    : sharing ? `Sharing ${videoSource} with GPT Live`
      : camera === "requesting" ? (videoSource === "screen" ? "Choose a screen to share" : "Starting camera")
        : state.cameraError;
  const preview = sharing && layout !== "strip" ? state.videoPreview : null;
  const sourceName = videoSource === "screen" ? "Screen"
    : state.cameraDevices?.find(device => device.deviceId === state.cameraDeviceId)?.label
      || (state.cameraFacing === "user" ? "Front camera" : state.cameraFacing === "environment" ? "Rear camera" : "Camera");
  const audioReady = interactive && activeChannelId && focusAvailable !== false;
  const showControls = active || transitioning;
  const closeLabel = showControls ? "End voice conversation" : "Dismiss voice";
  return (
    <section
      className="voice-bar"
      aria-label={state.target ? `Voice with ${state.target.label}` : "Voice"}
      data-testid="voice-bar"
      data-phase={state.phase}
      data-voice-layout={layout}
    >
      <div className="voice-bar__body">
        <div className="voice-bar__header">
          <span className="voice-bar__name" title={state.target?.label}>
            {state.target ? <><span>Voice with </span><strong>{state.target.label}</strong></> : "Voice"}
          </span>
          {active && startedAt !== undefined && <Elapsed startedAt={startedAt} />}
          {interactive && focusAvailable !== false && onLayoutChange && (
            <div className="voice-bar__layouts" role="group" aria-label="Live layout">
              {(["strip", "stage", "focus"] as const).map(mode => (
                <button
                  key={mode}
                  type="button"
                  title={mode === "strip" ? "Compact controls" : mode === "stage" ? "Expand live media" : "Focus on live media beside the transcript"}
                  aria-pressed={layout === mode}
                  onClick={() => onLayoutChange(mode)}
                >
                  {mode === "strip" ? "Strip" : mode === "stage" ? "Stage" : "Focus"}
                </button>
              ))}
            </div>
          )}
        </div>
        {showControls && (
          <div className="voice-bar__display">
            {preview ? (
              <LivePreview
                key={activeChannelId}
                stream={preview}
                source={sourceName}
                caption={(props.provisionalSpeech ?? state.liveSpeech).at(-1)}
              />
            ) : (
              <div className="voice-bar__channels">
                <div className="voice-bar__channel">
                  <span>You</span>
                  <AudioWaveform source="microphone" sampleWaveform={sampleWaveform} active={talkReady} />
                </div>
                <div className="voice-bar__channel">
                  <span>Agent</span>
                  <AudioWaveform source="speaker" sampleWaveform={sampleWaveform} active={active} />
                </div>
              </div>
            )}
          </div>
        )}
        <div className="voice-bar__controls">
          {showControls && (
            <>
              <MediaKey
                title={state.microphoneMuted ? "Unmute microphone" : "Mute microphone"}
                label={state.microphoneMuted ? "Muted" : "Mic"}
                glyph={<Glyph name={state.microphoneMuted ? "i-mic-off" : "i-mic"} />}
                pressed={state.microphoneMuted}
                lit={talkReady}
                disabled={!active}
                onClick={onToggleMicrophone}
                picker={audioReady && activeChannelId && onSelectMicrophone && (
                  <DevicePicker
                    name="microphone"
                    current={state.microphoneDeviceId}
                    devices={state.microphoneDevices}
                    disabled={state.audioDevicePending}
                    onSelect={id => onSelectMicrophone(activeChannelId, id)}
                  />
                )}
              />
              <VideoControls {...props} />
              <MediaKey
                title={state.speakerMuted ? "Unmute speakers" : "Mute speakers"}
                label={state.speakerMuted ? "Silent" : "Speaker"}
                glyph={<Glyph name={state.speakerMuted ? "i-speaker-off" : "i-speaker"} />}
                pressed={state.speakerMuted}
                lit={interactive && !state.speakerMuted}
                disabled={!active}
                onClick={onToggleSpeaker}
                picker={audioReady && activeChannelId && onSelectSpeaker && (
                  <DevicePicker
                    name="speaker"
                    current={state.speakerDeviceId}
                    devices={state.speakerDevices}
                    disabled={state.audioDevicePending}
                    onSelect={id => onSelectSpeaker(activeChannelId, id)}
                  />
                )}
              />
            </>
          )}
          <button
            className="voice-bar__end"
            type="button"
            aria-label={closeLabel}
            title={closeLabel}
            onClick={onClose}
            disabled={state.phase === "closing"}
          >
            {active ? "End live" : transitioning ? "Cancel" : "Dismiss"}
          </button>
        </div>
        <div className="voice-bar__readout">
          <span className="voice-bar__status" role="status" data-testid="voice-status" data-tone={statusTone} data-talk-ready={talkReady || undefined}>
            <StatusMark tone={statusTone} className="voice-bar__mark" />
            <span className="voice-bar__status-text">{status}</span>
            {contextLabel && (
              <span
                className="voice-bar__context"
                data-context={contextState ?? undefined}
                data-context-stage={preparation?.phase === "preparing" ? preparation.stage : undefined}
                title={contextTitle}
              >{contextLabel}</span>
            )}
          </span>
          {videoStatus && (
            <span className="voice-bar__camera-status" role="status" data-tone={sharing ? "live" : state.cameraError ? "warn" : "info"}>
              {videoStatus}
            </span>
          )}
        </div>
      </div>
      {audioReady && state.inputCaption && (
        <div className="voice-bar__input-caption">
          <span>You · Live caption</span>
          <div className="voice-preview__tail">
            <span dir="auto" data-testid="voice-input-caption">{state.inputCaption}</span>
          </div>
        </div>
      )}
      {interactive && state.audioDeviceError && <p className="voice-bar__message voice-bar__message--error" role="alert">{state.audioDeviceError}</p>}
      {state.error && <p className="voice-bar__message voice-bar__message--error" role="alert">{state.error}</p>}
      {contextMessage && <p className="voice-bar__message voice-bar__message--error" role="alert">{contextMessage}</p>}
      {state.notice && <p className="voice-bar__message" role="status">{state.notice}</p>}
    </section>
  );
});
