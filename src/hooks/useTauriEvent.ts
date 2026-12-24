import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { useEffect } from "react";

/** Subscribes to a backend event. Both callbacks must be stable. */
export function useTauriEvent(
  event: string,
  onPayload: (payload: unknown) => void,
  onSubscribed: () => void,
) {
  useEffect(() => {
    let disposed = false;
    let unlisten: UnlistenFn | undefined;
    listen<unknown>(event, ({ payload }) => {
      if (!disposed) onPayload(payload);
    })
      .then((stop) => {
        if (disposed) {
          stop();
          return;
        }
        unlisten = stop;
        onSubscribed();
      })
      .catch((error) => {
        console.error(`Could not subscribe to ${event}`, error);
      });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [event, onPayload, onSubscribed]);
}
