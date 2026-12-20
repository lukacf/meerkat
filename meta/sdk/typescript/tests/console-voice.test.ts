import assert from "node:assert/strict";
import { test } from "node:test";
import { Meta, MetaRuntime, type MetaBuilder } from "../dist/index.js";

const registration = {
  principal: "alice@example.com",
  realm: "ops",
  authBinding: { realm: "ops", binding: "openai", profile: "console" },
  voice: "marin",
  sessionInstructions: "Be concise.",
};

function runtimeOptions(builder: MetaBuilder): object {
  const runtime = new MetaRuntime(builder._config);
  const buildInit: unknown = Reflect.get(runtime, "_buildInitParams");
  assert.ok(typeof buildInit === "function");
  const params: unknown = buildInit.call(runtime);
  assert.ok(params && typeof params === "object" && "runtime_options" in params);
  const options = params.runtime_options;
  assert.ok(options && typeof options === "object");
  return options;
}

test("console voice remains omitted until explicitly registered", () => {
  const builder = Meta.builder();
  assert.equal(builder._config.consoleVoiceConfig, null);
  assert.equal("console_voice" in runtimeOptions(builder), false);
});

test("console voice serializes the authenticated HTTP registration without enabling stdio live", () => {
  const builder = Meta.builder();
  assert.equal(builder.consoleVoice(registration), builder);
  const options = runtimeOptions(builder);
  assert.ok("console_voice" in options);
  assert.deepEqual(options.console_voice, {
    principal: "alice@example.com",
    realm: "ops",
    auth_binding: { realm: "ops", binding: "openai", profile: "console" },
    voice: "marin",
    session_instructions: "Be concise.",
  });
  assert.equal("openai_live" in options, false);
  assert.equal("experimental_live" in options, false);
});

test("console voice reuses strict public binding validation", () => {
  assert.throws(
    () => runtimeOptions(Meta.builder().consoleVoice({
      ...registration,
      authBinding: { ...registration.authBinding, realm: "another-realm" },
    })),
    /realm/,
  );
  assert.throws(
    () => runtimeOptions(Meta.builder().consoleVoice(
      Object.assign({}, registration, { apiKey: "invalid-fixture-only" }),
    )),
    /unknown field apiKey/,
  );
});

test("continuous playback is an explicit stdio host option", () => {
  const playbackPolicy = "provider_managed_unmeasured";
  const builder = Meta.builder().openaiLive({ ...registration, playbackPolicy, webrtcCamera: true });
  const options = runtimeOptions(builder);
  assert.ok("openai_live" in options);
  const defaults = runtimeOptions(Meta.builder().openaiLive(registration));
  assert.ok("openai_live" in defaults && defaults.openai_live && typeof defaults.openai_live === "object");
  assert.equal("playback_policy" in defaults.openai_live, false);
  assert.deepEqual(options.openai_live, {
    ...defaults.openai_live,
    playback_policy: playbackPolicy,
    webrtc_camera: true,
  });
  assert.deepEqual(runtimeOptions(builder.openaiLive(registration)), runtimeOptions(
    Meta.builder().openaiLive({ ...registration, playbackPolicy: "caller_confirmed_snapshots" }),
  ));
  for (const invalid of [false, null, "unmeasured", 1]) {
    assert.throws(() => runtimeOptions(builder.openaiLive({
      ...registration, playbackPolicy: invalid,
    } as never)), /playbackPolicy/);
  }
  assert.throws(() => runtimeOptions(Meta.builder().consoleVoice(
    Object.assign({}, registration, { playbackPolicy }),
  )), /unknown field playbackPolicy/);
});

test("Console ticket preparation and shared stdio are independent host options", () => {
  const defaults = runtimeOptions(Meta.builder().consoleVoice(registration));
  assert.ok("console_voice" in defaults && defaults.console_voice && typeof defaults.console_voice === "object");
  const builder = Meta.builder().consoleVoice({
    ...registration, webrtcCamera: true, instantConnect: true, externalLiveSessionInstructions: "Shared room.",
  });
  const options = runtimeOptions(builder);
  assert.ok("console_voice" in options);
  assert.deepEqual(options.console_voice, {
    ...defaults.console_voice, webrtc_camera: true, instant_connect: true,
    external_live: { session_instructions: "Shared room." },
  });
  assert.equal("openai_live" in options, false);
  assert.equal("live" in options, false);
  assert.deepEqual(runtimeOptions(builder.consoleVoice({ ...registration, instantConnect: false })), defaults);
  for (const instantConnect of [null, "true", "false", 0, 1, "auto", "Automatic", "automatic "]) {
    assert.throws(() => runtimeOptions(builder.consoleVoice({
      ...registration, instantConnect,
    } as never)), /instantConnect/);
  }
  for (const externalLiveSessionInstructions of [null, 0, false, "", "   "]) {
    assert.throws(() => runtimeOptions(builder.consoleVoice({
      ...registration, externalLiveSessionInstructions,
    } as never)), /externalLiveSessionInstructions/);
  }
  for (const extra of [{ instantConnect: true }, { externalLiveSessionInstructions: "Shared room." }]) {
    assert.throws(() => runtimeOptions(Meta.builder().openaiLive({
      ...registration, ...extra,
    })), /unknown field/);
  }
});

test("automatic Instant Connect is explicit, Console-only and independent of camera", () => {
  const defaults = runtimeOptions(Meta.builder().consoleVoice(registration));
  assert.ok("console_voice" in defaults && defaults.console_voice && typeof defaults.console_voice === "object");
  const automatic = { ...registration, instantConnect: "automatic" } as const;
  const builder = Meta.builder().consoleVoice(automatic);
  const expected = { ...defaults.console_voice, instant_connect: "automatic" };
  const options = runtimeOptions(builder);
  assert.ok("console_voice" in options);
  assert.deepEqual(options.console_voice, expected);
  assert.equal("openai_live" in options, false);
  const camera = runtimeOptions(builder.consoleVoice({ ...automatic, webrtcCamera: true }));
  assert.ok("console_voice" in camera);
  assert.deepEqual(camera.console_voice, { ...expected, webrtc_camera: true });
  assert.deepEqual(runtimeOptions(builder.consoleVoice(registration)), defaults);
  assert.throws(() => runtimeOptions(Meta.builder().openaiLive(automatic)), /unknown field instantConnect/);
});

for (const route of ["openaiLive", "consoleVoice"] as const) {
  test(`${route} opts in to WebRTC camera independently`, () => {
    const builder = Meta.builder().openaiLive(registration).consoleVoice(registration);
    const key = route === "openaiLive" ? "openai_live" : "console_voice";
    const other = route === "openaiLive" ? "console_voice" : "openai_live";
    assert.equal(builder[route]({ ...registration, webrtcCamera: true }), builder);
    const options = runtimeOptions(builder);
    assert.ok("console_voice" in options && "openai_live" in options);
    const voice = options[other];
    assert.ok(voice && typeof voice === "object");
    assert.equal("webrtc_camera" in voice, false);
    assert.deepEqual(options[key], { ...voice, webrtc_camera: true });

    const disabled = runtimeOptions(builder[route]({ ...registration, webrtcCamera: false }));
    assert.ok("console_voice" in disabled && "openai_live" in disabled);
    assert.deepEqual(disabled[key], voice);
    builder[route]({ ...registration, webrtcCamera: true });
    const reset = runtimeOptions(builder[route](registration));
    assert.ok("console_voice" in reset && "openai_live" in reset);
    assert.deepEqual(reset[key], voice);
  });

  test(`${route} rejects nonboolean camera settings`, () => {
    for (const webrtcCamera of [1, 0, null, "true", "false"]) {
      assert.throws(
        () => runtimeOptions(Meta.builder()[route]({ ...registration, webrtcCamera } as never)),
        /webrtcCamera must be a boolean/,
      );
    }
  });
}
