import { ProviderPanel } from "./components/ProviderPanel";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useCallback, useMemo, useRef, useState } from "react";
import ReactFlow, {
  Background,
  Controls,
  type Connection,
  type Edge,
  useEdgesState,
  useNodesState,
} from "reactflow";
import "reactflow/dist/style.css";
import { agentSettingsGet } from "./agentSettingsApi";
import { cockpitGet, cockpitSave, type CockpitDocument } from "./cockpitApi";
import {
  canConnect,
  createEdge,
  createNode,
  toCockpitDocument,
  toFlowEdge,
  toFlowNode,
  type AgentFlowNode,
} from "./cockpitGraph";
import { CockpitSessionContext } from "./cockpitSession";
import { AgentNode } from "./components/AgentNode";
import { NodeInspector } from "./components/NodeInspector";
import { useNodeActivities } from "./hooks/useNodeActivities";
import { resolveLaunchContext, type CockpitRouteSearch } from "./ptyContext";

const nodeTypes = {
  agent: AgentNode,
} as const;

type AppProps = {
  cockpitId: string;
  search: CockpitRouteSearch;
};

function App({ cockpitId, search }: AppProps) {
  const { data, error } = useQuery({
    queryKey: ["cockpit", cockpitId] as const,
    queryFn: () => cockpitGet({ id: cockpitId }),
    staleTime: Infinity,
  });

  if (error) {
    return (
      <div role="alert" className="p-6 text-sm text-rose-300">
        {String(error)}
      </div>
    );
  }
  if (!data) {
    return <div className="p-6 text-sm text-slate-400">Loading cockpit...</div>;
  }
  return <CockpitGraph initial={data} search={search} />;
}

type CockpitGraphProps = {
  initial: CockpitDocument;
  search: CockpitRouteSearch;
};

function CockpitGraph({ initial, search }: CockpitGraphProps) {
  const cockpitId = initial.id;
  const queryClient = useQueryClient();
  const [nodes, setNodes, onNodesChange] = useNodesState(
    initial.nodes.map(toFlowNode),
  );
  const [edges, setEdges, onEdgesChange] = useEdgesState(
    initial.edges.map(toFlowEdge),
  );
  const activities = useNodeActivities(cockpitId);
  const { data: settings } = useQuery({
    queryKey: ["agentSettings", cockpitId] as const,
    queryFn: () => agentSettingsGet({ cockpitId }),
  });

  const { mutateAsync: save, error: saveError } = useMutation({
    mutationFn: (cockpit: CockpitDocument) => cockpitSave({ cockpit }),
    scope: { id: `cockpit-save-${cockpitId}` },
    onMutate: (cockpit) => {
      queryClient.setQueryData(["cockpit", cockpitId], cockpit);
    },
  });
  const lastSave = useRef<Promise<void>>(Promise.resolve());
  const whenSaved = useCallback(() => lastSave.current, []);

  function commit(nextNodes: AgentFlowNode[], nextEdges: Edge[]) {
    setNodes(nextNodes);
    setEdges(nextEdges);
    lastSave.current = save(
      toCockpitDocument(initial, nextNodes, nextEdges),
    ).then(
      () => undefined,
      () => undefined,
    );
  }

  const [launch] = useState(() => resolveLaunchContext(search, initial.nodes));
  const session = useMemo(
    () => ({ cockpitId, activities, launch, whenSaved }),
    [cockpitId, activities, launch, whenSaved],
  );

  const selectedNode = nodes.find((node) => node.selected);
  const selectedEdge = selectedNode
    ? undefined
    : edges.find((edge) => edge.selected);

  function onConnect({ source, target }: Connection) {
    if (!source || !target || !canConnect(edges, source, target)) return;
    commit(nodes, [...edges, toFlowEdge(createEdge(source, target))]);
  }

  function onDragStop(moved: AgentFlowNode[]) {
    const known = queryClient.getQueryData<CockpitDocument>([
      "cockpit",
      cockpitId,
    ]);
    const hasMoved = moved.some(({ id, position }) => {
      const saved = known?.nodes.find((node) => node.id === id)?.position;
      return saved?.x !== position.x || saved.y !== position.y;
    });
    if (!hasMoved) return;
    const positions = new Map(moved.map((node) => [node.id, node.position]));
    commit(
      nodes.map((node) => ({
        ...node,
        position: positions.get(node.id) ?? node.position,
      })),
      edges,
    );
  }

  function deleteNode(node: AgentFlowNode) {
    if (
      !window.confirm(`Delete ${node.data.label}? Its terminal will be ended.`)
    ) {
      return;
    }
    commit(
      nodes.filter((entry) => entry.id !== node.id),
      edges.filter(
        (edge) => edge.source !== node.id && edge.target !== node.id,
      ),
    );
  }

  return (
    <CockpitSessionContext.Provider value={session}>
      <main className="flex h-full w-full bg-[#030712]">
        <div className="relative min-w-0 flex-1">
          <ReactFlow
            nodes={nodes}
            edges={edges}
            onNodesChange={onNodesChange}
            onEdgesChange={onEdgesChange}
            onConnect={onConnect}
            isValidConnection={({ source, target }) =>
              canConnect(edges, source, target)
            }
            onNodeDragStop={(_event, _node, moved) => onDragStop(moved)}
            nodeTypes={nodeTypes}
            deleteKeyCode={null}
            fitView
            fitViewOptions={{ maxZoom: 1 }}
            proOptions={{ hideAttribution: true }}
            minZoom={0.3}
            maxZoom={2}
          >
            <Background color="#1e293b" gap={20} size={1} />
            <Controls showInteractive={false} />
          </ReactFlow>
          <ProviderPanel />
          <button
            type="button"
            onClick={() => commit([...nodes, createNode(nodes)], edges)}
            className="absolute left-3 top-3 z-10 rounded border border-slate-600 bg-slate-950 px-3 py-1.5 text-sm text-slate-200 hover:border-cyan-300"
          >
            add node
          </button>
          {saveError ? (
            <div
              role="alert"
              className="absolute bottom-3 left-16 z-10 rounded border border-rose-900 bg-rose-950 px-3 py-2 text-sm text-rose-200"
            >
              Not saved: {String(saveError)}
            </div>
          ) : null}
        </div>
        {selectedNode || selectedEdge ? (
          <aside className="w-72 overflow-auto border-l border-slate-800 bg-slate-900 p-4">
            {selectedNode ? (
              <NodeInspector
                key={selectedNode.id}
                nodeId={selectedNode.id}
                data={selectedNode.data}
                agents={settings?.agents ?? []}
                onApply={(applied) =>
                  commit(
                    nodes.map((node) =>
                      node.id === selectedNode.id
                        ? {
                            ...node,
                            data: { ...applied, expanded: node.data.expanded },
                          }
                        : node,
                    ),
                    edges,
                  )
                }
                onDelete={() => deleteNode(selectedNode)}
              />
            ) : null}
            {selectedEdge ? (
              <div className="grid gap-3 text-sm text-slate-200">
                <div>
                  {selectedEdge.source} can send messages to{" "}
                  {selectedEdge.target}.
                </div>
                <button
                  type="button"
                  onClick={() =>
                    commit(
                      nodes,
                      edges.filter((edge) => edge.id !== selectedEdge.id),
                    )
                  }
                  className="rounded border border-rose-900 px-3 py-1 text-rose-300"
                >
                  delete edge
                </button>
              </div>
            ) : null}
          </aside>
        ) : null}
      </main>
    </CockpitSessionContext.Provider>
  );
}

export default App;
