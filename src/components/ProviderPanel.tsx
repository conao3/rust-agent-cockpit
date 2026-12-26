import { useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { providerSnapshot } from "../providerApi";

export function ProviderPanel() {
  const [open, setOpen] = useState(false);
  function toggle() {
    setOpen(!open);
  }
  return (
    <div className="absolute right-3 top-3 z-10 flex max-h-[calc(100%-1.5rem)] max-w-[calc(100%-2rem)] flex-col items-end gap-2 text-sm text-slate-200">
      <button
        type="button"
        aria-expanded={open}
        onClick={toggle}
        className="rounded border border-slate-600 bg-slate-950 px-3 py-1.5 hover:border-cyan-300"
      >
        Quota & sessions
      </button>
      {open && <ProviderDetails />}
    </div>
  );
}

function ProviderDetails() {
  const [selected, setSelected] = useState<string | null>(null);
  const { data, isError } = useQuery({
    queryKey: ["provider-snapshot", selected],
    queryFn: () => providerSnapshot(selected),
    refetchInterval: 5000,
    gcTime: 0,
  });
  return (
    <aside
      aria-label="Local providers"
      className="w-80 max-w-full overflow-auto rounded border border-slate-700 bg-slate-900 p-4 wrap-anywhere shadow-xl"
    >
      {isError && <div role="alert">Unable to refresh local providers.</div>}
      {!data && !isError && "Reading local providers..."}
      {data && (
        <>
          <h2 className="font-semibold text-cyan-200">Remaining quota</h2>
          {!data.meters.length && (
            <div className="mt-2 text-slate-400">No llm-quota samples.</div>
          )}
          {data.meters.map((m) => (
            <div className="mt-3" key={m.key}>
              <div>
                {m.provider}
                {m.binary !== m.provider && " / " + m.binary} - {m.label}
              </div>
              <div className="flex items-center gap-2">
                <meter
                  className="w-full"
                  min={0}
                  max={100}
                  low={10}
                  high={30}
                  optimum={100}
                  value={m.remaining}
                  aria-label={m.binary + " " + m.label}
                />
                {Number(m.remaining.toFixed(1))}%
              </div>
              <div className="text-xs text-slate-400">
                As of {new Date(m.observed).toLocaleString()}
              </div>
              {m.rate !== null && (
                <div className="text-xs">
                  Burn: {m.rate.toFixed(2)} points/h
                </div>
              )}
              {Number.isFinite(m.reset) && (
                <div className="text-xs">
                  Reset: {new Date(m.reset).toLocaleString()}
                </div>
              )}
              {m.remaining === 0 ? (
                <div className="text-rose-300">Quota exhausted</div>
              ) : (
                m.warning && (
                  <div className="text-amber-300">
                    At this rate quota runs out before reset
                  </div>
                )
              )}
            </div>
          ))}
          <h2 className="mt-4 border-t border-slate-700 pt-3 font-semibold text-cyan-200">
            cagent sessions
          </h2>
          {!data.sessions.length && (
            <div className="mt-2 text-slate-400">No local sessions.</div>
          )}
          {data.sessions.map((session) => {
            const active = selected === session.id;
            function inspect() {
              setSelected(active ? null : session.id);
            }
            return (
              <div key={session.id} className="mt-2">
                <button
                  type="button"
                  className="w-full rounded border border-slate-700 p-2 text-left hover:border-cyan-300"
                  onClick={inspect}
                  aria-expanded={active}
                >
                  <span
                    className={
                      session.status === "running"
                        ? "text-emerald-300"
                        : "text-slate-400"
                    }
                  >
                    {session.status}
                  </span>{" "}
                  {session.id}
                  <span className="block text-xs text-slate-400">
                    PID {session.pid} / {session.cwd}
                  </span>
                  <span className="text-xs text-cyan-200">
                    {active ? "Hide events" : "Inspect events"}
                  </span>
                </button>
                {active && (
                  <div className="mt-2 max-h-64 overflow-auto text-xs">
                    {!data.events.length && "No recent events."}
                    {data.events.map((event, index) => (
                      <pre
                        key={index}
                        className="border-b border-slate-700 py-2 whitespace-pre-wrap"
                      >
                        {event}
                      </pre>
                    ))}
                  </div>
                )}
              </div>
            );
          })}
        </>
      )}
    </aside>
  );
}
