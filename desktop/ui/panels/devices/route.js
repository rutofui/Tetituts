// Control uses a longer lease on all Tailscale connections so a relay
// change can be tolerated. Only the path reported for this socket can
// distinguish a relay from a direct connection.
function slowerPath(route) {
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

export function slowRouteNotice(notify, now = Date.now) {
  let active = new Set();
  let next = 0;
  let pending = false;
  return peers => {
    const slow = new Set((peers ?? []).filter(p => p.online && !p.pending_pair && slowerPath(p.route)).map(p => p.id));
    const at = now();
    if (!slow.size) pending = false;
    else if (at >= next && [...slow].some(id => !active.has(id))) pending = true;
    active = slow;
    if (pending && notify?.("A device is using a slower route. The pointer may lag. Connect both devices to the same local network for a direct connection.", { ifIdle: true })) {
      pending = false;
      next = at + 10 * 60 * 1000;
    }
  };
}
