import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useParams } from "@tanstack/react-router";
import { type FormEvent, useCallback, useState } from "react";
import { cockpitGet, type CockpitDocument } from "../cockpitApi";
import { useTauriEvent } from "../hooks/useTauriEvent";
import {
  messageCancel,
  messageDeliver,
  messageList,
  messageSend,
  type CockpitMessage,
} from "../messageApi";

const inputClass =
  "w-full rounded-md border border-slate-700 bg-slate-900 px-3 py-2 text-sm text-slate-100";
const actionClass =
  "rounded border border-slate-600 px-2 py-1 text-xs text-slate-200 hover:border-cyan-300 disabled:opacity-50";

const statusClasses = {
  pending: "text-amber-300",
  delivering: "text-cyan-300",
  delivered: "text-emerald-300",
  rejected: "text-rose-300",
  failed: "text-rose-300",
  cancelled: "text-slate-400",
} as const satisfies Record<CockpitMessage["status"], string>;

function labelOf(cockpit: CockpitDocument | undefined, nodeId: string) {
  return cockpit?.nodes.find((node) => node.id === nodeId)?.label ?? nodeId;
}

export function MessagesRoute() {
  const { cockpit_id: cockpitId } = useParams({
    from: "/agent-cockpit/$cockpit_id/messages",
  });
  const queryClient = useQueryClient();
  const [edgeId, setEdgeId] = useState("");
  const [body, setBody] = useState("");

  const { data: cockpit, error: cockpitError } = useQuery({
    queryKey: ["cockpit", cockpitId] as const,
    queryFn: () => cockpitGet({ id: cockpitId }),
    staleTime: Infinity,
  });
  const { data: messages = [], error: listError } = useQuery({
    queryKey: ["messages", cockpitId] as const,
    queryFn: () => messageList({ cockpitId }),
  });

  const refresh = useCallback(
    () =>
      queryClient.invalidateQueries({
        queryKey: ["messages", cockpitId] as const,
      }),
    [cockpitId, queryClient],
  );
  const onSubscribed = useCallback(() => void refresh(), [refresh]);
  useTauriEvent("cockpit-messages", onSubscribed, onSubscribed);

  const send = useMutation({
    mutationFn: messageSend,
    onSuccess: () => {
      setBody("");
      return refresh();
    },
  });
  const deliver = useMutation({
    mutationFn: messageDeliver,
    onSettled: refresh,
  });
  const cancel = useMutation({
    mutationFn: messageCancel,
    onSettled: refresh,
  });
  const acting = deliver.isPending || cancel.isPending;
  const error =
    cockpitError ?? listError ?? send.error ?? deliver.error ?? cancel.error;

  const edges = cockpit?.edges ?? [];
  const edge = edges.find((entry) => entry.id === edgeId) ?? edges[0];

  function onSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!edge) return;
    send.mutate({ cockpitId, from: edge.source, to: edge.target, body });
  }

  return (
    <div className="h-full overflow-auto">
      <div className="mx-auto flex w-full max-w-3xl flex-col gap-6 p-6 text-slate-100">
        <header className="space-y-1">
          <h2 className="m-0 text-xl font-semibold">Messages</h2>
          <div className="text-sm text-slate-400">Cockpit: {cockpitId}</div>
          <div className="text-sm text-slate-400">
            A message follows an edge of the graph and is held until the
            receiving agent waits for input.
          </div>
        </header>

        {error ? (
          <div
            role="alert"
            className="rounded-md border border-rose-800 bg-rose-950/50 p-3 text-sm text-rose-200"
          >
            {error instanceof Error ? error.message : String(error)}
          </div>
        ) : null}

        {cockpit && edges.length === 0 ? (
          <div className="text-sm text-slate-400">
            Connect two nodes in the graph to send messages.
          </div>
        ) : (
          <form className="grid gap-3" onSubmit={onSubmit}>
            <label className="grid gap-1 text-sm text-slate-300">
              route
              <select
                className={inputClass}
                value={edge?.id ?? ""}
                onChange={(event) => setEdgeId(event.target.value)}
              >
                {edges.map((entry) => (
                  <option key={entry.id} value={entry.id}>
                    {labelOf(cockpit, entry.source)} to{" "}
                    {labelOf(cockpit, entry.target)}
                  </option>
                ))}
              </select>
            </label>
            <label className="grid gap-1 text-sm text-slate-300">
              message
              <textarea
                className={`${inputClass} min-h-24 resize-y`}
                value={body}
                required
                onChange={(event) => setBody(event.target.value)}
              />
            </label>
            <button
              type="submit"
              disabled={!edge || send.isPending}
              className="w-fit rounded-md border border-cyan-300 bg-cyan-300 px-4 py-2 text-sm font-semibold text-slate-950 disabled:opacity-60"
            >
              send
            </button>
          </form>
        )}

        {messages.length === 0 ? (
          <div className="text-sm text-slate-400">No messages.</div>
        ) : (
          <ul className="m-0 grid list-none gap-3 p-0">
            {[...messages]
              .sort((a, b) => b.createdAtMs - a.createdAtMs)
              .map((message) => (
                <li
                  key={message.id}
                  className="grid gap-2 rounded-md border border-slate-800 p-3 text-sm"
                >
                  <div className="flex flex-wrap items-center justify-between gap-2">
                    <span>
                      {labelOf(cockpit, message.from)} to{" "}
                      {labelOf(cockpit, message.to)}
                    </span>
                    <span className={statusClasses[message.status]}>
                      {message.status}
                    </span>
                  </div>
                  <div className="whitespace-pre-wrap break-words text-slate-300">
                    {message.body}
                  </div>
                  {message.reason ? (
                    <div className="text-xs text-slate-400">
                      {message.reason}
                    </div>
                  ) : null}
                  {message.status === "pending" ? (
                    <div className="flex gap-2">
                      <button
                        type="button"
                        disabled={acting}
                        className={actionClass}
                        onClick={() =>
                          deliver.mutate({ cockpitId, messageId: message.id })
                        }
                      >
                        deliver now
                      </button>
                      <button
                        type="button"
                        disabled={acting}
                        className={actionClass}
                        onClick={() =>
                          cancel.mutate({ cockpitId, messageId: message.id })
                        }
                      >
                        cancel
                      </button>
                    </div>
                  ) : null}
                </li>
              ))}
          </ul>
        )}
      </div>
    </div>
  );
}
