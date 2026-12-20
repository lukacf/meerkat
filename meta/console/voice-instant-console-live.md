# Console Instant Connect acceptance

This opt-in test uses the real Console, an isolated local Meta gateway and GPT Live 1.2 with automatic startup. It needs no webhook or physical devices. Only `--paid` contacts OpenAI and incurs usage charges.

## Offline check

Install eSpeak NG with US English voice data. From `meta/console`, run

```sh
node voice-instant-console-live.cjs --check
```

This checks the data-channel policy against positive and negative fixtures and synthesizes both WAV prompts in memory. It needs no API key or gateway.

## Paid run

Install the Console dependencies and Playwright Chromium with H.264 support. Use a Meta gateway built with `openai-live` **after** building this Console. The test checks the gateway’s embedded JavaScript and CSS against this checkout. From `meta/`, prepare them with

```sh
(cd console && npm ci && npm run build)
./scripts/repo-cargo build --locked -p meerkat-meta --bin meta_gateway --features openai-live
```

Export `META_VOICE_GATEWAY_BIN` as the absolute path to the built executable. Optionally set `BROWSER` to an absolute path to a compatible Chromium executable. Supply `OPENAI_API_KEY` from a private environment with access to GPT Live 1.2 and the fixture’s background model, GPT-5.5. From `meta/console`, run

```sh
node voice-instant-console-live.cjs --paid
```

The test checks that preparation captures nothing, Start uses the same peer, and only silence flows before gateway authorization. It validates the session ID, event permissions and absence of private guidance on the browser channel. A synthetic camera displays four random digits. The test requires the spoken answer to match, stops video and asks for a second spoken phrase. It checks decoded audio, captions for unkeyed input, stopped video, media cleanup and retirement of the channel.

The last JSON line reports `passed` on success. Failures exit nonzero and report the phase. Keep browser tracing and protocol debugging off. The test prints fixed labels and counts, omits transcripts and session details, and removes its temporary workspace during teardown.
