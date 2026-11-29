(() => {
  const invoke = globalThis.__TAURI__?.core?.invoke;
  if (!invoke) return;
  const get = (id) => document.getElementById(`peer-${id}`);
  const panel = get("panel"), pad = get("pad"), status = get("status");
  const buttons = [get("identity"), get("receive"), get("connect")];
  let state = "idle", role = null, busy = false, generation = 0, sending = false;
  const queue = [], held = new Set();
  panel.hidden = false;
  document.getElementById("device-note").hidden = true;

  function display(result) {
    state = result.state;
    role = result.role;
    status.textContent = result.message || result.state;
  }
  async function action(command, args) {
    if (busy) return;
    busy = true;
    const current = generation;
    buttons.forEach((button) => { button.disabled = true; });
    try {
      const result = await invoke(command, args);
      if (current !== generation) {
        if (command === "start_peer") await stop(true);
        return;
      }
      if (command === "device_identity") {
        get("own-certificate").value = result.certificate;
        get("own-fingerprint").value = result.fingerprint;
        get("own").hidden = false;
      } else {
        const result = await invoke("peer_status");
        if (current === generation) display(result);
      }
    } catch (error) {
      status.textContent = String(error);
    } finally {
      busy = false;
      buttons.forEach((button) => { button.disabled = false; });
    }
  }
  async function stop(force = false) {
    if (state === "stopping" && !force) return;
    const current = ++generation;
    state = "stopping";
    queue.length = 0;
    held.clear();
    // A stop must not be blocked by an in-flight status or start request.
    try {
      await invoke("stop_peer");
      const result = await invoke("peer_status");
      if (current === generation) display(result);
    } catch (error) { if (current === generation) { state = "failed"; status.textContent = String(error); } }
  }
  get("identity").addEventListener("click", () => action("device_identity"));
  for (const [id, peerRole] of [["receive", "receiver"], ["connect", "controller"]]) {
    get(id).addEventListener("click", () => action("start_peer", {
      role: peerRole,
      endpoint: get("endpoint").value.trim(),
      certificate: get("certificate").value.trim(),
      fingerprint: get("fingerprint").value.trim(),
      announce: peerRole === "receiver" && get("announce").checked,
    }));
  }
  get("stop").addEventListener("click", () => { void stop(); });
  async function poll() {
    if (!busy) {
      const current = generation;
      try {
        const result = await invoke("peer_status");
        if (
          current === generation &&
          (state !== "stopping" || result.state === "idle" || result.state === "failed")
        ) display(result);
      } catch (error) { if (current === generation) status.textContent = String(error); }
    }
  }
  setInterval(poll, 1000);
  void poll();

  let lanEnabled = false;
  let lanBusy = false;
  async function refreshLan() {
    if (lanBusy) return;
    lanBusy = true;
    const enabled = lanEnabled;
    try {
      const peers = await invoke("lan_devices", { enabled });
      if (enabled !== lanEnabled) return;
      const candidates = get("candidates");
      const selected = candidates.value;
      const placeholder = document.createElement("option");
      placeholder.value = "";
      placeholder.textContent = "Pilih alamat";
      candidates.replaceChildren(placeholder);
      for (const peer of peers) {
        for (const address of peer.addresses) {
          const option = document.createElement("option");
          option.value = address;
          option.textContent = `${peer.name} · ${address}`;
          candidates.append(option);
        }
      }
      candidates.value = Array.from(candidates.options).some((option) => option.value === selected)
        ? selected : "";
      get("candidates-wrap").hidden = !enabled;
      get("lan-status").textContent = enabled
        ? (peers.length ? "Verifikasi identitas perangkat sebelum menghubungkan." : "Mencari perangkat di LAN.")
        : "";
    } catch (error) {
      if (enabled === lanEnabled) get("lan-status").textContent = String(error);
    } finally {
      lanBusy = false;
      if (enabled !== lanEnabled) void refreshLan();
    }
  }
  get("lan").addEventListener("click", () => {
    lanEnabled = !lanEnabled;
    get("lan").setAttribute("aria-pressed", String(lanEnabled));
    get("lan").textContent = lanEnabled ? "Hentikan pencarian" : "Cari di LAN";
    if (!lanEnabled) get("candidates-wrap").hidden = true;
    void refreshLan();
  });
  get("candidates").addEventListener("change", (event) => {
    if (lanEnabled && event.target.value) get("endpoint").value = event.target.value;
  });
  setInterval(() => { if (lanEnabled) void refreshLan(); }, 1000);

  // Browser physical key codes correspond to USB HID usage IDs.
  const keys = {
    Enter: 40, Backspace: 42, Tab: 43, Space: 44, Minus: 45,
    Equal: 46, BracketLeft: 47, BracketRight: 48, Backslash: 49,
    Semicolon: 51, Quote: 52, Backquote: 53, Comma: 54, Period: 55, Slash: 56,
    CapsLock: 57, PrintScreen: 70, ScrollLock: 71, Pause: 72, Insert: 73,
    Home: 74, PageUp: 75, Delete: 76, End: 77, PageDown: 78,
    ArrowRight: 79, ArrowLeft: 80, ArrowDown: 81, ArrowUp: 82,
    NumLock: 83, NumpadDivide: 84, NumpadMultiply: 85, NumpadSubtract: 86,
    NumpadAdd: 87, NumpadEnter: 88, NumpadDecimal: 99,
    ControlLeft: 224, ShiftLeft: 225, AltLeft: 226, MetaLeft: 227,
    ControlRight: 228, ShiftRight: 229, AltRight: 230, MetaRight: 231,
  };
  for (let i = 0; i < 26; i++) keys[`Key${String.fromCharCode(65 + i)}`] = 4 + i;
  for (let i = 1; i <= 9; i++) { keys[`Digit${i}`] = 29 + i; keys[`Numpad${i}`] = 88 + i; }
  keys.Digit0 = 39; keys.Numpad0 = 98;
  for (let i = 1; i <= 12; i++) keys[`F${i}`] = 57 + i;
  function enabled() { return state === "active" && role === "controller" && document.activeElement === pad; }
  function send(input) {
    if (!enabled()) return;
    if (queue.length >= 32) { void stop(); status.textContent = "Input terlalu cepat; sesi dihentikan."; return; }
    queue.push(input);
    if (sending) return;
    sending = true;
    const current = generation;
    (async () => {
      try {
        while (queue.length && current === generation && enabled())
          await invoke("send_test_input", { input: queue.shift() });
      } catch (error) { await stop(); status.textContent = String(error); }
      finally { sending = false; }
    })();
  }
  for (const type of ["keydown", "keyup"]) pad.addEventListener(type, (event) => {
    if (!enabled()) return;
    if (event.code === "Escape") {
      event.preventDefault();
      if (type === "keydown") void stop();
      return;
    }
    const code = keys[event.code];
    if (code === undefined) return;
    event.preventDefault();
    const id = `key:${code}`, down = type === "keydown";
    if (down ? event.repeat || held.has(id) : !held.has(id)) return;
    if (down) held.add(id); else held.delete(id);
    send({ kind: down ? "down" : "up", control: "key", code });
  });
  for (const type of ["pointerdown", "pointerup"]) pad.addEventListener(type, (event) => {
    if (type === "pointerdown") pad.focus();
    if (!enabled() || event.pointerType !== "mouse") return;
    const code = ({ 0: 1, 1: 3, 2: 2 })[event.button];
    if (!code) return;
    event.preventDefault();
    const id = `button:${code}`, down = type === "pointerdown";
    if (down ? held.has(id) : !held.has(id)) return;
    if (down) { held.add(id); pad.setPointerCapture(event.pointerId); } else held.delete(id);
    send({ kind: down ? "down" : "up", control: "button", code });
  });
  pad.addEventListener("pointermove", (event) => {
    if (event.pointerType !== "mouse") return;
    const clamp = (n) => Math.max(-127, Math.min(127, Math.round(n)));
    const dx = clamp(event.movementX), dy = clamp(event.movementY);
    if (dx || dy) send({ kind: "motion", dx, dy });
  });
  pad.addEventListener("wheel", (event) => {
    if (!enabled()) return;
    event.preventDefault();
    send({ kind: "scroll", dx: -Math.sign(event.deltaX), dy: -Math.sign(event.deltaY) });
  }, { passive: false });
  pad.addEventListener("contextmenu", (event) => { if (enabled()) event.preventDefault(); });
  pad.addEventListener("blur", () => { if (state === "active" && role === "controller") void stop(); });
  pad.addEventListener("pointercancel", () => { if (enabled()) void stop(); });
  pad.addEventListener("lostpointercapture", () => {
    if ([...held].some((id) => id.startsWith("button:"))) void stop();
  });
  window.addEventListener("blur", () => { if (state === "active" && role === "controller") void stop(); });
  document.addEventListener("visibilitychange", () => {
    if (document.hidden && state === "active" && role === "controller") void stop();
  });
})();
