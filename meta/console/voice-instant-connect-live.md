# Check Instant Connect against GPT Live 1.2

Run this opt-in test from `meta/console`. It uses the Console's
`createInstantConnect` and H.264 sender with a real Chromium peer and the
hosted Live API. The test supplies synthetic speech and a generated card.
It never asks for microphone, camera or screen access.

**Scope.** This is the [automatic-start variant of Instant Connect](https://developers.openai.com/api/docs/guides/voice-webrtc?api=live#use-instant-connect).
Node prepares the transport with a session configuration. Applying the saved
answer starts the session. This checks WebRTC, speech and visual perception.
It does not exercise Console UI admission, the Meta gateway, signed webhook
delivery, private history, server-start sideband or robot hardware. Keep
those checks separate. Never substitute production instructions or history
for the synthetic test configuration.

## Run offline first

Use the repository's Node version. Install eSpeak NG with its English voice
data and make `espeak-ng` available on `PATH`. From a checkout with the
Console dependencies installed, run

```sh
node voice-instant-connect-live.cjs --self-test
node voice-instant-connect-live.cjs --check-prompts
```

These commands need no API key. The first checks ticket validation, one-time
consumption and negative controls for stale audio and incorrect answers.
The second synthesizes two short WAV prompts in memory and checks their
headers and duration.

## Run one billable session

Use Chromium with WebRTC H.264 support. Use the project's Playwright install
or set `PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH` to an existing compatible browser.
Supply `OPENAI_API_KEY` through the host's normal secret handling with Live
write access to `gpt-live-1.2`. Disable protocol tracing and debug logging.
Run only when paid testing is intended.

```sh
node voice-instant-connect-live.cjs --paid
```

Preparation makes at most one connection request. No media tracks or remote
answer may be installed yet. The test starts the original peer, shares an
H.264 card with four random digits generated after startup, and asks Live to
read them. It requires a matching spoken transcript and increased received
audio energy. After detaching video it asks for a second spoken phrase,
checking microphone packets and received energy again on the same session.
The test closes the peer even on failure.

A successful run prints a small JSON receipt. `startMs` measures the start
action through the observed session event and transport readiness. It
excludes preparation. One sample cannot establish a latency guarantee. A warning
about unconfirmed provider closure means final usage is unknown. A timeout,
wrong answer, provider failure or failed assertion exits nonzero. The test
does not retry or save transcripts, offers, answers or media. It runs outside
normal CI and requires no rebuilt Console distribution.
