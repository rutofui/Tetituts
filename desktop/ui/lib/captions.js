const MIN_ROOM = 112;
const MAX_ROOM = 320;
const MAX_ROWS = 3;
const MIN_FREE = 24;

// The widest part of `own` that no other computer covers from left to right.
function freePart(own, others) {
  let parts = [own];
  for (const other of others) {
    parts = parts.flatMap(({ left, right }) => other.right <= left + 1 || other.left >= right - 1
      ? [{ left, right }]
      : [{ left, right: other.left }, { left: other.right, right }].filter(part => part.right - part.left >= MIN_FREE));
  }
  return parts.reduce((best, part) => !best || part.right - part.left > best.right - best.left ? part : best, null);
}

// A name belongs under the displays of its own computer. Equal columns put it
// under a neighbour as soon as sizes differ. Return the row and the place of
// each name. Names that are too wide for one row take turns over two or three.
// Return null when a computer is completely above or below another one, or when
// a name would still not fit. The caller then shows a numbered list that does
// not suggest a position.
export function captionRooms(spans, width) {
  if (!spans.length || !(width > 0) || spans.some(span => !span)) return null;
  const parts = spans.map((own, i) => freePart(own, spans.filter((_, k) => k !== i)));
  if (parts.some(part => !part)) return null;
  const half = MIN_ROOM / 2;
  // Near the edge of the map, move a name inward but keep it under its display.
  const centers = parts.map(({ left, right }) =>
    Math.min(right, Math.max(left, Math.min(width - half, Math.max(half, (left + right) / 2)))));
  const order = centers.map((_, i) => i).sort((a, b) => centers[a] - centers[b]);
  for (let rows = 1; rows <= Math.min(MAX_ROWS, spans.length); rows++) {
    const rooms = [];
    order.forEach((i, place) => {
      const c = centers[i], before = order[place - rows], after = order[place + rows];
      const size = Math.min(MAX_ROOM, 2 * c, 2 * (width - c),
        before === undefined ? Infinity : c - centers[before], after === undefined ? Infinity : centers[after] - c);
      rooms[i] = { row: place % rows + 1, start: c - size / 2, width: size };
    });
    if (rooms.every(room => room.width >= MIN_ROOM - .5)) return rooms;
  }
  return null;
}

// `list` holds one node for each span. Rows only change where a name is drawn,
// so the reading and keyboard order stay the same.
export function placeCaptions(list, nodes, spans, width) {
  const rooms = captionRooms(spans, width);
  list.setAttribute("data-aligned", String(!!rooms));
  nodes.forEach((node, i) => {
    const room = rooms?.[i];
    node.style.width = room ? room.width + "px" : "";
    node.style.marginInlineStart = room ? room.start + "px" : "";
    node.style.gridRow = room ? String(room.row) : "";
  });
}

// Merge the projected displays of each computer into one horizontal span.
export function widen(spans, id, { x, w }) {
  const span = spans.get(id);
  spans.set(id, { left: Math.min(span?.left ?? x, x), right: Math.max(span?.right ?? x + w, x + w) });
}
