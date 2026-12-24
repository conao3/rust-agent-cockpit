import { FitAddon } from "@xterm/addon-fit";
import { useEffect, useRef, useState } from "react";
import { Terminal } from "xterm";
import "xterm/css/xterm.css";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { useCockpitSession } from "../cockpitSession";
import { usePtyMutations } from "../hooks/usePtyMutations";
import { parsePtyOutput, type PtyOutput } from "../ptyApi";

type EmbeddedTerminalProps = {
  nodeId: string;
  cwd?: string;
  taskId?: string;
  member?: string;
};

/** Shows the session of a node. Unmounting detaches from it without ending it. */
export function EmbeddedTerminal({
  nodeId,
  cwd,
  taskId,
  member,
}: EmbeddedTerminalProps) {
  const hostRef = useRef<HTMLDivElement | null>(null);
  const [status, setStatus] = useState("Opening terminal...");
  const { cockpitId, whenSaved } = useCockpitSession();
  const { createPty, writePty, resizePty } = usePtyMutations();

  useEffect(() => {
    const host = hostRef.current;
    if (!host) {
      return;
    }

    const terminal = new Terminal({
      convertEol: true,
      cursorBlink: true,
      scrollback: 1000,
      fontFamily: "'Source Code Pro Variable', 'Source Code Pro', monospace",
      fontSize: 13,
      theme: {
        background: "#0a0a0a",
        foreground: "#e5e5e5",
      },
    });
    const fitAddon = new FitAddon();
    terminal.loadAddon(fitAddon);
    terminal.open(host);
    fitAddon.fit();
    terminal.focus();

    let disposed = false;
    let replaying = false;
    let ptyId: string | null = null;
    let detachEvent: UnlistenFn | undefined;
    const pendingOutput: PtyOutput[] = [];
    setStatus("Opening terminal...");
    const detachInput = terminal.onData((input) => {
      const id = ptyId;
      if (!id || replaying) {
        return;
      }
      writePty({ id, data: input }).catch((error) => {
        if (!disposed)
          terminal.writeln(`\r\n[pty_write error] ${String(error)}`);
      });
    });

    function sendResize() {
      const id = ptyId;
      if (!id) {
        return;
      }
      resizePty({ id, cols: terminal.cols, rows: terminal.rows }).catch(
        (error) => {
          if (!disposed)
            terminal.writeln(`\r\n[pty_resize error] ${String(error)}`);
        },
      );
    }

    const observer = new ResizeObserver(() => {
      if (host.clientWidth === 0) {
        return;
      }
      fitAddon.fit();
      sendResize();
    });
    observer.observe(host);

    async function bootstrap() {
      try {
        const unlisten = await listen<unknown>("pty-output", ({ payload }) => {
          if (disposed) return;
          const output = parsePtyOutput(payload);
          if (ptyId === null) {
            pendingOutput.push(output);
          } else if (output.id === ptyId) {
            terminal.write(output.data);
          }
        });
        if (disposed) {
          unlisten();
          return;
        }
        detachEvent = unlisten;

        await whenSaved();
        if (disposed) return;
        const session = await createPty({
          cockpitId,
          nodeId,
          cols: terminal.cols,
          rows: terminal.rows,
          cwd,
          taskId,
          member,
        });
        if (disposed) return;
        ptyId = session.id;
        if (session.scrollback) {
          replaying = true;
          terminal.write(session.scrollback, () => {
            replaying = false;
          });
        }
        for (const output of pendingOutput) {
          if (output.id === session.id && output.seq > session.seq) {
            terminal.write(output.data);
          }
        }
        pendingOutput.length = 0;
        setStatus("Terminal attached");
        sendResize();
      } catch (error) {
        pendingOutput.length = 0;
        detachEvent?.();
        detachEvent = undefined;
        if (!disposed) {
          setStatus("Could not attach terminal");
          terminal.writeln(`\r\n[terminal startup error] ${String(error)}`);
        }
      }
    }

    void bootstrap();

    return () => {
      disposed = true;
      observer.disconnect();
      detachInput.dispose();
      detachEvent?.();
      detachEvent = undefined;
      terminal.dispose();
    };
  }, [
    cockpitId,
    nodeId,
    cwd,
    taskId,
    member,
    whenSaved,
    createPty,
    writePty,
    resizePty,
  ]);

  return (
    <div className="nodrag nowheel nopan">
      <div role="status" className="px-3 py-1 text-xs text-slate-400">
        {status}
      </div>
      <div ref={hostRef} className="h-[300px] w-[600px]" />
    </div>
  );
}
