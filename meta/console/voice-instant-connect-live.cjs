#!/usr/bin/env node
"use strict";

// Opt-in, paid, automatic startup. Exercises the Console's real preparation
// helper and a provider peer, independently of the private webhook route.
// See voice-instant-connect-live.md. Never print the underlying exception:
// WebRTC, browser or HTTP errors can include signaling or provider content.
const assert = require("node:assert/strict");
const { spawnSync } = require("node:child_process");
const { randomInt } = require("node:crypto");
const path = require("node:path");
const { setTimeout: sleep } = require("node:timers/promises");

const MODEL = "gpt-live-1.2";
const READ = "Please read aloud the four digits you see in the video.";
const REPEAT = "I stopped the video. Please say the words, marble and lighthouse.";
const WORDS = ["zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine"];

function spokenDigits(text) {
  return text.toLowerCase()
    .replace(/\b(?:zero|one|two|three|four|five|six|seven|eight|nine)\b/g, w => String(WORDS.indexOf(w)))
    .replace(/\D/g, "");
}

function heardPhrase(text) {
  return /\bmarble[\s,.:;!-]+(?:and\s+)?light\s*house\b/i.test(text);
}

function childEnv(names) {
  return Object.fromEntries(names.filter(key => process.env[key] !== undefined).map(key => [key, process.env[key]]));
}

// eSpeak NG's streaming output uses placeholder lengths for a non-seekable
// destination. Finalize its PCM WAV header before decodeAudioData.
function prompt(text) {
  const result = spawnSync("espeak-ng", ["--stdout", "-v", "en-us", "-s", "140", text], {
    env: childEnv(["PATH", "LD_LIBRARY_PATH", "ESPEAK_DATA_PATH", "SystemRoot"]),
    timeout: 5_000, maxBuffer: 1_000_000,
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

function validateTicket(status, ticket, now) {
  assert(status === 201 && ticket && !ticket.session && typeof ticket.id === "string" && ticket.id);
  assert(ticket.transport?.type === "webrtc" && typeof ticket.transport.sdp === "string" && ticket.transport.sdp.trim());
  assert(Number.isSafeInteger(ticket.expires_at) && ticket.expires_at * 1000 > now);
  // A test-only preparation handle. The provider ticket ID is never a session ID.
  return { preparation_id: "test-offer", answer_sdp: ticket.transport.sdp, expires_at: ticket.expires_at };
}

function singlePreparation(request) {
  let used = false;
  return async offer => {
    assert(!used);
    used = true;
    assert(typeof offer === "string" && /^m=audio /m.test(offer) && /^m=video /m.test(offer) && /H264\/90000/i.test(offer));
    const response = await request({
      transport: { type: "webrtc", sdp: offer },
      session: {
        model: MODEL,
        instructions: "Answer briefly in English. When asked to read digits, say each digit once, in order, with no other words.",
      },
    });
    return validateTicket(response.status, await response.json(), Date.now());
  };
}

// Runs inside Chromium. Only synthetic sound and a generated card may enter
// the peer. The connection request and its authorization stay in Node.
async function setup() {
  const codecs = () => RTCRtpSender.getCapabilities("video")?.codecs ?? [];
  if (!codecs().some(c => c.mimeType.toLowerCase() === "video/h264")) return false;
  const slot = liveModule.createInstantConnect({
    createPeerConnection: () => new RTCPeerConnection(),
    now: Date.now,
    setTimeout: (fn, ms) => window.setTimeout(fn, ms),
    clearTimeout: timer => window.clearTimeout(timer),
    camera: { codecs },
    rpc: (method, args) => {
      if (method !== "meta/console/voice/prepare" || args.identity !== "test-agent") throw Error();
      return window.prepare(args.offer_sdp);
    },
  }, () => {});
  await slot.prepare("test-agent", { webrtcCamera: true });
  const call = slot.take("test-agent");
  if (!call || slot.take("test-agent")) return false;
  const { peer, channel, sender, camera, answerSdp } = call;
  if (peer.remoteDescription || peer.getSenders().some(s => s.track)) return false;

  let audio, mic, timer, card, model, lastSpeech, closed = false, failed = false;
  let starts = 0;
  let output = "";
  channel.onmessage = event => {
    try {
      const message = JSON.parse(event.data);
      if (message.type === "session.started") {
        starts++;
        model = message.session?.model;
      } else if (message.type === "session.output_transcript.delta" && typeof message.delta === "string") {
        output = (output + message.delta).slice(-2048);
        lastSpeech = performance.now();
      } else if (message.type === "session.closed") closed = true;
      else if (message.type === "error") failed = true;
    } catch { failed = true; }
  };
  peer.ontrack = ({ track }) => {
    document.querySelector("audio").srcObject = new MediaStream([track]);
  };
  window.testCall = {
    async start() {
      audio = new AudioContext();
      await audio.resume();
      mic = audio.createMediaStreamDestination();
      await Promise.all([
        sender.replaceTrack(mic.stream.getAudioTracks()[0]),
        peer.setRemoteDescription({ type: "answer", sdp: answerSdp }),
      ]);
    },
    async share(digits) {
      const canvas = document.createElement("canvas");
      canvas.width = 960;
      canvas.height = 540;
      const ctx = canvas.getContext("2d");
      function paint() {
        ctx.fillStyle = "white";
        ctx.fillRect(0, 0, canvas.width, canvas.height);
        ctx.fillStyle = "black";
        ctx.font = "bold 245px sans-serif";
        ctx.textAlign = "center";
        ctx.fillText(digits, 480, 350);
        ctx.fillStyle = "#207ca4";
        ctx.fillRect((performance.now() / 10) % 910, 480, 40, 12);
      }
      paint();
      timer = setInterval(paint, 100);
      card = canvas.captureStream(10).getVideoTracks()[0];
      await camera.startVideo(async () => card);
    },
    async say(base64) {
      const source = audio.createBufferSource();
      source.buffer = await audio.decodeAudioData(Uint8Array.from(atob(base64), c => c.charCodeAt(0)).buffer);
      source.connect(mic);
      output = "";
      lastSpeech = undefined;
      await new Promise(resolve => { source.onended = resolve; source.start(); });
      source.disconnect();
    },
    async stopVideo() {
      clearInterval(timer);
      await camera.stopCamera();
      return card.readyState === "ended" && !camera.sharing &&
        peer.getSenders().every(s => s.track?.kind !== "video");
    },
    async read() {
      if (failed || closed || starts > 1 || ["failed", "closed"].includes(peer.connectionState)) throw Error();
      const stats = await peer.getStats();
      let sent = 0, energy = 0, frames = 0, h264 = false;
      for (const row of stats.values()) {
        if (row.type === "outbound-rtp" && row.kind === "video") {
          frames += row.framesEncoded ?? 0;
          if (row.framesEncoded > 0 && stats.get(row.codecId)?.mimeType?.toLowerCase() === "video/h264") h264 = true;
        }
        if (row.type === "outbound-rtp" && row.kind === "audio") sent += row.packetsSent ?? 0;
        if (row.type === "inbound-rtp" && row.kind === "audio") energy += row.totalAudioEnergy ?? 0;
      }
      return {
        starts, model, sent, energy, frames, h264, output,
        active: peer.connectionState === "connected" && channel.readyState === "open" &&
          sender.track?.readyState === "live" && sender.track.enabled,
        video: camera?.available && camera.sharing,
        settled: lastSpeech !== undefined && performance.now() - lastSpeech > 2800,
      };
    },
    async finish() {
      clearInterval(timer);
      card?.stop();
      mic?.stream.getTracks().forEach(track => track.stop());
      call.abort.abort();
      try {
        if (!closed && channel.readyState === "open") {
          channel.send(JSON.stringify({ type: "session.close" }));
          const until = performance.now() + 3000;
          while (!closed && performance.now() < until) await new Promise(resolve => setTimeout(resolve, 50));
        }
      } finally {
        channel.close();
        peer.close();
        await audio?.close();
      }
      return { peerClosed: peer.connectionState === "closed", providerClosed: closed, starts, failed };
    },
  };
  return true;
}

function reply(sample, baseline, matches) {
  return sample.active && sample.starts === 1 && sample.model === MODEL && sample.settled &&
    sample.sent > baseline.sent && sample.energy > baseline.energy && matches(sample.output);
}

async function until(page, accept, timeoutMs = 20_000) {
  const deadline = performance.now() + timeoutMs;
  while (performance.now() < deadline) {
    const sample = await page.evaluate(() => window.testCall.read());
    if (accept(sample)) return sample;
    await sleep(180);
  }
  throw Error();
}

let stage = "preflight";

async function exercise(page, source, prepare, prompts) {
  stage = "prepare";
  await page.route("**/*", route => route.request().url() === "http://localhost/test"
    ? route.fulfill({ contentType: "text/html", body: '<!doctype html><audio autoplay></audio>' })
    : route.abort());
  await page.goto("http://localhost/test");
  await page.addScriptTag({ content: source });
  await page.exposeFunction("prepare", prepare);
  assert(await page.evaluate(setup));
  try {
    stage = "start";
    const click = performance.now();
    await page.evaluate(() => window.testCall.start());
    await until(page, s => s.active && s.starts === 1 && s.model === MODEL);
    const startMs = Math.round(performance.now() - click);

    // Generated only after startup. No prompt, instructions or data-channel
    // message discloses the digits. The canvas is their only path to Live.
    stage = "share";
    const digits = String(randomInt(1000, 10000));
    await page.evaluate(code => window.testCall.share(code), digits);
    const card = await until(page, s => s.video && s.frames >= 23 && s.h264, 12_000);
    stage = "read card";
    await page.evaluate(wav => window.testCall.say(wav), prompts.read);
    await until(page, s => s.video && reply(s, card, text => spokenDigits(text) === digits));

    stage = "stop video";
    assert(await page.evaluate(() => window.testCall.stopVideo()));
    stage = "confirm video quiescence";
    // Drain any already-queued frames before checking audio-only progress.
    // Silence may send no packets. Require packet progress on the next utterance.
    let previous;
    let steadySince;
    const stopped = await until(page, s => {
      if (!previous || s.frames !== previous.frames) {
        previous = s;
        steadySince = performance.now();
      }
      return s.active && !s.video && performance.now() - steadySince >= 900;
    }, 5_000);
    stage = "continue voice";
    await page.evaluate(wav => window.testCall.say(wav), prompts.repeat);
    const second = await until(page, s => reply(s, stopped, heardPhrase));
    // A detached sender's stats can disappear. Any *increase* would be wrong.
    assert(!second.video && second.frames <= stopped.frames);
    return startMs;
  } finally {
    const final = await page.evaluate(() => window.testCall.finish());
    assert(final.peerClosed && final.starts === 1 && !final.failed);
    if (!final.providerClosed) console.warn("Provider closure unconfirmed. Final usage is unknown.");
  }
}

async function paid() {
  const key = process.env.OPENAI_API_KEY;
  if (!key?.trim()) {
    console.error("Set OPENAI_API_KEY for --paid.");
    throw Error();
  }
  // Do not pass the API key to the browser, bundler or speech synthesizer.
  delete process.env.OPENAI_API_KEY;
  stage = "synthesize prompts";
  const prompts = { read: prompt(READ), repeat: prompt(REPEAT) };
  stage = "bundle Console helper";
  const { chromium } = require("playwright");
  const source = require("esbuild").buildSync({
    entryPoints: [path.join(__dirname, "src/lib/voice-instant-connect.ts")],
    bundle: true, platform: "browser", format: "iife", globalName: "liveModule", write: false, logLevel: "silent",
  }).outputFiles[0].text;
  const prepare = singlePreparation(body => fetch("https://api.openai.com/v1/live/connections", {
    method: "POST",
    redirect: "error",
    headers: { Authorization: "Bearer " + key, "Content-Type": "application/json" },
    body: JSON.stringify(body),
    signal: AbortSignal.timeout(13_000),
  }));

  stage = "launch Chromium";
  const browser = await chromium.launch({
    headless: true, timeout: 15_000, executablePath: process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH || undefined,
    env: childEnv(["PATH", "HOME", "TMPDIR", "LANG", "SystemRoot", "TEMP", "TMP"]),
    args: ["--autoplay-policy=no-user-gesture-required"],
  });
  let timeout;
  let startMs;
  try {
    const page = await browser.newPage({ permissions: [] });
    startMs = await Promise.race([
      exercise(page, source, prepare, prompts),
      new Promise((_, reject) => { timeout = setTimeout(() => reject(Error()), 110_000); }),
    ]);
  } finally {
    clearTimeout(timeout);
    await browser.close();
  }
  console.log(JSON.stringify({ passed: true, mode: "instant-auto", model: MODEL, startMs,
    singleUse: true, h264CardRead: true, voiceAfterStop: true, peerClosed: true }));
}

async function selfTest() {
  const ticket = { id: "fixture", expires_at: Math.floor(Date.now() / 1000) + 60,
    transport: { type: "webrtc", sdp: "fixture" } };
  for (const invalid of [{ session: {} }, { expires_at: 1 }, { transport: {} }, { id: "" }]) {
    assert.throws(() => validateTicket(201, { ...ticket, ...invalid }, Date.now()));
  }
  assert.throws(() => validateTicket(200, ticket, Date.now()));
  let count = 0;
  const prepare = singlePreparation(async () => {
    count++;
    return { status: 201, json: async () => ticket };
  });
  const offer = "m=audio fixture\nm=video fixture\nH264/90000";
  const prepared = await prepare(offer);
  assert(!("id" in prepared) && prepared.preparation_id !== ticket.id);
  await assert.rejects(prepare(offer));
  assert.equal(count, 1);

  const before = { sent: 3, energy: 0.1 };
  const sample = { active: true, model: MODEL, starts: 1, settled: true, sent: 8, energy: 0.3, output: "Seven, two, 0, six." };
  const matches = text => spokenDigits(text) === "7206";
  assert(reply(sample, before, matches));
  for (const invalid of [{ starts: 2 }, { model: "different" }, { active: false }, { settled: false },
    { energy: 0.1 }, { sent: 3 }, { output: "7205" }, { output: "7206 7206" }, { output: "Someone." }]) {
    assert(!reply({ ...sample, ...invalid }, before, matches));
  }
  assert(heardPhrase("Marble, lighthouse."));
  assert(heardPhrase("Marble and lighthouse."));
  assert(!heardPhrase("marbles") && !heardPhrase("lighthouse marble"));
  console.log("Offline ticket, single-use, perception and media checks passed.");
}

async function main(args) {
  if (args.length === 1 && args[0] === "--self-test") return selfTest();
  if (args.length === 1 && args[0] === "--check-prompts") {
    prompt(READ);
    prompt(REPEAT);
    console.log("Both synthetic PCM prompts passed.");
    return;
  }
  if (args.length === 1 && args[0] === "--paid") return paid();
  console.log("Select --self-test, --check-prompts or --paid (one billable GPT Live session).");
  if (args.length && args[0] !== "--help") process.exitCode = 2;
}

main(process.argv.slice(2)).catch(() => {
  console.error("Instant Connect check failed during " + stage + ".");
  process.exitCode = 1;
});
