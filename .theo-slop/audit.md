# Stage 1 audit

Five findings await independent verification. See [the evidence and reproduction steps](audit.json). No source, test or workflow edits.

| ID  | Priority | What to verify                                                                         |
| --- | -------- | -------------------------------------------------------------------------------------- |
| A1  | High     | Restart between two halves of a log record. The runner can skip the event.             |
| A2  | High     | Cancel through a whitespace alias. An earlier queue snapshot can replace a later send. |
| A3  | High     | Reject an agent change on disk. The terminal can still start the previous agent.       |
| A4  | Medium   | Two endpoint pairs containing double hyphens can collide on one edge ID.               |
| A5  | Low      | The save failure assertion is useful. Initial load failure needs its own setup.        |

## Purge review

No defensible dead-code or duplicate or vacuous test removal emerged. Knip passed. The invoke contract matched 31 registered request commands and 28 frontend calls. A missing frontend call alone does not establish that an IPC command is dead. The three role contracts passed.

Keep the waits in src-tauri/src/messaging.rs. Line 677 polls for actual PTY output and exits on success. Line 833 backs off only on ExecutableFileBusy. The two dispatch calls in the outbox test check that processing again does not duplicate messages. Production submit timing, shutdown polling and dispatcher intervals serve separate purposes. No victim-process sleep was flagged.

See [baseline](baseline.json), [API snapshot](api-surface.before.txt), [CI measurements](ci-wins.md) and [label benchmark](10wh.md).
