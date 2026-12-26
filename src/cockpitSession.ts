import { createContext, useContext } from "react";
import type { CockpitNode } from "./cockpitApi";
import type { NodeActivity } from "./nodeActivityApi";
import type { LaunchContext } from "./ptyContext";

type CockpitSession = {
  cockpitId: string;
  activities: NodeActivity[];
  launch: LaunchContext | null;
  /** Null while a save is running: a launch would read an unsettled file. */
  savedNodes: CockpitNode[] | null;
};

export const CockpitSessionContext = createContext<CockpitSession | null>(null);

export function useCockpitSession(): CockpitSession {
  const session = useContext(CockpitSessionContext);
  if (!session) {
    throw new Error("CockpitSessionContext is missing");
  }
  return session;
}
