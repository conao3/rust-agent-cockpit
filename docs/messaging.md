# Agent Messaging

Agents of a cockpit exchange messages inside `agent-cockpit`. No external service takes part in the delivery.

## Rules

- A message needs a directed edge from the sending node to the receiving node. It is checked when the message is sent and again before it is delivered.
- A message is held as `pending` until the receiving agent waits for input. The wait is detected through the Claude Code hooks of the node, so a node that runs a plain shell receives messages only through "deliver now".
- A message is delivered at most once. If the app stops in the middle of a delivery, the message becomes `failed` and is not sent again.
- Tabs become spaces, and every other control character except line breaks is removed before the text reaches the terminal.
- A message holds up to 16 KiB. A cockpit holds up to 200 pending messages and keeps the last 500 finished ones.

## Sending from an Agent

Each terminal started by the cockpit has these environment variables:

| Variable          | Value                                    |
| ----------------- | ---------------------------------------- |
| `COCKPIT_SEND`    | path of the `cockpit-send` script        |
| `COCKPIT_NODE_ID` | id of the node that the terminal runs in |
| `COCKPIT_TASK_ID` | task id used for lifecycle monitoring    |
| `COCKPIT_MEMBER`  | member name used for monitoring          |
| `COCKPIT_OUTBOX`  | directory that the script writes to      |

```bash
"$COCKPIT_SEND" member-a "please review the PTY resize handler"
git log -5 --oneline | "$COCKPIT_SEND" member-a -
```

The receiving agent gets the text with the prefix `[message from <node-id>]`.

## Sending from the UI

`/agent-cockpit/$cockpit_id/messages` sends a message along an edge, lists the messages of the cockpit, delivers a held message immediately, and cancels a held message.

## Message States

| State        | Meaning                                                      |
| ------------ | ------------------------------------------------------------ |
| `pending`    | held until the receiving agent waits for input               |
| `delivering` | being written to the terminal                                |
| `delivered`  | written to the terminal                                      |
| `rejected`   | no edge allows it, or its content is not accepted            |
| `failed`     | the terminal could not take it, or the app stopped meanwhile |
| `cancelled`  | withdrawn before delivery                                    |

## Storage

| Path                                                    | Content                      |
| ------------------------------------------------------- | ---------------------------- |
| `.agent-cockpit/cockpits/<cockpit_id>/messages.json`    | messages and their states    |
| `.agent-cockpit/cockpits/<cockpit_id>/outbox/<node_id>` | messages waiting for pick-up |
| `.agent-cockpit/bin/cockpit-send`                       | script used by the agents    |
