# myMouse two-process benchmark

Measured: 2026-12-15T01:49:18.9521468Z

All values below come from two real `mymouse-backend.exe` processes on this
Windows host, connected over the pinned-TLS v2 test transport. This is a
**two-process loopback harness**, not field latency, not a physical two-PC
session, and **not a comparison with any upstream product**.

| Metric | Value | Unit | Evidence |
| --- | ---: | --- | --- |
| Input delivery | 21.72 | ms | RPC `crossTo` written to pc-a stdin -> `"notification":"input"` observed in pc-b log; 10 ms polling included |
| Clipboard throughput | 13.227 | Mbit/s | 256 KiB text through `sendClipboard` -> `clipboardUpdate` observed on pc-b |
| File throughput | 16.978 | Mbit/s | 1 MiB auto-accepted offer -> `"state":"completed"` observed on pc-b |
| Cold pinned-TLS connect | 151.67 | ms | pc-a process start -> `"notification":"connected"` |
| Reconnect after peer loss | not measured | ms | Test mode has no auto-reconnect loop; production reconnect remains unmeasured |
| Idle CPU, pc-a | 0 | % | average across 10 samples over ~2 s, divided by logical processors |
| Idle CPU, pc-b | 0 | % | average across 10 samples over ~2 s, divided by logical processors |
| Idle RAM, pc-a | 12.05 | MiB | average `WorkingSet64` across 10 samples |
| Idle RAM, pc-b | 11.83 | MiB | average `WorkingSet64` across 10 samples |

Raw values:

``json
{
    "input_delivery_ms":  21.72,
    "clipboard_mbps":  13.227,
    "file_mbps":  16.978,
    "connect_ms":  151.67,
    "reconnect_ms":  null,
    "idle_cpu_percent_pc_a":  0,
    "idle_cpu_percent_pc_b":  0,
    "idle_ram_mb_pc_a":  12.05,
    "idle_ram_mb_pc_b":  11.83,
    "clipboard_bytes":  262144,
    "file_bytes":  1048576,
    "logs":  "C:\\Users\\hp\\.openmausbot\\task-workspaces\\a11e8c88-9a9c-4665-9be2-31b80310a2db\\42cee900-e8c7-4f11-a107-e77534bbb516\\myMouse-integrated\\myMouse\\target\\benchmark-logs\\7b0e81cedcbe4793918fa98dbcddfba8"
}
``

Logs: `C:\Users\hp\.openmausbot\task-workspaces\a11e8c88-9a9c-4665-9be2-31b80310a2db\42cee900-e8c7-4f11-a107-e77534bbb516\myMouse-integrated\myMouse\target\benchmark-logs\7b0e81cedcbe4793918fa98dbcddfba8`

Reconnect time is intentionally reported as unmeasured. Test mode starts one
outbound connection and does not retry after a peer disappears; claiming a
reconnect number from this harness would be dishonest. See
[IMPLEMENTATION_ROADMAP.md](IMPLEMENTATION_ROADMAP.md) milestone M2.