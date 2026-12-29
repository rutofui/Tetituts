// Control uses a longer lease on all Tailscale connections so a relay
// change can be tolerated. Only the path reported for this socket can
// distinguish a relay from a direct connection.
export function slowerPath(route) {
  return route?.class === "slow" && (route.kind !== "tailscale" || route.direct === false);
}

export function routeLabel(route) {
  const slow = slowerPath(route);
  const kind = route.kind;
  let label;
  if (kind === "lan") label = "Direct on local network (LAN)";
  else if (kind === "loopback") label = "On this computer";
  else if (kind === "ble") label = "Bluetooth";
  else if (kind === "tailscale") {
    label = route.direct === true ? "Direct via Tailscale" :
      route.direct === false ? "Relayed via Tailscale" : "Tailscale";
  } else label = "Connected";
  if (slow) label += " · slow route";
  else if (kind !== "tailscale" && (route.class === "fast" || route.class === "cepat")) label += " · fast";
  if (Number.isInteger(route.rtt_ms) && route.rtt_ms > 0) label += ` · round trip ≤ ${route.rtt_ms} ms`;
  return label;
}

export function standbyLabel(peer) {
  const names = [["lan", "LAN"], ["loopback", "On this computer"], ["tailscale", "Tailscale"], ["ble", "Bluetooth"]];
  const ready = names.filter(([kind]) => kind !== peer.route?.kind && peer.standby_routes?.includes(kind))
    .map(([, name]) => name);
  return ready.length ? `On standby · ${ready.join(" · ")}` : "";
}

export function slowRouteNotice(notify, now = Date.now) {
  let active = new Set();
  let next = 0;
  let pending = null; // The computer to name once no other notice is showing.
  return (peers, nameOf) => {
    const slow = new Set((peers ?? []).filter(p => p.online && !p.pending_pair && slowerPath(p.route)).map(p => p.id));
    const at = now();
    if (!slow.has(pending)) pending = null;
    if (at >= next) pending ??= [...slow].find(id => !active.has(id)) ?? null;
    active = slow;
    if (pending && notify?.(`${nameOf(pending)} is using a slower route. The pointer may lag. Connect both computers to the same local network for a direct connection.`,
      { ifIdle: true, panel: "devices", device: pending, connection: true, label: "Connection details" })) {
      pending = null;
      next = at + 10 * 60 * 1000;
    }
  };
}
