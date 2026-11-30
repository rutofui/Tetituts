// Panel "onboarding": status izin OS dan tombol minta izin. Semua lewat ctx.ipc.
const PERMS = [
  ["post_events", "Mengirim input (Posting Event)", "Dibutuhkan agar perangkat ini dapat menggerakkan mouse dan papan ketik saat dikendalikan."],
  ["listen_events", "Memantau input (Input Monitoring)", "Dibutuhkan agar perangkat ini dapat menangkap mouse dan papan ketik saat mengendalikan perangkat lain."],
  ["accessibility", "Aksesibilitas", "Dibutuhkan macOS untuk mengirim dan memantau input di aplikasi lain."],
  ["local_network", "Jaringan Lokal", "Dibutuhkan untuk menemukan dan terhubung ke perangkat di jaringan yang sama."],
  ["bluetooth", "Bluetooth", "Dibutuhkan untuk menemukan perangkat terdekat lewat Bluetooth."],
  ["pasteboard", "Clipboard (Pasteboard)", "Dibutuhkan untuk menyinkronkan isi clipboard antarperangkat."],
];
const LABEL = {
  granted: "Diizinkan",
  denied: "Belum diizinkan",
  not_determined: "Belum ditanyakan",
  not_applicable: "Tidak berlaku di sistem ini",
  unknown: "Tidak diketahui",
};

const UNKNOWN_NOTE = "Status tidak dapat diperiksa otomatis. Periksa di Pengaturan Sistem bila ada masalah.";
const BTN = { denied: "Izinkan", not_determined: "Minta izin" };

export function mount(root, ctx) {
  const doc = root.ownerDocument;
  let dead = false;
  let perms = null;
  let recheck_result = null; // hasil Periksa ulang, diprioritaskan sampai state berubah
  let last_state = null; // os_permissions terakhir dari state
  let recheck_base = null; // isi os_permissions di state saat Periksa ulang
  const same = (a, b) => JSON.stringify(a ?? null) === JSON.stringify(b ?? null);

  const el = (tag, attrs = {}, text) => {
    const e = doc.createElement(tag);
    for (const [k, v] of Object.entries(attrs)) e.setAttribute(k, v);
    if (text !== undefined) e.textContent = text;
    return e;
  };

  const heading = el("h2", {}, "Izin sistem");
  const summary = el("p", { "data-role": "summary", "aria-live": "polite" });
  const message = el("p", { role: "status", "aria-live": "polite", "data-role": "message" });
  const list = el("ul", { class: "onb-list", "data-role": "list" });
  const actions = el("div", { class: "onb-actions" });
  const recheckBtn = el("button", { type: "button", "data-action": "recheck" }, "Periksa ulang");
  actions.append(recheckBtn);

  function stateOf(k) {
    const v = perms?.[k];
    return Object.hasOwn(LABEL, v) ? v : "unknown";
  }

  function call(cmd, args) {
    let p;
    try { p = Promise.resolve(ctx.ipc.invoke(cmd, args)); } catch (e) { p = Promise.reject(e); }
    return p;
  }

  function fail(e) {
    if (dead) return;
    message.textContent = (e && typeof e.message === "string" && e.message) || "Terjadi kesalahan.";
  }

  function request(k, name) {
    message.textContent = "";
    call("os_permissions_request", { which: k }).then(
      () => { if (!dead) message.textContent = `Permintaan izin ${name} dikirim.`; },
      fail,
    );
  }

  function render() {
    if (dead) return;
    const act = doc.activeElement;
    const keepPerm = act?.closest?.("[data-perm]")?.getAttribute?.("data-perm");
    const keepAction = keepPerm ? act.getAttribute("data-action") : null;
    if (!perms || typeof perms !== "object") {
      summary.textContent = "Menunggu status izin...";
      list.replaceChildren();
      return;
    }
    let need = 0;
    const rows = PERMS.map(([k, name, why]) => {
      const s = stateOf(k);
      const btnText = BTN[s];
      if (btnText) need++;
      const li = el("li", { class: "onb-row", "data-perm": k });
      li.append(
        el("strong", { "data-role": "name" }, name),
        el("span", { class: "onb-state", "data-state": s, "data-role": "state" }, LABEL[s]),
        el("p", { "data-role": "why" }, why),
      );
      if (s === "unknown") li.append(el("p", { "data-role": "note" }, UNKNOWN_NOTE));
      if (btnText) {
        const b = el("button", {
          type: "button",
          "data-action": "request",
          "aria-label": `${btnText} ${name}`,
        }, btnText);
        b.addEventListener("click", () => request(k, name));
        li.append(b);
      }
      return li;
    });
    list.replaceChildren(...rows);
    if (keepPerm) {
      const again = list.querySelector(`[data-perm="${keepPerm}"]`)?.querySelector(`[data-action="${keepAction}"]`);
      if (again) again.focus();
    }
    summary.textContent = need === 0 ? "Semua izin yang dibutuhkan sudah diberikan" : `${need} izin perlu perhatian`;
  }

  recheckBtn.addEventListener("click", () => {
    message.textContent = "";
    const base = last_state;
    call("os_permissions_status").then((r) => {
      if (dead) return;
      if (r && typeof r === "object") { recheck_result = r; recheck_base = base; perms = r; render(); }
    }, fail);
  });

  root.replaceChildren(heading, summary, message, list, actions);
  perms = last_state = ctx.state?.get?.()?.os_permissions ?? null;
  render();

  return {
    update(state) {
      const sp = state?.os_permissions ?? null;
      last_state = sp;
      if (recheck_result && same(sp, recheck_base)) return; // state belum berubah: pertahankan hasil Periksa ulang
      recheck_result = null;
      if (same(sp, perms)) return;
      perms = sp;
      render();
    },
    unmount() {
      dead = true;
      root.replaceChildren();
    },
  };
}
