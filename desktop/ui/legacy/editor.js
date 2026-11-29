const initial = [
  { id: 1, pc: "utama", name: "PC utama", x: 100, y: 160, w: 200, h: 112 },
  { id: 2, pc: "utama", name: "PC utama", x: 300, y: 132, w: 140, h: 140 },
  { id: 3, pc: "laptop", name: "Laptop", x: 440, y: 200, w: 160, h: 100 },
  {
    id: 4,
    pc: "studio",
    name: "Studio",
    x: 660,
    y: 180,
    w: 150,
    h: 100,
    offline: true,
  },
];
const copy = (value) => JSON.parse(JSON.stringify(value));
const invoke = globalThis.__TAURI__?.core?.invoke;
let topology = null;
let busy = false;
let active = invoke ? [] : copy(initial),
  draft = copy(active),
  drag = null;
const map = document.querySelector("#map"),
  layer = document.querySelector("#monitors"),
  routes = document.querySelector("#routes"),
  status = document.querySelector("#status");
const applyButton = document.querySelector("#apply");
const cancelButton = document.querySelector("#cancel");
function message(text, error = false) {
  status.textContent = text;
  status.classList.toggle("collision-message", error);
}
function render(focusId) {
  layer.replaceChildren();
  const collision = Geometry.collisions(draft);
  for (const m of draft) {
    const button = document.createElement("button");
    button.type = "button";
    button.className = `monitor ${m.pc} ${m.offline ? "offline" : ""} ${collision && draft.some((n) => n !== m && Geometry.overlap(m, n)) ? "collision" : ""}`;
    button.dataset.id = m.id;
    button.setAttribute(
      "aria-label",
      `Monitor ${m.id}, ${m.name}${m.offline ? ", offline" : ""}. Gunakan tombol panah untuk menggeser PC.`,
    );
    Object.assign(button.style, {
      left: `${m.x}px`,
      top: `${m.y}px`,
      width: `${m.w}px`,
      height: `${m.h}px`,
    });
    const number = document.createElement("strong"),
      label = document.createElement("small");
    number.textContent = m.id;
    label.textContent = `${m.name}${m.offline ? " · offline" : ""}`;
    button.append(number, label);
    layer.append(button);
  }
  routes.replaceChildren();
  if (!collision)
    for (const route of Geometry.contacts(draft)) {
      const line = document.createElementNS(
        "http://www.w3.org/2000/svg",
        "line",
      );
      for (const [key, value] of Object.entries(route))
        line.setAttribute(key, value);
      line.setAttribute("stroke", "#22a77a");
      line.setAttribute("stroke-width", "6");
      line.setAttribute("stroke-linecap", "round");
      routes.append(line);
    }
  // Place the route overlay above the cards without intercepting pointer input.
  map.append(routes);
  if (focusId) layer.querySelector(`[data-id="${focusId}"]`)?.focus();
}
function move(base, pc, dx, dy, shouldSnap) {
  const next = copy(base),
    group = next.filter((m) => m.pc === pc);
  dx = Math.max(
    -Math.min(...group.map((m) => m.x)),
    Math.min(dx, 900 - Math.max(...group.map((m) => m.x + m.w))),
  );
  dy = Math.max(
    -Math.min(...group.map((m) => m.y)),
    Math.min(dy, 500 - Math.max(...group.map((m) => m.y + m.h))),
  );
  group.forEach((m) => {
    m.x += dx;
    m.y += dy;
  });
  return shouldSnap ? Geometry.safeSnap(next, pc, 900, 500) : next;
}
layer.addEventListener("pointerdown", (event) => {
  const button = event.target.closest(".monitor");
  if (drag || busy || !button || event.button !== 0) return;
  const monitor = draft.find((m) => m.id === Number(button.dataset.id));
  drag = {
    pointerId: event.pointerId,
    id: monitor.id,
    pc: monitor.pc,
    x: event.clientX,
    y: event.clientY,
    start: copy(draft),
    valid: copy(draft),
  };
  map.setPointerCapture(event.pointerId);
  event.preventDefault();
});
map.addEventListener("pointermove", (event) => {
  if (!drag || event.pointerId !== drag.pointerId) return;
  draft = move(
    drag.start,
    drag.pc,
    Math.round(event.clientX - drag.x),
    Math.round(event.clientY - drag.y),
    true,
  );
  if (Geometry.collisions(draft))
    message(
      "Benturan: lepaskan untuk kembali ke posisi draf terakhir yang valid.",
      true,
    );
  else {
    drag.valid = copy(draft);
    message("Draf berubah. Pilih Terapkan untuk menyimpan.");
  }
  render();
});
function finishDrag(cancel) {
  if (!drag) return;
  const id = drag.id,
    pointerId = drag.pointerId,
    invalid = Geometry.collisions(draft);
  draft = cancel ? drag.start : drag.valid;
  drag = null;
  if (map.hasPointerCapture(pointerId)) map.releasePointerCapture(pointerId);
  render(id);
  message(
    cancel
      ? "Gerakan dibatalkan."
      : invalid
        ? "Benturan; kembali ke posisi draf terakhir yang valid."
        : "Draf berubah. Pilih Terapkan untuk menyimpan.",
    invalid && !cancel,
  );
}
map.addEventListener("pointerup", (event) => {
  if (drag && event.pointerId === drag.pointerId) finishDrag(false);
});
map.addEventListener("pointercancel", (event) => {
  if (drag && event.pointerId === drag.pointerId) finishDrag(true);
});
map.addEventListener("lostpointercapture", (event) => {
  if (drag && event.pointerId === drag.pointerId) finishDrag(true);
});
document.addEventListener("keydown", (event) => {
  if (event.key === "Escape" && drag) {
    event.preventDefault();
    finishDrag(true);
    return;
  }
  const button = event.target.closest?.(".monitor");
  const vectors = {
    ArrowLeft: [-1, 0],
    ArrowRight: [1, 0],
    ArrowUp: [0, -1],
    ArrowDown: [0, 1],
  };
  if (busy || drag || !button || !vectors[event.key]) return;
  event.preventDefault();
  const id = Number(button.dataset.id),
    m = draft.find((item) => item.id === id),
    [x, y] = vectors[event.key],
    step = event.shiftKey ? 10 : 1;
  const next = move(draft, m.pc, x * step, y * step, false);
  if (Geometry.collisions(next)) message("Benturan; gerakan dibatalkan.", true);
  else {
    draft = next;
    message("Draf berubah. Gunakan Shift + panah untuk bergerak lebih jauh.");
  }
  render(id);
});
applyButton.addEventListener("click", async () => {
  if (busy) return;
  if (drag || Geometry.collisions(draft)) {
    message("Selesaikan gerakan tanpa benturan sebelum menerapkan.", true);
    return;
  }
  if (invoke) {
    if (!topology || draft.length === 0) return;
    await desktopAction("save_layout", {
      topology,
      x: Math.min(...draft.map((monitor) => monitor.x)),
      y: Math.min(...draft.map((monitor) => monitor.y)),
    }, "Tata letak disimpan.");
  } else {
    active = copy(draft);
    message("Susunan simulasi diterapkan untuk halaman ini.");
  }
});
cancelButton.addEventListener("click", () => {
  if (busy) return;
  if (drag) finishDrag(true);
  draft = copy(active);
  render();
  message("Draf dikembalikan ke susunan aktif.");
});
document.querySelector("#identify").addEventListener("click", async () => {
  if (invoke) {
    try {
      const count = await invoke("identify_monitors");
      message(`Nomor ditampilkan pada ${count} monitor.`);
    } catch (error) {
      message(String(error), true);
    }
    return;
  }
  layer
    .querySelectorAll(".monitor")
    .forEach((el) => el.classList.add("identifying"));
  message(
    "Identifikasi simulasi: nomor ditampilkan di peta, bukan di monitor fisik.",
  );
  setTimeout(
    () =>
      layer
        .querySelectorAll(".monitor")
        .forEach((el) => el.classList.remove("identifying")),
    2500,
  );
});
async function desktopAction(command, args, success) {
  busy = true;
  applyButton.disabled = true;
  cancelButton.disabled = true;
  const refreshButton = document.querySelector("#refresh");
  refreshButton.disabled = true;
  try {
    const layout = await invoke(command, args);
    topology = layout.topology;
    active = layout.monitors;
    draft = copy(active);
    const item = document.createElement("li");
    item.textContent = `Komputer ini · ${active.length} monitor`;
    document.querySelector("#devices").replaceChildren(item);
    render();
    message(success ?? `${active.length} monitor terdeteksi.`);
  } catch (error) {
    message(String(error), true);
  } finally {
    busy = false;
    applyButton.disabled = !topology;
    cancelButton.disabled = !topology;
    refreshButton.disabled = false;
  }
}

if (invoke) {
  document.title = "Tetituts";
  document.querySelector("#app-label").textContent = "TETITUTS";
  document.querySelector("#map-help").textContent = "Atur posisi monitor yang terdeteksi di komputer ini.";
  document.querySelector("#mode").textContent = "Monitor lokal";
  document.querySelector("#device-title").textContent = "Perangkat";
  document.querySelector("#devices").replaceChildren();
  document.querySelector("#device-note").textContent = "Koneksi antar-PC belum tersedia di build ini.";
  document.querySelector("#route-legend").hidden = true;
  document.querySelector("#save-note").textContent = "Terapkan menyimpan posisi pada peta Tetituts.";
  document.querySelector("#identify").textContent = "Identifikasi";
  const refreshButton = document.querySelector("#refresh");
  refreshButton.hidden = false;
  refreshButton.addEventListener("click", () => {
    if (busy) return;
    if (drag) finishDrag(true);
    void desktopAction("get_layout");
  });
  map.setAttribute("aria-label", "Peta monitor lokal");
  message("Membaca monitor...");
  void desktopAction("get_layout");
} else {
  render();
}
