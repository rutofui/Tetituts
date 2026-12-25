const MAX_PASSES = 3;

// Run `update` when the size of `node` changes, before the next paint.
//
// An update can change the same size again: names below a map wrap to a second
// row, and the map gives up the height. Browsers report that as the error
// "ResizeObserver loop completed with undelivered notifications". Settle the
// size here instead, and observe the node afresh once it is painted.
export function watchSize(node, update) {
  if (!node || typeof globalThis.ResizeObserver !== "function") return () => {};
  const read = () => {
    const { width, height } = node.getBoundingClientRect();
    return `${width}x${height}`;
  };
  let handled = null, frame = 0;
  const observer = new ResizeObserver(() => {
    const delivered = read();
    if (delivered === handled) return;
    for (let pass = 0; pass < MAX_PASSES && read() !== handled; pass++) {
      handled = read();
      update();
    }
    handled = read();
    if (handled === delivered) return;
    observer.unobserve(node);
    cancelAnimationFrame(frame);
    frame = requestAnimationFrame(() => observer.observe(node));
  });
  observer.observe(node);
  return () => {
    cancelAnimationFrame(frame);
    observer.disconnect();
  };
}
