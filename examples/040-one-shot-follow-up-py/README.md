# 040 - Let an agent schedule one follow-up (Python)

Start one session. Its first task is to call `meerkat_schedule_create` for itself. The Python host waits for the matching tool result and stored schedule, then reads the occurrence and the target session history. It never sends the second prompt. Keep the process running: the local `rkat-rpc` owns delivery.

Use Python 3.10+ and matching releases of `meerkat-sdk` and `rkat-rpc`. The Linux x86_64 verification run used the released 0.9.16 SDK and the `rkat-rpc` binary from the checksum-verified archive for that same release. Set `RKAT_RPC` to its absolute path and provide `ANTHROPIC_API_KEY` in the environment. From this directory run:

```sh
python main.py
```

A keep-alive session needs a comms name. Session creation returns when the session is built; the agent may not have called the tool yet. The example gives the agent a future UTC time. On the scheduled turn it must join two random fragments and reply with the result. The completed occurrence attests delivery only. The separate output check requires a committed assistant message after the matching delivered prompt in the same session; an initial answer, prompt echo, or receipt alone is insufficient.

The temporary realm is removed when the client closes. No production schedule, recurrence, offline catch-up or restart is involved. A timeout means the example could not establish the expected evidence within its bounds, not that the scheduler necessarily failed.

If the check fails, distinguish creation from delivery. The model can submit
invalid arguments or change the requested text. A completed occurrence with a
different prompt does not pass this example. Check the reported mismatch before
starting a fresh run; do not resend a prompt merely because a receipt is late.
