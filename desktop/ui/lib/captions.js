const MIN_ROOM = 112;
const MAX_ROOM = 320;

// A name belongs under the displays of its own computer. Equal columns put it
// under a neighbour as soon as sizes differ. Return the centred width of each
// name, or null when computers overlap from left to right or a name would not
// fit. The caller then shows a numbered list that does not suggest a position.
export function captionRooms(spans, width) {
  if (!spans.length || !(width > 0) || spans.some((b, i) => !b || (i && b.left < spans[i - 1].right - 1))) return null;
  const centers = spans.map(b => (b.left + b.right) / 2);
  const rooms = centers.map((c, i) => Math.min(
    i ? c - centers[i - 1] : 2 * c, i < centers.length - 1 ? centers[i + 1] - c : 2 * (width - c)));
  if (rooms.some(room => room < MIN_ROOM)) return null;
  return rooms.map((room, i) => {
    const size = Math.min(room, MAX_ROOM);
    return { start: centers[i] - size / 2, width: size };
  });
}

// `list` holds one node for each span, from left to right.
export function placeCaptions(list, nodes, spans, width) {
  const rooms = captionRooms(spans, width);
  list.setAttribute("data-aligned", String(!!rooms));
  let end = 0;
  nodes.forEach((node, i) => {
    const room = rooms?.[i];
    node.style.width = room ? room.width + "px" : "";
    node.style.marginInlineStart = room ? Math.max(0, room.start - end) + "px" : "";
    if (room) end = room.start + room.width;
  });
}

// Merge the projected displays of each computer into one horizontal span.
export function widen(spans, id, { x, w }) {
  const span = spans.get(id);
  spans.set(id, { left: Math.min(span?.left ?? x, x), right: Math.max(span?.right ?? x + w, x + w) });
}
