import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useCallback } from "react";
import {
  mergeNodeActivities,
  nodeActivityList,
  parseNodeActivity,
  type NodeActivity,
} from "../nodeActivityApi";
import { useTauriEvent } from "./useTauriEvent";

function activityKey(cockpitId: string) {
  return ["nodeActivity", cockpitId] as const;
}

/** The latest activity of every node of a cockpit, updated as the backend reports it. */
export function useNodeActivities(cockpitId: string): NodeActivity[] {
  const queryClient = useQueryClient();
  const { data } = useQuery({
    queryKey: activityKey(cockpitId),
    queryFn: async () => {
      const snapshot = await nodeActivityList({ cockpitId });
      return mergeNodeActivities(
        queryClient.getQueryData<NodeActivity[]>(activityKey(cockpitId)) ?? [],
        snapshot,
      );
    },
    structuralSharing: false,
  });

  const onPayload = useCallback(
    (payload: unknown) => {
      const activity = parseNodeActivity(payload);
      if (activity.cockpitId !== cockpitId) return;
      queryClient.setQueryData<NodeActivity[]>(
        activityKey(cockpitId),
        (current) => mergeNodeActivities(current ?? [], [activity]),
      );
    },
    [cockpitId, queryClient],
  );
  const refresh = useCallback(() => {
    void queryClient.invalidateQueries({ queryKey: activityKey(cockpitId) });
  }, [cockpitId, queryClient]);
  useTauriEvent("node-activity", onPayload, refresh);

  return data ?? [];
}
