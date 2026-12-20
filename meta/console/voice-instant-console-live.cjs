#!/usr/bin/env node
"use strict";

// Explicitly paid Console acceptance. No mocked RPC or provider, public
// webhook, human devices, or typed input. See voice-instant-console-live.md.
const assert = require("node:assert/strict");
const { spawnSync } = require("node:child_process");
const crypto = require("node:crypto");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { setTimeout: sleep } = require("node:timers/promises");
const {
  PRIMARY,
  LABEL,
  launchAutomaticGateway,
  instrumentBrowser,
  poll,
  speakEncoded,
  assertRetiredChannelGuard,
} = require("./voice-e2e-live.cjs");

const begin = Date.now();
const privateTag = "private-fixture-" + crypto.randomUUID();
let phase = "offline";
let failedCheck;

function check(ok, condition) {
  if (!ok) {
    failedCheck = condition;
    throw Error("check failed");
  }
}

// Only fixed labels and numeric measurements are safe for console logs.
// Never print browser exceptions, provider errors, event payloads, SDP or IDs.
function emit(step, metrics = {}) {
  const counts = Object.fromEntries(Object.entries(metrics).filter(([, v]) => Number.isFinite(v)));
  console.log(JSON.stringify({ step, ms: Date.now() - begin, ...counts }));
}

const READ = "Please read aloud the four digits you see in the video.";
const REPEAT = "Please repeat exactly the words marble and lighthouse.";
function childEnv(names) {
  return Object.fromEntries(
    names.filter((key) => process.env[key] !== undefined).map((key) => [key, process.env[key]]),
  );
}

// eSpeak NG's streaming output uses placeholder lengths for a non-seekable
// destination. Finalize its PCM WAV header before decodeAudioData.
function prompt(text) {
  const result = spawnSync("espeak-ng", ["--stdout", "-v", "en-us", "-s", "140", text], {
    env: childEnv(["PATH", "LD_LIBRARY_PATH", "ESPEAK_DATA_PATH", "SystemRoot"]),
    timeout: 5_000,
    maxBuffer: 1_000_000,
  });
  const wav = result.stdout;
  assert(result.status === 0 && wav.length > 44);
  assert(wav.toString("ascii", 0, 4) === "RIFF" && wav.toString("ascii", 8, 16) === "WAVEfmt ");
  assert(wav.toString("ascii", 36, 40) === "data" && wav.readUInt16LE(20) === 1);
  wav.writeUInt32LE(wav.length - 8, 4);
  wav.writeUInt32LE(wav.length - 44, 40);
  const seconds = (wav.length - 44) / wav.readUInt32LE(28);
  assert(seconds > 0 && seconds < 12);
  return wav.toString("base64");
}

// Executed in Chromium, after the upstream harness installed its real WebRTC,
// Web Audio analyser, silence clock and synthetic microphone.
function installVideo() {
  const state = window.voiceAcceptance;
  const microphone = navigator.mediaDevices.getUserMedia.bind(navigator.mediaDevices);
  state.cameraStarts = 0;
  state.micRequests = 0;
  state.channels = [];
  // The short-lived input caption may already have expired by the time the
  // spoken answer settles. Retain only timing, visibility and text parity.
  state.captions = [];
  const normalized = (text) => text.replace(/\s+/g, "").toLowerCase();
  const captions = new MutationObserver(() => {
    const row = document.querySelector('[data-testid="voice-input-caption"]');
    if (!row?.getClientRects().length) return;
    const text = normalized(row.textContent || "");
    if (text.length < 3) return;
    const inputs = state.events.filter((e) => e.type === "session.input_transcript.delta" && !e.item_id);
    const last = inputs.at(-1);
    if (!last || state.captions.at(-1)?.at === last.at) return;
    const spoken = normalized(inputs.map((e) => e.delta ?? "").join(""));
    if (spoken.includes(text)) state.captions.push({ at: last.at });
  });
  captions.observe(document, { subtree: true, childList: true, characterData: true });
  // Observe the original answered RPC before returning it to Console. This
  // does not manufacture a receipt, modify the payload, or delay activation
  // waiting for a media packet. The statistics snapshot starts synchronously.
  const json = Response.prototype.json;
  Response.prototype.json = async function (...args) {
    const body = await json.apply(this, args);
    if (
      this.url.endsWith("/console/rpc") &&
      body?.id?.startsWith?.("meta/live/status:") &&
      body.result?.phase === "active" &&
      body.result.handle?.activation_receipt &&
      !state.authorization
    ) {
      const input = state.output?.stream.getAudioTracks()[0];
      const attached = state.peers[0].getSenders().some((sender) => sender.track === input);
      const samples = state.samples.filter((sample) => sample.kind === "microphone");
      state.authorization = {
        attachedDisabled: attached && input?.readyState === "live" && !input.enabled,
        noEarlyEnable: !state.timeline.some((entry) => entry.name === "mic-enabled"),
        clockRunning:
          state.capture.state === "running" &&
          state.zero.gain.value === 0 &&
          state.inputClocks.length === 1 &&
          !state.inputClocks[0].stopped,
        pcmSamples: samples.length,
        zeroPcm: samples.every((sample) => sample.rms === 0),
        noEarlyTranscript: !state.events.some((e) => e.type !== "session.started"),
      };
      state.mark("gateway-authorized");
      state.preAuthStats = state.stats().catch(() => null);
    }
    return body;
  };
  const setRemote = RTCPeerConnection.prototype.setRemoteDescription;
  RTCPeerConnection.prototype.setRemoteDescription = function (...args) {
    const track = state.output?.stream.getAudioTracks()[0];
    state.disabledAtAnswer = !!track && !track.enabled && this.getSenders().some((sender) => sender.track === track);
    return setRemote.apply(this, args);
  };
  const channel = RTCPeerConnection.prototype.createDataChannel;
  RTCPeerConnection.prototype.createDataChannel = function (...args) {
    const c = channel.apply(this, args);
    state.channels.push(c);
    return c;
  };
  navigator.mediaDevices.getUserMedia = async (constraints) => {
    if (!constraints.video) {
      state.micRequests++;
      return microphone(constraints);
    }
    state.cameraStarts++;
    if (!state.digits || state.cameraStarts !== 1 || constraints.audio) throw Error("unexpected capture");
    const canvas = document.createElement("canvas");
    canvas.width = 960;
    canvas.height = 540;
    const ctx = canvas.getContext("2d");
    const draw = () => {
      ctx.fillStyle = "white";
      ctx.fillRect(0, 0, 960, 540);
      ctx.fillStyle = "black";
      ctx.font = "bold 245px sans-serif";
      ctx.textAlign = "center";
      ctx.fillText(state.digits, 480, 350);
      ctx.fillStyle = "#207ca4";
      ctx.fillRect((performance.now() / 10) % 910, 480, 40, 12);
    };
    draw();
    const stream = canvas.captureStream(10);
    state.camera = stream.getVideoTracks()[0];
    state.animation = setInterval(() => {
      if (state.camera.readyState === "ended") clearInterval(state.animation);
      else draw();
    }, 100);
    return stream;
  };
  state.stats = async () => {
    const peer = state.peers[0];
    const stats = await peer.getStats();
    const result = {
      audioSent: 0,
      audioReceived: 0,
      bytesReceived: 0,
      bytesSent: 0,
      frames: 0,
      videoBytes: 0,
      h264: false,
      micLive: false,
      cameraLive: false,
    };
    for (const r of stats.values()) {
      if (r.type === "outbound-rtp" && r.kind === "video") {
        result.frames += r.framesEncoded ?? 0;
        result.videoBytes += r.bytesSent ?? 0;
        if (r.framesEncoded > 0) result.h264 = stats.get(r.codecId)?.mimeType?.toLowerCase() === "video/h264";
      }
      if (r.type === "outbound-rtp" && r.kind === "audio") {
        result.audioSent += r.packetsSent ?? 0;
        result.bytesSent += r.bytesSent ?? 0;
      }
      if (r.type === "inbound-rtp" && r.kind === "audio") {
        result.audioReceived += r.packetsReceived ?? 0;
        result.bytesReceived += r.bytesReceived ?? 0;
      }
    }
    const live = (kind) =>
      peer.getSenders().some((s) => s.track?.kind === kind && s.track.enabled && s.track.readyState === "live");
    result.micLive = live("audio");
    result.cameraLive = live("video");
    return result;
  };
  state.turn = (mark) => {
    const events = state.events.filter((e) => e.peer === mark.peer && e.at >= mark.at);
    const incoming = events.filter((e) => e.type === "session.input_transcript.delta");
    const outgoing = events.filter((e) => e.type === "session.output_transcript.delta");
    const input = incoming
      .map((e) => e.delta || "")
      .join("")
      .trim();
    const output = outgoing
      .map((e) => e.delta || "")
      .join("")
      .toLowerCase();
    const words = "zero one two three four five six seven eight nine".split(" ");
    const digits = output
      .replace(/\b(?:zero|one|two|three|four|five|six|seven|eight|nine)\b/g, (w) => String(words.indexOf(w)))
      .replace(/\D/g, "");
    // Chromium can report zero totalAudioEnergy while Web Audio decodes
    // audible speech. Measure samples on this peer's actual remote track
    // during the answer and verify traffic separately on both RTP legs.
    const samples = state.samples.filter((s) => s.peer === mark.peer && s.at >= mark.at);
    const first = outgoing.at(0)?.at ?? Infinity,
      last = outgoing.at(-1)?.at ?? Infinity;
    return {
      unkeyedInput: incoming.some((e) => !e.item_id),
      visibleCaption: state.captions.some((c) => c.at >= mark.at),
      inputSpeech: input.length > 2,
      outputSpeech: output.trim().length > 2,
      settled: performance.now() - last > 2800,
      readDigits: digits === state.digits,
      repeatedPhrase: /\bmarble[\s,.:;!-]+(?:and\s+)?light\s*house\b/i.test(output),
      micSamples: samples.filter((s) => s.kind === "microphone" && s.rms > 0.01).length,
      speakerSamples: samples.filter(
        (s) => s.kind === "speaker" && s.rms > 0.005 && s.at >= first - 500 && s.at <= last + 1750,
      ).length,
      unmuted: state.gains.some((g) => g.gain.value > 0),
      failed: state.events.some((e) => e.type === "error"),
    };
  };
}

// Keep private data in the browser. Only predicates and counts cross this
// boundary. The one public connection reference is required and never logged.
function auditChannel(s = window.voiceAcceptance) {
  const allowed = ["session.started", "session.input_transcript.delta", "session.output_transcript.delta"];
  const start = s.events.find((e) => e.type === "session.started")?.session;
  const policy = start?.client?.data_channel;
  const selected = policy?.allowed_server_events;
  const server = Array.isArray(selected)
    ? selected.map((v) => (typeof v === "string" ? v : (v?.type ?? v?.event_type)))
    : [];
  const marker = /^Wait for the user to speak\. Keep this connection reference private\. [0-9a-f]{64}$/;
  const privateSetting = (item) => {
    if (!item || typeof item !== "object") return false;
    return Object.entries(item).some(([key, value]) => {
      if (key === "instructions") return !marker.test(value);
      if (
        [
          "history",
          "session_instructions",
          "authorization",
          "client_secret",
          "auth_binding",
          "activation_receipt",
          "pending_receipt",
          "tool_choice",
          "context_summary",
        ].includes(key)
      )
        return true;
      if (key === "tools" && Array.isArray(value) && value.length) return true;
      return privateSetting(value);
    });
  };
  const text = s.events.map((e) => e.delta ?? "").join("");
  const canary = /private-fixture-|never say this private marker|when asked to read digits|no unsolicited greeting/i;
  return {
    publicMarkerOnly: marker.test(start?.instructions),
    privateSettings:
      !!start?.input?.length ||
      s.events.some(privateSetting) ||
      canary.test(JSON.stringify(s.events)) ||
      canary.test(text),
    commandsDisabled: Array.isArray(policy?.allowed_client_events) && policy.allowed_client_events.length === 0,
    exactAllowlist: server.length === allowed.length && allowed.every((type) => server.includes(type)),
    unexpectedEvents: s.events.filter((e) => !allowed.includes(e.type)).length,
    browserCommands: s.sends.length,
    inputDeltas: s.events.filter((e) => e.type === allowed[1]).length,
    outputDeltas: s.events.filter((e) => e.type === allowed[2]).length,
  };
}
function channelSafe(audit) {
  return (
    audit.publicMarkerOnly &&
    !audit.privateSettings &&
    audit.commandsDisabled &&
    audit.exactAllowlist &&
    !audit.unexpectedEvents &&
    !audit.browserCommands
  );
}

// Observe the Console's original RPCs. Keep opaque identity, ticket, and
// receipt values in memory only for the equality checks and retirement read.
function observe(page) {
  const rows = [];
  const index = new WeakMap();
  const names = {
    "meta/console/voice/readiness": "ready",
    "meta/console/voice/prepare": "prepare",
    "meta/console/voice/open": "open",
    "meta/live/playback_owner/register": "register",
    "live/webrtc/answer": "claim",
    "meta/console/voice/answer_received": "received",
    "meta/live/status": "status",
    "meta/console/voice/close": "close",
  };
  page.on("request", (req) => {
    if (!req.url().endsWith("/console/rpc") || req.method() !== "POST") return;
    try {
      const { method, params } = req.postDataJSON();
      if (!Object.hasOwn(names, method)) return;
      const row = { name: names[method], params };
      index.set(req, row);
      rows.push(row);
    } catch {}
  });
  page.on("response", async (res) => {
    const row = index.get(res.request());
    if (!row) return;
    try {
      const data = await res.json();
      row.result = data.result;
      row.replied = true;
    } catch {
      row.unreadable = true;
    }
  });
  return {
    all: (name) => rows.filter((row) => row.name === name),
    first: (name) => rows.find((row) => row.name === name),
  };
}

const button = (page, name) => page.getByRole("button", { name, exact: true });
const stats = (page) => page.evaluate(() => window.voiceAcceptance.stats());

async function question(page, encoded, expected) {
  const before = await stats(page);
  const mark = await speakEncoded(page, [encoded]);
  await sleep(Math.ceil(mark.scheduledDurationMs));
  await page.waitForFunction(
    ({ mark, expected }) => {
      // An initial acknowledgment can precede the actual answer. Keep
      // listening to this one turn without prompting the model again.
      const state = window.voiceAcceptance.turn(mark);
      return state.failed || (state.outputSpeech && state[expected] && state.settled);
    },
    { mark, expected },
    { timeout: 25000 },
  );
  const signal = await page.evaluate((mark) => window.voiceAcceptance.turn(mark), mark);
  const after = await stats(page);
  emit(phase, {
    micSamples: signal.micSamples,
    speakerSamples: signal.speakerSamples,
    received: after.audioReceived - before.audioReceived,
    sent: after.audioSent - before.audioSent,
  });
  check(!signal.failed && signal.inputSpeech && signal.outputSpeech && signal.settled, "transcribed both directions");
  check(signal.micSamples >= 4 && signal.speakerSamples >= 4 && signal.unmuted, "audible PCM in both directions");
  check(
    after.bytesReceived > before.bytesReceived && after.bytesSent > before.bytesSent &&
      after.audioReceived > before.audioReceived && after.audioSent > before.audioSent,
    "bidirectional audio RTP",
  );
  return { signal, after };
}

async function start(page, gateway, rpc) {
  const startName = "Start voice with " + LABEL;
  phase = "open-console";
  // Playwright does not order separate init scripts. Install both test
  // functions in one script before Console loads, with no dynamic data.
  await page.addInitScript({ content: `(${instrumentBrowser})({prepared:true}); (${installVideo})();` });
  await page.goto(gateway.url + "/console", { waitUntil: "domcontentloaded" });
  await page.getByTestId("chat-composer:" + PRIMARY).waitFor({ timeout: 30000 });
  check(
    await page.evaluate(() =>
      RTCRtpSender.getCapabilities("video")?.codecs.some((c) => c.mimeType.toLowerCase() === "video/h264"),
    ),
    "browser H.264",
  );
  phase = "prepare";
  await poll("preparation", () => rpc.first("prepare")?.replied || rpc.first("prepare")?.unreadable, 30000, 50);
  const ready = rpc.first("ready")?.result;
  const ticket = rpc.first("prepare");
  check(ready?.instant_connect && ready.webrtc_camera, "gateway advertises Instant Connect and video");
  check(ticket.result?.startup === "automatic", "prepared startup automatic");
  check(
    ticket.result?.preparation_id && ticket.result.answer_sdp && ticket.result.expires_at > Date.now() / 1000,
    "valid real prepared connection",
  );
  check(
    ticket.params.identity === PRIMARY &&
      /m=audio/.test(ticket.params.offer_sdp) &&
      /H264\/90000/i.test(ticket.params.offer_sdp),
    "prepared SDP offers both",
  );
  await button(page, startName).waitFor();
  const before = await page.evaluate(() => {
    const s = window.voiceAcceptance;
    return {
      peers: s.peers.length,
      mic: s.micRequests,
      camera: s.cameraStarts,
      tracks: s.peers.flatMap((p) => p.getSenders().filter((x) => x.track)).length,
      remote: s.peers.some((p) => p.remoteDescription !== null),
      applied: s.timeline.some((e) => e.name === "set-remote:start"),
      events: s.events.length,
    };
  });
  emit("prepared", { peers: before.peers, tracks: before.tracks });
  check(
    before.peers === 1 &&
      !before.mic &&
      !before.camera &&
      !before.remote &&
      !before.applied &&
      !before.tracks &&
      !before.events &&
      !rpc.first("open") &&
      !rpc.first("claim"),
    "no capture, connection or activation before Start",
  );

  phase = "start";
  const clicked = Date.now();
  await button(page, startName).click();
  await page.getByTestId("voice-bar").and(page.locator('[data-phase="active"]')).waitFor({ timeout: 35000 });
  const handle = await poll(
    "active",
    () => rpc.all("status").find((r) => r.result?.phase === "active")?.result.handle,
    2000,
    25,
  );
  const open = rpc.first("open"),
    claim = rpc.first("claim");
  check(
    open.result?.execution_mode === "client_context" &&
      open.result?.webrtc_camera &&
      open.result?.target_identity === PRIMARY,
    "voice target",
  );
  check(
    handle?.activation_receipt && handle.channel_id === open.result.channel_id && handle.target_identity === PRIMARY,
    "active session receipt",
  );
  check(
    claim?.params.preparation_id === ticket.result.preparation_id &&
      claim.params.offer_sdp === ticket.params.offer_sdp &&
      claim.result?.answer_sdp === ticket.result.answer_sdp,
    "gateway claimed original prepared peer",
  );
  check(rpc.first("received")?.result?.accepted === true, "gateway accepted answer");
  await page.waitForFunction(
    () => window.voiceAcceptance.events.some((e) => e.type === "session.started" || e.type === "error"),
    null,
    { timeout: 15000 },
  );
  const active = await page.evaluate((expectedId) => {
    const s = window.voiceAcceptance;
    const starts = s.events.filter((e) => e.type === "session.started");
    return {
      sessionHintMatched: /^live_[A-Za-z0-9_-]{1,128}$/.test(expectedId) && starts[0]?.session?.id === expectedId,
      peers: s.peers.length,
      starts: starts.length,
      model12: starts[0]?.session?.model === "gpt-live-1.2",
      channel: s.channels[0]?.readyState === "open",
      mic: s.micRequests,
      camera: s.cameraStarts,
      applied: s.timeline.filter((e) => e.name === "set-remote:end").length,
      failed: s.events.some((e) => e.type === "error"),
    };
  }, claim.params.prepared_session_id);
  const audio = await stats(page);
  emit("activated", { clickToReadyMs: Date.now() - clicked });
  check(active.sessionHintMatched, "claimed session matches data channel start");
  check(
    active.peers === 1 &&
      active.starts === 1 &&
      active.model12 &&
      active.channel &&
      active.applied === 1 &&
      !active.failed,
    "one prepared Live 1.2 connection",
  );
  check(
    active.mic === 1 && audio.micLive && !active.camera && !audio.cameraLive && !audio.frames && !audio.videoBytes,
    "only mic after Start",
  );

  phase = "automatic-gating";
  const gating = await page.evaluate(async () => {
    const s = window.voiceAcceptance;
    const before = await s.preAuthStats;
    const position = (name) => s.timeline.findIndex((entry) => entry.name === name);
    return {
      ...s.authorization,
      disabledAtAnswer: s.disabledAtAnswer,
      silentAudioPackets: before?.audioSent ?? 0,
      enabledAfterReceipt:
        position("gateway-authorized") >= 0 && position("mic-enabled") > position("gateway-authorized"),
    };
  });
  emit("authorization", { silentAudioPackets: gating.silentAudioPackets, pcmSamples: gating.pcmSamples });
  check(
    gating.disabledAtAnswer && gating.attachedDisabled && gating.noEarlyEnable && gating.enabledAfterReceipt,
    "disabled microphone from answer through active receipt",
  );
  check(
    gating.clockRunning &&
      gating.silentAudioPackets > 0 &&
      gating.pcmSamples > 0 &&
      gating.zeroPcm &&
      gating.noEarlyTranscript,
    "silent pre-authorization RTP",
  );
  const initialPolicy = await page.evaluate(auditChannel);

  check(channelSafe(initialPolicy), "no private settings or unexpected RTC events at start");

  return { handle, open };
}

async function verifyMedia(page, rpc, prompts) {
  phase = "share-camera";
  // Neither the gateway, the model instructions, nor the sound fixtures receive this challenge.
  const digits = String(crypto.randomInt(1000, 10000));
  await page.evaluate((d) => {
    window.voiceAcceptance.digits = d;
  }, digits);
  await button(page, "Share camera with GPT Live").click();
  await button(page, "Stop sharing camera").waitFor({ timeout: 10000 });
  await page.waitForFunction(async () => (await window.voiceAcceptance.stats()).frames > 10, null, {
    timeout: 12000,
  });
  await sleep(1100);
  const video = await stats(page);
  emit("sharing", { frames: video.frames, videoBytes: video.videoBytes });
  check(
    video.h264 && video.cameraLive && video.videoBytes > 0 && video.micLive,
    "camera sending H.264 with live audio",
  );
  phase = "digits";
  const first = await question(page, prompts.read, "readDigits");

  phase = "stop-camera";
  await button(page, "Stop sharing camera").click();
  await page.waitForFunction(() => window.voiceAcceptance.camera?.readyState === "ended", null, { timeout: 5000 });
  await sleep(1200);
  const stopped = await stats(page);
  emit("camera-stopped", { frames: stopped.frames });
  check(!stopped.cameraLive && stopped.micLive, "camera released without ending audio");
  phase = "audio-after-video";
  const second = await question(page, prompts.repeat, "repeatedPhrase");
  check(
    second.after.frames === stopped.frames && !second.after.cameraLive && second.after.micLive,
    "zero new video after Stop",
  );
  check(
    [first, second].every(({ signal }) => !signal.unkeyedInput || signal.visibleCaption),
    "unkeyed Live input appears as a visible caption",
  );
  check(first.signal.readDigits, "read all four undisclosed digits exactly");
  check(second.signal.repeatedPhrase, "new answer includes both requested words");
  check(
    ["prepare", "open", "claim", "received"].every((k) => rpc.all(k).length === 1),
    "single-use prepared transport",
  );
  check(
    await page.evaluate(() => {
      const s = window.voiceAcceptance;
      return (
        s.peers.length === 1 &&
        s.micRequests === 1 &&
        s.cameraStarts === 1 &&
        s.events.filter((e) => e.type === "session.started").length === 1 &&
        !s.events.some((e) => e.type === "error")
      );
    }),
    "one session, one capture per device, no provider error",
  );
}

async function hangup(page, gateway, rpc, { handle, open }) {
  const bar = page.getByTestId("voice-bar");
  phase = "hangup";
  await button(page, "End voice conversation").click();
  await poll(
    "close",
    () =>
      rpc
        .all("close")
        .find(
          (r) =>
            r.params.request_id === open.params.request_id &&
            r.params.identity === PRIMARY &&
            r.result?.phase === "closed",
        ),
    10000,
    25,
  );
  await page.waitForFunction(
    () => {
      const s = window.voiceAcceptance;
      return (
        s.channels[0].readyState === "closed" &&
        s.peers[0].connectionState === "closed" &&
        s.camera.readyState === "ended" &&
        s.inputs.every((input) => input.stream.getTracks().every((t) => t.readyState === "ended")) &&
        s.contexts.every((c) => c.state === "closed")
      );
    },
    null,
    { timeout: 5000 },
  );
  const finalPolicy = await page.evaluate(auditChannel);
  emit("final-policy", { inputDeltas: finalPolicy.inputDeltas, outputDeltas: finalPolicy.outputDeltas });
  check(
    channelSafe(finalPolicy) && finalPolicy.inputDeltas > 0 && finalPolicy.outputDeltas > 0,
    "only permitted RTC events through hangup",
  );
  await bar.waitFor({ state: "detached", timeout: 5000 });
  check((await page.getByTestId("voice-input-caption").count()) === 0, "input caption cleared after hangup");

  await page.evaluate(async () => {
    const s = window.voiceAcceptance;
    clearInterval(s.animation);
    await s.capture.close();
  });
  await page.close();
  phase = "retirement";
  const response = await fetch(gateway.url + "/console/rpc", {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({
      jsonrpc: "2.0",
      id: "retired",
      method: "meta/live/status",
      params: { identity: PRIMARY, channel_id: handle.channel_id, activation_receipt: handle.activation_receipt },
    }),
    signal: AbortSignal.timeout(10000),
  });
  check(response.status === 200, "retired channel status HTTP");
  assertRetiredChannelGuard(await response.json());
  emit("closed");
}

async function exercise(page, gateway, prompts) {
  const rpc = observe(page);
  let pageErrors = 0;
  page.on("pageerror", () => pageErrors++);
  try {
    const active = await start(page, gateway, rpc);
    await verifyMedia(page, rpc, prompts);
    await hangup(page, gateway, rpc, active);
    check(!pageErrors, "no Console errors");
  } finally {
    // Attempt a real UI close even when an assertion failed. Gateway shutdown
    // and disposal of the isolated workspace follow in the outer finally.
    if (!page.isClosed()) {
      const end = button(page, "End voice conversation");
      if (await end.isVisible().catch(() => false)) {
        await end.click({ timeout: 2000 }).catch(() => {});
        await poll(
          "best effort close",
          () => rpc.all("close").some((r) => r.result?.phase === "closed"),
          6000,
          50,
        ).catch(() => {});
      }
      await page.close().catch(() => {});
    }
  }
}

function selfTest() {
  const start = {
    type: "session.started",
    session: {
      instructions: "Wait for the user to speak. Keep this connection reference private. " + "a".repeat(64),
      client: {
        data_channel: {
          allowed_client_events: [],
          allowed_server_events: [
            { type: "session.started" },
            { type: "session.input_transcript.delta" },
            { type: "session.output_transcript.delta" },
          ],
        },
      },
    },
  };
  const fixture = { events: [start], sends: [] };
  check(channelSafe(auditChannel(fixture)), "public event fixture");
  check(
    !channelSafe(auditChannel({ ...fixture, events: [start, { type: "session.usage.updated" }] })),
    "unpermitted event fixture",
  );
  check(
    !channelSafe(
      auditChannel({ ...fixture, events: [start, { type: "session.input_transcript.delta", delta: privateTag }] }),
    ),
    "private canary fixture",
  );
  check(!channelSafe(auditChannel({ ...fixture, sends: [{}] })), "unauthorized command fixture");

  const policy = start.session.client.data_channel;
  policy.allowed_client_events = ["session.close"];
  check(!channelSafe(auditChannel(fixture)), "disallowed browser permissions fixture");
  policy.allowed_client_events = [];
  start.session.instructions = privateTag;
  check(!channelSafe(auditChannel(fixture)), "private instructions fixture");
}

async function paid(prompts) {
  phase = "configuration";
  const binary = process.env.META_VOICE_GATEWAY_BIN;
  const browserPath = process.env.BROWSER;
  const key = process.env.OPENAI_API_KEY;
  delete process.env.OPENAI_API_KEY;
  delete process.env.OPENAI_API_KEY_OLD;
  delete process.env.DEBUG;
  delete process.env.PWDEBUG;
  check(key && binary, "OPENAI_API_KEY and META_VOICE_GATEWAY_BIN required");
  check(path.isAbsolute(binary) && (!browserPath || path.isAbsolute(browserPath)), "absolute executable paths");
  fs.accessSync(binary, fs.constants.X_OK);
  if (browserPath) fs.accessSync(browserPath, fs.constants.X_OK);
  const work = fs.mkdtempSync(path.join(os.tmpdir(), "meta-console-instant-"));
  let browser, gateway;
  const env = {
    HOME: work,
    TMPDIR: work,
    PATH: process.env.PATH,
    LANG: "C.UTF-8",
    XDG_CONFIG_HOME: path.join(work, "config"),
    XDG_CACHE_HOME: path.join(work, "cache"),
    XDG_DATA_HOME: path.join(work, "data"),
  };
  try {
    phase = "browser";
    const { chromium } = require("playwright");
    browser = await chromium.launch({
      headless: true,
      executablePath: browserPath,
      env,
      args: ["--autoplay-policy=no-user-gesture-required"],
    });
    const page = await browser.newPage({ viewport: { width: 1300, height: 920 } });
    page.setDefaultTimeout(15000);
    phase = "gateway";
    const instructions =
      "Answer briefly in English. When asked to read digits, say each digit once, in order, with no other words. No unsolicited greeting. Never say this private marker: " +
      privateTag;
    gateway = await launchAutomaticGateway(binary, key, work, env, instructions);
    emit("gateway-ready");
    await exercise(page, gateway, prompts);
  } finally {
    try {
      await browser?.close();
    } finally {
      try {
        await gateway?.stop();
      } finally {
        fs.rmSync(work, { recursive: true, force: true, maxRetries: 3 });
      }
    }
  }
}

async function main(args) {
  check(args.length === 1 && ["--paid", "--check"].includes(args[0]), "choose --check or --paid");
  process.umask(0o077);
  selfTest();
  phase = "synthetic-audio";
  const prompts = { read: prompt(READ), repeat: prompt(REPEAT) };
  if (args[0] === "--check") return emit("offline-check-passed");
  await paid(prompts);
  emit("passed");
}

if (require.main === module)
  main(process.argv.slice(2)).catch(() => {
    process.exitCode = 1;
    console.error(JSON.stringify({ step: "failed", phase, condition: failedCheck }));
  });
