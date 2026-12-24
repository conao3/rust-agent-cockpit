import { useParams, useSearch } from "@tanstack/react-router";
import App from "../App";

export function HomeRoute() {
  const { cockpit_id: cockpitId } = useParams({
    from: "/agent-cockpit/$cockpit_id",
  });
  const search = useSearch({ from: "/agent-cockpit/$cockpit_id" });
  return <App key={cockpitId} cockpitId={cockpitId} search={search} />;
}
